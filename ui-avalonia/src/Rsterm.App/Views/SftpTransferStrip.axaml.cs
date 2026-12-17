using System.Diagnostics;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.MarkupExtensions;
using Avalonia.Media;
using Rsterm.App.Controls;
using Rsterm.Core;

namespace Rsterm.App.Views;

public sealed partial class SftpTransferStrip : UserControl
{
    private sealed class TransferItem
    {
        public ulong Id { get; init; }
        public string Name { get; set; } = "";
        public string Direction { get; set; } = "upload";
        public string Status { get; set; } = "queued";
        public ulong Bytes { get; set; }
        public ulong? Total { get; set; }
        public double Rate { get; set; }
        public string? Error { get; set; }
    }

    private sealed class EditItem
    {
        public ulong EditId { get; init; }
        public string DisplayName { get; set; } = "";
        public string RemotePath { get; set; } = "";
        public string LocalPath { get; set; } = "";
        public string Status { get; set; } = "watching";
        public string Message { get; set; } = "";
    }

    private bool compact;
    private bool renderQueued;
    private readonly Dictionary<ulong, TransferItem> transfers = [];
    private readonly Dictionary<ulong, EditItem> edits = [];

    public event Action<ulong>? CancelTransferRequested;
    public event Action<ulong>? RetryEditRequested;
    public event Action<ulong>? StopEditRequested;

    public SftpTransferStrip()
    {
        InitializeComponent();
        SizeChanged += (_, e) =>
        {
            var next = e.NewSize.Width < 540;
            if (next == compact) return;
            compact = next;
            Render();
        };
    }

    internal void RegisterTransfer(ulong id, string name, string direction)
    {
        // A fast native transfer may already have reported completion before the queue call returns.
        if (transfers.ContainsKey(id)) return;
        transfers[id] = new TransferItem { Id = id, Name = name, Direction = direction, Status = "queued" };
        Render();
    }

    internal void RegisterEdit(StartedEditDto started)
    {
        if (edits.ContainsKey(started.EditId)) return;
        edits[started.EditId] = new EditItem
        {
            EditId = started.EditId,
            DisplayName = started.DisplayName,
            RemotePath = started.RemotePath,
            LocalPath = started.LocalPath,
            Status = started.Status,
            Message = $"Watching {started.DisplayName}",
        };
        Render();
    }

    internal void ApplyEvent(SftpEventDto ev)
    {
        switch (ev.Kind)
        {
            case "transferProgress":
                if (!transfers.TryGetValue(ev.Id, out var item))
                {
                    item = new TransferItem { Id = ev.Id };
                    transfers[ev.Id] = item;
                }
                item.Name = ev.Name ?? item.Name;
                item.Direction = ev.Direction ?? item.Direction;
                item.Status = ev.Status ?? item.Status;
                item.Bytes = ev.Bytes;
                item.Total = ev.Total;
                item.Rate = ev.BytesPerSecond;
                item.Error = ev.Error;
                Render();
                break;
            case "editStatus":
                if (!edits.TryGetValue(ev.EditId, out var edit))
                {
                    edit = new EditItem { EditId = ev.EditId };
                    edits[ev.EditId] = edit;
                }
                edit.DisplayName = ev.DisplayName ?? edit.DisplayName;
                edit.RemotePath = ev.RemotePath ?? edit.RemotePath;
                edit.LocalPath = ev.LocalPath ?? edit.LocalPath;
                edit.Status = ev.Status ?? edit.Status;
                edit.Message = ev.Message ?? edit.Message;
                Render();
                break;
        }
    }

    internal void RemoveEdit(ulong editId)
    {
        edits.Remove(editId);
        Render();
    }

    internal void Reset()
    {
        transfers.Clear();
        edits.Clear();
        Render();
    }

    private void ClearFinishedClicked(object? sender, RoutedEventArgs e)
    {
        foreach (var id in transfers.Values.Where(t => t.Status is "completed" or "cancelled" or "failed").Select(t => t.Id).ToArray())
            transfers.Remove(id);
        Render();
    }

    private void Render()
    {
        if (renderQueued) return;
        renderQueued = true;
        Avalonia.Threading.Dispatcher.UIThread.Post(RenderRows, Avalonia.Threading.DispatcherPriority.Render);
    }

    private void RenderRows()
    {
        renderQueued = false;
        EditsList.Children.Clear();
        TransfersList.Children.Clear();

        foreach (var edit in edits.Values.OrderBy(e => e.EditId))
        {
            var grid = new Grid
            {
                ColumnDefinitions = new ColumnDefinitions(compact ? "Auto,*" : "Auto,*,Auto"),
                RowDefinitions = new RowDefinitions(compact ? "Auto,Auto" : "Auto"),
                ColumnSpacing = 8, RowSpacing = 4,
            };
            var badge = new Border
            {
                Padding = new Thickness(7, 2),
                CornerRadius = new CornerRadius(6),
                VerticalAlignment = VerticalAlignment.Center,
                Child = new TextBlock
                {
                    Text = edit.Status switch
                    {
                        "uploaded" => "Uploaded",
                        "uploading" => "Uploading",
                        "failed" => "Failed",
                        _ => "Watching",
                    },
                    Classes = { "micro" },
                },
            };
            badge[!Border.BackgroundProperty] = new DynamicResourceExtension(edit.Status switch
            {
                "uploaded" => "accents/success_subtle.Brush",
                "failed" => "accents/danger_subtle.Brush",
                "uploading" => "accents/warning_subtle.Brush",
                _ => "accents/primary_subtle.Brush",
            });

            var info = new TextBlock
            {
                Text = string.IsNullOrWhiteSpace(edit.Message) ? $"{edit.DisplayName} ({edit.RemotePath})" : edit.Message,
                Classes = { "mono" },
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis,
            };

            ToolTip.SetTip(info, $"{edit.Message}\n{edit.LocalPath}");
            var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
            if (edit.Status == "failed")
            {
                var retry = new ActionButton { Content = "Retry", Height = 24, FontSize = 11 };
                retry.Click += (_, _) => RetryEditRequested?.Invoke(edit.EditId);
                actions.Children.Add(retry);
            }
            if (!string.IsNullOrWhiteSpace(edit.LocalPath))
            {
                var reveal = new ActionButton { Content = compact ? "Reveal" : "Reveal Local Copy", Classes = { "quiet" }, Height = 24, FontSize = 11 };
                reveal.Click += (_, _) => RevealLocalFile(edit.LocalPath);
                actions.Children.Add(reveal);
            }
            var stop = new ActionButton { Content = "Stop", Classes = { "quiet" }, Height = 24, FontSize = 11 };
            stop.Click += (_, _) => StopEditRequested?.Invoke(edit.EditId);
            actions.Children.Add(stop);

            Grid.SetColumn(info, 1);
            if (compact)
            {
                Grid.SetRow(actions, 1);
                Grid.SetColumnSpan(actions, 2);
            }
            else Grid.SetColumn(actions, 2);
            grid.Children.Add(badge);
            grid.Children.Add(info);
            grid.Children.Add(actions);
            EditsList.Children.Add(grid);
        }

        ulong totalBytes = 0;
        ulong totalExpected = 0;
        var runningCount = 0;
        var finishedCount = 0;
        foreach (var t in transfers.Values.OrderByDescending(x => x.Status is "queued" or "active").ThenByDescending(x => x.Id))
        {
            var running = t.Status is "queued" or "active";
            if (running) runningCount++;
            else finishedCount++;
            totalBytes += t.Bytes;
            if (t.Total is ulong tot) totalExpected += tot;

            var grid = new Grid
            {
                ColumnDefinitions = new ColumnDefinitions(compact ? "*,Auto" : "*,*,120,Auto"),
                RowDefinitions = new RowDefinitions(compact ? "Auto,Auto,Auto" : "Auto"),
                ColumnSpacing = 8, RowSpacing = 4,
            };
            var dirLabel = t.Direction == "download" ? "↓" : "↑";
            var label = new TextBlock
            {
                Text = $"{dirLabel} {t.Name}",
                FontSize = 12,
                FontWeight = FontWeight.Medium,
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis,
            };
            var detailText = t.Status switch
            {
                "completed" => $"Completed · {SftpHelpers.FormatSize(t.Total ?? t.Bytes)}",
                "cancelled" => "Cancelled",
                "failed" => t.Error ?? "Transfer failed",
                _ => t.Total is ulong max && max > 0
                    ? $"{SftpHelpers.FormatSize(t.Bytes)} / {SftpHelpers.FormatSize(max)}  {SftpHelpers.FormatRate(t.Rate)}"
                    : $"{SftpHelpers.FormatSize(t.Bytes)}  {SftpHelpers.FormatRate(t.Rate)}",
            };
            var detail = new TextBlock
            {
                Text = detailText,
                Classes = { t.Status == "failed" ? "error" : "mono" },
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis,
            };

            var progress = new ProgressBar
            {
                Minimum = 0,
                Maximum = 100,
                Height = 6,
                VerticalAlignment = VerticalAlignment.Center,
                Value = t.Status == "completed"
                    ? 100
                    : t.Total is ulong maxBytes && maxBytes > 0
                        ? Math.Clamp((double)t.Bytes * 100.0 / maxBytes, 0, 100)
                        : 0,
                IsIndeterminate = running && (t.Total is null or 0),
            };

            ToolTip.SetTip(label, t.Name);
            ToolTip.SetTip(detail, detailText);
            if (compact)
            {
                Grid.SetRow(detail, 1);
                Grid.SetColumnSpan(detail, 2);
                Grid.SetRow(progress, 2);
                Grid.SetColumnSpan(progress, 2);
            }
            else
            {
                Grid.SetColumn(detail, 1);
                Grid.SetColumn(progress, 2);
            }
            grid.Children.Add(label);
            grid.Children.Add(detail);
            grid.Children.Add(progress);

            if (running)
            {
                var cancel = new ActionButton { Content = "Cancel", Height = 22, FontSize = 11 };
                cancel.Click += (_, _) => CancelTransferRequested?.Invoke(t.Id);
                Grid.SetColumn(cancel, compact ? 1 : 3);
                grid.Children.Add(cancel);
            }
            TransfersList.Children.Add(grid);
        }

        AggregateSummary.Text = runningCount > 0
            ? $"{runningCount} active {(runningCount == 1 ? "transfer" : "transfers")} · {SftpHelpers.FormatSize(totalBytes)}{(totalExpected > 0 ? $" / {SftpHelpers.FormatSize(totalExpected)}" : "")}"
            : $"{finishedCount} finished {(finishedCount == 1 ? "transfer" : "transfers")}";
        ClearCompletedBtn.IsVisible = finishedCount > 0;
        EditsContainer.IsVisible = edits.Count > 0;
        TransfersContainer.IsVisible = transfers.Count > 0;
        StripRoot.IsVisible = EditsContainer.IsVisible || TransfersContainer.IsVisible;
    }

    private static void RevealLocalFile(string localPath)
    {
        try
        {
            if (OperatingSystem.IsWindows())
                Process.Start(new ProcessStartInfo("explorer.exe", $"/select,\"{localPath}\"") { UseShellExecute = true });
            else if (OperatingSystem.IsMacOS())
                Process.Start(new ProcessStartInfo("open", $"-R \"{localPath}\"") { UseShellExecute = true });
            else if (Path.GetDirectoryName(localPath) is { } dir)
                Process.Start(new ProcessStartInfo("xdg-open", dir) { UseShellExecute = true });
        }
        catch { }
    }
}
