// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;

// A process for a profiler to be attached to. It throws before it says that it is
// ready, which no attached profiler can have seen, waits to be let go, and throws
// again, which a profiler that was attached in between sees. It then allocates
// enough for the runtime to sample, and says how many profiler libraries it holds.
const int Before = 3;
const int After = 5;
const int Buffers = 2000;
const int BufferLength = 10_000;

Throw(Before);
Console.WriteLine($"ATTACH_READY pid={Environment.ProcessId}");
if (Console.In.ReadLine() is null)
{
    // Whoever started the fixture went away without letting it go.
    Console.WriteLine("ATTACH_FIXTURE abandoned");
    return 3;
}

Throw(After);
long allocated = 0;
for (var index = 0; index < Buffers; index++)
{
    Holder.Buffer = new byte[BufferLength];
    allocated += Holder.Buffer.Length;
}

// The examples are libraries named after their packages. A runtime that turns a
// profiler away unloads its library again.
using var process = Process.GetCurrentProcess();
var libraries = process.Modules.Cast<ProcessModule>()
    .Count(module => module.ModuleName.Contains("_profiler", StringComparison.OrdinalIgnoreCase));
Console.WriteLine(
    $"ATTACH_FIXTURE before={Before} after={After} allocated={allocated} profiler_libraries={libraries}");
return 0;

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
