# Parser fuzzing

Run `cargo +nightly fuzz run binary_parsers -- -max_total_time=120 -max_len=4096` from this directory after installing cargo-fuzz.
The target exercises instruction, section, method and signature parsers.
It then edits every body the editor accepts with a script taken from the input: insertions before and after instructions under every insertion policy, inserted branches and switches, new targets and opcodes for branches, new cases for switches, retargeting, replacement with a branch, probes, removals with and without redirection, replacements, stated stack bounds, exception regions that are added, changed and removed, and wrapping in a `try` block with a finally or fault handler.
It also starts bodies from instructions that the input picks and gives them branches and regions, and wraps them.
Every signature that parses is encoded again, which has to give a blob that parses to the same signature, and is given to `LocalSignature` when it is a signature of locals.
Each edit goes to the editor and to the reference relocation model in `crates/clr-profiler-il/tests/support/reference.rs`, which must agree on whether it is accepted, on every byte of the emitted body, including the stack bound in its header, on where the editor says every branch and switch goes, and on every exception region that it lists.
libFuzzer's default address sanitizer checks the native execution.
A short campaign is smoke coverage, not proof that every malformed input is handled correctly.

Keep minimized failures as unit-test fixtures before changing code.
Local corpora and crash artifacts are ignored; retain campaign reports outside target folders.
The optional `cargo xtask safety` uses explicitly installed tools and also runs cargo-audit and Miri on the IL tests, the COM-ownership tests and the SDK unit tests.
Neither Miri nor parser fuzzing validates the external CLR contract.

See the [development guide](../docs/development.md#fuzzing-and-miri) for prerequisite installation and `cargo xtask fuzz --seed-only` / `--seconds` options.
