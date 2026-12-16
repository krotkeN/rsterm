using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class KeychainView : UserControl
{
    private KeychainSnapshotDto snapshot = new([], []);
    private IReadOnlyList<HostEntry> savedHosts = [];
    private long? editingKnownHostId;

    public event Action<string>? EditHostRequested;
    public event Action? VaultMutated;

    public KeychainView()
    {
        InitializeComponent();
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                if (DeployOverlay.IsVisible)
                {
                    CloseDeployDrawer();
                    args.Handled = true;
                }
                else if (KeygenOverlay.IsVisible)
                {
                    CloseKeygenDrawer();
                    args.Handled = true;
                }
                else if (EditorOverlay.IsVisible)
                {
                    EditorOverlay.IsVisible = false;
                    args.Handled = true;
                }
            }
        };
    }

    internal void Reload(IReadOnlyList<HostEntry>? hosts = null)
    {
        if (hosts is not null)
            savedHosts = hosts;
        ErrorBanner.IsVisible = false;
        try
        {
            using var vault = VaultClient.Open();
            snapshot = vault.ListKeychain();
            if (hosts is null)
                savedHosts = vault.ListHosts().Hosts;
            RenderLists();
        }
        catch (VaultException error)
        {
            ErrorBanner.Text = error.Message;
            ErrorBanner.IsVisible = true;
        }
    }

    private void ShowFeedback(string message)
    {
        ErrorBanner.IsVisible = false;
        FeedbackText.Text = message;
        FeedbackBanner.IsVisible = true;
    }

    private void ShowError(string message)
    {
        FeedbackBanner.IsVisible = false;
        ErrorBanner.Text = message;
        ErrorBanner.IsVisible = true;
    }

    private void FilterChanged(object? sender, TextChangedEventArgs e) => RenderLists();
    private void RefreshClicked(object? sender, RoutedEventArgs e) => Reload();

    private void RenderLists()
    {
        var query = FilterBox.Text?.Trim() ?? "";
        IdentitiesList.Children.Clear();
        KnownHostsList.Children.Clear();

        var ids = snapshot.Identities.Where(i =>
            query.Length == 0 ||
            i.Label.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            i.Detail.Contains(query, StringComparison.OrdinalIgnoreCase)).ToArray();
        IdentityCount.Text = ids.Length == 1 ? "1 item" : $"{ids.Length} items";

        if (ids.Length == 0)
        {
            IdentitiesList.Children.Add(new TextBlock
            {
                Text = "No local SSH keys or stored host credentials found.",
                Classes = { "caption" },
            });
        }
        else
        {
            foreach (var item in ids)
                IdentitiesList.Children.Add(BuildIdentityRow(item));
        }

        var known = snapshot.KnownHosts.Where(k =>
            query.Length == 0 ||
            k.Address.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            k.Algorithm.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            k.Fingerprint.Contains(query, StringComparison.OrdinalIgnoreCase)).ToArray();
        KnownHostsCount.Text = known.Length == 1 ? "1 trusted key" : $"{known.Length} trusted keys";

        if (known.Length == 0)
        {
            KnownHostsList.Children.Add(new TextBlock
            {
                Text = "No trusted SSH host keys stored yet. Connect to a server to verify and save its fingerprint.",
                Classes = { "caption" },
            });
        }
        else
        {
            foreach (var entry in known)
                KnownHostsList.Children.Add(BuildKnownHostRow(entry));
        }
    }

    private Border BuildIdentityRow(KeychainIdentityDto item)
    {
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 12 };
        var icon = new SvgIcon { Icon = "KeyGlyph", VerticalAlignment = VerticalAlignment.Center };
        icon[!SvgIcon.StrokeProperty] = new DynamicResourceExtension("text/secondary_readable.Brush");

        var title = new TextBlock { Text = item.Label, FontWeight = FontWeight.SemiBold };
        var sub = new TextBlock { Text = item.Detail, Classes = { "mono" }, TextTrimming = TextTrimming.CharacterEllipsis };
        var info = new StackPanel { Spacing = 2, Children = { title, sub } };

        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
        var badge = new Border
        {
            Padding = new Thickness(8, 2),
            CornerRadius = new CornerRadius(6),
            VerticalAlignment = VerticalAlignment.Center,
            Child = new TextBlock
            {
                Text = item.Source == "local_key" ? "Local SSH key" : (item.HasSecret ? $"{item.Auth} · secret saved" : item.Auth),
                Classes = { "micro" },
            },
        };
        badge[!Border.BackgroundProperty] = new DynamicResourceExtension("accents/primary_subtle.Brush");
        actions.Children.Add(badge);

        var keyPath = ResolveKeyPath(item);
        if (keyPath is not null)
        {
            var copyPubBtn = new ActionButton { Content = "Copy Public Key" };
            copyPubBtn.Click += async (_, _) => await CopyPublicKeyForPathAsync(keyPath, item.Label);
            actions.Children.Add(copyPubBtn);

            var deployBtn = new ActionButton { Content = "Deploy to Host…" };
            deployBtn.Click += (_, _) => OpenDeployDrawer(keyPath, item.Label);
            actions.Children.Add(deployBtn);
        }

        if (item.HostId is { } hostId)
        {
            var editBtn = new ActionButton { Content = "Edit Host" };
            editBtn.Click += (_, _) => EditHostRequested?.Invoke(hostId);
            actions.Children.Add(editBtn);

            if (item.HasSecret)
            {
                var clearBtn = new ActionButton { Content = "Clear Secret", Classes = { "danger" } };
                clearBtn.Click += (_, _) =>
                {
                    try
                    {
                        using var vault = VaultClient.Open();
                        vault.ClearHostSecret(hostId);
                        Reload();
                    }
                    catch (VaultException error)
                    {
                        ShowError(error.Message);
                    }
                };
                actions.Children.Add(clearBtn);
            }
        }

        Grid.SetColumn(info, 1);
        Grid.SetColumn(actions, 2);
        grid.Children.Add(icon);
        grid.Children.Add(info);
        grid.Children.Add(actions);

        var row = new Border { Classes = { "list-row" }, Child = grid };
        if (keyPath is not null)
        {
            var menu = new HostContextMenu();
            var copyPubItem = new MenuItem { Header = "Copy Public Key" };
            copyPubItem.Click += async (_, _) => await CopyPublicKeyForPathAsync(keyPath, item.Label);
            var deployItem = new MenuItem { Header = "Deploy to Host (ssh-copy-id)…" };
            deployItem.Click += (_, _) => OpenDeployDrawer(keyPath, item.Label);
            var copyPathItem = new MenuItem { Header = "Copy Key Path" };
            copyPathItem.Click += async (_, _) =>
            {
                if (TopLevel.GetTopLevel(this)?.Clipboard is { } cb)
                {
                    await cb.SetTextAsync(keyPath);
                    ShowFeedback($"Copied path for {item.Label}.");
                }
            };
            menu.Items.Add(copyPubItem);
            menu.Items.Add(deployItem);
            menu.Items.Add(new Separator());
            menu.Items.Add(copyPathItem);
            row.ContextMenu = menu;
        }
        return row;
    }

    private static string? ResolveKeyPath(KeychainIdentityDto item)
    {
        if (item.IdentityFiles.Length > 0 && !string.IsNullOrWhiteSpace(item.IdentityFiles[0]))
            return item.IdentityFiles[0];
        if (item.Source == "local_key" && !string.IsNullOrWhiteSpace(item.Detail))
            return item.Detail;
        return null;
    }

    private Border BuildKnownHostRow(KnownHostDto entry)
    {
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 12 };
        var title = new TextBlock { Text = $"{entry.Address}:{entry.Port}  ·  {entry.Algorithm}", FontWeight = FontWeight.SemiBold };
        var fp = new TextBlock { Text = entry.Fingerprint, Classes = { "mono" }, TextTrimming = TextTrimming.CharacterEllipsis };
        var info = new StackPanel { Spacing = 2, Children = { title, fp } };

        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
        var copyBtn = new ActionButton { Content = "Copy" };
        copyBtn.Click += async (_, _) =>
        {
            if (TopLevel.GetTopLevel(this)?.Clipboard is { } cb)
                await cb.SetTextAsync(entry.Fingerprint);
        };
        var editBtn = new ActionButton { Content = "Edit" };
        editBtn.Click += (_, _) => OpenEditKnownHost(entry);
        var deleteBtn = new ActionButton { Content = "Remove", Classes = { "danger" } };
        deleteBtn.Click += (_, _) =>
        {
            try
            {
                using var vault = VaultClient.Open();
                vault.DeleteKnownHost(entry.Id);
                Reload();
            }
            catch (VaultException error)
            {
                ErrorBanner.Text = error.Message;
                ErrorBanner.IsVisible = true;
            }
        };
        actions.Children.Add(copyBtn);
        actions.Children.Add(editBtn);
        actions.Children.Add(deleteBtn);

        Grid.SetColumn(actions, 1);
        grid.Children.Add(info);
        grid.Children.Add(actions);
        return new Border { Classes = { "list-row" }, Child = grid };
    }

    private void OpenAddKnownHost(object? sender, RoutedEventArgs e)
    {
        editingKnownHostId = null;
        EditorTitle.Text = "Add Known Host";
        KhAddressBox.Text = "";
        KhPortBox.Text = "22";
        KhAlgoBox.Text = "ssh-ed25519";
        KhFingerprintBox.Text = "";
        EditorError.IsVisible = false;
        EditorOverlay.IsVisible = true;
        KhAddressBox.Focus();
    }

    private void OpenEditKnownHost(KnownHostDto entry)
    {
        editingKnownHostId = entry.Id;
        EditorTitle.Text = "Edit Known Host";
        KhAddressBox.Text = entry.Address;
        KhPortBox.Text = entry.Port.ToString();
        KhAlgoBox.Text = entry.Algorithm;
        KhFingerprintBox.Text = entry.Fingerprint;
        EditorError.IsVisible = false;
        EditorOverlay.IsVisible = true;
        KhAddressBox.Focus();
    }

    private void SaveKnownHostClick(object? sender, RoutedEventArgs e)
    {
        EditorError.IsVisible = false;
        if (!ushort.TryParse(KhPortBox.Text?.Trim(), out var port) || port == 0)
        {
            EditorError.Text = "Enter a port between 1 and 65535.";
            EditorError.IsVisible = true;
            return;
        }
        try
        {
            using var vault = VaultClient.Open();
            vault.SaveKnownHost(new SaveKnownHostRequest(
                editingKnownHostId,
                KhAddressBox.Text?.Trim() ?? "",
                port,
                KhAlgoBox.Text?.Trim() ?? "",
                KhFingerprintBox.Text?.Trim() ?? ""));
            EditorOverlay.IsVisible = false;
            Reload();
        }
        catch (VaultException error)
        {
            EditorError.Text = error.Message;
            EditorError.IsVisible = true;
        }
    }

    private void CloseEditor(object? sender, PointerPressedEventArgs e) => EditorOverlay.IsVisible = false;
    private void CloseEditorClick(object? sender, RoutedEventArgs e) => EditorOverlay.IsVisible = false;
}
