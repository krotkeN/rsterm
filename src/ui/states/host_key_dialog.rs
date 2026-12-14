use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use gpui_kit::*;
use rsterm::ssh::runtime::HostKeyChallenge;

use crate::app::{AcceptSshPrompt, CloseOverlay};
use crate::theme::tokens::{RADIUS_SM, SPACE_MD, SPACE_SM};
use crate::ui::{HAIRLINE, components::ActionButton, icon, icon_button, mono, row, tag};

pub(in crate::ui) struct HostKeyVerifyDialog;

impl HostKeyVerifyDialog {
    pub fn element(cx: &App) -> impl IntoElement {
        Self::challenge(None, cx)
    }

    pub fn challenge(challenge: Option<&HostKeyChallenge>, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let endpoint = challenge.map_or_else(
            || "proxmox-home · 192.168.1.10:22".into(),
            |challenge| challenge.endpoint.clone(),
        );
        let algorithm = challenge.map_or_else(
            || "ED25519".into(),
            |challenge| challenge.key.algorithm.clone(),
        );
        let fingerprint = challenge.map_or_else(
            || "SHA256:Qm9K3wT2J8fV4xL6nY1aR7sD5uE0pCzBqHkG2tN8mXA".into(),
            |challenge| challenge.key.fingerprint.clone(),
        );
        super::card(cx)
            .id("HostKeyVerifyDialog")
            .occlude()
            .child(
                row()
                    .gap(SPACE_SM)
                    .child(icon(IconName::KeyRound, theme.warning))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Unknown host fingerprint"),
                    )
                    .child(
                        icon_button("CloseHostKey", IconName::X, theme.secondary_foreground, cx)
                            .tooltip(|window, cx| {
                                Tooltip::new("Reject & Close (Esc)").build(window, cx)
                            })
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(CloseOverlay), cx)
                            }),
                    ),
            )
            .child(
                div().text_color(theme.secondary_foreground).child(
                    "Verify the server fingerprint using a trusted source before connecting.",
                ),
            )
            .child(
                row()
                    .gap(SPACE_SM)
                    .child(mono(cx).flex_1().min_w_0().truncate().child(endpoint))
                    .child(tag(algorithm, cx).h(px(20.0)).px(SPACE_SM)),
            )
            .child(
                row()
                    .id("FingerprintBox")
                    .h(px(40.0))
                    .gap(SPACE_SM)
                    .px(SPACE_MD)
                    .rounded(RADIUS_SM)
                    .bg(theme.background)
                    .border(HAIRLINE)
                    .border_color(theme.border)
                    .child(mono(cx).flex_1().min_w_0().truncate().child(fingerprint))
                    .children(
                        challenge
                            .is_none()
                            .then(|| div().text_color(theme.muted_foreground).child("EXAMPLE")),
                    ),
            )
            .child(
                row()
                    .justify_end()
                    .gap(SPACE_SM)
                    .child(
                        ActionButton::element("Reject", "Reject", false, cx).on_click(
                            |_, window, cx| window.dispatch_action(Box::new(CloseOverlay), cx),
                        ),
                    )
                    .child(
                        ActionButton::element("TrustAndConnect", "Trust & Connect", true, cx)
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(AcceptSshPrompt), cx)
                            }),
                    ),
            )
    }
}
