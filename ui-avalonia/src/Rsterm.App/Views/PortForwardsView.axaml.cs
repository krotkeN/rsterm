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

public sealed partial class PortForwardsView : UserControl
{
    private sealed record HostOption(string? Id, string Label)
    {
        public override string ToString() => Label;
    }

    private ForwardRuleDto[] rules = [];
    private IReadOnlyList<HostEntry> hosts = [];
    private long? editingId;
    private string selectedKind = "local";

    internal Func<ForwardRuleDto, ActiveForwardDto?>? ResolveLiveTunnel { get; set; }
    internal event Action<ForwardRuleDto>? ToggleLiveRequested;
    internal event Action? ForwardsChanged;

    public PortForwardsView()
    {
        InitializeComponent();
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape && EditorOverlay.IsVisible)
            {
                EditorOverlay.IsVisible = false;
                args.Handled = true;
            }
        };
    }

    internal void Reload(IReadOnlyList<HostEntry> savedHosts)
    {
        hosts = savedHosts;
        ErrorBanner.IsVisible = false;
        try
        {
            using var vault = VaultClient.Open();
            rules = vault.ListForwards();
            RenderList();
        }
        catch (VaultException error)
        {
            ErrorBanner.Text = error.Message;
            ErrorBanner.IsVisible = true;
        }
    }

    private void FilterChanged(object? sender, TextChangedEventArgs e) => RenderList();

    private void RenderList()
    {
        ForwardsList.Children.Clear();
        var query = FilterBox.Text?.Trim() ?? "";
        var filtered = rules.Where(r =>
            query.Length == 0 ||
            r.Name.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            (r.HostAlias?.Contains(query, StringComparison.OrdinalIgnoreCase) ?? false) ||
            r.BindIp.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            r.BindPort.ToString().Contains(query, StringComparison.OrdinalIgnoreCase)).ToArray();

        if (filtered.Length == 0)
        {
            ForwardsList.Children.Add(new TextBlock
            {
                Text = rules.Length == 0
                    ? "No port-forwarding rules saved yet. Click + New Forward to define a tunnel."
                    : "No port forwards match this filter.",
                Classes = { "caption" },
            });
            return;
        }

        foreach (var rule in filtered)
        {
            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 12 };
            var icon = new SvgIcon { Icon = "ForwardGlyph", VerticalAlignment = VerticalAlignment.Center };
            icon[!SvgIcon.StrokeProperty] = new DynamicResourceExtension("text/secondary_readable.Brush");

            var kindLabel = rule.Kind switch
            {
                "remote" => "Remote (-R)",
                "dynamic" => "SOCKS5 (-D)",
                _ => "Local (-L)",
            };
            var spec = rule.Kind == "dynamic"
                ? $"{rule.BindIp}:{rule.BindPort} (SOCKS5)"
                : $"{rule.BindIp}:{rule.BindPort}  →  {rule.DestinationHost}:{rule.DestinationPort}";

            var header = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            header.Children.Add(new TextBlock { Text = rule.Name, FontWeight = FontWeight.SemiBold, VerticalAlignment = VerticalAlignment.Center });
            var kindBadge = new Border
            {
                Padding = new Thickness(7, 1),
                CornerRadius = new CornerRadius(6),
                Child = new TextBlock { Text = kindLabel, Classes = { "micro" } },
            };
            kindBadge[!Border.BackgroundProperty] = new DynamicResourceExtension("accents/primary_subtle.Brush");
            header.Children.Add(kindBadge);

            var scopeBadge = new Border
            {
                Padding = new Thickness(7, 1),
                CornerRadius = new CornerRadius(6),
                Child = new TextBlock { Text = rule.HostAlias ?? "All hosts", Classes = { "micro" } },
            };
            scopeBadge[!Border.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface_elevated.Brush");
            header.Children.Add(scopeBadge);

            var info = new StackPanel { Spacing = 3, Children = { header, new TextBlock { Text = spec, Classes = { "mono" } } } };
            var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
            var live = ResolveLiveTunnel?.Invoke(rule);
            if (live is not null)
            {
                var liveBadge = new Border
                {
                    Padding = new Thickness(7, 2),
                    CornerRadius = new CornerRadius(6),
                    VerticalAlignment = VerticalAlignment.Center,
                    Child = new TextBlock { Text = live.BoundAddress is { } addr ? $"Active · {addr}" : live.State, Classes = { "micro" } },
                };
                liveBadge[!Border.BackgroundProperty] = new DynamicResourceExtension(
                    live.State == "failed" ? "accents/danger_subtle.Brush" : "accents/success_subtle.Brush");
                actions.Children.Add(liveBadge);
            }
            var toggleBtn = new ActionButton
            {
                Content = live is not null ? "Stop" : "Start",
                Classes = { live is not null ? "danger" : "primary" },
            };
            toggleBtn.Click += (_, _) => ToggleLiveRequested?.Invoke(rule);
            actions.Children.Add(toggleBtn);
            var editBtn = new ActionButton { Content = "Edit" };
            editBtn.Click += (_, _) => OpenEdit(rule);
            var deleteBtn = new ActionButton { Content = "Delete", Classes = { "danger" } };
            deleteBtn.Click += (_, _) => DeleteForward(rule.Id);
            actions.Children.Add(editBtn);
            actions.Children.Add(deleteBtn);

            Grid.SetColumn(info, 1);
            Grid.SetColumn(actions, 2);
            grid.Children.Add(icon);
            grid.Children.Add(info);
            grid.Children.Add(actions);
            ForwardsList.Children.Add(new Border { Classes = { "list-row" }, Child = grid });
        }
    }

    private void PopulateHostChoices(string? selectedHostId)
    {
        var items = new List<HostOption> { new(null, "All hosts (global rule)") };
        foreach (var host in hosts)
            items.Add(new(host.Id, $"{host.Alias} ({host.Endpoint})"));
        HostCombo.ItemsSource = items;
        var idx = selectedHostId is null ? 0 : items.FindIndex(i => i.Id == selectedHostId);
        HostCombo.SelectedIndex = idx >= 0 ? idx : 0;
    }

    private void SetKind(string kind)
    {
        selectedKind = kind is "remote" or "dynamic" ? kind : "local";
        LocalBtn.Classes.Set("selected", selectedKind == "local");
        RemoteBtn.Classes.Set("selected", selectedKind == "remote");
        DynamicBtn.Classes.Set("selected", selectedKind == "dynamic");
        DestinationRow.IsVisible = selectedKind != "dynamic";
        SocksNote.IsVisible = selectedKind == "dynamic";
    }

    private void SelectLocal(object? sender, RoutedEventArgs e) => SetKind("local");
    private void SelectRemote(object? sender, RoutedEventArgs e) => SetKind("remote");
    private void SelectDynamic(object? sender, RoutedEventArgs e) => SetKind("dynamic");

    private void OpenCreate(object? sender, RoutedEventArgs e)
    {
        editingId = null;
        EditorTitle.Text = "New Port Forward";
        NameBox.Text = "";
        BindIpBox.Text = "127.0.0.1";
        BindPortBox.Text = "";
        DestHostBox.Text = "127.0.0.1";
        DestPortBox.Text = "";
        PopulateHostChoices(null);
        SetKind("local");
        EditorError.IsVisible = false;
        EditorOverlay.IsVisible = true;
        NameBox.Focus();
    }

    private void OpenEdit(ForwardRuleDto rule)
    {
        editingId = rule.Id;
        EditorTitle.Text = "Edit Port Forward";
        NameBox.Text = rule.Name;
        BindIpBox.Text = rule.BindIp;
        BindPortBox.Text = rule.BindPort.ToString();
        DestHostBox.Text = rule.DestinationHost ?? "127.0.0.1";
        DestPortBox.Text = rule.DestinationPort?.ToString() ?? "";
        PopulateHostChoices(rule.HostId);
        SetKind(rule.Kind);
        EditorError.IsVisible = false;
        EditorOverlay.IsVisible = true;
        NameBox.Focus();
    }

    private void SaveForwardClick(object? sender, RoutedEventArgs e)
    {
        EditorError.IsVisible = false;
        if (!ushort.TryParse(BindPortBox.Text?.Trim(), out var bindPort))
        {
            EditorError.Text = "Enter a bind port from 0 to 65535.";
            EditorError.IsVisible = true;
            return;
        }
        ushort? destPort = null;
        string? destHost = null;
        if (selectedKind != "dynamic")
        {
            if (!ushort.TryParse(DestPortBox.Text?.Trim(), out var parsedDest) || parsedDest == 0)
            {
                EditorError.Text = "Enter a destination port from 1 to 65535.";
                EditorError.IsVisible = true;
                return;
            }
            destHost = DestHostBox.Text?.Trim();
            destPort = parsedDest;
        }
        try
        {
            using var vault = VaultClient.Open();
            vault.SaveForward(new SaveForwardRequest(
                editingId,
                NameBox.Text?.Trim() ?? "",
                (HostCombo.SelectedItem as HostOption)?.Id,
                selectedKind,
                BindIpBox.Text?.Trim() ?? "127.0.0.1",
                bindPort,
                destHost,
                destPort));
            EditorOverlay.IsVisible = false;
            Reload(hosts);
            ForwardsChanged?.Invoke();
        }
        catch (VaultException error)
        {
            EditorError.Text = error.Message;
            EditorError.IsVisible = true;
        }
    }

    private void DeleteForward(long id)
    {
        try
        {
            using var vault = VaultClient.Open();
            vault.DeleteForward(id);
            Reload(hosts);
            ForwardsChanged?.Invoke();
        }
        catch (VaultException error)
        {
            ErrorBanner.Text = error.Message;
            ErrorBanner.IsVisible = true;
        }
    }

    private void CloseEditor(object? sender, PointerPressedEventArgs e) => EditorOverlay.IsVisible = false;
    private void CloseEditorClick(object? sender, RoutedEventArgs e) => EditorOverlay.IsVisible = false;
}
