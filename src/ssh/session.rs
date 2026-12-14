use std::{sync::Arc, time::Duration};

use russh::{Channel, ChannelMsg, client};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{MissedTickBehavior, interval, timeout},
};

use super::{
    client::{Connection, SshError, emit},
    runtime::{ConnectionState, SessionEvent},
    terminal::{Terminal, TerminalCommand, TerminalFrame, TerminalSize},
};

const FRAME_INTERVAL: Duration = Duration::from_millis(8);
const WRITE_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ExitReason {
    Clean,
    Canceled,
}

pub(super) async fn run(
    connection: &Connection,
    events: &mpsc::Sender<SessionEvent>,
    frames: watch::Sender<Option<Arc<TerminalFrame>>>,
    commands: mpsc::Receiver<TerminalCommand>,
    mut sizes: watch::Receiver<TerminalSize>,
    canceled: &mut oneshot::Receiver<()>,
) -> Result<ExitReason, SshError> {
    let size = *sizes.borrow_and_update();
    let (info, (channel, initial_output)) = tokio::select! {
        result = async { Ok::<_, SshError>((connection.info(size).await?, connection.pty(size).await?)) } => result?,
        _ = &mut *canceled => return Ok(ExitReason::Canceled),
    };
    emit(
        events,
        SessionEvent::State(ConnectionState::Connected(info)),
    )
    .await?;

    let mut terminal = Terminal::new(size);
    terminal.feed(&initial_output);
    for reply in terminal.replies() {
        write(&channel, reply.into_bytes()).await?;
    }
    frames.send_replace(Some(Arc::new(terminal.frame())));
    let result = tokio::select! {
        result = transport(channel, events, &frames, commands, sizes, &mut terminal) => result,
        error = track_latency(connection, events) => Err(error),
        _ = canceled => Ok(ExitReason::Canceled),
    };
    frames.send_replace(Some(Arc::new(terminal.frame())));
    result
}

async fn track_latency(connection: &Connection, events: &mpsc::Sender<SessionEvent>) -> SshError {
    let Some(duration) = connection.keepalive else {
        return std::future::pending().await;
    };
    let mut timer = interval(duration);
    timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
    timer.tick().await;
    let mut missed = 0;
    loop {
        timer.tick().await;
        match connection.ping().await {
            Ok(latency) => {
                missed = 0;
                let _ = events.try_send(SessionEvent::Latency(latency));
            }
            Err(error) => {
                missed += 1;
                if missed >= 3 {
                    return error;
                }
            }
        }
    }
}

async fn transport(
    mut channel: Channel<client::Msg>,
    events: &mpsc::Sender<SessionEvent>,
    frames: &watch::Sender<Option<Arc<TerminalFrame>>>,
    mut commands: mpsc::Receiver<TerminalCommand>,
    mut sizes: watch::Receiver<TerminalSize>,
    terminal: &mut Terminal,
) -> Result<ExitReason, SshError> {
    let mut timer = interval(FRAME_INTERVAL);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut dirty = false;
    let mut saw_exit_status = false;
    let reason = loop {
        tokio::select! {
            message = channel.wait() => match message {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    terminal.feed(&data);
                    dirty = true;
                    for reply in terminal.replies() {
                        write(&channel, reply.into_bytes()).await?;
                    }
                }
                Some(ChannelMsg::ExitStatus { .. }) => {
                    saw_exit_status = true;
                }
                Some(ChannelMsg::Eof | ChannelMsg::Close) => break ExitReason::Clean,
                None if saw_exit_status => break ExitReason::Clean,
                None => return Err(SshError::Message("The SSH transport closed unexpectedly.")),
                Some(ChannelMsg::ExitSignal { .. }) => return Err(SshError::Message("The remote shell was terminated by a signal.")),
                _ => {}
            },
            command = commands.recv() => {
                match command {
                    Some(TerminalCommand::Copy) => {
                        if let Some(text) = terminal.copy() { emit(events, SessionEvent::Clipboard(text)).await?; }
                    }
                    Some(TerminalCommand::Scroll(delta)) => {
                        terminal.scroll(delta);
                        dirty = true;
                    }
                    Some(TerminalCommand::Wheel {
                        lines,
                        row,
                        col,
                        modifiers,
                    }) => {
                        let bytes = terminal.wheel(lines, row, col, modifiers);
                        if !bytes.is_empty() {
                            write(&channel, bytes).await?;
                        } else {
                            dirty = true;
                        }
                    }
                    Some(TerminalCommand::Mouse(event)) => {
                        let bytes = terminal.mouse(event);
                        if !bytes.is_empty() {
                            write(&channel, bytes).await?;
                        }
                    }
                    Some(TerminalCommand::SelectStart(point)) => {
                        terminal.select(point, true);
                        dirty = true;
                    }
                    Some(TerminalCommand::SelectUpdate(point)) => {
                        terminal.select(point, false);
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
                    Some(input) => {
                        match terminal.input(input) {
                            Ok(bytes) if !bytes.is_empty() => {
                                write(&channel, bytes).await?;
                                dirty = true;
                            }
                            Ok(_) => {}
                            Err(message) => emit(events, SessionEvent::InputWarning(message)).await?,
                        }
                    }
                    None => break ExitReason::Canceled,
                }
            },
            changed = sizes.changed() => {
                if changed.is_err() { break ExitReason::Canceled; }
                let size = *sizes.borrow_and_update();
                terminal.resize(size);
                channel.window_change(size.cols.into(), size.rows.into(), size.width.into(), size.height.into()).await?;
                dirty = true;
            },
            _ = timer.tick() => {
                dirty |= terminal.flush_sync_timeout();
                if std::mem::take(&mut dirty) {
                    frames.send_replace(Some(Arc::new(terminal.frame())));
                }
            },
        }
    };
    let _ = timeout(Duration::from_secs(1), channel.close()).await;
    Ok(reason)
}

async fn write(channel: &Channel<client::Msg>, bytes: Vec<u8>) -> Result<(), SshError> {
    timeout(WRITE_LIMIT, channel.data_bytes(bytes))
        .await
        .map_err(|_| SshError::Message("The remote shell stopped accepting input."))??;
    Ok(())
}
