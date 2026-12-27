// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using System.Text.Json;

namespace RuntimeFixture;

// Read expected properties independently from PE metadata, then compare the
// profiler's callback snapshots in the CLR integration tests. No additional packages are used.
internal static class AssemblyMetadataFixture
{
    public static void Run()
    {
        foreach (var assembly in new[] { typeof(Program).Assembly, typeof(object).Assembly })
        {
            using var stream = File.OpenRead(assembly.Location);
            PrintExpected(stream, assembly);
        }
        var weak = LoadSynthetic();
        for (int attempt = 0; attempt < 100 && weak.IsAlive; attempt++)
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            Thread.Sleep(10);
        }
        if (weak.IsAlive) throw new InvalidOperationException("Assembly metadata fixture did not unload");
        Console.WriteLine("ASSEMBLY_METADATA_UNLOADED=1");
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference LoadSynthetic()
    {
        var metadata = new MetadataBuilder();
        // Include UTF-16 surrogate pairs but stay below CoreCLR's simple-name
        // length limit, which also applies to LoadFromStream. Unresolved reference
        // names below exercise buffers larger than that loader limit.
        var name = "AssemblyMetadata_" + string.Concat(Enumerable.Repeat("\u00e9\U0001f980", 60)) + ".resources";
        metadata.AddModule(0, metadata.GetOrAddString("AssemblyMetadataFixture.dll"),
            metadata.GetOrAddGuid(new Guid("13036265-225d-49b3-a71a-9d76eab39a44")), default, default);
        metadata.AddAssembly(metadata.GetOrAddString(name), new Version(12, 34, 56, 78),
            metadata.GetOrAddString("en-US"), default, 0, AssemblyHashAlgorithm.Sha256);
        metadata.AddTypeDefinition(TypeAttributes.NotPublic, default, metadata.GetOrAddString("<Module>"),
            default, MetadataTokens.FieldDefinitionHandle(1), MetadataTokens.MethodDefinitionHandle(1));
        var fullKey = typeof(object).Assembly.GetName().GetPublicKey()!;
        if (fullKey.Length == 0) throw new InvalidOperationException("Expected signed CoreLib");
        // More than one native enumeration batch. References need not resolve:
        // there are no executable methods and this test does not load dependencies.
        for (int i = 0; i < 70; i++)
        {
            byte[] key = (i % 3) switch
            {
                0 => [],
                1 => fullKey,
                _ => [1, 2, 3, 4, 5, 6, 7, (byte)i],
            };
            metadata.AddAssemblyReference(metadata.GetOrAddString(name + new string('R', 300) + i), new Version(1, 2, 3, i),
                i % 2 == 0 ? default : metadata.GetOrAddString("fr-FR"), metadata.GetOrAddBlob(key),
                i % 3 == 1 ? AssemblyFlags.PublicKey : 0,
                metadata.GetOrAddBlob(new byte[] { 0x80, (byte)i, 0xff }));
        }
        var image = new BlobBuilder();
        new ManagedPEBuilder(PEHeaderBuilder.CreateLibraryHeader(), new MetadataRootBuilder(metadata),
            new BlobBuilder(), strongNameSignatureSize: 0).Serialize(image);
        using var stream = new MemoryStream(image.ToArray());
        var context = new AssemblyLoadContext("assembly-metadata", isCollectible: true);
        var assembly = context.LoadFromStream(stream);
        stream.Position = 0;
        PrintExpected(stream, assembly);
        var weak = new WeakReference(context);
        context.Unload();
        return weak;
    }

    private static void PrintExpected(Stream stream, Assembly assembly)
    {
        using var pe = new PEReader(stream, PEStreamOptions.LeaveOpen);
        var reader = pe.GetMetadataReader();
        var definition = reader.GetAssemblyDefinition();
        var module = reader.GetModuleDefinition();
        var identity = assembly.GetName();
        if (identity.Name != reader.GetString(definition.Name)
            || identity.Version != definition.Version
            || identity.CultureName != reader.GetString(definition.Culture)
            || assembly.ManifestModule.ModuleVersionId != reader.GetGuid(module.Mvid))
            throw new InvalidOperationException("Reflection and PE assembly identities disagree");
        var references = reader.AssemblyReferences.Select(handle =>
        {
            var reference = reader.GetAssemblyReference(handle);
            var key = reader.GetBlobBytes(reference.PublicKeyOrToken);
            return new
            {
                token = MetadataTokens.GetToken(handle),
                name = reader.GetString(reference.Name),
                version = reference.Version.ToString(),
                culture = reader.GetString(reference.Culture),
                key_kind = key.Length == 0 ? "none" : reference.Flags.HasFlag(AssemblyFlags.PublicKey) ? "public_key" : "token",
                key = Convert.ToHexString(key).ToLowerInvariant(),
                hash = Convert.ToHexString(reader.GetBlobBytes(reference.HashValue)).ToLowerInvariant(),
                flags = (uint)reference.Flags,
            };
        }).ToArray();
        Console.WriteLine("ASSEMBLY_EXPECTED=" + JsonSerializer.Serialize(new
        {
            mvid = reader.GetGuid(module.Mvid).ToString("D"),
            token = 0x20000001,
            name = reader.GetString(definition.Name),
            version = definition.Version.ToString(),
            culture = reader.GetString(definition.Culture),
            public_key = Convert.ToHexString(reader.GetBlobBytes(definition.PublicKey)).ToLowerInvariant(),
            hash_algorithm = (uint)definition.HashAlgorithm,
            flags = (uint)definition.Flags,
            references,
        }));
    }
}
