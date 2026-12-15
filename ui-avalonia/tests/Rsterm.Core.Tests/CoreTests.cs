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

    private sealed class TemporaryVault : IDisposable
    {
        public string Path { get; } = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"rsterm-a2-test-{Guid.NewGuid():N}.sqlite3");
        public void Dispose() => File.Delete(Path);
    }
}
