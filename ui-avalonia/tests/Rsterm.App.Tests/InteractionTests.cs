using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Styling;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Rsterm.App.Controls;
using Rsterm.App.Views;
using Rsterm.Core;
using Rsterm.Core.Interop;
using Xunit;

[assembly: AvaloniaTestApplication(typeof(Rsterm.App.Tests.TestApp))]

namespace Rsterm.App.Tests;

public static class TestApp
{
    public static AppBuilder BuildAvaloniaApp() => AppBuilder.Configure<RstermApplication>()
        .UseSkia().UseHeadless(new AvaloniaHeadlessPlatformOptions { UseHeadlessDrawing = false });
}

public class InteractionTests
{
    private static Task Run(Action action) =>
        HeadlessUnitTestSession.GetOrStartForAssembly(typeof(TestApp).Assembly).Dispatch(action, CancellationToken.None);

    private static readonly RawInputModifiers Primary = OperatingSystem.IsMacOS() ? RawInputModifiers.Meta : RawInputModifiers.Control;

    private static void Press(Window window, Key key, RawInputModifiers modifiers = RawInputModifiers.None)
    {
        window.KeyPress(key, modifiers, PhysicalKey.None, null);
        window.KeyRelease(key, modifiers, PhysicalKey.None, null);
        Dispatcher.UIThread.RunJobs();
    }

    private static void Click(Window window, Control target, MouseButton button = MouseButton.Left)
    {
        window.UpdateLayout();
        var point = target.TranslatePoint(new Point(target.Bounds.Width / 2, target.Bounds.Height / 2), window)!.Value;
        window.MouseDown(point, button);
        window.MouseUp(point, button);
        Dispatcher.UIThread.RunJobs();
    }

    [Theory]
    [InlineData("ubuntu:GNOME", true)]
    [InlineData("KDE", false)]
    [InlineData("sway", false)]
    public Task LinuxTitlebarRespectsDesktopAndOverrides(string desktop, bool integrated) => Run(() =>
    {
        var window = new HostsDashboardWindow(new LinuxDesktop(desktop, "Noto Sans", "close:minimize,maximize"));
        window.Show();
        try
        {
            window.Width = 750;
            var settings = new AppSettingsDto();
            var bundle = new SettingsBundleDto(settings, []);
            window.ApplySettingsLive(bundle);
            Dispatcher.UIThread.RunJobs();
            Assert.Equal(integrated ? WindowDecorations.BorderOnly : WindowDecorations.Full, window.WindowDecorations);
            Assert.Equal(integrated ? 44 : 36, window.TitleTabBar.Bounds.Height);
            using (var frame = window.CaptureRenderedFrame())
                Assert.NotNull(frame);
            Assert.False(window.ThemeButton.IsVisible);
            Assert.True(window.LinuxSettings.IsVisible);
            Assert.Equal("Noto Sans", window.FontFamily.Name);
            Assert.Equal(ThemeVariant.Default, Application.Current!.RequestedThemeVariant);
            window.SettingsOverlay.Open(bundle, "Appearance");
            Assert.Contains("selected", window.SettingsOverlay.ThemeSystemBtn.Classes);

            settings.LinuxDecorations = "integrated";
            settings.Theme = "light";
            settings.FollowSystemTheme = false;
            window.ApplySettingsLive(bundle);
            Dispatcher.UIThread.RunJobs();
            Assert.Equal(WindowDecorations.BorderOnly, window.WindowDecorations);
            Assert.Same(window.CloseCaption, Assert.Single(window.LeftCaptionButtons.Children));
            Assert.Equal(2, window.WindowCaptionButtons.Children.Count);
            Assert.Same(window.MaximizeCaption, window.WindowCaptionButtons.Children[1]);
            var tabEnd = window.TitleTabStrip.TranslatePoint(new Point(window.TitleTabStrip.Bounds.Width, 0), window)!.Value;
            var menuStart = window.LinuxSettings.TranslatePoint(default, window)!.Value;
            Assert.True(menuStart.X - tabEnd.X >= 36);
            if (desktop == "ubuntu:GNOME")
            {
                Click(window, window.MaximizeCaption);
                Assert.Equal(WindowState.Maximized, window.WindowState);
                Click(window, window.MaximizeCaption);
                Assert.Equal(WindowState.Normal, window.WindowState);
            }
            Assert.Equal(ThemeVariant.Light, window.ActualThemeVariant);
            using (var frame = window.CaptureRenderedFrame())
                Assert.NotNull(frame);

            settings.LinuxDecorations = "system";
            settings.Theme = "dark";
            settings.LinuxUseDesktopFont = false;
            window.ApplySettingsLive(bundle);
            Dispatcher.UIThread.RunJobs();
            Assert.Equal(WindowDecorations.Full, window.WindowDecorations);
            Assert.False(window.LeftCaptionButtons.IsVisible);
            Assert.False(window.WindowCaptionButtons.IsVisible);
            Assert.False(window.TitleDragArea.IsHitTestVisible);
            Assert.Equal("Inter", window.FontFamily.Name);
            Assert.Equal(ThemeVariant.Dark, window.ActualThemeVariant);
            using (var frame = window.CaptureRenderedFrame())
                Assert.NotNull(frame);

            window.Width = 1080;
            window.SettingsOverlay.IsVisible = true;
            window.SettingsOverlay.Open(bundle, "Appearance");
            Dispatcher.UIThread.RunJobs();
            using (var frame = window.CaptureRenderedFrame())
                Assert.NotNull(frame);
            Assert.True(window.SettingsOverlay.LinuxAppearance.IsVisible);
            Assert.Equal(1, window.SettingsOverlay.LinuxDecorationsCombo.SelectedIndex);
            Assert.False(window.SettingsOverlay.DesktopFontCheck.IsChecked);
        }
        finally { window.Close(); }
    });

    [Fact]
    public async Task LinuxDesktopUsesPlasmaFontBeforeGtkFallback()
    {
        var config = Directory.CreateTempSubdirectory("rsterm-desktop-");
        try
        {
            var gtk = config.CreateSubdirectory("gtk-3.0");
            await File.WriteAllTextAsync(Path.Combine(gtk.FullName, "settings.ini"),
                "[Settings]\ngtk-font-name=Adwaita Sans 11\ngtk-decoration-layout=close:maximize\n");
            await File.WriteAllTextAsync(Path.Combine(config.FullName, "kdeglobals"),
                "[General]\nfont=Noto Sans,10,-1,5,50,0,0,0,0,0\n[Other]\nfont=Other\n");
            var kde = await new LinuxDesktop("KDE").ReadPreferencesAsync(config.FullName);
            Assert.Equal("Noto Sans", kde.Font);
            var fallback = await new LinuxDesktop("XFCE").ReadPreferencesAsync(config.FullName);
            Assert.Equal("Adwaita Sans", fallback.Font);
            Assert.Equal(["close"], fallback.Buttons().Left);
            Assert.Equal(["maximize"], fallback.Buttons().Right);
        }
        finally { config.Delete(recursive: true); }
    }

    [Fact]
    public void LinuxDesktopPreferencesHandlePartialSettings()
    {
        Assert.Equal("Adwaita Sans", LinuxDesktop.FontName("Adwaita Sans 11"));
        Assert.Equal("Noto Sans", LinuxDesktop.FontName("Noto Sans 10.5"));
        Assert.Null(LinuxDesktop.FontName("avares://invalid#Font"));
        Assert.Equal(["close"], new LinuxDesktop("gnome").Buttons().Right);
        var buttons = new LinuxDesktop("GNOME", Layout: "appmenu,maximize:close,maximize").Buttons();
        Assert.Equal(["maximize"], buttons.Left);
        Assert.Equal(["close"], buttons.Right);
        Assert.False(new AppSettingsDto().UsesSystemTheme(false));
        Assert.False(new AppSettingsDto { Theme = "light" }.UsesSystemTheme(true));
    }

    [Fact]
    public Task HostsAndSftpSwitchViewsAndPaletteRestoresFocus() => Run(() =>
    {
        var window = new HostsDashboardWindow();
        window.Show();
        try
        {
            Click(window, window.SftpTab);
            Assert.True(window.SftpSectionPanel.IsEffectivelyVisible);
            Click(window, window.HostsTab);
            Assert.True(window.HostsSectionPanel.IsEffectivelyVisible);
            Assert.False(window.SftpSectionPanel.IsVisible);
            Press(window, Key.F, Primary);
            Assert.True(window.Search.IsKeyboardFocusWithin);
            window.KeyTextInput("staging");
            Press(window, Key.Escape);
            Assert.Equal("", window.Search.Text);
            Press(window, Key.T, Primary);
            Assert.True(window.PaletteOverlay.QueryBox.IsFocused);
            Press(window, Key.Escape);
            Assert.False(window.PaletteOverlay.IsVisible);
            Assert.True(window.Search.IsKeyboardFocusWithin);
        }
        finally { window.Close(); }
    });

    [Fact]
    public Task PaletteNavigatesBeyondFortyAndIgnoresSecondaryClicks() => Run(() =>
    {
        var palette = new CommandPaletteOverlay();
        var window = new Window { Width = 800, Height = 600, Content = palette };
        window.Show();
        try
        {
            var snippets = Enumerable.Range(1, 50).Select(i => new SavedSnippet(i, $"Item {i}", "pwd", [], "")).ToArray();
            PaletteAction? chosen = null;
            palette.Executed += (action, _) => chosen = action;
            palette.Open([], [], snippets);
            Press(window, Key.Up);
            Assert.Equal(50, palette.ResultsList.SelectedIndex);
            var row = palette.ResultsList.GetVisualDescendants().OfType<Border>().First(r => r.Classes.Contains("palette-row"));
            Click(window, row, MouseButton.Right);
            Assert.Null(chosen);
            Press(window, Key.Enter);
            Assert.Equal(50, chosen?.Snippet?.Id);
            Press(window, Key.Tab);
            Assert.Equal("Item 50", palette.QueryBox.Text);
            Assert.Single(palette.ResultsList.Items);
            chosen = null;
            Click(window, palette.ResultsList.ContainerFromIndex(0)!);
            Assert.Equal(50, chosen?.Snippet?.Id);
        }
        finally { window.Close(); }
    });

    [Fact]
    public Task SessionGesturesRespectFocusAndCloseOnlyTheIntendedTarget() => Run(() =>
    {
        var path = Path.Combine(Path.GetTempPath(), $"rsterm-ui-{Guid.NewGuid():N}.sqlite3");
        var window = new HostsDashboardWindow();
        window.Show();
        try
        {
            using var vault = VaultClient.Open(path);
            TerminalPaneView Pane(string name) =>
                new(window, new TerminalTarget("local", name, IsLocal: true), vault.OpenLocalShell(), 14);
            TerminalWorkspace Add(string name)
            {
                var tab = new TerminalWorkspace(Pane(name), [], []);
                window.AddSession(tab);
                Dispatcher.UIThread.RunJobs();
                return tab;
            }

            var first = Add("First");
            var second = Add("Second");
            var third = Add("Third");
            var fourth = Add("Fourth");
            Press(window, Key.Tab, RawInputModifiers.Control);
            Assert.Same(first, window.TerminalHost.Content);
            Press(window, Key.Tab, RawInputModifiers.Control | RawInputModifiers.Shift);
            Assert.Same(fourth, window.TerminalHost.Content);
            Press(window, Key.D2, Primary);
            Assert.Same(second, window.TerminalHost.Content);
            var canvas = Assert.IsType<TerminalCanvas>(window.FocusManager!.GetFocusedElement());
            TerminalInput? input = null;
            canvas.Input = value => input = value;
            Press(window, Key.C, RawInputModifiers.Control);
            Assert.Equal(new TerminalInput(InputKind.Key, "c", TerminalModifiers.Control), input);
            input = null;
            Press(window, Key.K, Primary);
            Assert.Null(input);
            Assert.True(window.PaletteOverlay.QueryBox.IsFocused);
            Press(window, Key.W, Primary);
            Assert.Equal(4, window.SessionTabs.Children.Count);
            Press(window, Key.Escape);
            Assert.IsType<TerminalCanvas>(window.FocusManager!.GetFocusedElement());

            window.RequestedThemeVariant = ThemeVariant.Light;
            window.Width = 750;
            Dispatcher.UIThread.RunJobs();
            Assert.Equal("Dark", window.ThemeButton.Content);
            Assert.False(second.SidePanel.IsVisible);
            var settings = new AppSettingsDto
            {
                UiFontSize = 13, HostNavigationMode = "hosts_tab_only", CtrlDBehavior = "send_shell_eof",
                TerminalFontFamily = "Consolas", Theme = "light",
            };
            window.ApplySettingsLive(new SettingsBundleDto(settings, []));
            Assert.Equal(13, window.FontSize);
            Assert.False(second.SideMode.IsVisible);
            Press(window, Key.D, RawInputModifiers.Control);
            Assert.Equal(new TerminalInput(InputKind.Key, "d", TerminalModifiers.Control), input);
            Press(window, Key.B, RawInputModifiers.Control);
            Assert.Equal(new TerminalInput(InputKind.Key, "b", TerminalModifiers.Control), input);
            Assert.False(second.SidePanel.IsVisible);
            Press(window, Key.B, OperatingSystem.IsMacOS() ? Primary : Primary | RawInputModifiers.Alt);
            Assert.True(second.SidePanel.IsVisible);
            Press(window, Key.F, Primary | RawInputModifiers.Shift);
            Assert.True(second.TerminalSearch.IsKeyboardFocusWithin);
            Press(window, Key.Escape);
            Assert.IsType<TerminalCanvas>(window.FocusManager.GetFocusedElement());
            window.Width = 1440;
            Dispatcher.UIThread.RunJobs();

            Click(window, window.SessionTabs.Children[0], MouseButton.Middle);
            Assert.Same(second, window.TerminalHost.Content);
            Assert.Equal(3, window.SessionTabs.Children.Count);
            Click(window, window.SessionTabs.Children[0], MouseButton.Middle);
            Assert.Same(third, window.TerminalHost.Content);
            third.AddPane(Pane("Split"), SplitAxis.Horizontal);
            var splitCanvas = window.FocusManager.GetFocusedElement();
            Press(window, Key.PageUp, RawInputModifiers.Alt);
            Assert.NotSame(splitCanvas, window.FocusManager.GetFocusedElement());
            Press(window, Key.W, Primary);
            Assert.Same(third, window.TerminalHost.Content);
            Assert.Single(third.GetVisualDescendants().OfType<TerminalCanvas>());
            Press(window, Key.W, Primary);
            Assert.Same(fourth, window.TerminalHost.Content);
            Press(window, Key.W, Primary);
            Assert.True(window.HostsSectionPanel.IsEffectivelyVisible);
        }
        finally
        {
            window.Close();
            File.Delete(path);
        }
    });

    [Fact]
    public async Task EditOnSaveContinuesWhileAnotherPaneHasFocus()
    {
        var directory = new DirectoryInfo(AppContext.BaseDirectory);
        while (directory != null && !File.Exists(Path.Combine(directory.FullName, "Rsterm.slnx")))
            directory = directory.Parent;
        Assert.NotNull(directory);
        var fixture = Path.Combine(directory.FullName, "tests", "Rsterm.Core.Tests", "Fixtures", "loopback_sftp.py");
        var root = Directory.CreateTempSubdirectory("rsterm-dock-");
        var skipEditor = Environment.GetEnvironmentVariable("RSTERM_SKIP_EDITOR_LAUNCH");
        using var server = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo
        {
            FileName = OperatingSystem.IsWindows() ? "python" : "python3",
            ArgumentList = { fixture, root.FullName },
            UseShellExecute = false,
            CreateNoWindow = true,
        })!;
        try
        {
            Environment.SetEnvironmentVariable("RSTERM_SKIP_EDITOR_LAUNCH", "1");
            var portFile = Path.Combine(root.FullName, "port.txt");
            await UntilAsync(() => server.HasExited || (File.Exists(portFile) && new FileInfo(portFile).Length > 0));
            Assert.False(server.HasExited, "The loopback fixture failed to start. Check the Python Paramiko installation.");
            using var vault = VaultClient.Open(Path.Combine(root.FullName, "test.sqlite3"));
            var destination = $"ops@127.0.0.1:{File.ReadAllText(portFile).Trim()}";
            using var ssh = vault.ConnectAdhoc(destination);
            await UntilAsync(() => ssh.PollEvents().Any(ev => ev.Kind == "hostKeyPrompt"));
            Assert.True(ssh.RespondHostKey(true));

            await HeadlessUnitTestSession.GetOrStartForAssembly(typeof(TestApp).Assembly).Dispatch<bool>(async () =>
            {
                var window = new HostsDashboardWindow();
                window.Show();
                try
                {
                    var remote = new TerminalPaneView(window, new TerminalTarget(destination, "SSH"), ssh, 14);
                    var tab = new TerminalWorkspace(remote, [], []);
                    window.AddSession(tab);
                    await UntilAsync(() => tab.ActiveSftp != null && tab.DockedSftpRows.Children.Count >= 2);
                    window.Width = 1440;
                    window.Height = 900;
                    foreach (var theme in new[] { ThemeVariant.Dark, ThemeVariant.Light })
                    {
                        window.RequestedThemeVariant = theme;
                        Dispatcher.UIThread.RunJobs();
                        using var frame = window.CaptureRenderedFrame();
                        Assert.NotNull(frame);
                        Assert.True(frame.PixelSize.Width > 0);
                        Assert.True(tab.SftpPanel.IsVisible);
                    }
                    var client = Assert.IsType<SftpClient>(tab.ActiveSftp);
                    var strip = Assert.IsType<SftpTransferStrip>(tab.TransferHost.Content);
                    var edit = await Task.Run(() => client.EditLocally("/configs/app.conf"));
                    File.WriteAllText(edit.LocalPath, "background save");
                    tab.AddPane(new TerminalPaneView(window, new TerminalTarget("local", "Local", IsLocal: true),
                        vault.OpenLocalShell(), 14), SplitAxis.Horizontal);
                    Assert.Null(tab.ActiveSftp);
                    Assert.False(client.IsClosed);
                    var config = Path.Combine(root.FullName, "remote_root", "configs", "app.conf");
                    await UntilAsync(() => File.ReadAllText(config) == "background save");
                    tab.CyclePane(-1);
                    Assert.Same(client, tab.ActiveSftp);
                    Assert.Same(strip, tab.TransferHost.Content);
                    await UntilAsync(() => strip.GetVisualDescendants().OfType<TextBlock>().Any(t => t.Text == "Uploaded"));
                    Assert.True(strip.EditsContainer.IsVisible);
                    return true;
                }
                finally { window.Close(); }
            }, CancellationToken.None);
        }
        finally
        {
            Environment.SetEnvironmentVariable("RSTERM_SKIP_EDITOR_LAUNCH", skipEditor);
            if (!server.HasExited) server.Kill(entireProcessTree: true);
            await server.WaitForExitAsync();
            root.Delete(recursive: true);
        }
    }

    private static async Task UntilAsync(Func<bool> condition)
    {
        var deadline = DateTime.UtcNow.AddSeconds(12);
        while (!condition())
        {
            Assert.True(DateTime.UtcNow < deadline, "Timed out waiting for the loopback SSH or SFTP operation.");
            await Task.Delay(30);
        }
    }

    [Theory]
    [InlineData("ssh -A sam@prod:22", "sam@prod:22", true)]
    [InlineData("ssh -a sam@host", "sam@host", false)]
    [InlineData("ssh sam@host", "sam@host", false)]
    [InlineData("sam@[::1]:22", "sam@[::1]:22", false)]
    [InlineData("host.example", null, false)]
    [InlineData("host:22", null, false)]
    public void PaletteAndHostSearchRecognizeTheSameDestinations(string input, string? expected, bool forward)
    {
        Assert.Equal(expected is not null, CommandPaletteOverlay.TryDestination(input, out var address, out var agent));
        Assert.Equal(expected ?? "", address);
        Assert.Equal(forward, agent);
    }
}
