using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class KeychainView
{
    private sealed record HostPickerOption(HostEntry Host)
    {
        public override string ToString() => $"{Host.Alias} — {Host.Endpoint}";
    }

    private GeneratedKeyDto? lastGeneratedKey;
    private string? deployKeyPath;
    private string? deployKeyName;
    private bool keygenBusy;
    private bool deployBusy;

    private static string DefaultSshDirectory()
    {
        var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        return string.IsNullOrWhiteSpace(home) ? ".ssh" : Path.Combine(home, ".ssh");
    }

    private static string DefaultKeyComment()
    {
        var user = Environment.UserName;
        var machine = Environment.MachineName;
        return !string.IsNullOrWhiteSpace(user) && !string.IsNullOrWhiteSpace(machine)
            ? $"{user}@{machine}"
            : "rsterm";
    }

    // ==================== Generate ed25519 Key Drawer ====================

    private void OpenGenerateKey(object? sender, RoutedEventArgs e)
    {
        lastGeneratedKey = null;
        KeygenFormPanel.IsVisible = true;
        KeygenResultCard.IsVisible = false;
        KeygenErrorBanner.IsVisible = false;
        KeygenSubmitBtn.IsVisible = true;
        KeygenSubmitBtn.IsEnabled = true;
        KeygenCancelBtn.Content = "Cancel";

        KeygenNameBox.Text = "id_ed25519_rsterm";
        KeygenCommentBox.Text = DefaultKeyComment();
        KeygenDirBox.Text = DefaultSshDirectory();
        KeygenPassphraseBox.Text = "";
        KeygenConfirmBox.Text = "";
        KeygenSaveKeychainCheck.IsChecked = true;
        KeygenOverwriteCheck.IsChecked = false;

        KeygenOverlay.IsVisible = true;
        KeygenNameBox.Focus();
        KeygenNameBox.SelectAll();
    }

    private async void BrowseKeygenDirClick(object? sender, RoutedEventArgs e)
    {
        if (TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage)
            return;
        var folders = await storage.OpenFolderPickerAsync(new FolderPickerOpenOptions
        {
            Title = "Choose Directory for SSH Key",
            AllowMultiple = false,
        });
        var picked = folders.FirstOrDefault()?.TryGetLocalPath();
        if (!string.IsNullOrWhiteSpace(picked))
            KeygenDirBox.Text = picked;
    }

    private async void SubmitGenerateKeyClick(object? sender, RoutedEventArgs e)
    {
        if (keygenBusy)
            return;
        KeygenErrorBanner.IsVisible = false;

        var name = KeygenNameBox.Text?.Trim() ?? "";
        var comment = KeygenCommentBox.Text?.Trim() ?? "";
        var directory = KeygenDirBox.Text?.Trim() ?? "";
        var passphrase = KeygenPassphraseBox.Text ?? "";
        var confirm = KeygenConfirmBox.Text ?? "";
        var saveToKeychain = KeygenSaveKeychainCheck.IsChecked == true;
        var overwrite = KeygenOverwriteCheck.IsChecked == true;

        if (string.IsNullOrWhiteSpace(name))
        {
            ShowKeygenError("Enter a key file name (for example, id_ed25519_work).");
            return;
        }
        if (passphrase != confirm)
        {
            ShowKeygenError("Passphrase and confirmation do not match.");
            return;
        }

        keygenBusy = true;
        KeygenSubmitBtn.IsEnabled = false;
        try
        {
            var req = new GenerateEd25519Request(
                Name: name,
                Directory: string.IsNullOrWhiteSpace(directory) ? null : directory,
                Comment: comment,
                Passphrase: string.IsNullOrEmpty(passphrase) ? null : passphrase,
                SavePassphraseToKeychain: saveToKeychain,
                Overwrite: overwrite);

            var generated = await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                return vault.GenerateEd25519Key(req);
            });

            KeygenPassphraseBox.Text = "";
            KeygenConfirmBox.Text = "";
            lastGeneratedKey = generated;

            KeygenFormPanel.IsVisible = false;
            KeygenSubmitBtn.IsVisible = false;
            KeygenCancelBtn.Content = "Done";

            KeygenResultPath.Text = generated.PrivateKeyPath;
            KeygenResultFingerprint.Text = generated.Fingerprint;
            KeygenResultPubKey.Text = generated.PublicKey;
            KeygenResultCard.IsVisible = true;

            ShowFeedback($"Generated ed25519 key \"{generated.Name}\" ({generated.Fingerprint}).");
            Reload();
        }
        catch (VaultException error)
        {
            ShowKeygenError(error.Message);
        }
        finally
        {
            keygenBusy = false;
            KeygenSubmitBtn.IsEnabled = true;
        }
    }

    private async void CopyGeneratedPublicKeyClick(object? sender, RoutedEventArgs e)
    {
        if (lastGeneratedKey is null)
            return;
        if (TopLevel.GetTopLevel(this)?.Clipboard is { } cb)
        {
            await cb.SetTextAsync(lastGeneratedKey.PublicKey);
            ShowFeedback($"Copied public key for {lastGeneratedKey.Name} to clipboard.");
        }
    }

    private void DeployGeneratedKeyClick(object? sender, RoutedEventArgs e)
    {
        if (lastGeneratedKey is null)
            return;
        var path = lastGeneratedKey.PrivateKeyPath;
        var label = lastGeneratedKey.Name;
        CloseKeygenDrawer();
        OpenDeployDrawer(path, label);
    }

    private void ShowKeygenError(string message)
    {
        KeygenErrorText.Text = message;
        KeygenErrorBanner.IsVisible = true;
    }

    private void CloseKeygenDrawer()
    {
        KeygenPassphraseBox.Text = "";
        KeygenConfirmBox.Text = "";
        KeygenOverlay.IsVisible = false;
    }

    private void CloseKeygenClick(object? sender, RoutedEventArgs e) => CloseKeygenDrawer();
    private void CloseKeygenBackdrop(object? sender, PointerPressedEventArgs e) => CloseKeygenDrawer();

    // ==================== Copy Public Key Helper ====================

    private async Task CopyPublicKeyForPathAsync(string keyPath, string label)
    {
        try
        {
            var info = await Task.Run(() => VaultClient.GetPublicKey(keyPath));
            if (TopLevel.GetTopLevel(this)?.Clipboard is { } cb)
            {
                await cb.SetTextAsync(info.PublicKey);
                ShowFeedback($"Copied public key for {label} ({info.Fingerprint}) to clipboard.");
            }
        }
        catch (VaultException error)
        {
            ShowError(error.Message);
        }
    }

    // ==================== Deploy Public Key (ssh-copy-id) Drawer ====================

    private void OpenDeployDrawer(string keyPath, string label)
    {
        deployKeyPath = keyPath;
        deployKeyName = label;

        DeployKeyLabel.Text = label;
        DeployKeyPath.Text = keyPath;
        ToolTip.SetTip(DeployKeyPath, keyPath);
        DeployKeyFingerprint.Text = "Reading public key…";
        DeploySwitchAuthCheck.IsChecked = false;
        DeployTofuCard.IsVisible = false;
        DeployCredCard.IsVisible = false;
        DeployCredBox.Text = "";
        DeploySuccessBanner.IsVisible = false;
        DeployErrorBanner.IsVisible = false;

        var options = savedHosts.Select(h => new HostPickerOption(h)).ToArray();
        DeployHostCombo.ItemsSource = options;
        DeployHostCombo.SelectedIndex = options.Length > 0 ? 0 : -1;
        DeployNoHostsNote.IsVisible = options.Length == 0;
        DeploySubmitBtn.IsEnabled = options.Length > 0;

        DeployOverlay.IsVisible = true;

        _ = LoadDeployKeyFingerprintAsync(keyPath);
    }

    private async Task LoadDeployKeyFingerprintAsync(string keyPath)
    {
        try
        {
            var info = await Task.Run(() => VaultClient.GetPublicKey(keyPath));
            if (deployKeyPath == keyPath)
                DeployKeyFingerprint.Text = $"{info.Algorithm}  {info.Fingerprint}";
        }
        catch (VaultException error)
        {
            if (deployKeyPath == keyPath)
            {
                DeployKeyFingerprint.Text = "Unable to read public key";
                ShowDeployError(error.Message);
            }
        }
    }

    private async void SubmitDeployKeyClick(object? sender, RoutedEventArgs e) =>
        await RunDeployAsync(trustHostKey: false, password: null);

    private async void DeployTrustAndRetryClick(object? sender, RoutedEventArgs e) =>
        await RunDeployAsync(trustHostKey: true, password: string.IsNullOrEmpty(DeployCredBox.Text) ? null : DeployCredBox.Text);

    private void DeployRejectTofuClick(object? sender, RoutedEventArgs e)
    {
        DeployTofuCard.IsVisible = false;
        ShowDeployError("Rejected unknown SSH host key. Public key was not deployed.");
    }

    private async void DeployAuthAndRetryClick(object? sender, RoutedEventArgs e)
    {
        var secret = DeployCredBox.Text ?? "";
        await RunDeployAsync(trustHostKey: false, password: secret);
    }

    private async Task RunDeployAsync(bool trustHostKey, string? password)
    {
        if (deployBusy || string.IsNullOrWhiteSpace(deployKeyPath))
            return;
        if (DeployHostCombo.SelectedItem is not HostPickerOption selected)
        {
            ShowDeployError("Choose a saved host first.");
            return;
        }

        DeployErrorBanner.IsVisible = false;
        DeploySuccessBanner.IsVisible = false;
        DeployTofuCard.IsVisible = false;
        DeployCredCard.IsVisible = false;

        deployBusy = true;
        DeploySubmitBtn.IsEnabled = false;
        DeployTrustBtn.IsEnabled = false;
        DeployAuthRetryBtn.IsEnabled = false;
        var switchAuth = DeploySwitchAuthCheck.IsChecked == true;
        var keyPath = deployKeyPath;
        var host = selected.Host;

        try
        {
            var result = await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                return vault.DeployKeyToHost(new DeployKeyRequest(
                    HostId: host.Id,
                    KeyPath: keyPath,
                    SwitchHostAuth: switchAuth,
                    TrustUnknownHostKey: trustHostKey,
                    InlineSecret: password));
            });

            switch (result.Status)
            {
                case "added":
                {
                    DeployCredBox.Text = "";
                    var msg = $"Public key added to ~/.ssh/authorized_keys on {host.Alias}.";
                    if (result.HostAuthSwitched)
                        msg += $" {host.Alias} now authenticates with {deployKeyName ?? "this key"}.";
                    ShowDeploySuccess(msg);
                    ShowFeedback(msg);
                    if (result.HostAuthSwitched)
                        VaultMutated?.Invoke();
                    else
                        Reload();
                    break;
                }
                case "alreadyPresent":
                {
                    DeployCredBox.Text = "";
                    var msg = $"Public key is already present in ~/.ssh/authorized_keys on {host.Alias}.";
                    if (result.HostAuthSwitched)
                        msg += $" {host.Alias} now authenticates with {deployKeyName ?? "this key"}.";
                    ShowDeploySuccess(msg);
                    ShowFeedback(msg);
                    if (result.HostAuthSwitched)
                        VaultMutated?.Invoke();
                    else
                        Reload();
                    break;
                }
                case "hostKeyPrompt":
                {
                    DeployTofuEndpoint.Text = $"{result.Endpoint} ({result.Algorithm}) — verify this fingerprint before trusting:";
                    DeployTofuFingerprint.Text = result.Fingerprint ?? "";
                    DeployTofuCard.IsVisible = true;
                    break;
                }
                case "credentialPrompt":
                {
                    DeployCredPromptText.Text = result.Prompt ?? $"Enter SSH password for {host.Alias}";
                    DeployCredCard.IsVisible = true;
                    DeployCredBox.Focus();
                    break;
                }
                default:
                    ShowDeployError(result.Message ?? "Unexpected deployment result.");
                    break;
            }
        }
        catch (VaultException error)
        {
            ShowDeployError(error.Message);
        }
        finally
        {
            deployBusy = false;
            DeploySubmitBtn.IsEnabled = savedHosts.Count > 0;
            DeployTrustBtn.IsEnabled = true;
            DeployAuthRetryBtn.IsEnabled = true;
        }
    }

    private void ShowDeploySuccess(string message)
    {
        DeployErrorBanner.IsVisible = false;
        DeploySuccessText.Text = message;
        DeploySuccessBanner.IsVisible = true;
    }

    private void ShowDeployError(string message)
    {
        DeploySuccessBanner.IsVisible = false;
        DeployErrorText.Text = message;
        DeployErrorBanner.IsVisible = true;
    }

    private void CloseDeployDrawer()
    {
        DeployCredBox.Text = "";
        DeployTofuCard.IsVisible = false;
        DeployCredCard.IsVisible = false;
        DeployOverlay.IsVisible = false;
    }

    private void CloseDeployClick(object? sender, RoutedEventArgs e) => CloseDeployDrawer();
    private void CloseDeployBackdrop(object? sender, PointerPressedEventArgs e) => CloseDeployDrawer();
}
