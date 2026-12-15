use gpui_kit::*;
use rsterm::domain::navigation::HistoryDirection;

pub fn mouse_history(button: MouseButton) -> Option<HistoryDirection> {
    match button {
        MouseButton::Navigate(NavigationDirection::Back) => Some(HistoryDirection::Back),
        MouseButton::Navigate(NavigationDirection::Forward) => Some(HistoryDirection::Forward),
        _ => None,
    }
}

pub const WORKSPACE_CONTEXT: &str = "WorkspaceMain";
pub const QUICK_CONNECT_CONTEXT: &str = "QuickConnectPalette";
pub const HOST_SIDEBAR_CONTEXT: &str = "HostSidebar";
pub const HOSTS_PAGE_CONTEXT: &str = "HostsPage";
pub const TERMINAL_CONTEXT: &str = "SshTerminal";
pub const TERMINAL_SEARCH_CONTEXT: &str = "TerminalSearch";

actions!(
    workspace,
    [
        OpenHostsPage,
        ClearHostsSearch,
        HostsPagePrevious,
        HostsPageNext,
        HostsPageConnect,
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
        EditFailedAuth,
        CloseOverlay,
        CloseSession,
        NextSession,
        PreviousSession,
        TerminalTab,
        TerminalBackTab,
        TerminalInterrupt,
        SplitHorizontal,
        SplitVertical,
        ToggleBroadcastInput,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
        TerminalEof,
        ShowHostKeyPreview,
        ConnectSelectedHost,
        AcceptSshPrompt,
        TerminalCopy,
        TerminalPaste,
        ToggleTerminalSearch,
        SearchNext,
        SearchPrev,
        CloseTerminalSearch,
        TerminalZoomIn,
        TerminalZoomOut,
        TerminalZoomReset,
        ReconnectActivePane,
        OpenSettings,
        TerminalCtrlD,
        NavigateBack,
        NavigateForward,
        SftpPreviousRow,
        SftpNextRow,
        SftpOpenRow,
        SftpParent,
        SftpRename,
        SftpDelete,
        SftpEditLocally,
        SftpCancelEdit,
    ]
);

pub fn bind_keys(cx: &mut App) {
    crate::ui::bind_context_menu_keys(cx);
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
    let outside_terminal = Some("WorkspaceMain && !SshTerminal");
    let workspace_shortcut = if cfg!(target_os = "macos") {
        context
    } else {
        outside_terminal
    };
    let palette_input = Some("QuickConnectPalette > Input");
    cx.bind_keys([
        KeyBinding::new(
            "alt-left",
            NavigateBack,
            Some("(WorkspaceMain || WorkspaceOverlay) && !SshTerminal"),
        ),
        KeyBinding::new(
            "alt-right",
            NavigateForward,
            Some("(WorkspaceMain || WorkspaceOverlay) && !SshTerminal"),
        ),
        KeyBinding::new("up", SftpPreviousRow, Some("SftpPane && !Input")),
        KeyBinding::new("down", SftpNextRow, Some("SftpPane && !Input")),
        KeyBinding::new("enter", SftpOpenRow, Some("SftpPane && !Input")),
        KeyBinding::new("backspace", SftpParent, Some("SftpPane && !Input")),
        KeyBinding::new("f2", SftpRename, Some("SftpPane && !Input")),
        KeyBinding::new("delete", SftpDelete, Some("SftpPane && !Input")),
        KeyBinding::new("e", SftpEditLocally, Some("SftpPane && !Input")),
        KeyBinding::new("escape", SftpCancelEdit, Some("SftpPane")),
        KeyBinding::new(shortcut!("b"), ToggleHostSidebar, workspace_shortcut),
        KeyBinding::new(shortcut!("shift-b"), ToggleBroadcastInput, context),
        KeyBinding::new(shortcut!("shift-e"), ToggleSftpPane, context),
        KeyBinding::new(shortcut!("k"), ToggleQuickConnect, workspace_shortcut),
        KeyBinding::new(shortcut!("t"), ToggleQuickConnect, workspace_shortcut),
        KeyBinding::new(shortcut!("n"), AddHost, workspace_shortcut),
        KeyBinding::new(shortcut!("shift-l"), ToggleTheme, context),
        KeyBinding::new(shortcut!("shift-h"), OpenHostsPage, context),
        KeyBinding::new(shortcut!("alt-e"), EditHost, context),
        KeyBinding::new(shortcut!(","), OpenSettings, context),
        KeyBinding::new(shortcut!("w"), CloseSession, context),
        KeyBinding::new("escape", ClearHostsSearch, Some("HostsPage")),
        KeyBinding::new("up", HostsPagePrevious, Some("HostsPage")),
        KeyBinding::new("down", HostsPageNext, Some("HostsPage")),
        KeyBinding::new("enter", HostsPageConnect, Some("HostsPage && !Input")),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-d"
            } else {
                "ctrl-alt-h"
            },
            SplitHorizontal,
            Some(TERMINAL_CONTEXT),
        ),
        KeyBinding::new("ctrl-d", TerminalCtrlD, Some(TERMINAL_CONTEXT)),
        KeyBinding::new(shortcut!("shift-d"), SplitVertical, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("alt-shift-left", FocusPaneLeft, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("alt-shift-right", FocusPaneRight, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("alt-shift-up", FocusPaneUp, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("alt-shift-down", FocusPaneDown, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("ctrl-alt-d", TerminalEof, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("escape", CloseOverlay, Some("WorkspaceOverlay")),
        KeyBinding::new("ctrl-tab", NextSession, context),
        KeyBinding::new("ctrl-shift-tab", PreviousSession, context),
        KeyBinding::new("tab", TerminalTab, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("shift-tab", TerminalBackTab, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("ctrl-c", TerminalInterrupt, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("up", PreviousQuickConnectResult, palette_input),
        KeyBinding::new("down", NextQuickConnectResult, palette_input),
        KeyBinding::new("tab", CompleteQuickConnect, palette_input),
        KeyBinding::new("enter", ConnectSelectedHost, Some(HOST_SIDEBAR_CONTEXT)),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-shift-f"
            },
            ToggleTerminalSearch,
            context,
        ),
        KeyBinding::new("f3", SearchNext, Some(TERMINAL_SEARCH_CONTEXT)),
        KeyBinding::new("shift-f3", SearchPrev, Some(TERMINAL_SEARCH_CONTEXT)),
        KeyBinding::new("escape", CloseTerminalSearch, Some(TERMINAL_SEARCH_CONTEXT)),
        KeyBinding::new(shortcut!("="), TerminalZoomIn, context),
        KeyBinding::new(shortcut!("+"), TerminalZoomIn, context),
        KeyBinding::new(shortcut!("-"), TerminalZoomOut, context),
        KeyBinding::new(shortcut!("0"), TerminalZoomReset, context),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-r"
            } else {
                "ctrl-shift-r"
            },
            ReconnectActivePane,
            context,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-shift-c"
            },
            TerminalCopy,
            Some(TERMINAL_CONTEXT),
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-v"
            } else {
                "ctrl-shift-v"
            },
            TerminalPaste,
            Some(TERMINAL_CONTEXT),
        ),
    ]);
    if !cfg!(target_os = "macos") {
        // A focused SSH shell receives the unshifted Ctrl chords.
        let terminal = Some(TERMINAL_CONTEXT);
        cx.bind_keys([
            KeyBinding::new("ctrl-alt-b", ToggleHostSidebar, terminal),
            KeyBinding::new("ctrl-shift-k", ToggleQuickConnect, terminal),
            KeyBinding::new("ctrl-shift-t", ToggleQuickConnect, terminal),
            KeyBinding::new("ctrl-shift-n", AddHost, terminal),
            KeyBinding::new("ctrl-shift-w", CloseSession, terminal),
        ]);
    }
}
