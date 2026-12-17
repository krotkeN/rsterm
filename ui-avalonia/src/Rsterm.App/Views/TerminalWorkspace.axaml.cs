using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class TerminalWorkspace : UserControl, IDisposable
{
    private SplitTree<TerminalPaneView> tree = null!;
    private IReadOnlyList<HostEntry> hosts = [];
    private IReadOnlyList<SavedSnippet> snippets = [];
    private bool hostMode;
    private bool? showSide;
    private bool showSftp = true;
    private bool preferSftp;
    internal bool HasSplit => tree.Count > 1;
    internal TerminalTarget ActiveTarget => tree.Active.Target;
    internal bool HasLiveSsh => tree.Panes.Any(p => !p.Target.IsLocal && p.IsConnected);
    private bool disposed;

    internal string Title => tree.Active.Title;
    internal string Status => tree.Active.Status;
    internal event Action<TerminalWorkspace>? Changed;
    internal event Action<TerminalWorkspace>? CloseRequested;
    internal event Action<TerminalWorkspace, TerminalTarget, SplitAxis>? SplitRequested;
    internal event Action<TerminalWorkspace, SavedSnippet>? SnippetRunRequested;
    internal event Action<float>? Zoom;

    public TerminalWorkspace()
    {
        InitializeComponent();
        TerminalSearch.ShortcutLabel = Shortcuts.Label("Ctrl+Shift+F");
        InitializeDockedSftpAndTunnels();
        SizeChanged += (_, _) => ResizeSidePanels();
    }

    internal TerminalWorkspace(TerminalPaneView first, IReadOnlyList<HostEntry> hosts, IReadOnlyList<SavedSnippet> snippets) : this()
    {
        this.hosts = hosts;
        this.snippets = snippets;
        tree = new SplitTree<TerminalPaneView>(first);
        TrackPane(first);
        RenderLayout();
        PopulateSidePanel();
    }

    internal void UpdateHosts(IReadOnlyList<HostEntry> saved)
    {
        hosts = saved;
        if (hostMode)
            PopulateSidePanel();
    }

    internal void UpdateSnippets(IReadOnlyList<SavedSnippet> saved)
    {
        snippets = saved;
        if (!hostMode)
            PopulateSidePanel();
    }

    internal void SendResolvedSnippet(string command, bool execute)
    {
        var payload = execute ? $"{command}\r" : command;
        RouteInput(tree.Active, new TerminalInput(execute ? InputKind.Text : InputKind.Snippet, payload));
        FocusTerminal();
    }

    internal void FocusTerminal() => tree.Active.FocusCanvas();
    internal void CloseActivePane() => ClosePane(tree.Active);
    internal void CyclePane(int direction)
    {
        var panes = tree.Panes.ToList();
        var index = panes.IndexOf(tree.Active);
        panes[(index + direction + panes.Count) % panes.Count].FocusCanvas();
    }

    internal void FocusSearch() => TerminalSearch.FocusInput();
    internal void SetFontSize(float size)
    {
        foreach (var pane in tree.Panes)
            pane.SetFontSize(size);
    }

    internal void ApplyAppearance(AppSettingsDto settings, ThemeOptionDto? theme)
    {
        foreach (var pane in tree.Panes)
        {
            pane.SetFontSize(settings.FontSize);
            pane.ApplyPreferences(settings);
            pane.ApplyThemeOverride(theme);
        }
    }

    internal void AddPane(TerminalPaneView pane, SplitAxis axis)
    {
        TrackPane(pane);
        tree.Split(pane, axis);
        RenderLayout();
        pane.FocusCanvas();
    }

    private void TrackPane(TerminalPaneView pane)
    {
        pane.Activated += ActivatePane;
        pane.CloseRequested += ClosePane;
        pane.Changed += PaneChanged;
        pane.Input += RouteInput;
        pane.Zoom += ForwardZoom;
    }

    private void ForwardZoom(float size) => Zoom?.Invoke(size);

    private void ActivatePane(TerminalPaneView pane)
    {
        if (ReferenceEquals(tree.Active, pane))
            return;
        tree.Activate(pane);
        QueryActivePane();
        UpdateHeader();
    }

    private void PaneChanged(TerminalPaneView pane)
    {
        if (!pane.IsConnected) ReleaseDock(pane);
        if (ReferenceEquals(pane, tree.Active))
            UpdateHeader();
    }

    private void RouteInput(TerminalPaneView source, TerminalInput input)
    {
        ActivatePane(source);
        foreach (var pane in tree.InputTargets(static pane => pane.IsConnected))
        {
            switch (input.Kind)
            {
                case InputKind.Text: pane.Session.SendText(input.Value); break;
                case InputKind.Key: pane.Session.SendKey(input.Value, input.Modifiers); break;
                case InputKind.Paste: pane.Session.Paste(input.Value); break;
                case InputKind.Snippet: pane.Session.InsertSnippet(input.Value); break;
            }
        }
    }

    private void ClosePane(TerminalPaneView pane)
    {
        if (!tree.Close(pane))
        {
            CloseRequested?.Invoke(this);
            return;
        }
        ReleaseDock(pane);
        RenderLayout();
        pane.Dispose();
        FocusTerminal();
    }

    private void RenderLayout()
    {
        var old = PaneLayout.Content as Control;
        PaneLayout.Content = null;
        ClearLayout(old);
        PaneLayout.Content = BuildLayout(tree.Root);
        UpdateHeader();
    }

    private static void ClearLayout(Control? control)
    {
        if (control is not Grid grid)
            return;
        foreach (var child in grid.Children)
            ClearLayout(child);
        grid.Children.Clear();
    }

    private static Control BuildLayout(SplitTree<TerminalPaneView>.Node node)
    {
        if (node is SplitTree<TerminalPaneView>.Leaf leaf)
            return leaf.Pane;
        var branch = (SplitTree<TerminalPaneView>.Branch)node;
        var horizontal = branch.Axis == SplitAxis.Horizontal;
        var grid = new Grid();
        var left = BuildLayout(branch.First);
        var right = BuildLayout(branch.Second);
        var fraction = branch.Fraction;
        var firstLength = new GridLength(fraction, GridUnitType.Star);
        var secondLength = new GridLength(1 - fraction, GridUnitType.Star);
        var divider = new GridSplitter
        {
            ResizeDirection = horizontal ? GridResizeDirection.Columns : GridResizeDirection.Rows,
            ResizeBehavior = GridResizeBehavior.PreviousAndNext,
            HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Stretch,
            MinWidth = 0, MinHeight = 0,
        };
        divider[!GridSplitter.BackgroundProperty] = new DynamicResourceExtension("borders/strong.Brush");
        if (horizontal)
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition(firstLength) { MinWidth = 100 });
            grid.ColumnDefinitions.Add(new ColumnDefinition(new GridLength(4)));
            grid.ColumnDefinitions.Add(new ColumnDefinition(secondLength) { MinWidth = 100 });
            Grid.SetColumn(divider, 1);
            Grid.SetColumn(right, 2);
        }
        else
        {
            grid.RowDefinitions.Add(new RowDefinition(firstLength) { MinHeight = 75 });
            grid.RowDefinitions.Add(new RowDefinition(new GridLength(4)));
            grid.RowDefinitions.Add(new RowDefinition(secondLength) { MinHeight = 75 });
            Grid.SetRow(divider, 1);
            Grid.SetRow(right, 2);
        }
        divider.DragCompleted += (_, _) =>
        {
            var first = horizontal ? left.Bounds.Width : left.Bounds.Height;
            var second = horizontal ? right.Bounds.Width : right.Bounds.Height;
            if (first + second > 0)
                branch.Fraction = first / (first + second);
        };
        grid.Children.Add(left);
        grid.Children.Add(divider);
        grid.Children.Add(right);
        return grid;
    }

    private void UpdateHeader()
    {
        BroadcastSwitch.IsEnabled = tree.Count > 1;
        BroadcastSwitch.IsChecked = tree.Broadcast;
        BroadcastBanner.IsVisible = tree.Broadcast;
        ClipboardOption.IsChecked = tree.Active.RemoteClipboardWrites;
        foreach (var pane in tree.Panes)
            pane.SetFrame(ReferenceEquals(tree.Active, pane), tree.Broadcast, tree.Count > 1);
        WorkspaceStatus.Text = $"{tree.Count} {(tree.Count == 1 ? "pane" : "panes")} · Broadcast {(tree.Broadcast ? "on" : "off")}";
        Dimensions.Text = tree.Active.Columns == 0 ? "UTF-8" : $"UTF-8  ·  {tree.Active.Columns} cols";
        SftpHost.Text = tree.Active.Target.IsLocal ? "Local Shell" : tree.Active.Target.Destination;
        ResizeSidePanels();
        SyncDockedSftpToActivePane();
        UpdateTunnelsBadge();
        Changed?.Invoke(this);
    }

    internal void ToggleBroadcast()
    {
        tree.SetBroadcast(!tree.Broadcast);
        UpdateHeader();
    }

    private void ToggleBroadcast(object? sender, RoutedEventArgs args)
    {
        if (tree is not null && tree.Broadcast != (BroadcastSwitch.IsChecked == true))
            ToggleBroadcast();
    }

    internal void RequestSplit(SplitAxis axis) => SplitRequested?.Invoke(this, tree.Active.Target, axis);
    internal void RequestSplitLocal(SplitAxis axis) =>
        SplitRequested?.Invoke(this, new TerminalTarget("local", "Local Terminal", IsLocal: true), axis);
    private void SplitHorizontal(object? sender, RoutedEventArgs args) => RequestSplit(SplitAxis.Horizontal);
    private void SplitVertical(object? sender, RoutedEventArgs args) => RequestSplit(SplitAxis.Vertical);
    private void SplitLocalHorizontal(object? sender, RoutedEventArgs args) => RequestSplitLocal(SplitAxis.Horizontal);
    private void SplitLocalVertical(object? sender, RoutedEventArgs args) => RequestSplitLocal(SplitAxis.Vertical);

    private static void OpenOptions(object? sender, RoutedEventArgs args)
    {
        if (sender is Button button)
            button.ContextMenu?.Open(button);
    }

    private void ToggleClipboardWrites(object? sender, RoutedEventArgs args)
    {
        tree.Active.SetRemoteClipboardWrites(ClipboardOption.IsChecked);
        ClipboardOption.IsChecked = tree.Active.RemoteClipboardWrites;
    }

    private void SearchKey(object? sender, KeyEventArgs args)
    {
        if (args.Key == Key.Enter)
        {
            if (tree.Active.IsConnected)
                tree.Active.Session.SearchStep(!args.KeyModifiers.HasFlag(KeyModifiers.Shift));
            args.Handled = true;
        }
        else if (args.Key == Key.Escape)
        {
            TerminalSearch.Text = "";
            FocusTerminal();
            args.Handled = true;
        }
    }

    private void SearchTextChanged(object? sender, RoutedEventArgs args)
    {
        if (tree is not null)
            QueryActivePane();
    }
    private void QueryActivePane()
    {
        if (tree.Active.IsConnected)
            tree.Active.Session.Search(TerminalSearch.Text ?? "");
    }

    private void ToggleSideMode(object? sender, RoutedEventArgs args) => SetSideMode(!hostMode);

    private void SetSideMode(bool hostsSelected)
    {
        hostMode = hostsSelected;
        SideTitle.Text = hostMode ? "Hosts" : "Snippets";
        SideMode.Content = hostMode ? "Snippets" : "Hosts";
        SideSearch.Placeholder = hostMode ? "Find a host…" : "Find a snippet…";
        SideSearch.Text = "";
        PopulateSidePanel();
    }

    private void FilterSide(object? sender, RoutedEventArgs args) => PopulateSidePanel();
    private void PopulateSidePanel()
    {
        if (SideItems is null)
            return;
        SideItems.Children.Clear();
        var term = SideSearch.Text?.Trim() ?? "";
        if (hostMode)
        {
            foreach (var host in hosts.Where(host => host.Alias.Contains(term, StringComparison.OrdinalIgnoreCase)))
            {
                var button = SideButton(host.Alias, host.Endpoint);
                button.Click += (_, _) => SplitRequested?.Invoke(this,
                    new TerminalTarget(host.Address, host.Alias, host.User, host.Id), SplitAxis.Vertical);
            }
        }
        else
        {
            foreach (var snippet in snippets.Where(snippet => snippet.Name.Contains(term, StringComparison.OrdinalIgnoreCase)))
            {
                var button = SideButton(snippet.Name, snippet.Command);
                button.Click += (_, _) =>
                {
                    if (SnippetRunRequested is not null)
                        SnippetRunRequested.Invoke(this, snippet);
                    else if (tree.Active.IsConnected)
                    {
                        RouteInput(tree.Active, new TerminalInput(InputKind.Snippet, snippet.Command));
                        FocusTerminal();
                    }
                };
            }
        }
        if (SideItems.Children.Count == 0)
            SideItems.Children.Add(new TextBlock { Text = hostMode ? "No hosts found." : "No saved snippets.", Classes = { "caption" } });
    }

    private ActionButton SideButton(string title, string metadata)
    {
        var button = new ActionButton { Height = 40, HorizontalContentAlignment = HorizontalAlignment.Stretch };
        button.Classes.Add("quiet");
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 10 };
        var icon = new SvgIcon { Icon = "TerminalGlyph1" };
        icon[!SvgIcon.StrokeProperty] = new DynamicResourceExtension("text/secondary.Brush");
        var label = new TextBlock { Text = title, TextTrimming = TextTrimming.CharacterEllipsis };
        var detail = new TextBlock { Text = metadata, MaxWidth = 96, TextTrimming = TextTrimming.CharacterEllipsis, Classes = { "mono" } };
        Grid.SetColumn(label, 1);
        Grid.SetColumn(detail, 2);
        grid.Children.Add(icon);
        grid.Children.Add(label);
        grid.Children.Add(detail);
        button.Content = grid;
        SideItems.Children.Add(button);
        return button;
    }

    private void ToggleSidePanel(object? sender, RoutedEventArgs args) => ToggleSidePanel();
    private void ToggleSftpPanel(object? sender, RoutedEventArgs args) => ToggleSftpPanel();

    internal void ToggleSidePanel()
    {
        showSide = !SidePanel.IsVisible;
        preferSftp = false;
        ResizeSidePanels();
        FocusTerminal();
    }

    internal void ToggleSftpPanel()
    {
        if (tree.Active.Target.IsLocal)
            return;
        showSftp = !SftpPanel.IsVisible;
        preferSftp = true;
        ResizeSidePanels();
        FocusTerminal();
    }

    private void ResizeSidePanels()
    {
        if (tree is null)
            return;
        var remote = !tree.Active.Target.IsLocal;
        SftpToggle.IsEnabled = remote;
        var both = Bounds.Width >= 1170;
        var wantSide = showSide ?? Bounds.Width >= 950;
        var showRemote = remote && showSftp && (both || preferSftp || showSide == false);
        SidePanel.IsVisible = wantSide && (both || !showRemote);
        SftpPanel.IsVisible = showRemote;
        WorkspaceLayout.ColumnDefinitions[0].Width = new GridLength(SidePanel.IsVisible ? 288 : 0);
        WorkspaceLayout.ColumnDefinitions[2].Width = new GridLength(SftpPanel.IsVisible ? 288 : 0);
        var center = Bounds.Width - (SidePanel.IsVisible ? 288 : 0) - (SftpPanel.IsVisible ? 288 : 0);
        TerminalSearch.ShortcutLabel = center >= 580 ? Shortcuts.Label("Ctrl+Shift+F") : null;
        BroadcastLabel.IsVisible = center >= 540;
    }

    public void Dispose()
    {
        if (disposed)
            return;
        disposed = true;
        dockedTimer.Stop();
        foreach (var pane in docks.Keys.ToArray()) ReleaseDock(pane);
        foreach (var pane in tree.Panes)
            pane.Dispose();
    }
}
