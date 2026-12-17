using Avalonia.Controls;
using Avalonia.Input;
using Rsterm.Core;

namespace Rsterm.App.Views;

internal static class Shortcuts
{
    internal static readonly KeyModifiers Primary = OperatingSystem.IsMacOS() ? KeyModifiers.Meta : KeyModifiers.Control;
    internal static string Label(string keys) => OperatingSystem.IsMacOS() ? keys.Replace("Ctrl+", "Cmd+") : keys;
}

public sealed partial class HostsDashboardWindow
{
    // Handle application gestures in the tunnel, before the terminal encodes them as PTY input.
    private void HandleShortcut(object? sender, KeyEventArgs e)
    {
        var primary = Shortcuts.Primary;
        var shifted = primary | KeyModifiers.Shift;
        var mods = e.KeyModifiers;
        if (mods == primary && e.Key == Key.K && PaletteOverlay.IsVisible)
        {
            CloseCommandPalette();
            e.Handled = true;
            return;
        }
        if (AnyOverlayVisible())
            return;

        if (mods == primary && e.Key is Key.K or Key.T)
            OpenCommandPalette();
        else if (mods == shifted && e.Key == Key.T)
            _ = OpenLocalTerminalAsync();
        else if (mods == primary && e.Key == Key.OemComma)
            OpenSettings();
        else if (mods == shifted && e.Key == Key.H)
            NavigateVaultSection(VaultSection.Hosts);
        else if (mods == KeyModifiers.None && e.Key == Key.F5 && activeTerminal is null && activeSection == VaultSection.Hosts && !model.IsBusy)
            _ = model.RefreshCommand.ExecuteAsync(null);
        else if (mods == primary && e.Key == Key.F && activeTerminal is null)
            OpenQuickConnect();
        else if (mods == primary && e.Key is >= Key.D1 and <= Key.D9 && terminals.Count > 0)
        {
            var index = e.Key == Key.D9 ? terminals.Count - 1 : e.Key - Key.D1;
            if (index < terminals.Count)
                ShowTerminal(terminals[index].Workspace);
        }
        else if (terminals.Count > 0 && e.Key == Key.Tab &&
                 mods is KeyModifiers.Control or (KeyModifiers.Control | KeyModifiers.Shift))
            CycleTerminal(mods.HasFlag(KeyModifiers.Shift) ? -1 : 1);
        else if (terminals.Count > 0 && mods == primary && e.Key is Key.PageDown or Key.PageUp)
            CycleTerminal(e.Key == Key.PageDown ? 1 : -1);
        else if (activeTerminal is { } tab)
        {
            // Editing a search field must never close or split the session underneath it.
            if (e.Source is TextBox && e.Key is Key.W or Key.D or Key.B)
                return;
            if (mods == primary && e.Key == Key.W)
                tab.CloseActivePane();
            else if (mods == shifted && e.Key == Key.W)
                CloseTerminal(tab);
            else if (mods == shifted && e.Key == Key.F)
                tab.FocusSearch();
            else if (mods == shifted && e.Key == Key.B)
                tab.ToggleBroadcast();
            else if (mods == shifted && e.Key == Key.E)
                tab.ToggleSftpPanel();
            else if (mods == (OperatingSystem.IsMacOS() ? primary : primary | KeyModifiers.Alt) && e.Key == Key.B)
                tab.ToggleSidePanel();
            else if (mods == shifted && e.Key == Key.D)
                tab.RequestSplit(SplitAxis.Vertical);
            else if (e.Key == Key.D && (mods == (primary | KeyModifiers.Alt) ||
                     (mods == primary && (OperatingSystem.IsMacOS() || cachedSettings?.Settings.CtrlDBehavior != "send_shell_eof"))))
                tab.RequestSplit(SplitAxis.Horizontal);
            else if (tab.HasSplit && mods == KeyModifiers.Alt && e.Key is Key.PageUp or Key.PageDown)
                tab.CyclePane(e.Key == Key.PageDown ? 1 : -1);
            else
                return;
        }
        else if (mods == KeyModifiers.Alt && e.Source is not TextBox &&
                 !SftpSectionPanel.IsKeyboardFocusWithin && e.Key is Key.Left or Key.Right)
        {
            if (e.Key == Key.Left)
                NavigateVaultBack();
            else
                NavigateVaultForward();
        }
        else
            return;

        e.Handled = true;
    }

    private void CycleTerminal(int direction)
    {
        var current = terminals.FindIndex(tab => tab.Workspace == activeTerminal);
        if (current < 0 && direction < 0)
            current = 0;
        ShowTerminal(terminals[(current + direction + terminals.Count) % terminals.Count].Workspace);
    }
}
