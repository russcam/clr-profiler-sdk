// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Runtime.CompilerServices;

namespace AssemblyLoaderFixture;

public static class Program
{
    // These bodies neither load nor reference the helper. The profiler injects
    // calls to its generated loader into Main and TriggerLoad.
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void TriggerLoad() => Console.WriteLine("LOAD_BARRIER_ORIGINAL");

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Target(int value)
    {
        Console.WriteLine($"TARGET_BODY value={value}");
        return value + 41;
    }

    public static int Main(string[] args)
    {
        Console.WriteLine($"APPLICATION_BEGIN no_startup_hook={string.IsNullOrEmpty(Environment.GetEnvironmentVariable("DOTNET_STARTUP_HOOKS"))}");
        var loader = typeof(Program).Assembly.GetType("__ClrProfilerSdk.AssemblyLoader");
        if (loader is not null)
        {
            var methods = loader.GetMethods(System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic
                | System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.DeclaredOnly);
            if (methods.Length != 2 || methods.Any(m => (m.MethodImplementationFlags & System.Reflection.MethodImplAttributes.NoInlining) == 0)) return 2;
            Console.WriteLine("LOADER_METHODS count=2 noinline=True");
        }
        if (args.Contains("--race-loader"))
        {
            // Compile the barrier without executing it, then race its initial
            // calls. Parallel.For joins all workers before helper-dependent JIT.
            RuntimeHelpers.PrepareMethod(typeof(Program).GetMethod(nameof(TriggerLoad))!.MethodHandle);
            Parallel.For(0, 32, _ => TriggerLoad());
        }
        else
        {
            TriggerLoad();
            TriggerLoad();
            Parallel.For(0, 16, _ => TriggerLoad());
        }
        int sum = 0;
        for (int value = 1; value <= 3; value++)
        {
            Console.WriteLine($"TARGET_CALL value={value}");
            int result = Target(value);
            sum += result;
            Console.WriteLine($"TARGET_RETURN value={value} result={result}");
        }
        bool loaded = AppDomain.CurrentDomain.GetAssemblies().Any(a => a.GetName().Name == "Sdk.LoadedProbes");
        Console.WriteLine($"ASSEMBLY_LOADER_RESULT sum={sum} helper_loaded={loaded}");
        return sum == 129 ? 0 : 1;
    }
}
