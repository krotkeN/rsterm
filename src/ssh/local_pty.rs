use std::{
    env,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{MissedTickBehavior, interval},
};

use super::{
    runtime::{Authentication, ConnectionInfo, ConnectionState, SessionEvent},
    terminal::{
        Terminal, TerminalCommand, TerminalEffects, TerminalFrame, TerminalOptions, TerminalSize,
        local_scrollback_page,
    },
};

const FRAME_INTERVAL: Duration = Duration::from_millis(8);

#[derive(Clone, Debug, Default)]
pub struct LocalShellRequest {
    pub shell: Option<String>,
    pub cwd: Option<PathBuf>,
}

/// Resolves the local shell executable to spawn:
/// 1. Explicit override if non-empty.
/// 2. Windows: `pwsh.exe` -> `powershell.exe` -> `%COMSPEC%` -> `cmd.exe`.
/// 3. Unix: `$SHELL` (if valid) -> `/bin/zsh` -> `/bin/bash` -> `/bin/sh`.
pub fn detect_default_shell(override_shell: Option<&str>) -> String {
    if let Some(custom) = override_shell.map(str::trim).filter(|s| !s.is_empty()) {
        return custom.to_owned();
    }
    #[cfg(windows)]
    {
        for candidate in ["pwsh.exe", "powershell.exe"] {
            if let Some(found) = find_executable_in_path(candidate) {
                return found.to_string_lossy().into_owned();
            }
        }
        if let Ok(comspec) = env::var("COMSPEC") {
            let trimmed = comspec.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        "cmd.exe".to_owned()
    }
    #[cfg(not(windows))]
    {
        if let Ok(shell) = env::var("SHELL") {
            let trimmed = shell.trim();
            if !trimmed.is_empty() && Path::new(trimmed).is_file() {
                return trimmed.to_owned();
            }
        }
        for candidate in ["/bin/zsh", "/bin/bash", "/bin/sh"] {
            if Path::new(candidate).is_file() {
                return candidate.to_owned();
            }
        }
        "/bin/sh".to_owned()
    }
}

pub fn shell_display_name(shell: &str) -> String {
    let trimmed = shell.trim();
    Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("local")
        .to_owned()
}

#[cfg(windows)]
fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

enum LocalExit {
    Eof,
    ProcessExited(Option<u32>),
    Canceled,
}

fn to_pty_size(size: TerminalSize) -> PtySize {
    PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: size.width,
        pixel_height: size.height,
    }
}

pub(super) async fn run(
    request: LocalShellRequest,
    events: &mpsc::Sender<SessionEvent>,
    frames: watch::Sender<Option<Arc<TerminalFrame>>>,
    mut commands: mpsc::Receiver<TerminalCommand>,
    mut sizes: watch::Receiver<TerminalSize>,
    options: TerminalOptions,
    mut canceled: oneshot::Receiver<()>,
) {
    let initial_size = *sizes.borrow_and_update();
    let shell_program = detect_default_shell(request.shell.as_deref());
    let shell_label = shell_display_name(&shell_program);
    let cwd = request
        .cwd
        .filter(|p| p.is_dir())
        .or_else(dirs::home_dir)
        .or_else(|| env::current_dir().ok());

    let spawn_shell = shell_program.clone();
    let spawn_result = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(to_pty_size(initial_size))
            .map_err(|err| format!("Could not open local PTY: {err}"))?;

        let mut cmd = CommandBuilder::new(&spawn_shell);
        if let Some(dir) = cwd {
            cmd.cwd(dir);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| format!("Could not start local shell '{spawn_shell}': {err}"))?;
        // Drop slave immediately so EOF propagates cleanly when child exits.
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| format!("Could not open local PTY reader: {err}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| format!("Could not open local PTY writer: {err}"))?;
        Ok((pair.master, child, reader, writer))
    })
    .await;

    let (master, mut child, mut reader, mut writer) = match spawn_result {
        Ok(Ok(parts)) => parts,
        Ok(Err(message)) => {
            let _ = events
                .send(SessionEvent::State(ConnectionState::Failed(message)))
                .await;
            return;
        }
        Err(_) => {
            let _ = events
                .send(SessionEvent::State(ConnectionState::Failed(
                    "Local shell worker stopped.".into(),
                )))
                .await;
            return;
        }
    };

    let info = ConnectionInfo {
        endpoint: shell_label,
        authentication: Authentication::None,
        latency: Duration::ZERO,
        size: initial_size,
    };
    if events
        .send(SessionEvent::State(ConnectionState::Connected(info)))
        .await
        .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return;
    }

    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    std::thread::Builder::new()
        .name("rsterm-pty-read".into())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .ok();

    let (in_tx, in_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(128);
    std::thread::Builder::new()
        .name("rsterm-pty-write".into())
        .spawn(move || {
            while let Ok(chunk) = in_rx.recv() {
                if writer.write_all(&chunk).is_err() {
                    break;
                }
                let _ = writer.flush();
            }
        })
        .ok();

    let mut killer = child.clone_killer();
    let (exit_tx, mut exit_rx) = oneshot::channel::<Option<u32>>();
    std::thread::Builder::new()
        .name("rsterm-pty-wait".into())
        .spawn(move || {
            let code = child.wait().ok().map(|status| status.exit_code());
            let _ = exit_tx.send(code);
        })
        .ok();

    let mut terminal = Terminal::new_with_options(initial_size, options);
    frames.send_replace(Some(Arc::new(terminal.frame())));

    let mut timer = interval(FRAME_INTERVAL);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut dirty = false;

    let exit_reason = loop {
        tokio::select! {
            chunk = out_rx.recv() => match chunk {
                Some(bytes) => {
                    terminal.feed(&bytes);
                    dirty = true;
                    if !dispatch_effects(&in_tx, events, terminal.drain_effects()).await {
                        break LocalExit::Canceled;
                    }
                }
                None => break LocalExit::Eof,
            },
            command = commands.recv() => match command {
                Some(TerminalCommand::Copy) => {
                    if let Some(text) = terminal.copy()
                        && events.send(SessionEvent::Clipboard(text)).await.is_err()
                    {
                        break LocalExit::Canceled;
                    }
                }
                Some(TerminalCommand::Scroll(delta)) => {
                    terminal.scroll(delta);
                    dirty = true;
                }
                Some(TerminalCommand::ScrollTo(offset)) => {
                    terminal.scroll_to(offset);
                    dirty = true;
                }
                Some(TerminalCommand::PageScroll { up }) => {
                    terminal.scroll_page(up);
                    dirty = true;
                }
                Some(TerminalCommand::ClearScrollback) => {
                    terminal.clear_scrollback();
                    dirty = true;
                }
                Some(TerminalCommand::Wheel { lines, row, col, modifiers }) => {
                    let bytes = terminal.wheel(lines, row, col, modifiers);
                    if !bytes.is_empty() {
                        let _ = in_tx.try_send(bytes);
                    } else {
                        dirty = true;
                    }
                }
                Some(TerminalCommand::Mouse(event)) => {
                    let bytes = terminal.mouse(event);
                    if !bytes.is_empty() {
                        let _ = in_tx.try_send(bytes);
                    }
                }
                Some(TerminalCommand::SelectStart { pos, mode }) => {
                    terminal.select_start(pos, mode);
                    dirty = true;
                }
                Some(TerminalCommand::SelectUpdate(point)) => {
                    terminal.select_update(point);
                    dirty = true;
                }
                Some(TerminalCommand::SelectClear) => {
                    terminal.select_clear();
                    dirty = true;
                }
                Some(TerminalCommand::SearchSet(query)) => {
                    terminal.search_set(query);
                    dirty = true;
                }
                Some(TerminalCommand::SearchStep { forward }) => {
                    terminal.search_step(forward);
                    dirty = true;
                }
                Some(TerminalCommand::SearchClear) => {
                    terminal.search_clear();
                    dirty = true;
                }
                Some(TerminalCommand::ApplyOptions(new_options)) => {
                    terminal.apply_options(new_options);
                    dirty = true;
                }
                Some(input) => {
                    let is_local_page = matches!(
                        &input,
                        TerminalCommand::Key(key)
                            if local_scrollback_page(key, *terminal.mode()).is_some()
                    );
                    match terminal.input(input) {
                        Ok(bytes) if !bytes.is_empty() => {
                            let _ = in_tx.try_send(bytes);
                            dirty = true;
                        }
                        Ok(_) => {
                            if is_local_page {
                                dirty = true;
                            }
                        }
                        Err(message) => {
                            let _ = events.try_send(SessionEvent::InputWarning(message));
                        }
                    }
                }
                None => break LocalExit::Canceled,
            },
            changed = sizes.changed() => {
                if changed.is_err() {
                    break LocalExit::Canceled;
                }
                let next_size = *sizes.borrow_and_update();
                terminal.resize(next_size);
                let _ = master.resize(to_pty_size(next_size));
                dirty = true;
            },
            _ = timer.tick() => {
                dirty |= terminal.flush_sync_timeout();
                if std::mem::take(&mut dirty) {
                    frames.send_replace(Some(Arc::new(terminal.frame())));
                }
            },
            exited = &mut exit_rx => {
                break LocalExit::ProcessExited(exited.ok().flatten());
            },
            _ = &mut canceled => break LocalExit::Canceled,
        }
    };

    drop(in_tx);
    drop(master);

    let final_state = match exit_reason {
        LocalExit::Canceled => {
            let _ = killer.kill();
            ConnectionState::Disconnected
        }
        LocalExit::ProcessExited(code) => {
            // Drain any trailing bytes flushed as ConPTY / PTY closes.
            let drain_deadline = tokio::time::Instant::now() + Duration::from_millis(120);
            while let Ok(Some(bytes)) = tokio::time::timeout_at(drain_deadline, out_rx.recv()).await
            {
                terminal.feed(&bytes);
                let _ = terminal.drain_effects();
            }
            frames.send_replace(Some(Arc::new(terminal.frame())));
            match code {
                Some(c) => ConnectionState::ExitedWithCode(c),
                None => ConnectionState::Exited,
            }
        }
        LocalExit::Eof => {
            frames.send_replace(Some(Arc::new(terminal.frame())));
            let code = tokio::time::timeout(Duration::from_millis(500), &mut exit_rx)
                .await
                .ok()
                .and_then(|res| res.ok())
                .flatten();
            match code {
                Some(c) => ConnectionState::ExitedWithCode(c),
                None => ConnectionState::Exited,
            }
        }
    };
    let _ = events.send(SessionEvent::State(final_state)).await;
}

async fn dispatch_effects(
    in_tx: &std::sync::mpsc::SyncSender<Vec<u8>>,
    events: &mpsc::Sender<SessionEvent>,
    effects: TerminalEffects,
) -> bool {
    for reply in effects.replies {
        let _ = in_tx.try_send(reply.into_bytes());
    }
    if let Some(text) = effects.clipboard_store
        && events.send(SessionEvent::Clipboard(text)).await.is_err()
    {
        return false;
    }
    if let Some(title) = effects.title {
        let _ = events.try_send(SessionEvent::Title(title));
    }
    if effects.bell {
        let _ = events.try_send(SessionEvent::Bell);
    }
    if let Some(path) = effects.remote_cwd {
        let _ = events.try_send(SessionEvent::RemoteCwd(path));
    }
    true
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crate::ssh::{
        runtime::{ConnectionState, SessionEvent, SshRuntime},
        terminal::{TerminalCommand, TerminalSize},
    };

    use super::*;

    #[test]
    fn default_shell_detection_honors_override_and_finds_platform_shell() {
        assert_eq!(
            detect_default_shell(Some("  /custom/shell  ")),
            "/custom/shell"
        );
        let detected = detect_default_shell(None);
        assert!(!detected.trim().is_empty());
        assert!(!shell_display_name(&detected).is_empty());
    }

    #[test]
    fn local_pty_spawns_echoes_resizes_and_reports_clean_exit_code() {
        let runtime = SshRuntime::new(None).unwrap();
        let client = runtime.client(None);
        #[cfg(windows)]
        let shell = Some("cmd.exe".to_owned());
        #[cfg(not(windows))]
        let shell = Some("/bin/sh".to_owned());

        let (control, mut events) = client.start_local(
            LocalShellRequest { shell, cwd: None },
            TerminalSize {
                cols: 80,
                rows: 24,
                width: 640,
                height: 480,
            },
        );

        let deadline = Instant::now() + Duration::from_secs(12);
        let mut connected = false;
        while Instant::now() < deadline && !connected {
            if let Ok(SessionEvent::State(ConnectionState::Connected(_))) =
                events.messages.try_recv()
            {
                connected = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(connected, "local PTY did not report Connected state");

        // Exercise live PTY resize
        control.resize(TerminalSize {
            cols: 100,
            rows: 30,
            width: 800,
            height: 600,
        });

        // Send marker echo and exit 0
        #[cfg(windows)]
        let cmd_bytes = b"echo RSTERM_PTY_OK_42\r\nexit 0\r\n".to_vec();
        #[cfg(not(windows))]
        let cmd_bytes = b"echo RSTERM_PTY_OK_42\nexit 0\n".to_vec();
        assert!(control.command(TerminalCommand::Raw(cmd_bytes)));

        let mut saw_marker = false;
        let mut exit_code = None;
        while Instant::now() < deadline && (!saw_marker || exit_code.is_none()) {
            if let Some(frame) = events.frames.borrow().as_ref() {
                let text: String = frame.cells.iter().map(|cell| cell.ch).collect();
                if text.contains("RSTERM_PTY_OK_42") {
                    saw_marker = true;
                }
            }
            while let Ok(ev) = events.messages.try_recv() {
                if let SessionEvent::State(ConnectionState::ExitedWithCode(code)) = ev {
                    exit_code = Some(code);
                } else if let SessionEvent::State(ConnectionState::Exited) = ev {
                    exit_code = Some(0);
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(saw_marker, "did not observe echoed marker in terminal grid");
        assert_eq!(exit_code, Some(0), "expected clean exit code 0");
    }
}
