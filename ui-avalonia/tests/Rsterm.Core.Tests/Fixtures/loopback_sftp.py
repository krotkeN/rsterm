from pathlib import Path
import os
import posixpath
import socket
import sys
import threading

repo_root = Path(__file__).resolve().parents[4]
local_vendor = repo_root / "target" / "pass-a2" / "python"
if local_vendor.exists():
    sys.path.insert(0, str(local_vendor))
import paramiko

run_dir = Path(sys.argv[1])
sftp_root = run_dir / "remote_root"
sftp_root.mkdir(parents=True, exist_ok=True)
(sftp_root / "configs").mkdir(exist_ok=True)
(sftp_root / "configs" / "app.conf").write_text("listen = 8080\n", encoding="utf-8")
(sftp_root / "README.md").write_text("# rsterm loopback sftp\n", encoding="utf-8")
(sftp_root / ".env").write_text("MODE=loopback\n", encoding="utf-8")

host_key = paramiko.RSAKey.generate(2048)


def map_path(remote_path: str) -> Path:
    norm = posixpath.normpath("/" + (remote_path or "/").lstrip("/"))
    rel = norm.lstrip("/")
    target = (sftp_root / rel).resolve()
    root_res = sftp_root.resolve()
    if target != root_res and root_res not in target.parents:
        return root_res
    return target


class LocalSftpHandle(paramiko.SFTPHandle):
    def stat(self):
        try:
            return paramiko.SFTPAttributes.from_stat(os.fstat(self.readfile.fileno()))
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)


class LocalSftpServer(paramiko.SFTPServerInterface):
    def canonicalize(self, path):
        if path in ("", "."):
            return "/"
        return posixpath.normpath("/" + path.lstrip("/"))

    def list_folder(self, path):
        local = map_path(path)
        try:
            out = []
            for entry in os.scandir(local):
                attr = paramiko.SFTPAttributes.from_stat(entry.stat())
                attr.filename = entry.name
                out.append(attr)
            return out
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)

    def stat(self, path):
        try:
            return paramiko.SFTPAttributes.from_stat(os.stat(map_path(path)))
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)

    def lstat(self, path):
        try:
            return paramiko.SFTPAttributes.from_stat(os.lstat(map_path(path)))
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)

    def open(self, path, flags, attr):
        local = map_path(path)
        try:
            binary = getattr(os, "O_BINARY", 0)
            fd = os.open(local, flags | binary, 0o666)
            if (flags & os.O_WRONLY) or (flags & os.O_RDWR):
                mode = "r+b" if (flags & os.O_RDWR) else "wb"
            else:
                mode = "rb"
            fobj = os.fdopen(fd, mode)
            handle = LocalSftpHandle(flags)
            handle.filename = str(local)
            handle.readfile = fobj
            handle.writefile = fobj
            return handle
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)

    def remove(self, path):
        try:
            os.remove(map_path(path))
            return paramiko.SFTP_OK
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)

    def rename(self, oldpath, newpath):
        try:
            os.replace(map_path(oldpath), map_path(newpath))
            return paramiko.SFTP_OK
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)

    def posix_rename(self, oldpath, newpath):
        return self.rename(oldpath, newpath)

    def mkdir(self, path, attr):
        try:
            os.mkdir(map_path(path))
            return paramiko.SFTP_OK
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)

    def rmdir(self, path):
        try:
            os.rmdir(map_path(path))
            return paramiko.SFTP_OK
        except OSError as e:
            return paramiko.SFTPServer.convert_errno(e.errno)


def start_echo_server():
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen()
    port = srv.getsockname()[1]

    def loop():
        while True:
            conn, _ = srv.accept()

            def handle(c):
                try:
                    data = c.recv(4096)
                    if data:
                        c.sendall(b"echo:" + data)
                finally:
                    c.close()

            threading.Thread(target=handle, args=(conn,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return port


def bridge(chan, dest_addr):
    try:
        sock = socket.create_connection(dest_addr, timeout=5)
    except OSError:
        chan.close()
        return

    def pump(src, dst):
        try:
            while True:
                data = src.recv(4096)
                if not data:
                    break
                dst.sendall(data)
        except OSError:
            pass
        finally:
            try:
                dst.close()
            except OSError:
                pass

    threading.Thread(target=pump, args=(chan, sock), daemon=True).start()
    threading.Thread(target=pump, args=(sock, chan), daemon=True).start()


class Server(paramiko.ServerInterface):
    def __init__(self):
        self.shell = threading.Event()
        self.direct_targets = {}

    def check_auth_none(self, username):
        return paramiko.AUTH_SUCCESSFUL if username == "ops" else paramiko.AUTH_FAILED

    def get_allowed_auths(self, username):
        return "none"

    def check_channel_request(self, kind, chanid):
        if kind in ("session", "direct-tcpip"):
            return paramiko.OPEN_SUCCEEDED
        return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_direct_tcpip_request(self, chanid, origin, destination):
        self.direct_targets[chanid] = destination
        return paramiko.OPEN_SUCCEEDED

    def check_channel_pty_request(self, channel, term, width, height, pixelwidth, pixelheight, modes):
        return True

    def check_channel_window_change_request(self, channel, width, height, pixelwidth, pixelheight):
        return True

    def check_channel_shell_request(self, channel):
        with (run_dir / "shells.txt").open("a", encoding="ascii") as output:
            output.write("shell\n")
        self.shell.set()
        return True


def handle_shell(channel):
    banner = (
        "\x1b]2;ops@sftp-loopback\x07\x1b]7;file://localhost/\x07"
        "\x1b[92mops@sftp-loopback:/$\x1b[0m "
    )
    channel.sendall(banner.encode("utf-8"))
    buf = bytearray()
    try:
        while data := channel.recv(4096):
            for b in data:
                if b in (10, 13):
                    line = buf.decode("utf-8", errors="replace").strip()
                    buf.clear()
                    if line.startswith("cd "):
                        dest = line[3:].strip()
                        channel.sendall(
                            f"\r\n\x1b]7;file://localhost{dest}\x07\x1b[92mops@sftp-loopback:{dest}$\x1b[0m ".encode("utf-8")
                        )
                    else:
                        channel.sendall(b"\r\n\x1b[92mops@sftp-loopback:/$\x1b[0m ")
                elif b >= 32:
                    buf.append(b)
                    channel.sendall(bytes([b]))
    except (OSError, EOFError, paramiko.SSHException):
        pass


def start_client(client):
    transport = paramiko.Transport(client)
    transport.add_server_key(host_key)
    transport.set_subsystem_handler("sftp", paramiko.SFTPServer, LocalSftpServer)
    protocol = Server()
    try:
        transport.start_server(server=protocol)
        while transport.is_active():
            chan = transport.accept(1)
            if chan is None:
                continue
            if chan.get_name() == "direct-tcpip" or chan.get_id() in protocol.direct_targets:
                dest = protocol.direct_targets.pop(chan.get_id(), None)
                if dest is not None:
                    threading.Thread(target=bridge, args=(chan, dest), daemon=True).start()
            elif protocol.shell.wait(0.2):
                protocol.shell.clear()
                threading.Thread(target=handle_shell, args=(chan,), daemon=True).start()
    except (OSError, EOFError, paramiko.SSHException):
        pass
    finally:
        transport.close()


echo_port = start_echo_server()
(run_dir / "echo_port.txt").write_text(str(echo_port), encoding="ascii")

with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    (run_dir / "port.txt").write_text(str(listener.getsockname()[1]), encoding="ascii")
    while True:
        client, _ = listener.accept()
        threading.Thread(target=start_client, args=(client,), daemon=True).start()
