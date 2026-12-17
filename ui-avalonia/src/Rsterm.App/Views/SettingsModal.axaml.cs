using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class SettingsModal : UserControl
{
    private sealed record Option(string Value, string Label)
    {
        public override string ToString() => Label;
    }

    private static readonly Option[] DecorationOptions =
    [
        new("automatic", "Automatic"),
        new("system", "System"),
        new("integrated", "Integrated"),
    ];

    private static readonly Option[] StartupOptions =
    [
        new("hosts_page", "Hosts Dashboard"),
        new("workspace", "Active Terminal Workspace"),
        new("restore_last", "Restore Last View"),
    ];

    private static readonly Option[] HostNavOptions =
    [
        new("both", "Hosts Tab + Workspace Sidebar"),
        new("hosts_tab_only", "Hosts Tab Only"),
        new("sidebar_only", "Sidebar Only"),
    ];

    private static readonly Option[] LayoutOptions =
    [
        new("grid", "Grid Cards"),
        new("list", "Compact List"),
    ];

    private static readonly Option[] SortOptions =
    [
        new("name", "Name (A–Z)"),
        new("recent", "Most Recent"),
        new("folder", "Folder"),
    ];

    private static readonly Option[] CursorOptions =
    [
        new("block", "Block"),
        new("beam", "Beam (I-bar)"),
        new("underline", "Underline"),
    ];

    private static readonly Option[] SftpActionOptions =
    [
        new("download", "Download to local disk"),
        new("edit_locally", "Edit locally (auto-upload on save)"),
    ];

    private static readonly (string Action, string Keys)[] ShortcutRows =
    [
        ("Open Command Palette / Quick Connect", Shortcuts.Label("Ctrl+K")),
        ("New tab via Quick Connect", Shortcuts.Label("Ctrl+T")),
        ("Find saved hosts on dashboard", Shortcuts.Label("Ctrl+F")),
        ("Open Local Terminal", Shortcuts.Label("Ctrl+Shift+T")),
        ("Open Settings", Shortcuts.Label("Ctrl+,")),
        ("Switch to Hosts Dashboard", Shortcuts.Label("Ctrl+Shift+H")),
        ("Next / previous session", "Ctrl+Tab / Ctrl+Shift+Tab"),
        ("Next / previous session", Shortcuts.Label("Ctrl+PgDn / Ctrl+PgUp")),
        ("Select session by position / last", Shortcuts.Label("Ctrl+1…8 / Ctrl+9")),
        ("Close pane or single-pane tab", Shortcuts.Label("Ctrl+W")),
        ("Close whole tab", Shortcuts.Label("Ctrl+Shift+W / Middle-click")),
        ("Next / previous pane", "Alt+PgDn / Alt+PgUp"),
        ("Toggle Hosts and Snippets panel", OperatingSystem.IsMacOS() ? "Cmd+B" : "Ctrl+Alt+B"),
        ("Toggle SFTP panel", Shortcuts.Label("Ctrl+Shift+E")),
        ("Copy / paste in terminal", OperatingSystem.IsMacOS() ? "Cmd+C / Cmd+V" : "Ctrl+Shift+C / Ctrl+Shift+V"),
        ("Split Terminal Horizontally (Left / Right)", OperatingSystem.IsMacOS() ? "Cmd+D" : "Ctrl+Alt+D or Ctrl+D unless sent to shell"),
        ("Split Terminal Vertically (Top / Bottom)", Shortcuts.Label("Ctrl+Shift+D")),
        ("Toggle Live Broadcast Input", Shortcuts.Label("Ctrl+Shift+B")),
        ("Search Terminal Scrollback", Shortcuts.Label("Ctrl+Shift+F")),
        ("Terminal Zoom In / Out / Reset", Shortcuts.Label("Ctrl+= / Ctrl+- / Ctrl+0")),
        ("Navigate Vault History Back / Forward", "Alt+Left / Alt+Right"),
        ("Connect / split focused host", Shortcuts.Label("Enter / Ctrl+Enter")),
        ("Edit focused host", "F2"),
        ("SFTP open / rename / refresh", "Enter / F2 / F5"),
        ("SFTP parent folder", "Backspace / Alt+Up"),
        ("Close Active Drawer or Modal", "Esc"),
    ];

    private SettingsBundleDto bundle = new(new AppSettingsDto(), []);
    private string selectedThemeMode = "dark"; // "dark" | "light" | "system"

    public event Action? Closed;
    public event Action<SettingsBundleDto>? SettingsSaved;
    public event Action<SyncStatusDto, bool>? SyncStateChanged; // bool = vaultDataMayHaveChanged

    public SettingsModal()
    {
        InitializeComponent();
        LinuxAppearance.IsVisible = OperatingSystem.IsLinux();
        LinuxDecorationsCombo.ItemsSource = DecorationOptions;
        StartupViewCombo.ItemsSource = StartupOptions;
        HostNavCombo.ItemsSource = HostNavOptions;
        HostsLayoutCombo.ItemsSource = LayoutOptions;
        HostsSortCombo.ItemsSource = SortOptions;
        CursorStyleCombo.ItemsSource = CursorOptions;
        SftpDoubleClickCombo.ItemsSource = SftpActionOptions;
        PopulateShortcuts();
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                args.Handled = true;
                CloseModal();
            }
        };
    }

    internal void Open(SettingsBundleDto current, string initialCategory = "General")
    {
        bundle = current;
        var s = bundle.Settings;
        StatusText.IsVisible = false;
        BackupStatus.IsVisible = false;
        ClearSensitiveSyncFields();

        DefaultPortBox.Text = s.DefaultSshPort.ToString();
        ConfirmCloseTabCheck.IsChecked = s.ConfirmCloseActiveTab;

        SelectOption(StartupViewCombo, StartupOptions, s.StartupView);
        SelectOption(HostNavCombo, HostNavOptions, s.HostNavigationMode);
        SelectOption(HostsLayoutCombo, LayoutOptions, s.HostsPageLayout);
        SelectOption(HostsSortCombo, SortOptions, s.HostsPageSort);

        SelectOption(LinuxDecorationsCombo, DecorationOptions, s.LinuxDecorations);
        DesktopFontCheck.IsChecked = s.LinuxUseDesktopFont;
        SetThemeMode(s.UsesSystemTheme(LinuxAppearance.IsVisible) ? "system" : (s.Theme == "light" ? "light" : "dark"));
        var themeOptions = new List<Option> { new("", "Follow App Theme") };
        foreach (var t in bundle.AvailableThemes)
            themeOptions.Add(new(t.Id, $"{t.Name} ({t.Appearance})"));
        TerminalThemeCombo.ItemsSource = themeOptions;
        var themeIdx = string.IsNullOrWhiteSpace(s.TerminalThemeId)
            ? 0
            : themeOptions.FindIndex(o => string.Equals(o.Value, s.TerminalThemeId, StringComparison.OrdinalIgnoreCase));
        TerminalThemeCombo.SelectedIndex = themeIdx >= 0 ? themeIdx : 0;
        UiFontSizeBox.Text = s.UiFontSize.ToString("0.#");

        TermFontFamilyBox.Text = s.TerminalFontFamily;
        TermFontSizeBox.Text = s.FontSize.ToString("0.#");
        TermLineHeightBox.Text = s.TerminalLineHeight.ToString("0.##");
        ScrollbackBox.Text = s.ScrollbackLines.ToString();
        SelectOption(CursorStyleCombo, CursorOptions, s.CursorStyle);
        LocalShellOverrideBox.Text = s.LocalShellOverride;
        ShellEofCheck.IsVisible = !OperatingSystem.IsMacOS();
        ShellEofCheck.IsChecked = s.CtrlDBehavior == "send_shell_eof";
        CopyOnSelectCheck.IsChecked = s.CopyOnSelect;
        RightClickPasteCheck.IsChecked = s.RightClickPaste;
        Osc52Check.IsChecked = s.Osc52Clipboard == "allow_write";

        KeepaliveBox.Text = s.KeepaliveSeconds.ToString();
        SelectOption(SftpDoubleClickCombo, SftpActionOptions, s.SftpDoubleClickAction);
        SftpEditorBox.Text = s.SftpEditorCommand;
        SftpHiddenCheck.IsChecked = s.SftpShowHidden;
        Osc7FollowCheck.IsChecked = s.Osc7FollowSftp;

        ShowCategory(initialCategory);
        var selected = initialCategory switch
        {
            "Sync" => CatSync,
            "Appearance" => CatAppearance,
            _ => CatGeneral,
        };
        selected.Focus();
    }

    private static void SelectOption(ComboBox combo, Option[] options, string value)
    {
        var idx = Array.FindIndex(options, o => string.Equals(o.Value, value, StringComparison.OrdinalIgnoreCase));
        combo.SelectedIndex = idx >= 0 ? idx : 0;
    }

    private void PopulateShortcuts()
    {
        ShortcutsList.Children.Clear();
        foreach (var (action, keys) in ShortcutRows)
        {
            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 12 };
            var label = new TextBlock { Text = action, TextWrapping = TextWrapping.Wrap, VerticalAlignment = VerticalAlignment.Center };
            var pill = new Border
            {
                Padding = new Thickness(8, 3),
                CornerRadius = new CornerRadius(6),
                BorderThickness = new Thickness(1),
                Child = new TextBlock { Text = keys, Classes = { "shortcut" } },
            };
            pill[!Border.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface_elevated.Brush");
            pill[!Border.BorderBrushProperty] = new DynamicResourceExtension("borders/default.Brush");
            Grid.SetColumn(pill, 1);
            grid.Children.Add(label);
            grid.Children.Add(pill);
            ShortcutsList.Children.Add(new Border { Classes = { "list-row" }, Child = grid });
        }
    }

    private void ShowCategory(string category)
    {
        if (category != "Sync")
            HideSensitiveSyncSecrets();

        CategoryHeading.Text = category;
        CatGeneral.Classes.Set("selected", category == "General");
        CatWorkspace.Classes.Set("selected", category == "Workspace");
        CatAppearance.Classes.Set("selected", category == "Appearance");
        CatTerminal.Classes.Set("selected", category == "Terminal");
        CatSshSftp.Classes.Set("selected", category == "SSH & SFTP");
        CatSync.Classes.Set("selected", category == "Sync");
        CatShortcuts.Classes.Set("selected", category == "Shortcuts");

        PanelGeneral.IsVisible = category == "General";
        PanelWorkspace.IsVisible = category == "Workspace";
        PanelAppearance.IsVisible = category == "Appearance";
        PanelTerminal.IsVisible = category == "Terminal";
        PanelSshSftp.IsVisible = category == "SSH & SFTP";
        PanelSync.IsVisible = category == "Sync";
        PanelShortcuts.IsVisible = category == "Shortcuts";

        var isSync = category == "Sync";
        SaveSettingsButton.IsVisible = !isSync;
        CancelButton.Content = isSync ? "Close" : "Cancel";

        if (isSync)
            _ = RefreshSyncStatusViewAsync();
    }

    private void SelectGeneral(object? sender, RoutedEventArgs e) => ShowCategory("General");
    private void SelectWorkspace(object? sender, RoutedEventArgs e) => ShowCategory("Workspace");
    private void SelectAppearance(object? sender, RoutedEventArgs e) => ShowCategory("Appearance");
    private void SelectTerminal(object? sender, RoutedEventArgs e) => ShowCategory("Terminal");
    private void SelectSshSftp(object? sender, RoutedEventArgs e) => ShowCategory("SSH & SFTP");
    private void SelectSync(object? sender, RoutedEventArgs e) => ShowCategory("Sync");
    private void SelectShortcuts(object? sender, RoutedEventArgs e) => ShowCategory("Shortcuts");

    private void SetThemeMode(string mode)
    {
        selectedThemeMode = mode;
        ThemeDarkBtn.Classes.Set("selected", mode == "dark");
        ThemeLightBtn.Classes.Set("selected", mode == "light");
        ThemeSystemBtn.Classes.Set("selected", mode == "system");
    }

    private void SelectDarkTheme(object? sender, RoutedEventArgs e) => SetThemeMode("dark");
    private void SelectLightTheme(object? sender, RoutedEventArgs e) => SetThemeMode("light");
    private void SelectSystemTheme(object? sender, RoutedEventArgs e) => SetThemeMode("system");

    private async void ExportSettingsClicked(object? sender, RoutedEventArgs e)
    {
        BackupStatus.IsVisible = false;
        var top = TopLevel.GetTopLevel(this);
        if (top?.StorageProvider is not { } storage)
            return;
        var file = await storage.SaveFilePickerAsync(new FilePickerSaveOptions
        {
            Title = "Export rsterm Settings JSON",
            SuggestedFileName = "rsterm-settings.json",
            DefaultExtension = "json",
        });
        if (file is null)
            return;
        try
        {
            using var vault = VaultClient.Open();
            var json = vault.ExportSettingsJson();
            await using var stream = await file.OpenWriteAsync();
            await using var writer = new StreamWriter(stream);
            await writer.WriteAsync(json);
            BackupStatus.Text = $"Exported secret-free settings to {file.Name}.";
            BackupStatus.IsVisible = true;
        }
        catch (Exception error)
        {
            BackupStatus.Text = error.Message;
            BackupStatus.IsVisible = true;
        }
    }

    private async void ImportSettingsClicked(object? sender, RoutedEventArgs e)
    {
        BackupStatus.IsVisible = false;
        var top = TopLevel.GetTopLevel(this);
        if (top?.StorageProvider is not { } storage)
            return;
        var files = await storage.OpenFilePickerAsync(new FilePickerOpenOptions
        {
            Title = "Import rsterm Settings JSON",
            AllowMultiple = false,
        });
        var file = files.FirstOrDefault();
        if (file is null)
            return;
        try
        {
            await using var stream = await file.OpenReadAsync();
            using var reader = new StreamReader(stream);
            var json = await reader.ReadToEndAsync();
            using var vault = VaultClient.Open();
            vault.ImportSettingsJson(json);
            var reloaded = vault.GetSettings();
            Open(reloaded);
            BackupStatus.Text = $"Imported settings from {file.Name}.";
            BackupStatus.IsVisible = true;
            SettingsSaved?.Invoke(reloaded);
        }
        catch (Exception error)
        {
            BackupStatus.Text = error.Message;
            BackupStatus.IsVisible = true;
        }
    }

    private void SaveClicked(object? sender, RoutedEventArgs e)
    {
        StatusText.IsVisible = false;
        if (!ushort.TryParse(DefaultPortBox.Text?.Trim(), out var defaultPort) || defaultPort == 0)
        {
            ShowError("Default SSH port must be between 1 and 65535.");
            return;
        }
        if (!float.TryParse(UiFontSizeBox.Text?.Trim(), out var uiSize))
        {
            ShowError("Enter a valid UI font size.");
            return;
        }
        if (!float.TryParse(TermFontSizeBox.Text?.Trim(), out var termSize))
        {
            ShowError("Enter a valid terminal font size.");
            return;
        }
        if (!float.TryParse(TermLineHeightBox.Text?.Trim(), out var lineHeight))
        {
            ShowError("Enter a valid terminal line height.");
            return;
        }
        if (!int.TryParse(ScrollbackBox.Text?.Trim(), out var scrollback))
        {
            ShowError("Enter a valid scrollback line count.");
            return;
        }
        if (!ulong.TryParse(KeepaliveBox.Text?.Trim(), out var keepalive))
        {
            ShowError("Enter a valid keepalive interval in seconds.");
            return;
        }

        var s = bundle.Settings;
        s.DefaultSshPort = defaultPort;
        s.ConfirmCloseActiveTab = ConfirmCloseTabCheck.IsChecked == true;
        s.StartupView = (StartupViewCombo.SelectedItem as Option)?.Value ?? "hosts_page";
        s.HostNavigationMode = (HostNavCombo.SelectedItem as Option)?.Value ?? "both";
        s.HostsPageLayout = (HostsLayoutCombo.SelectedItem as Option)?.Value ?? "grid";
        s.HostsPageSort = (HostsSortCombo.SelectedItem as Option)?.Value ?? "name";

        if (LinuxAppearance.IsVisible)
        {
            s.LinuxDecorations = (LinuxDecorationsCombo.SelectedItem as Option)?.Value ?? "automatic";
            s.LinuxUseDesktopFont = DesktopFontCheck.IsChecked == true;
        }
        s.FollowSystemTheme = selectedThemeMode == "system";
        if (s.FollowSystemTheme != true)
        {
            s.Theme = selectedThemeMode;
            s.UiThemeId = selectedThemeMode == "light" ? "rsterm-light" : "rsterm-dark";
        }
        var termThemeId = (TerminalThemeCombo.SelectedItem as Option)?.Value;
        s.TerminalThemeId = string.IsNullOrWhiteSpace(termThemeId) ? null : termThemeId;
        s.TerminalColorScheme = s.TerminalThemeId switch
        {
            "rsterm-dark" => "rsterm_dark",
            "rsterm-light" => "rsterm_light",
            _ => "follow_app_theme",
        };
        s.UiFontSize = uiSize;

        s.TerminalFontFamily = string.IsNullOrWhiteSpace(TermFontFamilyBox.Text) ? "JetBrains Mono" : TermFontFamilyBox.Text.Trim();
        s.FontSize = termSize;
        s.TerminalLineHeight = lineHeight;
        s.ScrollbackLines = scrollback;
        s.CursorStyle = (CursorStyleCombo.SelectedItem as Option)?.Value ?? "block";
        s.LocalShellOverride = LocalShellOverrideBox.Text?.Trim() ?? "";
        s.CtrlDBehavior = ShellEofCheck.IsChecked == true ? "send_shell_eof" : "split_pane_horizontal";
        s.CopyOnSelect = CopyOnSelectCheck.IsChecked == true;
        s.RightClickPaste = RightClickPasteCheck.IsChecked == true;
        s.Osc52Clipboard = Osc52Check.IsChecked == true ? "allow_write" : "disabled";

        s.KeepaliveSeconds = keepalive;
        s.SftpDoubleClickAction = (SftpDoubleClickCombo.SelectedItem as Option)?.Value ?? "download";
        s.SftpEditorCommand = SftpEditorBox.Text?.Trim() ?? "";
        s.SftpShowHidden = SftpHiddenCheck.IsChecked == true;
        s.Osc7FollowSftp = Osc7FollowCheck.IsChecked == true;

        try
        {
            using var vault = VaultClient.Open();
            vault.SaveSettings(s);
            var refreshed = vault.GetSettings();
            SettingsSaved?.Invoke(refreshed);
            Closed?.Invoke();
        }
        catch (VaultException error)
        {
            ShowError(error.Message);
        }
    }

    private void ShowError(string message)
    {
        StatusText.Text = message;
        StatusText.IsVisible = true;
    }

    private void CloseModal()
    {
        ClearSensitiveSyncFields();
        Closed?.Invoke();
    }

    private void CloseClicked(object? sender, RoutedEventArgs e) => CloseModal();
    private void BackdropPressed(object? sender, PointerPressedEventArgs e) => CloseModal();
}
