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
// the token, the signature blob in hexadecimal, the blob of the local signature of the
// body in hexadecimal or "-" for a body without locals, and the name. The number of
// StandAloneSig rows goes to signatures.txt: a new local signature gets the next row.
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
        var locals = body.LocalSignature.IsNil
            ? "-"
            : Convert.ToHexString(metadata.GetBlobBytes(metadata.GetStandaloneSignature(body.LocalSignature).Signature))
                .ToLowerInvariant();
        lines.Add($"{token} {signature} {locals} {Name(metadata, method)}");
    }
    File.WriteAllLines(Path.Combine(directory, "methods.txt"), lines);
    File.WriteAllText(
        Path.Combine(directory, "signatures.txt"),
        metadata.GetTableRowCount(TableIndex.StandAloneSig).ToString());
    Console.WriteLine($"EXPORTED_METHODS={lines.Count}");
    return 0;
}

static uint Align(uint value, uint alignment) => (value + alignment - 1) / alignment * alignment;

// The metadata of an assembly with one more StandAloneSig row for each of the blobs,
// which go to the end of the blob heap in the same order.
//
// A row of that table is one index into the blob heap, so the rows are put after the
// last one and the tables that follow move up. Every other row, every heap and every
// index stays as it was, which holds while the blob heap and the table stay under the
// sizes at which the indexes into them get wider (ECMA-335 II.24.2.6).
static byte[] Grow(ReadOnlySpan<byte> original, MetadataReader metadata, List<byte[]> blobs)
{
    // The streams, after the version string of the metadata root (II.24.2.1).
    var streams = 16 + BitConverter.ToInt32(original[12..]) + 4;
    var count = BitConverter.ToUInt16(original[(streams - 2)..]);
    var headers = new List<(int At, int Offset, int Size, string Name)>();
    for (var at = streams; headers.Count < count;)
    {
        var name = original[(at + 8)..];
        name = name[..name.IndexOf((byte)0)];
        headers.Add((at, BitConverter.ToInt32(original[at..]), BitConverter.ToInt32(original[(at + 4)..]),
            System.Text.Encoding.ASCII.GetString(name)));
        at += 8 + (name.Length + 4) / 4 * 4;
    }
    var tables = headers.Single(stream => stream.Name == "#~");
    var heap = headers.Single(stream => stream.Name == "#Blob");
    if (tables.Offset > heap.Offset) throw new InvalidOperationException("the blob heap is before the tables");

    var rows = metadata.GetTableRowCount(TableIndex.StandAloneSig);
    var rowSize = metadata.GetTableRowSize(TableIndex.StandAloneSig);
    if (rows == 0) throw new InvalidOperationException("the assembly has no StandAloneSig table to add a row to");
    // HasCustomAttribute spends five bits on its tag and names this table.
    if (rows + blobs.Count >= 1 << 11) throw new InvalidOperationException("too many StandAloneSig rows");

    var appended = new MemoryStream();
    var added = new MemoryStream();
    foreach (var blob in blobs)
    {
        var index = heap.Size + (int)appended.Length;
        if (blob.Length > 0x7f) throw new InvalidOperationException("a local signature of more than 127 bytes");
        appended.WriteByte((byte)blob.Length);
        appended.Write(blob);
        added.Write(BitConverter.GetBytes(index), 0, rowSize);
    }
    while (appended.Length % 4 != 0) appended.WriteByte(0);
    if (rowSize == 2 && heap.Size + appended.Length > 0x10000)
        throw new InvalidOperationException("the blob heap would need wider indexes");
    // A stream is a whole number of four-byte units, so the padding goes to its end.
    var padding = (4 - (int)added.Length % 4) % 4;

    var rowsEnd = metadata.GetTableMetadataOffset(TableIndex.StandAloneSig) + rows * rowSize;
    var tablesEnd = tables.Offset + tables.Size;
    var heapEnd = heap.Offset + heap.Size;
    var grown = new MemoryStream();
    grown.Write(original[..rowsEnd]);
    grown.Write(added.ToArray());
    grown.Write(original[rowsEnd..tablesEnd]);
    grown.Write(new byte[padding]);
    grown.Write(original[tablesEnd..heapEnd]);
    grown.Write(appended.ToArray());
    grown.Write(original[heapEnd..]);
    var bytes = grown.ToArray();

    // The offset and the size of each stream, and the number of rows (II.24.2.6).
    var tablesGrowth = (int)added.Length + padding;
    foreach (var stream in headers)
    {
        var offset = stream.Offset
            + (stream.Offset > tables.Offset ? tablesGrowth : 0)
            + (stream.Offset > heap.Offset ? (int)appended.Length : 0);
        var size = stream.Size
            + (stream.Name == "#~" ? tablesGrowth : 0)
            + (stream.Name == "#Blob" ? (int)appended.Length : 0);
        BitConverter.TryWriteBytes(bytes.AsSpan(stream.At), offset);
        BitConverter.TryWriteBytes(bytes.AsSpan(stream.At + 4), size);
    }
    var valid = BitConverter.ToUInt64(original[(tables.Offset + 8)..]);
    var before = System.Numerics.BitOperations.PopCount(valid & ((1UL << (int)TableIndex.StandAloneSig) - 1));
    BitConverter.TryWriteBytes(bytes.AsSpan(tables.Offset + 24 + 4 * before), rows + blobs.Count);
    return bytes;
}

// Copy the assembly with the bodies in <directory>/<token>.bin in place of the ones it has.
//
// The new bodies go in a section added after the last one, and the RVA column of the
// MethodDef table is changed to point at them. No RVA of the original image changes. A
// compiler leaves no room for another section header, so the contents of the sections
// move down the file by one alignment unit to make it, and the file pointers follow.
//
// <directory>/locals.txt, if it is there, has a line for each new local signature: the
// token of the StandAloneSig row that it has to get, and its blob in hexadecimal. The
// metadata then goes to the new section too, with those rows, and the CLI header says
// where it is.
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

    var signatures = new List<byte[]>();
    var declared = Path.Combine(directory, "locals.txt");
    var existing = metadata.GetTableRowCount(TableIndex.StandAloneSig);
    foreach (var line in File.Exists(declared) ? File.ReadAllLines(declared) : [])
    {
        var fields = line.Split(' ');
        if (fields.Length != 2 || Convert.ToInt32(fields[0], 16) != (0x11000000 | (existing + signatures.Count + 1)))
            throw new InvalidOperationException($"{line} does not name the next StandAloneSig row of {assembly}");
        signatures.Add(Convert.FromHexString(fields[1]));
    }
    // The RVA is the first column of a MethodDef row.
    var methodRows = metadata.GetTableMetadataOffset(TableIndex.MethodDef);
    var methodRowSize = metadata.GetTableRowSize(TableIndex.MethodDef);
    uint grownAddress = 0, grownSize = 0;
    if (signatures.Count != 0)
    {
        var grown = Grow(image.AsSpan(headers.MetadataStartOffset, headers.MetadataSize), metadata, signatures);
        foreach (var (row, address) in addresses)
            BitConverter.TryWriteBytes(grown.AsSpan(methodRows + methodRowSize * (row - 1)), address);
        while (data.Length % 4 != 0) data.WriteByte(0);
        grownAddress = virtualAddress + (uint)data.Length;
        grownSize = (uint)grown.Length;
        data.Write(grown);
    }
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

    if (signatures.Count == 0)
    {
        var rows = headers.MetadataStartOffset + shift + methodRows;
        foreach (var (row, address) in addresses) Write(rows + methodRowSize * (row - 1), address);
    }
    else
    {
        // The metadata directory of the CLI header (II.25.3.3).
        Write(headers.CorHeaderStartOffset + shift + 8, grownAddress);
        Write(headers.CorHeaderStartOffset + shift + 12, grownSize);
    }
    File.WriteAllBytes(output, patched);

    // Read the copy back: the tables have the rows that they had, the new rows have
    // their blobs, and every signature that was there is the one it was.
    using var copy = new PEReader(ImmutableArray.Create(patched));
    var written = copy.GetMetadataReader();
    foreach (var kind in Enum.GetValues<TableIndex>())
    {
        var expected = metadata.GetTableRowCount(kind) + (kind == TableIndex.StandAloneSig ? signatures.Count : 0);
        if (written.GetTableRowCount(kind) != expected)
            throw new InvalidOperationException($"the copy has {written.GetTableRowCount(kind)} {kind} rows");
    }
    byte[] Blob(MetadataReader reader, int row) =>
        reader.GetBlobBytes(reader.GetStandaloneSignature(MetadataTokens.StandaloneSignatureHandle(row)).Signature);
    for (var row = 1; row <= existing + signatures.Count; row++)
    {
        var expected = row <= existing ? Blob(metadata, row) : signatures[row - existing - 1];
        if (!Blob(written, row).AsSpan().SequenceEqual(expected))
            throw new InvalidOperationException($"StandAloneSig row {row} of the copy has another blob");
    }
    foreach (var handle in metadata.MethodDefinitions)
    {
        var (before, after) = (metadata.GetMethodDefinition(handle), written.GetMethodDefinition(handle));
        if (metadata.GetString(before.Name) != written.GetString(after.Name)
            || !metadata.GetBlobBytes(before.Signature).AsSpan().SequenceEqual(written.GetBlobBytes(after.Signature)))
            throw new InvalidOperationException($"method {MetadataTokens.GetToken(handle):x8} of the copy is another");
    }
    Console.WriteLine($"PATCHED_METHODS={addresses.Count}");
    Console.WriteLine($"ADDED_LOCAL_SIGNATURES={signatures.Count}");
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
