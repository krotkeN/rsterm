using Avalonia;
using Rsterm.App;

namespace Rsterm.Desktop;

internal static class Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        var builder = AppBuilder.Configure<RstermApplication>().UsePlatformDetect();
        if (!OperatingSystem.IsLinux())
            builder.WithInterFont();
        builder.StartWithClassicDesktopLifetime(args);
    }
}
