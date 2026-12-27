// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Loader;

namespace RuntimeFixture;
public sealed class Payload { public long Value; }
public static class Program
{
    public static int Hits;
    public static int FinallyCount;
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void Hit() => Interlocked.Increment(ref Hits);
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int CoverageWork(int x)
    {
        try
        {
            switch (x)
            {
                case 0: return 11;
                case 1: return 13;
                case 2: return 17;
                case 3: return 19;
                case 4: return 23;
                case 5: return 29;
                case 6: return 31;
                default: return 37;
            }
        }
        finally { Interlocked.Increment(ref FinallyCount); }
    }
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Target() => 41;
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Work(int x) => x + 1;
    [MethodImpl(MethodImplOptions.NoInlining)]
    static WeakReference ExerciseCollectible(int index)
    {
        var context = new AssemblyLoadContext("sdk-stress-" + index, isCollectible: true);
        var assembly = context.LoadFromAssemblyPath(typeof(Program).Assembly.Location);
        var work = assembly.GetType("RuntimeFixture.Program")!.GetMethod("Work")!;
        for (int i = 0; i < 100; i++)
            if ((int)work.Invoke(null, new object[] { i })! != i + 1)
                throw new InvalidOperationException("Collectible method result changed");
        var payload = Activator.CreateInstance(assembly.GetType("RuntimeFixture.Payload")!);
        GC.KeepAlive(payload);
        var weak = new WeakReference(context);
        context.Unload();
        return weak;
    }
    static void StressCollectible()
    {
        var contexts = new WeakReference[64];
        Parallel.For(0, contexts.Length, i => contexts[i] = ExerciseCollectible(i));
        for (int attempt = 0; attempt < 100 && contexts.Any(c => c.IsAlive); attempt++)
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            Thread.Sleep(10);
        }
        int unloaded = contexts.Count(c => !c.IsAlive);
        Console.WriteLine($"COLLECTIBLE_UNLOADED={unloaded}/64");
        if (unloaded != 64) throw new InvalidOperationException("Collectible contexts survived");
    }
    public static int Main(string[] args)
    {
        if (args.Contains("--module-metadata"))
        {
            var module = typeof(Program).Module;
            var target = typeof(Program).GetMethod(nameof(Target))!;
            Console.WriteLine($"MODULE_EXPECTED name={module.ScopeName} mvid={module.ModuleVersionId:D} metadata_version={module.Assembly.ImageRuntimeVersion} token=0x{module.MetadataToken:x8} types={module.GetTypes().Length}");
            Console.WriteLine($"TYPE_EXPECTED name={typeof(Program).FullName} token=0x{typeof(Program).MetadataToken:x8} attributes=0x{(int)typeof(Program).Attributes:x8}");
            Console.WriteLine($"METHOD_EXPECTED name={target.Name} token=0x{target.MetadataToken:x8}");
            AssemblyMetadataFixture.Run();
        }
        int expected = args.Contains("--rejit") ? 42 : 41;
        int observed = Target();
        var timer = Stopwatch.StartNew();
        while (observed != expected && timer.ElapsedMilliseconds < 15000)
        {
            Thread.Sleep(10);
            observed = Target();
        }
        Parallel.For(0, 8, worker => {
            var objects = new Payload[2000];
            for (int i = 0; i < objects.Length; i++) objects[i] = new Payload { Value = Work(i) };
            for (int i = 0; i < 20; i++)
            {
                try { throw new InvalidOperationException("fixture"); }
                catch (InvalidOperationException) { }
            }
            GC.KeepAlive(objects);
        });
        GC.Collect(2, GCCollectionMode.Forced, true, true);
        GC.WaitForPendingFinalizers();
        if (args.Contains("--stress")) StressCollectible();
        int coverageSum = Enumerable.Range(0, 8).Sum(CoverageWork);
        Console.WriteLine($"COVERAGE_HITS={Hits} FINALLY_COUNT={FinallyCount} SUM={coverageSum}");
        if (coverageSum != 180 || FinallyCount != 8 || Hits != (args.Contains("--coverage") ? 8 : 0)) return 3;
        if (args.Contains("--rejit"))
        {
            // The example's unsafe requester requires completion before shutdown.
            // Poll a nonblocking native export, allowing CLR suspension for ReJIT.
            nint native = NativeLibrary.Load(Environment.GetEnvironmentVariable("CORECLR_PROFILER_PATH")!);
            var done = Marshal.GetDelegateForFunctionPointer<IsDone>(NativeLibrary.GetExport(native, "sdk_rejit_worker_finished"));
            while (done() == 0 && timer.ElapsedMilliseconds < 15000) Thread.Sleep(10);
            if (done() == 0) return 2;
            // Keep the startup profiler library loaded through CLR shutdown.
        }
        Console.WriteLine($"RUNTIME_RESULT={observed} WORKERS=8 ALLOCATIONS=16000 EXCEPTIONS=160 RUNTIME={Environment.Version}");
        return observed == expected ? 0 : 1;
    }
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int IsDone();
}
