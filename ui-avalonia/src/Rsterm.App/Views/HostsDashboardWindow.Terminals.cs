using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Avalonia.Threading;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class HostsDashboardWindow
{
    private sealed record SessionTab(TerminalWorkspace Workspace, Border Surface, TextBlock Title, Border Dot);
    private readonly List<SessionTab> terminals = [];
    private TerminalWorkspace? activeTerminal;
    private TerminalWorkspace? lastTerminal;
    private bool windowClosed;
    private bool openingTerminal;
    private float? terminalFontSize;
    private readonly SemaphoreSlim zoomWrites = new(1, 1);

    private void InitializeTerminals()
    {
        AddHandler(HostCard.ConnectRequestedEvent, HostConnect);
        SessionTabViewport.SizeChanged += (_, _) => RevealActiveTab();
        SessionTabViewport.AddHandler(PointerWheelChangedEvent, ScrollTabs, RoutingStrategies.Tunnel);
        QuickConnectItem.Header = Shortcuts.Label("Quick Connect (Ctrl+K / Ctrl+T)");
        LocalTerminalItem.Header = Shortcuts.Label("Local Terminal (Ctrl+Shift+T)");
        ToolTip.SetTip(SettingsNavButton, Shortcuts.Label("Settings (Ctrl+,)"));
        ToolTip.SetTip(HostsTab, Shortcuts.Label("Hosts (Ctrl+Shift+H)"));
        Search.ShortcutLabel = Shortcuts.Label("Ctrl+F");
        Search.InputKeyDown += (_, e) =>
        {
            if (e.Key == Key.Escape && !string.IsNullOrEmpty(model.SearchText))
            {
                model.SearchText = "";
                e.Handled = true;
            }
        };
        Search.Submitted += () => _ = ConnectQuickInputAsync();
    }

    private void ScrollTabs(object? sender, PointerWheelEventArgs e)
    {
        if (e.Delta.Y == 0 || SessionTabViewport.Extent.Width <= SessionTabViewport.Viewport.Width)
            return;
        var step = SessionTabs.Children.FirstOrDefault()?.Bounds.Width ?? 0;
        SessionTabViewport.Offset = new Vector(SessionTabViewport.Offset.X - e.Delta.Y * step, 0);
        e.Handled = true;
    }

    private void OpenQuickConnect()
    {
        NavigateVaultSection(VaultSection.Hosts);
        Search.UpdateLayout();
        Search.FocusInput();
    }

    private async void QuickConnect(object? sender, RoutedEventArgs args) => await ConnectQuickInputAsync();
    private async void OpenLocalTerminalClick(object? sender, RoutedEventArgs args) => await OpenLocalTerminalAsync();

    private Task OpenLocalTerminalAsync(TerminalWorkspace? split = null, SplitAxis axis = SplitAxis.Vertical)
    {
        var shellOverride = cachedSettings?.Settings.LocalShellOverride;
        var label = string.IsNullOrWhiteSpace(shellOverride)
            ? "Local Terminal"
            : Path.GetFileNameWithoutExtension(shellOverride.Trim());
        if (string.IsNullOrWhiteSpace(label))
            label = "Local Terminal";
        return OpenTerminalAsync(
            new TerminalTarget(
                "local",
                label,
                IsLocal: true,
                LocalShell: string.IsNullOrWhiteSpace(shellOverride) ? null : shellOverride.Trim()),
            split,
            axis);
    }

    private Task ConnectQuickInputAsync()
    {
        var input = model.SearchText?.Trim() ?? "";
        var saved = model.SavedHosts.FirstOrDefault(host => string.Equals(host.Alias, input, StringComparison.OrdinalIgnoreCase));
        if (saved is not null)
            return OpenTerminalAsync(TargetFor(saved));
        if (input.Length == 0)
        {
            Search.FocusInput();
            return Task.CompletedTask;
        }
        if (!CommandPaletteOverlay.TryDestination(input, out var destination, out var forward))
        {
            StatusFeedback.Text = "Enter a saved host name or user@host:port.";
            Search.FocusInput();
            return Task.CompletedTask;
        }
        return OpenTerminalAsync(AdhocTarget(destination, forward));
    }

    private static TerminalTarget AdhocTarget(string destination, bool forward)
    {
        var at = destination.IndexOf('@');
        return new TerminalTarget(destination, destination[(at + 1)..], destination[..at], ForwardAgent: forward);
    }

    private static TerminalTarget TargetFor(HostEntry host) => new(host.Address, host.Alias, host.User, host.Id);

    private async void HostConnect(object? sender, HostConnectEventArgs args) =>
        await OpenTerminalAsync(TargetFor(args.Host), args.Split ? lastTerminal : null, SplitAxis.Vertical);

    private async Task OpenTerminalAsync(TerminalTarget target, TerminalWorkspace? split = null, SplitAxis axis = SplitAxis.Vertical)
    {
        if (openingTerminal || windowClosed)
            return;
        openingTerminal = true;
        SessionClient? session = null;
        try
        {
            var result = await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                var font = vault.GetTerminalFontSize();
                var overrides = target.HostId is { } saved ? vault.GetHost(saved).EffectiveOverrides : null;
                var snippets = split is null ? vault.ListSnippets() : [];
                var session = target.IsLocal
                    ? vault.OpenLocalShell(target.LocalShell, target.LocalCwd)
                    : target.HostId is { } id
                        ? vault.ConnectSaved(id)
                        : vault.ConnectAdhoc(target.Destination, target.ForwardAgent);
                return (Session: session, Font: font, Snippets: snippets, Overrides: overrides);
            });
            session = result.Session;
            if (windowClosed || (split is not null && !terminals.Any(tab => tab.Workspace == split)))
                return;
            terminalFontSize ??= result.Font;
            var pane = new TerminalPaneView(this, target, session, terminalFontSize.Value, result.Overrides);
            pane.HostConnected += RecordHostConnected;
            if (cachedSettings is { } bundle)
            {
                pane.ApplyPreferences(bundle.Settings);
                pane.ApplyThemeOverride(ResolveTerminalThemeOverride(bundle));
            }
            session = null;
            if (split is not null)
            {
                split.AddPane(pane, axis);
                ShowTerminal(split);
            }
            else
            {
                var workspace = new TerminalWorkspace(pane, model.SavedHosts, result.Snippets);
                AddSession(workspace);
            }
        }
        catch (Exception exception) when (exception is VaultException or DllNotFoundException or ArgumentException)
        {
            if (!windowClosed)
                await ShowConnectionMessageAsync(exception.Message);
        }
        finally
        {
            session?.Dispose();
            openingTerminal = false;
        }
    }

    internal void AddSession(TerminalWorkspace workspace)
    {
        if (cachedSettings is { } bundle)
            workspace.ApplySftpSettings(bundle.Settings);
        workspace.Changed += UpdateTab;
        workspace.SplitRequested += SplitTerminal;
        workspace.SnippetRunRequested += (_, snippet) => TriggerSnippet(snippet, workspace);
        workspace.CloseRequested += CloseTerminal;
        workspace.Zoom += PersistZoom;
        terminals.Add(CreateTab(workspace));
        ShowTerminal(workspace);
    }

    private async void SplitTerminal(TerminalWorkspace workspace, TerminalTarget target, SplitAxis axis) =>
        await OpenTerminalAsync(target, workspace, axis);

    private SessionTab CreateTab(TerminalWorkspace workspace)
    {
        var title = new TextBlock { TextTrimming = TextTrimming.CharacterEllipsis, MaxWidth = 144, Classes = { "mono" } };
        var dot = new Border { Width = 6, Height = 6, CornerRadius = new CornerRadius(3), VerticalAlignment = VerticalAlignment.Center };
        var label = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, Children = { dot, title } };
        var select = new ActionButton { Content = label, Classes = { "quiet" } };
        select.Click += (_, _) => ShowTerminal(workspace);
        var close = new IconButton { Width = 24 };
        AutomationProperties.SetName(close, "Close session tab");
        ToolTip.SetTip(close, Shortcuts.Label("Close tab (Ctrl+Shift+W or middle-click)"));
        var glyph = new SvgIcon { Icon = "CloseGlyph" };
        glyph[!SvgIcon.StrokeProperty] = new DynamicResourceExtension("text/secondary.Brush");
        close.Content = glyph;
        close.Click += (_, _) => CloseTerminal(workspace);
        var surface = new Border
        {
            Classes = { "session-tab" },
            BorderThickness = new Thickness(1),
            Child = new StackPanel { Orientation = Orientation.Horizontal, Children = { select, close } },
        };
        surface.AddHandler(PointerPressedEvent, (_, e) =>
        {
            if (e.GetCurrentPoint(surface).Properties.PointerUpdateKind != PointerUpdateKind.MiddleButtonPressed)
                return;
            e.Handled = true;
            CloseTerminal(workspace);
        }, RoutingStrategies.Tunnel);
        var duplicate = new MenuItem { Header = "Duplicate active pane in new tab" };
        duplicate.Click += (_, _) => _ = OpenTerminalAsync(workspace.ActiveTarget);
        var closeTab = new MenuItem { Header = "Close tab" };
        closeTab.Click += (_, _) => CloseTerminal(workspace);
        surface.ContextMenu = new HostContextMenu { Items = { duplicate, new Separator(), closeTab } };
        SessionTabs.Children.Add(surface);
        return new SessionTab(workspace, surface, title, dot);
    }

    private void UpdateTab(TerminalWorkspace workspace)
    {
        var tab = terminals.Find(item => item.Workspace == workspace);
        if (tab is null)
            return;
        var active = ReferenceEquals(activeTerminal, workspace);
        tab.Title.Text = workspace.Title;
        if (active)
            Title = $"rsterm — {workspace.Title}";
        ToolTip.SetTip(tab.Title, $"{workspace.Title} · {workspace.Status}");
        tab.Title[!TextBlock.ForegroundProperty] = new DynamicResourceExtension(active
            ? "text/primary.Brush" : "text/secondary_readable.Brush");
        tab.Dot[!Border.BackgroundProperty] = new DynamicResourceExtension(workspace.Status switch
        {
            "Connected" => "accents/success.Brush",
            "Connecting" or "Verify host key" or "Authenticating" => "accents/warning.Brush",
            "Disconnected" => "accents/danger.Brush",
            "Exited (0)" => "text/secondary.Brush",
            var s when s.StartsWith("Exited", StringComparison.Ordinal) => "accents/warning.Brush",
            _ => "text/secondary.Brush",
        });
        tab.Surface.Classes.Set("selected", active);
    }

    private void RevealActiveTab()
    {
        if (activeTerminal is { } workspace)
            terminals.Find(tab => tab.Workspace == workspace)?.Surface.BringIntoView();
    }

    private void ShowTerminal(TerminalWorkspace workspace)
    {
        activeTerminal = lastTerminal = workspace;
        RememberView(false);
        DashboardLayout.IsVisible = false;
        TerminalHost.Content = workspace;
        TerminalHost.IsVisible = true;
        HostsTab.Classes.Remove("selected");
        SftpTab.Classes.Remove("selected");
        foreach (var tab in terminals)
            UpdateTab(tab.Workspace);
        Dispatcher.UIThread.Post(() =>
        {
            if (windowClosed || activeTerminal != workspace)
                return;
            RevealActiveTab();
            if (!AnyOverlayVisible())
                workspace.FocusTerminal();
        }, DispatcherPriority.Loaded);
    }

    private void ShowHosts()
    {
        activeTerminal = null;
        RememberView(true);
        TerminalHost.Content = null;
        TerminalHost.IsVisible = false;
        DashboardLayout.IsVisible = true;
        HostsTab.Classes.Set("selected", activeSection == VaultSection.Hosts);
        SftpTab.Classes.Set("selected", activeSection == VaultSection.Sftp);
        foreach (var tab in terminals)
            UpdateTab(tab.Workspace);
        Title = DashboardTitle(activeSection);
        if (activeSection == VaultSection.Sftp)
            SftpTab.Focus();
        else if (!HostsTab.Focus())
            NavHosts.Focus();
    }

    private async void CloseTerminal(TerminalWorkspace workspace)
    {
        var tab = terminals.Find(item => item.Workspace == workspace);
        if (tab is null)
            return;
        if (cachedSettings?.Settings.ConfirmCloseActiveTab == true && workspace.HasLiveSsh &&
            !await ConfirmCloseAsync(workspace))
            return;
        var index = terminals.IndexOf(tab);
        if (index < 0 || windowClosed)
            return;
        terminals.RemoveAt(index);
        SessionTabs.Children.Remove(tab.Surface);
        var next = terminals.Count == 0 ? null : terminals[Math.Min(index, terminals.Count - 1)].Workspace;
        if (lastTerminal == workspace)
            lastTerminal = next;
        if (activeTerminal == workspace)
        {
            if (next is null)
                ShowHosts();
            else
                ShowTerminal(next);
        }
        else if (activeTerminal is { } active && !active.IsKeyboardFocusWithin)
            active.FocusTerminal();
        workspace.Dispose();
    }

    private async Task<bool> ConfirmCloseAsync(TerminalWorkspace workspace)
    {
        var cancel = new ActionButton { Content = "Cancel", IsCancel = true, IsDefault = true };
        var close = new ActionButton { Content = "Close tab", Classes = { "danger" } };
        var dialog = new Window
        {
            Title = "Close SSH tab?", Width = 440, SizeToContent = SizeToContent.Height, CanResize = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new StackPanel
            {
                Classes = { "close-prompt" },
                Children =
                {
                    new TextBlock { Text = $"Closing {workspace.Title} will end all sessions in this tab.", TextWrapping = TextWrapping.Wrap },
                    new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right,
                        Classes = { "prompt-actions" }, Children = { cancel, close } },
                },
            },
        };
        dialog[!Window.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface.Brush");
        cancel.Click += (_, _) => dialog.Close(false);
        close.Click += (_, _) => dialog.Close(true);
        return await dialog.ShowDialog<bool>(this);
    }

    private void CloseAllTerminals()
    {
        windowClosed = true;
        foreach (var tab in terminals)
            tab.Workspace.Dispose();
        terminals.Clear();
    }

    private async void PersistZoom(float size)
    {
        terminalFontSize = Math.Clamp(size, 9, 24);
        foreach (var tab in terminals)
            tab.Workspace.SetFontSize(terminalFontSize.Value);
        await zoomWrites.WaitAsync();
        try
        {
            var latest = terminalFontSize.Value;
            await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                vault.SetTerminalFontSize(latest);
            });
        }
        catch (VaultException error)
        {
            if (!windowClosed)
                await ShowConnectionMessageAsync(error.Message);
        }
        finally { zoomWrites.Release(); }
    }

    private async Task ShowConnectionMessageAsync(string message)
    {
        var close = new ActionButton { Content = "Close", HorizontalAlignment = HorizontalAlignment.Right, IsCancel = true };
        var dialog = new Window
        {
            Title = "SSH connection", Width = 440, SizeToContent = SizeToContent.Height, CanResize = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new StackPanel
            {
                Margin = new Thickness(20), Spacing = 15,
                Children = { new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap }, close },
            },
        };
        dialog[!Window.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface.Brush");
        close.Click += (_, _) => dialog.Close();
        await dialog.ShowDialog(this);
    }
}
