using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class FolderEditorDrawer : UserControl
{
    private sealed record Option(string? Value, string Label)
    {
        public override string ToString() => Label;
    }

    private static readonly Option[] AuthOptions =
    [
        new(null, "Inherit / unset"),
        new("agent", "SSH Agent"),
        new("key", "Private Key"),
        new("password", "Password"),
    ];

    private static readonly Option[] ForwardOptions =
    [
        new(null, "Inherit / unset"),
        new("true", "Enabled (-A)"),
        new("false", "Disabled"),
    ];

    private long folderId;

    public event Action? Cancelled;
    public event Action? Saved;

    public FolderEditorDrawer()
    {
        InitializeComponent();
        DefaultAuthCombo.ItemsSource = AuthOptions;
        DefaultForwardCombo.ItemsSource = ForwardOptions;
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                args.Handled = true;
                Cancelled?.Invoke();
            }
        };
    }

    internal void Open(FolderDefaultsItemDto folder, IReadOnlyList<HostEntry> hosts, ThemeOptionDto[] themes)
    {
        folderId = folder.FolderId;
        FolderPathLabel.Text = string.Join(" / ", folder.Path);
        ErrorText.IsVisible = false;

        var d = folder.Defaults;
        DefaultUserBox.Text = d.DefaultUsername ?? "";
        DefaultPortBox.Text = d.DefaultPort is ushort port ? port.ToString() : "";
        DefaultStartupBox.Text = d.DefaultStartupCommand ?? "";
        DefaultFontFamilyBox.Text = d.DefaultOverrides?.TerminalFontFamily ?? "";
        DefaultFontSizeBox.Text = d.DefaultOverrides?.TerminalFontSize is float fs ? fs.ToString("0.#") : "";

        var authIdx = Array.FindIndex(AuthOptions, o => o.Value == d.DefaultAuth);
        DefaultAuthCombo.SelectedIndex = authIdx >= 0 ? authIdx : 0;

        var fwdKey = d.DefaultForwardAgent is bool b ? (b ? "true" : "false") : null;
        var fwdIdx = Array.FindIndex(ForwardOptions, o => o.Value == fwdKey);
        DefaultForwardCombo.SelectedIndex = fwdIdx >= 0 ? fwdIdx : 0;

        var jumps = new List<Option> { new(null, "Inherit / none") };
        foreach (var host in hosts)
            jumps.Add(new(host.Id, $"{host.Alias} ({host.Endpoint})"));
        DefaultJumpCombo.ItemsSource = jumps;
        var jumpIdx = d.DefaultJumpHostId is null ? 0 : jumps.FindIndex(o => o.Value == d.DefaultJumpHostId);
        DefaultJumpCombo.SelectedIndex = jumpIdx >= 0 ? jumpIdx : 0;

        var themeOpts = new List<Option> { new(null, "Inherit global") };
        foreach (var theme in themes)
            themeOpts.Add(new(theme.Id, $"{theme.Name} ({theme.Appearance})"));
        DefaultThemeCombo.ItemsSource = themeOpts;
        var themeIdx = d.DefaultOverrides?.TerminalTheme is null
            ? 0
            : themeOpts.FindIndex(o => string.Equals(o.Value, d.DefaultOverrides.TerminalTheme, StringComparison.OrdinalIgnoreCase));
        DefaultThemeCombo.SelectedIndex = themeIdx >= 0 ? themeIdx : 0;

        DefaultUserBox.Focus();
    }

    private void SaveClicked(object? sender, RoutedEventArgs e)
    {
        ErrorText.IsVisible = false;
        ushort? port = null;
        if (!string.IsNullOrWhiteSpace(DefaultPortBox.Text))
        {
            if (!ushort.TryParse(DefaultPortBox.Text.Trim(), out var parsed) || parsed == 0)
            {
                ErrorText.Text = "Default port must be between 1 and 65535.";
                ErrorText.IsVisible = true;
                return;
            }
            port = parsed;
        }
        float? fontSize = null;
        if (!string.IsNullOrWhiteSpace(DefaultFontSizeBox.Text))
        {
            if (!float.TryParse(DefaultFontSizeBox.Text.Trim(), out var parsed) || parsed < 8 || parsed > 36)
            {
                ErrorText.Text = "Default font size must be between 8 and 36.";
                ErrorText.IsVisible = true;
                return;
            }
            fontSize = parsed;
        }
        bool? forward = (DefaultForwardCombo.SelectedItem as Option)?.Value switch
        {
            "true" => true,
            "false" => false,
            _ => null,
        };
        var dto = new FolderDefaultsDto(
            DefaultUsername: string.IsNullOrWhiteSpace(DefaultUserBox.Text) ? null : DefaultUserBox.Text.Trim(),
            DefaultPort: port,
            DefaultAuth: (DefaultAuthCombo.SelectedItem as Option)?.Value,
            DefaultJumpHostId: (DefaultJumpCombo.SelectedItem as Option)?.Value,
            DefaultForwardAgent: forward,
            DefaultStartupCommand: string.IsNullOrWhiteSpace(DefaultStartupBox.Text) ? null : DefaultStartupBox.Text.Trim(),
            DefaultOverrides: new HostOverridesDto(
                TerminalFontFamily: string.IsNullOrWhiteSpace(DefaultFontFamilyBox.Text) ? null : DefaultFontFamilyBox.Text.Trim(),
                TerminalFontSize: fontSize,
                TerminalTheme: (DefaultThemeCombo.SelectedItem as Option)?.Value));
        try
        {
            using var vault = VaultClient.Open();
            vault.SaveFolderDefaults(folderId, dto);
            Saved?.Invoke();
        }
        catch (VaultException error)
        {
            ErrorText.Text = error.Message;
            ErrorText.IsVisible = true;
        }
    }

    private void BackdropPressed(object? sender, PointerPressedEventArgs e) => Cancelled?.Invoke();
    private void CloseClicked(object? sender, RoutedEventArgs e) => Cancelled?.Invoke();
}
