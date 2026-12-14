mod view;

use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use rsterm::domain::navigation::{History, HistoryDirection, selection_index};
use rsterm::domain::transfer::{
    SftpColumn, SftpEntry, SftpKind, SftpSort, TransferDirection, TransferId, TransferProgress,
    TransferStatus,
};
use rsterm::ssh::sftp::{
    Listing, RemotePath, SftpAccess, SftpClient, SftpError, TransferControl, TransferRequest,
};

enum NameTarget {
    Folder(RemotePath),
    Rename(RemotePath),
}

enum InlineEdit {
    Name {
        target: NameTarget,
        input: Entity<InputState>,
        _enter: Subscription,
    },
    Delete(SftpEntry),
}

#[derive(Clone, Copy)]
enum DirectoryChange {
    Refresh,
    Visit,
    History(HistoryDirection),
}

struct RunningTransfer {
    progress: TransferProgress,
    control: TransferControl,
    upload_directory: Option<RemotePath>,
}

pub(super) struct SftpPane {
    access: SftpAccess,
    client: Option<SftpClient>,
    listing: Option<Listing>,
    last_path: Option<RemotePath>,
    history: History<RemotePath>,
    sort: SftpSort,
    show_hidden: bool,
    selected: Option<RemotePath>,
    edit: Option<InlineEdit>,
    error: Option<String>,
    online: bool,
    busy: bool,
    picker_open: bool,
    refresh_pending: bool,
    pending_cwd: Option<RemotePath>,
    cwd_debounce_task: Option<Task<()>>,
    transfers: Vec<RunningTransfer>,
    latest_result: Option<TransferProgress>,
    next_transfer: u64,
    scroll: ScrollHandle,
    focus: FocusHandle,
    listing_task: Option<Task<()>>,
    pane_width: Rc<Cell<f32>>,
    overflow_open: bool,
}

impl SftpPane {
    pub fn new(access: SftpAccess, show_hidden: bool, cx: &App) -> Self {
        Self {
            access,
            client: None,
            listing: None,
            last_path: None,
            history: History::default(),
            sort: SftpSort::default(),
            show_hidden,
            selected: None,
            edit: None,
            error: None,
            online: false,
            busy: false,
            picker_open: false,
            refresh_pending: false,
            pending_cwd: None,
            cwd_debounce_task: None,
            transfers: Vec::new(),
            latest_result: None,
            next_transfer: 1,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            listing_task: None,
            pane_width: Rc::new(Cell::new(0.0)),
            overflow_open: false,
        }
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool, cx: &mut Context<Self>) {
        if self.show_hidden != show_hidden {
            self.show_hidden = show_hidden;
            if !show_hidden && self.selected_entry().is_some_and(SftpEntry::hidden) {
                self.selected = None;
                self.edit = None;
            }
            cx.notify();
        }
    }

    pub fn follow_cwd(&mut self, path: RemotePath, cx: &mut Context<Self>) {
        if !self.online {
            return;
        }
        if self.location() == Some(&path) && self.pending_cwd.is_none() {
            return;
        }
        self.pending_cwd = Some(path);
        // Debounce rapid `cd` sequences so we never spam SFTP `read_dir`.
        self.cwd_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.cwd_debounce_task = None;
                pane.apply_pending_cwd(cx);
            });
        }));
    }

    fn apply_pending_cwd(&mut self, cx: &mut Context<Self>) {
        if !self.online || self.edit.is_some() {
            return;
        }
        if self.busy {
            // Keep `pending_cwd` intact so `refresh_if_pending` drains it once the active
            // listing completes.
            return;
        }
        let Some(path) = self.pending_cwd.take() else {
            return;
        };
        if self.location() == Some(&path) {
            return;
        }
        if self.listing.is_some() {
            self.load(Some(path), DirectoryChange::Visit, cx);
        } else {
            self.last_path = Some(path);
        }
    }

    pub fn reattach(&mut self, access: SftpAccess, cx: &mut Context<Self>) {
        self.access = access;
        self.client = None;
        self.error = None;
        self.busy = false;
        self.listing_task = None;
        self.pending_cwd = None;
        self.cwd_debounce_task = None;
        cx.notify();
    }

    pub fn set_online(&mut self, online: bool, cx: &mut Context<Self>) {
        self.online = online;
        if !online {
            if self.listing_task.take().is_some() {
                self.busy = false;
            }
            self.client = None;
            self.listing = None;
            self.edit = None;
            self.selected = None;
            self.error = None;
            self.refresh_pending = false;
            self.pending_cwd = None;
            self.cwd_debounce_task = None;
            self.transfers.clear();
            self.latest_result = None;
        }
        cx.notify();
    }

    pub fn open_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.listing.is_none() && self.error.is_none() {
            let path = self.last_path.clone();
            self.load(path, DirectoryChange::Refresh, cx);
        }
    }

    fn location(&self) -> Option<&RemotePath> {
        self.listing.as_ref().map(|listing| &listing.path)
    }

    fn load(&mut self, path: Option<RemotePath>, change: DirectoryChange, cx: &mut Context<Self>) {
        if !self.online || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.edit = None;
        let access = self.access.clone();
        let client = self.client.clone();
        let sort = self.sort;
        let job = self.access.spawn(async move {
            let client = match client {
                Some(client) => client,
                None => access.open().await?,
            };
            let path = match path {
                Some(path) => path,
                None => client.home().await?,
            };
            let listing = client.list(path, sort).await?;
            Ok::<_, SftpError>((client, listing))
        });
        self.listing_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.busy = false;
                pane.listing_task = None;
                if !pane.online {
                    return;
                }
                match result {
                    Ok(Ok((client, mut listing))) => {
                        pane.client = Some(client);
                        if let Some(previous) = &pane.last_path {
                            match change {
                                DirectoryChange::Refresh => {}
                                DirectoryChange::Visit => {
                                    pane.history.visit(previous, &listing.path)
                                }
                                DirectoryChange::History(direction) => {
                                    pane.history.step(previous, direction);
                                }
                            }
                        }
                        if pane.location() != Some(&listing.path) {
                            pane.selected = None;
                            pane.scroll.set_offset(Point::default());
                        } else if let Some(selected) = &pane.selected
                            && listing.path.parent().as_ref() != Some(selected)
                            && listing.entries.iter().all(|entry| &entry.path != selected)
                        {
                            pane.selected = None;
                        }
                        pane.sort.sort(&mut listing.entries);
                        pane.last_path = Some(listing.path.clone());
                        pane.listing = Some(listing);
                    }
                    Ok(Err(error)) => pane.error = Some(error.to_string()),
                    Err(error) => pane.error = Some(error.to_string()),
                }
                pane.refresh_if_pending(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(self.last_path.clone(), DirectoryChange::Refresh, cx);
    }

    fn navigate_to(&mut self, path: RemotePath, cx: &mut Context<Self>) {
        if self.location() != Some(&path) && !self.busy {
            self.pending_cwd = None;
            self.cwd_debounce_task = None;
            self.load(Some(path), DirectoryChange::Visit, cx);
        }
    }

    fn can_navigate_history(&self, direction: HistoryDirection) -> bool {
        self.online && !self.busy && self.history.peek(direction).is_some()
    }

    pub(super) fn navigate_history(&mut self, direction: HistoryDirection, cx: &mut Context<Self>) {
        if let Some(path) = self
            .history
            .peek(direction)
            .cloned()
            .filter(|_| self.can_navigate_history(direction))
        {
            self.pending_cwd = None;
            self.cwd_debounce_task = None;
            self.load(Some(path), DirectoryChange::History(direction), cx);
        }
    }

    pub(super) fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn select_path(&mut self, path: RemotePath, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy && self.selected.as_ref() != Some(&path) {
            self.selected = Some(path);
            self.edit = None;
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn selected_entry(&self) -> Option<&SftpEntry> {
        let path = self.selected.as_ref()?;
        self.listing
            .as_ref()?
            .entries
            .iter()
            .find(|entry| &entry.path == path)
    }

    fn move_selection(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(listing) = &self.listing else { return };
        let parent = listing.path.parent();
        let paths = parent.iter().chain(
            listing
                .entries
                .iter()
                .filter(|entry| self.show_hidden || !entry.hidden())
                .map(|entry| &entry.path),
        );
        let current = paths
            .clone()
            .position(|path| Some(path) == self.selected.as_ref());
        if let Some(index) = selection_index(current, paths.clone().count(), down)
            && let Some(path) = paths.into_iter().nth(index).cloned()
        {
            self.select_path(path, window, cx);
            self.scroll.scroll_to_item(index);
        }
    }

    fn open_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.selected_entry().cloned() {
            self.activate(entry, window, cx);
        } else if let Some(path) = self.location().and_then(RemotePath::parent)
            && self.selected.as_ref() == Some(&path)
        {
            self.navigate_to(path, cx);
        }
    }

    fn rename_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.selected_entry() {
            let path = entry.path.clone();
            let name = std::str::from_utf8(&entry.name)
                .unwrap_or_default()
                .to_owned();
            self.begin_name(NameTarget::Rename(path), &name, window, cx);
        }
    }

    fn delete_selection(&mut self, cx: &mut Context<Self>) {
        if !self.busy
            && let Some(entry) = self.selected_entry().cloned()
        {
            self.edit = Some(InlineEdit::Delete(entry));
            self.error = None;
            cx.notify();
        }
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy && self.edit.take().is_some() {
            self.error = None;
            self.focus.focus(window, cx);
            self.refresh_if_pending(cx);
            cx.notify();
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.client = None;
        self.refresh(cx);
    }

    fn refresh_if_pending(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.refresh_pending) {
            self.refresh(cx);
        } else if self.cwd_debounce_task.is_none() {
            self.apply_pending_cwd(cx);
        }
    }

    fn sort_by(&mut self, column: SftpColumn, cx: &mut Context<Self>) {
        self.sort.select(column);
        if let Some(listing) = &mut self.listing {
            self.sort.sort(&mut listing.entries);
        }
        cx.notify();
    }

    fn activate(&mut self, entry: SftpEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.online {
            return;
        }
        match entry.kind {
            SftpKind::Directory => self.navigate_to(entry.path, cx),
            SftpKind::File => self.pick_download(entry, window, cx),
            SftpKind::Symlink { .. } => self.activate_link(entry, window, cx),
            SftpKind::Other => {}
        }
    }

    fn activate_link(&mut self, entry: SftpEntry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone().filter(|_| !self.busy) else {
            return;
        };
        let path = entry.path.clone();
        let job = self
            .access
            .spawn(async move { client.is_directory(&path).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |pane, window, cx| {
                if !pane.online || pane.selected.as_ref() != Some(&entry.path) {
                    return;
                }
                match result {
                    Ok(Ok(true)) => pane.navigate_to(entry.path, cx),
                    Ok(Ok(false)) => pane.pick_download(entry, window, cx),
                    Ok(Err(error)) => pane.error = Some(error.to_string()),
                    Err(error) => pane.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_name(
        &mut self,
        target: NameTarget,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Name");
            input.set_value(name.to_owned(), window, cx);
            input
        });
        let enter = cx.subscribe_in(&input, window, |pane, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                pane.submit_edit(window, cx);
            }
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.error = None;
        self.edit = Some(InlineEdit::Name {
            target,
            input,
            _enter: enter,
        });
        cx.notify();
    }

    fn submit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (Some(edit), Some(client)) = (&self.edit, self.client.clone()) else {
            return;
        };
        let job = match edit {
            InlineEdit::Name { target, input, .. } => {
                let name = input.read(cx).value();
                let next = match target {
                    NameTarget::Folder(parent) => parent.child(name.as_bytes()),
                    NameTarget::Rename(old) => old
                        .parent()
                        .ok_or(rsterm::domain::transfer::remote_path::PathError::InvalidName)
                        .and_then(|parent| parent.child(name.as_bytes())),
                };
                let next = match next {
                    Ok(next) => next,
                    Err(error) => {
                        self.error = Some(error.to_string());
                        cx.notify();
                        return;
                    }
                };
                let previous = match target {
                    NameTarget::Folder(_) => None,
                    NameTarget::Rename(old) => Some(old.clone()),
                };
                self.access.spawn(async move {
                    match previous {
                        Some(old) => client.rename(&old, &next).await,
                        None => client.mkdir(&next).await,
                    }
                })
            }
            InlineEdit::Delete(entry) => {
                let entry = entry.clone();
                self.access
                    .spawn(async move { client.remove(&entry).await })
            }
        };
        self.busy = true;
        self.error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |pane, window, cx| {
                pane.busy = false;
                if !pane.online {
                    return;
                }
                match result {
                    Ok(Ok(())) => {
                        if pane.contains_focus(window, cx) {
                            pane.focus.focus(window, cx);
                        }
                        pane.edit = None;
                        pane.refresh_pending = false;
                        pane.refresh(cx);
                    }
                    Ok(Err(error)) => pane.error = Some(error.to_string()),
                    Err(error) => pane.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(directory) = self
            .location()
            .cloned()
            .filter(|_| !self.picker_open && !self.busy)
        else {
            return;
        };
        self.picker_open = true;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Select files to upload".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |pane, _, cx| {
                pane.picker_open = false;
                if pane.online {
                    match result {
                        Ok(Ok(Some(paths))) => pane.upload(paths, &directory, cx),
                        Ok(Ok(None)) => {}
                        _ => {
                            pane.error = Some("The upload file picker could not be opened.".into())
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn upload(&mut self, paths: Vec<PathBuf>, directory: &RemotePath, cx: &mut Context<Self>) {
        for local in paths {
            self.transfer(
                TransferRequest::Upload {
                    local,
                    directory: directory.clone(),
                },
                Some(directory.clone()),
                cx,
            );
        }
    }

    fn pick_download(&mut self, entry: SftpEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_open || !self.online {
            return;
        }
        self.picker_open = true;
        let directory = self.access.spawn(async {
            tokio::task::spawn_blocking(|| {
                dirs::download_dir()
                    .or_else(dirs::home_dir)
                    .unwrap_or_else(std::env::temp_dir)
            })
            .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let directory = directory.await.ok().and_then(Result::ok);
            let name = download_name(&entry.name);
            let picker = this.update_in(cx, |pane, _, cx| {
                directory
                    .filter(|_| pane.online)
                    .map(|directory| cx.prompt_for_new_path(&directory, Some(&name)))
            });
            let result = match picker {
                Ok(Some(picker)) => picker.await.ok().and_then(Result::ok),
                _ => None,
            };
            let _ = this.update_in(cx, |pane, _, cx| {
                pane.picker_open = false;
                if pane.online {
                    match result {
                        Some(Some(local)) => pane.transfer(
                            TransferRequest::Download {
                                remote: entry.path,
                                name: entry.name,
                                local,
                            },
                            None,
                            cx,
                        ),
                        Some(None) => {}
                        None => {
                            pane.error =
                                Some("The download save picker could not be opened.".into())
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn transfer(
        &mut self,
        request: TransferRequest,
        upload_directory: Option<RemotePath>,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let id = TransferId(self.next_transfer);
        self.next_transfer += 1;
        let (control, mut events) = self.access.start_transfer(client, id, request);
        let progress = events.borrow_and_update().clone();
        self.transfers.push(RunningTransfer {
            progress: progress.clone(),
            upload_directory,
            control,
        });
        self.latest_result = None;
        if !progress.status.is_running() {
            self.update_transfer(progress, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            while events.changed().await.is_ok() {
                let progress = events.borrow_and_update().clone();
                if this
                    .update(cx, |pane, cx| pane.update_transfer(progress, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn update_transfer(&mut self, progress: TransferProgress, cx: &mut Context<Self>) {
        let Some(index) = self
            .transfers
            .iter()
            .position(|running| running.progress.id == progress.id)
        else {
            return;
        };
        if progress.status.is_running() {
            self.transfers[index].progress = progress;
        } else {
            let finished = self.transfers.remove(index);
            if progress.status == TransferStatus::Completed
                && progress.direction == TransferDirection::Upload
                && finished.upload_directory.as_ref() == self.location()
            {
                if self.busy {
                    self.refresh_pending = true;
                } else {
                    self.refresh(cx);
                }
            }
            self.latest_result = Some(progress);
        }
        cx.notify();
    }
}

fn download_name(bytes: &[u8]) -> String {
    let name: String = String::from_utf8_lossy(bytes)
        .chars()
        .map(|char| {
            if char.is_control()
                || matches!(char, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                char
            }
        })
        .collect();
    let name = name.trim_end_matches(['.', ' ']);
    if name.is_empty() {
        "download".into()
    } else {
        let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
        let numbered_device = stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit();
        if numbered_device || matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX") {
            format!("_{name}")
        } else {
            name.to_owned()
        }
    }
}
