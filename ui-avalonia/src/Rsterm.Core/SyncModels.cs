using System.Net;
using System.Text.Json.Serialization;

namespace Rsterm.Core;

public sealed record SyncOptionsDto(
    bool IncludeSettings = true,
    bool IncludeSecrets = false,
    bool AutoSync = true);

public sealed record SyncStatusDto(
    bool Enabled,
    string State,
    long? LastSyncedAtMs,
    string WebdavUrl,
    string Username,
    SyncOptionsDto Options,
    string? LastError,
    bool LanHttpWarning,
    string DeviceId,
    string? BlobFilename);

public sealed record SyncKeyPhraseDto(
    string[] Words,
    string Phrase);

public sealed record SyncTestConnectionRequest(
    string WebdavUrl = "",
    string Username = "",
    string AppPassword = "",
    bool UseSavedCredentials = false);

public sealed record SyncTestConnectionResultDto(
    string NormalizedUrl,
    bool LanHttpWarning,
    string Message);

public sealed record SyncConfigureManualRequest(
    string WebdavUrl,
    string Username,
    string AppPassword,
    string RecoveryPhrase,
    bool IncludeSettings = true,
    bool IncludeSecrets = false,
    bool AutoSync = true);

public sealed record SyncPairingCodeDto(
    string PairingCode,
    string Pin);

public sealed record SyncJoinPairingRequest(
    string PairingCode,
    string Pin,
    bool IncludeSettings = true,
    bool IncludeSecrets = false,
    bool AutoSync = true);

public sealed record SyncOperationResultDto(
    SyncStatusDto Status,
    long SyncedAtMs,
    int HostsCount,
    int FolderDefaultsCount,
    int SnippetsCount,
    int ForwardsCount,
    bool PulledRemote,
    bool RetriedConflict,
    bool SettingsUpdated);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(SyncOptionsDto))]
[JsonSerializable(typeof(SyncStatusDto))]
[JsonSerializable(typeof(SyncKeyPhraseDto))]
[JsonSerializable(typeof(SyncTestConnectionRequest))]
[JsonSerializable(typeof(SyncTestConnectionResultDto))]
[JsonSerializable(typeof(SyncConfigureManualRequest))]
[JsonSerializable(typeof(SyncPairingCodeDto))]
[JsonSerializable(typeof(SyncJoinPairingRequest))]
[JsonSerializable(typeof(SyncOperationResultDto))]
internal partial class SyncJsonContext : JsonSerializerContext;

public static class SyncHelpers
{
    public static bool IsLanOrLocalHttpUrl(string? rawUrl)
    {
        if (string.IsNullOrWhiteSpace(rawUrl))
            return false;
        var trimmed = rawUrl.Trim();
        if (!trimmed.StartsWith("http://", StringComparison.OrdinalIgnoreCase))
            return false;
        if (!Uri.TryCreate(trimmed, UriKind.Absolute, out var uri))
            return false;
        var host = uri.Host.TrimEnd('.');
        if (string.Equals(host, "localhost", StringComparison.OrdinalIgnoreCase))
            return true;
        if (!IPAddress.TryParse(host, out var ip))
            return false;
        if (IPAddress.IsLoopback(ip))
            return true;
        var bytes = ip.GetAddressBytes();
        if (bytes.Length != 4)
            return false;
        return bytes[0] == 10
            || (bytes[0] == 172 && bytes[1] >= 16 && bytes[1] <= 31)
            || (bytes[0] == 192 && bytes[1] == 168);
    }

    public static bool IsPublicHttpUrl(string? rawUrl)
    {
        if (string.IsNullOrWhiteSpace(rawUrl))
            return false;
        var trimmed = rawUrl.Trim();
        return trimmed.StartsWith("http://", StringComparison.OrdinalIgnoreCase) && !IsLanOrLocalHttpUrl(trimmed);
    }

    public static string FormatLastSynced(long? epochMs)
    {
        if (epochMs is not { } ms || ms <= 0)
            return "Never synced";
        var utc = DateTimeOffset.FromUnixTimeMilliseconds(ms);
        var age = DateTimeOffset.UtcNow - utc;
        if (age.TotalSeconds < 45)
            return "Just now";
        if (age.TotalMinutes < 60)
            return $"{Math.Max(1, (int)age.TotalMinutes)}m ago";
        if (age.TotalHours < 24)
            return $"{(int)age.TotalHours}h ago";
        return utc.ToLocalTime().ToString("yyyy-MM-dd HH:mm");
    }
}
