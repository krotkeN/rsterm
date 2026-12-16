from pathlib import Path
import socket
import sys
import threading

repo_root = Path(__file__).resolve().parents[4]
local_vendor = repo_root / "target" / "pass-a2" / "python"
if local_vendor.exists():
    sys.path.insert(0, str(local_vendor))
import paramiko

run_dir = Path(sys.argv[1])
run_dir.mkdir(parents=True, exist_ok=True)
auth_keys_path = run_dir / "authorized_keys"
auth_keys_lock = threading.Lock()
host_key = paramiko.RSAKey.generate(2048)

PASSWORD = "secret-a5"
USERNAME = "ops"


def load_authorized_lines():
    if not auth_keys_path.exists():
        return []
    return [line.strip() for line in auth_keys_path.read_text(encoding="utf-8").splitlines() if line.strip()]


class CopyIdServer(paramiko.ServerInterface):
    def __init__(self):
        self.exec_event = threading.Event()
        self.exec_command = ""

    def check_auth_password(self, username, password):
        if username == USERNAME and password == PASSWORD:
            return paramiko.AUTH_SUCCESSFUL
        return paramiko.AUTH_FAILED

    def check_auth_publickey(self, username, key):
        if username != USERNAME:
            return paramiko.AUTH_FAILED
        key_body = f"{key.get_name()} {key.get_base64()}"
        with auth_keys_lock:
            for line in load_authorized_lines():
                parts = line.split()
                if len(parts) >= 2 and f"{parts[0]} {parts[1]}" == key_body:
                    return paramiko.AUTH_SUCCESSFUL
        return paramiko.AUTH_FAILED

    def get_allowed_auths(self, username):
        return "publickey,password"

    def check_channel_request(self, kind, chanid):
        if kind == "session":
            return paramiko.OPEN_SUCCEEDED
        return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_exec_request(self, channel, command):
        self.exec_command = command.decode("utf-8", errors="replace")
        self.exec_event.set()
        return True


def handle_exec(channel, command):
    try:
        chunks = []
        channel.settimeout(5.0)
        while True:
            try:
                data = channel.recv(4096)
            except socket.timeout:
                break
            if not data:
                break
            chunks.append(data)
        key_line = b"".join(chunks).decode("utf-8", errors="replace").strip()
        parts = key_line.split()
        if "authorized_keys" not in command or len(parts) < 2:
            channel.sendall_stderr(b"invalid ssh-copy-id payload\n")
            channel.send_exit_status(1)
            return
        key_body = f"{parts[0]} {parts[1]}"
        with auth_keys_lock:
            lines = load_authorized_lines()
            exists = any(
                len(line.split()) >= 2 and f"{line.split()[0]} {line.split()[1]}" == key_body
                for line in lines
            )
            if exists:
                channel.sendall(b"RSTERM_KEY_ALREADY_PRESENT\n")
            else:
                lines.append(key_line)
                auth_keys_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
                channel.sendall(b"RSTERM_KEY_ADDED\n")
        channel.send_exit_status(0)
    except Exception as exc:
        try:
            channel.sendall_stderr(f"{exc}\n".encode("utf-8"))
            channel.send_exit_status(1)
        except Exception:
            pass
    finally:
        try:
            channel.shutdown_write()
        except Exception:
            pass
        channel.close()


def start_client(client):
    transport = paramiko.Transport(client)
    transport.add_server_key(host_key)
    protocol = CopyIdServer()
    try:
        transport.start_server(server=protocol)
        while transport.is_active():
            chan = transport.accept(1)
            if chan is None:
                continue
            if protocol.exec_event.wait(2.0):
                cmd = protocol.exec_command
                protocol.exec_event.clear()
                threading.Thread(target=handle_exec, args=(chan, cmd), daemon=True).start()
    except (OSError, EOFError, paramiko.SSHException):
        pass
    finally:
        transport.close()


with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    (run_dir / "port.txt").write_text(str(listener.getsockname()[1]), encoding="ascii")
    while True:
        client, _ = listener.accept()
        threading.Thread(target=start_client, args=(client,), daemon=True).start()
