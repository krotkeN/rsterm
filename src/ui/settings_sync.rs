use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    checkbox::Checkbox,
    input::{Input, InputState},
    switch::Switch,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::storage::{
    sync_crypto::generate_sync_key,
    sync_transport::{SyncError, validate_webdav_url},
};
use zeroize::Zeroizing;

use crate::theme::metrics::{CONTROL_MD_FONT_SIZE, CONTROL_SM_FONT_SIZE};
use crate::theme::tokens::{RADIUS_MD, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};

use super::{
    HAIRLINE, column,
    components::{ActionButton, ButtonSize, ButtonVariant, ControlStyle as _},
    dot, icon, mono, row, separator,
    settings_modal::{
        SettingsModal, SettingsModalEvent, section_heading, segmented_control, setting_row,
    },
    workspace_main::sync::{SyncRuntimeState, format_last_synced},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SyncJoinMode {
    #[default]
    PairingCode,
    ManualRecovery,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SyncFlow {
    #[default]
    OptedOut,
    Setup,
    Join(SyncJoinMode),
}

pub(super) struct SyncPanelState {
    pub flow: SyncFlow,
    pub runtime: SyncRuntimeState,
    pub last_synced_at_ms: Option<i64>,
    pub url_input: Entity<InputState>,
    pub username_input: Entity<InputState>,
    pub password_input: Entity<InputState>,
    pub pairing_code_input: Entity<InputState>,
    pub pairing_pin_input: Entity<InputState>,
    pub recovery_phrase_input: Entity<InputState>,
    pub setup_entropy: Option<Zeroizing<[u8; 32]>>,
    pub setup_words: Vec<String>,
    pub setup_key_confirmed: bool,
    pub testing_connection: bool,
    pub test_feedback: Option<(SharedString, bool)>,
    pub action_busy: bool,
    pub action_error: Option<SharedString>,
    pub generated_pairing: Option<(Zeroizing<String>, Zeroizing<String>)>,
    pub generating_pairing: bool,
    pub revealed_words: Option<Vec<String>>,
    pub confirm_leave: bool,
}

impl SyncPanelState {
    pub fn new(
        initial_url: &str,
        initial_username: &str,
        runtime: SyncRuntimeState,
        last_synced_at_ms: Option<i64>,
        window: &mut Window,
        cx: &mut Context<SettingsModal>,
    ) -> Self {
        let url_val = initial_url.to_owned();
        let user_val = initial_username.to_owned();
        let url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(url_val)
                .placeholder("https://cloud.example.com/remote.php/dav/files/user/rsterm")
        });
        let username_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(user_val)
                .placeholder("alice")
        });
        let password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("App Password (stored in OS keychain)")
        });
        let pairing_code_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Paste rsterm-sync-v1:… pairing code")
        });
        let pairing_pin_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("6-digit PIN")
        });
        let recovery_phrase_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Enter your 24 space-separated BIP-39 words…")
        });
        Self {
            flow: SyncFlow::OptedOut,
            runtime,
            last_synced_at_ms,
            url_input,
            username_input,
            password_input,
            pairing_code_input,
            pairing_pin_input,
            recovery_phrase_input,
            setup_entropy: None,
            setup_words: Vec::new(),
            setup_key_confirmed: false,
            testing_connection: false,
            test_feedback: None,
            action_busy: false,
            action_error: None,
            generated_pairing: None,
            generating_pairing: false,
            revealed_words: None,
            confirm_leave: false,
        }
    }

    pub fn regenerate_setup_key(&mut self) {
        match generate_sync_key() {
            Ok((entropy, words)) => {
                self.setup_entropy = Some(entropy);
                self.setup_words = words;
                self.setup_key_confirmed = false;
                self.action_error = None;
            }
            Err(err) => {
                self.action_error = Some(err.to_string().into());
            }
        }
    }

    pub fn clear_transient_secrets(&mut self) {
        self.setup_entropy = None;
        self.setup_words.clear();
        self.setup_key_confirmed = false;
        self.generated_pairing = None;
        self.revealed_words = None;
        self.confirm_leave = false;
        self.action_busy = false;
        self.generating_pairing = false;
        self.testing_connection = false;
    }
}

impl SettingsModal {
    pub fn set_sync_runtime(
        &mut self,
        state: SyncRuntimeState,
        last_synced_at_ms: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.sync.runtime = state;
        self.sync.last_synced_at_ms = last_synced_at_ms;
        cx.notify();
    }

    pub fn finish_sync_test_connection(
        &mut self,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.sync.testing_connection = false;
        self.sync.test_feedback = Some(match result {
            Ok(()) => ("WebDAV connection verified.".into(), false),
            Err(err) => (err.into(), true),
        });
        cx.notify();
    }

    pub fn on_sync_chain_activated(&mut self, message: &str, cx: &mut Context<Self>) {
        self.sync.clear_transient_secrets();
        self.sync.flow = SyncFlow::OptedOut;
        self.sync.action_error = None;
        self.sync.test_feedback = None;
        self.status_banner = Some((message.to_owned().into(), false));
        cx.notify();
    }

    pub fn on_sync_chain_left(&mut self, cx: &mut Context<Self>) {
        self.sync.clear_transient_secrets();
        self.sync.flow = SyncFlow::OptedOut;
        self.sync.runtime = SyncRuntimeState::Idle;
        self.sync.last_synced_at_ms = None;
        self.sync.action_error = None;
        self.sync.test_feedback = None;
        self.status_banner = Some((
            "Left sync chain. Local vault data was kept intact and sync credentials were cleared."
                .into(),
            false,
        ));
        cx.notify();
    }

    pub fn finish_generate_pairing(
        &mut self,
        result: Result<(Zeroizing<String>, Zeroizing<String>), String>,
        cx: &mut Context<Self>,
    ) {
        self.sync.generating_pairing = false;
        match result {
            Ok(pair) => {
                self.sync.generated_pairing = Some(pair);
                self.sync.action_error = None;
            }
            Err(err) => {
                self.sync.action_error = Some(err.into());
            }
        }
        cx.notify();
    }

    pub fn finish_reveal_recovery_key(
        &mut self,
        result: Result<Vec<String>, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(words) => {
                self.sync.revealed_words = Some(words);
                self.sync.action_error = None;
            }
            Err(err) => {
                self.sync.action_error = Some(err.into());
            }
        }
        cx.notify();
    }

    pub fn set_sync_action_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.sync.action_busy = false;
        self.sync.generating_pairing = false;
        self.sync.testing_connection = false;
        self.sync.action_error = Some(message.into());
        cx.notify();
    }

    pub(super) fn render_sync(&self, cx: &mut Context<Self>) -> Div {
        if self.settings.sync_enabled {
            self.render_sync_active(cx)
        } else {
            match self.sync.flow {
                SyncFlow::OptedOut => self.render_sync_opted_out(cx),
                SyncFlow::Setup => self.render_sync_setup(cx),
                SyncFlow::Join(mode) => self.render_sync_join(mode, cx),
            }
        }
    }

    fn render_sync_opted_out(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        column()
            .gap(SPACE_MD)
            .child(section_heading("Zero-Knowledge Vault Sync", cx))
            .child(
                column()
                    .w_full()
                    .p(SPACE_LG)
                    .gap(SPACE_MD)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .child(
                        row()
                            .justify_between()
                            .gap(SPACE_SM)
                            .child(
                                row()
                                    .gap(SPACE_SM)
                                    .child(icon(IconName::Shield, theme.primary))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(13.0))
                                            .text_color(theme.foreground)
                                            .child("Local-Only Vault (Sync Disabled)"),
                                    ),
                            )
                            .child(
                                div()
                                    .px(SPACE_SM)
                                    .py(px(2.0))
                                    .rounded(RADIUS_SM)
                                    .border(HAIRLINE)
                                    .border_color(theme.border)
                                    .bg(theme.group_box)
                                    .text_size(px(11.0))
                                    .text_color(theme.secondary_foreground)
                                    .child("Opt-In"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.secondary_foreground)
                            .child(
                                "Vault Sync is off by default and makes zero background network requests. When enabled, hosts, folder defaults, snippets, and port forwards are encrypted locally with XChaCha20-Poly1305 using a 24-word Sync Key before uploading to your own Nextcloud, OpenCloud, or WebDAV folder. Private key files and known_hosts are never synced.",
                            ),
                    )
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .pt(SPACE_XS)
                            .child(
                                ActionButton::styled(
                                    "SyncStartSetup",
                                    "Set Up Sync Chain",
                                    Some(IconName::Plus),
                                    ButtonVariant::Primary,
                                    ButtonSize::Standard,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync.regenerate_setup_key();
                                    this.sync.test_feedback = None;
                                    this.sync.action_error = None;
                                    this.sync.flow = SyncFlow::Setup;
                                    cx.notify();
                                })),
                            )
                            .child(
                                ActionButton::styled(
                                    "SyncStartJoin",
                                    "Join Sync Chain",
                                    Some(IconName::Link2),
                                    ButtonVariant::Secondary,
                                    ButtonSize::Standard,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync.test_feedback = None;
                                    this.sync.action_error = None;
                                    this.sync.flow = SyncFlow::Join(SyncJoinMode::PairingCode);
                                    cx.notify();
                                })),
                            ),
                    ),
            )
    }

    fn render_sync_setup(&self, cx: &mut Context<Self>) -> Div {
        let url_raw = self.sync.url_input.read(cx).value().to_string();
        let url_check = (!url_raw.trim().is_empty()).then(|| validate_webdav_url(&url_raw));
        let url_valid = matches!(url_check, Some(Ok(_)));
        let can_enable = url_valid
            && self.sync.setup_key_confirmed
            && self.sync.setup_entropy.is_some()
            && !self.sync.action_busy;
        let webdav_card = self.render_webdav_fields_card("SyncSetupTest", &url_check, cx);
        let border = cx.theme().border;
        let sidebar_bg = cx.theme().sidebar;
        let fg = cx.theme().foreground;
        let secondary_fg = cx.theme().secondary_foreground;

        column()
            .gap(SPACE_MD)
            .child(
                row()
                    .justify_between()
                    .gap(SPACE_SM)
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(
                                ActionButton::styled(
                                    "SyncSetupBack",
                                    "Back",
                                    Some(IconName::ArrowLeft),
                                    ButtonVariant::Ghost,
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync.clear_transient_secrets();
                                    this.sync.flow = SyncFlow::OptedOut;
                                    this.sync.test_feedback = None;
                                    this.sync.action_error = None;
                                    cx.notify();
                                })),
                            )
                            .child(section_heading("Set Up Sync Chain", cx)),
                    ),
            )
            .child(webdav_card)
            .child(
                column()
                    .w_full()
                    .p(SPACE_MD)
                    .gap(SPACE_SM)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(border)
                    .bg(sidebar_bg)
                    .child(
                        row()
                            .justify_between()
                            .gap(SPACE_SM)
                            .child(
                                column()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(CONTROL_MD_FONT_SIZE)
                                            .text_color(fg)
                                            .child("24-Word Sync Key"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(secondary_fg)
                                            .child("Store this phrase offline. It is the only way to recover your encrypted vault on a new device."),
                                    ),
                            )
                            .child(
                                row()
                                    .gap(SPACE_XS)
                                    .flex_shrink_0()
                                    .child(
                                        ActionButton::styled(
                                            "SyncCopySetupWords",
                                            "Copy Recovery Phrase",
                                            Some(IconName::Copy),
                                            ButtonVariant::Secondary,
                                            ButtonSize::Compact,
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let phrase = this.sync.setup_words.join(" ");
                                            if !phrase.is_empty() {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    phrase,
                                                ));
                                                this.status_banner = Some((
                                                    "Copied 24-word Sync Key to clipboard.".into(),
                                                    false,
                                                ));
                                                cx.notify();
                                            }
                                        })),
                                    )
                                    .child(
                                        ActionButton::styled(
                                            "SyncRegenerateWords",
                                            "New Key",
                                            Some(IconName::RefreshCw),
                                            ButtonVariant::Ghost,
                                            ButtonSize::Compact,
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sync.regenerate_setup_key();
                                            cx.notify();
                                        })),
                                    ),
                            ),
                    )
                    .child(render_word_grid("SetupWordGrid", &self.sync.setup_words, cx))
                    .child(
                        div().pt(SPACE_XS).child(
                            Checkbox::new("SyncSavedKeyConfirm")
                                .checked(self.sync.setup_key_confirmed)
                                .label("I have saved my 24-word Sync Key")
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    this.sync.setup_key_confirmed = *checked;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .children(self.sync.action_error.as_ref().map(|err| {
                inline_notice(err.clone(), true, cx)
            }))
            .child(
                row().justify_end().gap(SPACE_SM).child(
                    ActionButton::styled(
                        "SyncEnableSubmit",
                        if self.sync.action_busy {
                            "Enabling…"
                        } else {
                            "Enable Sync Chain"
                        },
                        Some(IconName::Shield),
                        if can_enable {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Disabled
                        },
                        ButtonSize::Standard,
                        cx,
                    )
                    .when(can_enable, |btn| {
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            let Some(entropy) = this.sync.setup_entropy.clone() else {
                                return;
                            };
                            let url = this.sync.url_input.read(cx).value().trim().to_owned();
                            let username =
                                this.sync.username_input.read(cx).value().trim().to_owned();
                            let password = Zeroizing::new(
                                this.sync.password_input.read(cx).value().to_string(),
                            );
                            this.sync.action_busy = true;
                            this.sync.action_error = None;
                            cx.emit(SettingsModalEvent::SyncEnableChain {
                                url,
                                username,
                                password,
                                entropy,
                            });
                            cx.notify();
                        }))
                    }),
                ),
            )
    }

    fn render_sync_join(&self, mode: SyncJoinMode, cx: &mut Context<Self>) -> Div {
        let url_raw = self.sync.url_input.read(cx).value().to_string();
        let url_check = (!url_raw.trim().is_empty()).then(|| validate_webdav_url(&url_raw));
        let mode_toggle = segmented_control(
            "SyncJoinModeToggle",
            &[
                ("Paste Pairing Code", SyncJoinMode::PairingCode),
                ("Manual 24-Word Recovery", SyncJoinMode::ManualRecovery),
            ],
            mode,
            cx,
            |next_mode, this, _, cx| {
                this.sync.flow = SyncFlow::Join(next_mode);
                this.sync.action_error = None;
                cx.notify();
            },
        );
        let manual_webdav_card = (mode == SyncJoinMode::ManualRecovery)
            .then(|| self.render_webdav_fields_card("SyncJoinTest", &url_check, cx));
        let border = cx.theme().border;
        let sidebar_bg = cx.theme().sidebar;
        let secondary_fg = cx.theme().secondary_foreground;
        let muted_fg = cx.theme().muted_foreground;

        column()
            .gap(SPACE_MD)
            .child(
                row()
                    .justify_between()
                    .gap(SPACE_SM)
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(
                                ActionButton::styled(
                                    "SyncJoinBack",
                                    "Back",
                                    Some(IconName::ArrowLeft),
                                    ButtonVariant::Ghost,
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync.flow = SyncFlow::OptedOut;
                                    this.sync.test_feedback = None;
                                    this.sync.action_error = None;
                                    cx.notify();
                                })),
                            )
                            .child(section_heading("Join Sync Chain", cx)),
                    )
                    .child(mode_toggle),
            )
            .when_else(
                mode == SyncJoinMode::PairingCode,
                |col| {
                    let code_ready = !self
                        .sync
                        .pairing_code_input
                        .read(cx)
                        .value()
                        .trim()
                        .is_empty();
                    let pin_ready = self
                        .sync
                        .pairing_pin_input
                        .read(cx)
                        .value()
                        .trim()
                        .len()
                        >= 6;
                    let can_submit = code_ready && pin_ready && !self.sync.action_busy;
                    col.child(
                        column()
                            .w_full()
                            .p(SPACE_MD)
                            .gap(SPACE_SM)
                            .rounded(RADIUS_MD)
                            .border(HAIRLINE)
                            .border_color(border)
                            .bg(sidebar_bg)
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(secondary_fg)
                                    .child(
                                        "On an already synced device, click Link Another Device in Settings → Sync, then paste the one-time Pairing Code and 6-digit PIN here.",
                                    ),
                            )
                            .child(field_block(
                                "Pairing Code",
                                Input::new(&self.sync.pairing_code_input).control_md(),
                                cx,
                            ))
                            .child(field_block(
                                "6-Digit PIN",
                                div()
                                    .w(px(180.0))
                                    .child(Input::new(&self.sync.pairing_pin_input).control_md()),
                                cx,
                            )),
                    )
                    .children(
                        self.sync
                            .action_error
                            .as_ref()
                            .map(|err| inline_notice(err.clone(), true, cx)),
                    )
                    .child(
                        row().justify_end().child(
                            ActionButton::styled(
                                "SyncJoinPairingSubmit",
                                if self.sync.action_busy {
                                    "Unlocking & Pulling…"
                                } else {
                                    "Join & Pull Vault"
                                },
                                Some(IconName::Download),
                                if can_submit {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Disabled
                                },
                                ButtonSize::Standard,
                                cx,
                            )
                            .when(can_submit, |btn| {
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    let code = this
                                        .sync
                                        .pairing_code_input
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_owned();
                                    let pin = Zeroizing::new(
                                        this.sync
                                            .pairing_pin_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_owned(),
                                    );
                                    this.sync.action_busy = true;
                                    this.sync.action_error = None;
                                    cx.emit(SettingsModalEvent::SyncJoinPairing { code, pin });
                                    cx.notify();
                                }))
                            }),
                        ),
                    )
                },
                |col| {
                    let url_valid = matches!(url_check, Some(Ok(_)));
                    let phrase_ready = self
                        .sync
                        .recovery_phrase_input
                        .read(cx)
                        .value()
                        .split_whitespace()
                        .count()
                        == 24;
                    let can_submit = url_valid && phrase_ready && !self.sync.action_busy;
                    col.children(manual_webdav_card)
                        .child(
                            column()
                                .w_full()
                                .p(SPACE_MD)
                                .gap(SPACE_SM)
                                .rounded(RADIUS_MD)
                                .border(HAIRLINE)
                                .border_color(border)
                                .bg(sidebar_bg)
                                .child(field_block(
                                    "24-Word Recovery Phrase",
                                    Input::new(&self.sync.recovery_phrase_input).control_md(),
                                    cx,
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(muted_fg)
                                        .child(format!(
                                            "{} / 24 words entered",
                                            self.sync
                                                .recovery_phrase_input
                                                .read(cx)
                                                .value()
                                                .split_whitespace()
                                                .count()
                                        )),
                                ),
                        )
                        .children(
                            self.sync
                                .action_error
                                .as_ref()
                                .map(|err| inline_notice(err.clone(), true, cx)),
                        )
                        .child(
                            row().justify_end().child(
                                ActionButton::styled(
                                    "SyncJoinManualSubmit",
                                    if self.sync.action_busy {
                                        "Recovering…"
                                    } else {
                                        "Recover & Pull Vault"
                                    },
                                    Some(IconName::Download),
                                    if can_submit {
                                        ButtonVariant::Primary
                                    } else {
                                        ButtonVariant::Disabled
                                    },
                                    ButtonSize::Standard,
                                    cx,
                                )
                                .when(can_submit, |btn| {
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        let url =
                                            this.sync.url_input.read(cx).value().trim().to_owned();
                                        let username = this
                                            .sync
                                            .username_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_owned();
                                        let password = Zeroizing::new(
                                            this.sync.password_input.read(cx).value().to_string(),
                                        );
                                        let phrase = Zeroizing::new(
                                            this.sync
                                                .recovery_phrase_input
                                                .read(cx)
                                                .value()
                                                .to_string(),
                                        );
                                        this.sync.action_busy = true;
                                        this.sync.action_error = None;
                                        cx.emit(SettingsModalEvent::SyncJoinManual {
                                            url,
                                            username,
                                            password,
                                            phrase,
                                        });
                                        cx.notify();
                                    }))
                                }),
                            ),
                        )
                },
            )
    }

    fn render_webdav_fields_card(
        &self,
        test_button_id: &'static str,
        url_check: &Option<Result<rsterm::storage::sync_transport::WebDavUrlInfo, SyncError>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let can_test = matches!(url_check, Some(Ok(_))) && !self.sync.testing_connection;

        column()
            .w_full()
            .p(SPACE_MD)
            .gap(SPACE_SM)
            .rounded(RADIUS_MD)
            .border(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(field_block(
                "WebDAV Folder URL",
                Input::new(&self.sync.url_input).control_md(),
                cx,
            ))
            .children(match url_check {
                Some(Ok(info)) if info.is_local_http => Some(
                    row()
                        .gap(SPACE_XS)
                        .child(icon(IconName::TriangleAlert, theme.warning).size(px(14.0)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.0))
                                .text_color(theme.warning)
                                .child("Using unencrypted HTTP on localhost/LAN. Vault blobs remain end-to-end encrypted."),
                        ),
                ),
                Some(Err(err)) => Some(
                    row()
                        .gap(SPACE_XS)
                        .child(icon(IconName::TriangleAlert, theme.danger).size(px(14.0)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.0))
                                .text_color(theme.danger)
                                .child(err.to_string()),
                        ),
                ),
                _ => None,
            })
            .child(
                row()
                    .w_full()
                    .gap(SPACE_SM)
                    .child(div().flex_1().min_w_0().child(field_block(
                        "Username",
                        Input::new(&self.sync.username_input).control_md(),
                        cx,
                    )))
                    .child(div().flex_1().min_w_0().child(field_block(
                        "App Password",
                        Input::new(&self.sync.password_input).control_md(),
                        cx,
                    ))),
            )
            .child(
                row()
                    .pt(SPACE_XS)
                    .justify_between()
                    .gap(SPACE_SM)
                    .child(
                        ActionButton::styled(
                            test_button_id,
                            if self.sync.testing_connection {
                                "Testing…"
                            } else {
                                "Test Connection"
                            },
                            Some(IconName::Plug),
                            if can_test {
                                ButtonVariant::Secondary
                            } else {
                                ButtonVariant::Disabled
                            },
                            ButtonSize::Compact,
                            cx,
                        )
                        .when(can_test, |btn| {
                            btn.on_click(cx.listener(|this, _, _, cx| {
                                let url = this.sync.url_input.read(cx).value().trim().to_owned();
                                let username =
                                    this.sync.username_input.read(cx).value().trim().to_owned();
                                let password = Zeroizing::new(
                                    this.sync.password_input.read(cx).value().to_string(),
                                );
                                this.sync.testing_connection = true;
                                this.sync.test_feedback = None;
                                cx.emit(SettingsModalEvent::SyncTestConnection {
                                    url,
                                    username,
                                    password,
                                });
                                cx.notify();
                            }))
                        }),
                    )
                    .children(self.sync.test_feedback.as_ref().map(|(msg, is_err)| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(if *is_err {
                                theme.danger
                            } else {
                                theme.success
                            })
                            .child(msg.clone())
                    })),
            )
    }

    fn render_sync_active(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let syncing = matches!(self.sync.runtime, SyncRuntimeState::Syncing);
        let badge_color = match &self.sync.runtime {
            SyncRuntimeState::Synced { .. } => theme.success,
            SyncRuntimeState::Syncing => theme.primary,
            SyncRuntimeState::Error(_) => theme.danger,
            SyncRuntimeState::Idle => theme.muted_foreground,
        };
        let last_synced_text = format_last_synced(self.sync.last_synced_at_ms);
        let is_local_http =
            validate_webdav_url(&self.settings.webdav_url).is_ok_and(|info| info.is_local_http);

        column()
            .gap(SPACE_MD)
            .child(section_heading("Active Sync Chain", cx))
            .child(
                column()
                    .w_full()
                    .p(SPACE_MD)
                    .gap(SPACE_SM)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .child(
                        row()
                            .justify_between()
                            .gap(SPACE_SM)
                            .child(
                                row()
                                    .gap(SPACE_SM)
                                    .child(dot(badge_color))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(13.0))
                                            .text_color(theme.foreground)
                                            .child(self.sync.runtime.badge_label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(theme.secondary_foreground)
                                            .child(format!("• Last synced: {last_synced_text}")),
                                    ),
                            )
                            .child(
                                div()
                                    .px(SPACE_SM)
                                    .py(px(2.0))
                                    .rounded(RADIUS_SM)
                                    .border(HAIRLINE)
                                    .border_color(theme.border)
                                    .bg(theme.group_box)
                                    .text_size(px(11.0))
                                    .text_color(theme.secondary_foreground)
                                    .child("WebDAV • E2EE"),
                            ),
                    )
                    .child(
                        mono(cx)
                            .w_full()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.secondary_foreground)
                            .child(if self.settings.webdav_username.is_empty() {
                                self.settings.webdav_url.clone()
                            } else {
                                format!(
                                    "{} @ {}",
                                    self.settings.webdav_username, self.settings.webdav_url
                                )
                            }),
                    )
                    .when(is_local_http, |col| {
                        col.child(
                            row()
                                .gap(SPACE_XS)
                                .child(icon(IconName::TriangleAlert, theme.warning).size(px(13.0)))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.warning)
                                        .child("Connected over local/LAN HTTP. Blob contents remain end-to-end encrypted."),
                                ),
                        )
                    })
                    .children(self.sync.runtime.error_message().map(|err| {
                        inline_notice(err.to_owned().into(), true, cx)
                    }))
                    .children(self.sync.action_error.as_ref().map(|err| {
                        inline_notice(err.clone(), true, cx)
                    }))
                    .children(self.sync.test_feedback.as_ref().map(|(msg, is_err)| {
                        inline_notice(msg.clone(), *is_err, cx)
                    }))
                    .child(
                        row()
                            .pt(SPACE_XS)
                            .gap(SPACE_XS)
                            .flex_wrap()
                            .child(
                                ActionButton::styled(
                                    "SyncNowButton",
                                    if syncing { "Syncing…" } else { "Sync Now" },
                                    Some(IconName::RefreshCw),
                                    if syncing {
                                        ButtonVariant::Disabled
                                    } else {
                                        ButtonVariant::Primary
                                    },
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .when(!syncing, |btn| {
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.sync.action_error = None;
                                        cx.emit(SettingsModalEvent::SyncNow);
                                        cx.notify();
                                    }))
                                }),
                            )
                            .child(
                                ActionButton::styled(
                                    "SyncTestActiveButton",
                                    if self.sync.testing_connection {
                                        "Testing…"
                                    } else {
                                        "Test Connection"
                                    },
                                    Some(IconName::Plug),
                                    if self.sync.testing_connection {
                                        ButtonVariant::Disabled
                                    } else {
                                        ButtonVariant::Secondary
                                    },
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .when(!self.sync.testing_connection, |btn| {
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.sync.testing_connection = true;
                                        this.sync.test_feedback = None;
                                        cx.emit(SettingsModalEvent::SyncTestActiveConnection);
                                        cx.notify();
                                    }))
                                }),
                            )
                            .child(
                                ActionButton::styled(
                                    "SyncLinkAnotherDevice",
                                    if self.sync.generating_pairing {
                                        "Generating…"
                                    } else {
                                        "Link Another Device"
                                    },
                                    Some(IconName::Link2),
                                    if self.sync.generating_pairing {
                                        ButtonVariant::Disabled
                                    } else {
                                        ButtonVariant::Secondary
                                    },
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .when(!self.sync.generating_pairing, |btn| {
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.sync.generating_pairing = true;
                                        this.sync.action_error = None;
                                        cx.emit(SettingsModalEvent::SyncGeneratePairing);
                                        cx.notify();
                                    }))
                                }),
                            )
                            .child(
                                ActionButton::styled(
                                    "SyncRevealRecoveryKey",
                                    if self.sync.revealed_words.is_some() {
                                        "Hide 24-Word Key"
                                    } else {
                                        "Reveal 24-Word Key"
                                    },
                                    Some(if self.sync.revealed_words.is_some() {
                                        IconName::EyeOff
                                    } else {
                                        IconName::KeyRound
                                    }),
                                    ButtonVariant::Ghost,
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.sync.revealed_words.is_some() {
                                        this.sync.revealed_words = None;
                                        cx.notify();
                                    } else {
                                        cx.emit(SettingsModalEvent::SyncRevealRecoveryKey);
                                    }
                                })),
                            ),
                    ),
            )
            .children(self.sync.generated_pairing.as_ref().map(|(code, pin)| {
                let formatted_pin = if pin.len() == 6 {
                    format!("{} {}", &pin[..3], &pin[3..])
                } else {
                    pin.to_string()
                };
                let preview = if code.len() > 54 {
                    format!("{}…{}", &code[..32], &code[code.len() - 12..])
                } else {
                    code.to_string()
                };
                column()
                    .w_full()
                    .p(SPACE_MD)
                    .gap(SPACE_SM)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.ring)
                    .bg(theme.sidebar)
                    .child(
                        row()
                            .justify_between()
                            .gap(SPACE_SM)
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(CONTROL_MD_FONT_SIZE)
                                    .text_color(theme.foreground)
                                    .child("One-Time Device Pairing"),
                            )
                            .child(
                                ActionButton::styled(
                                    "SyncDismissPairing",
                                    "Dismiss",
                                    Some(IconName::X),
                                    ButtonVariant::Ghost,
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync.generated_pairing = None;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        row()
                            .gap(SPACE_LG)
                            .child(
                                column()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.secondary_foreground)
                                            .child("6-Digit PIN"),
                                    )
                                    .child(
                                        mono(cx)
                                            .px(SPACE_MD)
                                            .py(SPACE_XS)
                                            .rounded(RADIUS_SM)
                                            .border(HAIRLINE)
                                            .border_color(theme.border)
                                            .bg(theme.group_box)
                                            .text_size(px(20.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.primary)
                                            .child(formatted_pin),
                                    ),
                            )
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(SPACE_XS)
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.secondary_foreground)
                                            .child("Encrypted Pairing Code"),
                                    )
                                    .child(
                                        mono(cx)
                                            .w_full()
                                            .truncate()
                                            .px(SPACE_SM)
                                            .py(SPACE_XS)
                                            .rounded(RADIUS_SM)
                                            .border(HAIRLINE)
                                            .border_color(theme.border)
                                            .bg(theme.group_box)
                                            .text_size(px(11.0))
                                            .text_color(theme.foreground)
                                            .child(preview),
                                    )
                                    .child(
                                        row()
                                            .gap(SPACE_XS)
                                            .child(
                                                ActionButton::styled(
                                                    "SyncCopyPairingCode",
                                                    "Copy Pairing Code",
                                                    Some(IconName::Copy),
                                                    ButtonVariant::Primary,
                                                    ButtonSize::Compact,
                                                    cx,
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some((code, _)) =
                                                        &this.sync.generated_pairing
                                                    {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                code.to_string(),
                                                            ),
                                                        );
                                                        this.status_banner = Some((
                                                            "Copied encrypted Pairing Code to clipboard."
                                                                .into(),
                                                            false,
                                                        ));
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .child(
                                                ActionButton::styled(
                                                    "SyncCopyPairingPin",
                                                    "Copy PIN",
                                                    Some(IconName::Copy),
                                                    ButtonVariant::Secondary,
                                                    ButtonSize::Compact,
                                                    cx,
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some((_, pin)) =
                                                        &this.sync.generated_pairing
                                                    {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                pin.to_string(),
                                                            ),
                                                        );
                                                        this.status_banner = Some((
                                                            "Copied 6-digit pairing PIN to clipboard."
                                                                .into(),
                                                            false,
                                                        ));
                                                        cx.notify();
                                                    }
                                                })),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        row()
                            .gap(SPACE_XS)
                            .child(icon(IconName::TriangleAlert, theme.warning).size(px(13.0)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.0))
                                    .text_color(theme.warning)
                                    .child("Send the Pairing Code and 6-digit PIN over separate channels. Anyone with both can access your synced vault."),
                            ),
                    )
            }))
            .children(self.sync.revealed_words.as_ref().map(|words| {
                column()
                    .w_full()
                    .p(SPACE_MD)
                    .gap(SPACE_SM)
                    .rounded(RADIUS_MD)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .child(
                        row()
                            .justify_between()
                            .gap(SPACE_SM)
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(CONTROL_MD_FONT_SIZE)
                                    .text_color(theme.foreground)
                                    .child("24-Word Sync Key"),
                            )
                            .child(
                                ActionButton::styled(
                                    "SyncCopyRevealedWords",
                                    "Copy Recovery Phrase",
                                    Some(IconName::Copy),
                                    ButtonVariant::Secondary,
                                    ButtonSize::Compact,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(words) = &this.sync.revealed_words {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            words.join(" "),
                                        ));
                                        this.status_banner = Some((
                                            "Copied 24-word Sync Key to clipboard.".into(),
                                            false,
                                        ));
                                        cx.notify();
                                    }
                                })),
                            ),
                    )
                    .child(render_word_grid("RevealedWordGrid", words, cx))
            }))
            .child(separator(cx))
            .child(setting_row(
                "Sync App Settings",
                "Sync themes, fonts, terminal preferences, and layout options (excludes local editor command, window bounds, and sync transport settings).",
                Switch::new("SettingsSyncIncludeSettings")
                    .checked(self.settings.sync_include_settings)
                    .accessibility_label("Sync App Settings")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.sync_include_settings = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Include Saved Passwords (Opt-In)",
                "Encrypt and sync saved host passwords and key passphrases. Private key files and known_hosts are never synced.",
                Switch::new("SettingsSyncIncludeSecrets")
                    .checked(self.settings.sync_include_secrets)
                    .accessibility_label("Include Saved Passwords")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.sync_include_secrets = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(setting_row(
                "Auto-Sync on Launch & Changes",
                "Sync automatically on startup and ~2.5 seconds after editing hosts, folders, snippets, or port forwards.",
                Switch::new("SettingsSyncAuto")
                    .checked(self.settings.sync_auto)
                    .accessibility_label("Auto-Sync on Launch & Changes")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.update_settings(cx, |s| s.sync_auto = *checked);
                    })),
                cx,
            ))
            .child(separator(cx))
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .gap(SPACE_MD)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(CONTROL_MD_FONT_SIZE)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child("Leave Sync Chain"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.secondary_foreground)
                                    .child(if self.sync.confirm_leave {
                                        "Local hosts, folders, snippets, and forwards stay intact. Sync credentials will be removed from your OS keychain."
                                    } else {
                                        "Disconnect this device from WebDAV sync without deleting any local vault records."
                                    }),
                            ),
                    )
                    .child(
                        row().gap(SPACE_XS).flex_shrink_0().when_else(
                            self.sync.confirm_leave,
                            |bar| {
                                bar.child(
                                    ActionButton::styled(
                                        "SyncCancelLeave",
                                        "Cancel",
                                        None,
                                        ButtonVariant::Secondary,
                                        ButtonSize::Compact,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync.confirm_leave = false;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    ActionButton::styled(
                                        "SyncConfirmLeave",
                                        "Confirm Leave",
                                        Some(IconName::Trash),
                                        ButtonVariant::Danger,
                                        ButtonSize::Compact,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync.confirm_leave = false;
                                        cx.emit(SettingsModalEvent::SyncLeaveChain);
                                        cx.notify();
                                    })),
                                )
                            },
                            |bar| {
                                bar.child(
                                    ActionButton::styled(
                                        "SyncRequestLeave",
                                        "Leave Sync Chain",
                                        None,
                                        ButtonVariant::Danger,
                                        ButtonSize::Compact,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync.confirm_leave = true;
                                        cx.notify();
                                    })),
                                )
                            },
                        ),
                    ),
            )
    }
}

fn field_block(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
    column()
        .w_full()
        .gap(px(4.0))
        .child(
            div()
                .text_size(CONTROL_SM_FONT_SIZE)
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(label),
        )
        .child(control)
}

fn inline_notice(message: SharedString, is_error: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let color = if is_error {
        theme.danger
    } else {
        theme.success
    };
    row()
        .w_full()
        .px(SPACE_SM)
        .py(SPACE_XS)
        .gap(SPACE_XS)
        .rounded(RADIUS_SM)
        .border(HAIRLINE)
        .border_color(color.opacity(0.4))
        .bg(theme.group_box)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .text_color(color)
                .child(message),
        )
}

/// Renders 24 BIP-39 words in a clean 4×6 numbered monospace grid.
fn render_word_grid(id_prefix: &'static str, words: &[String], cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    column()
        .id(id_prefix)
        .w_full()
        .gap(SPACE_XS)
        .children((0..6).map(|row_idx| {
            row().w_full().gap(SPACE_XS).children((0..4).map(|col_idx| {
                let word_idx = row_idx * 4 + col_idx;
                let word = words.get(word_idx).map(String::as_str).unwrap_or("—");
                row()
                    .flex_1()
                    .min_w_0()
                    .px(SPACE_SM)
                    .py(px(5.0))
                    .gap(SPACE_XS)
                    .rounded(RADIUS_SM)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(
                        mono(cx)
                            .text_size(px(10.0))
                            .text_color(theme.muted_foreground)
                            .child(format!("{:02}.", word_idx + 1)),
                    )
                    .child(
                        mono(cx)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.foreground)
                            .child(word.to_owned()),
                    )
            }))
        }))
}
