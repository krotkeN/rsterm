using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Avalonia.Threading;
using CommunityToolkit.Mvvm.Input;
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
        SizeChanged += (_, args) => SessionTabViewport.MaxWidth = Math.Max(120, args.NewSize.Width - 340);
        Search.Submitted += () => _ = ConnectQuickInputAsync();
        var shortcut = OperatingSystem.IsMacOS() ? KeyModifiers.Meta : KeyModifiers.Control;
        AddShortcut(Key.H, shortcut | KeyModifiers.Shift, ShowHosts);
        AddShortcut(Key.T, shortcut | KeyModifiers.Shift, () => _ = OpenLocalTerminalAsync());
        AddShortcut(Key.W, shortcut, () => { if (activeTerminal is { } tab) CloseTerminal(tab); });
        AddShortcut(Key.F, shortcut | KeyModifiers.Shift, () => activeTerminal?.FocusSearch());
        AddShortcut(Key.B, shortcut | KeyModifiers.Shift, () => activeTerminal?.ToggleBroadcast());
        AddShortcut(Key.D, shortcut, () => activeTerminal?.RequestSplit(SplitAxis.Horizontal));
        AddShortcut(Key.D, shortcut | KeyModifiers.Shift, () => activeTerminal?.RequestSplit(SplitAxis.Vertical));
    }

    private void AddShortcut(Key key, KeyModifiers modifiers, Action execute) =>
        KeyBindings.Add(new KeyBinding { Gesture = new KeyGesture(key, modifiers), Command = new RelayCommand(execute) });

    private void OpenQuickConnect()
    {
        ShowHosts();
        Search.FocusInput();
    }

    private void SelectHosts(object? sender, RoutedEventArgs args) => ShowHosts();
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
        var forward = input.StartsWith("ssh -A ", StringComparison.Ordinal);
        var destination = forward ? input[7..].Trim() : input;
        var target = destination.StartsWith("ssh ", StringComparison.Ordinal) ? destination[4..].Trim() : destination;
        var at = target.IndexOf('@');
        var host = at >= 0 ? target[(at + 1)..] : target;
        return OpenTerminalAsync(new TerminalTarget(destination, host, at >= 0 ? target[..at] : null, ForwardAgent: forward));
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
                var snippets = split is null ? vault.ListSnippets() : [];
                var session = target.IsLocal
                    ? vault.OpenLocalShell(target.LocalShell, target.LocalCwd)
                    : target.HostId is { } id
                        ? vault.ConnectSaved(id)
                        : vault.ConnectAdhoc(target.Destination, target.ForwardAgent);
                return (Session: session, Font: font, Snippets: snippets);
            });
            session = result.Session;
            if (windowClosed || (split is not null && !terminals.Any(tab => tab.Workspace == split)))
                return;
            terminalFontSize ??= result.Font;
            var pane = new TerminalPaneView(this, target, session, terminalFontSize.Value);
            if (cachedSettings is { } bundle)
            {
                pane.SetLineHeight(bundle.Settings.TerminalLineHeight);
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
                if (cachedSettings is { } activeBundle)
                    workspace.ApplySftpSettings(activeBundle.Settings);
                workspace.Changed += UpdateTab;
                workspace.SplitRequested += SplitTerminal;
                workspace.SnippetRunRequested += (_, snippet) => TriggerSnippet(snippet, workspace);
                workspace.CloseRequested += CloseTerminal;
                workspace.Zoom += PersistZoom;
                terminals.Add(CreateTab(workspace));
                ShowTerminal(workspace);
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
        ToolTip.SetTip(close, "Close session tab");
        var glyph = new SvgIcon { Icon = "CloseGlyph" };
        glyph[!SvgIcon.StrokeProperty] = new DynamicResourceExtension("text/secondary.Brush");
        close.Content = glyph;
        close.Click += (_, _) => CloseTerminal(workspace);
        var surface = new Border
        {
            CornerRadius = new CornerRadius(10),
            BorderThickness = new Thickness(1),
            Child = new StackPanel { Orientation = Orientation.Horizontal, Children = { select, close } },
        };
        surface[!Border.BorderBrushProperty] = new DynamicResourceExtension("borders/subtle.Brush");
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
        tab.Surface[!Border.BackgroundProperty] = new DynamicResourceExtension(active
            ? "backgrounds/surface_elevated.Brush" : "backgrounds/canvas.Brush");
    }

    private void ShowTerminal(TerminalWorkspace workspace)
    {
        activeTerminal = lastTerminal = workspace;
        DashboardLayout.IsVisible = false;
        TerminalHost.Content = workspace;
        TerminalHost.IsVisible = true;
        HostsTab.Classes.Remove("selected");
        SftpTab.Classes.Remove("selected");
        foreach (var tab in terminals)
            UpdateTab(tab.Workspace);
        terminals.Find(tab => tab.Workspace == workspace)?.Surface.BringIntoView();
        Dispatcher.UIThread.Post(workspace.FocusTerminal, DispatcherPriority.Input);
    }

    private void ShowHosts()
    {
        activeTerminal = null;
        TerminalHost.Content = null;
        TerminalHost.IsVisible = false;
        DashboardLayout.IsVisible = true;
        HostsTab.Classes.Set("selected", activeSection != VaultSection.Sftp);
        SftpTab.Classes.Set("selected", activeSection == VaultSection.Sftp);
        foreach (var tab in terminals)
            UpdateTab(tab.Workspace);
        HostsTab.Focus();
    }

    private void CloseTerminal(TerminalWorkspace workspace)
    {
        var tab = terminals.Find(item => item.Workspace == workspace);
        if (tab is null)
            return;
        terminals.Remove(tab);
        SessionTabs.Children.Remove(tab.Surface);
        var next = terminals.LastOrDefault()?.Workspace;
        if (lastTerminal == workspace)
            lastTerminal = next;
        if (activeTerminal == workspace)
        {
            if (next is null)
                ShowHosts();
            else
                ShowTerminal(next);
        }
        workspace.Dispose();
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
