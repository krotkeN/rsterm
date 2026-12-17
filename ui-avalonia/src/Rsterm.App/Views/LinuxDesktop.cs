using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;

namespace Rsterm.App.Views;

// Read the session's preferences once. No GTK or Qt runtime is required.
internal sealed record LinuxDesktop(string Name, string? Font = null, string? Layout = null,
    string DoubleClick = "toggle-maximize")
{
    internal static LinuxDesktop? Current()
    {
        if (!OperatingSystem.IsLinux()) return null;
        return new LinuxDesktop(Environment.GetEnvironmentVariable("XDG_CURRENT_DESKTOP")
            ?? Environment.GetEnvironmentVariable("XDG_SESSION_DESKTOP")
            ?? Environment.GetEnvironmentVariable("DESKTOP_SESSION") ?? "");
    }

    private bool Is(string desktop) => Name.Split(':').Contains(desktop, StringComparer.OrdinalIgnoreCase);
    private bool Gnome => Is("GNOME") || Is("GNOME-Classic");
    internal bool Integrated(string mode) => mode == "integrated" || (mode == "automatic" && Gnome);

    internal (string[] Left, string[] Right) Buttons()
    {
        var fallback = Gnome ? ":close" : ":minimize,maximize,close";
        var sides = (Layout?.Count(c => c == ':') == 1 ? Layout : fallback).Split(':');
        var seen = new HashSet<string>();
        string[] Parse(string side) => side.Split(',', StringSplitOptions.TrimEntries)
            .Where(s => s is "close" or "minimize" or "maximize").Where(seen.Add).ToArray();
        return (Parse(sides[0]), Parse(sides[1]));
    }

    internal Task<LinuxDesktop> ReadPreferencesAsync() =>
        ReadPreferencesAsync(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData));

    internal async Task<LinuxDesktop> ReadPreferencesAsync(string config)
    {
        var gtk = ReadGroup(Path.Combine(config, "gtk-3.0", "settings.ini"), "Settings");
        var font = gtk.GetValueOrDefault("gtk-font-name");
        var layout = gtk.GetValueOrDefault("gtk-decoration-layout");
        var action = gtk.GetValueOrDefault("gtk-titlebar-double-click");
        if (Gnome)
        {
            var values = await Task.WhenAll(
                ReadGSettingsAsync("org.gnome.desktop.interface", "font-name"),
                ReadGSettingsAsync("org.gnome.desktop.wm.preferences", "button-layout"),
                ReadGSettingsAsync("org.gnome.desktop.wm.preferences", "action-double-click-titlebar"));
            font = values[0] ?? font;
            layout = values[1] ?? layout;
            action = values[2] ?? action;
        }
        else if (Is("KDE") || Is("plasma"))
        {
            var general = ReadGroup(Path.Combine(config, "kdeglobals"), "General");
            font = general.GetValueOrDefault("font")?.Split(',')[0] ?? font;
        }
        return this with { Font = FontName(font), Layout = layout, DoubleClick = action ?? DoubleClick };
    }

    internal static string? FontName(string? setting)
    {
        if (string.IsNullOrWhiteSpace(setting)) return null;
        var name = setting.Trim();
        var last = name.LastIndexOf(' ');
        if (last > 0 && double.TryParse(name.AsSpan(last + 1), NumberStyles.Float, CultureInfo.InvariantCulture, out _))
            name = name[..last].TrimEnd();
        // FontFamily also accepts resource URIs. Only use a local family name here.
        return name.Length is > 0 and <= 128 && name.IndexOfAny(['#', ':', '/', '\\', ',']) < 0 ? name : null;
    }

    private static Dictionary<string, string> ReadGroup(string path, string group)
    {
        var entries = new Dictionary<string, string>();
        if (!Path.IsPathFullyQualified(path)) return entries;
        try
        {
            var inGroup = false;
            foreach (var raw in File.ReadLines(path))
            {
                var line = raw.Trim();
                if (line.StartsWith('['))
                {
                    inGroup = line == $"[{group}]";
                    continue;
                }
                var separator = line.IndexOf('=');
                if (inGroup && separator > 0) entries[line[..separator].Trim()] = line[(separator + 1)..].Trim();
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        return entries;
    }

    private static async Task<string?> ReadGSettingsAsync(string schema, string key)
    {
        // GNOME may be running without the CLI or without a session bus.
        const string executable = "/usr/bin/gsettings";
        if (!File.Exists(executable)) return null;
        try
        {
            using var process = Process.Start(new ProcessStartInfo(executable)
            {
                ArgumentList = { "get", schema, key },
                RedirectStandardOutput = true,
                UseShellExecute = false,
            });
            if (process is null) return null;
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(1));
            try
            {
                var output = await process.StandardOutput.ReadToEndAsync(timeout.Token);
                await process.WaitForExitAsync(timeout.Token);
                return process.ExitCode == 0 ? output.Trim().Trim('\'', '"') : null;
            }
            catch (OperationCanceledException)
            {
                if (!process.HasExited) process.Kill();
                return null;
            }
        }
        catch (Exception ex) when (ex is IOException or Win32Exception or InvalidOperationException)
        {
            return null;
        }
    }
}
