# Parser fuzzing

Run `cargo +nightly fuzz run binary_parsers -- -max_total_time=120 -max_len=4096` from this directory after installing cargo-fuzz.
The target exercises instruction, section, method and signature parsers, then checks normalized editor round trips.
libFuzzer's default address sanitizer checks the native execution.
A short campaign is smoke coverage, not proof that every malformed input is handled correctly.

Keep minimized failures as unit-test fixtures before changing code.
Local corpora and crash artifacts are ignored; retain campaign reports outside target folders.
The optional `cargo xtask safety` uses explicitly installed tools and also runs cargo-audit and Miri on the IL tests, the COM-ownership tests and the SDK unit tests.
Neither Miri nor parser fuzzing validates the external CLR contract.

See the [development guide](../docs/development.md#fuzzing-and-miri) for prerequisite installation and `cargo xtask fuzz --seed-only` / `--seconds` options.
