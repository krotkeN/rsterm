using Avalonia.Controls;

namespace Rsterm.App.Controls;

public class ActionButton : Button
{
    public ActionButton() => Classes.Add("action");
    protected override Type StyleKeyOverride => typeof(Button);
}

public sealed class IconButton : ActionButton
{
    public IconButton() => Classes.Add("icon");
}

public sealed class NavRailItem : ActionButton
{
    public NavRailItem() => Classes.Add("rail");
}

public sealed class FolderChip : RadioButton
{
    public FolderChip() => Classes.Add("folder");
    protected override Type StyleKeyOverride => typeof(RadioButton);
}

public sealed class HostContextMenu : ContextMenu
{
    public HostContextMenu() => Classes.Add("host-menu");
    protected override Type StyleKeyOverride => typeof(ContextMenu);
}
