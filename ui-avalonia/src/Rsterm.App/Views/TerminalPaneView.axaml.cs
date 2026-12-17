using Avalonia;
using Avalonia.Controls;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Avalonia.Threading;
using Rsterm.App.Controls;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

internal sealed record TerminalTarget(
    string Destination,
    string Label,
    string? User = null,
    string? HostId = null,
    bool ForwardAgent = false,
    bool IsLocal = false,
    string? LocalShell = null,
    string? LocalCwd = null);

public sealed partial class TerminalPaneView : UserControl, IDisposable
{
    private readonly DispatcherTimer events;
    private Window? owner;
    private bool disposed;
    private bool prompting;
    private Window? activePrompt;

    internal SessionClient Session { get; private set; } = null!;
    internal TerminalTarget Target { get; private set; } = null!;
    internal string Title { get; private set; } = "";
    internal string Status { get; private set; } = "Connecting";
    internal string? Cwd { get; private set; }
    internal bool IsConnected { get; private set; }
    internal bool RemoteClipboardWrites { get; private set; }
    internal ushort Columns => Canvas.Columns;
    internal event Action<TerminalPaneView>? Changed;
    internal event Action<TerminalPaneView>? Activated;
    internal event Action<TerminalPaneView>? CloseRequested;
    internal event Action<TerminalPaneView, TerminalInput>? Input;
    internal event Action<float>? Zoom;
    internal event Action<string>? HostConnected;
    private readonly Rsterm.Core.HostOverridesDto? overrides;

    public TerminalPaneView()
    {
        InitializeComponent();
        events = new DispatcherTimer(TimeSpan.FromMilliseconds(40), DispatcherPriority.Background, (_, _) => ReadEvents());
        events.Stop();
        SizeChanged += (_, e) =>
        {
            PaneUser.IsVisible = e.NewSize.Width >= 420;
            StatusText.IsVisible = e.NewSize.Width >= 300;
        };
        Canvas.GotFocus += (_, _) => Activated?.Invoke(this);
        Canvas.GridSizeChanged += () => Changed?.Invoke(this);
        Canvas.Input = input => Input?.Invoke(this, input);
        Canvas.Zoom = size => Zoom?.Invoke(size);
        Canvas.Connected = () => IsConnected;
    }

    internal TerminalPaneView(Window owner, TerminalTarget target, SessionClient session, float fontSize, Rsterm.Core.HostOverridesDto? overrides = null) : this()
    {
        this.owner = owner;
        Target = target;
        Session = session;
        RemoteClipboardWrites = session.RemoteClipboardWrites;
        Title = target.Label;
        PaneTitle.Text = target.Label;
        PaneUser.Text = target.IsLocal
            ? "Local Shell"
            : (target.User is null ? "SSH" : $"{target.User} · SSH");
        SetStatus("Connecting", "warning");
        this.overrides = overrides;
        SetFontSize(fontSize);
        Canvas.AttachSession(session);
        events.Start();
    }

    internal void FocusCanvas() => Canvas.Focus();
    internal void SetFontSize(float size) => Canvas.SetFontSize(overrides?.TerminalFontSize ?? size);
    internal void ApplyPreferences(Rsterm.Core.AppSettingsDto settings)
    {
        Canvas.SetTerminalFont(overrides?.TerminalFontFamily ?? settings.TerminalFontFamily);
        Canvas.SetLineHeight(settings.TerminalLineHeight);
        Canvas.CopyOnSelect = settings.CopyOnSelect;
        Canvas.RightClickPaste = settings.RightClickPaste;
    }
    internal void ApplyThemeOverride(Rsterm.Core.ThemeOptionDto? theme) => Canvas.ApplyThemeOverride(theme);
    internal void SetRemoteClipboardWrites(bool enabled)
    {
        if (Session.SetRemoteClipboardWrites(enabled))
            RemoteClipboardWrites = enabled;
    }

    internal void SetFrame(bool selected, bool broadcast, bool multiple)
    {
        PaneBorder[!Border.BorderBrushProperty] = new DynamicResourceExtension(broadcast ? "accents/warning.Brush" :
            selected && multiple ? "borders/focus.Brush" : "borders/subtle.Brush");
        ClosePaneButton.IsVisible = multiple;
    }

    private void ReadEvents()
    {
        if (disposed || prompting)
            return;
        foreach (var item in Session.PollEvents())
            _ = ApplyEventAsync(item);
    }

    private async Task ApplyEventAsync(SessionEvent item)
    {
        switch (item.Kind)
        {
            case "connecting":
                SetStatus("Connecting", "warning");
                break;
            case "hostKeyPrompt":
                SetStatus("Verify host key", "warning");
                await AskAsync(item, secret: false);
                break;
            case "credentialPrompt":
                SetStatus("Authenticating", "warning");
                await AskAsync(item, secret: true);
                break;
            case "connected":
                if (!IsConnected && Target.HostId is { } hostId) HostConnected?.Invoke(hostId);
                IsConnected = true;
                SetStatus("Connected", "success");
                ToolTip.SetTip(StatusBadge, Target.IsLocal ? (item.Authentication ?? "Local Shell") : $"{item.Authentication} · {item.LatencyMs} ms");
                break;
            case "disconnected":
                IsConnected = false;
                SetStatus(item.Reason ?? "Disconnected", "warning");
                break;
            case "error":
                IsConnected = false;
                ErrorText.Text = item.Message ?? "Could not connect.";
                TraceText.Text = item.Trace ?? "";
                TraceButton.IsEnabled = CopyTraceButton.IsEnabled = !string.IsNullOrEmpty(item.Trace);
                ConnectionErrorBanner.IsVisible = true;
                SetStatus("Disconnected", "danger");
                break;
            case "title":
                Title = string.IsNullOrWhiteSpace(item.Text) ? Target.Label : item.Text;
                if (Target.IsLocal && Path.IsPathFullyQualified(Title) && Title.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
                    Title = Path.GetFileNameWithoutExtension(Title);
                PaneTitle.Text = Title;
                ToolTip.SetTip(PaneTitle, item.Text);
                Changed?.Invoke(this);
                break;
            case "clipboard":
                if (item.Text is { } clip && owner?.Clipboard is { } clipboard)
                    await clipboard.SetTextAsync(clip);
                break;
            case "cwd":
                Cwd = item.Text;
                Changed?.Invoke(this);
                break;
            case "bell":
                // The status badge provides a visual bell without emitting remote audio.
                ToolTip.SetTip(StatusBadge, "Terminal bell");
                break;
            case "latency":
                ToolTip.SetTip(StatusBadge, $"{item.LatencyMs} ms");
                break;
            case "inputWarning":
                ToolTip.SetTip(StatusBadge, item.Message);
                break;
        }
    }

    private void SetStatus(string status, string accent)
    {
        Status = status;
        StatusText.Text = status;
        StateDot[!Border.BackgroundProperty] = new DynamicResourceExtension($"accents/{accent}.Brush");
        StatusBadge[!Border.BackgroundProperty] = new DynamicResourceExtension($"accents/{accent}_subtle.Brush");
        Changed?.Invoke(this);
    }

    private async Task AskAsync(SessionEvent item, bool secret)
    {
        if (owner is null)
            return;
        prompting = true;
        var title = secret ? item.Prompt ?? "SSH credentials" : "Verify SSH host key";
        var dialog = new Window
        {
            Title = title, Width = 480, SizeToContent = SizeToContent.Height, CanResize = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
        };
        activePrompt = dialog;
        dialog[!Window.BackgroundProperty] = new DynamicResourceExtension("backgrounds/surface.Brush");
        var content = new StackPanel { Margin = new Thickness(20), Spacing = 15 };
        content.Children.Add(new TextBlock { Text = item.Endpoint, TextWrapping = TextWrapping.Wrap, FontWeight = FontWeight.SemiBold });
        TextBox? input = null;
        if (secret)
        {
            input = new TextBox { PasswordChar = '●', PlaceholderText = title };
            content.Children.Add(input);
        }
        else
        {
            content.Children.Add(new TextBlock { Text = "Compare this fingerprint with the one supplied by your server administrator.", TextWrapping = TextWrapping.Wrap });
            content.Children.Add(new SelectableTextBlock { Text = $"{item.Algorithm}  {item.Fingerprint}", TextWrapping = TextWrapping.Wrap });
        }
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Spacing = 8 };
        var reject = new ActionButton { Content = secret ? "Cancel" : "Reject", IsCancel = true };
        var accept = new ActionButton { Content = secret ? "Authenticate" : "Trust & Connect", IsDefault = secret };
        accept.Classes.Add("primary");
        reject.Click += (_, _) => dialog.Close(false);
        accept.Click += (_, _) => dialog.Close(true);
        buttons.Children.Add(reject);
        buttons.Children.Add(accept);
        content.Children.Add(buttons);
        dialog.Content = content;
        try
        {
            var accepted = await dialog.ShowDialog<bool>(owner);
            if (!disposed)
            {
                if (secret)
                    Session.RespondCredential(accepted ? input!.Text ?? "" : null);
                else
                    Session.RespondHostKey(accepted);
            }
        }
        finally
        {
            if (input is not null)
                input.Text = null;
            activePrompt = null;
            prompting = false;
        }
    }

    internal void TryReconnect()
    {
        if (disposed || prompting || !Session.Reconnect())
            return;
        IsConnected = false;
        Cwd = null;
        PaneTitle.Text = Title = Target.Label;
        TracePanel.IsVisible = ConnectionErrorBanner.IsVisible = false;
        TraceButton.Content = "Show Connection Trace";
        Canvas.ResetGrid();
        SetStatus("Connecting", "warning");
    }

    private void Reconnect(object? sender, RoutedEventArgs args) => TryReconnect();
    private void RequestClose(object? sender, RoutedEventArgs args) => CloseRequested?.Invoke(this);
    private void ToggleTrace(object? sender, RoutedEventArgs args)
    {
        TracePanel.IsVisible = !TracePanel.IsVisible;
        TraceButton.Content = TracePanel.IsVisible ? "Hide Connection Trace" : "Show Connection Trace";
    }
    private async void CopyTrace(object? sender, RoutedEventArgs args)
    {
        if (owner?.Clipboard is { } clipboard && TraceText.Text is { Length: > 0 } trace)
            await clipboard.SetTextAsync(trace);
    }

    public void Dispose()
    {
        if (disposed)
            return;
        disposed = true;
        events.Stop();
        activePrompt?.Close(false);
        Canvas.Dispose();
        Session?.Dispose();
    }
}
