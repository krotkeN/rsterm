using System.Text.Json.Serialization;

namespace Rsterm.Core;

public sealed record DashboardSnapshot(HostEntry[] Hosts, FolderEntry[] Folders, bool CanSeedDemoHosts);

public sealed record HostEntry(
    string Id,
    string Alias,
    string Address,
    string? User,
    int Port,
    string Endpoint,
    long? FolderId,
    string[] FolderPath,
    string[] Tags,
    string AuthBadge,
    string AuthMethod,
    string? JumpHostLabel,
    string SshCommand,
    bool ForwardAgent,
    uint? AccentColor,
    bool Pinned,
    long? PinnedAtMs,
    long? LastConnectedAtMs,
    int? RecentRank);

public sealed record FolderEntry(long Id, string Name, long? ParentId, string[] Path);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(DashboardSnapshot))]
internal partial class VaultJsonContext : JsonSerializerContext;
