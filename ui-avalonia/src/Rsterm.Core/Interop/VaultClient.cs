using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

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

    public DashboardSnapshot ListHosts() => WithHandle(raw =>
    {
        var bytes = NativeMethods.rsterm_vault_list_hosts_json((RstermVaultHandle*)raw);
        if (bytes.ptr is null)
            throw ReadError();
        try
        {
            return JsonSerializer.Deserialize(AsSpan(bytes), VaultJsonContext.Default.DashboardSnapshot)
                ?? throw new VaultException("The vault returned an empty dashboard.");
        }
        finally
        {
            NativeMethods.rsterm_bytes_free(bytes);
        }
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

    public SavedSnippet[] ListSnippets() => WithHandle(raw =>
    {
        var bytes = NativeMethods.rsterm_vault_list_snippets_json((RstermVaultHandle*)raw);
        if (bytes.ptr is null)
            throw ReadError();
        try { return JsonSerializer.Deserialize(AsSpan(bytes), TerminalJson.Default.SavedSnippetArray) ?? []; }
        finally { NativeMethods.rsterm_bytes_free(bytes); }
    });

    public SessionClient ConnectSaved(string hostId, ushort cols = 100, ushort rows = 32) =>
        Connect(hostId, cols, rows, adhoc: false, forwardAgent: false);

    public SessionClient ConnectAdhoc(string destination, bool forwardAgent = false, ushort cols = 100, ushort rows = 32) =>
        Connect(destination, cols, rows, adhoc: true, forwardAgent);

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
