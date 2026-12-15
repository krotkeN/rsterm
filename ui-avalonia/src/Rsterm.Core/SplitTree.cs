namespace Rsterm.Core;

public enum SplitAxis { Horizontal, Vertical }

public sealed class SplitTree<T>(T first) where T : class
{
    public abstract record Node;
    public sealed record Leaf(T Pane) : Node;
    public sealed record Branch(SplitAxis Axis, Node First, Node Second) : Node
    {
        private double fraction = 0.5;
        public double Fraction
        {
            get => fraction;
            set { if (double.IsFinite(value)) fraction = Math.Clamp(value, 0.1, 0.9); }
        }
    }

    public Node Root { get; private set; } = new Leaf(first);
    public T Active { get; private set; } = first;
    public int Count { get; private set; } = 1;
    public bool Broadcast { get; private set; }
    public IEnumerable<T> Panes => Enumerate(Root);

    public void Activate(T pane)
    {
        if (Panes.Contains(pane))
            Active = pane;
    }

    public void Split(T pane, SplitAxis axis)
    {
        if (Panes.Contains(pane))
            throw new ArgumentException("The pane already belongs to this tab.", nameof(pane));
        Root = Replace(Root, Active, leaf => new Branch(axis, leaf, new Leaf(pane)))!;
        Active = pane;
        Count++;
    }

    public bool Close(T pane)
    {
        if (Count == 1 || !Panes.Contains(pane))
            return false;
        Root = Replace(Root, pane, static _ => null)!;
        Count--;
        if (EqualityComparer<T>.Default.Equals(Active, pane))
            Active = Panes.First();
        if (Count == 1)
            Broadcast = false;
        return true;
    }

    public void SetBroadcast(bool enabled) => Broadcast = enabled && Count > 1;

    public IEnumerable<T> InputTargets(Func<T, bool> connected) =>
        Broadcast ? Panes.Where(connected) : connected(Active) ? [Active] : [];

    private static IEnumerable<T> Enumerate(Node node)
    {
        if (node is Leaf leaf)
        {
            yield return leaf.Pane;
            yield break;
        }
        var branch = (Branch)node;
        foreach (var pane in Enumerate(branch.First))
            yield return pane;
        foreach (var pane in Enumerate(branch.Second))
            yield return pane;
    }

    private static Node? Replace(Node node, T target, Func<Leaf, Node?> replace)
    {
        if (node is Leaf leaf)
            return EqualityComparer<T>.Default.Equals(leaf.Pane, target) ? replace(leaf) : leaf;
        var branch = (Branch)node;
        var left = Replace(branch.First, target, replace);
        var right = Replace(branch.Second, target, replace);
        if (left is null || right is null)
            return left ?? right;
        return ReferenceEquals(left, branch.First) && ReferenceEquals(right, branch.Second)
            ? branch : new Branch(branch.Axis, left, right) { Fraction = branch.Fraction };
    }
}
