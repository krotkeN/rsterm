use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use rsterm::{
    domain::settings::AppSettings,
    storage::{
        sync_crypto::{
            DerivedSyncKeys, PairingPayload, decode_pairing_code, encode_pairing_code,
            entropy_to_words, generate_pairing_pin, parse_sync_phrase,
        },
        sync_merge::merge_sync_payloads,
        sync_transport::{SyncCycleInput, SyncTransport, run_sync_cycle, validate_webdav_url},
        webdav::WebDavTransport,
    },
};
use zeroize::Zeroizing;

use crate::theme;

use super::{Overlay, WorkspaceMain};

const AUTO_SYNC_DEBOUNCE: Duration = Duration::from_millis(2_500);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::ui) enum SyncRuntimeState {
    #[default]
    Idle,
    Syncing,
    Synced {
        at_ms: i64,
    },
    Error(String),
}

impl SyncRuntimeState {
    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Syncing => "Syncing…",
            Self::Synced { .. } => "Synced",
            Self::Error(_) => "Sync Error",
        }
    }

    pub fn error_message(&self) -> Option<&str> {
        match self {
            Self::Error(msg) => Some(msg.as_str()),
            _ => None,
        }
    }
}

pub(in crate::ui) fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .clamp(1, i64::MAX as u128) as i64
}

pub(in crate::ui) fn format_last_synced(ts_ms: Option<i64>) -> String {
    let Some(ts) = ts_ms else {
        return "Never synced".into();
    };
    let now = now_epoch_ms();
    let delta_secs = now.saturating_sub(ts) / 1_000;
    if delta_secs < 10 {
        "Just now".into()
    } else if delta_secs < 60 {
        format!("{delta_secs}s ago")
    } else if delta_secs < 3_600 {
        format!("{}m ago", delta_secs / 60)
    } else if delta_secs < 86_400 {
        format!("{}h ago", delta_secs / 3_600)
    } else {
        format!("{}d ago", delta_secs / 86_400)
    }
}

impl WorkspaceMain {
    pub(super) fn push_sync_state_to_modal(&self, cx: &mut Context<Self>) {
        if let Overlay::Settings { modal, .. } = &self.overlay {
            let state = self.sync_state.clone();
            let last_synced = self.last_synced_at_ms;
            modal.update(cx, |modal, cx| {
                modal.set_sync_runtime(state, last_synced, cx);
            });
        }
    }

    pub(super) fn schedule_debounced_sync(&mut self, cx: &mut Context<Self>) {
        if self.states_preview || !self.settings.sync_enabled || !self.settings.sync_auto {
            self.sync_debounce_task = None;
            return;
        }
        self.sync_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTO_SYNC_DEBOUNCE).await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.sync_debounce_task = None;
                workspace.trigger_sync_now(cx);
            });
        }));
    }

    pub(super) fn trigger_sync_now(&mut self, cx: &mut Context<Self>) {
        if self.states_preview || !self.settings.sync_enabled || self.sync_in_flight {
            return;
        }
        let url = self.settings.webdav_url.clone();
        let username = self.settings.webdav_username.clone();
        let include_settings = self.settings.sync_include_settings;
        let include_secrets = self.settings.sync_include_secrets;
        if url.trim().is_empty() {
            self.sync_state = SyncRuntimeState::Error("WebDAV URL is not configured.".into());
            self.push_sync_state_to_modal(cx);
            cx.notify();
            return;
        }

        self.sync_in_flight = true;
        self.sync_state = SyncRuntimeState::Syncing;
        self.push_sync_state_to_modal(cx);
        cx.notify();

        let worker = self.worker.clone();
        let tokio_handle = self.ssh.tokio_handle();
        let now_ms = now_epoch_ms();

        cx.spawn(async move |this, cx| {
            // Step 1: Export local snapshot + read sync credentials from OS keychain on VaultWorker
            let prep = worker
                .request(move |vault| {
                    let meta = vault.sync_metadata().map_err(|e| e.to_string())?;
                    let entropy = vault
                        .load_sync_entropy()
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| {
                            "Sync Key is missing from the OS keychain. Re-join or leave the sync chain."
                                .to_owned()
                        })?;
                    let password = vault
                        .load_sync_webdav_password()
                        .map_err(|e| e.to_string())?
                        .unwrap_or_else(|| Zeroizing::new(String::new()));
                    let local_payload = vault
                        .export_sync_payload(include_settings, include_secrets, now_ms)
                        .map_err(|e| e.to_string())?;
                    Ok((meta.device_id, entropy, password, local_payload))
                })
                .await;

            let (device_id, entropy, password, local_payload) = match prep {
                Ok(data) => data,
                Err(error) => {
                    let _ = this.update(cx, |workspace, cx| {
                        workspace.sync_in_flight = false;
                        workspace.sync_state = SyncRuntimeState::Error(error);
                        workspace.push_sync_state_to_modal(cx);
                        cx.notify();
                    });
                    return;
                }
            };

            // Step 2: Execute async WebDAV pull -> decrypt -> merge -> encrypt -> push on Tokio
            let remote_result = tokio_handle
                .spawn(async move {
                    let keys = DerivedSyncKeys::from_entropy(&entropy).map_err(|e| e.to_string())?;
                    let transport = WebDavTransport::new(&url, username, password)
                        .map_err(|e| e.to_string())?;
                    run_sync_cycle(
                        &transport,
                        &keys,
                        SyncCycleInput {
                            device_id,
                            local_payload,
                            include_secrets,
                            now_ms,
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| format!("Sync task stopped unexpectedly: {e}"))
                .and_then(|res| res);

            let cycle_output = match remote_result {
                Ok(out) => out,
                Err(error) => {
                    let _ = this.update(cx, |workspace, cx| {
                        workspace.sync_in_flight = false;
                        workspace.sync_state = SyncRuntimeState::Error(error);
                        workspace.push_sync_state_to_modal(cx);
                        cx.notify();
                    });
                    return;
                }
            };

            // Step 3: Atomically re-merge with latest local state (protects concurrent edits) & apply
            let merged_payload = cycle_output.merged_payload;
            let new_etag = cycle_output.new_remote_etag.clone();
            let synced_at_ms = cycle_output.synced_at_ms;
            let apply_res = worker
                .request(move |vault| {
                    let latest_local = vault
                        .export_sync_payload(include_settings, include_secrets, synced_at_ms)
                        .map_err(|e| e.to_string())?;
                    let final_merged = merge_sync_payloads(
                        &latest_local,
                        &merged_payload,
                        include_secrets,
                        synced_at_ms,
                    );
                    let updated_settings = vault
                        .apply_sync_payload(&final_merged, include_settings, include_secrets)
                        .map_err(|e| e.to_string())?;
                    vault
                        .save_sync_metadata(new_etag.as_deref(), Some(synced_at_ms))
                        .map_err(|e| e.to_string())?;
                    let snapshot = vault.snapshot().map_err(|e| e.to_string())?;
                    Ok((snapshot, updated_settings))
                })
                .await;

            let _ = this.update(cx, |workspace, cx| {
                workspace.sync_in_flight = false;
                match apply_res {
                    Ok((snapshot, updated_settings)) => {
                        workspace.replace_snapshot(Ok(snapshot));
                        workspace.last_synced_at_ms = Some(synced_at_ms);
                        workspace.sync_state = SyncRuntimeState::Synced { at_ms: synced_at_ms };
                        if let Some(next_settings) = updated_settings {
                            workspace.apply_synced_settings_in_place(next_settings, cx);
                        }
                    }
                    Err(error) => {
                        workspace.sync_state = SyncRuntimeState::Error(error);
                    }
                }
                workspace.push_sync_state_to_modal(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_synced_settings_in_place(&mut self, next: AppSettings, cx: &mut Context<Self>) {
        let next = next.normalized();
        let theme_changed = self.settings.theme != next.theme
            || self.settings.ui_theme_id != next.ui_theme_id
            || self.settings.custom_themes != next.custom_themes
            || self.settings.ui_font_family != next.ui_font_family
            || (self.settings.ui_font_size - next.ui_font_size).abs() > f32::EPSILON
            || self.settings.terminal_font_family != next.terminal_font_family;
        self.settings = next;
        if theme_changed {
            theme::apply_settings(&self.settings, &self.system_fonts, cx);
        }
        self.ssh
            .set_keepalive_seconds(self.settings.keepalive_seconds);
        let term_options = rsterm::ssh::terminal::TerminalOptions::from(&self.settings);
        self.ssh.set_terminal_options(term_options);
    }

    pub(super) fn sync_test_connection(
        &mut self,
        url: String,
        username: String,
        password: Zeroizing<String>,
        cx: &mut Context<Self>,
    ) {
        let tokio_handle = self.ssh.tokio_handle();
        cx.spawn(async move |this, cx| {
            let result = tokio_handle
                .spawn(async move {
                    let transport = WebDavTransport::new(&url, username, password)
                        .map_err(|e| e.to_string())?;
                    transport.test_connection().await.map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| format!("Connection test stopped: {e}"))
                .and_then(|res| res);

            let _ = this.update(cx, |workspace, cx| {
                if let Overlay::Settings { modal, .. } = &workspace.overlay {
                    modal.update(cx, |modal, cx| {
                        modal.finish_sync_test_connection(result, cx);
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_test_active_connection(&mut self, cx: &mut Context<Self>) {
        let url = self.settings.webdav_url.clone();
        let username = self.settings.webdav_username.clone();
        let worker = self.worker.clone();
        let tokio_handle = self.ssh.tokio_handle();
        cx.spawn(async move |this, cx| {
            let password_res = worker
                .request(|vault| {
                    vault
                        .load_sync_webdav_password()
                        .map_err(|e| e.to_string())
                        .map(|opt| opt.unwrap_or_else(|| Zeroizing::new(String::new())))
                })
                .await;
            let result = match password_res {
                Ok(password) => tokio_handle
                    .spawn(async move {
                        let transport = WebDavTransport::new(&url, username, password)
                            .map_err(|e| e.to_string())?;
                        transport.test_connection().await.map_err(|e| e.to_string())
                    })
                    .await
                    .map_err(|e| format!("Connection test stopped: {e}"))
                    .and_then(|res| res),
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |workspace, cx| {
                if let Overlay::Settings { modal, .. } = &workspace.overlay {
                    modal.update(cx, |modal, cx| {
                        modal.finish_sync_test_connection(result, cx);
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_enable_chain(
        &mut self,
        url: String,
        username: String,
        password: Zeroizing<String>,
        entropy: Zeroizing<[u8; 32]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let info = match validate_webdav_url(&url) {
            Ok(info) => info,
            Err(err) => {
                self.notify_modal_sync_error(err.to_string(), cx);
                return;
            }
        };
        let normalized_url = info.normalized_url;
        let clean_user = username.trim().to_owned();
        let worker = self.worker.clone();

        cx.spawn_in(window, async move |this, cx| {
            let saved = worker
                .request(move |vault| {
                    vault
                        .save_sync_credentials(&entropy, &password)
                        .map_err(|e| e.to_string())?;
                    vault.clear_sync_metadata().map_err(|e| e.to_string())?;
                    Ok(())
                })
                .await;

            let _ = this.update_in(cx, |workspace, window, cx| match saved {
                Ok(()) => {
                    let mut next = workspace.settings.clone();
                    next.sync_enabled = true;
                    next.webdav_url = normalized_url;
                    next.webdav_username = clean_user;
                    workspace.last_synced_at_ms = None;
                    workspace.sync_state = SyncRuntimeState::Idle;
                    workspace.apply_settings(next, true, window, cx);
                    if let Overlay::Settings { modal, .. } = &workspace.overlay {
                        modal.update(cx, |modal, cx| {
                            modal.on_sync_chain_activated(
                                "Sync chain enabled. Running initial sync…",
                                cx,
                            );
                        });
                    }
                    workspace.trigger_sync_now(cx);
                }
                Err(err) => {
                    workspace.notify_modal_sync_error(err, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_join_pairing(
        &mut self,
        code: String,
        pin: Zeroizing<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worker = self.worker.clone();
        cx.spawn_in(window, async move |this, cx| {
            // Argon2id decryption runs off the UI thread.
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    let payload = decode_pairing_code(&code, &pin).map_err(|e| e.to_string())?;
                    let info =
                        validate_webdav_url(&payload.webdav_url).map_err(|e| e.to_string())?;
                    let entropy = payload.decode_entropy().map_err(|e| e.to_string())?;
                    Ok::<_, String>((
                        info.normalized_url,
                        payload.username.trim().to_owned(),
                        Zeroizing::new(payload.app_password.clone()),
                        entropy,
                    ))
                })
                .await;

            let (url, username, password, entropy) = match decoded {
                Ok(v) => v,
                Err(err) => {
                    let _ = this.update(cx, |workspace, cx| {
                        workspace.notify_modal_sync_error(err, cx);
                    });
                    return;
                }
            };

            let saved = worker
                .request(move |vault| {
                    vault
                        .save_sync_credentials(&entropy, &password)
                        .map_err(|e| e.to_string())?;
                    vault.clear_sync_metadata().map_err(|e| e.to_string())?;
                    Ok(())
                })
                .await;

            let _ = this.update_in(cx, |workspace, window, cx| match saved {
                Ok(()) => {
                    let mut next = workspace.settings.clone();
                    next.sync_enabled = true;
                    next.webdav_url = url;
                    next.webdav_username = username;
                    workspace.last_synced_at_ms = None;
                    workspace.sync_state = SyncRuntimeState::Idle;
                    workspace.apply_settings(next, true, window, cx);
                    if let Overlay::Settings { modal, .. } = &workspace.overlay {
                        modal.update(cx, |modal, cx| {
                            modal.on_sync_chain_activated(
                                "Joined sync chain via Pairing Code. Pulling vault…",
                                cx,
                            );
                        });
                    }
                    workspace.trigger_sync_now(cx);
                }
                Err(err) => {
                    workspace.notify_modal_sync_error(err, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_join_manual(
        &mut self,
        url: String,
        username: String,
        password: Zeroizing<String>,
        phrase: Zeroizing<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let info = match validate_webdav_url(&url) {
            Ok(info) => info,
            Err(err) => {
                self.notify_modal_sync_error(err.to_string(), cx);
                return;
            }
        };
        let entropy = match parse_sync_phrase(&phrase) {
            Ok(e) => e,
            Err(err) => {
                self.notify_modal_sync_error(err.to_string(), cx);
                return;
            }
        };
        self.sync_enable_chain(info.normalized_url, username, password, entropy, window, cx);
    }

    pub(super) fn sync_generate_pairing(&mut self, cx: &mut Context<Self>) {
        let url = self.settings.webdav_url.clone();
        let username = self.settings.webdav_username.clone();
        let worker = self.worker.clone();

        cx.spawn(async move |this, cx| {
            let creds = worker
                .request(|vault| {
                    let entropy = vault
                        .load_sync_entropy()
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| "Sync Key not found in OS keychain.".to_owned())?;
                    let password = vault
                        .load_sync_webdav_password()
                        .map_err(|e| e.to_string())?
                        .unwrap_or_else(|| Zeroizing::new(String::new()));
                    Ok((entropy, password))
                })
                .await;

            let result = match creds {
                Ok((entropy, password)) => {
                    cx.background_executor()
                        .spawn(async move {
                            let pin = generate_pairing_pin().map_err(|e| e.to_string())?;
                            let payload = PairingPayload::new_webdav(
                                url,
                                username,
                                password.to_string(),
                                &entropy,
                            );
                            let code =
                                encode_pairing_code(&payload, &pin).map_err(|e| e.to_string())?;
                            Ok::<_, String>((code, pin))
                        })
                        .await
                }
                Err(err) => Err(err),
            };

            let _ = this.update(cx, |workspace, cx| {
                if let Overlay::Settings { modal, .. } = &workspace.overlay {
                    modal.update(cx, |modal, cx| {
                        modal.finish_generate_pairing(result, cx);
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_reveal_recovery_key(&mut self, cx: &mut Context<Self>) {
        let worker = self.worker.clone();
        cx.spawn(async move |this, cx| {
            let result = worker
                .request(|vault| {
                    let entropy = vault
                        .load_sync_entropy()
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| "Sync Key not found in OS keychain.".to_owned())?;
                    entropy_to_words(&entropy).map_err(|e| e.to_string())
                })
                .await;

            let _ = this.update(cx, |workspace, cx| {
                if let Overlay::Settings { modal, .. } = &workspace.overlay {
                    modal.update(cx, |modal, cx| {
                        modal.finish_reveal_recovery_key(result, cx);
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_leave_chain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_debounce_task = None;
        let worker = self.worker.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = worker
                .request(|vault| {
                    vault.clear_sync_credentials().map_err(|e| e.to_string())?;
                    vault.clear_sync_metadata().map_err(|e| e.to_string())?;
                    Ok(())
                })
                .await;

            let _ = this.update_in(cx, |workspace, window, cx| match res {
                Ok(()) => {
                    let mut next = workspace.settings.clone();
                    next.clear_sync_config();
                    workspace.last_synced_at_ms = None;
                    workspace.sync_state = SyncRuntimeState::Idle;
                    workspace.apply_settings(next, true, window, cx);
                    if let Overlay::Settings { modal, .. } = &workspace.overlay {
                        modal.update(cx, |modal, cx| {
                            modal.on_sync_chain_left(cx);
                        });
                    }
                    cx.notify();
                }
                Err(err) => {
                    workspace.notify_modal_sync_error(err, cx);
                }
            });
        })
        .detach();
    }

    fn notify_modal_sync_error(&self, message: String, cx: &mut Context<Self>) {
        if let Overlay::Settings { modal, .. } = &self.overlay {
            modal.update(cx, |modal, cx| {
                modal.set_sync_action_error(message, cx);
            });
        }
    }
}
