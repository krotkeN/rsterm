using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Chrome;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Styling;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class HostsDashboardWindow : Window
{
    private readonly HostsDashboardViewModel model = new();
    private bool themePreviewChosen;

    private LinuxDesktop? linux;

    public HostsDashboardWindow() : this(LinuxDesktop.Current()) { }

    internal HostsDashboardWindow(LinuxDesktop? desktop)
    {
        linux = desktop;
        InitializeComponent();
        SettingsOverlay.LinuxAppearance.IsVisible = linux != null;
        ConfigurePlatformWindowChrome();
        DataContext = model;
        model.PropertyChanged += ModelChanged;
        Closed += (_, _) =>
        {
            DisposeSync();
            CloseAllTerminals();
            SftpSectionPanel.Dispose();
            model.PropertyChanged -= ModelChanged;
            model.Dispose();
        };
        SftpSectionPanel.HostConnected += RecordHostConnected;
        InitializeTerminals();
        InitializeOverlays();
        InitializeSync();
        AddHandler(KeyDownEvent, HandleShortcut, RoutingStrategies.Tunnel);
        ActualThemeVariantChanged += (_, _) => UpdateThemeButton();
        SetTheme(linux != null ? ThemeVariant.Default : ThemeVariant.Dark);
        RenderFolderChips();
        RenderTags();
    }

    internal async Task LoadVaultAsync()
    {
        var preferences = linux is { } desktop ? Task.Run(desktop.ReadPreferencesAsync) : null;
        await model.RefreshCommand.ExecuteAsync(null);
        if (preferences != null) linux = await preferences;
        if (windowClosed)
            return;
        SettingsBundleDto bundle;
        try
        {
            bundle = await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                return vault.GetSettings();
            });
        }
        catch (VaultException error)
        {
            if (!windowClosed) StatusFeedback.Text = error.Message;
            return;
        }
        if (windowClosed) return;
        cachedSettings = bundle;
        await RefreshPaletteSnippetsAsync();
        if (windowClosed)
            return;
        ApplyDashboardSettings(bundle.Settings);
        SftpSectionPanel.UpdateHosts(model.SavedHosts);
        SftpSectionPanel.ApplySettings(bundle.Settings);
        lastHostsView = bundle.StartsOnHostsPage;
        if (activeTerminal is null && !bundle.StartsOnHostsPage && !AnyOverlayVisible())
            await OpenLocalTerminalAsync();
        if (!windowClosed) await LoadInitialSyncStatusAsync();
    }

    private bool? lastHostsView;
    private Task viewWrite = Task.CompletedTask;

    private void RememberView(bool hosts)
    {
        if (windowClosed || lastHostsView is null || lastHostsView == hosts) return;
        lastHostsView = hosts;
        viewWrite = SaveViewAsync(viewWrite, hosts);
    }

    private async Task SaveViewAsync(Task previous, bool hosts)
    {
        await previous;
        try
        {
            await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                vault.SaveLastView(hosts);
            });
        }
        catch (VaultException error) { if (!windowClosed) StatusFeedback.Text = error.Message; }
    }

    private async void RecordHostConnected(string id)
    {
        try
        {
            await Task.Run(() =>
            {
                using var vault = VaultClient.Open();
                vault.MarkConnected(id);
            });
            if (!windowClosed) await model.RefreshCommand.ExecuteAsync(null);
        }
        catch (VaultException error) { if (!windowClosed) StatusFeedback.Text = error.Message; }
    }

    private void ModelChanged(object? sender, PropertyChangedEventArgs args)
    {
        switch (args.PropertyName)
        {
            case nameof(model.SavedHosts):
                SftpSectionPanel.UpdateHosts(model.SavedHosts);
                foreach (var tab in terminals)
                    tab.Workspace.UpdateHosts(model.SavedHosts);
                break;
            case nameof(model.Hosts):
                HostGrid.SetCards(model.Hosts);
                break;
            case nameof(model.PinnedHosts):
            case nameof(model.RecentHosts):
                RenderFeatured();
                break;
            case nameof(model.Folders):
            case nameof(model.SelectedFolder):
                RenderFolderChips();
                break;
            case nameof(model.Tags):
                RenderTags();
                break;
            case nameof(model.SelectedTag):
                UpdateTagSelection();
                break;
            case nameof(model.IsList):
                HostGrid.MaximumColumns = model.IsList ? 1 : 3;
                break;
        }
    }

    private void RenderFeatured()
    {
        PinnedSection.IsVisible = model.PinnedHosts.Count > 0;
        RecentSection.IsVisible = model.RecentHosts.Count > 0;
        Featured.IsVisible = PinnedSection.IsVisible || RecentSection.IsVisible;
        PositionFeaturedSections();
        PinnedGrid.SetCards(model.PinnedHosts);
        RecentGrid.SetCards(model.RecentHosts);
    }

    private void ResizeFeatured(object? sender, SizeChangedEventArgs e)
    {
        var columns = e.NewSize.Width >= 890 ? 3 : 2;
        if (Featured.ColumnDefinitions.Count != columns)
        {
            Featured.ColumnDefinitions = new ColumnDefinitions(columns == 3 ? "*,*,*" : "*,*");
            PositionFeaturedSections();
        }
    }

    private void PositionFeaturedSections()
    {
        var columns = Featured.ColumnDefinitions.Count;
        var both = PinnedSection.IsVisible && RecentSection.IsVisible;
        Grid.SetColumn(RecentSection, both ? columns - 1 : 0);
        Grid.SetColumnSpan(RecentSection, both ? 1 : columns);
        Grid.SetColumnSpan(PinnedSection, both ? columns - 1 : columns);
    }

    private void RenderFolderChips()
    {
        if (FolderChips.Children.Count != model.Folders.Count ||
            !FolderChips.Children.Cast<FolderChip>().Select(chip => chip.CommandParameter).SequenceEqual(model.Folders))
        {
            FolderChips.Children.Clear();
            foreach (var filter in model.Folders)
            {
                var content = new StackPanel { Orientation = Avalonia.Layout.Orientation.Horizontal, Spacing = 8 };
                content.Children.Add(CreateIcon("FolderGlyph"));
                content.Children.Add(new TextBlock { Text = filter.Label, MaxWidth = 250, TextTrimming = Avalonia.Media.TextTrimming.CharacterEllipsis });
                content.Children.Add(CreateIcon("ChevronRightGlyph"));
                var chip = new FolderChip
                {
                    Content = content,
                    Command = model.FilterFolderCommand,
                    CommandParameter = filter,
                    GroupName = "VaultFolders",
                };
                if (filter.FolderId is long folderId)
                {
                    var settingsItem = new MenuItem { Header = "Folder Settings…" };
                    settingsItem.Click += (_, _) => OpenFolderSettings(folderId);
                    var menu = new HostContextMenu();
                    menu.Items.Add(settingsItem);
                    chip.ContextMenu = menu;
                }
                FolderChips.Children.Add(chip);
            }
        }
        foreach (var chip in FolderChips.Children.Cast<FolderChip>())
            chip.IsChecked = Equals(chip.CommandParameter, model.SelectedFolder);
    }

    private static SvgIcon CreateIcon(string name)
    {
        var icon = new SvgIcon { Icon = name };
        icon[!SvgIcon.StrokeProperty] = new Avalonia.Markup.Xaml.MarkupExtensions.DynamicResourceExtension("text/secondary.Brush");
        return icon;
    }

    private void RenderTags()
    {
        TagsMenu.Items.Clear();
        TagsMenu.Items.Add(TagItem("All tags", null));
        foreach (var tag in model.Tags)
            TagsMenu.Items.Add(TagItem(tag, tag));
        UpdateTagSelection();
    }

    private void UpdateTagSelection()
    {
        foreach (var item in TagsMenu.Items.OfType<MenuItem>())
            item.IsChecked = Equals(item.Tag, model.SelectedTag);
        TagsButton.Content = model.SelectedTag is { } selected ? $"Tag: {selected}" : "Tags";
        TagsButton.MaxWidth = 180;
        TagsButton.IsEnabled = model.Tags.Count > 0;
    }

    private MenuItem TagItem(string label, string? tag)
    {
        var item = new MenuItem { Header = label, Tag = tag, ToggleType = MenuItemToggleType.Radio };
        item.Click += (_, _) => model.SelectedTag = tag;
        return item;
    }

    private static void OpenMenu(object? sender, RoutedEventArgs e)
    {
        if (sender is Button button)
            button.ContextMenu?.Open(button);
    }

    private void ChangeSort(object? sender, RoutedEventArgs e)
    {
        if (sender is MenuItem { Tag: HostSort sort, Header: string label })
        {
            model.Sort = sort;
            SortButton.Content = sort == HostSort.SavedOrder ? "Sort" : $"Sort: {label}";
        }
    }

    private void ShowGrid(object? sender, RoutedEventArgs e) => model.IsList = false;
    private void ShowList(object? sender, RoutedEventArgs e) => model.IsList = true;

    private void ToggleTheme(object? sender, RoutedEventArgs e)
    {
        themePreviewChosen = true;
        SetTheme(ActualThemeVariant == ThemeVariant.Dark ? ThemeVariant.Light : ThemeVariant.Dark);
    }

    private void SetTheme(ThemeVariant theme)
    {
        // Default inherits from the application, including desktop color-scheme changes.
        if (Application.Current is { } app) app.RequestedThemeVariant = theme;
        RequestedThemeVariant = theme;
        UpdateThemeButton();
    }

    private void UpdateThemeButton() =>
        ThemeButton.Content = ActualThemeVariant == ThemeVariant.Light ? "Dark" : "Light";

    private void ConfigurePlatformWindowChrome()
    {
        WindowDecorations = WindowDecorations.Full;

        if (linux != null)
        {
            ApplyLinuxAppearance(linux, new AppSettingsDto());
        }
        else if (OperatingSystem.IsWindows())
        {
            // Native DWM frame with extended client area gives Windows 11 rounded corners,
            // drop shadow, Snap Layouts on Maximize hover, and eliminates the top black frame artifact.
            ExtendClientAreaToDecorationsHint = true;
            ExtendClientAreaTitleBarHeightHint = 51;
            WindowDrawnDecorations.SetTitleBarDecorations(this, TitleBarDecorations.None);
            WindowCaptionButtons.IsVisible = true;
            PropertyChanged += (_, args) =>
            {
                if (args.Property == OffScreenMarginProperty)
                    RootChromeGrid.Margin = OffScreenMargin;
            };
        }
        else if (OperatingSystem.IsMacOS())
        {
            // Native macOS traffic lights on the left; keep the top bar integrated without Windows buttons.
            ExtendClientAreaToDecorationsHint = true;
            ExtendClientAreaTitleBarHeightHint = 51;
            WindowDrawnDecorations.SetTitleBarDecorations(this, TitleBarDecorations.None);
            WindowCaptionButtons.IsVisible = false;
            TitleTabStrip.Margin = new Thickness(78, 0, 0, 0);
        }
        else
        {
            ExtendClientAreaToDecorationsHint = false;
            WindowCaptionButtons.IsVisible = false;
        }
    }

    private void DragWindow(object? sender, PointerPressedEventArgs e)
    {
        if (!ExtendClientAreaToDecorationsHint && WindowDecorations != WindowDecorations.BorderOnly)
            return;
        if (!e.GetCurrentPoint(this).Properties.IsLeftButtonPressed) return;
        if (linux != null && e.ClickCount == 2)
        {
            if (linux.DoubleClick == "minimize") WindowState = WindowState.Minimized;
            else if (linux.DoubleClick == "toggle-maximize") ToggleWindowSize(this, e);
            e.Handled = true;
        }
        else if (e.ClickCount == 1) BeginMoveDrag(e);
    }

    private void MinimizeWindow(object? sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;

    private void ToggleWindowSize(object? sender, RoutedEventArgs e)
    {
        if (ReferenceEquals(sender, TitleDragArea) && (linux != null || !ExtendClientAreaToDecorationsHint))
            return;
        WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;
    }

    private void CloseWindow(object? sender, RoutedEventArgs e) => Close();
}
