// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;
using System.Runtime.CompilerServices;

// Work for a profiler that samples the stacks of the threads. One thread spends the
// processor in a single function for a known time, and another waits for it. A sampler
// that looks at every thread finds both, and one that asks where the processor went
// has one right answer.
const int SpinMilliseconds = 1200;

using var done = new ManualResetEventSlim();
using var waiting = new ManualResetEventSlim();
var idle = new Thread(() => CpuSamplingWork.Idle(waiting, done)) { Name = "idle" };
idle.Start();
waiting.Wait();

var watch = Stopwatch.StartNew();
ulong checksum = CpuSamplingWork.Drive(TimeSpan.FromMilliseconds(SpinMilliseconds));
long spun = watch.ElapsedMilliseconds;

done.Set();
idle.Join();
Console.WriteLine(
    $"CPU_SAMPLING_FIXTURE spin_ms={spun} asked_ms={SpinMilliseconds} checksum_ok={checksum != 0}");
return 0;

internal static class CpuSamplingWork
{
    /// <summary>
    /// Calls <see cref="Spin"/> and does nothing else, so it is in the stack of every
    /// sample of the spinning thread and is never where the thread is.
    /// </summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static ulong Drive(TimeSpan duration)
    {
        // The addition after the call keeps the call from being a tail call, which
        // would take this function off the stack.
        return Spin(duration) + 1;
    }

    /// <summary>Spends the processor until the time is up, and calls nothing while it does.</summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static ulong Spin(TimeSpan duration)
    {
        long end = Stopwatch.GetTimestamp() + (long)(duration.TotalSeconds * Stopwatch.Frequency);
        ulong value = 0x9e3779b97f4a7c15;
        do
        {
            // The clock is read once for about a million steps. Reading it is a call,
            // and a thread that the runtime wants to stop can be stopped inside the
            // poll that follows such a call, where the sample finds a helper of the
            // runtime innermost and not this function. Rare calls keep that rare.
            for (int step = 0; step < 1 << 20; step++)
            {
                value ^= value << 13;
                value ^= value >> 7;
                value ^= value << 17;
            }
        }
        while (Stopwatch.GetTimestamp() < end);

        return value | 1;
    }

    /// <summary>Waits until the spinning is over, and so uses no processor.</summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void Idle(ManualResetEventSlim waiting, ManualResetEventSlim done)
    {
        waiting.Set();
        done.Wait();
    }
}
