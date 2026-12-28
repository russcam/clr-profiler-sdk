# Managed reference bodies

These 15 method bodies were compiled from an earlier revision of this project's RuntimeFixture, using .NET SDK 11.0.100 targeting net10.0, Release.
The export tool ran on .NET 10.0.15.
They are project test data under the root Apache-2.0 license, not copied third-party assemblies.

`.bin` contains the full method body; `.il` contains the instruction bytes reported by System.Reflection.Metadata.
manifest.txt records the metadata reader's code size, max stack and EH count.
Tests compare those independent results with Rust decoding and normalized emission.
They cover tiny/fat headers, compiler-generated lambdas, branches, switches, calls and exception regions.
This is structural differential testing, not an IL verifier.

Regenerate from the repository root, reviewing fixture changes:

```text
dotnet build tests/managed/RuntimeFixture -c Release
dotnet run --project tests/managed/IlReferenceFixture -c Release -- tests/managed/RuntimeFixture/bin/Release/net10.0/RuntimeFixture.dll crates/clr-profiler-il/tests/fixtures/managed
cargo test -p clr-profiler-il --test managed_reference
```
