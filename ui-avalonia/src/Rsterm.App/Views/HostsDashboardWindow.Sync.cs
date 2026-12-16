using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class HostsDashboardWindow
{
    private SyncStatusDto? cachedSyncStatus;
    private CancellationTokenSource? autoSyncDebounceCts;
    private bool backgroundSyncInFlight;
    private bool syncDisposed;

    private void InitializeSync()
    {
        model.VaultMutated += NotifyVaultMutatedForAutoSync;
        SettingsOverlay.SyncStateChanged += async (status, vaultChanged) =>
        {
            UpdateSyncChrome(status);
            if (vaultChanged)
                await RefreshAfterSyncAsync(settingsUpdated: status.Options.IncludeSettings);
        };
    }

    private void DisposeSync()
    {
        syncDisposed = true;
        autoSyncDebounceCts?.Cancel();
        autoSyncDebounceCts?.Dispose();
        autoSyncDebounceCts = null;
    }

    private async Task LoadInitialSyncStatusAsync()
    {
        try
        {
            var status = await VaultClient.GetSyncStatusAsync();
            if (syncDisposed)
                return;
            UpdateSyncChrome(status);

            // Strict opt-in: perform zero network calls unless sync is explicitly enabled AND auto-sync is on.
            if (status.Enabled && status.Options.AutoSync)
                _ = RunBackgroundSyncAsync(refreshUi: true);
        }
        catch
        {
            SyncStatusPill.IsVisible = false;
        }
    }

    private void UpdateSyncChrome(SyncStatusDto status)
    {
        cachedSyncStatus = status;
        if (!status.Enabled)
        {
            SyncStatusPill.IsVisible = false;
            VaultFooterLabel.Text = "Local vault";
            return;
        }

        SyncStatusPill.IsVisible = true;
        VaultFooterLabel.Text = "Synced vault";

        var isSyncing = backgroundSyncInFlight || string.Equals(status.State, "syncing", StringComparison.OrdinalIgnoreCase);
        var isError = !isSyncing && string.Equals(status.State, "error", StringComparison.OrdinalIgnoreCase);

        if (isSyncing)
        {
            SyncStatusDot[!Border.BackgroundProperty] = new DynamicResourceExtension("accents/primary.Brush");
            SyncStatusPillText.Text = "Syncing…";
            ToolTip.SetTip(SyncStatusPill, "Vault Sync in progress…");
        }
        else if (isError)
        {
            SyncStatusDot[!Border.BackgroundProperty] = new DynamicResourceExtension("accents/danger.Brush");
            SyncStatusPillText.Text = "Sync error";
            var err = string.IsNullOrWhiteSpace(status.LastError) ? "Last sync failed." : status.LastError;
            ToolTip.SetTip(SyncStatusPill, $"Vault Sync error: {err}\nClick to open Sync settings.");
        }
        else
        {
            SyncStatusDot[!Border.BackgroundProperty] = new DynamicResourceExtension("accents/success.Brush");
            SyncStatusPillText.Text = "Synced";
            var last = SyncHelpers.FormatLastSynced(status.LastSyncedAtMs);
            ToolTip.SetTip(SyncStatusPill, $"Vault Sync active • Last synced: {last}\nClick to sync now (right-click for Sync Settings).");
        }
    }

    private void NotifyVaultMutatedForAutoSync()
    {
        if (syncDisposed || cachedSyncStatus is not { Enabled: true, Options.AutoSync: true })
            return;

        autoSyncDebounceCts?.Cancel();
        autoSyncDebounceCts?.Dispose();
        var cts = new CancellationTokenSource();
        autoSyncDebounceCts = cts;
        var token = cts.Token;

        _ = Task.Run(async () =>
        {
            try
            {
                await Task.Delay(TimeSpan.FromMilliseconds(2500), token);
                if (token.IsCancellationRequested || syncDisposed)
                    return;
                await Avalonia.Threading.Dispatcher.UIThread.InvokeAsync(async () =>
                {
                    if (!token.IsCancellationRequested && !syncDisposed)
                        await RunBackgroundSyncAsync(refreshUi: true);
                });
            }
            catch (OperationCanceledException)
            {
            }
        });
    }

    private async Task RunBackgroundSyncAsync(bool refreshUi)
    {
        if (syncDisposed || backgroundSyncInFlight || cachedSyncStatus is not { Enabled: true })
            return;

        backgroundSyncInFlight = true;
        UpdateSyncChrome(cachedSyncStatus);
        try
        {
            var result = await VaultClient.SyncNowAsync();
            if (syncDisposed)
                return;
            backgroundSyncInFlight = false;
            UpdateSyncChrome(result.Status);
            StatusFeedback.Text = $"Synced vault ({SyncHelpers.FormatLastSynced(result.SyncedAtMs)}).";
            if (refreshUi)
                await RefreshAfterSyncAsync(result.SettingsUpdated);
        }
        catch (Exception error)
        {
            if (syncDisposed)
                return;
            backgroundSyncInFlight = false;
            try
            {
                var latest = await VaultClient.GetSyncStatusAsync();
                UpdateSyncChrome(latest);
            }
            catch
            {
                if (cachedSyncStatus is not null)
                    UpdateSyncChrome(cachedSyncStatus with { State = "error", LastError = error.Message });
            }
            StatusFeedback.Text = $"Sync failed: {error.Message}";
        }
    }

    private async Task RefreshAfterSyncAsync(bool settingsUpdated)
    {
        await ReloadDashboardAndSubViewsAsync();
        SyncSnippetsToTerminals();
        if (settingsUpdated)
        {
            var refreshed = LoadSettingsBundle();
            cachedSettings = refreshed;
            var s = refreshed.Settings;
            if (!themePreviewChosen && !useSystemTheme)
                SetTheme(s.Theme == "light" ? Avalonia.Styling.ThemeVariant.Light : Avalonia.Styling.ThemeVariant.Dark);
            model.IsList = s.HostsPageLayout == "list";
            HostsTab.IsVisible = s.HostNavigationMode != "sidebar_only";
            SftpSectionPanel.ApplySettings(s);
        }
    }

    private async void SyncStatusPillClicked(object? sender, RoutedEventArgs e)
    {
        if (cachedSyncStatus is null || !cachedSyncStatus.Enabled)
            return;
        if (string.Equals(cachedSyncStatus.State, "error", StringComparison.OrdinalIgnoreCase))
        {
            OpenSettings("Sync");
            return;
        }
        await RunBackgroundSyncAsync(refreshUi: true);
    }

    private async void SyncNowMenuClicked(object? sender, RoutedEventArgs e) =>
        await RunBackgroundSyncAsync(refreshUi: true);

    private void OpenSyncSettingsMenuClicked(object? sender, RoutedEventArgs e) =>
        OpenSettings("Sync");
}
