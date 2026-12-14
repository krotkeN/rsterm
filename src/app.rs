use gpui_kit::*;

pub const WORKSPACE_CONTEXT: &str = "WorkspaceMain";
pub const QUICK_CONNECT_CONTEXT: &str = "QuickConnectPalette";

actions!(
    workspace,
    [
        ToggleHostSidebar,
        ToggleSftpPane,
        ToggleQuickConnect,
        PreviousQuickConnectResult,
        NextQuickConnectResult,
        CompleteQuickConnect,
        ToggleTheme,
        AddHost,
        ImportSshConfig,
        EditHost,
        CloseOverlay,
        CloseSession,
        ShowHostKeyPreview,
    ]
);

pub fn bind_keys(cx: &mut App) {
    macro_rules! shortcut {
        ($key:literal) => {
            if cfg!(target_os = "macos") {
                concat!("cmd-", $key)
            } else {
                concat!("ctrl-", $key)
            }
        };
    }
    let context = Some(WORKSPACE_CONTEXT);
    let palette_input = Some("QuickConnectPalette > Input");
    cx.bind_keys([
        KeyBinding::new(shortcut!("b"), ToggleHostSidebar, context),
        KeyBinding::new(shortcut!("shift-e"), ToggleSftpPane, context),
        KeyBinding::new(shortcut!("k"), ToggleQuickConnect, context),
        KeyBinding::new(shortcut!("t"), ToggleQuickConnect, context),
        KeyBinding::new(shortcut!("n"), AddHost, context),
        KeyBinding::new(shortcut!("shift-l"), ToggleTheme, context),
        KeyBinding::new(shortcut!("shift-h"), EditHost, context),
        KeyBinding::new(shortcut!("w"), CloseSession, context),
        KeyBinding::new("escape", CloseOverlay, context),
        KeyBinding::new("up", PreviousQuickConnectResult, palette_input),
        KeyBinding::new("down", NextQuickConnectResult, palette_input),
        KeyBinding::new("tab", CompleteQuickConnect, palette_input),
    ]);
}
