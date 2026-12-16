using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using Rsterm.Core.Interop;
using Xunit;

namespace Rsterm.Core.Tests;

public sealed class CoreTests
{
    [StructLayout(LayoutKind.Sequential)]
    private struct CellAlignment { public byte Prefix; public RstermCell Cell; }
    [StructLayout(LayoutKind.Sequential)]
    private struct HeaderAlignment { public byte Prefix; public RstermGridHeader Header; }

    [Fact]
    public void GridAbiMatchesRustCLayout()
    {
        Assert.Equal(16, Marshal.SizeOf<RstermCell>());
        Assert.Equal(4, Marshal.OffsetOf<CellAlignment>(nameof(CellAlignment.Cell)).ToInt32());
        Assert.Equal(4, Marshal.OffsetOf<RstermCell>(nameof(RstermCell.fg_rgba)).ToInt32());
        Assert.Equal(8, Marshal.OffsetOf<RstermCell>(nameof(RstermCell.bg_rgba)).ToInt32());
        Assert.Equal(12, Marshal.OffsetOf<RstermCell>(nameof(RstermCell.flags)).ToInt32());
        Assert.Equal(32, Marshal.SizeOf<RstermGridHeader>());
        Assert.Equal(8, Marshal.OffsetOf<HeaderAlignment>(nameof(HeaderAlignment.Header)).ToInt32());
        Assert.Equal(8, Marshal.OffsetOf<RstermGridHeader>(nameof(RstermGridHeader.cols)).ToInt32());
        Assert.Equal(16, Marshal.OffsetOf<RstermGridHeader>(nameof(RstermGridHeader.cursor_shape)).ToInt32());
        Assert.Equal(20, Marshal.OffsetOf<RstermGridHeader>(nameof(RstermGridHeader.display_offset)).ToInt32());
        Assert.Equal(24, Marshal.OffsetOf<RstermGridHeader>(nameof(RstermGridHeader.total_lines)).ToInt32());
        Assert.Equal(28, Marshal.OffsetOf<RstermGridHeader>(nameof(RstermGridHeader.mouse_mode)).ToInt32());
    }

    [Fact]
    public void TerminalGeometryUsesPixelAlignedQuadsForFullUnicodeRange()
    {
        var junction = SessionClient.CellGeometry('╬', 9, 21);
        Assert.NotEmpty(junction);
        Assert.All(junction, quad =>
        {
            Assert.Equal(MathF.Round(quad.x), quad.x);
            Assert.Equal(MathF.Round(quad.y), quad.y);
            Assert.InRange(quad.x + quad.width, 1, 9);
            Assert.InRange(quad.y + quad.height, 1, 21);
        });
        Assert.Equal(0.5f, Assert.Single(SessionClient.CellGeometry('▒', 9, 21)).alpha);
        Assert.Empty(SessionClient.CellGeometry('A', 9, 21));
    }

    [Fact]
    public void VaultSeedsListsAndPersistsPinsAndFont()
    {
        using var temp = new TemporaryVault();
        string id;
        using (var vault = VaultClient.Open(temp.Path))
        {
            Assert.Empty(vault.ListHosts().Hosts);
            vault.SeedDemoHosts();
            var snapshot = vault.ListHosts();
            Assert.Equal(12, snapshot.Hosts.Length);
            Assert.Equal(3, snapshot.Folders.Length);
            var host = Assert.Single(snapshot.Hosts, host => host.Alias == "Container node");
            Assert.Equal("Edge relay", host.JumpHostLabel);
            Assert.False(host.Pinned);
            id = host.Id;
            vault.SetPinned(id, true);
            vault.SetTerminalFontSize(18);
        }

        using var reopened = VaultClient.Open(temp.Path);
        var saved = Assert.Single(reopened.ListHosts().Hosts, host => host.Id == id);
        Assert.True(saved.Pinned);
        Assert.NotNull(saved.PinnedAtMs);
        Assert.Equal(18f, reopened.GetTerminalFontSize());
        reopened.SetPinned(id, false);
        Assert.False(Assert.Single(reopened.ListHosts().Hosts, host => host.Id == id).Pinned);
    }

    [Fact]
    public void SplitTreeCollapsesBranchesAndBroadcastsOnlyToConnectedPanes()
    {
        var first = new object();
        var second = new object();
        var third = new object();
        var tree = new SplitTree<object>(first);
        tree.SetBroadcast(true);
        Assert.False(tree.Broadcast);
        tree.Split(second, SplitAxis.Horizontal);
        Assert.Equal(second, tree.Active);
        var branch = Assert.IsType<SplitTree<object>.Branch>(tree.Root);
        branch.Fraction = 0.62;
        tree.Split(third, SplitAxis.Vertical);
        Assert.Equal(0.62, Assert.IsType<SplitTree<object>.Branch>(tree.Root).Fraction);
        tree.SetBroadcast(true);
        Assert.Equal(new[] { first, third }, tree.InputTargets(pane => pane != second));
        Assert.True(tree.Close(third));
        Assert.True(tree.Close(second));
        Assert.False(tree.Broadcast);
        Assert.Same(first, tree.Active);
        Assert.False(tree.Close(first));
        Assert.Empty(tree.InputTargets(static _ => false));
    }

    [Theory]
    [InlineData("up", null, TerminalModifiers.None, false, "[A")]
    [InlineData("up", null, TerminalModifiers.None, true, "OA")]
    [InlineData("left", null, TerminalModifiers.Control, false, "[1;5D")]
    [InlineData("c", null, TerminalModifiers.Control, false, "")]
    [InlineData("q", "€", TerminalModifiers.Control | TerminalModifiers.Alt, false, "€")]
    [InlineData("f5", null, TerminalModifiers.None, false, "[15~")]
    public void KeysUseTheNativeVtEncoder(string name, string? composed, TerminalModifiers modifiers, bool appCursor, string expected) =>
        Assert.Equal(expected, Encoding.UTF8.GetString(SessionClient.EncodeKey(name, composed, modifiers, appCursor)));

    [Fact]
    public async Task RefusedLoopbackReturnsRedactedTraceAndAllowsRetry()
    {
        using var temp = new TemporaryVault();
        using var vault = VaultClient.Open(temp.Path);
        using var reserved = new Socket(AddressFamily.InterNetwork, SocketType.Stream, ProtocolType.Tcp);
        reserved.Bind(new IPEndPoint(IPAddress.Loopback, 0));
        var port = ((IPEndPoint)reserved.LocalEndPoint!).Port;
        const string marker = "dont-leak-test-marker";
        using var session = vault.ConnectAdhoc($"token={marker}@127.0.0.1:{port}");
        for (var attempt = 0; attempt < 2; attempt++)
        {
            var sawConnecting = false;
            SessionEvent? failure = null;
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            while (failure is null && !timeout.IsCancellationRequested)
            {
                var events = session.PollEvents();
                sawConnecting |= events.Any(item => item.Kind == "connecting");
                failure = events.FirstOrDefault(item => item.Kind == "error");
                if (failure is null)
                    await Task.Delay(20, timeout.Token);
            }
            Assert.True(sawConnecting);
            Assert.NotNull(failure);
            Assert.Contains("[REDACTED]", failure.Trace);
            Assert.Contains("127.0.0.1", failure.Trace);
            Assert.DoesNotContain(marker, failure.Trace);
            Assert.DoesNotContain(marker, failure.Message);
            if (attempt == 0)
                Assert.True(session.Reconnect());
        }
    }

    [Fact]
    public void HostCrudFolderInheritanceCyclesImportSnippetsForwardsAndSettingsRoundTrip()
    {
        using var temp = new TemporaryVault();
        using var vault = VaultClient.Open(temp.Path);

        // 1. Host create + detail (secret stored in OS store, never returned in JSON) + edit + duplicate + delete.
        var bastionId = vault.SaveHost(new SaveHostRequest(
            Id: null,
            Alias: "Edge Bastion",
            Address: "bastion.example.lan",
            User: "ops",
            Port: 22,
            Auth: "password",
            IdentityFiles: [],
            ProxyJump: [],
            JumpHostId: null,
            ForwardAgent: true,
            FolderPath: ["Prod"],
            Tags: ["edge", "core"],
            StartupCommand: "uptime",
            Overrides: new HostOverridesDto(AccentColor: 0xef4444),
            SecretAction: "set",
            SecretValue: "pass-a3a-test-secret"));
        var detail = vault.GetHost(bastionId);
        Assert.Equal("Edge Bastion", detail.Alias);
        Assert.Equal("password", detail.Auth);
        Assert.True(detail.ForwardAgent);
        Assert.True(detail.HasSecret);
        Assert.Equal((uint?)0xef4444, detail.Overrides.AccentColor);
        Assert.Contains("bastion.example.lan", detail.SshCommand);

        var appId = vault.SaveHost(new SaveHostRequest(
            Id: null,
            Alias: "Prod API",
            Address: "api.prod.lan",
            User: null,
            Port: 22,
            Auth: "agent",
            IdentityFiles: [],
            ProxyJump: [],
            JumpHostId: bastionId,
            ForwardAgent: false,
            FolderPath: ["Prod"],
            Tags: ["api"],
            StartupCommand: null,
            Overrides: new HostOverridesDto()));

        // 2. Folder defaults + live effective host resolution + cycle rejection.
        var folders = vault.ListFolderDefaults();
        var prod = Assert.Single(folders, f => f.Name == "Prod");
        vault.SaveFolderDefaults(prod.FolderId, new FolderDefaultsDto(
            DefaultUsername: "deploy",
            DefaultPort: 2222,
            DefaultAuth: "key",
            DefaultJumpHostId: bastionId,
            DefaultStartupCommand: "tmux new -A -s prod"));

        var resolved = vault.ResolveEffectiveHost(new ResolveEffectiveHostRequest(bastionId, ["Prod"], appId));
        Assert.Contains(resolved.Hints, h => h.Field == "username" && h.Value == "deploy" && h.Folder == "Prod");
        Assert.Contains(bastionId, resolved.DisallowedJumpHostIds);
        Assert.Contains(appId, resolved.DisallowedJumpHostIds);
        Assert.NotNull(resolved.JumpCycleError);

        // Attempting to save a cycle fails cleanly via VaultException.
        Assert.Throws<VaultException>(() => vault.SaveHost(new SaveHostRequest(
            Id: bastionId,
            Alias: "Edge Bastion",
            Address: "bastion.example.lan",
            User: "ops",
            Port: 22,
            Auth: "agent",
            IdentityFiles: [],
            ProxyJump: [],
            JumpHostId: appId,
            ForwardAgent: true,
            FolderPath: ["Prod"],
            Tags: ["edge"],
            StartupCommand: null,
            Overrides: new HostOverridesDto())));

        var dupId = vault.DuplicateHost(appId);
        Assert.NotEqual(appId, dupId);
        vault.DeleteHost(dupId);
        Assert.DoesNotContain(vault.ListHosts().Hosts, h => h.Id == dupId);

        // 3. SSH config import preserving ProxyJump + ForwardAgent.
        var sshConfigPath = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"rsterm-sshcfg-{Guid.NewGuid():N}");
        try
        {
            File.WriteAllText(sshConfigPath, """
                Host gw
                    HostName gw.lan
                    User ops
                    ForwardAgent yes

                Host internal-db
                    HostName 10.0.0.12
                    User dba
                    ProxyJump gw
                """);
            var report = vault.ImportSshConfig(sshConfigPath);
            Assert.Equal(2, report.Added);
            var hosts = vault.ListHosts().Hosts;
            var db = Assert.Single(hosts, h => h.Alias == "internal-db");
            Assert.Equal("gw", db.JumpHostLabel);
            Assert.True(Assert.Single(hosts, h => h.Alias == "gw").ForwardAgent);
        }
        finally
        {
            if (File.Exists(sshConfigPath))
                File.Delete(sshConfigPath);
        }

        // 4. Parameterized snippets + CRUD.
        var snippetId = vault.SaveSnippet(new SaveSnippetRequest(
            Id: null,
            Name: "Restart service",
            Command: "systemctl restart {{service:nginx}} && journalctl -u {{service}} -n {{lines:50}}",
            Tags: ["ops"],
            Description: "Restart and inspect logs"));
        Assert.Contains(vault.ListSnippets(), s => s.Id == snippetId && s.Name == "Restart service");
        var vars = VaultClient.ParseSnippetVariables("systemctl restart {{service:nginx}} -n {{lines}}");
        Assert.Equal(2, vars.Length);
        Assert.Equal("service", vars[0].Name);
        Assert.Equal("nginx", vars[0].Default);
        var rendered = VaultClient.RenderSnippetTemplate(
            "systemctl restart {{service:nginx}} -n {{lines}}",
            new Dictionary<string, string> { ["service"] = "caddy", ["lines"] = "40" });
        Assert.Equal("systemctl restart caddy -n 40", rendered);
        vault.DeleteSnippet(snippetId);

        // 5. Keychain known_hosts + port forwards CRUD.
        var khId = vault.SaveKnownHost(new SaveKnownHostRequest(null, "bastion.example.lan", 22, "ssh-ed25519", "SHA256:abc123"));
        Assert.Contains(vault.ListKeychain().KnownHosts, k => k.Id == khId);
        vault.DeleteKnownHost(khId);

        var fwdId = vault.SaveForward(new SaveForwardRequest(null, "DB Tunnel", appId, "local", "127.0.0.1", 15432, "127.0.0.1", 5432));
        Assert.Contains(vault.ListForwards(), f => f.Id == fwdId && f.HostAlias == "Prod API");
        vault.DeleteForward(fwdId);

        // 6. Settings persistence + secret-free export/import.
        var bundle = vault.GetSettings();
        Assert.True(bundle.AvailableThemes.Length >= 8);
        bundle.Settings.Theme = "light";
        bundle.Settings.UiThemeId = "rsterm-light";
        bundle.Settings.FontSize = 16;
        bundle.Settings.ScrollbackLines = 25_000;
        vault.SaveSettings(bundle.Settings);
        Assert.Equal(VaultTheme.Light, vault.GetTheme());
        Assert.Equal(16f, vault.GetTerminalFontSize());
        var exported = vault.ExportSettingsJson();
        Assert.DoesNotContain("pass-a3a-test-secret", exported);
        vault.ImportSettingsJson(exported);
        Assert.Equal(25_000, vault.GetSettings().Settings.ScrollbackLines);

        // Clean up host secret from OS test credential namespace.
        vault.ClearHostSecret(bastionId);
        vault.DeleteHost(bastionId);
    }

    [Fact]
    public void NavigationHistoryStepsBackAndForwardCleanly()
    {
        var history = new NavigationHistory<VaultSection>();
        var current = VaultSection.Hosts;
        history.Visit(current, VaultSection.Keychain);
        current = VaultSection.Keychain;
        history.Visit(current, VaultSection.Snippets);
        current = VaultSection.Snippets;
        Assert.True(history.CanGoBack);
        Assert.False(history.CanGoForward);

        current = history.StepBack(current)!.Value;
        Assert.Equal(VaultSection.Keychain, current);
        current = history.StepBack(current)!.Value;
        Assert.Equal(VaultSection.Hosts, current);
        Assert.Null(history.StepBack(current));

        current = history.StepForward(current)!.Value;
        Assert.Equal(VaultSection.Keychain, current);
        history.Visit(current, VaultSection.Forwards);
        Assert.False(history.CanGoForward);
    }

    [Fact]
    public void SftpHelpersSortCompactBreadcrumbsAndFormatCleanly()
    {
        var entries = new[]
        {
            new SftpEntryDto("zebra.txt", "/zebra.txt", "file", null, 200, 420, "rw-r--r--", 100, false),
            new SftpEntryDto(".env", "/.env", "file", null, 50, 384, "rw-------", 300, true),
            new SftpEntryDto("alpha", "/alpha", "directory", null, 0, 493, "rwxr-xr-x", 200, false),
            new SftpEntryDto("beta.txt", "/beta.txt", "file", null, 500, 420, "rw-r--r--", 150, false),
        };

        var visibleByName = SftpHelpers.SortEntries(entries, SftpSortColumn.Name, descending: false, showHidden: false);
        Assert.Equal(["alpha", "beta.txt", "zebra.txt"], visibleByName.Select(e => e.Name).ToArray());

        var allBySizeDesc = SftpHelpers.SortEntries(entries, SftpSortColumn.Size, descending: true, showHidden: true);
        Assert.Equal(["alpha", "beta.txt", "zebra.txt", ".env"], allBySizeDesc.Select(e => e.Name).ToArray());

        var crumbs = SftpHelpers.CompactRemoteBreadcrumbs("/var/lib/docker/volumes/app/data", maxSegments: 4);
        Assert.Equal(4, crumbs.Length);
        Assert.Equal("/", crumbs[0].Label);
        Assert.True(crumbs[1].IsEllipsis);
        Assert.Equal("app", crumbs[2].Label);
        Assert.Equal("data", crumbs[3].Label);

        Assert.Equal("/srv/app", SftpHelpers.JoinRemotePath("/srv", "app"));
        Assert.Equal("/srv", SftpHelpers.ParentRemotePath("/srv/app"));
        Assert.Equal("/", SftpHelpers.ParentRemotePath("/srv"));
        Assert.Equal("1.5 KB", SftpHelpers.FormatSize(1500));
    }

    [Fact]
    public async Task LoopbackSftpUploadDownloadEditOnSaveAndLivePortForwardWorkOverFfi()
    {
        var repoRoot = FindRepoRoot();
        var script = System.IO.Path.Combine(repoRoot, "target", "pass-a3b", "loopback_sftp.py");
        Assert.True(File.Exists(script), $"Missing loopback SFTP fixture at {script}");

        var runDir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"rsterm-a3b-test-{Guid.NewGuid():N}");
        Directory.CreateDirectory(runDir);
        using var temp = new TemporaryVault();
        System.Diagnostics.Process? fixture = null;
        var prevSkip = Environment.GetEnvironmentVariable("RSTERM_SKIP_EDITOR_LAUNCH");
        Environment.SetEnvironmentVariable("RSTERM_SKIP_EDITOR_LAUNCH", "1");
        try
        {
            fixture = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo
            {
                FileName = "python",
                ArgumentList = { script, runDir },
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
            });
            Assert.NotNull(fixture);
            var portFile = System.IO.Path.Combine(runDir, "port.txt");
            var echoPortFile = System.IO.Path.Combine(runDir, "echo_port.txt");
            var deadline = DateTime.UtcNow.AddSeconds(10);
            while ((!File.Exists(portFile) || !File.Exists(echoPortFile)) && DateTime.UtcNow < deadline)
                await Task.Delay(50);
            var sshPort = int.Parse(File.ReadAllText(portFile).Trim());
            var echoPort = ushort.Parse(File.ReadAllText(echoPortFile).Trim());

            using var vault = VaultClient.Open(temp.Path);
            using var session = vault.ConnectAdhoc($"ops@127.0.0.1:{sshPort}");
            var connected = false;
            var connectDeadline = DateTime.UtcNow.AddSeconds(12);
            while (!connected && DateTime.UtcNow < connectDeadline)
            {
                foreach (var ev in session.PollEvents())
                {
                    if (ev.Kind == "hostKeyPrompt")
                        Assert.True(session.RespondHostKey(true));
                    else if (ev.Kind == "connected")
                        connected = true;
                    else if (ev.Kind == "error")
                        Assert.Fail($"Loopback SSH failed: {ev.Message}\n{ev.Trace}");
                }
                if (!connected)
                    await Task.Delay(25);
            }
            Assert.True(connected);

            // 1. Live SFTP list, mkdir, rename, recursive upload, download, delete.
            using var sftp = session.OpenSftp();
            var rootListing = sftp.ListDir();
            Assert.Equal("/", rootListing.Path);
            Assert.Contains(rootListing.Entries, e => e.Name == "configs" && e.IsDirectory);
            Assert.Contains(rootListing.Entries, e => e.Name == "README.md" && !e.IsDirectory);

            sftp.Mkdir("/created-dir");
            sftp.Rename("/created-dir", "/renamed-dir");
            Assert.Contains(sftp.ListDir("/").Entries, e => e.Name == "renamed-dir" && e.IsDirectory);

            // Recursive folder upload
            var localUploadDir = System.IO.Path.Combine(runDir, "upload-tree");
            Directory.CreateDirectory(System.IO.Path.Combine(localUploadDir, "nested"));
            File.WriteAllText(System.IO.Path.Combine(localUploadDir, "nested", "hello.txt"), "hello-from-upload");
            var started = sftp.UploadPaths([localUploadDir], "/renamed-dir");
            Assert.Single(started);
            await WaitTransferCompletedAsync(sftp, started[0].Id);

            var nestedListing = sftp.ListDir("/renamed-dir/upload-tree/nested");
            Assert.Contains(nestedListing.Entries, e => e.Name == "hello.txt");

            // Chunked download
            var downloadedPath = System.IO.Path.Combine(runDir, "downloaded.txt");
            var dlId = sftp.Download("/renamed-dir/upload-tree/nested/hello.txt", downloadedPath);
            await WaitTransferCompletedAsync(sftp, dlId);
            Assert.Equal("hello-from-upload", File.ReadAllText(downloadedPath));

            // 2. Edit-on-Save auto-upload after 250ms debounce
            var edit = sftp.EditLocally("/configs/app.conf");
            Assert.True(File.Exists(edit.LocalPath));
            File.WriteAllText(edit.LocalPath, "listen = 9090\n");
            var uploaded = false;
            var editDeadline = DateTime.UtcNow.AddSeconds(8);
            while (!uploaded && DateTime.UtcNow < editDeadline)
            {
                foreach (var ev in sftp.PollEvents())
                {
                    if (ev.Kind == "editStatus" && ev.EditId == edit.EditId && ev.Status == "uploaded")
                        uploaded = true;
                }
                if (!uploaded)
                    await Task.Delay(50);
            }
            Assert.True(uploaded, "Edit-on-Save did not auto-upload modified file");
            Assert.Equal("listen = 9090\n", File.ReadAllText(System.IO.Path.Combine(runDir, "remote_root", "configs", "app.conf")));
            sftp.StopEdit(edit.EditId);

            // Recursive delete cleanup
            sftp.Delete("/renamed-dir", recursive: true);
            Assert.DoesNotContain(sftp.ListDir("/").Entries, e => e.Name == "renamed-dir");

            // 3. Live Local (-L) port forward start, echo round-trip, and stop.
            var startedFwd = session.StartForward(new StartForwardRequest(
                "Echo Tunnel", "local", "127.0.0.1", 0, "127.0.0.1", echoPort));
            string? boundAddr = null;
            var fwdDeadline = DateTime.UtcNow.AddSeconds(5);
            while (boundAddr is null && DateTime.UtcNow < fwdDeadline)
            {
                var active = session.ListActiveForwards().FirstOrDefault(f => f.Id == startedFwd.Id);
                if (active?.State == "active" && active.BoundAddress is not null)
                    boundAddr = active.BoundAddress;
                else
                    await Task.Delay(30);
            }
            Assert.NotNull(boundAddr);
            var localPort = int.Parse(boundAddr![(boundAddr.LastIndexOf(':') + 1)..]);
            using (var tcp = new TcpClient())
            {
                await tcp.ConnectAsync(IPAddress.Loopback, localPort);
                using var stream = tcp.GetStream();
                var payload = Encoding.UTF8.GetBytes("hello-tunnel");
                await stream.WriteAsync(payload);
                var buf = new byte[64];
                var n = await stream.ReadAsync(buf);
                Assert.Equal("echo:hello-tunnel", Encoding.UTF8.GetString(buf, 0, n));
            }
            Assert.True(session.StopForward(startedFwd.Id));
            Assert.Empty(session.ListActiveForwards());
        }
        finally
        {
            Environment.SetEnvironmentVariable("RSTERM_SKIP_EDITOR_LAUNCH", prevSkip);
            if (fixture is { HasExited: false })
                fixture.Kill(entireProcessTree: true);
            try { Directory.Delete(runDir, recursive: true); } catch { }
        }
    }

    private static async Task WaitTransferCompletedAsync(SftpClient sftp, ulong id)
    {
        var deadline = DateTime.UtcNow.AddSeconds(10);
        while (DateTime.UtcNow < deadline)
        {
            foreach (var ev in sftp.PollEvents())
            {
                if (ev.Kind == "transferProgress" && ev.Id == id)
                {
                    if (ev.Status == "completed")
                        return;
                    if (ev.Status is "failed" or "cancelled")
                        Assert.Fail($"Transfer {id} ended with {ev.Status}: {ev.Error}");
                }
            }
            await Task.Delay(30);
        }
        Assert.Fail($"Transfer {id} timed out.");
    }

    private static string FindRepoRoot()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null)
        {
            if (File.Exists(System.IO.Path.Combine(dir.FullName, "Cargo.toml")) &&
                Directory.Exists(System.IO.Path.Combine(dir.FullName, "ui-avalonia")))
                return dir.FullName;
            dir = dir.Parent;
        }
        throw new DirectoryNotFoundException("Could not locate repository root.");
    }

    private sealed class TemporaryVault : IDisposable
    {
        public string Path { get; } = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"rsterm-a2-test-{Guid.NewGuid():N}.sqlite3");
        public void Dispose() => File.Delete(Path);
    }
}
