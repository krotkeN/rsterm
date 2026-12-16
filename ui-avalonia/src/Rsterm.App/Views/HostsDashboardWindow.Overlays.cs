using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;
using Avalonia.Styling;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class HostsDashboardWindow
{
    private readonly NavigationHistory<VaultSection> sectionHistory = new();
    private VaultSection activeSection = VaultSection.Hosts;
    private SettingsBundleDto? cachedSettings;
    private bool useSystemTheme;
    private TerminalWorkspace? snippetTargetWorkspace;

    private void InitializePassA3a()
    {
        AddHandler(HostCard.ActionRequestedEvent, HostActionRequested);
        PointerPressed += OnWindowPointerPressed;

        HostEditorOverlay.Cancelled += () => HostEditorOverlay.IsVisible = false;
        HostEditorOverlay.Saved += async _ =>
        {
            HostEditorOverlay.IsVisible = false;
            StatusFeedback.Text = "Saved host to encrypted vault.";
            await ReloadDashboardAndSubViewsAsync();
            NotifyVaultMutatedForAutoSync();
        };
        HostEditorOverlay.Deleted += async _ =>
        {
            HostEditorOverlay.IsVisible = false;
            StatusFeedback.Text = "Deleted host.";
            await ReloadDashboardAndSubViewsAsync();
            NotifyVaultMutatedForAutoSync();
        };

        FolderEditorOverlay.Cancelled += () => FolderEditorOverlay.IsVisible = false;
        FolderEditorOverlay.Saved += async () =>
        {
            FolderEditorOverlay.IsVisible = false;
            StatusFeedback.Text = "Saved folder defaults.";
            await ReloadDashboardAndSubViewsAsync();
            NotifyVaultMutatedForAutoSync();
        };

        PaletteOverlay.Closed += CloseCommandPalette;
        PaletteOverlay.Executed += ExecutePaletteAction;

        SnippetPromptOverlay.Cancelled += () =>
        {
            SnippetPromptOverlay.IsVisible = false;
            snippetTargetWorkspace?.FocusTerminal();
        };
        SnippetPromptOverlay.Submitted += (rendered, execute) =>
        {
            SnippetPromptOverlay.IsVisible = false;
            DispatchResolvedSnippet(rendered, execute);
        };

        SettingsOverlay.Closed += () => SettingsOverlay.IsVisible = false;
        SettingsOverlay.SettingsSaved += ApplySettingsLive;

        KeychainSectionPanel.EditHostRequested += OpenEditHostById;
        KeychainSectionPanel.VaultMutated += async () =>
        {
            await ReloadDashboardAndSubViewsAsync();
            NotifyVaultMutatedForAutoSync();
        };
        SnippetsSectionPanel.RunRequested += snippet => TriggerSnippet(snippet, activeTerminal ?? lastTerminal);
        SnippetsSectionPanel.SnippetsChanged += () =>
        {
            SyncSnippetsToTerminals();
            NotifyVaultMutatedForAutoSync();
        };
        ForwardsSectionPanel.ResolveLiveTunnel = FindLiveTunnelForRule;
        ForwardsSectionPanel.ToggleLiveRequested += ToggleLiveTunnelForRule;
        ForwardsSectionPanel.ForwardsChanged += NotifyVaultMutatedForAutoSync;

        var shortcut = OperatingSystem.IsMacOS() ? KeyModifiers.Meta : KeyModifiers.Control;
        AddShortcut(Key.OemComma, shortcut, () => OpenSettings());
        AddShortcut(Key.Left, KeyModifiers.Alt, NavigateVaultBack);
        AddShortcut(Key.Right, KeyModifiers.Alt, NavigateVaultForward);
    }

    private void OnWindowPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        if (activeTerminal is not null || AnyOverlayVisible())
            return;
        var props = e.GetCurrentPoint(this).Properties;
        if (props.IsXButton1Pressed)
        {
            NavigateVaultBack();
            e.Handled = true;
        }
        else if (props.IsXButton2Pressed)
        {
            NavigateVaultForward();
            e.Handled = true;
        }
    }

    private bool AnyOverlayVisible() =>
        HostEditorOverlay.IsVisible || FolderEditorOverlay.IsVisible ||
        PaletteOverlay.IsVisible || SnippetPromptOverlay.IsVisible || SettingsOverlay.IsVisible;

    private void NavigateVaultSection(VaultSection next, bool recordHistory = true)
    {
        ShowHosts();
        if (recordHistory)
            sectionHistory.Visit(activeSection, next);
        activeSection = next;

        NavHosts.Classes.Set("selected", next == VaultSection.Hosts);
        NavSftp.Classes.Set("selected", next == VaultSection.Sftp);
        NavKeychain.Classes.Set("selected", next == VaultSection.Keychain);
        NavForwards.Classes.Set("selected", next == VaultSection.Forwards);
        NavSnippets.Classes.Set("selected", next == VaultSection.Snippets);
        HostsTab.Classes.Set("selected", activeTerminal is null && next != VaultSection.Sftp);
        SftpTab.Classes.Set("selected", activeTerminal is null && next == VaultSection.Sftp);

        HostsSectionPanel.IsVisible = next == VaultSection.Hosts;
        SftpSectionPanel.IsVisible = next == VaultSection.Sftp;
        KeychainSectionPanel.IsVisible = next == VaultSection.Keychain;
        ForwardsSectionPanel.IsVisible = next == VaultSection.Forwards;
        SnippetsSectionPanel.IsVisible = next == VaultSection.Snippets;

        Title = next switch
        {
            VaultSection.Sftp => "rsterm — SFTP Browser",
            VaultSection.Keychain => "rsterm — Keychain",
            VaultSection.Forwards => "rsterm — Port Forwards",
            VaultSection.Snippets => "rsterm — Snippets",
            _ => "rsterm — Hosts",
        };

        switch (next)
        {
            case VaultSection.Sftp:
                SftpSectionPanel.UpdateHosts(model.SavedHosts);
                break;
            case VaultSection.Keychain:
                KeychainSectionPanel.Reload(model.SavedHosts);
                break;
            case VaultSection.Forwards:
                ForwardsSectionPanel.Reload(model.SavedHosts);
                break;
            case VaultSection.Snippets:
                SnippetsSectionPanel.Reload();
                break;
        }
    }

    private void NavigateVaultBack()
    {
        if (activeTerminal is null && sectionHistory.StepBack(activeSection) is { } prev)
            NavigateVaultSection(prev, recordHistory: false);
    }

    private void NavigateVaultForward()
    {
        if (activeTerminal is null && sectionHistory.StepForward(activeSection) is { } next)
            NavigateVaultSection(next, recordHistory: false);
    }

    private void SelectHostsSection(object? sender, RoutedEventArgs e) => NavigateVaultSection(VaultSection.Hosts);
    private void SelectSftpSection(object? sender, RoutedEventArgs e) => NavigateVaultSection(VaultSection.Sftp);
    private void SelectKeychainSection(object? sender, RoutedEventArgs e) => NavigateVaultSection(VaultSection.Keychain);
    private void SelectForwardsSection(object? sender, RoutedEventArgs e) => NavigateVaultSection(VaultSection.Forwards);
    private void SelectSnippetsSection(object? sender, RoutedEventArgs e) => NavigateVaultSection(VaultSection.Snippets);

    private SettingsBundleDto LoadSettingsBundle()
    {
        try
        {
            using var vault = VaultClient.Open();
            cachedSettings = vault.GetSettings();
            return cachedSettings;
        }
        catch (VaultException)
        {
            return cachedSettings ?? new SettingsBundleDto(new AppSettingsDto(), []);
        }
    }

    private void OpenNewHost(object? sender, RoutedEventArgs e)
    {
        var bundle = LoadSettingsBundle();
        var initialFolder = model.SelectedFolder.FolderId.HasValue ? model.SelectedFolder.Label : null;
        HostEditorOverlay.OpenCreate(model.SavedHosts, bundle.AvailableThemes, initialFolder);
        HostEditorOverlay.IsVisible = true;
    }

    private void OpenEditHostById(string hostId)
    {
        try
        {
            using var vault = VaultClient.Open();
            var detail = vault.GetHost(hostId);
            var bundle = vault.GetSettings();
            cachedSettings = bundle;
            HostEditorOverlay.OpenEdit(detail, model.SavedHosts, bundle.AvailableThemes);
            HostEditorOverlay.IsVisible = true;
        }
        catch (VaultException error)
        {
            StatusFeedback.Text = error.Message;
        }
    }

    private async void HostActionRequested(object? sender, HostActionEventArgs args)
    {
        switch (args.Action)
        {
            case HostCardAction.OpenSftp:
                NavigateVaultSection(VaultSection.Sftp);
                SftpSectionPanel.ConnectToSavedHost(args.Host.Id, args.Host.Alias);
                break;
            case HostCardAction.Edit:
                OpenEditHostById(args.Host.Id);
                break;
            case HostCardAction.Duplicate:
                try
                {
                    await Task.Run(() =>
                    {
                        using var vault = VaultClient.Open();
                        vault.DuplicateHost(args.Host.Id);
                    });
                    StatusFeedback.Text = $"Duplicated {args.Host.Alias}.";
                    await ReloadDashboardAndSubViewsAsync();
                    NotifyVaultMutatedForAutoSync();
                }
                catch (VaultException error)
                {
                    StatusFeedback.Text = error.Message;
                }
                break;
            case HostCardAction.Delete:
                try
                {
                    await Task.Run(() =>
                    {
                        using var vault = VaultClient.Open();
                        vault.DeleteHost(args.Host.Id);
                    });
                    StatusFeedback.Text = $"Deleted {args.Host.Alias}.";
                    await ReloadDashboardAndSubViewsAsync();
                    NotifyVaultMutatedForAutoSync();
                }
                catch (VaultException error)
                {
                    StatusFeedback.Text = error.Message;
                }
                break;
        }
    }

    private void OpenFolderSettings(long folderId)
    {
        try
        {
            using var vault = VaultClient.Open();
            var folders = vault.ListFolderDefaults();
            var target = folders.FirstOrDefault(f => f.FolderId == folderId);
            if (target is null)
                return;
            var bundle = vault.GetSettings();
            cachedSettings = bundle;
            FolderEditorOverlay.Open(target, model.SavedHosts, bundle.AvailableThemes);
            FolderEditorOverlay.IsVisible = true;
        }
        catch (VaultException error)
        {
            StatusFeedback.Text = error.Message;
        }
    }

    private async void ImportDefaultSshConfig(object? sender, RoutedEventArgs e) =>
        await RunSshConfigImportAsync(null);

    private async void ImportPickedSshConfig(object? sender, RoutedEventArgs e)
    {
        var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
        {
            Title = "Select OpenSSH config file",
            AllowMultiple = false,
        });
        var path = files.FirstOrDefault()?.TryGetLocalPath();
        if (!string.IsNullOrWhiteSpace(path))
            await RunSshConfigImportAsync(path);
    }

    private async Task RunSshConfigImportAsync(string? path)
    {
        try
        {
            var report = await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                return vault.ImportSshConfig(path);
            });
            StatusFeedback.Text = $"Imported {report.Added} hosts ({report.Skipped} skipped).";
            await ReloadDashboardAndSubViewsAsync();
            if (report.Added > 0)
                NotifyVaultMutatedForAutoSync();
        }
        catch (VaultException error)
        {
            StatusFeedback.Text = error.Message;
        }
    }

    private void OpenCommandPaletteClick(object? sender, RoutedEventArgs e) => OpenCommandPalette();

    private void OpenCommandPalette()
    {
        if (PaletteOverlay.IsVisible)
        {
            CloseCommandPalette();
            return;
        }
        SavedSnippet[] snippets;
        try
        {
            using var vault = VaultClient.Open();
            snippets = vault.ListSnippets();
        }
        catch (VaultException)
        {
            snippets = SnippetsSectionPanel.CurrentSnippets;
        }
        PaletteOverlay.Open(model.SavedHosts, model.Folders, snippets);
        PaletteOverlay.IsVisible = true;
    }

    private void CloseCommandPalette()
    {
        PaletteOverlay.IsVisible = false;
        if (activeTerminal is { } terminal)
            terminal.FocusTerminal();
    }

    private async void ExecutePaletteAction(PaletteAction action, bool split)
    {
        PaletteOverlay.IsVisible = false;
        switch (action.Kind)
        {
            case PaletteItemKind.Adhoc when action.AdhocDestination is { } destination:
            {
                var at = destination.IndexOf('@');
                var host = at >= 0 ? destination[(at + 1)..] : destination;
                var user = at >= 0 ? destination[..at] : null;
                await OpenTerminalAsync(
                    new TerminalTarget(destination, host, user, ForwardAgent: action.ForwardAgent),
                    split ? (activeTerminal ?? lastTerminal) : null,
                    SplitAxis.Vertical);
                break;
            }
            case PaletteItemKind.LocalShell:
                await OpenLocalTerminalAsync(split ? (activeTerminal ?? lastTerminal) : null, SplitAxis.Vertical);
                break;
            case PaletteItemKind.Host when action.Host is { } host:
                await OpenTerminalAsync(TargetFor(host), split ? (activeTerminal ?? lastTerminal) : null, SplitAxis.Vertical);
                break;
            case PaletteItemKind.Folder when action.Folder is { } folder:
                NavigateVaultSection(VaultSection.Hosts);
                model.SelectedFolder = folder;
                break;
            case PaletteItemKind.Snippet when action.Snippet is { } snippet:
                TriggerSnippet(snippet, activeTerminal ?? lastTerminal);
                break;
        }
    }

    private void TriggerSnippet(SavedSnippet snippet, TerminalWorkspace? workspace)
    {
        snippetTargetWorkspace = workspace;
        var vars = VaultClient.ParseSnippetVariables(snippet.Command);
        if (vars.Length > 0)
        {
            SnippetPromptOverlay.Open(snippet, vars);
            SnippetPromptOverlay.IsVisible = true;
            return;
        }
        var rendered = VaultClient.RenderSnippetTemplate(snippet.Command, new Dictionary<string, string>());
        DispatchResolvedSnippet(rendered, execute: false);
    }

    private async void DispatchResolvedSnippet(string rendered, bool execute)
    {
        if (snippetTargetWorkspace is { } target && terminals.Any(tab => tab.Workspace == target))
        {
            ShowTerminal(target);
            target.SendResolvedSnippet(rendered, execute);
            return;
        }
        if (Clipboard is { } clipboard)
        {
            await clipboard.SetTextAsync(rendered);
            StatusFeedback.Text = "No active SSH session — copied rendered snippet to clipboard.";
        }
    }

    private void SyncSnippetsToTerminals()
    {
        var current = SnippetsSectionPanel.CurrentSnippets;
        foreach (var tab in terminals)
            tab.Workspace.UpdateSnippets(current);
    }

    private void OpenSettingsClick(object? sender, RoutedEventArgs e) => OpenSettings();

    private void OpenSettings(string initialCategory = "General")
    {
        var bundle = LoadSettingsBundle();
        SettingsOverlay.Open(bundle, useSystemTheme, initialCategory);
        SettingsOverlay.IsVisible = true;
    }

    private void ApplySettingsLive(SettingsBundleDto updated, bool systemTheme)
    {
        cachedSettings = updated;
        useSystemTheme = systemTheme;
        themePreviewChosen = true;
        var s = updated.Settings;

        if (systemTheme)
            SetTheme(ThemeVariant.Default);
        else
            SetTheme(s.Theme == "light" ? ThemeVariant.Light : ThemeVariant.Dark);

        model.IsList = s.HostsPageLayout == "list";
        model.Sort = s.HostsPageSort switch
        {
            "recent" => HostSort.Recent,
            "folder" => HostSort.Folder,
            "name" => HostSort.Name,
            _ => HostSort.SavedOrder,
        };
        HostsTab.IsVisible = s.HostNavigationMode != "sidebar_only";

        terminalFontSize = s.FontSize;
        var resolvedTheme = ResolveTerminalThemeOverride(updated);
        SftpSectionPanel.ApplySettings(s);
        foreach (var tab in terminals)
        {
            tab.Workspace.ApplyAppearance(s.FontSize, s.TerminalLineHeight, resolvedTheme);
            tab.Workspace.ApplySftpSettings(s);
        }
        StatusFeedback.Text = "Saved settings.";
        NotifyVaultMutatedForAutoSync();
    }

    private ActiveForwardDto? FindLiveTunnelForRule(ForwardRuleDto rule)
    {
        foreach (var tab in terminals)
        {
            if (tab.Workspace.ActiveConnectedSession is not { } session)
                continue;
            if (rule.HostId is not null && tab.Workspace.ActiveHostId != rule.HostId)
                continue;
            try
            {
                var found = session.ListActiveForwards().FirstOrDefault(f =>
                    string.Equals(f.Name, rule.Name, StringComparison.Ordinal) &&
                    f.Kind == rule.Kind &&
                    f.State is "active" or "starting");
                if (found is not null)
                    return found;
            }
            catch { }
        }
        return null;
    }

    private void ToggleLiveTunnelForRule(ForwardRuleDto rule)
    {
        foreach (var tab in terminals)
        {
            if (tab.Workspace.ActiveConnectedSession is not { } session)
                continue;
            if (rule.HostId is not null && tab.Workspace.ActiveHostId != rule.HostId)
                continue;
            var existing = session.ListActiveForwards().FirstOrDefault(f =>
                string.Equals(f.Name, rule.Name, StringComparison.Ordinal) &&
                f.Kind == rule.Kind &&
                f.State is "active" or "starting");
            if (existing is not null)
            {
                session.StopForward(existing.Id);
                ForwardsSectionPanel.Reload(model.SavedHosts);
                return;
            }
            try
            {
                session.StartForward(new StartForwardRequest(
                    rule.Name, rule.Kind, rule.BindIp, rule.BindPort, rule.DestinationHost, rule.DestinationPort));
                ForwardsSectionPanel.Reload(model.SavedHosts);
            }
            catch (VaultException error)
            {
                StatusFeedback.Text = error.Message;
            }
            return;
        }
        StatusFeedback.Text = "Connect an SSH session first to start this port forward.";
    }

    private ThemeOptionDto? ResolveTerminalThemeOverride(SettingsBundleDto? bundle)
    {
        if (bundle is null || string.IsNullOrWhiteSpace(bundle.Settings.TerminalThemeId))
            return null;
        return bundle.AvailableThemes.FirstOrDefault(t =>
            string.Equals(t.Id, bundle.Settings.TerminalThemeId, StringComparison.OrdinalIgnoreCase));
    }

    private async Task ReloadDashboardAndSubViewsAsync()
    {
        await model.RefreshCommand.ExecuteAsync(null);
        if (activeSection == VaultSection.Keychain)
            KeychainSectionPanel.Reload(model.SavedHosts);
        else if (activeSection == VaultSection.Forwards)
            ForwardsSectionPanel.Reload(model.SavedHosts);
        else if (activeSection == VaultSection.Snippets)
            SnippetsSectionPanel.Reload();
    }
}
