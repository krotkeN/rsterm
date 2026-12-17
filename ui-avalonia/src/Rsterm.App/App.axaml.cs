using Avalonia;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Markup.Xaml;
using Rsterm.App.Views;

namespace Rsterm.App;

public sealed partial class RstermApplication : Application
{
    public override void Initialize() => AvaloniaXamlLoader.Load(this);

    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
        {
            var window = new HostsDashboardWindow();
            window.Opened += async (_, _) => await window.LoadVaultAsync();
            desktop.MainWindow = window;
        }
        base.OnFrameworkInitializationCompleted();
    }
}
