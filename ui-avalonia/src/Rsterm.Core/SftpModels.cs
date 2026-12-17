using System.Text.Json.Serialization;

namespace Rsterm.Core;

public sealed record SftpEntryDto(
    string Name,
    string Path,
    string Kind,
    string? SymlinkTarget,
    ulong? Size,
    uint? Permissions,
    string? PermissionsText,
    uint? Modified,
    bool Hidden)
{
    public bool IsDirectory => Kind == "directory";
}

public sealed record SftpListingDto(string Path, SftpEntryDto[] Entries);

public sealed record StartedTransferDto(ulong Id, string Name, string Direction);

public sealed record StartedEditDto(
    ulong EditId,
    string DisplayName,
    string RemotePath,
    string LocalPath,
    string Status);

public sealed record SftpEventDto(
    string Kind,
    ulong Id,
    ulong EditId,
    string? Name,
    string? Direction,
    string? Status,
    ulong Bytes,
    ulong? Total,
    double BytesPerSecond,
    string? Error,
    string? Path,
    string? DisplayName,
    string? RemotePath,
    string? LocalPath,
    string? Message,
    string? Trace,
    string? Endpoint,
    string? Fingerprint,
    string? Algorithm,
    string? Prompt,
    string? Reason);

public sealed record StartForwardRequest(
    string Name,
    string Kind,
    string BindIp,
    ushort BindPort,
    string? DestinationHost = null,
    ushort? DestinationPort = null);

public sealed record ActiveForwardDto(
    ulong Id,
    string Name,
    string Kind,
    string BindIp,
    ushort BindPort,
    string? BoundAddress,
    string? DestinationHost,
    ushort? DestinationPort,
    string State,
    string? Error);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(SftpListingDto))]
[JsonSerializable(typeof(StartedTransferDto[]))]
[JsonSerializable(typeof(StartedEditDto))]
[JsonSerializable(typeof(SftpEventDto[]))]
[JsonSerializable(typeof(string[]))]
[JsonSerializable(typeof(StartForwardRequest))]
[JsonSerializable(typeof(ActiveForwardDto))]
[JsonSerializable(typeof(ActiveForwardDto[]))]
internal partial class SftpJsonContext : JsonSerializerContext;

public enum SftpSortColumn { Name, Size, Permissions, Modified }

public sealed record BreadcrumbSegment(string Label, string? Path, bool IsEllipsis = false);

public static class SftpHelpers
{
    public static SftpEntryDto[] SortEntries(
        IEnumerable<SftpEntryDto> entries,
        SftpSortColumn column,
        bool descending,
        bool showHidden)
    {
        var filtered = showHidden ? entries : entries.Where(e => !e.Hidden);
        return filtered
            .OrderByDescending(e => e.IsDirectory)
            .ThenBy(e => e, Comparer<SftpEntryDto>.Create((a, b) =>
            {
                var cmp = column switch
                {
                    SftpSortColumn.Size => Nullable.Compare(a.Size, b.Size),
                    SftpSortColumn.Permissions => Nullable.Compare(a.Permissions, b.Permissions),
                    SftpSortColumn.Modified => Nullable.Compare(a.Modified, b.Modified),
                    _ => StringComparer.OrdinalIgnoreCase.Compare(a.Name, b.Name),
                };
                if (descending)
                    cmp = -cmp;
                return cmp != 0 ? cmp : StringComparer.OrdinalIgnoreCase.Compare(a.Name, b.Name);
            }))
            .ToArray();
    }

    public static BreadcrumbSegment[] CompactRemoteBreadcrumbs(string path, int maxSegments = 4)
    {
        var normalized = string.IsNullOrWhiteSpace(path) ? "/" : path;
        var parts = normalized.Split('/', StringSplitOptions.RemoveEmptyEntries);
        var full = new List<BreadcrumbSegment>(parts.Length + 1) { new("/", "/") };
        var running = "";
        foreach (var part in parts)
        {
            running += "/" + part;
            full.Add(new BreadcrumbSegment(part, running));
        }
        return Compact(full, maxSegments);
    }

    public static BreadcrumbSegment[] CompactLocalBreadcrumbs(string path, int maxSegments = 4)
    {
        if (string.IsNullOrWhiteSpace(path))
            return [];
        var full = new List<BreadcrumbSegment>();
        var current = Path.GetFullPath(path);
        var stack = new Stack<(string Label, string FullPath)>();
        while (true)
        {
            var parent = Path.GetDirectoryName(current);
            if (string.IsNullOrEmpty(parent) || string.Equals(parent, current, StringComparison.Ordinal))
            {
                stack.Push((current.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) is { Length: > 0 } root ? root : current, current));
                break;
            }
            stack.Push((Path.GetFileName(current), current));
            current = parent;
        }
        while (stack.Count > 0)
        {
            var (label, fullPath) = stack.Pop();
            full.Add(new BreadcrumbSegment(label, fullPath));
        }
        return Compact(full, maxSegments);
    }

    private static BreadcrumbSegment[] Compact(List<BreadcrumbSegment> full, int maxSegments)
    {
        if (full.Count <= Math.Max(3, maxSegments))
            return full.ToArray();
        var tailCount = Math.Max(2, maxSegments - 2);
        var result = new List<BreadcrumbSegment>(tailCount + 2)
        {
            full[0],
            new("…", null, IsEllipsis: true),
        };
        for (var i = full.Count - tailCount; i < full.Count; i++)
            result.Add(full[i]);
        return result.ToArray();
    }

    public static string EscapeRemotePath(string path) => path.Replace("\\", "\\\\")
        .Replace("\t", "\\t").Replace("\n", "\\n").Replace("\r", "\\r");

    public static string JoinRemotePath(string directory, string name)
    {
        if (name is "" or "." or ".." || name.Contains('/'))
            throw new ArgumentException("Enter a single file or folder name.");
        var clean = EscapeRemotePath(name);
        if (string.IsNullOrWhiteSpace(directory) || directory == "/")
            return "/" + clean;
        return directory.TrimEnd('/') + "/" + clean;
    }

    public static string ParentRemotePath(string path)
    {
        var trimmed = (path ?? "/").TrimEnd('/');
        var slash = trimmed.LastIndexOf('/');
        return slash <= 0 ? "/" : trimmed[..slash];
    }

    public static string FormatSize(ulong? size)
    {
        if (size is not ulong value)
            return "—";
        string[] units = ["B", "KB", "MB", "GB", "TB"];
        double scaled = value;
        var unit = 0;
        while (scaled >= 1000 && unit < units.Length - 1)
        {
            scaled /= 1000;
            unit++;
        }
        return unit == 0 ? $"{value} B" : $"{scaled:0.0} {units[unit]}";
    }

    public static string FormatRate(double bytesPerSecond)
    {
        if (bytesPerSecond <= 0)
            return "";
        return $"{FormatSize((ulong)Math.Round(bytesPerSecond))}/s";
    }

    public static string FormatTimestamp(uint? unixSeconds)
    {
        if (unixSeconds is not uint seconds || seconds == 0)
            return "—";
        return DateTimeOffset.FromUnixTimeSeconds(seconds).ToLocalTime().ToString("yyyy-MM-dd HH:mm");
    }
}
