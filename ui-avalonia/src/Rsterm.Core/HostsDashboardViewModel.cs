using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Rsterm.Core.Interop;
using System.Text.Json;

namespace Rsterm.Core;

public enum HostSort { SavedOrder, Name, Recent, Folder }

public sealed record FolderFilter(string Label, long? FolderId = null, bool Ungrouped = false);

public sealed record HostCardModel(HostEntry Host, int AccentIndex, IAsyncRelayCommand TogglePin)
{
    public string Badge => Host.JumpHostLabel is { } jump ? $"Via {jump}" : Host.AuthBadge;
    public string PinLabel => Host.Pinned ? "Unpin host" : "Pin host";
}

public sealed partial class HostsDashboardViewModel : ObservableObject, IDisposable
{
    private static readonly FolderFilter AllFolders = new("All hosts");
    private DashboardSnapshot snapshot = new([], [], false);
    private VaultClient? vault;
    private bool disposed;

    internal IReadOnlyList<HostEntry> SavedHosts => snapshot.Hosts;
    public event Action? VaultMutated;

    [ObservableProperty] public partial string SearchText { get; set; }
    [ObservableProperty] public partial FolderFilter SelectedFolder { get; set; }
    [ObservableProperty] public partial string? SelectedTag { get; set; }
    [ObservableProperty] public partial HostSort Sort { get; set; }
    [ObservableProperty] public partial bool IsList { get; set; }
    [ObservableProperty] public partial bool IsBusy { get; private set; }
    [ObservableProperty] public partial string? Error { get; private set; }
    [ObservableProperty] public partial VaultTheme Theme { get; private set; }
    [ObservableProperty] public partial string HostCountLabel { get; private set; }
    [ObservableProperty] public partial string? EmptyMessage { get; private set; }
    [ObservableProperty] public partial bool CanSeed { get; private set; }
    [ObservableProperty] public partial IReadOnlyList<FolderFilter> Folders { get; private set; }
    [ObservableProperty] public partial IReadOnlyList<string> Tags { get; private set; }
    [ObservableProperty] public partial IReadOnlyList<HostCardModel> Hosts { get; private set; }
    [ObservableProperty] public partial IReadOnlyList<HostCardModel> PinnedHosts { get; private set; }
    [ObservableProperty] public partial IReadOnlyList<HostCardModel> RecentHosts { get; private set; }

    public HostsDashboardViewModel()
    {
        SearchText = "";
        SelectedFolder = AllFolders;
        HostCountLabel = "";
        Folders = [AllFolders];
        Tags = [];
        Hosts = [];
        PinnedHosts = [];
        RecentHosts = [];
    }

    [RelayCommand]
    private async Task RefreshAsync()
    {
        if (vault is { } existing)
        {
            await WriteAndReloadAsync(existing, static _ => { });
            return;
        }
        if (disposed || IsBusy)
            return;

        IsBusy = true;
        Error = null;
        try
        {
            var result = await Task.Run(() =>
            {
                var opened = VaultClient.Open();
                try
                {
                    return (Vault: opened, Theme: opened.GetTheme(), Data: opened.ListHosts());
                }
                catch
                {
                    opened.Dispose();
                    throw;
                }
            });
            if (disposed)
            {
                result.Vault.Dispose();
                return;
            }
            vault = result.Vault;
            Theme = result.Theme;
            SetSnapshot(result.Data);
        }
        catch (Exception exception) when (IsVaultError(exception))
        {
            Error = exception.Message;
        }
        finally
        {
            IsBusy = false;
        }
    }

    [RelayCommand]
    private Task SeedAsync() => CanSeed && vault is { } current
        ? WriteAndReloadAsync(current, static client => client.SeedDemoHosts(), mutated: true)
        : Task.CompletedTask;

    [RelayCommand]
    private void FilterFolder(FolderFilter folder) => SelectedFolder = folder;

    private async Task WriteAndReloadAsync(VaultClient current, Action<VaultClient> action, bool mutated = false)
    {
        if (disposed || IsBusy)
            return;

        IsBusy = true;
        Error = null;
        try
        {
            var data = await Task.Run(() =>
            {
                action(current);
                return current.ListHosts();
            });
            if (!disposed)
            {
                SetSnapshot(data);
                if (mutated)
                    VaultMutated?.Invoke();
            }
        }
        catch (Exception exception) when (IsVaultError(exception))
        {
            Error = exception.Message;
        }
        finally
        {
            IsBusy = false;
        }
    }

    private static bool IsVaultError(Exception exception) =>
        exception is VaultException or JsonException or DllNotFoundException or
        EntryPointNotFoundException or BadImageFormatException or ObjectDisposedException;

    private void SetSnapshot(DashboardSnapshot data)
    {
        snapshot = data;
        OnPropertyChanged(nameof(SavedHosts));
        var filters = data.Folders.Select(folder => new FolderFilter(string.Join(" / ", folder.Path), folder.Id))
            .OrderBy(folder => folder.Label, StringComparer.CurrentCultureIgnoreCase);
        Folders = data.Hosts.Any(host => host.FolderId is null)
            ? [AllFolders, .. filters, new FolderFilter("Ungrouped", Ungrouped: true)]
            : [AllFolders, .. filters];
        Tags = data.Hosts.SelectMany(host => host.Tags).Distinct(StringComparer.OrdinalIgnoreCase)
            .Order(StringComparer.CurrentCultureIgnoreCase).ToArray();
        if (!Folders.Contains(SelectedFolder))
            SelectedFolder = AllFolders;
        if (SelectedTag is { } tag && !Tags.Contains(tag, StringComparer.OrdinalIgnoreCase))
            SelectedTag = null;

        CanSeed = data.CanSeedDemoHosts;
        HostCountLabel = data.Hosts.Length == 1 ? "1 saved host" : $"{data.Hosts.Length} saved hosts";
        ApplyFilters();
    }

    partial void OnSearchTextChanged(string value) => ApplyFilters();
    partial void OnSelectedFolderChanged(FolderFilter value) => ApplyFilters();
    partial void OnSelectedTagChanged(string? value) => ApplyFilters();
    partial void OnSortChanged(HostSort value) => ApplyFilters();

    private void ApplyFilters()
    {
        var query = SearchText?.Trim() ?? "";
        var parents = snapshot.Folders.ToDictionary(folder => folder.Id, folder => folder.ParentId);
        var accents = snapshot.Folders.Where(folder => folder.ParentId is null)
            .OrderBy(folder => folder.Name, StringComparer.CurrentCultureIgnoreCase)
            .Select((folder, index) => (folder.Id, Color: index % 3))
            .ToDictionary(folder => folder.Id, folder => folder.Color);
        IEnumerable<HostEntry> filtered = snapshot.Hosts.Where(host =>
            MatchesFolder(host, parents) &&
            (SelectedTag is null || host.Tags.Contains(SelectedTag, StringComparer.OrdinalIgnoreCase)) &&
            (query.Length == 0 || MatchesQuery(host, query)));
        var ordered = Sort switch
        {
            HostSort.Name => filtered.OrderBy(host => host.Alias, StringComparer.CurrentCultureIgnoreCase),
            HostSort.Recent => MostRecentFirst(filtered),
            HostSort.Folder => filtered.OrderBy(host => host.FolderId is null)
                .ThenBy(host => string.Join(" / ", host.FolderPath), StringComparer.CurrentCultureIgnoreCase)
                .ThenBy(host => host.Alias, StringComparer.CurrentCultureIgnoreCase),
            _ => filtered.OrderBy(host => long.TryParse(host.Id, out var id) ? id : long.MaxValue),
        };
        var cards = ordered.Select(host =>
        {
            var root = FolderAncestors(host.FolderId, parents).LastOrDefault();
            return new HostCardModel(host, accents.GetValueOrDefault(root), new AsyncRelayCommand(() =>
                vault is { } current ? WriteAndReloadAsync(current, client => client.SetPinned(host.Id, !host.Pinned), mutated: true) : Task.CompletedTask));
        }).ToArray();
        Hosts = cards;
        PinnedHosts = cards.Where(card => card.Host.Pinned).ToArray();
        var byId = cards.ToDictionary(card => card.Host.Id);
        RecentHosts = MostRecentFirst(cards.Select(card => card.Host).Where(host =>
                !host.Pinned && (host.LastConnectedAtMs.HasValue || host.RecentRank.HasValue)))
            .Take(3).Select(host => byId[host.Id]).ToArray();
        EmptyMessage = cards.Length != 0 ? null
            : snapshot.Hosts.Length == 0 ? "Your vault is empty." : "No hosts match these filters.";
    }

    private bool MatchesFolder(HostEntry host, Dictionary<long, long?> parents) =>
        SelectedFolder.Ungrouped ? host.FolderId is null
        : SelectedFolder.FolderId is not { } target || FolderAncestors(host.FolderId, parents).Contains(target);

    private static IEnumerable<long> FolderAncestors(long? folder, Dictionary<long, long?> parents)
    {
        var visited = new HashSet<long>();
        while (folder is { } id && visited.Add(id))
        {
            yield return id;
            folder = parents.GetValueOrDefault(id);
        }
    }

    private static bool MatchesQuery(HostEntry host, string query) =>
        host.Alias.Contains(query, StringComparison.OrdinalIgnoreCase) ||
        host.Endpoint.Contains(query, StringComparison.OrdinalIgnoreCase) ||
        string.Join(" / ", host.FolderPath).Contains(query, StringComparison.OrdinalIgnoreCase) ||
        host.Tags.Any(tag => tag.Contains(query, StringComparison.OrdinalIgnoreCase));

    private static IOrderedEnumerable<HostEntry> MostRecentFirst(IEnumerable<HostEntry> hosts) =>
        hosts.OrderByDescending(host => host.LastConnectedAtMs)
            .ThenBy(host => host.RecentRank ?? int.MaxValue)
            .ThenBy(host => host.Alias, StringComparer.CurrentCultureIgnoreCase);

    public void Dispose()
    {
        disposed = true;
        vault?.Dispose();
    }
}
