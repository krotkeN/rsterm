using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class TerminalWorkspace
{
    private readonly DispatcherTimer dockedTimer = new() { Interval = TimeSpan.FromMilliseconds(150) };
    private sealed class DockedSession(SftpClient client)
    {
        public SftpClient Client { get; } = client;
        public SftpTransferStrip Strip { get; } = new();
        public string Path = "/";
        public string? LastCwd;
        public string? Error;
        public SftpEntryDto[] Entries = [];
        public int Version;
        public bool Polling;
        public bool Loading;
        public bool Invalidated;
    }

    private readonly Dictionary<TerminalPaneView, DockedSession> docks = [];
    private DockedSession? dock;
    internal SftpClient? ActiveSftp => dock?.Client;
    private string dockedSftpDir => dock?.Path ?? "/";
    private bool followCwd = true;
    private string dockedDoubleClickAction = "download";
    private string dockedEditorCommand = "";
    private bool dockedShowHidden;

    private void InitializeDockedSftpAndTunnels()
    {
        dockedTimer.Tick += (_, _) => PollDockedSftpAndTunnels();
        dockedTimer.Start();

        SftpPanel.AddHandler(DragDrop.DragOverEvent, OnDockedSftpDragOver);
        SftpPanel.AddHandler(DragDrop.DragLeaveEvent, (_, _) => DockedDropOverlay.IsVisible = false);
        SftpPanel.AddHandler(DragDrop.DropEvent, OnDockedSftpDrop);
    }

    internal void ApplySftpSettings(AppSettingsDto settings)
    {
        SideMode.IsVisible = settings.HostNavigationMode != "hosts_tab_only";
        if (!SideMode.IsVisible && hostMode) SetSideMode(false);
        if (settings.HostNavigationMode == "sidebar_only" && !hostMode) SetSideMode(true);
        followCwd = settings.Osc7FollowSftp;
        FollowCwdBtn.Classes.Set("selected", followCwd);
        dockedDoubleClickAction = settings.SftpDoubleClickAction;
        dockedEditorCommand = settings.SftpEditorCommand;
        dockedShowHidden = settings.SftpShowHidden;
        RenderDockedSftpRows();
    }

    internal SessionClient? ActiveConnectedSession =>
        tree.Active.IsConnected && !tree.Active.Target.IsLocal ? tree.Active.Session : null;
    internal string? ActiveHostId => tree.Active.Target.IsLocal ? null : tree.Active.Target.HostId;

    internal void SyncDockedSftpToActivePane()
    {
        var active = tree.Active;
        if (active.Target.IsLocal || !active.IsConnected)
        {
            dock = null;
            TransferHost.Content = null;
            SftpPath.Text = active.Cwd ?? (active.Target.IsLocal ? "Local shell" : "Waiting for SSH session…");
            RenderDockedSftpEmpty(active.Target.IsLocal ? "SFTP is available for SSH sessions only." : "Connect to an SSH session to browse files.");
            return;
        }

        if (!docks.TryGetValue(active, out var state))
        {
            try { state = new DockedSession(active.Session.OpenSftp()); }
            catch (VaultException error)
            {
                dock = null;
                TransferHost.Content = null;
                RenderDockedSftpEmpty(error.Message);
                return;
            }
            docks.Add(active, state);
            state.Strip.CancelTransferRequested += id => RunDockedAction(state, () => state.Client.CancelTransfer(id));
            state.Strip.RetryEditRequested += id => RunDockedAction(state, () => state.Client.RetryEdit(id));
            state.Strip.StopEditRequested += id => RunDockedAction(state, () => state.Client.StopEdit(id), () => state.Strip.RemoveEdit(id));
        }
        if (dock != state)
        {
            dock = state;
            TransferHost.Content = state.Strip;
            SftpPath.Text = state.Error ?? state.Path;
            ToolTip.SetTip(SftpPath, SftpPath.Text);
            RenderDockedSftpRows();
        }
        if (followCwd && !string.IsNullOrWhiteSpace(active.Cwd) && active.Cwd != state.LastCwd)
        {
            state.LastCwd = active.Cwd;
            _ = LoadDockedSftpDirAsync(SftpHelpers.EscapeRemotePath(active.Cwd));
        }
        else if (state.Version == 0 || state.Invalidated)
            _ = LoadDockedSftpDirAsync(state.Version == 0 ? null : state.Path);
    }

    private void ReleaseDock(TerminalPaneView pane)
    {
        if (!docks.Remove(pane, out var state)) return;
        if (dock == state)
        {
            dock = null;
            TransferHost.Content = null;
        }
        state.Client.Dispose();
    }

    private void ReportDockedError(DockedSession state, Exception error)
    {
        if (disposed || state.Client.IsClosed) return;
        state.Error = error.Message;
        if (dock == state)
        {
            SftpPath.Text = error.Message;
            ToolTip.SetTip(SftpPath, error.Message);
        }
    }

    private async void RunDockedAction(DockedSession state, Action operation, Action? completed = null)
    {
        try
        {
            await Task.Run(operation);
            if (!disposed && !state.Client.IsClosed) completed?.Invoke();
        }
        catch (Exception error) { ReportDockedError(state, error); }
    }

    private void PollDockedSftpAndTunnels()
    {
        if (disposed) return;
        foreach (var state in docks.Values)
            if (!state.Polling) PollDocked(state);
        UpdateTunnelsBadge();
    }

    private async void PollDocked(DockedSession state)
    {
        state.Polling = true;
        try
        {
            var events = await Task.Run(state.Client.PollEvents);
            if (disposed || state.Client.IsClosed) return;
            foreach (var ev in events)
            {
                if (ev.Kind is "transferProgress" or "editStatus")
                    state.Strip.ApplyEvent(ev);
                else if (ev.Kind == "directoryInvalidated" && (ev.Path == state.Path || string.IsNullOrEmpty(ev.Path)))
                    state.Invalidated = true;
            }
            if (dock == state && state.Invalidated && !state.Loading)
                await LoadDockedSftpDirAsync(state.Path);
        }
        catch (Exception error) { ReportDockedError(state, error); }
        finally { state.Polling = false; }
    }

    private async Task LoadDockedSftpDirAsync(string? path)
    {
        if (dock is not { } state) return;
        var version = ++state.Version;
        state.Invalidated = false;
        state.Loading = true;
        try
        {
            var listing = await Task.Run(() => state.Client.ListDir(path));
            if (disposed || state.Client.IsClosed || version != state.Version) return;
            state.Path = listing.Path;
            state.Entries = listing.Entries;
            state.Error = null;
            if (dock != state) return;
            SftpPath.Text = listing.Path;
            ToolTip.SetTip(SftpPath, listing.Path);
            RenderDockedSftpRows();
        }
        catch (Exception error)
        {
            if (version == state.Version) ReportDockedError(state, error);
        }
        finally
        {
            if (version == state.Version) state.Loading = false;
        }
    }

    private void RenderDockedSftpEmpty(string message)
    {
        DockedSftpRows.Children.Clear();
        DockedSftpRows.Children.Add(new TextBlock
        {
            Text = message,
            Classes = { "caption" },
            Margin = new Thickness(6, 10),
            TextWrapping = TextWrapping.Wrap,
        });
    }

    private void RenderDockedSftpRows()
    {
        DockedSftpRows.Children.Clear();
        if (dock is not { } state)
            return;
        var sorted = SftpHelpers.SortEntries(state.Entries, SftpSortColumn.Name, descending: false, dockedShowHidden);
        if (sorted.Length == 0)
        {
            RenderDockedSftpEmpty("Empty directory.");
            return;
        }
        foreach (var entry in sorted)
        {
            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 8 };
            var icon = new SvgIcon { Icon = entry.IsDirectory ? "FolderGlyph" : "ServerGlyph", VerticalAlignment = VerticalAlignment.Center };
            icon[!SvgIcon.StrokeProperty] = new DynamicResourceExtension(entry.IsDirectory ? "accents/primary.Brush" : "text/secondary.Brush");
            var name = new TextBlock { Text = entry.Name, FontSize = 12, TextTrimming = TextTrimming.CharacterEllipsis, VerticalAlignment = VerticalAlignment.Center };
            var meta = new TextBlock { Text = entry.IsDirectory ? "dir" : SftpHelpers.FormatSize(entry.Size), Classes = { "mono" }, VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(name, 1);
            Grid.SetColumn(meta, 2);
            grid.Children.Add(icon);
            grid.Children.Add(name);
            grid.Children.Add(meta);

            var menu = new HostContextMenu();
            if (!entry.IsDirectory)
            {
                var dl = new MenuItem { Header = "Download…" };
                dl.Click += async (_, _) => await DownloadDockedFileAsync(entry);
                var edit = new MenuItem { Header = "Edit Locally" };
                edit.Click += (_, _) => EditDockedFileLocally(entry);
                menu.Items.Add(dl);
                menu.Items.Add(edit);
                menu.Items.Add(new Separator());
            }
            var copyPath = new MenuItem { Header = "Copy Path" };
            copyPath.Click += async (_, _) =>
            {
                if (TopLevel.GetTopLevel(this)?.Clipboard is { } cb)
                    await cb.SetTextAsync(entry.Path);
            };
            var del = new MenuItem { Header = "Delete" };
            del.Click += async (_, _) =>
            {
                if (dock == state && ActiveSftp is { IsClosed: false } active &&
                    await SftpBrowserView.ConfirmAsync(this, "Delete Remote Item", $"Permanently delete {entry.Path}?"))
                {
                    try
                    {
                        await Task.Run(() => active.Delete(entry.Path, recursive: entry.IsDirectory));
                        if (dock == state) await LoadDockedSftpDirAsync(state.Path);
                        else state.Invalidated = true;
                    }
                    catch (Exception error) { ReportDockedError(state, error); }
                }
            };
            menu.Items.Add(copyPath);
            menu.Items.Add(del);

            var row = new Border
            {
                Classes = { "palette-row" },
                Padding = new Thickness(8, 6),
                Child = grid,
                ContextMenu = menu,
            };
            row.DoubleTapped += async (_, _) =>
            {
                if (entry.IsDirectory)
                {
                    followCwd = false;
                    FollowCwdBtn.Classes.Set("selected", false);
                    await LoadDockedSftpDirAsync(entry.Path);
                }
                else if (dockedDoubleClickAction == "edit_locally")
                    EditDockedFileLocally(entry);
                else
                    await DownloadDockedFileAsync(entry);
            };
            DockedSftpRows.Children.Add(row);
        }
    }

    private void ToggleFollowCwd(object? sender, RoutedEventArgs e)
    {
        followCwd = !followCwd;
        FollowCwdBtn.Classes.Set("selected", followCwd);
        if (followCwd && !string.IsNullOrWhiteSpace(tree.Active.Cwd))
        {
            if (dock is null) return;
            dock.LastCwd = tree.Active.Cwd;
            _ = LoadDockedSftpDirAsync(SftpHelpers.EscapeRemotePath(tree.Active.Cwd));
        }
    }

    private void DockedSftpUp(object? sender, RoutedEventArgs e)
    {
        if (ActiveSftp is null) return;
        followCwd = false;
        FollowCwdBtn.Classes.Set("selected", false);
        _ = LoadDockedSftpDirAsync(SftpHelpers.ParentRemotePath(dockedSftpDir));
    }

    private void RefreshDockedSftp(object? sender, RoutedEventArgs e) => _ = LoadDockedSftpDirAsync(dockedSftpDir);

    private async void UploadDockedSftp(object? sender, RoutedEventArgs e)
    {
        if (ActiveSftp is not { IsClosed: false } active || TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage)
            return;
        var files = await storage.OpenFilePickerAsync(new FilePickerOpenOptions { Title = "Upload files", AllowMultiple = true });
        var paths = files.Select(f => f.TryGetLocalPath()).Where(p => !string.IsNullOrWhiteSpace(p)).Cast<string>().ToArray();
        if (paths.Length > 0)
            EnqueueDockedUpload(active, paths);
    }

    private void OnDockedSftpDragOver(object? sender, DragEventArgs e)
    {
        if (ActiveSftp is not { IsClosed: false }) return;
        if (e.DataTransfer.TryGetFiles() is { Length: > 0 })
        {
            e.DragEffects = DragDropEffects.Copy;
            DockedDropLabel.Text = $"Drop to upload into {dockedSftpDir}";
            DockedDropOverlay.IsVisible = true;
            e.Handled = true;
        }
    }

    private void OnDockedSftpDrop(object? sender, DragEventArgs e)
    {
        DockedDropOverlay.IsVisible = false;
        if (ActiveSftp is not { IsClosed: false } active) return;
        if (e.DataTransfer.TryGetFiles() is { Length: > 0 } files)
        {
            var paths = files.Select(f => f.TryGetLocalPath()).Where(p => !string.IsNullOrWhiteSpace(p)).Cast<string>().ToArray();
            if (paths.Length > 0)
                EnqueueDockedUpload(active, paths);
        }
    }

    private async void EnqueueDockedUpload(SftpClient active, string[] paths)
    {
        if (dock is not { } state || state.Client != active) return;
        var directory = state.Path;
        try
        {
            var started = await Task.Run(() => active.UploadPaths(paths, directory));
            if (disposed || active.IsClosed) return;
            foreach (var transfer in started)
                state.Strip.RegisterTransfer(transfer.Id, transfer.Name, transfer.Direction);
        }
        catch (Exception error) { ReportDockedError(state, error); }
    }

    private async Task DownloadDockedFileAsync(SftpEntryDto entry)
    {
        if (dock is not { } state || TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage) return;
        try
        {
            var target = await storage.SaveFilePickerAsync(new FilePickerSaveOptions
            {
                Title = "Download file", SuggestedFileName = entry.Name, ShowOverwritePrompt = true,
            });
            var dest = target?.TryGetLocalPath();
            if (string.IsNullOrWhiteSpace(dest) || disposed || dock != state) return;
            var id = await Task.Run(() => state.Client.Download(entry.Path, dest, overwrite: true));
            if (!disposed && !state.Client.IsClosed) state.Strip.RegisterTransfer(id, entry.Name, "download");
        }
        catch (Exception error) { ReportDockedError(state, error); }
    }

    private async void EditDockedFileLocally(SftpEntryDto entry)
    {
        if (dock is not { } state) return;
        try
        {
            var started = await Task.Run(() => state.Client.EditLocally(entry.Path, dockedEditorCommand));
            if (!disposed && !state.Client.IsClosed) state.Strip.RegisterEdit(started);
        }
        catch (Exception error) { ReportDockedError(state, error); }
    }

    // ==================== Live Port Forwarding Popover ====================

    private void UpdateTunnelsBadge()
    {
        if (tree.Active.Target.IsLocal)
        {
            TunnelsButton.Content = "Tunnels: SSH only";
            return;
        }
        if (!tree.Active.IsConnected)
        {
            TunnelsButton.Content = "Tunnels: 0";
            return;
        }
        try
        {
            var active = tree.Active.Session.ListActiveForwards();
            var running = active.Count(f => f.State is "active" or "starting");
            TunnelsButton.Content = running == 1 ? "Tunnels: 1 active" : $"Tunnels: {running}";
        }
        catch (VaultException error)
        {
            TunnelsButton.Content = "Tunnels unavailable";
            ToolTip.SetTip(TunnelsButton, error.Message);
        }
    }

    private void OpenTunnelsPopover(object? sender, RoutedEventArgs e) => PopulateTunnelsFlyout();

    private void PopulateTunnelsFlyout()
    {
        TunnelErrorText.IsVisible = false;
        ActiveTunnelsList.Children.Clear();
        SavedTunnelsList.Children.Clear();

        if (tree.Active.Target.IsLocal)
        {
            TunnelsFlyoutSummary.Text = "SSH only";
            ActiveTunnelsList.Children.Add(new TextBlock
            {
                Text = "Port forwarding is available for SSH sessions only.",
                Classes = { "caption" },
                TextWrapping = TextWrapping.Wrap,
            });
            return;
        }

        if (!tree.Active.IsConnected)
        {
            TunnelsFlyoutSummary.Text = "Disconnected";
            ActiveTunnelsList.Children.Add(new TextBlock { Text = "Connect to an SSH session to manage live tunnels.", Classes = { "caption" } });
            return;
        }

        ActiveForwardDto[] activeForwards = [];
        try { activeForwards = tree.Active.Session.ListActiveForwards(); }
        catch (VaultException error)
        {
            TunnelErrorText.Text = error.Message;
            TunnelErrorText.IsVisible = true;
            return;
        }
        TunnelsFlyoutSummary.Text = $"{activeForwards.Count(f => f.State == "active")} active";

        if (activeForwards.Length == 0)
        {
            ActiveTunnelsList.Children.Add(new TextBlock { Text = "No active tunnels on this session.", Classes = { "caption" } });
        }
        else
        {
            foreach (var fwd in activeForwards)
            {
                var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 8 };
                var desc = fwd.Kind == "dynamic"
                    ? $"{fwd.BoundAddress ?? $"{fwd.BindIp}:{fwd.BindPort}"} (SOCKS5)"
                    : $"{fwd.BoundAddress ?? $"{fwd.BindIp}:{fwd.BindPort}"} → {fwd.DestinationHost}:{fwd.DestinationPort}";
                var info = new StackPanel
                {
                    Spacing = 1,
                    Children =
                    {
                        new TextBlock { Text = $"{fwd.Name} · {fwd.State}", FontSize = 12, FontWeight = FontWeight.SemiBold },
                        new TextBlock { Text = fwd.Error ?? desc, Classes = { fwd.Error is not null ? "error" : "mono" }, TextTrimming = TextTrimming.CharacterEllipsis },
                    },
                };
                var stopBtn = new ActionButton { Content = "Stop", Classes = { "danger" }, Height = 24, FontSize = 11 };
                stopBtn.Click += (_, _) =>
                {
                    tree.Active.Session.StopForward(fwd.Id);
                    UpdateTunnelsBadge();
                    PopulateTunnelsFlyout();
                };
                Grid.SetColumn(stopBtn, 1);
                grid.Children.Add(info);
                grid.Children.Add(stopBtn);
                ActiveTunnelsList.Children.Add(grid);
            }
        }

        ForwardRuleDto[] savedRules = [];
        try
        {
            using var vault = VaultClient.Open();
            savedRules = vault.ListForwards();
        }
        catch (VaultException error)
        {
            TunnelErrorText.Text = error.Message;
            TunnelErrorText.IsVisible = true;
            return;
        }

        var applicable = savedRules.Where(r => r.HostId is null || r.HostId == tree.Active.Target.HostId).ToArray();
        if (applicable.Length == 0)
        {
            SavedTunnelsList.Children.Add(new TextBlock { Text = "No saved rules for this host.", Classes = { "caption" } });
        }
        else
        {
            foreach (var rule in applicable)
            {
                var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 8 };
                var spec = rule.Kind == "dynamic"
                    ? $"-D {rule.BindIp}:{rule.BindPort}"
                    : $"{(rule.Kind == "remote" ? "-R" : "-L")} {rule.BindIp}:{rule.BindPort} → {rule.DestinationHost}:{rule.DestinationPort}";
                var info = new StackPanel
                {
                    Spacing = 1,
                    Children =
                    {
                        new TextBlock { Text = rule.Name, FontSize = 12, FontWeight = FontWeight.Medium },
                        new TextBlock { Text = spec, Classes = { "mono" }, TextTrimming = TextTrimming.CharacterEllipsis },
                    },
                };
                var startBtn = new ActionButton { Content = "Start", Height = 24, FontSize = 11 };
                startBtn.Click += (_, _) => StartForwardRuleOnActiveSession(new StartForwardRequest(
                    rule.Name, rule.Kind, rule.BindIp, rule.BindPort, rule.DestinationHost, rule.DestinationPort));
                Grid.SetColumn(startBtn, 1);
                grid.Children.Add(info);
                grid.Children.Add(startBtn);
                SavedTunnelsList.Children.Add(grid);
            }
        }
    }

    private void StartQuickTunnel(object? sender, RoutedEventArgs e)
    {
        TunnelErrorText.IsVisible = false;
        if (tree.Active.Target.IsLocal)
        {
            TunnelErrorText.Text = "Port forwarding is available for SSH sessions only.";
            TunnelErrorText.IsVisible = true;
            return;
        }
        if (!ushort.TryParse(QuickBindPortBox.Text?.Trim(), out var bindPort))
        {
            TunnelErrorText.Text = "Enter a valid local bind port (0 for auto).";
            TunnelErrorText.IsVisible = true;
            return;
        }
        if (!ushort.TryParse(QuickDestPortBox.Text?.Trim(), out var destPort) || destPort == 0)
        {
            TunnelErrorText.Text = "Enter a destination port from 1 to 65535.";
            TunnelErrorText.IsVisible = true;
            return;
        }
        var destHost = string.IsNullOrWhiteSpace(QuickDestHostBox.Text) ? "127.0.0.1" : QuickDestHostBox.Text.Trim();
        StartForwardRuleOnActiveSession(new StartForwardRequest($"Local :{bindPort}", "local", "127.0.0.1", bindPort, destHost, destPort));
    }

    private void StartForwardRuleOnActiveSession(StartForwardRequest req)
    {
        TunnelErrorText.IsVisible = false;
        try
        {
            tree.Active.Session.StartForward(req);
            UpdateTunnelsBadge();
            PopulateTunnelsFlyout();
        }
        catch (VaultException error)
        {
            TunnelErrorText.Text = error.Message;
            TunnelErrorText.IsVisible = true;
        }
    }
}
