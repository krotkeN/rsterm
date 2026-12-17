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
    private TerminalWorkspace? snippetTargetWorkspace;

    private SavedSnippet[] paletteSnippets = [];
    private IInputElement? previousFocus;

    private void ShowOverlay(Control overlay)
    {
        previousFocus = FocusManager?.GetFocusedElement();
        overlay.IsVisible = true;
        // A newly visible subtree must be laid out before Avalonia can focus its inputs.
        overlay.UpdateLayout();
    }

    private void HideOverlay(Control overlay)
    {
        overlay.IsVisible = false;
        if (previousFocus?.Focus() != true)
        {
            if (activeTerminal is { } terminal)
                terminal.FocusTerminal();
            else
                HostsTab.Focus();
        }
        previousFocus = null;
    }

    private void InitializeOverlays()
    {
        AddHandler(HostCard.ActionRequestedEvent, HostActionRequested);
        PointerPressed += OnWindowPointerPressed;

        HostEditorOverlay.Cancelled += () => HideOverlay(HostEditorOverlay);
        HostEditorOverlay.Saved += async _ =>
        {
            HideOverlay(HostEditorOverlay);
            StatusFeedback.Text = "Saved host to encrypted vault.";
            await ReloadDashboardAndSubViewsAsync();
            NotifyVaultMutatedForAutoSync();
        };
        HostEditorOverlay.Deleted += async _ =>
        {
            HideOverlay(HostEditorOverlay);
            StatusFeedback.Text = "Deleted host.";
            await ReloadDashboardAndSubViewsAsync();
            NotifyVaultMutatedForAutoSync();
        };

        FolderEditorOverlay.Cancelled += () => HideOverlay(FolderEditorOverlay);
        FolderEditorOverlay.Saved += async () =>
        {
            HideOverlay(FolderEditorOverlay);
            StatusFeedback.Text = "Saved folder defaults.";
            await ReloadDashboardAndSubViewsAsync();
            NotifyVaultMutatedForAutoSync();
        };

        PaletteOverlay.Closed += CloseCommandPalette;
        PaletteOverlay.Executed += ExecutePaletteAction;

        SnippetPromptOverlay.Cancelled += () => HideOverlay(SnippetPromptOverlay);
        SnippetPromptOverlay.Submitted += (rendered, execute) =>
        {
            HideOverlay(SnippetPromptOverlay);
            DispatchResolvedSnippet(rendered, execute);
        };

        SettingsOverlay.Closed += () => HideOverlay(SettingsOverlay);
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
            SyncSnippetsToTerminals(SnippetsSectionPanel.CurrentSnippets);
            NotifyVaultMutatedForAutoSync();
        };
        ForwardsSectionPanel.ResolveLiveTunnel = FindLiveTunnelForRule;
        ForwardsSectionPanel.ToggleLiveRequested += ToggleLiveTunnelForRule;
        ForwardsSectionPanel.ForwardsChanged += NotifyVaultMutatedForAutoSync;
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
        if (recordHistory)
            sectionHistory.Visit(activeSection, next);
        activeSection = next;
        ShowHosts();

        NavHosts.Classes.Set("selected", next == VaultSection.Hosts);
        NavSftp.Classes.Set("selected", next == VaultSection.Sftp);
        NavKeychain.Classes.Set("selected", next == VaultSection.Keychain);
        NavForwards.Classes.Set("selected", next == VaultSection.Forwards);
        NavSnippets.Classes.Set("selected", next == VaultSection.Snippets);

        HostsSectionPanel.IsVisible = next == VaultSection.Hosts;
        SftpSectionPanel.IsVisible = next == VaultSection.Sftp;
        KeychainSectionPanel.IsVisible = next == VaultSection.Keychain;
        ForwardsSectionPanel.IsVisible = next == VaultSection.Forwards;
        SnippetsSectionPanel.IsVisible = next == VaultSection.Snippets;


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

    private static string DashboardTitle(VaultSection section) => section switch
    {
        VaultSection.Sftp => "rsterm — SFTP Browser",
        VaultSection.Keychain => "rsterm — Keychain",
        VaultSection.Forwards => "rsterm — Port Forwards",
        VaultSection.Snippets => "rsterm — Snippets",
        _ => "rsterm — Hosts",
    };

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
        ShowOverlay(HostEditorOverlay);
        HostEditorOverlay.OpenCreate(model.SavedHosts, bundle.AvailableThemes, initialFolder, bundle.Settings.DefaultSshPort);
    }

    private void OpenEditHostById(string hostId)
    {
        try
        {
            using var vault = VaultClient.Open();
            var detail = vault.GetHost(hostId);
            var bundle = vault.GetSettings();
            cachedSettings = bundle;
            ShowOverlay(HostEditorOverlay);
            HostEditorOverlay.OpenEdit(detail, model.SavedHosts, bundle.AvailableThemes);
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
            ShowOverlay(FolderEditorOverlay);
            FolderEditorOverlay.Open(target, model.SavedHosts, bundle.AvailableThemes);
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
        ShowOverlay(PaletteOverlay);
        PaletteOverlay.Open(model.SavedHosts, model.Folders, paletteSnippets);
    }

    private void CloseCommandPalette() => HideOverlay(PaletteOverlay);

    private async void ExecutePaletteAction(PaletteAction action, bool split)
    {
        HideOverlay(PaletteOverlay);
        switch (action.Kind)
        {
            case PaletteItemKind.Adhoc when action.AdhocDestination is { } destination:
            {
                await OpenTerminalAsync(
                    AdhocTarget(destination, action.ForwardAgent),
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
            ShowOverlay(SnippetPromptOverlay);
            SnippetPromptOverlay.Open(snippet, vars);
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

    private async Task RefreshPaletteSnippetsAsync()
    {
        try
        {
            var snippets = await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                return vault.ListSnippets();
            });
            if (!windowClosed)
                SyncSnippetsToTerminals(snippets);
        }
        catch (VaultException) { /* Keep the last available list. */ }
    }

    private void SyncSnippetsToTerminals(SavedSnippet[] current)
    {
        paletteSnippets = current;
        foreach (var tab in terminals)
            tab.Workspace.UpdateSnippets(current);
    }

    private void OpenAppearanceClick(object? sender, RoutedEventArgs e) => OpenSettings("Appearance");
    private void OpenSettingsClick(object? sender, RoutedEventArgs e) => OpenSettings();

    private void OpenSettings(string initialCategory = "General")
    {
        var bundle = LoadSettingsBundle();
        ShowOverlay(SettingsOverlay);
        SettingsOverlay.Open(bundle, initialCategory);
    }

    private void ApplyDashboardSettings(AppSettingsDto s)
    {
        if (!themePreviewChosen)
            SetTheme(s.UsesSystemTheme(linux != null) ? ThemeVariant.Default
                : s.Theme == "light" ? ThemeVariant.Light : ThemeVariant.Dark);
        if (linux != null) ApplyLinuxAppearance(linux, s);
        FontSize = s.UiFontSize;
        Resources["DashboardBodySize"] = (double)s.UiFontSize;
        Resources["DashboardCaptionSize"] = Math.Max(10d, s.UiFontSize - 1);
        model.IsList = s.HostsPageLayout == "list";
        model.Sort = s.HostsPageSort switch
        {
            "recent" => HostSort.Recent,
            "folder" => HostSort.Folder,
            "name" => HostSort.Name,
            _ => HostSort.SavedOrder,
        };
        SortButton.Content = model.Sort == HostSort.SavedOrder ? "Sort" : $"Sort: {model.Sort}";
        HostsTab.IsVisible = s.HostNavigationMode != "sidebar_only";
    }

    internal void ApplySettingsLive(SettingsBundleDto updated)
    {
        cachedSettings = updated;
        themePreviewChosen = false;
        var s = updated.Settings;

        ApplyDashboardSettings(s);

        terminalFontSize = s.FontSize;
        var resolvedTheme = ResolveTerminalThemeOverride(updated);
        SftpSectionPanel.ApplySettings(s);
        foreach (var tab in terminals)
        {
            tab.Workspace.ApplyAppearance(s, resolvedTheme);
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
