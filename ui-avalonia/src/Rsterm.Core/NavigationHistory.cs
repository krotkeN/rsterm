namespace Rsterm.Core;

public enum VaultSection
{
    Hosts,
    Sftp,
    Keychain,
    Forwards,
    Snippets,
}

public sealed class NavigationHistory<T> where T : struct, Enum
{
    private readonly Stack<T> back = new();
    private readonly Stack<T> forward = new();

    public bool CanGoBack => back.Count > 0;
    public bool CanGoForward => forward.Count > 0;

    public void Visit(T current, T next)
    {
        if (EqualityComparer<T>.Default.Equals(current, next))
            return;
        back.Push(current);
        forward.Clear();
    }

    public T? StepBack(T current)
    {
        while (back.Count > 0 && EqualityComparer<T>.Default.Equals(back.Peek(), current))
            back.Pop();
        if (back.Count == 0)
            return null;
        var next = back.Pop();
        forward.Push(current);
        return next;
    }

    public T? StepForward(T current)
    {
        while (forward.Count > 0 && EqualityComparer<T>.Default.Equals(forward.Peek(), current))
            forward.Pop();
        if (forward.Count == 0)
            return null;
        var next = forward.Pop();
        back.Push(current);
        return next;
    }
}
