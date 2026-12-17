using System.Text;
using Avalonia;
using Avalonia.Media;
using Avalonia.Platform;
using Avalonia.Rendering.SceneGraph;
using Avalonia.Skia;
using SkiaSharp;
using Rsterm.Core.Interop;

namespace Rsterm.App.Controls;

public sealed partial class TerminalCanvas
{
    static TerminalCanvas()
    {
        AffectsRender<TerminalCanvas>(CanvasBrushProperty, TextBrushProperty, CursorBrushProperty,
            SelectionBrushProperty, MatchBrushProperty, ActiveMatchBrushProperty);
    }

    public override void Render(DrawingContext context)
    {
        base.Render(context);
        var area = new Rect(Bounds.Size);
        if (CanvasBrush is { } background)
            context.FillRectangle(background, area);
        lock (gate)
        {
            drawing.Update(area, ColorOf(CanvasBrush), ColorOf(TextBrush), ColorOf(CursorBrush),
                ColorOf(SelectionBrush), ColorOf(MatchBrush), ColorOf(ActiveMatchBrush));
        }
        context.Custom(drawing);
    }

    private static SKColor ColorOf(IBrush? brush)
    {
        var color = (brush as ISolidColorBrush)?.Color ?? Colors.Transparent;
        return new SKColor(color.R, color.G, color.B, color.A);
    }

    private string terminalFamily = "JetBrains Mono";
    private float advanceRatio = 0.6f;

    internal void SetTerminalFont(string family)
    {
        family = family.Trim();
        if (string.Equals(family, terminalFamily, StringComparison.OrdinalIgnoreCase)) return;
        lock (gate)
        {
            terminalFamily = family;
            advanceRatio = drawing.ChangeFamily(family);
        }
        UpdateMetrics();
    }

    private float Snap(float value) => MathF.Round(value * scale) / scale;

    private sealed class TerminalDrawing(TerminalCanvas owner) : ICustomDrawOperation
    {
        private readonly SKPaint paint = new() { IsAntialias = true };
        private readonly Dictionary<(uint Codepoint, int Style), SKTextBlob?> glyphs = new(512);
        private readonly RstermCellQuad[]?[] graphics = new RstermCellQuad[160][];
        private static readonly Lazy<SKTypeface> NormalFace = new(() => LoadFace("JetBrainsMono.ttf"));
        private static readonly Lazy<SKTypeface> ItalicFace = new(() => LoadFace("JetBrainsMono-Italic.ttf"));
        private SKTypeface? normal;
        private SKTypeface? italic;

        public float ChangeFamily(string family)
        {
            ReleaseFonts();
            normal?.Dispose();
            italic?.Dispose();
            normal = italic = null;
            if (family.Length == 0 || family.Equals("JetBrains Mono", StringComparison.OrdinalIgnoreCase))
                return 0.6f;
            normal = SKFontManager.Default.MatchFamily(family);
            if (normal is null || !normal.IsFixedPitch)
            {
                normal?.Dispose();
                normal = null;
                return 0.6f;
            }
            italic = SKFontManager.Default.MatchFamily(family, SKFontStyle.Italic);
            using var measure = new SKFont(normal, 100);
            return measure.MeasureText("M") / 100;
        }

        private SKFont[]? fonts;
        private float cachedSize;
        private float cachedHeight;
        private float baseline;
        private (ushort Width, ushort Height) geometrySize;
        private SKColor background;
        private SKColor foreground;
        private SKColor cursor;
        private SKColor selection;
        private SKColor match;
        private SKColor activeMatch;
        public Rect Bounds { get; private set; }

        private static SKTypeface LoadFace(string name)
        {
            using var stream = AssetLoader.Open(new Uri($"avares://Rsterm.App/Assets/Fonts/{name}"));
            return SKTypeface.FromStream(stream) ?? SKTypeface.Default;
        }

        public void Update(Rect bounds, SKColor bg, SKColor fg, SKColor caret, SKColor selected, SKColor found, SKColor active)
        {
            Bounds = bounds;
            background = bg;
            foreground = fg;
            cursor = caret;
            selection = selected;
            match = found;
            activeMatch = active;
        }

        public bool HitTest(Point point) => Bounds.Contains(point);

        // The operation points to the pane's latest frame. Force a new draw when Avalonia
        // records it, even when the operation instance and the bounds are unchanged.
        public bool Equals(ICustomDrawOperation? other) => false;
        public void Dispose() { }

        public void Render(ImmediateDrawingContext context)
        {
            var feature = context.TryGetFeature<ISkiaSharpApiLeaseFeature>();
            if (feature is null)
                return;
            // Both the GPU and CPU Skia backends expose the same API lease.
            using var lease = feature.Lease();
            lock (owner.gate)
            {
                if (!owner.disposed && owner.header.cols != 0)
                    PaintGrid(lease.SkCanvas);
            }
        }

        private void PrepareFonts()
        {
            if (fonts is not null && cachedSize == owner.fontSize)
            {
                if (cachedHeight != owner.cellHeight)
                    UpdateBaseline();
                return;
            }
            ReleaseFonts();
            cachedSize = owner.fontSize;
            fonts =
            [
                new SKFont(normal ?? NormalFace.Value, cachedSize),
                new SKFont(normal ?? NormalFace.Value, cachedSize) { Embolden = true },
                new SKFont(italic ?? normal ?? ItalicFace.Value, cachedSize),
                new SKFont(italic ?? normal ?? ItalicFace.Value, cachedSize) { Embolden = true },
            ];
            UpdateBaseline();
        }

        private void UpdateBaseline()
        {
            cachedHeight = owner.cellHeight;
            var metrics = fonts![0].Metrics;
            baseline = MathF.Max(0, (cachedHeight - metrics.Descent - metrics.Ascent) * 0.5f);
        }

        public void ReleaseFonts()
        {
            foreach (var glyph in glyphs.Values)
                glyph?.Dispose();
            glyphs.Clear();
            if (fonts is { } set)
                foreach (var font in set)
                    font.Dispose();
            fonts = null;
            if (owner.disposed)
            {
                normal?.Dispose();
                italic?.Dispose();
                paint.Dispose();
            }
        }

        private SKTextBlob? Glyph(uint scalar, int style)
        {
            if (glyphs.TryGetValue((scalar, style), out var cached))
                return cached;
            if (!Rune.TryCreate((int)scalar, out var rune))
                rune = Rune.ReplacementChar;
            Span<char> characters = stackalloc char[2];
            var count = rune.EncodeToUtf16(characters);
            var font = fonts![style];
            SKTextBlob? blob;
            if (font.GetGlyph(rune.Value) == 0)
            {
                using var fallback = SKFontManager.Default.MatchCharacter(rune.Value);
                using var fallbackFont = new SKFont(fallback ?? font.Typeface, cachedSize) { Embolden = (style & 1) != 0 };
                blob = SKTextBlob.Create(characters[..count], fallbackFont);
            }
            else
                blob = SKTextBlob.Create(characters[..count], font);
            if (glyphs.Count >= 4096)
            {
                foreach (var old in glyphs.Values)
                    old?.Dispose();
                glyphs.Clear();
            }
            glyphs[(scalar, style)] = blob;
            return blob;
        }

        private void PaintGrid(SKCanvas canvas)
        {
            PrepareFonts();
            var cols = owner.header.cols;
            var rows = owner.header.rows;
            var width = owner.cellWidth;
            var height = owner.cellHeight;
            var pixels = ((ushort)MathF.Round(width * owner.scale), (ushort)MathF.Round(height * owner.scale));
            if (geometrySize != pixels)
            {
                geometrySize = pixels;
                Array.Clear(graphics);
            }
            var line = 1 / owner.scale;
            var cells = owner.cells;
            var hover = owner.hover;
            int linkStart = -1, linkEnd = -1;
            if (hover.Row >= 0 && hover.Row < rows && hover.Col >= 0 && hover.Col < cols &&
                ((CellFlags)cells[hover.Row * cols + hover.Col].flags).HasFlag(CellFlags.Link))
            {
                linkStart = linkEnd = hover.Col;
                var start = hover.Row * cols;
                while (linkStart > 0 && ((CellFlags)cells[start + linkStart - 1].flags).HasFlag(CellFlags.Link))
                    linkStart--;
                while (linkEnd + 1 < cols && ((CellFlags)cells[start + linkEnd + 1].flags).HasFlag(CellFlags.Link))
                    linkEnd++;
            }
            for (var row = 0; row < rows; row++)
            {
                var start = row * cols;
                var y = owner.Snap(InsetY + row * height);
                for (var col = 0; col < cols;)
                {
                    var bg = Background(cells[start + col]);
                    var end = col + 1;
                    while (end < cols && Background(cells[start + end]) == bg)
                        end++;
                    if (bg != background)
                        Rect(canvas, owner.Snap(InsetX + col * width), y, (end - col) * width, height, bg);
                    col = end;
                }
                for (var col = 0; col < cols; col++)
                {
                    var cell = cells[start + col];
                    var flags = (CellFlags)cell.flags;
                    if ((flags & (CellFlags.Spacer | CellFlags.Hidden)) != 0)
                        continue;
                    var x = owner.Snap(InsetX + col * width);
                    var span = flags.HasFlag(CellFlags.Wide) && col + 1 < cols ? width * 2 : width;
                    var fg = EffectiveForeground(cell);
                    DrawCell(canvas, cell, x, y, fg);
                    if (flags.HasFlag(CellFlags.Strike))
                        Rect(canvas, x, owner.Snap(y + height * 0.5f), span, line, fg);
                    if (flags.HasFlag(CellFlags.Underline) || (row == hover.Row && col >= linkStart && col <= linkEnd && linkStart >= 0))
                        Rect(canvas, x, owner.Snap(y + height - line * 2), span, line, fg);
                }
            }
            var header = owner.header;
            if (header.cursor_visible == 0 || header.cursor_col >= cols || header.cursor_row >= rows)
                return;
            var cx = owner.Snap(InsetX + header.cursor_col * width);
            var cy = owner.Snap(InsetY + header.cursor_row * height);
            if (!owner.focused || header.cursor_shape == 3)
            {
                Rect(canvas, cx, cy, width, line, cursor);
                Rect(canvas, cx, cy + height - line, width, line, cursor);
                Rect(canvas, cx, cy, line, height, cursor);
                Rect(canvas, cx + width - line, cy, line, height, cursor);
            }
            else if (header.cursor_shape == 1)
                Rect(canvas, cx, cy, line * 2, height, cursor);
            else if (header.cursor_shape == 2)
                Rect(canvas, cx, cy + height - line * 2, width, line * 2, cursor);
            else
            {
                Rect(canvas, cx, cy, width, height, cursor);
                DrawCell(canvas, cells[header.cursor_row * cols + header.cursor_col], cx, cy, background);
            }
        }

        private void DrawCell(SKCanvas canvas, RstermCell cell, float x, float y, SKColor color)
        {
            if (cell.codepoint is 0 or 32)
                return;
            if (DrawGraphic(canvas, cell.codepoint, x, y, color))
                return;
            var style = cell.flags & 3;
            if (Glyph(cell.codepoint, style) is { } blob)
            {
                paint.Color = color;
                paint.IsAntialias = true;
                canvas.DrawText(blob, x, owner.Snap(y + baseline), paint);
            }
        }

        private bool DrawGraphic(SKCanvas canvas, uint scalar, float x, float y, SKColor color)
        {
            if (scalar is < 0x2500 or > 0x259F)
                return false;
            var quads = graphics[scalar - 0x2500] ??= SessionClient.CellGeometry(scalar, geometrySize.Width, geometrySize.Height);
            var scale = owner.scale;
            foreach (var quad in quads)
                Rect(canvas, x + quad.x / scale, y + quad.y / scale, quad.width / scale, quad.height / scale,
                    quad.alpha == 1 ? color : color.WithAlpha((byte)MathF.Round(color.Alpha * quad.alpha)));
            return true;
        }

        private void Rect(SKCanvas canvas, float x, float y, float width, float height, SKColor color)
        {
            paint.IsAntialias = false;
            paint.Color = color;
            canvas.DrawRect(x, y, width, height, paint);
        }

        private SKColor Background(RstermCell cell)
        {
            var flags = (CellFlags)cell.flags;
            var color = flags.HasFlag(CellFlags.Inverse) ? Rgba(cell.fg_rgba, foreground) : Rgba(cell.bg_rgba, background);
            if (flags.HasFlag(CellFlags.Selected))
                return Overlay(color, selection);
            if (flags.HasFlag(CellFlags.ActiveMatch))
                return Overlay(color, activeMatch);
            return flags.HasFlag(CellFlags.Match) ? Overlay(color, match) : color;
        }

        private SKColor EffectiveForeground(RstermCell cell)
        {
            var flags = (CellFlags)cell.flags;
            var color = flags.HasFlag(CellFlags.Inverse) ? Rgba(cell.bg_rgba, background) : Rgba(cell.fg_rgba, foreground);
            return flags.HasFlag(CellFlags.Dim) ? Overlay(Background(cell), color.WithAlpha(158)) : color;
        }

        private static SKColor Rgba(uint value, SKColor fallback) => value == 0 ? fallback :
            new SKColor((byte)(value >> 24), (byte)(value >> 16), (byte)(value >> 8), (byte)value);

        private static SKColor Overlay(SKColor bg, SKColor over)
        {
            var a = over.Alpha;
            return new SKColor(
                (byte)((bg.Red * (255 - a) + over.Red * a) / 255),
                (byte)((bg.Green * (255 - a) + over.Green * a) / 255),
                (byte)((bg.Blue * (255 - a) + over.Blue * a) / 255));
        }
    }
}
