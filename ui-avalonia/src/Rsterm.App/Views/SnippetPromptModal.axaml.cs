using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Rsterm.Core;
using Rsterm.Core.Interop;

namespace Rsterm.App.Views;

public sealed partial class SnippetPromptModal : UserControl
{
    private readonly List<(string Name, TextBox Box)> inputs = [];
    private string template = "";

    public event Action? Cancelled;
    public event Action<string, bool>? Submitted;

    public SnippetPromptModal()
    {
        InitializeComponent();
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                args.Handled = true;
                Cancelled?.Invoke();
            }
        };
    }

    internal void Open(SavedSnippet snippet, SnippetVariableDto[] variables)
    {
        template = snippet.Command;
        SnippetTitle.Text = snippet.Name;
        FieldsPanel.Children.Clear();
        inputs.Clear();

        TextBox? firstBox = null;
        foreach (var variable in variables)
        {
            var label = new TextBlock
            {
                Text = variable.Default is not null ? $"{variable.Name} (default: {variable.Default})" : variable.Name,
                Classes = { "field-label" },
            };
            var box = new TextBox
            {
                Text = variable.Default ?? "",
                PlaceholderText = variable.Default ?? $"Enter {variable.Name}",
                Classes = { "field", "mono" },
            };
            AutomationProperties.SetName(box, $"Snippet parameter {variable.Name}");
            box.TextChanged += (_, _) => UpdatePreview();
            box.KeyDown += (_, args) =>
            {
                if (args.Key == Key.Enter)
                {
                    args.Handled = true;
                    Submit(execute: true);
                }
                else if (args.Key == Key.Escape)
                {
                    args.Handled = true;
                    Cancelled?.Invoke();
                }
            };
            inputs.Add((variable.Name, box));
            firstBox ??= box;
            FieldsPanel.Children.Add(new StackPanel { Spacing = 4, Children = { label, box } });
        }

        UpdatePreview();
        firstBox?.Focus();
        firstBox?.SelectAll();
    }

    private string RenderCurrent()
    {
        var values = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var (name, box) in inputs)
            values[name] = box.Text ?? "";
        return VaultClient.RenderSnippetTemplate(template, values);
    }

    private void UpdatePreview() => PreviewText.Text = RenderCurrent();

    private void Submit(bool execute) => Submitted?.Invoke(RenderCurrent(), execute);
    private void RunClicked(object? sender, RoutedEventArgs e) => Submit(execute: true);
    private void PasteClicked(object? sender, RoutedEventArgs e) => Submit(execute: false);
    private void CloseClicked(object? sender, RoutedEventArgs e) => Cancelled?.Invoke();
    private void BackdropPressed(object? sender, PointerPressedEventArgs e) => Cancelled?.Invoke();
}
