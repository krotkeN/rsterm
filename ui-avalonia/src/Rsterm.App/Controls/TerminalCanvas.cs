using Avalonia;
using Avalonia.Automation.Peers;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Input.TextInput;
using Avalonia.Media;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Rsterm.Core.Interop;

namespace Rsterm.App.Controls;

internal enum InputKind { Text, Key, Paste, Snippet }
internal readonly record struct TerminalInput(InputKind Kind, string Value, TerminalModifiers Modifiers = TerminalModifiers.None);

public sealed partial class TerminalCanvas : Control, IDisposable
{
    private const float InsetX = 20;
    private const float InsetY = 15;
    private const float DefaultFontSize = 14;
    private static readonly string[] AnsiKeys =
    [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
        "bright_black", "bright_red", "bright_green", "bright_yellow",
        "bright_blue", "bright_magenta", "bright_cyan", "bright_white",
    ];
    private readonly object gate = new();
    private readonly DispatcherTimer timer;
    private readonly TerminalDrawing drawing;
    private readonly TerminalIme ime;
    private RstermCell[] cells = [];
    private RstermGridHeader header;
    private SessionClient? session;
    private float fontSize = DefaultFontSize;
    private float lineHeightMultiplier = 1.25f;
    private float cellWidth = 8.4f;
    private float cellHeight = 20;
    private float scale = 1;
    private double wheelRemainder;
    private (int Row, int Col) hover = (-1, -1);
    private TerminalMouseButton? remoteButton;
    private bool selecting;
    internal bool RightClickPaste { get; set; }
    internal bool CopyOnSelect { get; set; }
    private bool focused;
    private bool disposed;

    [GeneratedStyledProperty] public partial IBrush? CanvasBrush { get; set; }
    [GeneratedStyledProperty] public partial IBrush? TextBrush { get; set; }
    [GeneratedStyledProperty] public partial IBrush? CursorBrush { get; set; }
    [GeneratedStyledProperty] public partial IBrush? SelectionBrush { get; set; }
    [GeneratedStyledProperty] public partial IBrush? MatchBrush { get; set; }
    [GeneratedStyledProperty] public partial IBrush? ActiveMatchBrush { get; set; }

    internal Action<TerminalInput>? Input { get; set; }
    internal Action<float>? Zoom { get; set; }
    internal Func<bool>? Connected { get; set; }
    internal event Action? GridSizeChanged;
    public ushort Columns => header.cols;

    public TerminalCanvas()
    {
        Focusable = true;
        ClipToBounds = true;
        drawing = new TerminalDrawing(this);
        ime = new TerminalIme(this);
        TextInputMethodClientRequested += (_, args) => args.Client = ime;
        timer = new DispatcherTimer(TimeSpan.FromMilliseconds(8), DispatcherPriority.Render, (_, _) => RefreshGrid());
        timer.Stop();
        SizeChanged += (_, _) => UpdateMetrics();
        ActualThemeVariantChanged += (_, _) => UpdatePalette();
    }

    internal void AttachSession(SessionClient value)
    {
        session = value;
        ResetGrid();
        UpdateMetrics();
        UpdatePalette();
    }

    internal void ResetGrid()
    {
        lock (gate) header = default;
        InvalidateVisual();
    }

    internal void SetFontSize(float value)
    {
        lock (gate) fontSize = Math.Clamp(value, 8, 36);
        UpdateMetrics();
    }

    internal void SetLineHeight(float multiplier)
    {
        lock (gate) lineHeightMultiplier = Math.Clamp(multiplier, 1.0f, 1.6f);
        UpdateMetrics();
    }

    private uint[]? ansiOverride;

    internal void ApplyThemeOverride(Rsterm.Core.ThemeOptionDto? theme)
    {
        ansiOverride = theme?.Ansi is { Length: 16 } colors ? colors : null;
        if (theme is null)
        {
            ClearValue(CanvasBrushProperty);
            ClearValue(TextBrushProperty);
            ClearValue(CursorBrushProperty);
            ClearValue(SelectionBrushProperty);
            UpdatePalette();
            InvalidateVisual();
            return;
        }
        static SolidColorBrush BrushFromRgb(uint rgb, byte alpha = 255) =>
            new(Color.FromArgb(alpha, (byte)(rgb >> 16), (byte)(rgb >> 8), (byte)rgb));
        CanvasBrush = BrushFromRgb(theme.Background);
        TextBrush = BrushFromRgb(theme.Foreground);
        CursorBrush = BrushFromRgb(theme.Cursor);
        SelectionBrush = BrushFromRgb(theme.Selection, 128);
        UpdatePalette();
        InvalidateVisual();
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        if (!disposed)
        {
            UpdateMetrics();
            UpdatePalette();
            timer.Start();
        }
    }

    private void UpdatePalette()
    {
        if (session is not { IsClosed: false } active)
            return;
        if (ansiOverride != null)
        {
            active.SetPalette(ansiOverride);
            return;
        }
        Span<uint> colors = stackalloc uint[16];
        for (var index = 0; index < colors.Length; index++)
        {
            if (!this.TryFindResource($"terminal/ansi/{AnsiKeys[index]}", ActualThemeVariant, out var value) ||
                value is not Color color)
                return;
            colors[index] = (uint)(color.R << 16 | color.G << 8 | color.B);
        }
        active.SetPalette(colors);
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        timer.Stop();
        base.OnDetachedFromVisualTree(e);
    }

    private void UpdateMetrics()
    {
        lock (gate)
        {
            scale = (float)(TopLevel.GetTopLevel(this)?.RenderScaling ?? 1);
            cellWidth = MathF.Max(1 / scale, Snap(fontSize * advanceRatio));
            cellHeight = MathF.Max(1 / scale, Snap(fontSize * MathF.Max(1.0f, lineHeightMultiplier * (20f / 17.5f))));
        }
        if (Bounds.Width > 0 && Bounds.Height > 0 && session is { IsClosed: false } active)
        {
            var cols = (ushort)Math.Clamp((int)((Bounds.Width - InsetX * 2) / cellWidth), 2, 512);
            var rows = (ushort)Math.Clamp((int)((Bounds.Height - InsetY * 2) / cellHeight), 1, 256);
            active.Resize(cols, rows);
        }
        InvalidateVisual();
    }

    private void RefreshGrid()
    {
        if (!IsEffectivelyVisible || session is not { IsClosed: false } active)
            return;
        if (TopLevel.GetTopLevel(this)?.RenderScaling is double current && (float)current != scale)
            UpdateMetrics();
        bool moved;
        bool resized;
        lock (gate)
        {
            var next = header;
            var count = active.CopyGrid(header.generation, ref next, cells);
            if (count == -2)
            {
                var required = next.cols * next.rows;
                if (required > cells.Length)
                    Array.Resize(ref cells, required);
                count = active.CopyGrid(header.generation, ref next, cells);
            }
            if (count <= 0)
                return;
            moved = next.cursor_col != header.cursor_col || next.cursor_row != header.cursor_row;
            resized = next.cols != header.cols || next.rows != header.rows;
            header = next;
        }
        if (moved)
            ime.CursorMoved();
        if (resized)
            GridSizeChanged?.Invoke();
        InvalidateVisual();
    }

    protected override void OnGotFocus(FocusChangedEventArgs e)
    {
        base.OnGotFocus(e);
        lock (gate) focused = true;
        InvalidateVisual();
    }

    protected override void OnLostFocus(FocusChangedEventArgs e)
    {
        base.OnLostFocus(e);
        lock (gate) focused = false;
        InvalidateVisual();
    }

    private async Task PasteClipboardAsync()
    {
        if (TopLevel.GetTopLevel(this)?.Clipboard is { } clipboard &&
            await clipboard.TryGetTextAsync() is { Length: > 0 } text &&
            !disposed && IsFocused && Connected?.Invoke() == true)
            Input?.Invoke(new TerminalInput(InputKind.Paste, text));
    }

    protected override async void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (e.Handled)
            return;
        var modifiers = Modifiers(e.KeyModifiers);
        var control = modifiers.HasFlag(TerminalModifiers.Control);
        var shift = modifiers.HasFlag(TerminalModifiers.Shift);
        var alt = modifiers.HasFlag(TerminalModifiers.Alt);
        var command = OperatingSystem.IsMacOS() && e.KeyModifiers == KeyModifiers.Meta;
        if ((command || (control && shift && !alt)) && e.Key is Key.C or Key.V)
        {
            e.Handled = true;
            if (e.Key == Key.C)
                session?.Select(TerminalSelection.Copy);
            else
                await PasteClipboardAsync();
            return;
        }
        if ((command || (control && !alt)) && e.Key is Key.OemPlus or Key.Add or Key.OemMinus or Key.Subtract or Key.D0 or Key.NumPad0)
        {
            e.Handled = true;
            Zoom?.Invoke(e.Key switch
            {
                Key.D0 or Key.NumPad0 => DefaultFontSize,
                Key.OemMinus or Key.Subtract => fontSize - 1,
                _ => fontSize + 1,
            });
            return;
        }
        var name = NamedKey(e.Key);
        if (name is null && (control ^ alt) && e.Key is >= Key.A and <= Key.Z)
            name = ((char)('a' + e.Key - Key.A)).ToString();
        if (name is null && control && !alt)
            name = e.Key switch
            {
                Key.Space => "space",
                Key.OemOpenBrackets => "[",
                Key.OemCloseBrackets => "]",
                Key.OemPipe or Key.OemBackslash => "\\",
                Key.OemMinus => "_",
                _ => null,
            };
        if (name is null || e.KeyModifiers.HasFlag(KeyModifiers.Meta))
            return;
        e.Handled = true;
        if (shift && !control && !alt && header.alt_screen == 0 && e.Key is Key.PageUp or Key.PageDown)
            session?.SendKey(name, modifiers);
        else
            Input?.Invoke(new TerminalInput(InputKind.Key, name, modifiers));
    }

    protected override void OnTextInput(TextInputEventArgs e)
    {
        if (e.Text is { Length: > 0 } text && !text.Any(char.IsControl))
        {
            Input?.Invoke(new TerminalInput(InputKind.Text, text));
            e.Handled = true;
        }
        base.OnTextInput(e);
    }

    private static string? NamedKey(Key key) => key switch
    {
        Key.Enter => "enter", Key.Escape => "escape", Key.Back => "backspace", Key.Tab => "tab",
        Key.Up => "up", Key.Down => "down", Key.Left => "left", Key.Right => "right",
        Key.Home => "home", Key.End => "end", Key.PageUp => "pageup", Key.PageDown => "pagedown",
        Key.Insert => "insert", Key.Delete => "delete",
        Key.F1 => "f1", Key.F2 => "f2", Key.F3 => "f3", Key.F4 => "f4",
        Key.F5 => "f5", Key.F6 => "f6", Key.F7 => "f7", Key.F8 => "f8",
        Key.F9 => "f9", Key.F10 => "f10", Key.F11 => "f11", Key.F12 => "f12",
        _ => null,
    };

    private static TerminalModifiers Modifiers(KeyModifiers modifiers) =>
        ((modifiers & KeyModifiers.Shift) != 0 ? TerminalModifiers.Shift : 0) |
        ((modifiers & KeyModifiers.Alt) != 0 ? TerminalModifiers.Alt : 0) |
        ((modifiers & KeyModifiers.Control) != 0 ? TerminalModifiers.Control : 0);

    private (ushort Row, ushort Col, bool Right) CellAt(Point point)
    {
        var x = (point.X - InsetX) / cellWidth;
        var y = (point.Y - InsetY) / cellHeight;
        var col = (ushort)Math.Clamp((int)Math.Floor(x), 0, Math.Max(0, header.cols - 1));
        var row = (ushort)Math.Clamp((int)Math.Floor(y), 0, Math.Max(0, header.rows - 1));
        return (row, col, x - col >= 0.5);
    }

    protected override async void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        Focus();
        if (session is not { IsClosed: false } current || Connected?.Invoke() != true)
            return;
        var pointer = e.GetCurrentPoint(this);
        var (row, col, right) = CellAt(pointer.Position);
        var mods = Modifiers(e.KeyModifiers);
        if (pointer.Properties.IsLeftButtonPressed && mods.HasFlag(TerminalModifiers.Control) &&
            current.LinkAt(header.generation, row, col) is { } link &&
            Uri.TryCreate(link, UriKind.Absolute, out var uri) && uri.Scheme is "http" or "https")
        {
            e.Handled = true;
            if (TopLevel.GetTopLevel(this)?.Launcher is { } launcher)
                await launcher.LaunchUriAsync(uri);
            return;
        }
        if (header.mouse_mode != 0 && !mods.HasFlag(TerminalModifiers.Shift))
        {
            remoteButton = pointer.Properties.IsRightButtonPressed ? TerminalMouseButton.Right :
                pointer.Properties.IsMiddleButtonPressed ? TerminalMouseButton.Middle : TerminalMouseButton.Left;
            current.Mouse(TerminalMouseAction.Press, remoteButton.Value, row, col, mods);
        }
        else if (RightClickPaste && pointer.Properties.PointerUpdateKind == PointerUpdateKind.RightButtonPressed)
        {
            e.Handled = true;
            await PasteClipboardAsync();
            return;
        }
        else if (pointer.Properties.IsLeftButtonPressed)
        {
            selecting = true;
            current.Select(e.ClickCount switch { 2 => TerminalSelection.Word, >= 3 => TerminalSelection.Line, _ => TerminalSelection.Cell }, row, col, right);
        }
        else
            return;
        e.Pointer.Capture(this);
        e.Handled = true;
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        if (session is not { IsClosed: false } current || Connected?.Invoke() != true)
            return;
        var (row, col, right) = CellAt(e.GetPosition(this));
        if (hover == (row, col))
            return;
        lock (gate) hover = (row, col);
        if (selecting)
            current.Select(TerminalSelection.Extend, row, col, right);
        else if (header.mouse_mode != 0 && !e.KeyModifiers.HasFlag(KeyModifiers.Shift))
            current.Mouse(remoteButton.HasValue ? TerminalMouseAction.Drag : TerminalMouseAction.Motion,
                remoteButton ?? TerminalMouseButton.Left, row, col, Modifiers(e.KeyModifiers));
        InvalidateVisual();
    }

    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        lock (gate) hover = (-1, -1);
        InvalidateVisual();
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        if (selecting && CopyOnSelect && e.InitialPressMouseButton == MouseButton.Left)
            session?.Select(TerminalSelection.Copy);
        if (remoteButton is { } button && session is { IsClosed: false } current)
        {
            var (row, col, _) = CellAt(e.GetPosition(this));
            current.Mouse(TerminalMouseAction.Release, button, row, col, Modifiers(e.KeyModifiers));
        }
        selecting = false;
        remoteButton = null;
        if (e.Pointer.Captured == this)
            e.Pointer.Capture(null);
        base.OnPointerReleased(e);
    }

    protected override void OnPointerCaptureLost(PointerCaptureLostEventArgs e)
    {
        if (remoteButton is { } button && session is { IsClosed: false } current)
            current.Mouse(TerminalMouseAction.Release, button, (ushort)Math.Max(0, hover.Row), (ushort)Math.Max(0, hover.Col), TerminalModifiers.None);
        selecting = false;
        remoteButton = null;
        base.OnPointerCaptureLost(e);
    }

    protected override void OnPointerWheelChanged(PointerWheelEventArgs e)
    {
        if (session is { IsClosed: false } current && Connected?.Invoke() == true)
        {
            wheelRemainder += e.Delta.Y * 3;
            var lines = (int)wheelRemainder;
            wheelRemainder -= lines;
            var (row, col, _) = CellAt(e.GetPosition(this));
            if (lines != 0)
                current.Wheel(lines, row, col, Modifiers(e.KeyModifiers));
            e.Handled = true;
        }
        base.OnPointerWheelChanged(e);
    }

    public void Dispose()
    {
        disposed = true;
        timer.Stop();
        session = null;
        lock (gate) drawing.ReleaseFonts();
    }

    protected override AutomationPeer OnCreateAutomationPeer() => new TerminalAutomationPeer(this);

    private sealed class TerminalAutomationPeer(TerminalCanvas owner) : ControlAutomationPeer(owner)
    {
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Custom;
        protected override bool IsControlElementCore() => true;
        protected override bool IsContentElementCore() => true;
    }

    private sealed class TerminalIme(TerminalCanvas owner) : TextInputMethodClient
    {
        public override Visual TextViewVisual => owner;
        public override bool SupportsPreedit => false;
        public override bool SupportsSurroundingText => false;
        public override string SurroundingText => "";
        public override TextSelection Selection { get => default; set { } }
        public override Rect CursorRectangle => new(InsetX + owner.header.cursor_col * owner.cellWidth,
            InsetY + owner.header.cursor_row * owner.cellHeight, owner.cellWidth, owner.cellHeight);
        public override void SetPreeditText(string? preeditText) { }
        public void CursorMoved() => RaiseCursorRectangleChanged();
    }
}
