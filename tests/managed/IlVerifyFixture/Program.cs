// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

// Method bodies for ILVerify differential testing: every shape of control flow and
// exception handling that the C# compiler produces, each with a deterministic result.
// `cargo xtask verify-il` rewrites these bodies, verifies them and runs this program
// again, so a line of output that changes is a transformation that changed behaviour.

using System.Runtime.CompilerServices;

namespace IlVerifyFixture;

/// <summary>What inserted probes call.</summary>
public static class Probes
{
    private static int s_hits;

    public static int Hits => Volatile.Read(ref s_hits);

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void Hit() => Interlocked.Increment(ref s_hits);
}

public interface IShape
{
    int Sides { get; }
}

public struct Square : IShape
{
    public int Side;

    public readonly int Sides => 4;

    public override readonly string ToString() => $"square {Side}";
}

public class Polygon(int sides) : IShape
{
    public virtual int Sides { get; } = sides;

    public virtual int Area(int scale) => Sides * scale;
}

public sealed class Triangle() : Polygon(3)
{
    public override int Area(int scale) => base.Area(scale) / 2;
}

public static class Shapes
{
    private static volatile int s_volatile = 7;
    private static readonly object s_gate = new();
    private static readonly int[] s_table = [3, 1, 4, 1, 5, 9, 2, 6];

    public static int Arithmetic(int a, int b) => (a + b) * (a - b) / (b == 0 ? 1 : b) ^ (a << 2) | (b >> 1);

    public static int Loop(int count)
    {
        var total = 0;
        for (var i = 0; i < count; i++)
        {
            if (i % 3 == 0) continue;
            if (i > 40) break;
            total += i;
        }
        var j = count;
        while (j > 0) total -= j-- & 1;
        do total++; while (total < 0);
        return total;
    }

    public static int Switch(int value) => value switch
    {
        0 => 10,
        1 => 20,
        2 => 30,
        3 => 40,
        4 => 50,
        5 => 60,
        _ => -1,
    };

    public static int StringSwitch(string value) => value switch
    {
        "alpha" => 1,
        "beta" => 2,
        "gamma" => 3,
        "delta" => 4,
        "epsilon" => 5,
        "zeta" => 6,
        "eta" => 7,
        _ => 0,
    };

    public static int TryCatch(int value)
    {
        try
        {
            return checked(value * 1_000_000);
        }
        catch (OverflowException)
        {
            return -1;
        }
    }

    // A loop whose body starts with a protected block: the branch back to the body goes
    // to the first instruction of the block from outside it.
    public static int LoopOverTry(int count)
    {
        var total = 0;
        for (var i = 0; i < count; i++)
        {
            try
            {
                total += checked(i * 500_000_000);
            }
            catch (OverflowException)
            {
                total -= i;
            }
        }
        return total;
    }

    // A loop that is the whole of a protected block: the branch back goes to the first
    // instruction of the block from inside it.
    public static int LoopInTry(int count)
    {
        var total = 0;
        try
        {
            do
            {
                total += checked(count * 300_000_000);
                count--;
            }
            while (count > 0);
        }
        catch (OverflowException)
        {
            total = -total - 1;
        }
        return total;
    }

    public static int TryFinally(int value)
    {
        var result = value;
        try
        {
            if (value > 2) return result * 2;
            result += 5;
        }
        finally
        {
            result = Interlocked.Increment(ref result);
        }
        return result;
    }

    public static int Filter(int value)
    {
        try
        {
            if (value % 2 == 0) throw new InvalidOperationException(value.ToString());
            return value;
        }
        catch (InvalidOperationException e) when (e.Message.Length == 1)
        {
            return -value;
        }
        catch (InvalidOperationException)
        {
            return 1000;
        }
    }

    public static int Nested(int value)
    {
        var total = 0;
        for (var i = 0; i < value; i++)
        {
            try
            {
                try
                {
                    if (i == 2) throw new ArgumentException("two");
                    total += i;
                }
                catch (ArgumentException)
                {
                    total += 100;
                    try
                    {
                        if (value > 3) throw;
                    }
                    finally
                    {
                        total += 1000;
                    }
                }
                finally
                {
                    total++;
                }
            }
            catch (ArgumentException e) when (e.ParamName is null)
            {
                total += 10_000;
            }
        }
        return total;
    }

    public static int Lock(int value)
    {
        lock (s_gate)
        {
            return value + s_volatile;
        }
    }

    public static int Closures(int value)
    {
        var captured = value;
        Func<int, int> add = x => x + captured;
        int Local(int x) => add(x) * 2;
        captured++;
        return Local(3) + s_table.Where(entry => entry > captured % 5).Sum();
    }

    public static int Generic<T>(T shape, int scale) where T : IShape => shape.Sides * scale + shape.ToString()!.Length;

    public static int Virtual(Polygon polygon, object boxed) =>
        polygon.Area(4) + (boxed is IShape shape ? shape.Sides : boxed is string text ? text.Length : -1);

    public static int Arrays(int size)
    {
        var values = new long[size];
        for (var i = 0; i < values.Length; i++) values[i] = i * i;
        long total = 0;
        foreach (var value in values) total += value;
        var list = new List<int> { 1, 2, 3 };
        foreach (var value in list) total += value;
        return (int)total;
    }

    public static int References(int value)
    {
        static void Increase(ref int target, out int old)
        {
            old = target;
            target += 10;
        }

        var square = new Square { Side = value };
        ref var side = ref square.Side;
        Increase(ref side, out var before);
        return square.Side + before;
    }

    public static IEnumerable<int> Iterator(int count)
    {
        for (var i = 0; i < count; i++)
        {
            try
            {
                yield return i * 2;
            }
            finally
            {
                s_volatile++;
            }
        }
    }

    public static async Task<int> Async(int value)
    {
        var total = value;
        for (var i = 0; i < 3; i++)
        {
            await Task.Yield();
            try
            {
                total += await Task.FromResult(i);
                if (i == value) throw new InvalidOperationException();
            }
            catch (InvalidOperationException)
            {
                total += 100;
            }
        }
        return total;
    }

    // A delegate over a virtual method and one over a static method, which are verifiable
    // only as `dup; ldvirtftn; newobj` and `ldftn; newobj`.
    public static int Delegates(Polygon polygon, int scale)
    {
        Func<int, int> area = polygon.Area;
        Func<int, int> twice = Twice;
        return area(scale) + twice(scale);

        static int Twice(int value) => value * 2;
    }

    // `localloc` is never verifiable, so this method has a verification error before any
    // rewriting, which it may keep and must not add to.
    public static int StackAllocated(int count)
    {
        Span<int> values = stackalloc int[4];
        for (var i = 0; i < count; i++) values[i % values.Length] += i;
        return values[0] + values[1] * 10 + values[2] * 100 + values[3] * 1000;
    }

    public static double Floats(double value)
    {
        var result = Math.Sqrt(value) * 2.5f;
        return double.IsNaN(result) ? -1 : result > 1e6 ? 1e6 : result;
    }

    // Long enough for branches that do not fit one byte.
    public static int Long(int value)
    {
        var total = 0;
        if (value > 0)
        {
            total += Switch(value) + Loop(value) + Arithmetic(value, 1) + TryCatch(value);
            total += Switch(value + 1) + Loop(value + 1) + Arithmetic(value, 2) + TryCatch(value + 1);
            total += Switch(value + 2) + Loop(value + 2) + Arithmetic(value, 3) + TryCatch(value + 2);
            total += Switch(value + 3) + Loop(value + 3) + Arithmetic(value, 4) + TryCatch(value + 3);
            total += Switch(value + 4) + Loop(value + 4) + Arithmetic(value, 5) + TryCatch(value + 4);
            total += Switch(value + 5) + Loop(value + 5) + Arithmetic(value, 6) + TryCatch(value + 5);
        }
        else
        {
            total -= Switch(value) - Loop(-value) - Arithmetic(value, 7) - TryFinally(value);
        }
        return total;
    }
}

public static class Program
{
    public static int Main()
    {
        static string Each<T>(Func<int, T> method) =>
            string.Join(',', Enumerable.Range(0, 6).Select(method));

        Console.WriteLine($"Arithmetic={Each(i => Shapes.Arithmetic(i * 7, i))}");
        Console.WriteLine($"Loop={Each(i => Shapes.Loop(i * 11))}");
        Console.WriteLine($"Switch={Each(i => Shapes.Switch(i + 1))}");
        Console.WriteLine($"StringSwitch={Each(i => Shapes.StringSwitch(new[] { "alpha", "eta", "nu", "delta", "zeta", "" }[i]))}");
        Console.WriteLine($"TryCatch={Each(i => Shapes.TryCatch(i * 700))}");
        Console.WriteLine($"LoopOverTry={Each(i => Shapes.LoopOverTry(i + 3))}");
        Console.WriteLine($"LoopInTry={Each(i => Shapes.LoopInTry(i * 2))}");
        Console.WriteLine($"TryFinally={Each(Shapes.TryFinally)}");
        Console.WriteLine($"Filter={Each(i => Shapes.Filter(i * 5))}");
        Console.WriteLine($"Nested={Each(i => Shapes.Nested(i))}");
        Console.WriteLine($"Lock={Each(Shapes.Lock)}");
        Console.WriteLine($"Closures={Each(Shapes.Closures)}");
        Console.WriteLine($"Generic={Each(i => Shapes.Generic(new Square { Side = i }, i) + Shapes.Generic(new Triangle(), i))}");
        Console.WriteLine($"Virtual={Each(i => Shapes.Virtual(i % 2 == 0 ? new Polygon(i) : new Triangle(), i % 3 == 0 ? new Square() : i % 3 == 1 ? "text" : i))}");
        Console.WriteLine($"Arrays={Each(Shapes.Arrays)}");
        Console.WriteLine($"References={Each(Shapes.References)}");
        Console.WriteLine($"Iterator={Each(i => Shapes.Iterator(i).Sum())}");
        Console.WriteLine($"Async={Each(i => Shapes.Async(i).GetAwaiter().GetResult())}");
        Console.WriteLine($"Delegates={Each(i => Shapes.Delegates(i % 2 == 0 ? new Polygon(i) : new Triangle(), i))}");
        Console.WriteLine($"StackAllocated={Each(i => Shapes.StackAllocated(i * 3))}");
        Console.WriteLine($"Floats={Each(i => Shapes.Floats(i * 1e11))}");
        Console.WriteLine($"Long={Each(i => Shapes.Long(i - 2))}");
        Console.WriteLine($"HITS={Probes.Hits}");
        return 0;
    }
}
