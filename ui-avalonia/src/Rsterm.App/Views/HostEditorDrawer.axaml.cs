using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class HostEditorDrawer : UserControl
{
    private sealed record PickerOption(string? Value, string Label)
    {
        public override string ToString() => Label;
    }

    private sealed record AccentOption(uint? Color, string Label)
    {
        public override string ToString() => Label;
    }

    private static readonly AccentOption[] AccentPresets =
    [
        new(null, "None (Folder accent)"),
        new(0xef4444, "Red (Prod)"),
        new(0xf59e0b, "Amber (Staging)"),
        new(0x10b981, "Green (Dev)"),
        new(0x3b82f6, "Blue (Infra)"),
        new(0xa855f7, "Purple (Lab)"),
    ];

    private string? editingHostId;
    private string selectedAuth = "agent";
    private bool hasSavedSecret;
    private bool removeSavedSecret;
    private IReadOnlyList<HostEntry> allHosts = [];
    private HashSet<string> disallowedJumps = [];
    private string? selectedJumpId;
    private bool updatingJumpList;

    public event Action? Cancelled;
    public event Action<string>? Saved;
    public event Action<string>? Deleted;

    public HostEditorDrawer()
    {
        InitializeComponent();
        AccentCombo.ItemsSource = AccentPresets;
        AccentCombo.SelectedIndex = 0;
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                args.Handled = true;
                Cancelled?.Invoke();
            }
        };
    }

    internal void OpenCreate(IReadOnlyList<HostEntry> hosts, ThemeOptionDto[] themes, string? initialFolder = null, ushort defaultPort = 22)
    {
        editingHostId = null;
        allHosts = hosts;
        hasSavedSecret = false;
        removeSavedSecret = false;
        selectedJumpId = null;
        DrawerTitle.Text = "New Host";
        DrawerSubtitle.Text = "Add an SSH destination to your encrypted local vault.";
        DeleteBtn.IsVisible = false;
        AliasBox.Text = "";
        AddressBox.Text = "";
        PortBox.Text = defaultPort.ToString(System.Globalization.CultureInfo.InvariantCulture);
        UserBox.Text = "";
        KeyPathBox.Text = "";
        PassphraseBox.Text = "";
        PasswordBox.Text = "";
        ForwardAgentCheck.IsChecked = false;
        FolderBox.Text = initialFolder ?? "";
        TagsBox.Text = "";
        StartupBox.Text = "";
        FontFamilyBox.Text = "";
        FontSizeBox.Text = "";
        JumpFilterBox.Text = "";
        ValidationError.IsVisible = false;
        PopulateThemes(themes, null);
        AccentCombo.SelectedIndex = 0;
        SetAuth("agent");
        RefreshResolution();
        AliasBox.Focus();
    }

    internal void OpenEdit(HostDetailDto detail, IReadOnlyList<HostEntry> hosts, ThemeOptionDto[] themes)
    {
        editingHostId = detail.Id;
        allHosts = hosts;
        hasSavedSecret = detail.HasSecret;
        removeSavedSecret = false;
        selectedJumpId = detail.JumpHostId;
        DrawerTitle.Text = "Edit Host";
        DrawerSubtitle.Text = detail.Alias;
        DeleteBtn.IsVisible = true;
        AliasBox.Text = detail.Alias;
        AddressBox.Text = detail.Address;
        PortBox.Text = detail.Port.ToString();
        UserBox.Text = detail.User ?? "";
        KeyPathBox.Text = detail.IdentityFiles.FirstOrDefault() ?? "";
        PassphraseBox.Text = "";
        PasswordBox.Text = "";
        ForwardAgentCheck.IsChecked = detail.ForwardAgent;
        FolderBox.Text = string.Join(" / ", detail.FolderPath);
        TagsBox.Text = string.Join(", ", detail.Tags);
        StartupBox.Text = detail.StartupCommand ?? "";
        FontFamilyBox.Text = detail.Overrides.TerminalFontFamily ?? "";
        FontSizeBox.Text = detail.Overrides.TerminalFontSize is float s ? s.ToString("0.#") : "";
        JumpFilterBox.Text = "";
        ValidationError.IsVisible = false;
        PopulateThemes(themes, detail.Overrides.TerminalTheme);
        var accentIdx = Array.FindIndex(AccentPresets, a => a.Color == detail.Overrides.AccentColor);
        AccentCombo.SelectedIndex = accentIdx >= 0 ? accentIdx : 0;
        SetAuth(detail.Auth);
        RefreshResolution();
        AliasBox.Focus();
    }

    private void PopulateThemes(ThemeOptionDto[] themes, string? selectedThemeId)
    {
        var items = new List<PickerOption> { new(null, "Follow app setting") };
        foreach (var theme in themes)
            items.Add(new(theme.Id, $"{theme.Name} ({theme.Appearance})"));
        ThemeCombo.ItemsSource = items;
        var idx = string.IsNullOrWhiteSpace(selectedThemeId)
            ? 0
            : items.FindIndex(item => string.Equals(item.Value, selectedThemeId, StringComparison.OrdinalIgnoreCase));
        ThemeCombo.SelectedIndex = idx >= 0 ? idx : 0;
    }

    private void SetAuth(string auth)
    {
        selectedAuth = auth is "password" or "key" ? auth : "agent";
        AuthPasswordBtn.Classes.Set("selected", selectedAuth == "password");
        AuthKeyBtn.Classes.Set("selected", selectedAuth == "key");
        AuthAgentBtn.Classes.Set("selected", selectedAuth == "agent");
        PasswordSection.IsVisible = selectedAuth == "password";
        KeySection.IsVisible = selectedAuth == "key";
        AgentNote.IsVisible = selectedAuth == "agent";
        SavedSecretBar.IsVisible = hasSavedSecret && !removeSavedSecret && selectedAuth != "agent";
        PasswordBox.PlaceholderText = hasSavedSecret && !removeSavedSecret
            ? "Leave blank to keep saved password"
            : "Stored securely in OS keychain";
        PassphraseBox.PlaceholderText = hasSavedSecret && !removeSavedSecret
            ? "Leave blank to keep saved passphrase"
            : "Stored securely in OS keychain";
    }

    private void SelectPasswordAuth(object? sender, RoutedEventArgs e) => SetAuth("password");
    private void SelectKeyAuth(object? sender, RoutedEventArgs e) => SetAuth("key");
    private void SelectAgentAuth(object? sender, RoutedEventArgs e) => SetAuth("agent");

    private void ClearSavedSecret(object? sender, RoutedEventArgs e)
    {
        removeSavedSecret = true;
        SavedSecretBar.IsVisible = false;
    }

    private void FolderTextChanged(object? sender, TextChangedEventArgs e) => RefreshResolution();
    private void JumpFilterChanged(object? sender, TextChangedEventArgs e) => RebuildJumpChoices();

    private void JumpSelectionChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (updatingJumpList)
            return;
        if (JumpHostCombo.SelectedItem is PickerOption option)
        {
            selectedJumpId = option.Value;
            RefreshResolution();
        }
    }

    private void RefreshResolution()
    {
        try
        {
            using var vault = VaultClient.Open();
            var resolution = vault.ResolveEffectiveHost(new ResolveEffectiveHostRequest(
                editingHostId,
                ParseFolderPath(FolderBox.Text),
                selectedJumpId));
            disallowedJumps = new HashSet<string>(resolution.DisallowedJumpHostIds, StringComparer.Ordinal);
            ApplyHint(UserHint, resolution.Hints, "username");
            ApplyHint(PortHint, resolution.Hints, "port");
            ApplyHint(AuthHint, resolution.Hints, "auth");
            ApplyHint(JumpHint, resolution.Hints, "jumpHost");
            ApplyHint(ForwardHint, resolution.Hints, "forwardAgent");
            ApplyHint(StartupHint, resolution.Hints, "startupCommand");
            ApplyHint(ThemeHint, resolution.Hints, "terminalTheme");
            var fontHints = resolution.Hints
                .Where(h => h.Field is "terminalFontFamily" or "terminalFontSize")
                .Select(h => $"Inherited from {h.Folder}: {h.Value}")
                .ToArray();
            FontHint.Text = string.Join(" · ", fontHints);
            FontHint.IsVisible = fontHints.Length > 0;
            JumpCycleWarning.Text = resolution.JumpCycleError ?? "";
            JumpCycleWarning.IsVisible = !string.IsNullOrEmpty(resolution.JumpCycleError);
            RebuildJumpChoices();
        }
        catch (VaultException)
        {
            RebuildJumpChoices();
        }
    }

    private static void ApplyHint(TextBlock target, InheritedHintDto[] hints, string field)
    {
        var match = hints.FirstOrDefault(h => h.Field == field);
        target.Text = match is null ? "" : $"Inherited from {match.Folder}: {match.Value}";
        target.IsVisible = match is not null;
    }

    private void RebuildJumpChoices()
    {
        updatingJumpList = true;
        try
        {
            var filter = JumpFilterBox.Text?.Trim() ?? "";
            var options = new List<PickerOption> { new(null, "None (Direct connection)") };
            foreach (var host in allHosts)
            {
                if (host.Id == editingHostId || disallowedJumps.Contains(host.Id))
                    continue;
                if (filter.Length > 0 &&
                    !host.Alias.Contains(filter, StringComparison.OrdinalIgnoreCase) &&
                    !host.Endpoint.Contains(filter, StringComparison.OrdinalIgnoreCase))
                    continue;
                options.Add(new(host.Id, $"{host.Alias} ({host.Endpoint})"));
            }
            JumpHostCombo.ItemsSource = options;
            var idx = selectedJumpId is null ? 0 : options.FindIndex(item => item.Value == selectedJumpId);
            JumpHostCombo.SelectedIndex = idx >= 0 ? idx : 0;
        }
        finally
        {
            updatingJumpList = false;
        }
    }

    private async void BrowseKeyFile(object? sender, RoutedEventArgs e)
    {
        var top = TopLevel.GetTopLevel(this);
        if (top?.StorageProvider is not { } storage)
            return;
        var files = await storage.OpenFilePickerAsync(new FilePickerOpenOptions
        {
            Title = "Select SSH private key",
            AllowMultiple = false,
        });
        var path = files.FirstOrDefault()?.TryGetLocalPath();
        if (!string.IsNullOrWhiteSpace(path))
            KeyPathBox.Text = path;
    }

    private void SaveClicked(object? sender, RoutedEventArgs e)
    {
        ValidationError.IsVisible = false;
        var alias = AliasBox.Text?.Trim() ?? "";
        var address = AddressBox.Text?.Trim() ?? "";
        if (alias.Length == 0 || address.Length == 0)
        {
            ShowError("Label and Address are required.");
            return;
        }
        if (!ushort.TryParse(PortBox.Text?.Trim(), out var port) || port == 0)
        {
            ShowError("Enter a valid SSH port between 1 and 65535.");
            return;
        }
        float? fontSize = null;
        if (!string.IsNullOrWhiteSpace(FontSizeBox.Text))
        {
            if (!float.TryParse(FontSizeBox.Text.Trim(), out var parsed) || parsed < 8 || parsed > 36)
            {
                ShowError("Font size override must be a number between 8 and 36.");
                return;
            }
            fontSize = parsed;
        }

        var secretValue = selectedAuth == "password" ? PasswordBox.Text : selectedAuth == "key" ? PassphraseBox.Text : null;
        var secretAction = removeSavedSecret
            ? "remove"
            : !string.IsNullOrEmpty(secretValue) ? "set" : "keep";
        var identityFiles = selectedAuth == "key" && !string.IsNullOrWhiteSpace(KeyPathBox.Text)
            ? new[] { KeyPathBox.Text.Trim() }
            : Array.Empty<string>();
        var selectedTheme = (ThemeCombo.SelectedItem as PickerOption)?.Value;
        var selectedAccent = (AccentCombo.SelectedItem as AccentOption)?.Color;

        var request = new SaveHostRequest(
            Id: editingHostId,
            Alias: alias,
            Address: address,
            User: string.IsNullOrWhiteSpace(UserBox.Text) ? null : UserBox.Text.Trim(),
            Port: port,
            Auth: selectedAuth,
            IdentityFiles: identityFiles,
            ProxyJump: [],
            JumpHostId: selectedJumpId,
            ForwardAgent: ForwardAgentCheck.IsChecked == true,
            FolderPath: ParseFolderPath(FolderBox.Text),
            Tags: ParseTags(TagsBox.Text),
            StartupCommand: string.IsNullOrWhiteSpace(StartupBox.Text) ? null : StartupBox.Text.Trim(),
            Overrides: new HostOverridesDto(
                TerminalFontFamily: string.IsNullOrWhiteSpace(FontFamilyBox.Text) ? null : FontFamilyBox.Text.Trim(),
                TerminalFontSize: fontSize,
                TerminalTheme: selectedTheme,
                AccentColor: selectedAccent),
            SecretAction: secretAction,
            SecretValue: secretAction == "set" ? secretValue : null);

        try
        {
            using var vault = VaultClient.Open();
            var savedId = vault.SaveHost(request);
            PasswordBox.Text = "";
            PassphraseBox.Text = "";
            Saved?.Invoke(savedId);
        }
        catch (VaultException error)
        {
            ShowError(error.Message);
        }
    }

    private void DeleteClicked(object? sender, RoutedEventArgs e)
    {
        if (editingHostId is null)
            return;
        try
        {
            using var vault = VaultClient.Open();
            vault.DeleteHost(editingHostId);
            Deleted?.Invoke(editingHostId);
        }
        catch (VaultException error)
        {
            ShowError(error.Message);
        }
    }

    private void ShowError(string message)
    {
        ValidationError.Text = message;
        ValidationError.IsVisible = true;
    }

    private void BackdropPressed(object? sender, PointerPressedEventArgs e) => Cancelled?.Invoke();
    private void CloseClicked(object? sender, RoutedEventArgs e) => Cancelled?.Invoke();

    private static string[] ParseFolderPath(string? text) =>
        string.IsNullOrWhiteSpace(text)
            ? []
            : text.Split('/', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

    private static string[] ParseTags(string? text) =>
        string.IsNullOrWhiteSpace(text)
            ? []
            : text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
}
