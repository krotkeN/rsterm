using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Input;
using Avalonia.Interactivity;

namespace Rsterm.App.Controls;

public sealed partial class SearchInput : UserControl
{
    [GeneratedStyledProperty(DefaultBindingMode = BindingMode.TwoWay)]
    public partial string? Text { get; set; }

    [GeneratedStyledProperty(DefaultValue = "Quick Connect · user@host:port")]
    public partial string Placeholder { get; set; }

    [GeneratedStyledProperty(DefaultValue = "Search saved hosts")]
    public partial string AccessibleLabel { get; set; }

    [GeneratedStyledProperty]
    public partial string? ShortcutLabel { get; set; }

    public event Action? Submitted;
    public event EventHandler<KeyEventArgs>? InputKeyDown;
    public event EventHandler<RoutedEventArgs>? InputChanged;

    static SearchInput()
    {
        TextProperty.Changed.AddClassHandler<SearchInput>((input, _) =>
            input.InputChanged?.Invoke(input, new RoutedEventArgs()));
    }

    public SearchInput()
    {
        InitializeComponent();
        ShortcutLabel = OperatingSystem.IsMacOS() ? "⌘ K" : "Ctrl K";
        SearchBox.KeyDown += (_, args) =>
        {
            InputKeyDown?.Invoke(this, args);
            if (!args.Handled && args.Key == Key.Enter && Submitted is not null)
            {
                Submitted?.Invoke();
                args.Handled = true;
            }
        };
    }

    public void FocusInput() => SearchBox.Focus();
}
