// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;
using System.Runtime.CompilerServices;

namespace HandleFixture;

// The handle example holds an instance of each of these types with a handle of the kind that
// the name says. The fixture itself only ever refers to them weakly.
public sealed class WeaklyHeld { public long Value; }
public sealed class StronglyHeld { public long Value; }
public sealed class PinnedHeld { public long Value; }
// Held weakly by the example and strongly by the fixture, for as long as the process runs.
public sealed class Watched { public long Value; }
// Allocating one of these asks the example to say what its handles refer to.
public sealed class Report { }
// Allocating one of these asks the example to destroy its handles.
public sealed class Release { }

internal static class Program
{
    private const int Each = 4;
    // The requests are stored, so that the compiler cannot do without the allocations.
    private static object? request;
    private static Watched? watched;

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference[] Allocate<T>() where T : class, new()
    {
        var references = new WeakReference[Each];
        for (int i = 0; i < Each; i++) references[i] = new WeakReference(new T());
        return references;
    }

    private static void Collect()
    {
        GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true);
        GC.WaitForPendingFinalizers();
        GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true);
    }

    private static int Alive(WeakReference[] references) => references.Count(r => r.IsAlive);

    private static int Main()
    {
        watched = new Watched();
        var weak = Allocate<WeaklyHeld>();
        var strong = Allocate<StronglyHeld>();
        var pinned = Allocate<PinnedHeld>();
        Collect();
        // Nothing in the fixture refers to these objects any more. The ones that are still
        // there are the ones that a handle of the profiler keeps.
        Console.WriteLine($"HANDLE_FIXTURE_HELD weak={Alive(weak)}/{Each} strong={Alive(strong)}/{Each} pinned={Alive(pinned)}/{Each}");
        Volatile.Write(ref request, new Report());
        Volatile.Write(ref request, new Release());
        // The profiler destroys its handles on a thread of its own, so the objects go a little
        // later. Without a profiler they are gone already.
        var waited = Stopwatch.StartNew();
        while (Alive(strong) + Alive(pinned) != 0 && waited.Elapsed < TimeSpan.FromSeconds(10))
        {
            Thread.Sleep(1);
            Collect();
        }
        Console.WriteLine($"HANDLE_FIXTURE_RELEASED strong={Alive(strong)}/{Each} pinned={Alive(pinned)}/{Each}");
        GC.KeepAlive(watched);
        return 0;
    }
}
