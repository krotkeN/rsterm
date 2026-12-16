using System.Text.Json.Serialization;

namespace Rsterm.Core;

public sealed record GenerateEd25519Request(
    string Name,
    string? Directory = null,
    string Comment = "",
    string? Passphrase = null,
    bool SavePassphraseToKeychain = false,
    bool Overwrite = false);

public sealed record GeneratedKeyDto(
    string Name,
    string PrivateKeyPath,
    string PublicKeyPath,
    string PublicKey,
    string Comment,
    string Fingerprint,
    bool Encrypted,
    bool PassphraseSaved,
    string DefaultSshDir);

public sealed record PublicKeyInfoDto(
    string PublicKey,
    string Algorithm,
    string Fingerprint,
    string Comment,
    string? PublicKeyPath);

public sealed record DeployKeyRequest(
    string HostId,
    string KeyPath,
    bool SwitchHostAuth = false,
    bool TrustUnknownHostKey = false,
    string? InlineSecret = null);

public sealed record DeployKeyResultDto(
    string Status,
    string Message,
    bool HostAuthSwitched,
    string? Endpoint,
    string? Algorithm,
    string? Fingerprint,
    string? Prompt);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(GenerateEd25519Request))]
[JsonSerializable(typeof(GeneratedKeyDto))]
[JsonSerializable(typeof(PublicKeyInfoDto))]
[JsonSerializable(typeof(DeployKeyRequest))]
[JsonSerializable(typeof(DeployKeyResultDto))]
internal partial class KeychainJsonContext : JsonSerializerContext;
