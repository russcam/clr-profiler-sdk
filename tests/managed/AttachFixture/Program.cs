// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;

// A process for a profiler to be attached to, detached from and attached to again.
// It throws before it is first ready, which no attached profiler can have seen. In
// each round it says that it is ready, waits to be let go, allocates enough for the
// runtime to sample, throws marker exceptions, and says how many profiler libraries
// it holds. Whoever lets it go can first ask it to wait for a detached profiler to
// be unloaded.
const int Before = 3;
const int After = 5;
const int Rounds = 2;
const int Buffers = 2000;
const int BufferLength = 10_000;

Throw(Before);
for (var round = 1; round <= Rounds; round++)
{
    Console.WriteLine($"ATTACH_READY pid={Environment.ProcessId} round={round}");
    if (!WaitToGo())
    {
        // Whoever started the fixture went away or said something else.
        Console.WriteLine("ATTACH_FIXTURE abandoned");
        return 3;
    }

    long allocated = 0;
    for (var index = 0; index < Buffers; index++)
    {
        Holder.Buffer = new byte[BufferLength];
        allocated += Holder.Buffer.Length;
    }

    Throw(After);
    Console.WriteLine(
        $"ATTACH_ROUND round={round} after={After} allocated={allocated} profiler_libraries={ProfilerLibraries()}");
}

Console.WriteLine($"ATTACH_FIXTURE before={Before} rounds={Rounds}");
return 0;

static bool WaitToGo()
{
    while (true)
    {
        // A fixture that nobody lets go ends by itself.
        var read = Console.In.ReadLineAsync();
        var line = read.Wait(TimeSpan.FromSeconds(30)) ? read.Result : null;
        switch (line)
        {
            case "go":
                return true;
            case "unloaded":
                // The runtime unloads a detached profiler right after it has released it.
                var waited = Stopwatch.StartNew();
                var libraries = ProfilerLibraries();
                while (libraries != 0 && waited.Elapsed < TimeSpan.FromSeconds(1))
                {
                    Thread.Sleep(10);
                    libraries = ProfilerLibraries();
                }

                Console.WriteLine($"ATTACH_UNLOADED profiler_libraries={libraries}");
                break;
            default:
                return false;
        }
    }
}

// The examples are libraries named after their packages.
static int ProfilerLibraries()
{
    using var process = Process.GetCurrentProcess();
    return process.Modules.Cast<ProcessModule>()
        .Count(module => module.ModuleName.Contains("_profiler", StringComparison.OrdinalIgnoreCase));
}

static void Throw(int count)
{
    for (var index = 0; index < count; index++)
    {
        try
        {
            throw new MarkerException();
        }
        catch (MarkerException)
        {
        }
    }
}

internal sealed class MarkerException : Exception;

internal static class Holder
{
    // A store that the compiler cannot remove keeps each allocation.
    public static byte[]? Buffer;
}
