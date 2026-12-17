using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.VisualTree;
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
    bool ForwardAgent = false)
{
    public string Icon => Kind switch
    {
        PaletteItemKind.Adhoc => "ConnectGlyph4",
        PaletteItemKind.LocalShell or PaletteItemKind.Snippet => "TerminalGlyph1",
        PaletteItemKind.Folder => "FolderGlyph",
        _ => "ServerGlyph",
    };
}

public sealed partial class CommandPaletteOverlay : UserControl
{
    private IReadOnlyList<HostEntry> hosts = [];
    private IReadOnlyList<FolderFilter> folders = [];
    private IReadOnlyList<SavedSnippet> snippets = [];
    private readonly List<PaletteAction> items = [];

    public event Action? Closed;
    internal event Action<PaletteAction, bool>? Executed;

    public CommandPaletteOverlay()
    {
        InitializeComponent();
        KeyHints.Text = Shortcuts.Label("↑↓ Navigate  ·  Tab Complete  ·  Enter Run  ·  Ctrl+Enter Split");
        ResultsList.AddHandler(PointerPressedEvent, ResultPressed, RoutingStrategies.Tunnel);
        QueryBox.AddHandler(KeyDownEvent, QueryKeyDown, RoutingStrategies.Tunnel);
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

    private void QueryChanged(object? sender, TextChangingEventArgs e) => RebuildResults();

    private void QueryKeyDown(object? sender, KeyEventArgs e)
    {
        var selectedIndex = ResultsList.SelectedIndex;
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
            case Key.Tab when selectedIndex >= 0:
                var selected = items[selectedIndex];
                QueryBox.Text = selected.Kind == PaletteItemKind.Adhoc
                    ? (selected.ForwardAgent ? "ssh -A " : "") + selected.AdhocDestination
                    : selected.Title;
                QueryBox.CaretIndex = QueryBox.Text.Length;
                e.Handled = true;
                break;
            case Key.Enter:
                if (selectedIndex >= 0 && selectedIndex < items.Count)
                {
                    var split = e.KeyModifiers == Shortcuts.Primary;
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
        var raw = QueryBox.Text?.Trim() ?? "";

        if (TryDestination(raw, out var destination, out var forwardAgent))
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
                Shortcuts.Label("Open a local shell on this machine (Ctrl+Shift+T)"),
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

        var exact = items.FindIndex(item => item.Kind == PaletteItemKind.Host &&
            string.Equals(item.Title, raw, StringComparison.OrdinalIgnoreCase));
        if (exact > 0)
        {
            var match = items[exact];
            items.RemoveAt(exact);
            items.Insert(0, match);
        }

        NoMatches.IsVisible = items.Count == 0;
        MatchCount.Text = items.Count == 1 ? "1 result" : $"{items.Count} results";
        ResultsList.ItemsSource = items.ToArray();
        if (items.Count > 0)
            SelectIndex(0);
    }

    private void ResultPressed(object? sender, PointerPressedEventArgs e)
    {
        if (e.Source is not Visual source ||
            source.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.Content is not PaletteAction action)
            return;
        e.Handled = true;
        if (e.GetCurrentPoint(ResultsList).Properties.PointerUpdateKind == PointerUpdateKind.LeftButtonPressed)
            Executed?.Invoke(action, e.KeyModifiers == Shortcuts.Primary);
    }

    private void SelectIndex(int index)
    {
        ResultsList.SelectedIndex = index;
        ResultsList.ScrollIntoView(index);
    }

    internal static bool TryDestination(string raw, out string destination, out bool forwardAgent)
    {
        destination = "";
        forwardAgent = false;
        if (raw.Length < 3)
            return false;
        var text = raw;
        if (text.StartsWith("ssh -A ", StringComparison.Ordinal))
        {
            forwardAgent = true;
            text = text[7..].Trim();
        }
        else if (text.StartsWith("ssh -a ", StringComparison.Ordinal))
        {
            text = text[7..].Trim();
        }
        else if (text.StartsWith("ssh ", StringComparison.Ordinal))
        {
            text = text[4..].Trim();
        }
        if (text.Length == 0 || text.Any(char.IsWhiteSpace))
            return false;
        var at = text.IndexOf('@');
        if (at <= 0 || at == text.Length - 1 || text.LastIndexOf('@') != at)
            return false;
        destination = text;
        return true;
    }

    private void BackdropPressed(object? sender, PointerPressedEventArgs e) => Closed?.Invoke();
}
