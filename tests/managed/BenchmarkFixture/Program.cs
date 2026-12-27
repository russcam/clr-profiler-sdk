// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
static class Program
{
    static long sink;
    [MethodImpl(MethodImplOptions.NoInlining)]
    static long Work(long value) => unchecked(value * 1664525 + 1013904223);
    static void Main(string[] args)
    {
        string workload = args.Length == 0 ? "startup" : args[0];
        if (workload == "startup")
        {
            // Measure process startup with minimal managed reporting. These metrics
            // are intentionally unmeasured, rather than fabricated as zero.
            Console.WriteLine("METRICS={\"workload\":\"startup\",\"wall_ms\":null,\"cpu_ms\":null,\"allocated_bytes\":null,\"peak_working_set\":null}");
            return;
        }
        RunWorkload(workload);
    }
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void RunWorkload(string workload)
    {
        using var process = Process.GetCurrentProcess();
        var cpu = process.TotalProcessorTime;
        long allocated = GC.GetTotalAllocatedBytes(true);
        var timer = Stopwatch.StartNew();
        switch (workload)
        {
            case "methods":
                for (int i=0;i<5_000_000;i++) sink=Work(sink);
                break;
            case "allocations":
                var ring = new byte[128][];
                for (int i=0;i<200_000;i++) ring[i%ring.Length]=new byte[128];
                GC.KeepAlive(ring);
                break;
            case "jit":
                for (int i=0;i<500;i++) {
                    var method=new DynamicMethod("Target"+i,typeof(int),Type.EmptyTypes);
                    var il=method.GetILGenerator(); il.Emit(OpCodes.Ldc_I4,i); il.Emit(OpCodes.Ret);
                    sink+=method.CreateDelegate<Func<int>>()();
                }
                break;
            case "concurrent":
                Parallel.For(0,8, _=> { long local=0; for(int i=0;i<500_000;i++) local=Work(local); Interlocked.Add(ref sink,local); });
                break;
            case "exceptions":
                for(int i=0;i<2000;i++) { try { throw new InvalidOperationException(); } catch(InvalidOperationException) { sink++; } }
                break;
            case "gc":
                for(int n=0;n<5;n++) { for(int i=0;i<20_000;i++) GC.KeepAlive(new byte[512]); GC.Collect(2,GCCollectionMode.Forced,true); }
                break;
            default: throw new ArgumentException(workload);
        }
        timer.Stop();
        long bytes=GC.GetTotalAllocatedBytes(true)-allocated;
        double cpuMs=(process.TotalProcessorTime-cpu).TotalMilliseconds;
        // All workload names are fixed ASCII constants validated by the switch.
        // Avoid reflection-based serialization skewing end-to-end measurements.
        Console.WriteLine(FormattableString.Invariant($"METRICS={{\"workload\":\"{workload}\",\"wall_ms\":{timer.Elapsed.TotalMilliseconds},\"cpu_ms\":{cpuMs},\"allocated_bytes\":{bytes},\"peak_working_set\":{process.PeakWorkingSet64},\"sink\":{sink}}}"));
    }
}
