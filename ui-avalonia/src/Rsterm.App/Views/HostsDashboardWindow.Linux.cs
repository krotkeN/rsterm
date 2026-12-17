using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Chrome;
using Avalonia.Input;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Rsterm.Core;

namespace Rsterm.App.Views;

public sealed partial class HostsDashboardWindow
{
    private void ApplyLinuxAppearance(LinuxDesktop desktop, AppSettingsDto settings)
    {
        if (Application.Current is { } app)
        {
            if (settings.LinuxUseDesktopFont)
                app.Resources["Font.UI"] = desktop.Font is { } family ? new FontFamily(family) : FontFamily.Default;
            else
                app.Resources.Remove("Font.UI"); // Restore the bundled family in the merged dictionary.
        }

        Classes.Set("linux", true);
        ThemeButton.IsVisible = false;
        LinuxSettings.IsVisible = true;

        var integrated = desktop.Integrated(settings.LinuxDecorations);
        const int stripHeight = 36; // WorkspaceMain / TitleTabBar
        var gap = (double)this.FindResource("Spacing/sm")!;
        var height = integrated ? stripHeight + gap : stripHeight;
        RootChromeGrid.RowDefinitions[0].Height = new GridLength(height);
        TitleTabBar[!Border.BackgroundProperty] = new DynamicResourceExtension("backgrounds/sidebar.Brush");
        TitleTabBar[!Border.BorderBrushProperty] = new DynamicResourceExtension("borders/subtle.Brush");
        TitleTabBar.BorderThickness = new Thickness(0, 0, 0, 1);
        // Keep a drag target even when the session tab viewport is full.
        TitleTabStrip.Margin = new Thickness(gap, 0, integrated ? stripHeight : gap, 0);
        TitleDragArea.IsHitTestVisible = integrated;
        // Handle clicks here so X11's non-client hit test cannot consume the double-click.
        WindowDecorationProperties.SetElementRole(TitleDragArea, WindowDecorationsElementRole.User);
        WindowDrawnDecorations.SetTitleBarDecorations(this, integrated ? TitleBarDecorations.None : TitleBarDecorations.All);
        // BorderOnly retains the resize grips without opting into experimental X11 extended chrome.
        WindowDecorations = integrated ? WindowDecorations.BorderOnly : WindowDecorations.Full;

        var (left, right) = desktop.Buttons();
        LeftCaptionButtons.Children.Clear();
        WindowCaptionButtons.Children.Clear();
        LeftCaptionButtons.Margin = new Thickness(gap, 0, 0, 0);
        WindowCaptionButtons.Margin = new Thickness(gap, 0, 0, 0);
        WindowCaptionButtons.Spacing = gap;
        PlaceButtons(LeftCaptionButtons, left);
        PlaceButtons(WindowCaptionButtons, right);

        void PlaceButtons(StackPanel panel, string[] buttons)
        {
            panel.IsVisible = integrated && buttons.Length > 0;
            if (!panel.IsVisible) return;
            foreach (var button in buttons)
                panel.Children.Add(button switch
                {
                    "minimize" => MinimizeCaption,
                    "maximize" => MaximizeCaption,
                    _ => CloseCaption,
                });
        }
    }
}
