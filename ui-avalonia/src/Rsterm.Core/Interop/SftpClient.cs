using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;

namespace Rsterm.Core.Interop;

public sealed unsafe class SftpClient : SafeHandle
{
    internal SftpClient(nint value) : base(0, ownsHandle: true) => SetHandle(value);
    public override bool IsInvalid => handle == 0;

    protected override bool ReleaseHandle()
    {
        NativeMethods.rsterm_sftp_close((RstermSftpHandle*)handle);
        return true;
    }

    public SftpListingDto ListDir(string? path = null) => WithHandle(raw =>
    {
        var utf8 = string.IsNullOrWhiteSpace(path) ? [] : Encoding.UTF8.GetBytes(path);
        fixed (byte* ptr = utf8)
            return DeserializeBytes(
                NativeMethods.rsterm_sftp_list_dir_json((RstermSftpHandle*)raw, ptr, (nuint)utf8.Length),
                SftpJsonContext.Default.SftpListingDto);
    });

    public void Mkdir(string remotePath) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(remotePath);
        fixed (byte* ptr = utf8)
        {
            if (!NativeMethods.rsterm_sftp_mkdir((RstermSftpHandle*)raw, ptr, (nuint)utf8.Length))
                throw VaultClient.ReadError();
        }
        return true;
    });

    public void Rename(string oldPath, string newPath) => WithHandle(raw =>
    {
        var oldBytes = Encoding.UTF8.GetBytes(oldPath);
        var newBytes = Encoding.UTF8.GetBytes(newPath);
        fixed (byte* oldPtr = oldBytes)
        fixed (byte* newPtr = newBytes)
        {
            if (!NativeMethods.rsterm_sftp_rename((RstermSftpHandle*)raw, oldPtr, (nuint)oldBytes.Length, newPtr, (nuint)newBytes.Length))
                throw VaultClient.ReadError();
        }
        return true;
    });

    public void Delete(string remotePath, bool recursive = false) => WithHandle(raw =>
    {
        var utf8 = Encoding.UTF8.GetBytes(remotePath);
        fixed (byte* ptr = utf8)
        {
            if (!NativeMethods.rsterm_sftp_delete((RstermSftpHandle*)raw, ptr, (nuint)utf8.Length, recursive))
                throw VaultClient.ReadError();
        }
        return true;
    });

    public StartedTransferDto[] UploadPaths(string[] localPaths, string remoteDir) => WithHandle(raw =>
    {
        var pathsJson = JsonSerializer.SerializeToUtf8Bytes(localPaths, SftpJsonContext.Default.StringArray);
        var dirBytes = Encoding.UTF8.GetBytes(remoteDir);
        fixed (byte* pathsPtr = pathsJson)
        fixed (byte* dirPtr = dirBytes)
            return DeserializeBytes(
                NativeMethods.rsterm_sftp_upload_paths_json(
                    (RstermSftpHandle*)raw,
                    pathsPtr,
                    (nuint)pathsJson.Length,
                    dirPtr,
                    (nuint)dirBytes.Length),
                SftpJsonContext.Default.StartedTransferDtoArray);
    });

    public ulong Download(string remotePath, string localDestPath, bool overwrite = false) => WithHandle(raw =>
    {
        var remoteBytes = Encoding.UTF8.GetBytes(remotePath);
        var localBytes = Encoding.UTF8.GetBytes(localDestPath);
        fixed (byte* remotePtr = remoteBytes)
        fixed (byte* localPtr = localBytes)
        {
            var id = NativeMethods.rsterm_sftp_download(
                (RstermSftpHandle*)raw,
                remotePtr,
                (nuint)remoteBytes.Length,
                localPtr,
                (nuint)localBytes.Length, overwrite);
            return id == 0 ? throw VaultClient.ReadError() : id;
        }
    });

    public bool CancelTransfer(ulong transferId) => WithHandle(raw =>
        NativeMethods.rsterm_sftp_cancel_transfer((RstermSftpHandle*)raw, transferId));

    public StartedEditDto EditLocally(string remotePath, string? editorCommand = null) => WithHandle(raw =>
    {
        var remoteBytes = Encoding.UTF8.GetBytes(remotePath);
        var editorBytes = string.IsNullOrWhiteSpace(editorCommand) ? [] : Encoding.UTF8.GetBytes(editorCommand);
        fixed (byte* remotePtr = remoteBytes)
        fixed (byte* editorPtr = editorBytes)
            return DeserializeBytes(
                NativeMethods.rsterm_sftp_edit_locally(
                    (RstermSftpHandle*)raw,
                    remotePtr,
                    (nuint)remoteBytes.Length,
                    editorPtr,
                    (nuint)editorBytes.Length),
                SftpJsonContext.Default.StartedEditDto);
    });

    public void RetryEdit(ulong editId) => WithHandle(raw =>
        NativeMethods.rsterm_sftp_retry_edit((RstermSftpHandle*)raw, editId) ? true : throw VaultClient.ReadError());

    public void StopEdit(ulong editId) => WithHandle(raw =>
        NativeMethods.rsterm_sftp_stop_edit((RstermSftpHandle*)raw, editId) ? true : throw VaultClient.ReadError());

    public bool RespondHostKey(bool trust) => WithHandle(raw =>
        NativeMethods.rsterm_sftp_respond_host_key((RstermSftpHandle*)raw, trust));

    public bool RespondCredential(string? value)
    {
        var bytes = value is null ? [] : Encoding.UTF8.GetBytes(value);
        try
        {
            return WithHandle(raw =>
            {
                fixed (byte* input = bytes)
                    return NativeMethods.rsterm_sftp_respond_credential((RstermSftpHandle*)raw, input, (nuint)bytes.Length, value is not null);
            });
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
    }

    public SftpEventDto[] PollEvents() => WithHandle(raw =>
    {
        var bytes = NativeMethods.rsterm_sftp_poll_events_json((RstermSftpHandle*)raw);
        if (bytes.ptr is null || bytes.len == 0)
            return [];
        try
        {
            return JsonSerializer.Deserialize(VaultClient.AsSpan(bytes), SftpJsonContext.Default.SftpEventDtoArray) ?? [];
        }
        finally
        {
            NativeMethods.rsterm_bytes_free(bytes);
        }
    });

    private static T DeserializeBytes<T>(RstermBytes bytes, JsonTypeInfo<T> typeInfo)
    {
        if (bytes.ptr is null)
            throw VaultClient.ReadError();
        try
        {
            return JsonSerializer.Deserialize(VaultClient.AsSpan(bytes), typeInfo)
                ?? throw new VaultException("The SFTP operation returned an empty response.");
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
