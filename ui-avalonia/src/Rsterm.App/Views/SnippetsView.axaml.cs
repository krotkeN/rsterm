using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Rsterm.App.Controls;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class SnippetsView : UserControl
{
    private SavedSnippet[] snippets = [];
    private long? editingId;

    internal event Action<SavedSnippet>? RunRequested;
    public event Action? SnippetsChanged;

    public SnippetsView()
    {
        InitializeComponent();
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape && EditorOverlay.IsVisible)
            {
                EditorOverlay.IsVisible = false;
                args.Handled = true;
            }
        };
    }

    internal SavedSnippet[] CurrentSnippets => snippets;

    internal void Reload()
    {
        ErrorBanner.IsVisible = false;
        try
        {
            using var vault = VaultClient.Open();
            snippets = vault.ListSnippets();
            RenderList();
        }
        catch (VaultException error)
        {
            ErrorBanner.Text = error.Message;
            ErrorBanner.IsVisible = true;
        }
    }

    private void FilterChanged(object? sender, TextChangedEventArgs e) => RenderList();

    private void RenderList()
    {
        SnippetsList.Children.Clear();
        var query = FilterBox.Text?.Trim() ?? "";
        var filtered = snippets.Where(s =>
            query.Length == 0 ||
            s.Name.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            s.Command.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            s.Tags.Any(t => t.Contains(query, StringComparison.OrdinalIgnoreCase))).ToArray();

        if (filtered.Length == 0)
        {
            SnippetsList.Children.Add(new TextBlock
            {
                Text = snippets.Length == 0
                    ? "No snippets saved yet. Click + New Snippet to create one."
                    : "No snippets match this filter.",
                Classes = { "caption" },
            });
            return;
        }

        foreach (var snippet in filtered)
        {
            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 12 };
            var icon = new SvgIcon { Icon = "TerminalGlyph1", VerticalAlignment = VerticalAlignment.Center };
            icon[!SvgIcon.StrokeProperty] = new DynamicResourceExtension("text/secondary_readable.Brush");

            var vars = VaultClient.ParseSnippetVariables(snippet.Command);
            var header = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            header.Children.Add(new TextBlock { Text = snippet.Name, FontWeight = FontWeight.SemiBold, VerticalAlignment = VerticalAlignment.Center });
            if (vars.Length > 0)
            {
                var paramBadge = new Border
                {
                    Padding = new Thickness(6, 1),
                    CornerRadius = new CornerRadius(6),
                    Child = new TextBlock { Text = vars.Length == 1 ? "1 param" : $"{vars.Length} params", Classes = { "micro" } },
                };
                paramBadge[!Border.BackgroundProperty] = new DynamicResourceExtension("accents/warning_subtle.Brush");
                header.Children.Add(paramBadge);
            }
            foreach (var tag in snippet.Tags)
            {
                var tagBadge = new Border
                {
                    Padding = new Thickness(6, 1),
                    CornerRadius = new CornerRadius(6),
                    Child = new TextBlock { Text = tag, Classes = { "micro" } },
                };
                tagBadge[!Border.BackgroundProperty] = new DynamicResourceExtension("accents/primary_subtle.Brush");
                header.Children.Add(tagBadge);
            }

            var info = new StackPanel { Spacing = 3 };
            info.Children.Add(header);
            info.Children.Add(new TextBlock { Text = snippet.Command, Classes = { "mono" }, TextTrimming = TextTrimming.CharacterEllipsis });
            if (!string.IsNullOrWhiteSpace(snippet.Description))
                info.Children.Add(new TextBlock { Text = snippet.Description, Classes = { "caption" }, TextTrimming = TextTrimming.CharacterEllipsis });

            var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
            var runBtn = new ActionButton { Content = "Run" };
            runBtn.Click += (_, _) => RunRequested?.Invoke(snippet);
            var editBtn = new ActionButton { Content = "Edit" };
            editBtn.Click += (_, _) => OpenEdit(snippet);
            var deleteBtn = new ActionButton { Content = "Delete", Classes = { "danger" } };
            deleteBtn.Click += (_, _) => DeleteSnippet(snippet.Id);
            actions.Children.Add(runBtn);
            actions.Children.Add(editBtn);
            actions.Children.Add(deleteBtn);

            Grid.SetColumn(info, 1);
            Grid.SetColumn(actions, 2);
            grid.Children.Add(icon);
            grid.Children.Add(info);
            grid.Children.Add(actions);
            SnippetsList.Children.Add(new Border { Classes = { "list-row" }, Child = grid });
        }
    }

    private void OpenCreate(object? sender, RoutedEventArgs e)
    {
        editingId = null;
        EditorTitle.Text = "New Snippet";
        NameBox.Text = "";
        CommandBox.Text = "";
        TagsBox.Text = "";
        DescriptionBox.Text = "";
        EditorError.IsVisible = false;
        EditorOverlay.IsVisible = true;
        NameBox.Focus();
    }

    private void OpenEdit(SavedSnippet snippet)
    {
        editingId = snippet.Id;
        EditorTitle.Text = "Edit Snippet";
        NameBox.Text = snippet.Name;
        CommandBox.Text = snippet.Command;
        TagsBox.Text = string.Join(", ", snippet.Tags);
        DescriptionBox.Text = snippet.Description;
        EditorError.IsVisible = false;
        EditorOverlay.IsVisible = true;
        NameBox.Focus();
    }

    private void SaveSnippetClick(object? sender, RoutedEventArgs e)
    {
        EditorError.IsVisible = false;
        var tags = string.IsNullOrWhiteSpace(TagsBox.Text)
            ? Array.Empty<string>()
            : TagsBox.Text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        try
        {
            using var vault = VaultClient.Open();
            vault.SaveSnippet(new SaveSnippetRequest(
                editingId,
                NameBox.Text?.Trim() ?? "",
                CommandBox.Text ?? "",
                tags,
                DescriptionBox.Text?.Trim() ?? ""));
            EditorOverlay.IsVisible = false;
            Reload();
            SnippetsChanged?.Invoke();
        }
        catch (VaultException error)
        {
            EditorError.Text = error.Message;
            EditorError.IsVisible = true;
        }
    }

    private void DeleteSnippet(long id)
    {
        try
        {
            using var vault = VaultClient.Open();
            vault.DeleteSnippet(id);
            Reload();
            SnippetsChanged?.Invoke();
        }
        catch (VaultException error)
        {
            ErrorBanner.Text = error.Message;
            ErrorBanner.IsVisible = true;
        }
    }

    private void CloseEditor(object? sender, PointerPressedEventArgs e) => EditorOverlay.IsVisible = false;
    private void CloseEditorClick(object? sender, RoutedEventArgs e) => EditorOverlay.IsVisible = false;
}
