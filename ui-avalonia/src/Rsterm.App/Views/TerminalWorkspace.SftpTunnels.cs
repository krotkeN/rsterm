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
    private SftpClient? dockedSftp;
    private TerminalPaneView? dockedSftpPane;
    private string dockedSftpDir = "/";
    private string? lastFollowedCwd;
    private bool followCwd = true;
    private bool dockedSftpLoading;
    private string dockedDoubleClickAction = "download";
    private string dockedEditorCommand = "";
    private bool dockedShowHidden;
    private SftpEntryDto[] dockedEntries = [];

    private void InitializeDockedSftpAndTunnels()
    {
        dockedTimer.Tick += (_, _) => PollDockedSftpAndTunnels();
        dockedTimer.Start();

        DockedTransferStrip.CancelTransferRequested += id => dockedSftp?.CancelTransfer(id);
        DockedTransferStrip.RetryEditRequested += id =>
        {
            try { dockedSftp?.RetryEdit(id); } catch { }
        };
        DockedTransferStrip.StopEditRequested += id =>
        {
            try { dockedSftp?.StopEdit(id); DockedTransferStrip.RemoveEdit(id); } catch { }
        };

        SftpPanel.AddHandler(DragDrop.DragOverEvent, OnDockedSftpDragOver);
        SftpPanel.AddHandler(DragDrop.DragLeaveEvent, (_, _) => DockedDropOverlay.IsVisible = false);
        SftpPanel.AddHandler(DragDrop.DropEvent, OnDockedSftpDrop);
    }

    internal void ApplySftpSettings(AppSettingsDto settings)
    {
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
        if (active.Target.IsLocal)
        {
            if (dockedSftpPane is not null)
                DetachDockedSftp();
            SftpPath.Text = active.Cwd ?? "Local shell";
            RenderDockedSftpEmpty("SFTP is available for SSH sessions only.");
            return;
        }
        if (!active.IsConnected)
        {
            if (dockedSftpPane is not null)
                DetachDockedSftp();
            SftpPath.Text = active.Cwd ?? "Waiting for SSH session…";
            RenderDockedSftpEmpty("Connect to an SSH session to browse files.");
            return;
        }

        if (!ReferenceEquals(dockedSftpPane, active) || dockedSftp is null || dockedSftp.IsClosed)
        {
            DetachDockedSftp();
            try
            {
                dockedSftp = active.Session.OpenSftp();
                dockedSftpPane = active;
                lastFollowedCwd = active.Cwd;
                _ = LoadDockedSftpDirAsync(followCwd && !string.IsNullOrWhiteSpace(active.Cwd) ? active.Cwd : null);
            }
            catch (VaultException error)
            {
                RenderDockedSftpEmpty(error.Message);
            }
            return;
        }

        if (followCwd && !string.IsNullOrWhiteSpace(active.Cwd) && active.Cwd != lastFollowedCwd)
        {
            lastFollowedCwd = active.Cwd;
            _ = LoadDockedSftpDirAsync(active.Cwd);
        }
    }

    private void DetachDockedSftp()
    {
        dockedSftp?.Dispose();
        dockedSftp = null;
        dockedSftpPane = null;
        dockedEntries = [];
        lastFollowedCwd = null;
        DockedTransferStrip.Reset();
    }

    private void PollDockedSftpAndTunnels()
    {
        if (disposed)
            return;
        if (dockedSftp is { IsClosed: false } active)
        {
            foreach (var ev in active.PollEvents())
            {
                if (ev.Kind is "transferProgress" or "editStatus")
                    DockedTransferStrip.ApplyEvent(ev);
                else if (ev.Kind == "directoryInvalidated" && (ev.Path == dockedSftpDir || string.IsNullOrEmpty(ev.Path)))
                    _ = LoadDockedSftpDirAsync(dockedSftpDir);
            }
        }
        UpdateTunnelsBadge();
    }

    private async Task LoadDockedSftpDirAsync(string? path)
    {
        if (dockedSftpLoading || dockedSftp is not { IsClosed: false } active)
            return;
        dockedSftpLoading = true;
        try
        {
            var listing = await Task.Run(() => active.ListDir(path));
            if (disposed || !ReferenceEquals(active, dockedSftp))
                return;
            dockedSftpDir = listing.Path;
            dockedEntries = listing.Entries;
            SftpPath.Text = dockedSftpDir;
            RenderDockedSftpRows();
        }
        catch (VaultException error)
        {
            RenderDockedSftpEmpty(error.Message);
        }
        finally
        {
            dockedSftpLoading = false;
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
        if (dockedSftp is null)
            return;
        var sorted = SftpHelpers.SortEntries(dockedEntries, SftpSortColumn.Name, descending: false, dockedShowHidden);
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
                if (dockedSftp is { IsClosed: false } active)
                {
                    try
                    {
                        await Task.Run(() => active.Delete(entry.Path, recursive: entry.IsDirectory));
                        await LoadDockedSftpDirAsync(dockedSftpDir);
                    }
                    catch { }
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
            lastFollowedCwd = tree.Active.Cwd;
            _ = LoadDockedSftpDirAsync(tree.Active.Cwd);
        }
    }

    private void DockedSftpUp(object? sender, RoutedEventArgs e)
    {
        if (dockedSftp is null) return;
        followCwd = false;
        FollowCwdBtn.Classes.Set("selected", false);
        _ = LoadDockedSftpDirAsync(SftpHelpers.ParentRemotePath(dockedSftpDir));
    }

    private void RefreshDockedSftp(object? sender, RoutedEventArgs e) => _ = LoadDockedSftpDirAsync(dockedSftpDir);

    private async void UploadDockedSftp(object? sender, RoutedEventArgs e)
    {
        if (dockedSftp is not { IsClosed: false } active || TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage)
            return;
        var files = await storage.OpenFilePickerAsync(new FilePickerOpenOptions { Title = "Upload files", AllowMultiple = true });
        var paths = files.Select(f => f.TryGetLocalPath()).Where(p => !string.IsNullOrWhiteSpace(p)).Cast<string>().ToArray();
        if (paths.Length > 0)
            EnqueueDockedUpload(active, paths);
    }

    private void OnDockedSftpDragOver(object? sender, DragEventArgs e)
    {
        if (dockedSftp is not { IsClosed: false }) return;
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
        if (dockedSftp is not { IsClosed: false } active) return;
        if (e.DataTransfer.TryGetFiles() is { Length: > 0 } files)
        {
            var paths = files.Select(f => f.TryGetLocalPath()).Where(p => !string.IsNullOrWhiteSpace(p)).Cast<string>().ToArray();
            if (paths.Length > 0)
                EnqueueDockedUpload(active, paths);
        }
    }

    private void EnqueueDockedUpload(SftpClient active, string[] paths)
    {
        try
        {
            foreach (var started in active.UploadPaths(paths, dockedSftpDir))
                DockedTransferStrip.RegisterTransfer(started.Id, started.Name, started.Direction);
        }
        catch { }
    }

    private async Task DownloadDockedFileAsync(SftpEntryDto entry)
    {
        if (dockedSftp is not { IsClosed: false } active || TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage)
            return;
        var target = await storage.SaveFilePickerAsync(new FilePickerSaveOptions { Title = "Download file", SuggestedFileName = entry.Name });
        var dest = target?.TryGetLocalPath();
        if (string.IsNullOrWhiteSpace(dest)) return;
        try
        {
            var id = active.Download(entry.Path, dest);
            DockedTransferStrip.RegisterTransfer(id, entry.Name, "download");
        }
        catch { }
    }

    private void EditDockedFileLocally(SftpEntryDto entry)
    {
        if (dockedSftp is not { IsClosed: false } active) return;
        try
        {
            var started = active.EditLocally(entry.Path, dockedEditorCommand);
            DockedTransferStrip.RegisterEdit(started);
        }
        catch { }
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
        catch { }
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
        try { activeForwards = tree.Active.Session.ListActiveForwards(); } catch { }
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
        catch { }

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
