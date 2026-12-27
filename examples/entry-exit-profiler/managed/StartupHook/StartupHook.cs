// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Reflection;
using System.Reflection.Emit;

// The startup hook contract requires this exact unnamespaced type and method.
internal static class StartupHook
{
    public static void Initialize()
    {
        var builder = AssemblyBuilder.DefineDynamicAssembly(
            new AssemblyName("Sdk.DynamicProbes") { Version = new Version(1, 0, 0, 0) },
            AssemblyBuilderAccess.Run);
        var module = builder.DefineDynamicModule("Sdk.DynamicProbes.Module");
        var type = module.DefineType("Sdk.DynamicProbes.Hooks",
            TypeAttributes.Public | TypeAttributes.Abstract | TypeAttributes.Sealed);
        var writeLine = typeof(Console).GetMethod(nameof(Console.WriteLine), [typeof(string)])!;
        foreach (var name in new[] { "Enter", "Exit" })
        {
            var method = type.DefineMethod(name, MethodAttributes.Public | MethodAttributes.Static,
                typeof(void), Type.EmptyTypes);
            var il = method.GetILGenerator();
            il.Emit(OpCodes.Ldstr, "PROBE_" + name.ToUpperInvariant());
            il.Emit(OpCodes.Call, writeLine);
            il.Emit(OpCodes.Ret);
        }
        var hooks = type.CreateType()!;
        var assembly = hooks.Assembly; // The baked runtime assembly, not the builder.
        // Dynamic assemblies have no file to probe, and CoreCLR rejects them as
        // AssemblyLoadContext.Resolving results. AssemblyResolve permits them.
        // Resolve only this exact identity; the handler roots the helper as well.
        AppDomain.CurrentDomain.AssemblyResolve += (_, requested) =>
            requested.Name == assembly.FullName ? assembly : null;
        var methods = hooks.GetMethods(BindingFlags.DeclaredOnly | BindingFlags.Public | BindingFlags.Static);
        if (!assembly.IsDynamic || methods.Length != 2)
            throw new InvalidOperationException("Expected a dynamic module with exactly two probes");
        Console.WriteLine($"DYNAMIC_PROBES_READY dynamic={assembly.IsDynamic} methods={methods.Length} module={hooks.Module.ScopeName}");
    }
}
