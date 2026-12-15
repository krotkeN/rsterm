using Avalonia;
using Avalonia.Controls;
using Rsterm.Core;

namespace Rsterm.App.Controls;

public sealed partial class HostCardGrid : Decorator
{
    private readonly FlexPanel panel = new()
    {
        Wrap = FlexWrap.Wrap,
        AlignContent = FlexAlignContent.FlexStart,
    };

    [GeneratedStyledProperty(DefaultValue = 3)]
    public partial int MaximumColumns { get; set; }

    [GeneratedStyledProperty]
    public partial double ColumnSpacing { get; set; }

    [GeneratedStyledProperty]
    public partial double RowSpacing { get; set; }

    static HostCardGrid() => AffectsMeasure<HostCardGrid>(MaximumColumnsProperty, ColumnSpacingProperty, RowSpacingProperty);

    public HostCardGrid()
    {
        Child = panel;
    }

    internal void SetCards(IEnumerable<HostCardModel> hosts)
    {
        panel.Children.Clear();
        foreach (var host in hosts)
            panel.Children.Add(new HostCard(host));
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        panel.ColumnSpacing = ColumnSpacing;
        panel.RowSpacing = RowSpacing;
        if (double.IsFinite(availableSize.Width))
        {
            const double minimumCardWidth = 290;
            var columns = Math.Clamp((int)((availableSize.Width + ColumnSpacing) / (minimumCardWidth + ColumnSpacing)),
                1, MaximumColumns);
            var width = Math.Max(0, (availableSize.Width - (columns - 1) * ColumnSpacing) / columns);
            foreach (var child in panel.Children)
                Flex.SetBasis(child, new FlexBasis(width));
        }
        // FlexPanel breaks a line when its items equal the available width.
        // Give measurement one pixel of slack, then arrange at the real width.
        panel.Measure(double.IsFinite(availableSize.Width)
            ? availableSize.WithWidth(availableSize.Width + 1)
            : availableSize);
        return panel.DesiredSize;
    }
}
