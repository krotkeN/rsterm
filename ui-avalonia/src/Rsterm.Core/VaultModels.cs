using System.Text.Json;
using System.Text.Json.Serialization;

namespace Rsterm.Core;

public sealed record StringIdResponse(string Id);
public sealed record NumericIdResponse(long Id);
public sealed record ImportReportDto(int Added, int Skipped);

public sealed record HostOverridesDto(
    string? TerminalFontFamily = null,
    float? TerminalFontSize = null,
    string? TerminalTheme = null,
    uint? AccentColor = null);

public sealed record HostDetailDto(
    string Id,
    string Alias,
    string Address,
    string? User,
    ushort Port,
    string Auth,
    string[] IdentityFiles,
    string[] ProxyJump,
    string? JumpHostId,
    bool ForwardAgent,
    long? FolderId,
    string[] FolderPath,
    string[] Tags,
    string? StartupCommand,
    bool HasSecret,
    HostOverridesDto Overrides,
    string SshCommand,
    HostOverridesDto? EffectiveOverrides = null);

public sealed record SaveHostRequest(
    string? Id,
    string Alias,
    string Address,
    string? User,
    ushort Port,
    string Auth,
    string[] IdentityFiles,
    string[] ProxyJump,
    string? JumpHostId,
    bool ForwardAgent,
    string[] FolderPath,
    string[] Tags,
    string? StartupCommand,
    HostOverridesDto Overrides,
    string SecretAction = "keep",
    string? SecretValue = null);

public sealed record FolderDefaultsDto(
    string? DefaultUsername = null,
    ushort? DefaultPort = null,
    string? DefaultAuth = null,
    string? DefaultJumpHostId = null,
    bool? DefaultForwardAgent = null,
    string? DefaultStartupCommand = null,
    HostOverridesDto? DefaultOverrides = null);

public sealed record FolderDefaultsItemDto(
    long FolderId,
    string Name,
    long? ParentId,
    string[] Path,
    FolderDefaultsDto Defaults);

public sealed record ResolveEffectiveHostRequest(
    string? HostId,
    string[] FolderPath,
    string? CandidateJumpHostId = null);

public sealed record InheritedHintDto(string Field, string Folder, string Value);

public sealed record EffectiveHostResolutionDto(
    long? FolderId,
    FolderDefaultsDto InheritedDefaults,
    InheritedHintDto[] Hints,
    string[] DisallowedJumpHostIds,
    string? JumpCycleError);

public sealed record KeychainIdentityDto(
    string Source,
    string? HostId,
    string Label,
    string Detail,
    string Auth,
    string[] IdentityFiles,
    bool HasSecret);

public sealed record KnownHostDto(
    long Id,
    string Address,
    ushort Port,
    string Algorithm,
    string Fingerprint);

public sealed record KeychainSnapshotDto(
    KeychainIdentityDto[] Identities,
    KnownHostDto[] KnownHosts);

public sealed record SaveKnownHostRequest(
    long? Id,
    string Address,
    ushort Port,
    string Algorithm,
    string Fingerprint);

public sealed record SaveSnippetRequest(
    long? Id,
    string Name,
    string Command,
    string[] Tags,
    string Description);

public sealed record SnippetVariableDto(string Name, string? Default);

public sealed record RenderSnippetRequest(string Template, Dictionary<string, string> Values);

public sealed record RenderSnippetResponse(string Rendered);

public sealed record ForwardRuleDto(
    long Id,
    string Name,
    string? HostId,
    string? HostAlias,
    string Kind,
    string BindIp,
    ushort BindPort,
    string? DestinationHost,
    ushort? DestinationPort);

public sealed record SaveForwardRequest(
    long? Id,
    string Name,
    string? HostId,
    string Kind,
    string BindIp,
    ushort BindPort,
    string? DestinationHost,
    ushort? DestinationPort);

public sealed record ThemeOptionDto(
    string Id,
    string Name,
    string Appearance,
    uint Background,
    uint Foreground,
    uint Cursor,
    uint Selection,
    uint[] Ansi);

public sealed class ToolbarVisibilityDto
{
    [JsonPropertyName("show_split_buttons")] public bool ShowSplitButtons { get; set; } = true;
    [JsonPropertyName("show_sftp_toggle")] public bool ShowSftpToggle { get; set; } = true;
    [JsonPropertyName("show_snippets_button")] public bool ShowSnippetsButton { get; set; } = true;
    [JsonPropertyName("show_theme_toggle")] public bool ShowThemeToggle { get; set; } = true;
    [JsonPropertyName("show_status_tunnels_pill")] public bool ShowStatusTunnelsPill { get; set; } = true;
}

public sealed class SidebarModulesDto
{
    [JsonPropertyName("show_keychain")] public bool ShowKeychain { get; set; } = true;
    [JsonPropertyName("show_snippets")] public bool ShowSnippets { get; set; } = true;
    [JsonPropertyName("show_forwards")] public bool ShowForwards { get; set; } = true;
}

public sealed class WorkspaceLayoutSettingsDto
{
    [JsonPropertyName("show_status_bar")] public bool ShowStatusBar { get; set; } = true;
    [JsonPropertyName("show_pane_header")] public bool ShowPaneHeader { get; set; } = true;
    [JsonPropertyName("sftp_dock")] public string SftpDock { get; set; } = "right";
    [JsonPropertyName("active_sidebar_view")] public string ActiveSidebarView { get; set; } = "hosts";
    [JsonPropertyName("toolbar")] public ToolbarVisibilityDto Toolbar { get; set; } = new();
    [JsonPropertyName("sidebar_modules")] public SidebarModulesDto SidebarModules { get; set; } = new();
}

public sealed class AppSettingsDto
{
    [JsonPropertyName("version")] public uint Version { get; set; } = 1;
    [JsonPropertyName("theme")] public string Theme { get; set; } = "dark";
    [JsonPropertyName("follow_system_theme")] public bool? FollowSystemTheme { get; set; }
    [JsonPropertyName("linux_decorations")] public string LinuxDecorations { get; set; } = "automatic";
    [JsonPropertyName("linux_use_desktop_font")] public bool LinuxUseDesktopFont { get; set; } = true;
    public bool UsesSystemTheme(bool linux) => FollowSystemTheme ?? (linux && Theme != "light");
    [JsonPropertyName("terminal_color_scheme")] public string TerminalColorScheme { get; set; } = "follow_app_theme";
    [JsonPropertyName("ui_theme_id")] public string UiThemeId { get; set; } = "rsterm-dark";
    [JsonPropertyName("terminal_theme_id")] public string? TerminalThemeId { get; set; }
    [JsonPropertyName("custom_themes")] public JsonElement[] CustomThemes { get; set; } = [];
    [JsonPropertyName("ui_font_family")] public string UiFontFamily { get; set; } = "Inter";
    [JsonPropertyName("ui_font_size")] public float UiFontSize { get; set; } = 12f;
    [JsonPropertyName("terminal_font_family")] public string TerminalFontFamily { get; set; } = "JetBrains Mono";
    [JsonPropertyName("font_size")] public float FontSize { get; set; } = 14f;
    [JsonPropertyName("terminal_line_height")] public float TerminalLineHeight { get; set; } = 1.25f;
    [JsonPropertyName("terminal_ligatures")] public bool TerminalLigatures { get; set; } = true;
    [JsonPropertyName("cursor_style")] public string CursorStyle { get; set; } = "block";
    [JsonPropertyName("cursor_blink")] public bool CursorBlink { get; set; }
    [JsonPropertyName("scrollback_lines")] public int ScrollbackLines { get; set; } = 10_000;
    [JsonPropertyName("copy_on_select")] public bool CopyOnSelect { get; set; }
    [JsonPropertyName("right_click_paste")] public bool RightClickPaste { get; set; } = true;
    [JsonPropertyName("local_shell_override")] public string LocalShellOverride { get; set; } = "";
    [JsonPropertyName("ctrl_d_behavior")] public string CtrlDBehavior { get; set; } = "split_pane_horizontal";
    [JsonPropertyName("keepalive_seconds")] public ulong KeepaliveSeconds { get; set; } = 30;
    [JsonPropertyName("default_ssh_port")] public ushort DefaultSshPort { get; set; } = 22;
    [JsonPropertyName("sftp_show_hidden")] public bool SftpShowHidden { get; set; }
    [JsonPropertyName("sftp_double_click_action")] public string SftpDoubleClickAction { get; set; } = "download";
    [JsonPropertyName("sftp_editor_command")] public string SftpEditorCommand { get; set; } = "";
    [JsonPropertyName("confirm_close_active_tab")] public bool ConfirmCloseActiveTab { get; set; }
    [JsonPropertyName("osc52_clipboard")] public string Osc52Clipboard { get; set; } = "disabled";
    [JsonPropertyName("osc7_follow_sftp")] public bool Osc7FollowSftp { get; set; } = true;
    [JsonPropertyName("visual_bell")] public bool VisualBell { get; set; } = true;
    [JsonPropertyName("audible_bell")] public bool AudibleBell { get; set; }
    [JsonPropertyName("startup_view")] public string StartupView { get; set; } = "hosts_page";
    [JsonPropertyName("host_navigation_mode")] public string HostNavigationMode { get; set; } = "both";
    [JsonPropertyName("hosts_page_layout")] public string HostsPageLayout { get; set; } = "grid";
    [JsonPropertyName("hosts_page_sort")] public string HostsPageSort { get; set; } = "name";
    [JsonPropertyName("sidebar_width")] public float? SidebarWidth { get; set; }
    [JsonPropertyName("sidebar_open")] public bool SidebarOpen { get; set; } = true;
    [JsonPropertyName("sftp_pane_size")] public float? SftpPaneSize { get; set; }
    [JsonPropertyName("sftp_open")] public bool SftpOpen { get; set; } = true;
    [JsonPropertyName("workspace")] public WorkspaceLayoutSettingsDto Workspace { get; set; } = new();
}

public sealed record SettingsBundleDto(AppSettingsDto Settings, ThemeOptionDto[] AvailableThemes, bool StartsOnHostsPage = true);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(StringIdResponse))]
[JsonSerializable(typeof(NumericIdResponse))]
[JsonSerializable(typeof(ImportReportDto))]
[JsonSerializable(typeof(HostDetailDto))]
[JsonSerializable(typeof(SaveHostRequest))]
[JsonSerializable(typeof(FolderDefaultsDto))]
[JsonSerializable(typeof(FolderDefaultsItemDto[]))]
[JsonSerializable(typeof(ResolveEffectiveHostRequest))]
[JsonSerializable(typeof(EffectiveHostResolutionDto))]
[JsonSerializable(typeof(KeychainSnapshotDto))]
[JsonSerializable(typeof(SaveKnownHostRequest))]
[JsonSerializable(typeof(SaveSnippetRequest))]
[JsonSerializable(typeof(SnippetVariableDto[]))]
[JsonSerializable(typeof(RenderSnippetRequest))]
[JsonSerializable(typeof(RenderSnippetResponse))]
[JsonSerializable(typeof(ForwardRuleDto[]))]
[JsonSerializable(typeof(SaveForwardRequest))]
[JsonSerializable(typeof(AppSettingsDto))]
[JsonSerializable(typeof(SettingsBundleDto))]
internal partial class VaultCrudJsonContext : JsonSerializerContext;
