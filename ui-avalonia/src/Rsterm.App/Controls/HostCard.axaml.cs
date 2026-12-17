using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.VisualTree;
using Rsterm.Core;

namespace Rsterm.App.Controls;

public enum HostCardAction { Edit, Duplicate, Delete, OpenSftp }

public sealed partial class HostCard : UserControl
{
    public static readonly RoutedEvent<HostConnectEventArgs> ConnectRequestedEvent =
        RoutedEvent.Register<HostCard, HostConnectEventArgs>("ConnectRequested", RoutingStrategies.Bubble);

    public static readonly RoutedEvent<HostActionEventArgs> ActionRequestedEvent =
        RoutedEvent.Register<HostCard, HostActionEventArgs>("ActionRequested", RoutingStrategies.Bubble);

    public HostCard()
    {
        InitializeComponent();
        KeyDown += (_, args) =>
        {
            if (args.Source != this)
                return;
            if (args.Key == Key.Enter && (args.KeyModifiers == KeyModifiers.None || args.KeyModifiers == Views.Shortcuts.Primary))
                RaiseConnect(args.KeyModifiers == Views.Shortcuts.Primary);
            else if (args.Key == Key.F2 && args.KeyModifiers == KeyModifiers.None)
                RaiseAction(HostCardAction.Edit);
            else
                return;
            args.Handled = true;
        };
        DoubleTapped += (_, args) =>
        {
            if (args.Source is Avalonia.Visual source && source.FindAncestorOfType<Button>(includeSelf: true) is null)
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
        if (model.Host.AccentColor is uint rgb)
        {
            Accent.Background = new SolidColorBrush(Color.FromRgb((byte)(rgb >> 16), (byte)(rgb >> 8), (byte)rgb));
        }
        else
        {
            Accent.Classes.Add(model.AccentIndex switch { 1 => "green", 2 => "amber", _ => "blue" });
        }
    }

    private void OpenMenu(object? sender, RoutedEventArgs e) => HostMenu.Open(this);
    private void ConnectHost(object? sender, RoutedEventArgs e) => RaiseConnect(false);
    private void ConnectSplit(object? sender, RoutedEventArgs e) => RaiseConnect(true);
    private void EditHost(object? sender, RoutedEventArgs e) => RaiseAction(HostCardAction.Edit);
    private void DuplicateHost(object? sender, RoutedEventArgs e) => RaiseAction(HostCardAction.Duplicate);
    private void DeleteHost(object? sender, RoutedEventArgs e) => RaiseAction(HostCardAction.Delete);
    private void OpenSftp(object? sender, RoutedEventArgs e) => RaiseAction(HostCardAction.OpenSftp);

    private void RaiseConnect(bool split)
    {
        if (DataContext is HostCardModel card)
            RaiseEvent(new HostConnectEventArgs(card.Host, split));
    }

    private void RaiseAction(HostCardAction action)
    {
        if (DataContext is HostCardModel card)
            RaiseEvent(new HostActionEventArgs(card.Host, action));
    }

    private async void CopyAddress(object? sender, RoutedEventArgs e)
    {
        if (DataContext is HostCardModel host && TopLevel.GetTopLevel(this)?.Clipboard is { } clipboard)
            await clipboard.SetTextAsync(host.Host.Endpoint);
    }

    private async void CopySshCommand(object? sender, RoutedEventArgs e)
    {
        if (DataContext is HostCardModel host && TopLevel.GetTopLevel(this)?.Clipboard is { } clipboard)
            await clipboard.SetTextAsync(host.Host.SshCommand);
    }
}

public sealed class HostConnectEventArgs(HostEntry host, bool split) : RoutedEventArgs(HostCard.ConnectRequestedEvent)
{
    public HostEntry Host { get; } = host;
    public bool Split { get; } = split;
}

public sealed class HostActionEventArgs(HostEntry host, HostCardAction action) : RoutedEventArgs(HostCard.ActionRequestedEvent)
{
    public HostEntry Host { get; } = host;
    public HostCardAction Action { get; } = action;
}
