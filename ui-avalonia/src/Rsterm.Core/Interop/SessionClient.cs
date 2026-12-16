using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Rsterm.Core.Interop;

[Flags]
public enum TerminalModifiers : byte { None = 0, Shift = 1, Alt = 2, Control = 4 }

public enum TerminalMouseAction : byte { Press, Release, Drag, Motion }
public enum TerminalMouseButton : byte { Left, Middle, Right }
public enum TerminalSelection : byte { Cell, Word, Line, Extend, Copy, Clear }

[Flags]
internal enum CellFlags : ushort
{
    Bold = 1, Italic = 2, Underline = 4, Strike = 8, Inverse = 16, Dim = 32,
    Wide = 64, Spacer = 128, Link = 256, Selected = 512, Match = 1024, ActiveMatch = 2048, Hidden = 4096,
}

public sealed record SessionEvent(
    string Kind, string? Message, string? Trace, string? Text, string? Endpoint,
    string? Fingerprint, string? Algorithm, string? Prompt, string? Authentication,
    string? Reason, ulong LatencyMs);

public sealed record SavedSnippet(long Id, string Name, string Command, string[] Tags, string Description);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(SessionEvent[]))]
[JsonSerializable(typeof(SavedSnippet[]))]
internal partial class TerminalJson : JsonSerializerContext;

public sealed unsafe class SessionClient : SafeHandle
{
    internal SessionClient(nint value) : base(0, ownsHandle: true) => SetHandle(value);
    public override bool IsInvalid => handle == 0;

    protected override bool ReleaseHandle()
    {
        NativeMethods.rsterm_session_close((RstermSessionHandle*)handle);
        return true;
    }

    internal int CopyGrid(ulong generation, ref RstermGridHeader header, Span<RstermCell> cells)
    {
        var acquired = false;
        try
        {
            DangerousAddRef(ref acquired);
            fixed (RstermGridHeader* output = &header)
            fixed (RstermCell* buffer = cells)
                return NativeMethods.rsterm_session_copy_grid((RstermSessionHandle*)handle, generation, output, buffer, (nuint)cells.Length);
        }
        finally
        {
            if (acquired)
                DangerousRelease();
        }
    }

    public SessionEvent[] PollEvents() => WithHandle(raw =>
    {
        var bytes = NativeMethods.rsterm_session_poll_events_json((RstermSessionHandle*)raw);
        try
        {
            return bytes.len == 0 ? [] : JsonSerializer.Deserialize(VaultClient.AsSpan(bytes), TerminalJson.Default.SessionEventArray) ?? [];
        }
        finally
        {
            if (bytes.ptr is not null)
                NativeMethods.rsterm_bytes_free(bytes);
        }
    });

    public bool SendText(string text) => SendUtf8(text, NativeMethods.rsterm_session_send_bytes);
    public bool Paste(string text) => SendUtf8(text, NativeMethods.rsterm_session_paste);
    public bool InsertSnippet(string text) => SendUtf8(text, NativeMethods.rsterm_session_insert_snippet);
    public bool Search(string text) => SendUtf8(text, NativeMethods.rsterm_session_search);
    public bool SendKey(string name, TerminalModifiers modifiers) =>
        SendUtf8(name, (raw, bytes, len) => NativeMethods.rsterm_session_send_key(raw, bytes, len, (byte)modifiers));

    public bool Resize(ushort cols, ushort rows) => WithHandle(raw => NativeMethods.rsterm_session_resize((RstermSessionHandle*)raw, cols, rows));
    public bool Reconnect() => WithHandle(raw => NativeMethods.rsterm_session_reconnect((RstermSessionHandle*)raw));
    public bool RespondHostKey(bool accept) => WithHandle(raw => NativeMethods.rsterm_session_respond_host_key((RstermSessionHandle*)raw, accept));
    public bool SearchStep(bool forward) => WithHandle(raw => NativeMethods.rsterm_session_search_step((RstermSessionHandle*)raw, forward));
    public bool SetRemoteClipboardWrites(bool enabled) =>
        WithHandle(raw => NativeMethods.rsterm_session_set_osc52((RstermSessionHandle*)raw, enabled));
    public bool RemoteClipboardWrites =>
        WithHandle(raw => NativeMethods.rsterm_session_get_osc52((RstermSessionHandle*)raw));

    internal void SetPalette(ReadOnlySpan<uint> colors)
    {
        if (colors.Length != 16)
            throw new ArgumentException("An ANSI palette needs 16 colors.", nameof(colors));
        var acquired = false;
        try
        {
            DangerousAddRef(ref acquired);
            fixed (uint* palette = colors)
                NativeMethods.rsterm_session_set_palette((RstermSessionHandle*)handle, palette);
        }
        finally
        {
            if (acquired)
                DangerousRelease();
        }
    }
    public bool Wheel(int lines, ushort row, ushort col, TerminalModifiers modifiers) =>
        WithHandle(raw => NativeMethods.rsterm_session_wheel((RstermSessionHandle*)raw, lines, row, col, (byte)modifiers));
    public bool Mouse(TerminalMouseAction action, TerminalMouseButton button, ushort row, ushort col, TerminalModifiers modifiers) =>
        WithHandle(raw => NativeMethods.rsterm_session_mouse((RstermSessionHandle*)raw, (byte)action, (byte)button, row, col, (byte)modifiers));
    public bool Select(TerminalSelection action, ushort row = 0, ushort col = 0, bool right = false) =>
        WithHandle(raw => NativeMethods.rsterm_session_select((RstermSessionHandle*)raw, (byte)action, row, col, right));

    public bool RespondCredential(string? value)
    {
        var bytes = value is null ? [] : Encoding.UTF8.GetBytes(value);
        try
        {
            return WithHandle(raw =>
            {
                fixed (byte* input = bytes)
                    return NativeMethods.rsterm_session_respond_credential((RstermSessionHandle*)raw, input, (nuint)bytes.Length, value is not null);
            });
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
    }

    internal string? LinkAt(ulong generation, ushort row, ushort col) => WithHandle(raw =>
    {
        var bytes = NativeMethods.rsterm_session_link_at((RstermSessionHandle*)raw, generation, row, col);
        try { return bytes.len == 0 ? null : Encoding.UTF8.GetString(VaultClient.AsSpan(bytes)); }
        finally { NativeMethods.rsterm_bytes_free(bytes); }
    });

    public SftpClient OpenSftp() => WithHandle(raw =>
    {
        var sftp = NativeMethods.rsterm_sftp_open_from_session((RstermSessionHandle*)raw);
        return sftp is null ? throw VaultClient.ReadError() : new SftpClient((nint)sftp);
    });

    public ActiveForwardDto StartForward(StartForwardRequest request) => WithHandle(raw =>
    {
        var json = JsonSerializer.SerializeToUtf8Bytes(request, SftpJsonContext.Default.StartForwardRequest);
        fixed (byte* ptr = json)
        {
            var bytes = NativeMethods.rsterm_session_start_forward_json((RstermSessionHandle*)raw, ptr, (nuint)json.Length);
            if (bytes.ptr is null)
                throw VaultClient.ReadError();
            try
            {
                return JsonSerializer.Deserialize(VaultClient.AsSpan(bytes), SftpJsonContext.Default.ActiveForwardDto)
                    ?? throw new VaultException("Failed to decode started tunnel.");
            }
            finally { NativeMethods.rsterm_bytes_free(bytes); }
        }
    });

    public bool StopForward(ulong forwardId) => WithHandle(raw =>
        NativeMethods.rsterm_session_stop_forward((RstermSessionHandle*)raw, forwardId));

    public ActiveForwardDto[] ListActiveForwards() => WithHandle(raw =>
    {
        var bytes = NativeMethods.rsterm_session_list_active_forwards_json((RstermSessionHandle*)raw);
        if (bytes.ptr is null)
            throw VaultClient.ReadError();
        try
        {
            return JsonSerializer.Deserialize(VaultClient.AsSpan(bytes), SftpJsonContext.Default.ActiveForwardDtoArray) ?? [];
        }
        finally { NativeMethods.rsterm_bytes_free(bytes); }
    });

    internal static byte[] EncodeKey(string name, string? text, TerminalModifiers modifiers, bool applicationCursor = false)
    {
        var key = Encoding.UTF8.GetBytes(name);
        var composed = text is null ? [] : Encoding.UTF8.GetBytes(text);
        fixed (byte* keyPtr = key)
        fixed (byte* textPtr = composed)
        {
            var result = NativeMethods.rsterm_terminal_encode_key(keyPtr, (nuint)key.Length, textPtr, (nuint)composed.Length, (byte)modifiers, applicationCursor);
            try { return VaultClient.AsSpan(result).ToArray(); }
            finally { NativeMethods.rsterm_bytes_free(result); }
        }
    }

    internal static RstermCellQuad[] CellGeometry(uint scalar, ushort pixelWidth, ushort pixelHeight)
    {
        Span<RstermCellQuad> local = stackalloc RstermCellQuad[64];
        fixed (RstermCellQuad* pointer = local)
        {
            var count = NativeMethods.rsterm_terminal_cell_geometry(scalar, pixelWidth, pixelHeight, pointer, (nuint)local.Length);
            if (count <= 0)
                return [];
            if (count <= local.Length)
                return local[..count].ToArray();
            var larger = new RstermCellQuad[count];
            fixed (RstermCellQuad* buffer = larger)
                NativeMethods.rsterm_terminal_cell_geometry(scalar, pixelWidth, pixelHeight, buffer, (nuint)larger.Length);
            return larger;
        }
    }

    private delegate bool TextOperation(RstermSessionHandle* handle, byte* ptr, nuint len);

    private bool SendUtf8(string text, TextOperation operation)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        return WithHandle(raw =>
        {
            fixed (byte* input = bytes)
                return operation((RstermSessionHandle*)raw, input, (nuint)bytes.Length);
        });
    }

    private T WithHandle<T>(Func<nint, T> operation)
    {
        var acquired = false;
        try
        {
            DangerousAddRef(ref acquired);
            return operation(handle);
        }
        finally
        {
            if (acquired)
                DangerousRelease();
        }
    }
}
