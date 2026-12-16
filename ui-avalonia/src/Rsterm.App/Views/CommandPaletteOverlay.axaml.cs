using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

internal enum PaletteItemKind { Adhoc, LocalShell, Host, Folder, Snippet }

internal sealed record PaletteAction(
    PaletteItemKind Kind,
    string Title,
    string Subtitle,
    string Badge,
    HostEntry? Host = null,
    FolderFilter? Folder = null,
    SavedSnippet? Snippet = null,
    string? AdhocDestination = null,
    bool ForwardAgent = false);

public sealed partial class CommandPaletteOverlay : UserControl
{
    private IReadOnlyList<HostEntry> hosts = [];
    private IReadOnlyList<FolderFilter> folders = [];
    private IReadOnlyList<SavedSnippet> snippets = [];
    private readonly List<PaletteAction> items = [];
    private readonly List<Border> rows = [];
    private int selectedIndex;

    public event Action? Closed;
    internal event Action<PaletteAction, bool>? Executed;

    public CommandPaletteOverlay()
    {
        InitializeComponent();
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                args.Handled = true;
                Closed?.Invoke();
            }
        };
    }

    internal void Open(IReadOnlyList<HostEntry> savedHosts, IReadOnlyList<FolderFilter> savedFolders, IReadOnlyList<SavedSnippet> savedSnippets, string? initialQuery = null)
    {
        hosts = savedHosts;
        folders = savedFolders;
        snippets = savedSnippets;
        QueryBox.Text = initialQuery ?? "";
        RebuildResults();
        QueryBox.Focus();
        QueryBox.SelectAll();
    }

    private void QueryChanged(object? sender, TextChangedEventArgs e) => RebuildResults();

    private void QueryKeyDown(object? sender, KeyEventArgs e)
    {
        switch (e.Key)
        {
            case Key.Down:
                if (items.Count > 0)
                    SelectIndex((selectedIndex + 1) % items.Count);
                e.Handled = true;
                break;
            case Key.Up:
                if (items.Count > 0)
                    SelectIndex((selectedIndex - 1 + items.Count) % items.Count);
                e.Handled = true;
                break;
            case Key.Enter:
                if (selectedIndex >= 0 && selectedIndex < items.Count)
                {
                    var split = e.KeyModifiers.HasFlag(KeyModifiers.Control) || e.KeyModifiers.HasFlag(KeyModifiers.Meta);
                    Executed?.Invoke(items[selectedIndex], split);
                }
                e.Handled = true;
                break;
            case Key.Escape:
                Closed?.Invoke();
                e.Handled = true;
                break;
        }
    }

    private void RebuildResults()
    {
        items.Clear();
        rows.Clear();
        ResultsList.Children.Clear();
        var raw = QueryBox.Text?.Trim() ?? "";

        if (LooksLikeAdhocDestination(raw, out var destination, out var forwardAgent))
        {
            items.Add(new PaletteAction(
                PaletteItemKind.Adhoc,
                $"Quick Connect: {destination}",
                forwardAgent ? "Instant ad-hoc SSH session with Agent Forwarding (-A)" : "Instant ad-hoc SSH session without saving",
                "Quick SSH",
                AdhocDestination: destination,
                ForwardAgent: forwardAgent));
        }

        if (raw.Length == 0 ||
            "local terminal shell bash zsh pwsh powershell cmd".Contains(raw, StringComparison.OrdinalIgnoreCase) ||
            "local terminal".Contains(raw, StringComparison.OrdinalIgnoreCase) ||
            "local shell".Contains(raw, StringComparison.OrdinalIgnoreCase))
        {
            items.Add(new PaletteAction(
                PaletteItemKind.LocalShell,
                "Local Terminal",
                "Open a local shell pane on this machine (Ctrl+Shift+T)",
                "Local Shell"));
        }

        foreach (var host in hosts)
        {
            if (raw.Length == 0 ||
                host.Alias.Contains(raw, StringComparison.OrdinalIgnoreCase) ||
                host.Endpoint.Contains(raw, StringComparison.OrdinalIgnoreCase) ||
                string.Join(" / ", host.FolderPath).Contains(raw, StringComparison.OrdinalIgnoreCase) ||
                host.Tags.Any(t => t.Contains(raw, StringComparison.OrdinalIgnoreCase)))
            {
                var subtitle = host.FolderPath.Length > 0
                    ? $"{host.Endpoint}  ·  {string.Join(" / ", host.FolderPath)}"
                    : host.Endpoint;
                items.Add(new PaletteAction(
                    PaletteItemKind.Host,
                    host.Alias,
                    subtitle,
                    host.JumpHostLabel is { } jump ? $"Via {jump}" : host.AuthBadge,
                    Host: host));
            }
        }

        if (raw.Length > 0)
        {
            foreach (var folder in folders.Where(f => f.FolderId.HasValue && f.Label.Contains(raw, StringComparison.OrdinalIgnoreCase)))
            {
                items.Add(new PaletteAction(
                    PaletteItemKind.Folder,
                    folder.Label,
                    "Filter Hosts directory to this folder",
                    "Folder",
                    Folder: folder));
            }
        }

        foreach (var snippet in snippets)
        {
            if (raw.Length == 0 ||
                snippet.Name.Contains(raw, StringComparison.OrdinalIgnoreCase) ||
                snippet.Command.Contains(raw, StringComparison.OrdinalIgnoreCase) ||
                snippet.Tags.Any(t => t.Contains(raw, StringComparison.OrdinalIgnoreCase)))
            {
                items.Add(new PaletteAction(
                    PaletteItemKind.Snippet,
                    snippet.Name,
                    snippet.Command,
                    "Snippet",
                    Snippet: snippet));
            }
        }

        if (items.Count == 0)
        {
            ResultsList.Children.Add(new TextBlock
            {
                Text = "No matching hosts, folders, or snippets. Type user@host:22 to quick-connect.",
                Classes = { "caption" },
                Margin = new Thickness(12, 16),
                TextWrapping = TextWrapping.Wrap,
            });
            MatchCount.Text = "0 results";
            selectedIndex = -1;
            return;
        }

        for (var i = 0; i < items.Count && i < 40; i++)
        {
            var index = i;
            var item = items[i];
            var iconName = item.Kind switch
            {
                PaletteItemKind.Adhoc => "ConnectGlyph4",
                PaletteItemKind.LocalShell => "TerminalGlyph1",
                PaletteItemKind.Folder => "FolderGlyph",
                PaletteItemKind.Snippet => "TerminalGlyph1",
                _ => "ServerGlyph",
            };
            var icon = new SvgIcon { Icon = iconName, VerticalAlignment = VerticalAlignment.Center };
            icon[!SvgIcon.StrokeProperty] = new DynamicResourceExtension("text/secondary_readable.Brush");

            var title = new TextBlock { Text = item.Title, FontWeight = FontWeight.SemiBold, TextTrimming = TextTrimming.CharacterEllipsis };
            var sub = new TextBlock { Text = item.Subtitle, Classes = { "mono" }, TextTrimming = TextTrimming.CharacterEllipsis };
            var stack = new StackPanel { Spacing = 1, Children = { title, sub } };

            var badge = new Border
            {
                Padding = new Thickness(8, 2),
                VerticalAlignment = VerticalAlignment.Center,
                CornerRadius = new CornerRadius(6),
                Child = new TextBlock { Text = item.Badge, Classes = { "micro" } },
            };
            badge[!Border.BackgroundProperty] = new DynamicResourceExtension(
                item.Kind is PaletteItemKind.Adhoc or PaletteItemKind.LocalShell
                    ? "accents/success_subtle.Brush"
                    : "accents/primary_subtle.Brush");

            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 10 };
            Grid.SetColumn(stack, 1);
            Grid.SetColumn(badge, 2);
            grid.Children.Add(icon);
            grid.Children.Add(stack);
            grid.Children.Add(badge);

            var row = new Border { Classes = { "palette-row" }, Child = grid, Cursor = new Cursor(StandardCursorType.Hand) };
            row.PointerEntered += (_, _) => SelectIndex(index);
            row.PointerPressed += (_, args) =>
            {
                var split = args.KeyModifiers.HasFlag(KeyModifiers.Control) || args.KeyModifiers.HasFlag(KeyModifiers.Meta);
                Executed?.Invoke(item, split);
                args.Handled = true;
            };
            rows.Add(row);
            ResultsList.Children.Add(row);
        }

        MatchCount.Text = items.Count == 1 ? "1 result" : $"{items.Count} results";
        SelectIndex(0);
    }

    private void SelectIndex(int index)
    {
        if (rows.Count == 0)
        {
            selectedIndex = -1;
            return;
        }
        selectedIndex = Math.Clamp(index, 0, rows.Count - 1);
        for (var i = 0; i < rows.Count; i++)
            rows[i].Classes.Set("selected", i == selectedIndex);
        rows[selectedIndex].BringIntoView();
    }

    private static bool LooksLikeAdhocDestination(string raw, out string destination, out bool forwardAgent)
    {
        destination = "";
        forwardAgent = false;
        if (raw.Length < 3)
            return false;
        var text = raw;
        if (text.StartsWith("ssh -A ", StringComparison.OrdinalIgnoreCase))
        {
            forwardAgent = true;
            text = text[7..].Trim();
        }
        else if (text.StartsWith("ssh ", StringComparison.OrdinalIgnoreCase))
        {
            text = text[4..].Trim();
        }
        if (text.Length == 0 || text.Any(char.IsWhiteSpace))
            return false;
        var hasAt = text.Contains('@');
        var hasColonPort = text.Contains(':') && int.TryParse(text[(text.LastIndexOf(':') + 1)..], out var port) && port is > 0 and <= 65535;
        var hasDot = text.Contains('.');
        if (!hasAt && !hasColonPort && !hasDot)
            return false;
        destination = text;
        return true;
    }

    private void BackdropPressed(object? sender, PointerPressedEventArgs e) => Closed?.Invoke();
}
