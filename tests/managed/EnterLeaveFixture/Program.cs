// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;

// Calls for a profiler to count with enter and leave hooks. Each function of
// EnterLeaveWork is called a known number of times and is never inlined, so the
// counts of the hooks have one right answer. The results of the calls are checked as
// well: a hook runs between a call and the body of the function, so a hook that
// disturbs a register changes an argument or a result.
const int Calls = 1000;
const int Attempts = 400;
const int Depth = 40;
const int Descents = 25;
const int Tails = 300;

var ok = true;

double sum = 0;
for (var index = 0; index < Calls; index++)
{
    sum += EnterLeaveWork.Add(index, 0.5);
}

ok &= sum == Calls * (Calls - 1) / 2 + Calls * 0.5;

for (var index = 0; index < Calls; index++)
{
    var mixed = EnterLeaveWork.Mix(index, 1.5, 3, index * 0.25, -index, 2.0f, 7, 0.125);
    ok &= mixed.Whole == index + 3 - index + 7 && mixed.Real == 1.5 + index * 0.25 + 2.0 + 0.125;
}

var thrown = 0;
for (var index = 0; index < Attempts; index++)
{
    thrown += EnterLeaveWork.Catching(index);
}

ok &= thrown == Attempts / 4;

var descended = 0;
for (var index = 0; index < Descents; index++)
{
    descended += EnterLeaveWork.Descend(Depth);
}

ok &= descended == Descents * Depth;

// C# has no tail call, so the function that makes one is emitted.
var tail = Emitter.TailCaller();
long tails = 0;
for (var index = 0; index < Tails; index++)
{
    tails += tail(index);
}

ok &= tails == (long)Tails * (Tails - 1) / 2 + Tails;

var others = 0;
for (var index = 0; index < Calls; index++)
{
    others += EnterLeaveOther.Unhooked(index);
}

ok &= others == Calls;

Console.WriteLine(
    $"ENTER_LEAVE_FIXTURE add={Calls} mix={Calls} catching={Attempts} throwing={Attempts} thrown={thrown} " +
    $"descend={Descents * (Depth + 1)} tail={Tails} unhooked={Calls} results_ok={ok}");
return ok ? 0 : 1;

// The functions that the profiler counts.
internal static class EnterLeaveWork
{
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static double Add(int whole, double real) => whole + real;

    // Arguments in integer and floating-point registers and on the stack, and a result
    // that is returned through a hidden argument.
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static Mixed Mix(long a, double b, int c, double d, long e, float f, long g, double h) =>
        new(a + c + e + g, b + d + f + h, a);

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Catching(int attempt)
    {
        try
        {
            return Throwing(attempt);
        }
        catch (MarkerException)
        {
            return 1;
        }
    }

    // Left by an exception every fourth time, which calls no leave hook.
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Throwing(int attempt) => attempt % 4 == 0 ? throw new MarkerException() : 0;

    // The call is not the last thing that the function does, so it is no tail call.
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Descend(int depth) => depth == 0 ? 0 : 1 + Descend(depth - 1);
}

// A function that the profiler leaves alone.
internal static class EnterLeaveOther
{
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Unhooked(int value) => value >= 0 ? 1 : 0;
}

internal readonly record struct Mixed(long Whole, double Real, long First);

internal sealed class MarkerException : Exception;

internal static class Emitter
{
    // EnterLeaveEmitted.TailCaller(value) leaves by a tail call of
    // EnterLeaveEmitted.TailTarget(value), which returns value + 1 to the caller of
    // the first.
    public static Func<int, int> TailCaller()
    {
        var assembly = AssemblyBuilder.DefineDynamicAssembly(
            new AssemblyName("EnterLeaveEmitted"), AssemblyBuilderAccess.Run);
        var type = assembly.DefineDynamicModule("EnterLeaveEmitted").DefineType(
            "EnterLeaveEmitted", TypeAttributes.Public | TypeAttributes.Abstract | TypeAttributes.Sealed);
        const MethodAttributes Static = MethodAttributes.Public | MethodAttributes.Static;

        var target = type.DefineMethod("TailTarget", Static, typeof(int), [typeof(int)]);
        target.SetImplementationFlags(MethodImplAttributes.NoInlining);
        var code = target.GetILGenerator();
        code.Emit(OpCodes.Ldarg_0);
        code.Emit(OpCodes.Ldc_I4_1);
        code.Emit(OpCodes.Add);
        code.Emit(OpCodes.Ret);

        var caller = type.DefineMethod("TailCaller", Static, typeof(int), [typeof(int)]);
        caller.SetImplementationFlags(MethodImplAttributes.NoInlining);
        code = caller.GetILGenerator();
        code.Emit(OpCodes.Ldarg_0);
        code.Emit(OpCodes.Tailcall);
        code.Emit(OpCodes.Call, target);
        code.Emit(OpCodes.Ret);

        return type.CreateType().GetMethod("TailCaller")!.CreateDelegate<Func<int, int>>();
    }
}
