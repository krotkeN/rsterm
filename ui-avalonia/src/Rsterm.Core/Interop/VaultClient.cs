using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;

namespace Rsterm.Core.Interop;

public enum VaultTheme { Dark, Light }

public sealed class VaultException(string message) : Exception(message);

public sealed unsafe class VaultClient : IDisposable
{
    private readonly VaultSafeHandle handle;

    private VaultClient(VaultSafeHandle handle) => this.handle = handle;

    public static VaultClient Open(string? path = null)
    {
        if (path is not null)
            ArgumentException.ThrowIfNullOrEmpty(path);
        var utf8 = path is null ? [] : Encoding.UTF8.GetBytes(path);
        fixed (byte* pointer = utf8)
        {
            var raw = NativeMethods.rsterm_vault_open(pointer, (nuint)utf8.Length);
            return raw is null
                ? throw ReadError()
                : new VaultClient(new VaultSafeHandle((nint)raw));
        }
    }

    public DashboardSnapshot ListHosts() => ReadJson(
        raw => NativeMethods.rsterm_vault_list_hosts_json(raw),
        VaultJsonContext.Default.DashboardSnapshot);

    public HostDetailDto GetHost(string hostId) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(hostId);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_vault_get_host_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.HostDetailDto);
    });

    public string SaveHost(SaveHostRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, VaultCrudJsonContext.Default.SaveHostRequest);
        try
        {
            fixed (byte* pointer = utf8)
                return DeserializeBytes(
                    NativeMethods.rsterm_vault_save_host_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                    VaultCrudJsonContext.Default.StringIdResponse).Id;
        }
        finally
        {
            CryptographicOperations.ZeroMemory(utf8);
        }
    });

    public void DeleteHost(string hostId) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(hostId);
        fixed (byte* pointer = utf8)
        {
            if (!NativeMethods.rsterm_vault_delete_host((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length))
                throw ReadError();
        }
        return true;
    });

    public string DuplicateHost(string hostId) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(hostId);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_vault_duplicate_host((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.StringIdResponse).Id;
    });

    public ImportReportDto ImportSshConfig(string? path = null) => WithHandle(raw =>
    {
        var utf8 = string.IsNullOrWhiteSpace(path) ? [] : Encoding.UTF8.GetBytes(path);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_vault_import_ssh_config_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.ImportReportDto);
    });

    public FolderDefaultsItemDto[] ListFolderDefaults() => ReadJson(
        raw => NativeMethods.rsterm_vault_list_folder_defaults_json(raw),
        VaultCrudJsonContext.Default.FolderDefaultsItemDtoArray);

    public void SaveFolderDefaults(long folderId, FolderDefaultsDto defaults) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(defaults, VaultCrudJsonContext.Default.FolderDefaultsDto);
        fixed (byte* pointer = utf8)
        {
            if (!NativeMethods.rsterm_vault_save_folder_defaults_json((RstermVaultHandle*)raw, folderId, pointer, (nuint)utf8.Length))
                throw ReadError();
        }
        return true;
    });

    public EffectiveHostResolutionDto ResolveEffectiveHost(ResolveEffectiveHostRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, VaultCrudJsonContext.Default.ResolveEffectiveHostRequest);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_vault_resolve_effective_host_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.EffectiveHostResolutionDto);
    });

    public KeychainSnapshotDto ListKeychain() => ReadJson(
        raw => NativeMethods.rsterm_vault_list_keychain_json(raw),
        VaultCrudJsonContext.Default.KeychainSnapshotDto);

    public long SaveKnownHost(SaveKnownHostRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, VaultCrudJsonContext.Default.SaveKnownHostRequest);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_vault_save_known_host_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.NumericIdResponse).Id;
    });

    public void DeleteKnownHost(long knownHostId) => WithHandle(raw =>
        NativeMethods.rsterm_vault_delete_known_host((RstermVaultHandle*)raw, knownHostId) ? true : throw ReadError());

    public void ClearHostSecret(string hostId) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(hostId);
        fixed (byte* pointer = utf8)
        {
            if (!NativeMethods.rsterm_vault_clear_host_secret((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length))
                throw ReadError();
        }
        return true;
    });

    public SavedSnippet[] ListSnippets() => ReadJson(
        raw => NativeMethods.rsterm_vault_list_snippets_json(raw),
        TerminalJson.Default.SavedSnippetArray);

    public long SaveSnippet(SaveSnippetRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, VaultCrudJsonContext.Default.SaveSnippetRequest);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_vault_save_snippet_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.NumericIdResponse).Id;
    });

    public void DeleteSnippet(long snippetId) => WithHandle(raw =>
        NativeMethods.rsterm_vault_delete_snippet((RstermVaultHandle*)raw, snippetId) ? true : throw ReadError());

    public static SnippetVariableDto[] ParseSnippetVariables(string template)
    {
        var utf8 = Encoding.UTF8.GetBytes(template);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_snippet_parse_variables_json(pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.SnippetVariableDtoArray);
    }

    public static string RenderSnippetTemplate(string template, Dictionary<string, string> values)
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(
            new RenderSnippetRequest(template, values),
            VaultCrudJsonContext.Default.RenderSnippetRequest);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_snippet_render_template_json(pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.RenderSnippetResponse).Rendered;
    }

    public ForwardRuleDto[] ListForwards() => ReadJson(
        raw => NativeMethods.rsterm_vault_list_forwards_json(raw),
        VaultCrudJsonContext.Default.ForwardRuleDtoArray);

    public long SaveForward(SaveForwardRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, VaultCrudJsonContext.Default.SaveForwardRequest);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_vault_save_forward_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                VaultCrudJsonContext.Default.NumericIdResponse).Id;
    });

    public void DeleteForward(long forwardId) => WithHandle(raw =>
        NativeMethods.rsterm_vault_delete_forward((RstermVaultHandle*)raw, forwardId) ? true : throw ReadError());

    public void SaveLastView(bool hostsPage) => WithHandle(raw =>
        NativeMethods.rsterm_vault_save_last_view((RstermVaultHandle*)raw, hostsPage) ? true : throw ReadError());

    public void MarkConnected(string hostId) => WithHandle(raw =>
        NativeMethods.rsterm_vault_mark_connected((RstermVaultHandle*)raw, long.Parse(hostId, System.Globalization.CultureInfo.InvariantCulture),
            DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()) ? true : throw ReadError());

    public SettingsBundleDto GetSettings() => ReadJson(
        raw => NativeMethods.rsterm_vault_get_settings_json(raw),
        VaultCrudJsonContext.Default.SettingsBundleDto);

    public void SaveSettings(AppSettingsDto settings) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(settings, VaultCrudJsonContext.Default.AppSettingsDto);
        fixed (byte* pointer = utf8)
        {
            if (!NativeMethods.rsterm_vault_save_settings_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length))
                throw ReadError();
        }
        return true;
    });

    public string ExportSettingsJson() => WithHandle(raw =>
    {
        var bytes = NativeMethods.rsterm_vault_export_settings_json((RstermVaultHandle*)raw);
        if (bytes.ptr is null)
            throw ReadError();
        try { return Encoding.UTF8.GetString(AsSpan(bytes)); }
        finally { NativeMethods.rsterm_bytes_free(bytes); }
    });

    public void ImportSettingsJson(string json) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(json);
        fixed (byte* pointer = utf8)
        {
            if (!NativeMethods.rsterm_vault_import_settings_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length))
                throw ReadError();
        }
        return true;
    });

    public SyncStatusDto GetSyncStatus() => ReadJson(
        raw => NativeMethods.rsterm_sync_get_status_json(raw),
        SyncJsonContext.Default.SyncStatusDto);

    public static SyncKeyPhraseDto GenerateSyncKey() => DeserializeBytes(
        NativeMethods.rsterm_sync_generate_key_json(),
        SyncJsonContext.Default.SyncKeyPhraseDto);

    public SyncTestConnectionResultDto TestSyncConnection(SyncTestConnectionRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, SyncJsonContext.Default.SyncTestConnectionRequest);
        try
        {
            fixed (byte* pointer = utf8)
                return DeserializeBytes(
                    NativeMethods.rsterm_sync_test_connection_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                    SyncJsonContext.Default.SyncTestConnectionResultDto);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(utf8);
        }
    });

    public SyncOperationResultDto SetupSyncChain(SyncConfigureManualRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, SyncJsonContext.Default.SyncConfigureManualRequest);
        try
        {
            fixed (byte* pointer = utf8)
                return DeserializeBytes(
                    NativeMethods.rsterm_sync_setup_chain_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                    SyncJsonContext.Default.SyncOperationResultDto);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(utf8);
        }
    });

    public SyncPairingCodeDto CreateSyncPairingCode() => ReadJson(
        raw => NativeMethods.rsterm_sync_create_pairing_code_json(raw),
        SyncJsonContext.Default.SyncPairingCodeDto);

    public SyncOperationResultDto JoinSyncPairing(SyncJoinPairingRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, SyncJsonContext.Default.SyncJoinPairingRequest);
        try
        {
            fixed (byte* pointer = utf8)
                return DeserializeBytes(
                    NativeMethods.rsterm_sync_join_pairing_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                    SyncJsonContext.Default.SyncOperationResultDto);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(utf8);
        }
    });

    public SyncOperationResultDto JoinSyncManual(SyncConfigureManualRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, SyncJsonContext.Default.SyncConfigureManualRequest);
        try
        {
            fixed (byte* pointer = utf8)
                return DeserializeBytes(
                    NativeMethods.rsterm_sync_join_manual_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                    SyncJsonContext.Default.SyncOperationResultDto);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(utf8);
        }
    });

    public SyncOperationResultDto SyncNow() => ReadJson(
        raw => NativeMethods.rsterm_sync_now_json(raw),
        SyncJsonContext.Default.SyncOperationResultDto);

    public SyncKeyPhraseDto RevealSyncKey() => ReadJson(
        raw => NativeMethods.rsterm_sync_reveal_key_json(raw),
        SyncJsonContext.Default.SyncKeyPhraseDto);

    public SyncStatusDto UpdateSyncOptions(SyncOptionsDto options) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(options, SyncJsonContext.Default.SyncOptionsDto);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_sync_update_options_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                SyncJsonContext.Default.SyncStatusDto);
    });

    public void LeaveSyncChain() => WithHandle(raw =>
        NativeMethods.rsterm_sync_leave_chain((RstermVaultHandle*)raw) ? true : throw ReadError());

    public static Task<SyncStatusDto> GetSyncStatusAsync(string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.GetSyncStatus();
    });

    public static Task<SyncTestConnectionResultDto> TestSyncConnectionAsync(SyncTestConnectionRequest request, string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.TestSyncConnection(request);
    });

    public static Task<SyncOperationResultDto> SetupSyncChainAsync(SyncConfigureManualRequest request, string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.SetupSyncChain(request);
    });

    public static Task<SyncPairingCodeDto> CreateSyncPairingCodeAsync(string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.CreateSyncPairingCode();
    });

    public static Task<SyncOperationResultDto> JoinSyncPairingAsync(SyncJoinPairingRequest request, string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.JoinSyncPairing(request);
    });

    public static Task<SyncOperationResultDto> JoinSyncManualAsync(SyncConfigureManualRequest request, string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.JoinSyncManual(request);
    });

    public static Task<SyncOperationResultDto> SyncNowAsync(string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.SyncNow();
    });

    public static Task<SyncKeyPhraseDto> RevealSyncKeyAsync(string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.RevealSyncKey();
    });

    public static Task<SyncStatusDto> UpdateSyncOptionsAsync(SyncOptionsDto options, string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        return vault.UpdateSyncOptions(options);
    });

    public static Task LeaveSyncChainAsync(string? path = null) => Task.Run(() =>
    {
        using var vault = Open(path);
        vault.LeaveSyncChain();
    });

    public VaultTheme GetTheme() => WithHandle(raw =>
        NativeMethods.rsterm_vault_get_theme_mode((RstermVaultHandle*)raw) switch
        {
            0 => VaultTheme.Dark,
            1 => VaultTheme.Light,
            _ => throw ReadError(),
        });

    public void SetPinned(string hostId, bool pinned) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(hostId);
        fixed (byte* pointer = utf8)
        {
            if (!NativeMethods.rsterm_vault_toggle_pin((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length, pinned))
                throw ReadError();
        }
        return true;
    });

    public void SeedDemoHosts() => WithHandle(raw =>
        NativeMethods.rsterm_vault_seed_demo_hosts((RstermVaultHandle*)raw) ? true : throw ReadError());

    public float GetTerminalFontSize() => WithHandle(raw =>
        NativeMethods.rsterm_vault_get_terminal_font_size((RstermVaultHandle*)raw) is var size && size > 0
            ? size : throw ReadError());

    public void SetTerminalFontSize(float size) => WithHandle(raw =>
        NativeMethods.rsterm_vault_set_terminal_font_size((RstermVaultHandle*)raw, size) ? true : throw ReadError());

    public SessionClient ConnectSaved(string hostId, ushort cols = 100, ushort rows = 32) =>
        Connect(hostId, cols, rows, adhoc: false, forwardAgent: false);

    public SessionClient ConnectAdhoc(string destination, bool forwardAgent = false, ushort cols = 100, ushort rows = 32) =>
        Connect(destination, cols, rows, adhoc: true, forwardAgent);

    public SessionClient OpenLocalShell(string? shell = null, string? cwd = null, ushort cols = 100, ushort rows = 32) =>
        WithHandle(raw =>
        {
            var shellBytes = string.IsNullOrWhiteSpace(shell) ? [] : Encoding.UTF8.GetBytes(shell);
            var cwdBytes = string.IsNullOrWhiteSpace(cwd) ? [] : Encoding.UTF8.GetBytes(cwd);
            fixed (byte* shellPtr = shellBytes)
            fixed (byte* cwdPtr = cwdBytes)
            {
                var session = NativeMethods.rsterm_session_open_local(
                    (RstermVaultHandle*)raw,
                    shellPtr,
                    (nuint)shellBytes.Length,
                    cwdPtr,
                    (nuint)cwdBytes.Length,
                    cols,
                    rows);
                return session is null ? throw ReadError() : new SessionClient((nint)session);
            }
        });

    public GeneratedKeyDto GenerateEd25519Key(GenerateEd25519Request request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, KeychainJsonContext.Default.GenerateEd25519Request);
        try
        {
            fixed (byte* pointer = utf8)
                return DeserializeBytes(
                    NativeMethods.rsterm_keychain_generate_ed25519_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                    KeychainJsonContext.Default.GeneratedKeyDto);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(utf8);
        }
    });

    public static PublicKeyInfoDto GetPublicKey(string keyPath)
    {
        ArgumentException.ThrowIfNullOrEmpty(keyPath);
        var utf8 = Encoding.UTF8.GetBytes(keyPath);
        fixed (byte* pointer = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_keychain_get_public_key_json(pointer, (nuint)utf8.Length),
                KeychainJsonContext.Default.PublicKeyInfoDto);
    }

    public DeployKeyResultDto DeployKeyToHost(DeployKeyRequest request) => WithHandle(raw =>
    {
        var utf8 = JsonSerializer.SerializeToUtf8Bytes(request, KeychainJsonContext.Default.DeployKeyRequest);
        try
        {
            fixed (byte* pointer = utf8)
                return DeserializeBytes(
                    NativeMethods.rsterm_keychain_deploy_key_json((RstermVaultHandle*)raw, pointer, (nuint)utf8.Length),
                    KeychainJsonContext.Default.DeployKeyResultDto);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(utf8);
        }
    });

    public SftpClient OpenSftpHost(string hostId) => WithHandle(raw =>
    {
        ArgumentException.ThrowIfNullOrEmpty(hostId);
        var utf8 = Encoding.UTF8.GetBytes(hostId);
        fixed (byte* ptr = utf8)
        {
            var sftp = NativeMethods.rsterm_sftp_open_host((RstermVaultHandle*)raw, ptr, (nuint)utf8.Length);
            return sftp is null ? throw ReadError() : new SftpClient((nint)sftp);
        }
    });

    public SftpClient OpenSftpAdhoc(string destination) => WithHandle(raw =>
    {
        ArgumentException.ThrowIfNullOrEmpty(destination);
        var utf8 = Encoding.UTF8.GetBytes(destination);
        fixed (byte* ptr = utf8)
        {
            var sftp = NativeMethods.rsterm_sftp_open_adhoc((RstermVaultHandle*)raw, ptr, (nuint)utf8.Length);
            return sftp is null ? throw ReadError() : new SftpClient((nint)sftp);
        }
    });

    private SessionClient Connect(string target, ushort cols, ushort rows, bool adhoc, bool forwardAgent) =>
        WithHandle(raw =>
        {
            ArgumentException.ThrowIfNullOrEmpty(target);
            var bytes = Encoding.UTF8.GetBytes(target);
            fixed (byte* pointer = bytes)
            {
                var vault = (RstermVaultHandle*)raw;
                var session = adhoc
                    ? NativeMethods.rsterm_session_connect_adhoc(vault, pointer, (nuint)bytes.Length, cols, rows, forwardAgent)
                    : NativeMethods.rsterm_session_connect(vault, pointer, (nuint)bytes.Length, cols, rows);
                return session is null ? throw ReadError() : new SessionClient((nint)session);
            }
        });

    public void Dispose() => handle.Dispose();

    private delegate RstermBytes BytesReader(RstermVaultHandle* handle);

    private T ReadJson<T>(BytesReader reader, JsonTypeInfo<T> typeInfo) =>
        WithHandle(raw => DeserializeBytes(reader((RstermVaultHandle*)raw), typeInfo));

    private static T DeserializeBytes<T>(RstermBytes bytes, JsonTypeInfo<T> typeInfo)
    {
        if (bytes.ptr is null)
            throw ReadError();
        try
        {
            return JsonSerializer.Deserialize(AsSpan(bytes), typeInfo)
                ?? throw new VaultException("The vault returned an empty response.");
        }
        finally
        {
            NativeMethods.rsterm_bytes_free(bytes);
        }
    }

    private T WithHandle<T>(Func<nint, T> operation)
    {
        var acquired = false;
        try
        {
            handle.DangerousAddRef(ref acquired);
            return operation(handle.DangerousGetHandle());
        }
        finally
        {
            if (acquired)
                handle.DangerousRelease();
        }
    }

    internal static VaultException ReadError()
    {
        var bytes = NativeMethods.rsterm_last_error();
        try
        {
            return new VaultException(bytes.len == 0 ? "The vault operation failed." : Encoding.UTF8.GetString(AsSpan(bytes)));
        }
        finally
        {
            NativeMethods.rsterm_bytes_free(bytes);
        }
    }

    internal static ReadOnlySpan<byte> AsSpan(RstermBytes bytes) =>
        new(bytes.ptr, checked((int)bytes.len));

    private sealed class VaultSafeHandle : SafeHandle
    {
        public VaultSafeHandle(nint value) : base(0, ownsHandle: true) => SetHandle(value);

        public override bool IsInvalid => handle == 0;

        protected override bool ReleaseHandle()
        {
            NativeMethods.rsterm_vault_close((RstermVaultHandle*)handle);
            return true;
        }
    }
}
