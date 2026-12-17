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

public sealed partial class SftpBrowserView : UserControl, IDisposable
{
    private static readonly DataFormat<string> LocalDragFormat = DataFormat.CreateStringApplicationFormat("rsterm.sftp.localpaths");
    private static readonly DataFormat<string> RemoteDragFormat = DataFormat.CreateStringApplicationFormat("rsterm.sftp.remotepath");

    private sealed record HostItem(string? Id, string Label)
    {
        public override string ToString() => Label;
    }

    private readonly DispatcherTimer pollTimer;
    private readonly Stack<string> localBack = new();
    private readonly Stack<string> localForward = new();
    private readonly Stack<string> remoteBack = new();
    private readonly Stack<string> remoteForward = new();

    private string localDir = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
    private string remoteDir = "/";
    private SftpEntryDto[] localEntries = [];
    private SftpEntryDto[] remoteEntries = [];
    private SftpEntryDto? selectedLocal;
    private SftpEntryDto? selectedRemote;
    private SftpSortColumn localSort = SftpSortColumn.Name;
    private bool localDesc;
    private bool localHidden;
    private SftpSortColumn remoteSort = SftpSortColumn.Name;
    private bool remoteDesc;
    private bool remoteHidden;
    private SftpClient? sftp;
    private bool polling;
    private int connectionVersion;
    private int directoryVersion;
    private string? savedHostId;
    internal event Action<string>? HostConnected;
    private bool remoteConnected;
    private bool prompting;
    private bool disposed;
    private string doubleClickAction = "download";
    private string editorCommand = "";
    private string? activeDropFolderPath;

    public SftpBrowserView()
    {
        InitializeComponent();
        if (string.IsNullOrWhiteSpace(localDir) || !Directory.Exists(localDir))
            localDir = Directory.GetCurrentDirectory();

        pollTimer = new DispatcherTimer(TimeSpan.FromMilliseconds(80), DispatcherPriority.Background, (_, _) => PollEvents());
        TransferStrip.CancelTransferRequested += id => RunTransferAction(client => client.CancelTransfer(id));
        TransferStrip.RetryEditRequested += id => RunTransferAction(client => client.RetryEdit(id));
        TransferStrip.StopEditRequested += id => RunTransferAction(client => client.StopEdit(id), () => TransferStrip.RemoveEdit(id));

        RemotePaneRoot.AddHandler(DragDrop.DragOverEvent, OnRemotePaneDragOver);
        RemotePaneRoot.AddHandler(DragDrop.DragLeaveEvent, OnRemotePaneDragLeave);
        RemotePaneRoot.AddHandler(DragDrop.DropEvent, OnRemotePaneDrop);

        LocalPaneRoot.AddHandler(DragDrop.DragOverEvent, OnLocalPaneDragOver);
        LocalPaneRoot.AddHandler(DragDrop.DragLeaveEvent, OnLocalPaneDragLeave);
        LocalPaneRoot.AddHandler(DragDrop.DropEvent, OnLocalPaneDrop);

        AdhocTargetBox.KeyDown += (_, e) =>
        {
            if (e.Key == Key.Enter && e.KeyModifiers == KeyModifiers.None)
            {
                e.Handled = true;
                ConnectRemoteClicked(ConnectBtn, e);
            }
        };
        LocalPaneRoot.KeyDown += OnLocalKeyDown;
        RemotePaneRoot.KeyDown += OnRemoteKeyDown;
        LocalPaneRoot.PointerPressed += OnLocalPointerPressed;
        RemotePaneRoot.PointerPressed += OnRemotePointerPressed;

        RefreshLocal();
        RenderRemoteEmpty("Select a saved host or enter user@host:22 and click Connect.");
    }

    internal void UpdateHosts(IReadOnlyList<HostEntry> hosts)
    {
        var prev = (HostPicker.SelectedItem as HostItem)?.Id;
        var items = new List<HostItem> { new(null, "Choose saved host…") };
        foreach (var h in hosts)
            items.Add(new(h.Id, $"{h.Alias} ({h.Endpoint})"));
        HostPicker.ItemsSource = items;
        var idx = prev is null ? 0 : items.FindIndex(i => i.Id == prev);
        HostPicker.SelectedIndex = idx >= 0 ? idx : 0;
    }

    internal void ApplySettings(AppSettingsDto settings)
    {
        doubleClickAction = settings.SftpDoubleClickAction;
        editorCommand = settings.SftpEditorCommand;
        if (remoteHidden != settings.SftpShowHidden)
        {
            remoteHidden = settings.SftpShowHidden;
            RemoteHiddenBtn.Classes.Set("selected", remoteHidden);
            RenderRemoteRows();
        }
    }

    internal void ConnectToSavedHost(string hostId, string label)
    {
        if (HostPicker.ItemsSource is IEnumerable<HostItem> items)
        {
            var list = items.ToList();
            var idx = list.FindIndex(i => i.Id == hostId);
            if (idx >= 0)
                HostPicker.SelectedIndex = idx;
        }
        AdhocTargetBox.Text = "";
        OpenRemote(() =>
        {
            using var vault = VaultClient.Open();
            return vault.OpenSftpHost(hostId);
        }, label, hostId);
    }

    internal void ConnectToAdhoc(string destination)
    {
        AdhocTargetBox.Text = destination;
        OpenRemote(() =>
        {
            using var vault = VaultClient.Open();
            return vault.OpenSftpAdhoc(destination);
        }, destination);
    }

    private void HostPickerChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (HostPicker.SelectedItem is HostItem { Id: not null })
            AdhocTargetBox.Text = "";
    }

    private void ConnectRemoteClicked(object? sender, RoutedEventArgs e)
    {
        var adhoc = AdhocTargetBox.Text?.Trim() ?? "";
        if (adhoc.Length > 0)
        {
            ConnectToAdhoc(adhoc);
            return;
        }
        if (HostPicker.SelectedItem is HostItem { Id: { } id, Label: var label })
            ConnectToSavedHost(id, label);
    }

    private async void RunTransferAction(Action<SftpClient> action, Action? completed = null)
    {
        if (sftp is not { IsClosed: false } active) return;
        try
        {
            await Task.Run(() => action(active));
            if (!disposed && active == sftp) completed?.Invoke();
        }
        catch (Exception error) { ReportRemoteError(active, error); }
    }

    private void ReportRemoteError(SftpClient active, Exception error)
    {
        if (!disposed && active == sftp) SetRemoteStatus(error.Message, "danger");
    }

    private async void OpenRemote(Func<SftpClient> opener, string label, string? hostId = null)
    {
        var version = ++connectionVersion;
        savedHostId = hostId;
        pollTimer.Stop();
        sftp?.Dispose();
        sftp = null;
        remoteConnected = false;
        remoteDir = "/";
        RemoteBreadcrumbs.Children.Clear();
        remoteEntries = [];
        selectedRemote = null;
        remoteBack.Clear();
        remoteForward.Clear();
        TransferStrip.Reset();
        SetRemoteStatus($"Connecting to {label}…", "warning");
        RenderRemoteEmpty($"Connecting to {label}…");

        try
        {
            var opened = await Task.Run(opener);
            if (disposed || version != connectionVersion)
            {
                opened.Dispose();
                return;
            }
            sftp = opened;
            pollTimer.Start();
        }
        catch (VaultException error)
        {
            if (disposed || version != connectionVersion) return;
            SetRemoteStatus("Error", "danger");
            RenderRemoteEmpty(error.Message);
        }
    }

    private void SetRemoteStatus(string text, string accent)
    {
        RemoteStatusText.Text = text;
        ToolTip.SetTip(RemoteStatusBadge, text);
        RemoteStatusBadge[!Border.BackgroundProperty] = new DynamicResourceExtension($"accents/{accent}_subtle.Brush");
    }

    private async void PollEvents()
    {
        if (disposed || polling || prompting || sftp is not { IsClosed: false } active)
            return;
        polling = true;
        try
        {
            var events = await Task.Run(active.PollEvents);
            foreach (var ev in events)
            {
                if (disposed || active != sftp) return;
                await HandleEventAsync(ev);
            }
        }
        catch (Exception error) { ReportRemoteError(active, error); }
        finally { polling = false; }
    }

    private async Task HandleEventAsync(SftpEventDto ev)
    {
        switch (ev.Kind)
        {
            case "connecting":
                SetRemoteStatus("Connecting…", "warning");
                break;
            case "connected":
                remoteConnected = true;
                if (savedHostId is { } id) HostConnected?.Invoke(id);
                SetRemoteStatus($"Connected · {ev.Endpoint}", "success");
                await LoadRemoteDirAsync(null, recordHistory: false);
                break;
            case "disconnected":
                remoteConnected = false;
                SetRemoteStatus(ev.Reason ?? "Disconnected", "warning");
                break;
            case "error":
                remoteConnected = false;
                SetRemoteStatus("Connection failed", "danger");
                RenderRemoteEmpty(ev.Message ?? "SFTP connection failed.");
                break;
            case "hostKeyPrompt":
                await HandleStandalonePromptAsync(ev, secret: false);
                break;
            case "credentialPrompt":
                await HandleStandalonePromptAsync(ev, secret: true);
                break;
            case "transferProgress":
                TransferStrip.ApplyEvent(ev);
                if (ev.Direction == "download" && ev.Status == "completed") RefreshLocal();
                break;
            case "editStatus":
                TransferStrip.ApplyEvent(ev);
                break;
            case "directoryInvalidated":
                if (remoteConnected && (ev.Path == remoteDir || string.IsNullOrEmpty(ev.Path)))
                    await LoadRemoteDirAsync(remoteDir, recordHistory: false);
                break;
        }
    }

    private async Task HandleStandalonePromptAsync(SftpEventDto ev, bool secret)
    {
        if (TopLevel.GetTopLevel(this) is not Window owner || sftp is not { IsClosed: false } active)
            return;
        prompting = true;
        try
        {
            var title = secret ? ev.Prompt ?? "SSH Credentials" : "Verify SSH host key";
            var dialog = new Window
            {
                Title = title,
                Width = 480,
                SizeToContent = SizeToContent.Height,
                CanResize = false,
                WindowStartupLocation = WindowStartupLocation.CenterOwner,
            };
            dialog[!Window.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface.Brush");
            var stack = new StackPanel { Margin = new Thickness(20), Spacing = 14 };
            stack.Children.Add(new TextBlock { Text = ev.Endpoint ?? "", FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap });
            TextBox? input = null;
            if (secret)
            {
                input = new TextBox { PasswordChar = '●', Classes = { "field" }, PlaceholderText = title };
                stack.Children.Add(input);
            }
            else
            {
                stack.Children.Add(new TextBlock { Text = "Verify this SSH host fingerprint before opening SFTP.", TextWrapping = TextWrapping.Wrap });
                stack.Children.Add(new SelectableTextBlock { Text = $"{ev.Algorithm}  {ev.Fingerprint}", TextWrapping = TextWrapping.Wrap });
            }
            var buttons = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Spacing = 8 };
            var cancel = new ActionButton { Content = secret ? "Cancel" : "Reject", IsCancel = true };
            var ok = new ActionButton { Content = secret ? "Authenticate" : "Trust & Connect", Classes = { "primary" }, IsDefault = secret };
            cancel.Click += (_, _) => dialog.Close(false);
            ok.Click += (_, _) => dialog.Close(true);
            buttons.Children.Add(cancel);
            buttons.Children.Add(ok);
            stack.Children.Add(buttons);
            dialog.Content = stack;
            var accepted = await dialog.ShowDialog<bool>(owner);
            if (!disposed && active == sftp)
            {
                if (secret)
                    active.RespondCredential(accepted ? input!.Text ?? "" : null);
                else
                    active.RespondHostKey(accepted);
            }
        }
        finally
        {
            prompting = false;
        }
    }

    // ==================== Local Pane ====================

    private void RefreshLocal(string? target = null, bool recordHistory = false)
    {
        var next = target ?? localDir;
        if (!Directory.Exists(next))
            return;
        if (recordHistory && !string.Equals(next, localDir, StringComparison.OrdinalIgnoreCase))
        {
            localBack.Push(localDir);
            localForward.Clear();
        }
        localDir = Path.GetFullPath(next);
        selectedLocal = null;

        var list = new List<SftpEntryDto>();
        try
        {
            foreach (var dir in Directory.EnumerateDirectories(localDir))
            {
                var info = new DirectoryInfo(dir);
                var hidden = info.Name.StartsWith('.') || (info.Attributes & FileAttributes.Hidden) != 0;
                var mtime = (uint)Math.Max(0, new DateTimeOffset(info.LastWriteTimeUtc).ToUnixTimeSeconds());
                list.Add(new SftpEntryDto(info.Name, info.FullName, "directory", null, null, null, "drwxr-xr-x", mtime, hidden));
            }
            foreach (var file in Directory.EnumerateFiles(localDir))
            {
                var info = new FileInfo(file);
                var hidden = info.Name.StartsWith('.') || (info.Attributes & FileAttributes.Hidden) != 0;
                var mtime = (uint)Math.Max(0, new DateTimeOffset(info.LastWriteTimeUtc).ToUnixTimeSeconds());
                list.Add(new SftpEntryDto(info.Name, info.FullName, "file", null, (ulong)info.Length, null, "-rw-r--r--", mtime, hidden));
            }
        }
        catch (Exception error) { SetRemoteStatus(error.Message, "danger"); }

        localEntries = list.ToArray();
        RenderLocalBreadcrumbs();
        RenderLocalRows();
    }

    private void RenderLocalBreadcrumbs()
    {
        LocalBreadcrumbs.Children.Clear();
        var crumbs = SftpHelpers.CompactLocalBreadcrumbs(localDir, 4);
        for (var i = 0; i < crumbs.Length; i++)
        {
            if (i > 0)
                LocalBreadcrumbs.Children.Add(new TextBlock { Text = "/", Classes = { "caption" }, VerticalAlignment = VerticalAlignment.Center });
            var crumb = crumbs[i];
            if (crumb.IsEllipsis || crumb.Path is null)
                LocalBreadcrumbs.Children.Add(new TextBlock { Text = crumb.Label, Classes = { "caption" }, VerticalAlignment = VerticalAlignment.Center });
            else
            {
                var btn = new ActionButton { Content = crumb.Label, Classes = { "quiet" }, Height = 22, FontSize = 12, Padding = new Thickness(6, 0) };
                var dest = crumb.Path;
                btn.Click += (_, _) => RefreshLocal(dest, recordHistory: true);
                LocalBreadcrumbs.Children.Add(btn);
            }
        }
    }

    private void RenderLocalRows()
    {
        var restoreFocus = LocalRows.IsKeyboardFocusWithin;
        LocalRows.Children.Clear();
        UpdateSortHeaders(localSort, localDesc, LocalColName, LocalColSize, LocalColPerms, LocalColMod);
        var sorted = SftpHelpers.SortEntries(localEntries, localSort, localDesc, localHidden);
        if (sorted.Length == 0)
        {
            LocalRows.Children.Add(new TextBlock { Text = "Empty directory.", Classes = { "caption" }, Margin = new Thickness(12, 16) });
            if (restoreFocus)
                LocalColName.Focus();
            return;
        }
        foreach (var entry in sorted)
            LocalRows.Children.Add(BuildFileRow(entry, isRemote: false));
        if (restoreFocus)
        {
            LocalRows.UpdateLayout();
            LocalRows.Children[0].Focus();
        }
    }

    private void LocalBack(object? sender, RoutedEventArgs e)
    {
        if (localBack.Count == 0) return;
        localForward.Push(localDir);
        RefreshLocal(localBack.Pop(), recordHistory: false);
    }

    private void LocalForward(object? sender, RoutedEventArgs e)
    {
        if (localForward.Count == 0) return;
        localBack.Push(localDir);
        RefreshLocal(localForward.Pop(), recordHistory: false);
    }

    private void LocalUp(object? sender, RoutedEventArgs e)
    {
        if (Directory.GetParent(localDir) is { } parent)
            RefreshLocal(parent.FullName, recordHistory: true);
    }

    private void ToggleLocalHidden(object? sender, RoutedEventArgs e)
    {
        localHidden = !localHidden;
        LocalHiddenBtn.Classes.Set("selected", localHidden);
        RenderLocalRows();
    }

    private async void LocalNewFolder(object? sender, RoutedEventArgs e)
    {
        var name = await PromptTextAsync("New Local Folder", "Folder name", "");
        if (string.IsNullOrWhiteSpace(name)) return;
        try
        {
            Directory.CreateDirectory(Path.Combine(localDir, name.Trim()));
            RefreshLocal();
        }
        catch (Exception error) { SetRemoteStatus(error.Message, "danger"); }
    }

    private void SortLocalName(object? sender, RoutedEventArgs e) => ToggleSort(ref localSort, ref localDesc, SftpSortColumn.Name, RenderLocalRows);
    private void SortLocalSize(object? sender, RoutedEventArgs e) => ToggleSort(ref localSort, ref localDesc, SftpSortColumn.Size, RenderLocalRows);
    private void SortLocalPerms(object? sender, RoutedEventArgs e) => ToggleSort(ref localSort, ref localDesc, SftpSortColumn.Permissions, RenderLocalRows);
    private void SortLocalMod(object? sender, RoutedEventArgs e) => ToggleSort(ref localSort, ref localDesc, SftpSortColumn.Modified, RenderLocalRows);

    private void OnLocalPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        var props = e.GetCurrentPoint(this).Properties;
        if (props.IsXButton1Pressed) { LocalBack(sender, e); e.Handled = true; }
        else if (props.IsXButton2Pressed) { LocalForward(sender, e); e.Handled = true; }
    }

    private void OnLocalKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.KeyModifiers == KeyModifiers.None && e.Key == Key.F5)
            RefreshLocal();
        else if ((e.KeyModifiers == KeyModifiers.None && e.Key == Key.Back) || (e.KeyModifiers == KeyModifiers.Alt && e.Key == Key.Up))
            LocalUp(sender, e);
        else if (e.KeyModifiers == KeyModifiers.Alt && e.Key == Key.Left)
            LocalBack(sender, e);
        else if (e.KeyModifiers == KeyModifiers.Alt && e.Key == Key.Right)
            LocalForward(sender, e);
        else
            return;
        e.Handled = true;
    }

    private void UploadSelectedLocal(object? sender, RoutedEventArgs e)
    {
        if (selectedLocal is { } item)
            UploadLocalPaths([item.Path], remoteDir);
    }

    // ==================== Remote Pane ====================

    internal async Task LoadRemoteDirAsync(string? path, bool recordHistory = true)
    {
        if (!remoteConnected || sftp is not { IsClosed: false } active)
            return;
        var version = ++directoryVersion;
        try
        {
            var listing = await Task.Run(() => active.ListDir(path));
            if (disposed || active != sftp || version != directoryVersion) return;
            if (recordHistory && !string.Equals(listing.Path, remoteDir, StringComparison.Ordinal))
            {
                remoteBack.Push(remoteDir);
                remoteForward.Clear();
            }
            remoteDir = listing.Path;
            remoteEntries = listing.Entries;
            selectedRemote = null;
            RenderRemoteBreadcrumbs();
            RenderRemoteRows();
        }
        catch (Exception error)
        {
            if (disposed || active != sftp || version != directoryVersion) return;
            RenderRemoteEmpty(error.Message);
        }
    }

    private void RenderRemoteBreadcrumbs()
    {
        RemoteBreadcrumbs.Children.Clear();
        var crumbs = SftpHelpers.CompactRemoteBreadcrumbs(remoteDir, 4);
        for (var i = 0; i < crumbs.Length; i++)
        {
            if (i > 0)
                RemoteBreadcrumbs.Children.Add(new TextBlock { Text = "/", Classes = { "caption" }, VerticalAlignment = VerticalAlignment.Center });
            var crumb = crumbs[i];
            if (crumb.IsEllipsis || crumb.Path is null)
                RemoteBreadcrumbs.Children.Add(new TextBlock { Text = crumb.Label, Classes = { "caption" }, VerticalAlignment = VerticalAlignment.Center });
            else
            {
                var btn = new ActionButton { Content = crumb.Label, Classes = { "quiet" }, Height = 22, FontSize = 12, Padding = new Thickness(6, 0) };
                var dest = crumb.Path;
                btn.Click += async (_, _) => await LoadRemoteDirAsync(dest, recordHistory: true);
                RemoteBreadcrumbs.Children.Add(btn);
            }
        }
    }

    private void RenderRemoteRows()
    {
        var restoreFocus = RemoteRows.IsKeyboardFocusWithin;
        RemoteRows.Children.Clear();
        UpdateSortHeaders(remoteSort, remoteDesc, RemoteColName, RemoteColSize, RemoteColPerms, RemoteColMod);
        if (!remoteConnected)
            return;
        var sorted = SftpHelpers.SortEntries(remoteEntries, remoteSort, remoteDesc, remoteHidden);
        if (sorted.Length == 0)
        {
            RemoteRows.Children.Add(new TextBlock { Text = "Empty remote directory.", Classes = { "caption" }, Margin = new Thickness(12, 16) });
            if (restoreFocus)
                RemoteColName.Focus();
            return;
        }
        foreach (var entry in sorted)
            RemoteRows.Children.Add(BuildFileRow(entry, isRemote: true));
        if (restoreFocus)
        {
            RemoteRows.UpdateLayout();
            RemoteRows.Children[0].Focus();
        }
    }

    private void RenderRemoteEmpty(string message)
    {
        RemoteBreadcrumbs.Children.Clear();
        RemoteRows.Children.Clear();
        RemoteRows.Children.Add(new TextBlock { Text = message, Classes = { "caption" }, Margin = new Thickness(14, 18), TextWrapping = TextWrapping.Wrap });
    }

    private async void RemoteBack(object? sender, RoutedEventArgs e)
    {
        if (remoteBack.Count == 0) return;
        remoteForward.Push(remoteDir);
        await LoadRemoteDirAsync(remoteBack.Pop(), recordHistory: false);
    }

    private async void RemoteForward(object? sender, RoutedEventArgs e)
    {
        if (remoteForward.Count == 0) return;
        remoteBack.Push(remoteDir);
        await LoadRemoteDirAsync(remoteForward.Pop(), recordHistory: false);
    }

    private async void RemoteUp(object? sender, RoutedEventArgs e)
    {
        if (!remoteConnected) return;
        await LoadRemoteDirAsync(SftpHelpers.ParentRemotePath(remoteDir), recordHistory: true);
    }

    private async void RefreshRemoteClicked(object? sender, RoutedEventArgs e) => await LoadRemoteDirAsync(remoteDir, recordHistory: false);

    private void ToggleRemoteHidden(object? sender, RoutedEventArgs e)
    {
        remoteHidden = !remoteHidden;
        RemoteHiddenBtn.Classes.Set("selected", remoteHidden);
        RenderRemoteRows();
    }

    private async void RemoteNewFolder(object? sender, RoutedEventArgs e)
    {
        if (!remoteConnected || sftp is not { IsClosed: false } active) return;
        var name = await PromptTextAsync("New Remote Folder", "Folder name", "");
        if (string.IsNullOrWhiteSpace(name)) return;
        try
        {
            var dest = SftpHelpers.JoinRemotePath(remoteDir, name);
            await Task.Run(() => active.Mkdir(dest));
            if (!disposed && active == sftp) await LoadRemoteDirAsync(remoteDir, recordHistory: false);
        }
        catch (Exception error) { ReportRemoteError(active, error); }
    }

    private async void UploadFilesPicker(object? sender, RoutedEventArgs e)
    {
        if (!remoteConnected || TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage) return;
        var files = await storage.OpenFilePickerAsync(new FilePickerOpenOptions { Title = "Upload files to remote directory", AllowMultiple = true });
        var paths = files.Select(f => f.TryGetLocalPath()).Where(p => !string.IsNullOrWhiteSpace(p)).Cast<string>().ToArray();
        if (paths.Length > 0)
            UploadLocalPaths(paths, remoteDir);
    }

    private void DownloadSelectedRemote(object? sender, RoutedEventArgs e)
    {
        if (selectedRemote is { IsDirectory: false } file)
            DownloadRemoteFile(file, localDir);
    }

    private void SortRemoteName(object? sender, RoutedEventArgs e) => ToggleSort(ref remoteSort, ref remoteDesc, SftpSortColumn.Name, RenderRemoteRows);
    private void SortRemoteSize(object? sender, RoutedEventArgs e) => ToggleSort(ref remoteSort, ref remoteDesc, SftpSortColumn.Size, RenderRemoteRows);
    private void SortRemotePerms(object? sender, RoutedEventArgs e) => ToggleSort(ref remoteSort, ref remoteDesc, SftpSortColumn.Permissions, RenderRemoteRows);
    private void SortRemoteMod(object? sender, RoutedEventArgs e) => ToggleSort(ref remoteSort, ref remoteDesc, SftpSortColumn.Modified, RenderRemoteRows);

    private void OnRemotePointerPressed(object? sender, PointerPressedEventArgs e)
    {
        var props = e.GetCurrentPoint(this).Properties;
        if (props.IsXButton1Pressed) { RemoteBack(sender, e); e.Handled = true; }
        else if (props.IsXButton2Pressed) { RemoteForward(sender, e); e.Handled = true; }
    }

    private void OnRemoteKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.KeyModifiers == KeyModifiers.None && e.Key == Key.F5)
            RefreshRemoteClicked(sender, e);
        else if ((e.KeyModifiers == KeyModifiers.None && e.Key == Key.Back) || (e.KeyModifiers == KeyModifiers.Alt && e.Key == Key.Up))
            RemoteUp(sender, e);
        else if (e.KeyModifiers == KeyModifiers.Alt && e.Key == Key.Left)
            RemoteBack(sender, e);
        else if (e.KeyModifiers == KeyModifiers.Alt && e.Key == Key.Right)
            RemoteForward(sender, e);
        else
            return;
        e.Handled = true;
    }

    // ==================== Shared Row Builder, Context Menus & Drag-Drop ====================

    private Border BuildFileRow(SftpEntryDto entry, bool isRemote)
    {
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,90,90,130"), ColumnSpacing = 8 };
        var icon = new SvgIcon { Icon = entry.IsDirectory ? "FolderGlyph" : "ServerGlyph", VerticalAlignment = VerticalAlignment.Center };
        icon[!SvgIcon.StrokeProperty] = new DynamicResourceExtension(entry.IsDirectory ? "accents/primary.Brush" : "text/secondary.Brush");

        var nameText = new TextBlock { Text = entry.Name, TextTrimming = TextTrimming.CharacterEllipsis, VerticalAlignment = VerticalAlignment.Center };
        var sizeText = new TextBlock { Text = entry.IsDirectory ? "dir" : SftpHelpers.FormatSize(entry.Size), Classes = { "mono" }, HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center };
        var permsText = new TextBlock { Text = entry.PermissionsText ?? "—", Classes = { "mono" }, VerticalAlignment = VerticalAlignment.Center };
        var modText = new TextBlock { Text = SftpHelpers.FormatTimestamp(entry.Modified), Classes = { "mono" }, HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center };

        Grid.SetColumn(nameText, 1);
        Grid.SetColumn(sizeText, 2);
        Grid.SetColumn(permsText, 3);
        Grid.SetColumn(modText, 4);
        grid.Children.Add(icon);
        grid.Children.Add(nameText);
        grid.Children.Add(sizeText);
        grid.Children.Add(permsText);
        grid.Children.Add(modText);

        var row = new Border
        {
            Classes = { "palette-row" },
            Child = grid,
            Focusable = true,
            Tag = entry,
            ContextMenu = BuildRowContextMenu(entry, isRemote),
        };
        var isSelected = isRemote ? Equals(selectedRemote?.Path, entry.Path) : Equals(selectedLocal?.Path, entry.Path);
        row.Classes.Set("selected", isSelected);

        if (isRemote && entry.IsDirectory)
        {
            DragDrop.SetAllowDrop(row, true);
            row.AddHandler(DragDrop.DragOverEvent, (_, args) =>
            {
                if (!remoteConnected) return;
                activeDropFolderPath = entry.Path;
                RemoteDropLabel.Text = $"Drop to upload into {entry.Path}";
                RemoteDropOverlay.IsVisible = true;
                row.Classes.Add("selected");
                args.DragEffects = DragDropEffects.Copy;
                args.Handled = true;
            });
            row.AddHandler(DragDrop.DragLeaveEvent, (_, _) =>
            {
                if (activeDropFolderPath == entry.Path)
                    activeDropFolderPath = null;
                row.Classes.Set("selected", Equals(selectedRemote?.Path, entry.Path));
            });
            row.AddHandler(DragDrop.DropEvent, (_, args) =>
            {
                activeDropFolderPath = null;
                RemoteDropOverlay.IsVisible = false;
                HandleDropIntoRemote(args, entry.Path);
                args.Handled = true;
            });
        }

        var rows = isRemote ? RemoteRows : LocalRows;
        row.GotFocus += (_, _) =>
        {
            if (isRemote)
                selectedRemote = entry;
            else
                selectedLocal = entry;
            HighlightSelection(rows, entry.Path);
            row.BringIntoView();
        };
        row.KeyDown += async (_, e) =>
        {
            if (e.KeyModifiers != KeyModifiers.None)
                return;
            e.Handled = true;
            switch (e.Key)
            {
                case Key.Up or Key.Down or Key.Home or Key.End:
                    var index = e.Key switch
                    {
                        Key.Home => 0,
                        Key.End => rows.Children.Count - 1,
                        _ => rows.Children.IndexOf(row) + (e.Key == Key.Up ? -1 : 1),
                    };
                    rows.Children[Math.Clamp(index, 0, rows.Children.Count - 1)].Focus();
                    break;
                case Key.Enter:
                    await OpenEntryAsync();
                    break;
                case Key.E when isRemote && !entry.IsDirectory:
                    StartEditLocally(entry);
                    break;
                case Key.F2:
                    if (isRemote) await RenameRemoteAsync(entry);
                    else await RenameLocalAsync(entry);
                    break;
                case Key.Delete:
                    if (isRemote) await DeleteRemoteAsync(entry);
                    else await DeleteLocalAsync(entry);
                    break;
                default:
                    e.Handled = false;
                    break;
            }
        };

        Point? dragOrigin = null;
        PointerPressedEventArgs? dragPress = null;
        row.PointerPressed += (_, args) =>
        {
            row.Focus();
            if (args.GetCurrentPoint(row).Properties.IsLeftButtonPressed)
            {
                dragOrigin = args.GetPosition(row);
                dragPress = args;
            }
        };
        row.PointerMoved += async (_, args) =>
        {
            if (dragOrigin is not { } start || dragPress is not { } press || !args.GetCurrentPoint(row).Properties.IsLeftButtonPressed)
                return;
            var pos = args.GetPosition(row);
            if (Math.Abs(pos.X - start.X) < 6 && Math.Abs(pos.Y - start.Y) < 6)
                return;
            dragOrigin = null;
            dragPress = null;
            var transfer = new DataTransfer();
            var item = new DataTransferItem();
            if (isRemote && !entry.IsDirectory)
                item.Set(RemoteDragFormat, entry.Path);
            else if (!isRemote)
                item.Set(LocalDragFormat, entry.Path);
            else
                return;
            transfer.Add(item);
            await DragDrop.DoDragDropAsync(press, transfer, DragDropEffects.Copy);
        };
        row.PointerReleased += (_, _) => { dragOrigin = null; dragPress = null; };
        row.DoubleTapped += async (_, _) => await OpenEntryAsync();
        return row;

        async Task OpenEntryAsync()
        {
            if (entry.IsDirectory)
            {
                if (isRemote) await LoadRemoteDirAsync(entry.Path, recordHistory: true);
                else RefreshLocal(entry.Path, recordHistory: true);
            }
            else if (isRemote)
            {
                if (doubleClickAction == "edit_locally") StartEditLocally(entry);
                else DownloadRemoteFile(entry, localDir);
            }
            else if (remoteConnected)
            {
                UploadLocalPaths([entry.Path], remoteDir);
            }
        }
    }

    private HostContextMenu BuildRowContextMenu(SftpEntryDto entry, bool isRemote)
    {
        var menu = new HostContextMenu();
        if (isRemote)
        {
            if (!entry.IsDirectory)
            {
                var dl = new MenuItem { Header = "Download" };
                dl.Click += (_, _) => DownloadRemoteFile(entry, localDir);
                menu.Items.Add(dl);

                var edit = new MenuItem { Header = "Edit Locally (E)" };
                edit.Click += (_, _) => StartEditLocally(entry);
                menu.Items.Add(edit);
                menu.Items.Add(new Separator());
            }
            var mkdir = new MenuItem { Header = "New Folder" };
            mkdir.Click += RemoteNewFolder;
            var rename = new MenuItem { Header = "Rename (F2)" };
            rename.Click += async (_, _) => await RenameRemoteAsync(entry);
            var copy = new MenuItem { Header = "Copy Path" };
            copy.Click += async (_, _) => await CopyTextAsync(entry.Path);
            var del = new MenuItem { Header = "Delete (Del)" };
            del.Click += async (_, _) => await DeleteRemoteAsync(entry);
            menu.Items.Add(mkdir);
            menu.Items.Add(rename);
            menu.Items.Add(copy);
            menu.Items.Add(new Separator());
            menu.Items.Add(del);
        }
        else
        {
            var up = new MenuItem { Header = "Upload to Remote" };
            up.Click += (_, _) => UploadLocalPaths([entry.Path], remoteDir);
            var mkdir = new MenuItem { Header = "New Folder" };
            mkdir.Click += LocalNewFolder;
            var rename = new MenuItem { Header = "Rename (F2)" };
            rename.Click += async (_, _) => await RenameLocalAsync(entry);
            var copy = new MenuItem { Header = "Copy Path" };
            copy.Click += async (_, _) => await CopyTextAsync(entry.Path);
            var del = new MenuItem { Header = "Delete (Del)" };
            del.Click += async (_, _) => await DeleteLocalAsync(entry);
            menu.Items.Add(up);
            menu.Items.Add(new Separator());
            menu.Items.Add(mkdir);
            menu.Items.Add(rename);
            menu.Items.Add(copy);
            menu.Items.Add(new Separator());
            menu.Items.Add(del);
        }
        return menu;
    }

    private void OnRemotePaneDragOver(object? sender, DragEventArgs e)
    {
        if (!remoteConnected)
        {
            e.DragEffects = DragDropEffects.None;
            return;
        }
        var hasFiles = e.DataTransfer.TryGetFiles() is { Length: > 0 } || e.DataTransfer.TryGetValue(LocalDragFormat) is { Length: > 0 };
        if (hasFiles)
        {
            e.DragEffects = DragDropEffects.Copy;
            RemoteDropLabel.Text = $"Drop to upload into {activeDropFolderPath ?? remoteDir}";
            RemoteDropOverlay.IsVisible = true;
            e.Handled = true;
        }
    }

    private void OnRemotePaneDragLeave(object? sender, DragEventArgs e)
    {
        RemoteDropOverlay.IsVisible = false;
        activeDropFolderPath = null;
    }

    private void OnRemotePaneDrop(object? sender, DragEventArgs e)
    {
        var target = activeDropFolderPath ?? remoteDir;
        RemoteDropOverlay.IsVisible = false;
        activeDropFolderPath = null;
        HandleDropIntoRemote(e, target);
    }

    private void HandleDropIntoRemote(DragEventArgs e, string targetRemoteDir)
    {
        if (!remoteConnected) return;
        var paths = new List<string>();
        if (e.DataTransfer.TryGetFiles() is { Length: > 0 } items)
        {
            foreach (var item in items)
            {
                if (item.TryGetLocalPath() is { Length: > 0 } localPath)
                    paths.Add(localPath);
            }
        }
        if (e.DataTransfer.TryGetValue(LocalDragFormat) is { Length: > 0 } internalPath)
            paths.Add(internalPath);
        if (paths.Count > 0)
            UploadLocalPaths(paths.Distinct(StringComparer.OrdinalIgnoreCase).ToArray(), targetRemoteDir);
    }

    private void OnLocalPaneDragOver(object? sender, DragEventArgs e)
    {
        if (e.DataTransfer.TryGetValue(RemoteDragFormat) is { Length: > 0 })
        {
            e.DragEffects = DragDropEffects.Copy;
            LocalDropLabel.Text = $"Drop to download into {localDir}";
            LocalDropOverlay.IsVisible = true;
            e.Handled = true;
        }
    }

    private void OnLocalPaneDragLeave(object? sender, DragEventArgs e) => LocalDropOverlay.IsVisible = false;

    private void OnLocalPaneDrop(object? sender, DragEventArgs e)
    {
        LocalDropOverlay.IsVisible = false;
        if (e.DataTransfer.TryGetValue(RemoteDragFormat) is { Length: > 0 } remotePath)
        {
            var entry = remoteEntries.FirstOrDefault(item => item.Path == remotePath);
            if (entry is not null)
                DownloadRemoteFile(entry, localDir);
        }
    }

    private async void UploadLocalPaths(string[] localPaths, string targetRemoteDir)
    {
        if (!remoteConnected || sftp is not { IsClosed: false } active) return;
        try
        {
            var transfers = await Task.Run(() => active.UploadPaths(localPaths, targetRemoteDir));
            if (disposed || active != sftp) return;
            foreach (var started in transfers)
                TransferStrip.RegisterTransfer(started.Id, started.Name, started.Direction);
        }
        catch (Exception error) { ReportRemoteError(active, error); }
    }

    private async void DownloadRemoteFile(SftpEntryDto entry, string targetLocalDir)
    {
        if (!remoteConnected || sftp is not { IsClosed: false } active) return;
        try
        {
            if (entry.Name is "" or "." or ".." || entry.Name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                throw new IOException("This remote name is not a valid local filename.");
            var dest = Path.Combine(targetLocalDir, entry.Name);
            var overwrite = File.Exists(dest);
            if (overwrite && !await ConfirmAsync("Replace Local File", $"Replace {dest}?", "Replace")) return;
            if (disposed || active != sftp) return;
            var id = await Task.Run(() => active.Download(entry.Path, dest, overwrite));
            if (disposed || active != sftp) return;
            TransferStrip.RegisterTransfer(id, entry.Name, "download");
        }
        catch (Exception error) { ReportRemoteError(active, error); }
    }

    private async void StartEditLocally(SftpEntryDto entry)
    {
        if (!remoteConnected || sftp is not { IsClosed: false } active) return;
        try
        {
            var started = await Task.Run(() => active.EditLocally(entry.Path, editorCommand));
            if (disposed || active != sftp) return;
            TransferStrip.RegisterEdit(started);
        }
        catch (Exception error) { ReportRemoteError(active, error); }
    }

    private async Task RenameRemoteAsync(SftpEntryDto entry)
    {
        if (!remoteConnected || sftp is not { IsClosed: false } active) return;
        var nextName = await PromptTextAsync("Rename Remote Item", "New name", entry.Name);
        if (string.IsNullOrWhiteSpace(nextName) || nextName == entry.Name) return;
        try
        {
            var newPath = SftpHelpers.JoinRemotePath(SftpHelpers.ParentRemotePath(entry.Path), nextName);
            await Task.Run(() => active.Rename(entry.Path, newPath));
            if (!disposed && active == sftp) await LoadRemoteDirAsync(remoteDir, recordHistory: false);
        }
        catch (Exception error) { ReportRemoteError(active, error); }
    }

    private async Task DeleteRemoteAsync(SftpEntryDto entry)
    {
        if (!remoteConnected || sftp is not { IsClosed: false } active) return;
        if (!await ConfirmAsync("Delete Remote Item", $"Permanently delete {entry.Path}?")) return;
        try
        {
            await Task.Run(() => active.Delete(entry.Path, recursive: entry.IsDirectory));
            if (!disposed && active == sftp) await LoadRemoteDirAsync(remoteDir, recordHistory: false);
        }
        catch (Exception error) { ReportRemoteError(active, error); }
    }

    private async Task RenameLocalAsync(SftpEntryDto entry)
    {
        var nextName = await PromptTextAsync("Rename Local Item", "New name", entry.Name);
        if (string.IsNullOrWhiteSpace(nextName) || nextName == entry.Name) return;
        try
        {
            var dest = Path.Combine(localDir, nextName.Trim());
            if (entry.IsDirectory) Directory.Move(entry.Path, dest);
            else File.Move(entry.Path, dest);
            RefreshLocal();
        }
        catch (Exception error) { SetRemoteStatus(error.Message, "danger"); }
    }

    private async Task DeleteLocalAsync(SftpEntryDto entry)
    {
        if (!await ConfirmAsync("Delete Local Item", $"Delete {entry.Name} from disk?")) return;
        try
        {
            if (entry.IsDirectory) Directory.Delete(entry.Path, recursive: true);
            else File.Delete(entry.Path);
            RefreshLocal();
        }
        catch (Exception error) { SetRemoteStatus(error.Message, "danger"); }
    }

    private async Task CopyTextAsync(string text)
    {
        if (TopLevel.GetTopLevel(this)?.Clipboard is { } cb)
            await cb.SetTextAsync(text);
    }

    private static void HighlightSelection(StackPanel container, string path)
    {
        foreach (var child in container.Children.OfType<Border>())
            child.Classes.Set("selected", child.Tag is SftpEntryDto entry && entry.Path == path);
    }

    private static void ToggleSort(ref SftpSortColumn current, ref bool desc, SftpSortColumn clicked, Action rerender)
    {
        if (current == clicked) desc = !desc;
        else { current = clicked; desc = false; }
        rerender();
    }

    private static void UpdateSortHeaders(SftpSortColumn active, bool desc, ActionButton name, ActionButton size, ActionButton perms, ActionButton mod)
    {
        var arrow = desc ? " ▼" : " ▲";
        name.Content = active == SftpSortColumn.Name ? $"Name{arrow}" : "Name";
        size.Content = active == SftpSortColumn.Size ? $"Size{arrow}" : "Size";
        perms.Content = active == SftpSortColumn.Permissions ? $"Perms{arrow}" : "Perms";
        mod.Content = active == SftpSortColumn.Modified ? $"Modified{arrow}" : "Modified";
    }

    private async Task<string?> PromptTextAsync(string title, string placeholder, string initial)
    {
        if (TopLevel.GetTopLevel(this) is not Window owner) return null;
        var dialog = new Window { Title = title, Width = 400, SizeToContent = SizeToContent.Height, CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner };
        dialog[!Window.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface.Brush");
        var box = new TextBox { Text = initial, PlaceholderText = placeholder, Classes = { "field" } };
        var cancel = new ActionButton { Content = "Cancel", IsCancel = true };
        var ok = new ActionButton { Content = "OK", Classes = { "primary" }, IsDefault = true };
        cancel.Click += (_, _) => dialog.Close(null);
        ok.Click += (_, _) => dialog.Close(box.Text);
        dialog.Content = new StackPanel
        {
            Margin = new Thickness(20),
            Spacing = 12,
            Children =
            {
                box,
                new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Spacing = 8, Children = { cancel, ok } },
            },
        };
        return await dialog.ShowDialog<string?>(owner);
    }

    private Task<bool> ConfirmAsync(string title, string message, string action = "Delete") =>
        ConfirmAsync(this, title, message, action);

    internal static async Task<bool> ConfirmAsync(Control source, string title, string message, string action = "Delete")
    {
        if (TopLevel.GetTopLevel(source) is not Window owner) return false;
        var dialog = new Window { Title = title, Width = 420, SizeToContent = SizeToContent.Height, CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner };
        dialog[!Window.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface.Brush");
        var cancel = new ActionButton { Content = "Cancel", IsCancel = true };
        var del = new ActionButton { Content = action, Classes = { "danger" } };
        cancel.Click += (_, _) => dialog.Close(false);
        del.Click += (_, _) => dialog.Close(true);
        dialog.Content = new StackPanel
        {
            Margin = new Thickness(20),
            Spacing = 14,
            Children =
            {
                new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap },
                new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Spacing = 8, Children = { cancel, del } },
            },
        };
        return await dialog.ShowDialog<bool>(owner);
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        pollTimer.Stop();
        sftp?.Dispose();
    }
}
