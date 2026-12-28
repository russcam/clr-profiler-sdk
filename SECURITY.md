# Security policy

## Supported versions

clr-profiler-sdk is pre-1.0.
Security fixes are made on the `main` branch and released in the latest published version only.

## Reporting a vulnerability

Please do not report security vulnerabilities through public GitHub issues, discussions or pull requests.

Report them privately through [GitHub private vulnerability reporting](https://github.com/russcam/clr-profiler-sdk/security/advisories/new).
If that form is unavailable, open an issue that asks for a private contact route and leaves out every detail of the vulnerability.

Please include as much of the following as you can:

- The affected crate and version or commit.
- The operating system, architecture and .NET runtime version.
- The callbacks and SDK operations involved, and a minimal reproduction.
- A sanitized native stack trace or crash dump analysis.

Do not include application secrets, credentials or customer data in a report.

This is a volunteer-maintained project, so there is no guaranteed response time.
You should receive an acknowledgement within a few days, and we will keep you informed while a fix is prepared.
We will credit reporters in the advisory unless they prefer to remain anonymous.

## Security model

A profiler runs inside the process it profiles, with the same privileges.
Defects in native memory handling, lifetimes, concurrency or rewritten IL can crash or corrupt that process.
The SDK is not a security boundary: do not load untrusted profiler libraries, and do not apply untrusted IL transformations to applications that must remain trustworthy.

With `panic = "unwind"`, panics in profiler callbacks are contained at the native boundary.
Process aborts, undefined behavior, native exceptions and allocation failures cannot be recovered.
See the [safety model](docs/safety.md) for details.
