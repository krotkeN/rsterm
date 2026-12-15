using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Rsterm.Core;

namespace Rsterm.App.Controls;

public sealed partial class HostCard : UserControl
{
    public static readonly RoutedEvent<HostConnectEventArgs> ConnectRequestedEvent =
        RoutedEvent.Register<HostCard, HostConnectEventArgs>("ConnectRequested", RoutingStrategies.Bubble);

    public HostCard()
    {
        InitializeComponent();
        DoubleTapped += (_, args) =>
        {
            if (args.Source is not Button)
            {
                RaiseConnect(false);
                args.Handled = true;
            }
        };
    }

    internal HostCard(HostCardModel model) : this()
    {
        DataContext = model;
        HostMenu.DataContext = model;
        Accent.Classes.Add(model.AccentIndex switch { 1 => "green", 2 => "amber", _ => "blue" });
    }

    private void OpenMenu(object? sender, RoutedEventArgs e) => HostMenu.Open(this);
    private void ConnectHost(object? sender, RoutedEventArgs e) => RaiseConnect(false);
    private void ConnectSplit(object? sender, RoutedEventArgs e) => RaiseConnect(true);

    private void RaiseConnect(bool split)
    {
        if (DataContext is HostCardModel card)
            RaiseEvent(new HostConnectEventArgs(card.Host, split));
    }

    private async void CopyAddress(object? sender, RoutedEventArgs e)
    {
        if (DataContext is HostCardModel host && TopLevel.GetTopLevel(this)?.Clipboard is { } clipboard)
            await clipboard.SetTextAsync(host.Host.Endpoint);
    }
}

public sealed class HostConnectEventArgs(HostEntry host, bool split) : RoutedEventArgs(HostCard.ConnectRequestedEvent)
{
    public HostEntry Host { get; } = host;
    public bool Split { get; } = split;
}
