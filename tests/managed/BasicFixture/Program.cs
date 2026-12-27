// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;
using System.Runtime.CompilerServices;

namespace BasicFixture;

public static class Program
{
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Target() => 41;

    public static int Main(string[] args)
    {
        int expected = args.Contains("--profiled") ? 42 : 41;
        var timer = Stopwatch.StartNew();
        int observed;
        do
        {
            observed = Target();
            if (observed == expected) break;
            Thread.Sleep(20);
        } while (timer.Elapsed < TimeSpan.FromSeconds(15));
        Console.WriteLine($"BASIC_RESULT={observed}");
        Console.WriteLine($"RUNTIME={Environment.Version}");
        return observed == expected ? 0 : 1;
    }
}
