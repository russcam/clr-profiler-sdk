// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Collections.Immutable;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using System.Text.Json;
using ILVerify;

return args switch
{
    ["export", var assembly, var directory] => Export(assembly, directory),
    ["patch", var assembly, var directory, var output] => Patch(assembly, directory, output),
    ["verify", var assembly] => Verify(assembly),
    _ => Usage(),
};

static int Usage()
{
    Console.Error.WriteLine(
        "usage: export <assembly> <directory> | patch <assembly> <directory> <output> | verify <assembly>");
    return 2;
}

static string Name(MetadataReader metadata, MethodDefinition method)
{
    var type = metadata.GetTypeDefinition(method.GetDeclaringType());
    var space = metadata.GetString(type.Namespace);
    var name = $"{metadata.GetString(type.Name)}::{metadata.GetString(method.Name)}";
    return space.Length == 0 ? name : $"{space}.{name}";
}

// Write every method body to <token>.bin, and one line for each method to methods.txt:
// the token, the signature blob in hexadecimal, and the name.
static int Export(string assembly, string directory)
{
    using var pe = new PEReader(File.OpenRead(assembly));
    var metadata = pe.GetMetadataReader();
    Directory.CreateDirectory(directory);
    var lines = new List<string>();
    foreach (var handle in metadata.MethodDefinitions)
    {
        var method = metadata.GetMethodDefinition(handle);
        if (method.RelativeVirtualAddress == 0) continue;
        var body = pe.GetMethodBody(method.RelativeVirtualAddress);
        var token = MetadataTokens.GetToken(handle).ToString("x8");
        var bytes = pe.GetSectionData(method.RelativeVirtualAddress).GetContent(0, body.Size);
        File.WriteAllBytes(Path.Combine(directory, token + ".bin"), bytes.ToArray());
        var signature = Convert.ToHexString(metadata.GetBlobBytes(method.Signature)).ToLowerInvariant();
        lines.Add($"{token} {signature} {Name(metadata, method)}");
    }
    File.WriteAllLines(Path.Combine(directory, "methods.txt"), lines);
    Console.WriteLine($"EXPORTED_METHODS={lines.Count}");
    return 0;
}

static uint Align(uint value, uint alignment) => (value + alignment - 1) / alignment * alignment;

// Copy the assembly with the bodies in <directory>/<token>.bin in place of the ones it has.
//
// The new bodies go in a section added after the last one, and the RVA column of the
// MethodDef table is changed to point at them. No RVA of the original image changes. A
// compiler leaves no room for another section header, so the contents of the sections
// move down the file by one alignment unit to make it, and the file pointers follow.
static int Patch(string assembly, string directory, string output)
{
    var image = File.ReadAllBytes(assembly);
    using var pe = new PEReader(ImmutableArray.Create(image));
    var headers = pe.PEHeaders;
    var metadata = pe.GetMetadataReader();
    var optional = headers.PEHeader!;
    var sectionAlignment = (uint)optional.SectionAlignment;
    var fileAlignment = (uint)optional.FileAlignment;
    var sections = headers.SectionHeaders;
    var last = sections.MaxBy(section => section.VirtualAddress);
    var virtualAddress = Align(
        (uint)last.VirtualAddress + (uint)Math.Max(last.VirtualSize, last.SizeOfRawData), sectionAlignment);

    // The section's contents, with each body on a four-byte boundary as a fat header needs.
    var data = new MemoryStream();
    var addresses = new Dictionary<int, uint>();
    foreach (var file in Directory.EnumerateFiles(directory, "*.bin").Order(StringComparer.Ordinal))
    {
        var token = Convert.ToInt32(Path.GetFileNameWithoutExtension(file), 16);
        var row = MetadataTokens.GetRowNumber(MetadataTokens.EntityHandle(token));
        if (token >> 24 != 0x06 || row < 1 || row > metadata.GetTableRowCount(TableIndex.MethodDef))
            throw new InvalidOperationException($"{file} does not name a method of {assembly}");
        while (data.Length % 4 != 0) data.WriteByte(0);
        addresses[row] = virtualAddress + (uint)data.Length;
        data.Write(File.ReadAllBytes(file));
    }
    if (addresses.Count == 0) throw new InvalidOperationException($"no method bodies in {directory}");
    var virtualSize = (uint)data.Length;

    // Where the section table ends, and where the first section's contents start.
    var count = headers.CoffHeader.NumberOfSections;
    var table = headers.PEHeaderStartOffset + headers.CoffHeader.SizeOfOptionalHeader;
    var newHeader = table + 40 * count;
    var contents = sections.Where(section => section.PointerToRawData != 0).Min(section => section.PointerToRawData);
    var shift = newHeader + 40 <= contents ? 0 : (int)fileAlignment;
    if (optional.SizeOfHeaders + shift > sections.Min(section => section.VirtualAddress))
        throw new InvalidOperationException("the headers would overlap the first section");
    if (optional.CertificateTableDirectory.Size != 0)
        throw new InvalidOperationException("a signed image cannot be patched");

    var rawPointer = Align((uint)(image.Length + shift), fileAlignment);
    var patched = new byte[rawPointer + Align(virtualSize, fileAlignment)];
    image.AsSpan(0, contents).CopyTo(patched);
    image.AsSpan(contents).CopyTo(patched.AsSpan(contents + shift));
    data.ToArray().CopyTo(patched, rawPointer);
    var span = patched.AsSpan();
    void Write(int offset, uint value) => BitConverter.TryWriteBytes(patched.AsSpan(offset), value);

    if (shift != 0)
    {
        // SizeOfHeaders, the file pointer of every section, and those of the debug directory.
        Write(headers.PEHeaderStartOffset + 60, (uint)(optional.SizeOfHeaders + shift));
        for (var index = 0; index < count; index++)
        {
            var pointer = sections[index].PointerToRawData;
            if (pointer != 0) Write(table + 40 * index + 20, (uint)(pointer + shift));
        }
        var debug = optional.DebugTableDirectory;
        if (debug.Size != 0 && headers.TryGetDirectoryOffset(debug, out var entries))
        {
            for (var entry = entries + shift; entry < entries + shift + debug.Size; entry += 28)
            {
                var pointer = BitConverter.ToUInt32(patched, entry + 24);
                if (pointer != 0) Write(entry + 24, pointer + (uint)shift);
            }
        }
    }

    ".ilbody\0"u8.CopyTo(span[newHeader..]);
    Write(newHeader + 8, virtualSize);
    Write(newHeader + 12, virtualAddress);
    Write(newHeader + 16, Align(virtualSize, fileAlignment));
    Write(newHeader + 20, rawPointer);
    // Initialized data that can be read.
    Write(newHeader + 36, 0x40000040);
    BitConverter.TryWriteBytes(span[(headers.CoffHeaderStartOffset + 2)..], (ushort)(count + 1));
    // SizeOfImage is at the same offset in the PE32 and PE32+ optional headers.
    Write(headers.PEHeaderStartOffset + 56, Align(virtualAddress + virtualSize, sectionAlignment));

    // The RVA is the first column of a MethodDef row.
    var rows = headers.MetadataStartOffset + shift + metadata.GetTableMetadataOffset(TableIndex.MethodDef);
    var rowSize = metadata.GetTableRowSize(TableIndex.MethodDef);
    foreach (var (row, address) in addresses) Write(rows + rowSize * (row - 1), address);
    File.WriteAllBytes(output, patched);
    Console.WriteLine($"PATCHED_METHODS={addresses.Count}");
    return 0;
}

// Verify every method that has a body, and print one JSON line for each: the token, the
// name, and the code of every verification error.
static int Verify(string assembly)
{
    using var resolver = new Resolver(assembly);
    var pe = resolver.Main;
    var metadata = pe.GetMetadataReader();
    var verifier = new Verifier(resolver, new VerifierOptions { IncludeMetadataTokensInErrorMessages = true });
    verifier.SetSystemModuleName(new AssemblyNameInfo("System.Private.CoreLib"));
    foreach (var handle in metadata.MethodDefinitions)
    {
        var method = metadata.GetMethodDefinition(handle);
        if (method.RelativeVirtualAddress == 0) continue;
        string[] errors;
        try
        {
            errors = verifier.Verify(pe, handle).Select(result => result.Code.ToString()).ToArray();
        }
        catch (Exception e) when (e is BadImageFormatException or InvalidOperationException or ArgumentException)
        {
            // A body that the metadata reader cannot decode at all.
            errors = [$"Unreadable:{e.GetType().Name}"];
        }
        Console.WriteLine(JsonSerializer.Serialize(new
        {
            token = MetadataTokens.GetToken(handle).ToString("x8"),
            name = Name(metadata, method),
            errors,
        }));
    }
    return 0;
}

// Resolves the assembly under test, then assemblies beside it, then the shared framework
// that this tool runs on.
sealed class Resolver : IResolver, IDisposable
{
    private readonly Dictionary<string, PEReader> _loaded = new(StringComparer.OrdinalIgnoreCase);
    private readonly string[] _directories;

    public Resolver(string assembly)
    {
        var path = Path.GetFullPath(assembly);
        Main = new PEReader(File.OpenRead(path));
        _loaded[Main.GetMetadataReader().GetString(Main.GetMetadataReader().GetAssemblyDefinition().Name)] = Main;
        _directories = [Path.GetDirectoryName(path)!, Path.GetDirectoryName(typeof(object).Assembly.Location)!];
    }

    public PEReader Main { get; }

    public PEReader ResolveAssembly(AssemblyNameInfo assemblyName) => Resolve(assemblyName.Name)!;

    public PEReader ResolveModule(AssemblyNameInfo referencingAssembly, string fileName) =>
        Resolve(Path.GetFileNameWithoutExtension(fileName))!;

    private PEReader? Resolve(string name)
    {
        if (_loaded.TryGetValue(name, out var loaded)) return loaded;
        foreach (var directory in _directories)
        {
            var path = Path.Combine(directory, name + ".dll");
            if (!File.Exists(path)) continue;
            return _loaded[name] = new PEReader(File.OpenRead(path));
        }
        return null;
    }

    public void Dispose()
    {
        foreach (var reader in _loaded.Values) reader.Dispose();
    }
}
