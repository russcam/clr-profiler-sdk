// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;

if (args.Length != 2) throw new ArgumentException("assembly.dll output-directory");
using var stream = File.OpenRead(args[0]);
using var pe = new PEReader(stream);
var metadata = pe.GetMetadataReader();
Directory.CreateDirectory(args[1]);
var manifest = new List<string> { "# System.Reflection.Metadata reference: token code_size max_stack eh_count" };
foreach (var handle in metadata.MethodDefinitions)
{
    var method = metadata.GetMethodDefinition(handle);
    if (method.RelativeVirtualAddress == 0) continue;
    var body = pe.GetMethodBody(method.RelativeVirtualAddress);
    var token = MetadataTokens.GetToken(handle).ToString("x8");
    File.WriteAllBytes(Path.Combine(args[1], token + ".bin"), pe.GetSectionData(method.RelativeVirtualAddress).GetContent(0, body.Size).ToArray());
    File.WriteAllBytes(Path.Combine(args[1], token + ".il"), body.GetILContent().ToArray());
    manifest.Add($"{token} {body.GetILContent().Length} {body.MaxStack} {body.ExceptionRegions.Length}");
}
File.WriteAllLines(Path.Combine(args[1], "manifest.txt"), manifest);
Console.WriteLine($"EXPORTED_METHODS={manifest.Count - 1} RUNTIME={Environment.Version}");
