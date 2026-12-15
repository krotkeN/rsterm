using System.Collections.Concurrent;
using System.Globalization;
using System.Xml.Linq;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Platform;

namespace Rsterm.App.Controls;

public sealed partial class SvgIcon : Control
{
    private static readonly ConcurrentDictionary<string, Outline> Icons = new(StringComparer.Ordinal);

    [GeneratedStyledProperty] public partial string? Icon { get; set; }
    [GeneratedStyledProperty] public partial IBrush? Stroke { get; set; }

    static SvgIcon()
    {
        AffectsMeasure<SvgIcon>(IconProperty);
        AffectsRender<SvgIcon>(IconProperty, StrokeProperty);
    }

    private Outline? Asset => Icon is { Length: > 0 } name ? Icons.GetOrAdd(name, Load) : null;

    protected override Size MeasureOverride(Size availableSize) => Asset?.Size ?? default;

    public override void Render(DrawingContext context)
    {
        if (Asset is not { } asset || Stroke is not { } brush)
            return;
        using var translation = context.PushTransform(Matrix.CreateTranslation(
            (Bounds.Width - asset.Size.Width) / 2, (Bounds.Height - asset.Size.Height) / 2));
        foreach (var path in asset.Paths)
            context.DrawGeometry(null, new Pen(brush, path.Width, lineCap: path.Cap, lineJoin: path.Join), path.Geometry);
    }

    // The exported Figma glyphs are stroke-only SVGs. Load their original paths at
    // intrinsic size and let the current theme supply the stroke brush.
    private static Outline Load(string name)
    {
        using var stream = AssetLoader.Open(new Uri($"avares://Rsterm.App/Assets/Icons/{name}.svg"));
        var svg = XDocument.Load(stream).Root ?? throw new InvalidDataException("Invalid SVG icon.");
        var size = new Size(Number(svg, "width"), Number(svg, "height"));
        var paths = svg.Descendants(svg.Name.Namespace + "path").Select(path => new OutlinePath(
            StreamGeometry.Parse((string?)path.Attribute("d") ?? ""),
            Number(path, "stroke-width"),
            (string?)path.Attribute("stroke-linecap") == "round" ? PenLineCap.Round : PenLineCap.Flat,
            (string?)path.Attribute("stroke-linejoin") == "round" ? PenLineJoin.Round : PenLineJoin.Miter
        )).ToArray();
        return new Outline(size, paths);
    }

    private static double Number(XElement element, string name) =>
        double.Parse((string?)element.Attribute(name) ?? "1", CultureInfo.InvariantCulture);

    private sealed record Outline(Size Size, OutlinePath[] Paths);
    private sealed record OutlinePath(StreamGeometry Geometry, double Width, PenLineCap Cap, PenLineJoin Join);
}
