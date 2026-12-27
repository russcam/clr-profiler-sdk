// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace ShutdownFixture;

internal static class Program
{
    [DllImport("shutdown-race-profiler", EntryPoint = "shutdown_race_state", CallingConvention = CallingConvention.Cdecl)]
    private static extern uint State();

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static int RaceTarget() => 42;

    private static int Main()
    {
        NativeLibrary.SetDllImportResolver(typeof(Program).Assembly, (_, _, _) =>
            NativeLibrary.Load(Environment.GetEnvironmentVariable("CORECLR_PROFILER_PATH")!));
        var worker = new Thread(() => RaceTarget()) { IsBackground = true };
        worker.Start();
        var deadline = Stopwatch.StartNew();
        while (State() != 1)
        {
            if (deadline.Elapsed > TimeSpan.FromSeconds(10)) return 1;
            Thread.Yield();
        }
        Console.WriteLine("SHUTDOWN_FIXTURE_READY");
        // The background thread remains inside its JIT callback while CLR shuts down.
        return 0;
    }
}
