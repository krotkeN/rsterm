mod view;

use std::path::PathBuf;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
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
    sort: SftpSort,
    show_hidden: bool,
    selected: Option<RemotePath>,
    edit: Option<InlineEdit>,
    error: Option<String>,
    online: bool,
    busy: bool,
    picker_open: bool,
    refresh_pending: bool,
    transfers: Vec<RunningTransfer>,
    latest_result: Option<TransferProgress>,
    next_transfer: u64,
    scroll: ScrollHandle,
}

impl SftpPane {
    pub fn new(access: SftpAccess) -> Self {
        Self {
            access,
            client: None,
            listing: None,
            last_path: None,
            sort: SftpSort::default(),
            show_hidden: false,
            selected: None,
            edit: None,
            error: None,
            online: false,
            busy: false,
            picker_open: false,
            refresh_pending: false,
            transfers: Vec::new(),
            latest_result: None,
            next_transfer: 1,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn reattach(&mut self, access: SftpAccess, cx: &mut Context<Self>) {
        self.access = access;
        self.client = None;
        self.error = None;
        self.busy = false;
        cx.notify();
    }

    pub fn set_online(&mut self, online: bool, cx: &mut Context<Self>) {
        self.online = online;
        if !online {
            self.client = None;
            self.listing = None;
            self.edit = None;
            self.selected = None;
            self.error = None;
            self.refresh_pending = false;
            self.transfers.clear();
            self.latest_result = None;
        }
        cx.notify();
    }

    pub fn open_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.listing.is_none() && self.error.is_none() {
            let path = self.last_path.clone();
            self.load(path, cx);
        }
    }

    fn location(&self) -> Option<&RemotePath> {
        self.listing.as_ref().map(|listing| &listing.path)
    }

    fn load(&mut self, path: Option<RemotePath>, cx: &mut Context<Self>) {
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
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.busy = false;
                if !pane.online {
                    return;
                }
                match result {
                    Ok(Ok((client, mut listing))) => {
                        pane.client = Some(client);
                        if pane.location() != Some(&listing.path) {
                            pane.selected = None;
                            pane.scroll.set_offset(Point::default());
                        } else if let Some(selected) = &pane.selected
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
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(self.location().cloned(), cx);
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.client = None;
        self.refresh(cx);
    }

    fn refresh_if_pending(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.refresh_pending) {
            self.refresh(cx);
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
        match entry.kind {
            SftpKind::Directory => self.load(Some(entry.path), cx),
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
                    Ok(Ok(true)) => pane.load(Some(entry.path), cx),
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
        let enter = cx.subscribe_in(&input, window, |pane, _, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                pane.submit_edit(cx);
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

    fn submit_edit(&mut self, cx: &mut Context<Self>) {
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
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.busy = false;
                if !pane.online {
                    return;
                }
                match result {
                    Ok(Ok(())) => {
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
