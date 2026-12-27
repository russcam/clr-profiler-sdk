// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

namespace Sdk.LoadedProbes;

// No StartupHook type and no startup-hook contract. The injected IL constructs
// this ordinary public class by name after Assembly.LoadFrom returns.
public sealed class Bootstrap
{
    private static int attempts;
    public Bootstrap()
    {
        Console.WriteLine($"HELPER_BOOTSTRAP_ATTEMPT={Interlocked.Increment(ref attempts)}");
        if (Environment.GetEnvironmentVariable("CLR_LOADER_TEST_RACE") == "1") Thread.Sleep(100);
        if (Environment.GetEnvironmentVariable("CLR_LOADER_TEST_THROW") == "1")
            throw new InvalidOperationException("test initialization failure");
        Hooks.Initialize();
        Console.WriteLine("HELPER_INITIALIZED");
    }
}

public static class Hooks
{
    private static int initialized;
    internal static void Initialize() => Volatile.Write(ref initialized, 1);
    public static void Enter()
    {
        if (Volatile.Read(ref initialized) != 0) Console.WriteLine("LOADED_PROBE_ENTER");
    }
    public static void Exit()
    {
        if (Volatile.Read(ref initialized) != 0) Console.WriteLine("LOADED_PROBE_EXIT");
    }
}
