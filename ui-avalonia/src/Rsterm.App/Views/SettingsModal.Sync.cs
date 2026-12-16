using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class SettingsModal
{
    private SyncStatusDto? currentSyncStatus;
    private SyncKeyPhraseDto? pendingSetupKey;
    private SyncKeyPhraseDto? revealedSyncKey;
    private SyncPairingCodeDto? generatedPairing;
    private bool syncBusy;
    private bool suppressSyncOptionEvents;
    private bool joinManualMode;

    private void ClearSensitiveSyncFields()
    {
        pendingSetupKey = null;
        HideSensitiveSyncSecrets();
        SyncSetupPasswordBox.Text = "";
        SyncJoinPasswordBox.Text = "";
        SyncJoinCodeBox.Text = "";
        SyncJoinPinBox.Text = "";
        SyncJoinPhraseBox.Text = "";
        SyncSetupSavedCheck.IsChecked = false;
        SyncSetupEnableBtn.IsEnabled = false;
        SyncLeaveConfirmBar.IsVisible = false;
        SyncSetupTestStatus.IsVisible = false;
        SyncJoinTestStatus.IsVisible = false;
        ClearSyncBanners();
    }

    private void HideSensitiveSyncSecrets()
    {
        revealedSyncKey = null;
        generatedPairing = null;
        SyncRevealCard.IsVisible = false;
        SyncRevealWordGrid.Children.Clear();
        SyncPairingCard.IsVisible = false;
        SyncPairingCodeOutput.Text = "";
        SyncPairingPinOutput.Text = "000 000";
    }

    private void ClearSyncBanners()
    {
        SyncFeedbackBanner.IsVisible = false;
        SyncErrorBanner.IsVisible = false;
    }

    private void ShowSyncSuccess(string message)
    {
        SyncErrorBanner.IsVisible = false;
        SyncFeedbackText.Text = message;
        SyncFeedbackBanner.IsVisible = true;
    }

    private void ShowSyncError(string message)
    {
        SyncFeedbackBanner.IsVisible = false;
        SyncErrorText.Text = message;
        SyncErrorBanner.IsVisible = true;
    }

    private async Task RefreshSyncStatusViewAsync(bool preserveBanners = false)
    {
        if (!preserveBanners)
            ClearSyncBanners();
        try
        {
            var status = await VaultClient.GetSyncStatusAsync();
            ApplySyncStatusToView(status);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
    }

    private void ApplySyncStatusToView(SyncStatusDto status)
    {
        currentSyncStatus = status;
        if (!status.Enabled)
        {
            SyncActivePanel.IsVisible = false;
            HideSensitiveSyncSecrets();
            if (!SyncSetupPanel.IsVisible && !SyncJoinPanel.IsVisible)
                SyncOptOutCard.IsVisible = true;
            return;
        }

        SyncOptOutCard.IsVisible = false;
        SyncSetupPanel.IsVisible = false;
        SyncJoinPanel.IsVisible = false;
        SyncActivePanel.IsVisible = true;

        var isError = string.Equals(status.State, "error", StringComparison.OrdinalIgnoreCase);
        var isSyncing = string.Equals(status.State, "syncing", StringComparison.OrdinalIgnoreCase);
        SyncActiveBadge.Classes.Set("syncing", isSyncing);
        SyncActiveBadge.Classes.Set("error", isError);
        SyncActiveBadgeText.Text = isSyncing ? "Syncing…" : isError ? "Sync Error" : "Synced";
        SyncActiveLastSyncedText.Text = $"Last synced: {SyncHelpers.FormatLastSynced(status.LastSyncedAtMs)}";

        var endpoint = string.IsNullOrWhiteSpace(status.Username)
            ? status.WebdavUrl
            : $"{status.Username} @ {status.WebdavUrl}";
        SyncActiveEndpointText.Text = status.BlobFilename is { Length: > 0 } blob
            ? $"{endpoint}\nEncrypted blob: {blob}"
            : endpoint;

        SyncActiveLanWarning.IsVisible = status.LanHttpWarning;

        if (!string.IsNullOrWhiteSpace(status.LastError))
            ShowSyncError(status.LastError);

        suppressSyncOptionEvents = true;
        try
        {
            SyncOptSettingsCheck.IsChecked = status.Options.IncludeSettings;
            SyncOptSecretsCheck.IsChecked = status.Options.IncludeSecrets;
            SyncOptAutoCheck.IsChecked = status.Options.AutoSync;
        }
        finally
        {
            suppressSyncOptionEvents = false;
        }
    }

    private void SetSyncBusy(bool busy)
    {
        syncBusy = busy;
        SyncStartSetupBtn.IsEnabled = !busy;
        SyncStartJoinBtn.IsEnabled = !busy;
        SyncSetupTestBtn.IsEnabled = !busy;
        SyncSetupEnableBtn.IsEnabled = !busy && SyncSetupSavedCheck.IsChecked == true;
        SyncJoinTestBtn.IsEnabled = !busy;
        SyncJoinPairingSubmitBtn.IsEnabled = !busy;
        SyncJoinManualSubmitBtn.IsEnabled = !busy;
        SyncNowBtn.IsEnabled = !busy;
        SyncActiveTestBtn.IsEnabled = !busy;
        SyncLinkDeviceBtn.IsEnabled = !busy;
        SyncRevealKeyBtn.IsEnabled = !busy;
        SyncLeaveBtn.IsEnabled = !busy;
        SyncLeaveConfirmBtn.IsEnabled = !busy;
    }

    private static void PopulateWordGrid(UniformGrid grid, string[] words)
    {
        grid.Children.Clear();
        for (var i = 0; i < words.Length; i++)
        {
            var row = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                Spacing = 6,
                VerticalAlignment = VerticalAlignment.Center,
            };
            var num = new TextBlock
            {
                Text = $"{i + 1:00}",
                Classes = { "mono" },
                Width = 20,
                VerticalAlignment = VerticalAlignment.Center,
            };
            num[!TextBlock.ForegroundProperty] = new DynamicResourceExtension("text/muted.Brush");
            var word = new TextBlock
            {
                Text = words[i],
                Classes = { "mono" },
                FontWeight = FontWeight.SemiBold,
                VerticalAlignment = VerticalAlignment.Center,
            };
            word[!TextBlock.ForegroundProperty] = new DynamicResourceExtension("text/primary.Brush");
            row.Children.Add(num);
            row.Children.Add(word);

            grid.Children.Add(new Border
            {
                Classes = { "sync-word-cell" },
                Margin = new Thickness(3),
                Child = row,
            });
        }
    }

    private void SyncStartSetupClicked(object? sender, RoutedEventArgs e)
    {
        ClearSyncBanners();
        SyncOptOutCard.IsVisible = false;
        SyncJoinPanel.IsVisible = false;
        SyncActivePanel.IsVisible = false;
        SyncSetupPanel.IsVisible = true;
        SyncSetupTestStatus.IsVisible = false;
        SyncSetupSavedCheck.IsChecked = false;
        SyncSetupEnableBtn.IsEnabled = false;
        GenerateFreshSetupKey();
        UpdateSetupLanWarning();
        SyncSetupUrlBox.Focus();
    }

    private void SyncStartJoinClicked(object? sender, RoutedEventArgs e)
    {
        ClearSyncBanners();
        SyncOptOutCard.IsVisible = false;
        SyncSetupPanel.IsVisible = false;
        SyncActivePanel.IsVisible = false;
        SyncJoinPanel.IsVisible = true;
        SyncJoinTestStatus.IsVisible = false;
        SetJoinMode(manual: false);
        SyncJoinCodeBox.Focus();
    }

    private void SyncBackToOptOutClicked(object? sender, RoutedEventArgs e)
    {
        ClearSensitiveSyncFields();
        SyncSetupPanel.IsVisible = false;
        SyncJoinPanel.IsVisible = false;
        SyncOptOutCard.IsVisible = true;
    }

    private void GenerateFreshSetupKey()
    {
        try
        {
            pendingSetupKey = VaultClient.GenerateSyncKey();
            PopulateWordGrid(SyncSetupWordGrid, pendingSetupKey.Words);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
    }

    private void SyncRegenerateKeyClicked(object? sender, RoutedEventArgs e)
    {
        SyncSetupSavedCheck.IsChecked = false;
        SyncSetupEnableBtn.IsEnabled = false;
        GenerateFreshSetupKey();
        ShowSyncSuccess("Generated a fresh 24-word Sync Key.");
    }

    private async void SyncCopySetupPhraseClicked(object? sender, RoutedEventArgs e)
    {
        if (pendingSetupKey is null)
            return;
        await CopyTextToClipboardAsync(pendingSetupKey.Phrase, "Copied 24-word recovery phrase to clipboard.");
    }

    private void SyncSetupSavedCheckChanged(object? sender, RoutedEventArgs e)
    {
        SyncSetupEnableBtn.IsEnabled = !syncBusy && SyncSetupSavedCheck.IsChecked == true;
    }

    private void SyncSetupUrlChanged(object? sender, TextChangedEventArgs e) => UpdateSetupLanWarning();

    private void UpdateSetupLanWarning()
    {
        var url = SyncSetupUrlBox.Text;
        if (SyncHelpers.IsLanOrLocalHttpUrl(url))
        {
            SyncSetupLanWarningText.Text =
                "Plain HTTP detected on localhost or private LAN. Vault blobs remain end-to-end encrypted, but WebDAV credentials travel without TLS—prefer https:// outside trusted networks.";
            SyncSetupLanWarning.IsVisible = true;
        }
        else if (SyncHelpers.IsPublicHttpUrl(url))
        {
            SyncSetupLanWarningText.Text =
                "Plain HTTP is blocked for public remote hosts. Switch this URL to https://.";
            SyncSetupLanWarning.IsVisible = true;
        }
        else
        {
            SyncSetupLanWarning.IsVisible = false;
        }
    }

    private void SyncJoinUrlChanged(object? sender, TextChangedEventArgs e)
    {
        var url = SyncJoinUrlBox.Text;
        if (SyncHelpers.IsLanOrLocalHttpUrl(url))
        {
            SyncJoinLanWarningText.Text =
                "Plain HTTP detected on localhost or private LAN. Vault blobs remain end-to-end encrypted, but WebDAV credentials travel without TLS.";
            SyncJoinLanWarning.IsVisible = true;
        }
        else if (SyncHelpers.IsPublicHttpUrl(url))
        {
            SyncJoinLanWarningText.Text =
                "Plain HTTP is blocked for public remote hosts. Switch this URL to https://.";
            SyncJoinLanWarning.IsVisible = true;
        }
        else
        {
            SyncJoinLanWarning.IsVisible = false;
        }
    }

    private async void SyncSetupTestClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        SyncSetupTestStatus.IsVisible = true;
        SyncSetupTestStatus.Text = "Testing WebDAV connection…";
        SetSyncBusy(true);
        try
        {
            var result = await VaultClient.TestSyncConnectionAsync(new SyncTestConnectionRequest(
                WebdavUrl: SyncSetupUrlBox.Text?.Trim() ?? "",
                Username: SyncSetupUsernameBox.Text?.Trim() ?? "",
                AppPassword: SyncSetupPasswordBox.Text ?? "",
                UseSavedCredentials: false));
            SyncSetupTestStatus.Text = result.Message;
            ShowSyncSuccess(result.Message);
        }
        catch (Exception error)
        {
            SyncSetupTestStatus.Text = "Connection failed.";
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async void SyncEnableClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy || pendingSetupKey is null || SyncSetupSavedCheck.IsChecked != true)
            return;
        ClearSyncBanners();
        SetSyncBusy(true);
        try
        {
            var result = await VaultClient.SetupSyncChainAsync(new SyncConfigureManualRequest(
                WebdavUrl: SyncSetupUrlBox.Text?.Trim() ?? "",
                Username: SyncSetupUsernameBox.Text?.Trim() ?? "",
                AppPassword: SyncSetupPasswordBox.Text ?? "",
                RecoveryPhrase: pendingSetupKey.Phrase,
                IncludeSettings: true,
                IncludeSecrets: false,
                AutoSync: true));

            ClearSensitiveSyncFields();
            ApplySyncStatusToView(result.Status);
            SyncNowBtn.Focus();
            ShowSyncSuccess($"Vault sync enabled. Synced {result.HostsCount} hosts, {result.SnippetsCount} snippets, and {result.ForwardsCount} port forwards.");
            SyncStateChanged?.Invoke(result.Status, result.PulledRemote || result.SettingsUpdated);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private void SetJoinMode(bool manual)
    {
        joinManualMode = manual;
        SyncJoinModePairingBtn.Classes.Set("selected", !manual);
        SyncJoinModeManualBtn.Classes.Set("selected", manual);
        SyncJoinPairingSubPanel.IsVisible = !manual;
        SyncJoinManualSubPanel.IsVisible = manual;
    }

    private void SyncJoinSelectPairing(object? sender, RoutedEventArgs e) => SetJoinMode(manual: false);
    private void SyncJoinSelectManual(object? sender, RoutedEventArgs e) => SetJoinMode(manual: true);

    private async void SyncJoinTestClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        SyncJoinTestStatus.IsVisible = true;
        SyncJoinTestStatus.Text = "Testing WebDAV connection…";
        SetSyncBusy(true);
        try
        {
            var result = await VaultClient.TestSyncConnectionAsync(new SyncTestConnectionRequest(
                WebdavUrl: SyncJoinUrlBox.Text?.Trim() ?? "",
                Username: SyncJoinUsernameBox.Text?.Trim() ?? "",
                AppPassword: SyncJoinPasswordBox.Text ?? "",
                UseSavedCredentials: false));
            SyncJoinTestStatus.Text = result.Message;
            ShowSyncSuccess(result.Message);
        }
        catch (Exception error)
        {
            SyncJoinTestStatus.Text = "Connection failed.";
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async void SyncJoinPairingSubmitClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        var code = SyncJoinCodeBox.Text?.Trim() ?? "";
        var pin = (SyncJoinPinBox.Text ?? "").Replace(" ", "").Trim();
        if (string.IsNullOrWhiteSpace(code))
        {
            ShowSyncError("Paste a pairing code starting with rsterm-sync-v1:.");
            return;
        }
        if (pin.Length != 6 || !pin.All(char.IsAsciiDigit))
        {
            ShowSyncError("Enter the 6-digit pairing PIN.");
            return;
        }

        SetSyncBusy(true);
        try
        {
            var result = await VaultClient.JoinSyncPairingAsync(new SyncJoinPairingRequest(
                PairingCode: code,
                Pin: pin,
                IncludeSettings: true,
                IncludeSecrets: false,
                AutoSync: true));

            ClearSensitiveSyncFields();
            ApplySyncStatusToView(result.Status);
            SyncNowBtn.Focus();
            ShowSyncSuccess($"Joined sync chain. Merged {result.HostsCount} hosts, {result.SnippetsCount} snippets, and {result.ForwardsCount} port forwards.");
            SyncStateChanged?.Invoke(result.Status, true);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async void SyncJoinManualSubmitClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        SetSyncBusy(true);
        try
        {
            var result = await VaultClient.JoinSyncManualAsync(new SyncConfigureManualRequest(
                WebdavUrl: SyncJoinUrlBox.Text?.Trim() ?? "",
                Username: SyncJoinUsernameBox.Text?.Trim() ?? "",
                AppPassword: SyncJoinPasswordBox.Text ?? "",
                RecoveryPhrase: SyncJoinPhraseBox.Text?.Trim() ?? "",
                IncludeSettings: true,
                IncludeSecrets: false,
                AutoSync: true));

            ClearSensitiveSyncFields();
            ApplySyncStatusToView(result.Status);
            SyncNowBtn.Focus();
            ShowSyncSuccess($"Joined sync chain. Merged {result.HostsCount} hosts, {result.SnippetsCount} snippets, and {result.ForwardsCount} port forwards.");
            SyncStateChanged?.Invoke(result.Status, true);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async void SyncNowClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        SyncActiveBadge.Classes.Set("syncing", true);
        SyncActiveBadge.Classes.Set("error", false);
        SyncActiveBadgeText.Text = "Syncing…";
        SetSyncBusy(true);
        try
        {
            var result = await VaultClient.SyncNowAsync();
            ApplySyncStatusToView(result.Status);
            ShowSyncSuccess($"Sync complete ({result.HostsCount} hosts, {result.SnippetsCount} snippets, {result.ForwardsCount} forwards).");
            SyncStateChanged?.Invoke(result.Status, true);
        }
        catch (Exception error)
        {
            await RefreshSyncStatusViewAsync(preserveBanners: true);
            ShowSyncError(error.Message);
            if (currentSyncStatus is not null)
                SyncStateChanged?.Invoke(currentSyncStatus, false);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async void SyncActiveTestClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        SetSyncBusy(true);
        try
        {
            var result = await VaultClient.TestSyncConnectionAsync(new SyncTestConnectionRequest(
                UseSavedCredentials: true));
            ShowSyncSuccess(result.Message);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async void SyncLinkDeviceClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        SetSyncBusy(true);
        try
        {
            generatedPairing = await VaultClient.CreateSyncPairingCodeAsync();
            SyncPairingCodeOutput.Text = generatedPairing.PairingCode;
            var pin = generatedPairing.Pin;
            SyncPairingPinOutput.Text = pin.Length == 6 ? $"{pin[..3]} {pin[3..]}" : pin;
            SyncPairingCard.IsVisible = true;
            ShowSyncSuccess("Generated a fresh PIN-protected pairing code.");
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private void SyncClosePairingCardClicked(object? sender, RoutedEventArgs e)
    {
        generatedPairing = null;
        SyncPairingCard.IsVisible = false;
        SyncPairingCodeOutput.Text = "";
        SyncPairingPinOutput.Text = "000 000";
    }

    private async void SyncCopyPairingCodeClicked(object? sender, RoutedEventArgs e)
    {
        if (generatedPairing is null)
            return;
        await CopyTextToClipboardAsync(generatedPairing.PairingCode, "Copied encrypted pairing code to clipboard.");
    }

    private async void SyncCopyPairingPinClicked(object? sender, RoutedEventArgs e)
    {
        if (generatedPairing is null)
            return;
        await CopyTextToClipboardAsync(generatedPairing.Pin, "Copied 6-digit pairing PIN to clipboard.");
    }

    private async void SyncRevealKeyClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        if (SyncRevealCard.IsVisible)
        {
            SyncHideRevealedKeyClicked(sender, e);
            return;
        }
        ClearSyncBanners();
        SetSyncBusy(true);
        try
        {
            revealedSyncKey = await VaultClient.RevealSyncKeyAsync();
            PopulateWordGrid(SyncRevealWordGrid, revealedSyncKey.Words);
            SyncRevealCard.IsVisible = true;
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async void SyncCopyRevealedPhraseClicked(object? sender, RoutedEventArgs e)
    {
        if (revealedSyncKey is null)
            return;
        await CopyTextToClipboardAsync(revealedSyncKey.Phrase, "Copied 24-word recovery phrase to clipboard.");
    }

    private void SyncHideRevealedKeyClicked(object? sender, RoutedEventArgs e)
    {
        revealedSyncKey = null;
        SyncRevealCard.IsVisible = false;
        SyncRevealWordGrid.Children.Clear();
    }

    private async void SyncOptionCheckChanged(object? sender, RoutedEventArgs e)
    {
        if (suppressSyncOptionEvents || currentSyncStatus is not { Enabled: true })
            return;
        ClearSyncBanners();
        try
        {
            var updated = await VaultClient.UpdateSyncOptionsAsync(new SyncOptionsDto(
                IncludeSettings: SyncOptSettingsCheck.IsChecked == true,
                IncludeSecrets: SyncOptSecretsCheck.IsChecked == true,
                AutoSync: SyncOptAutoCheck.IsChecked == true));
            ApplySyncStatusToView(updated);
            SyncStateChanged?.Invoke(updated, false);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
    }

    private void SyncLeavePromptClicked(object? sender, RoutedEventArgs e) =>
        SyncLeaveConfirmBar.IsVisible = true;

    private void SyncLeaveCancelClicked(object? sender, RoutedEventArgs e) =>
        SyncLeaveConfirmBar.IsVisible = false;

    private async void SyncLeaveConfirmClicked(object? sender, RoutedEventArgs e)
    {
        if (syncBusy)
            return;
        ClearSyncBanners();
        SetSyncBusy(true);
        try
        {
            await VaultClient.LeaveSyncChainAsync();
            ClearSensitiveSyncFields();
            var status = await VaultClient.GetSyncStatusAsync();
            SyncOptOutCard.IsVisible = true;
            ApplySyncStatusToView(status);
            ShowSyncSuccess("Left sync chain. All local hosts, folders, snippets, and port forwards were kept intact.");
            SyncStateChanged?.Invoke(status, false);
        }
        catch (Exception error)
        {
            ShowSyncError(error.Message);
        }
        finally
        {
            SetSyncBusy(false);
        }
    }

    private async Task CopyTextToClipboardAsync(string text, string confirmation)
    {
        var top = TopLevel.GetTopLevel(this);
        if (top?.Clipboard is { } clipboard)
        {
            await clipboard.SetTextAsync(text);
            ShowSyncSuccess(confirmation);
        }
    }
}
