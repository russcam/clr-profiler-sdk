// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

// Allocates a known volume of two marker types, for a profiler that samples allocations.
// The volumes are the runtime's own count of the bytes that this thread allocated, which
// does not depend on the events that the profiler reads.

using System.Runtime.CompilerServices;

namespace AllocationSamplingFixture;

/// <summary>An object of the small object heap: a header and eight 64-bit fields.</summary>
internal sealed class SmallMarker(long value)
{
    public long A = value, B = value, C = value, D = value, E = value, F = value, G = value, H = value;
}

/// <summary>The element of an array that is long enough for the large object heap.</summary>
internal readonly struct LargeMarker(long value)
{
    public readonly long Value = value;
}

internal static class Program
{
    private const int Small = 2_000_000;
    private const int Large = 400;
    private const int LargeLength = 20_000;

    /// <summary>
    /// Holds the newest marker, so that every marker escapes its method and the compiler
    /// cannot put it on the stack.
    /// </summary>
    private static object? newest;

    private static int Main()
    {
        // Each loop runs once before it is measured, so that the measured runs compile
        // nothing and allocate nothing but markers.
        AllocateSmall(1);
        AllocateLarge(1);

        long before = GC.GetAllocatedBytesForCurrentThread();
        AllocateSmall(Small);
        long small = GC.GetAllocatedBytesForCurrentThread() - before;

        before = GC.GetAllocatedBytesForCurrentThread();
        AllocateLarge(Large);
        long large = GC.GetAllocatedBytesForCurrentThread() - before;

        Console.WriteLine(
            $"ALLOCATION_FIXTURE small={Small} small_bytes={small} large={Large} large_bytes={large}");
        GC.KeepAlive(newest);
        return 0;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void AllocateSmall(int count)
    {
        for (int i = 0; i < count; i++)
        {
            newest = new SmallMarker(i);
        }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void AllocateLarge(int count)
    {
        for (int i = 0; i < count; i++)
        {
            newest = new LargeMarker[LargeLength];
        }
    }
}
