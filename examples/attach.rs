// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Ask a running CoreCLR process to load a profiler; shared repository-only tooling,
//! not an SDK dependency.
//!
//! The request is the `AttachProfiler` command of the diagnostics IPC protocol of
//! the runtime, which `dotnet-trace` and `Microsoft.Diagnostics.NETCore.Client` also
//! speak. Every runtime serves it on a named pipe (Windows) or a Unix domain socket
//! that only the user of the process can open, unless diagnostics are turned off
//! with `DOTNET_EnableDiagnostics=0`.
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::Child,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// What the fixture of the attach example prints, followed by its process id, each
/// time that it is ready for a profiler; it then waits to be told to go on.
pub(crate) const READY: &str = "ATTACH_READY pid=";
/// What the driver prints after the runtime has answered, followed by the status.
pub(crate) const RESPONSE: &str = "ATTACH_RESPONSE hresult=";
/// What the attach example prints when the runtime has released it after a detach,
/// which the runtime follows by unloading its library.
pub(crate) const RELEASED: &str = "SDK_RELEASED";
/// What the fixture prints when it has waited, on request, for the library of a
/// released profiler to be unloaded.
pub(crate) const UNLOADED: &str = "ATTACH_UNLOADED";
/// What the fixture is told: to wait for an unload and say so, and to go on.
const WAIT_FOR_UNLOAD: &[u8] = b"unloaded\n";
const GO: &[u8] = b"go\n";
/// The data of a request that the attach example answers by asking to be detached
/// when it has seen the marker exceptions of one round of its fixture.
pub(crate) const DETACH_DATA: &[u8] = b"detach-after-markers=5";
/// The data of a request that leaves the attach example loaded until the process exits.
pub(crate) const STAY_DATA: &[u8] = b"";

const MAGIC: &[u8; 14] = b"DOTNET_IPC_V1\0";
/// Magic, the size of the whole message in 16 bits, the command set, the command
/// and two reserved bytes.
const HEADER: usize = 20;
const PROFILER_COMMANDS: u8 = 0x03;
const ATTACH_PROFILER: u8 = 0x01;
const SERVER_COMMANDS: u8 = 0xff;
const OK: u8 = 0x00;
const ERROR: u8 = 0xff;

/// A profiler to load into a process that is already running.
#[derive(Clone, Debug)]
pub(crate) struct Request {
    /// The class of the profiler, with or without braces.
    pub(crate) clsid: String,
    /// The library of the profiler, as the target process can open it.
    pub(crate) library: PathBuf,
    /// Bytes that the runtime passes to `InitializeForAttach`.
    pub(crate) data: Vec<u8>,
    /// How long the runtime may wait for a concurrent collection to finish.
    pub(crate) timeout: Duration,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The bytes of a `GUID` as it lies in memory: the first three fields little-endian.
fn clsid_bytes(text: &str) -> io::Result<[u8; 16]> {
    let text = text
        .strip_prefix('{')
        .and_then(|inner| inner.strip_suffix('}'))
        .unwrap_or(text);
    let groups: Vec<&str> = text.split('-').collect();
    let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
    let digits = groups.concat();
    if lengths != [8, 4, 4, 4, 12] || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid(format!("{text} is not a class id")));
    }
    let mut bytes = [0u8; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[index * 2..index * 2 + 2], 16)
            .map_err(|error| invalid(error.to_string()))?;
    }
    bytes[..4].reverse();
    bytes[4..6].reverse();
    bytes[6..8].reverse();
    Ok(bytes)
}

/// The `AttachProfiler` message: the header, then the timeout in milliseconds, the
/// class id, the path as a counted UTF-16 string with its terminator, and the
/// counted client data.
fn encode(request: &Request) -> io::Result<Vec<u8>> {
    let path: Vec<u16> = request
        .library
        .to_str()
        .ok_or_else(|| invalid("the path of the profiler is not Unicode"))?
        .encode_utf16()
        .chain([0])
        .collect();
    let timeout = u32::try_from(request.timeout.as_millis())
        .map_err(|_| invalid("the attach timeout does not fit 32 bits of milliseconds"))?;
    let data =
        u32::try_from(request.data.len()).map_err(|_| invalid("the client data is too long"))?;
    let mut message = Vec::new();
    message.extend_from_slice(MAGIC);
    message.extend_from_slice(&[0, 0, PROFILER_COMMANDS, ATTACH_PROFILER, 0, 0]);
    message.extend_from_slice(&timeout.to_le_bytes());
    message.extend_from_slice(&clsid_bytes(&request.clsid)?);
    // A path is far shorter than a message may be, so its count fits.
    message.extend_from_slice(&(path.len() as u32).to_le_bytes());
    message.extend(path.iter().flat_map(|unit| unit.to_le_bytes()));
    message.extend_from_slice(&data.to_le_bytes());
    message.extend_from_slice(&request.data);
    let size = u16::try_from(message.len())
        .map_err(|_| invalid("the request is longer than a diagnostics message may be"))?;
    message[MAGIC.len()..MAGIC.len() + 2].copy_from_slice(&size.to_le_bytes());
    Ok(message)
}

/// Send `message` and read the status that the runtime answers with: zero when it
/// loaded the profiler, otherwise the failing `HRESULT`.
fn exchange(stream: &mut (impl Read + Write), message: &[u8]) -> io::Result<u32> {
    stream.write_all(message)?;
    stream.flush()?;
    let mut header = [0u8; HEADER];
    stream.read_exact(&mut header)?;
    if &header[..MAGIC.len()] != MAGIC {
        return Err(invalid("the answer is not a diagnostics message"));
    }
    let size = usize::from(u16::from_le_bytes([header[14], header[15]]));
    let (set, command) = (header[16], header[17]);
    if set != SERVER_COMMANDS || !matches!(command, OK | ERROR) || size < HEADER + 4 {
        return Err(invalid(format!(
            "unexpected diagnostics answer: command set {set:#04x}, command {command:#04x}, \
             {size} bytes"
        )));
    }
    let mut payload = vec![0u8; size - HEADER];
    stream.read_exact(&mut payload)?;
    let status = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
    if command == ERROR && status == 0 {
        return Err(invalid("the runtime reported an error without a status"));
    }
    Ok(status)
}

#[cfg(windows)]
fn open(pid: u32) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!(r"\\.\pipe\dotnet-diagnostic-{pid}"))
}

/// The runtime names its socket after the process and the time that it started, in
/// the directory for temporary files. An older process with the same id can have
/// left a socket behind, so the newest one is taken.
#[cfg(unix)]
fn open(pid: u32) -> io::Result<std::os::unix::net::UnixStream> {
    let directory = std::env::var_os("TMPDIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let prefix = format!("dotnet-diagnostic-{pid}-");
    let mut newest = None;
    for entry in std::fs::read_dir(&directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(&prefix) || !name.ends_with("-socket") {
            continue;
        }
        let modified = entry.metadata()?.modified()?;
        if newest.as_ref().is_none_or(|(time, _)| *time < modified) {
            newest = Some((modified, entry.path()));
        }
    }
    let (_, path) = newest.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "no diagnostics socket of process {pid} in {}",
                directory.display()
            ),
        )
    })?;
    std::os::unix::net::UnixStream::connect(path)
}

/// Ask the runtime in process `pid` to load a profiler, and return its status: zero
/// when the profiler is loaded and its `InitializeForAttach` succeeded.
///
/// The runtime answers only after the profiler has been told that the attach is
/// complete, so the callbacks of the profiler are on when this returns zero.
pub(crate) fn attach(pid: u32, request: &Request) -> io::Result<u32> {
    let message = encode(request)?;
    // The runtime makes the next instance of its pipe after it accepts a client, so
    // the endpoint can be busy or away for a moment.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        match open(pid) {
            Ok(stream) => break stream,
            Err(error) if Instant::now() >= deadline => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "cannot reach the diagnostics port of process {pid}: {error}; \
                         is DOTNET_EnableDiagnostics=0 set?"
                    ),
                ));
            }
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    };
    exchange(&mut stream, &message)
}

/// The name of a status that an attach is known to fail with.
pub(crate) fn describe(status: u32) -> &'static str {
    match status {
        0 => "the profiler is attached",
        0x8013_1368 => "the profiler does not support attaching to a live process",
        0x8013_136a => "a profiler is already loaded",
        0x8013_136f => "the profiler asked for what only a startup profiler may",
        0x8013_1384 => "the runtime could not read the request",
        0x8013_135b => "the runtime is not yet running",
        _ => "the runtime refused",
    }
}

/// Copy what `child` prints to `output`, and each time that it says that it is
/// ready, attach the next of `requests`, if one is left, and let the child go on.
///
/// A profiler that an earlier request attached has to be gone first: the driver
/// waits until the profiler says that the runtime has released it, and has the
/// child wait for its library to be unloaded, before it asks again. A request
/// whose profiler stays is therefore the last one.
///
/// The child must have been started with its standard input and output piped. The
/// thread ends when the child closes its output, and returns the status that the
/// runtime answered each request with. When a request cannot be made the child is
/// not let go: it sees the end of its input.
///
/// An answer is printed where the copy had got to when it came, so what the
/// profiler printed while it was attached can follow it. What the child prints
/// after it is let go always follows both.
///
/// `attach` makes a request of process `pid`; it is [`attach`] outside tests.
pub(crate) fn drive(
    child: &mut Child,
    requests: Vec<Request>,
    mut output: impl Write + Send + 'static,
    attach: impl Fn(u32, &Request) -> io::Result<u32> + Send + 'static,
) -> io::Result<JoinHandle<io::Result<Vec<u32>>>> {
    /// Where the child is: at work, ready and waiting, or asked about an unload.
    enum Child {
        Working,
        Ready(u32),
        Unloading(u32),
    }
    let missing = || io::Error::other("the child was not started with piped input and output");
    let stdout = child.stdout.take().ok_or_else(missing)?;
    let mut stdin = Some(child.stdin.take().ok_or_else(missing)?);
    Ok(thread::spawn(move || {
        let mut requests = requests.into_iter();
        let mut answers = Vec::new();
        let mut failure = None;
        let mut state = Child::Working;
        // Whether a profiler that the driver attached is loaded, and whether one has
        // been released since the child was last let go.
        let (mut loaded, mut released) = (false, false);
        for line in BufReader::new(stdout).split(b'\n') {
            let mut line = line?;
            line.push(b'\n');
            output.write_all(&line)?;
            output.flush()?;
            let text = String::from_utf8_lossy(&line);
            if text.starts_with(RELEASED) {
                released = loaded;
                loaded = false;
            } else if let Some(pid) = text.strip_prefix(READY) {
                match pid.split_whitespace().next().unwrap_or("").parse() {
                    Ok(pid) => state = Child::Ready(pid),
                    Err(error) => {
                        failure = Some(invalid(format!("unreadable process id: {error}")));
                        stdin = None;
                    }
                }
            } else if let (true, Child::Unloading(pid)) = (text.starts_with(UNLOADED), &state) {
                state = Child::Ready(*pid);
            }
            let (Child::Ready(pid), false, Some(tell)) = (&state, loaded, stdin.as_mut()) else {
                continue;
            };
            let pid = *pid;
            if released {
                released = false;
                state = Child::Unloading(pid);
                tell.write_all(WAIT_FOR_UNLOAD)?;
                tell.flush()?;
                continue;
            }
            state = Child::Working;
            match requests
                .next()
                .map(|request| attach(pid, &request))
                .transpose()
            {
                Ok(answer) => {
                    if let Some(answer) = answer {
                        writeln!(output, "{RESPONSE}0x{answer:08X}")?;
                        output.flush()?;
                        answers.push(answer);
                        loaded = answer == 0;
                    }
                    tell.write_all(GO)?;
                    tell.flush()?;
                }
                // Dropping the input ends the child's wait; keep copying what it
                // prints so that it is not blocked on a full pipe.
                Err(error) => {
                    failure = Some(error);
                    stdin = None;
                }
            }
        }
        failure.map_or(Ok(answers), Err)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            clsid: "{B74E3B42-182D-4E43-89C0-37E954B81820}".into(),
            library: PathBuf::from("p\u{e9}.dll"),
            data: vec![1, 2, 3],
            timeout: Duration::from_millis(0x0102_0304),
        }
    }

    #[test]
    fn a_request_is_laid_out_as_the_runtime_reads_it() {
        #[rustfmt::skip]
        let expected: &[u8] = &[
            b'D', b'O', b'T', b'N', b'E', b'T', b'_', b'I', b'P', b'C', b'_', b'V', b'1', 0,
            65, 0, // the size of the whole message
            0x03, 0x01, // the profiler commands, attach
            0, 0,
            0x04, 0x03, 0x02, 0x01, // the timeout
            0x42, 0x3b, 0x4e, 0xb7, 0x2d, 0x18, 0x43, 0x4e, // the class id as a GUID in memory
            0x89, 0xc0, 0x37, 0xe9, 0x54, 0xb8, 0x18, 0x20,
            7, 0, 0, 0, // the units of the path with its terminator
            b'p', 0, 0xe9, 0, b'.', 0, b'd', 0, b'l', 0, b'l', 0, 0, 0,
            3, 0, 0, 0, // the client data
            1, 2, 3,
        ];
        assert_eq!(encode(&request()).unwrap(), expected);
        // The braces are optional and the digits can be of either case.
        let bare = Request {
            clsid: "b74e3b42-182d-4e43-89c0-37e954b81820".into(),
            ..request()
        };
        assert_eq!(encode(&bare).unwrap(), expected);
    }

    #[test]
    fn a_request_that_the_runtime_could_not_read_is_not_sent() {
        for clsid in [
            "",
            "B74E3B42-182D-4E43-89C0",
            "B74E3B42182D4E4389C037E954B81820",
            "{B74E3B42-182D-4E43-89C0-37E954B8182G}",
            "{B74E3B42-182D-4E43-89C0-37E954B818200}",
            "B74E3B4-2182D-4E43-89C0-37E954B81820",
        ] {
            let request = Request {
                clsid: clsid.into(),
                ..request()
            };
            assert!(encode(&request).is_err(), "{clsid}");
        }
        let long = Request {
            data: vec![0; usize::from(u16::MAX)],
            ..request()
        };
        assert!(encode(&long).is_err());
        let slow = Request {
            timeout: Duration::from_secs(u64::from(u32::MAX)),
            ..request()
        };
        assert!(encode(&slow).is_err());
    }

    /// A stream that answers with fixed bytes and keeps what was sent.
    struct Port {
        answer: io::Cursor<Vec<u8>>,
        sent: Vec<u8>,
    }
    impl Port {
        fn new(command: u8, payload: &[u8]) -> Self {
            let mut answer = MAGIC.to_vec();
            answer.extend_from_slice(&((HEADER + payload.len()) as u16).to_le_bytes());
            answer.extend_from_slice(&[SERVER_COMMANDS, command, 0, 0]);
            answer.extend_from_slice(payload);
            Self {
                answer: io::Cursor::new(answer),
                sent: Vec::new(),
            }
        }
    }
    impl Read for Port {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.answer.read(buffer)
        }
    }
    impl Write for Port {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.sent.extend_from_slice(buffer);
            Ok(buffer.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_status_of_the_runtime_is_read_from_its_answer() {
        let mut port = Port::new(OK, &[0, 0, 0, 0]);
        assert_eq!(exchange(&mut port, b"request").unwrap(), 0);
        assert_eq!(port.sent, b"request");

        let mut port = Port::new(ERROR, &0x8013_1368_u32.to_le_bytes());
        let status = exchange(&mut port, b"request").unwrap();
        assert_eq!(status, 0x8013_1368);
        assert_eq!(
            describe(status),
            "the profiler does not support attaching to a live process"
        );
        assert_eq!(describe(0x8000_4005), "the runtime refused");

        // An answer that is not one: no status, an error without one, another
        // command, another protocol and a stream that ends early.
        for mut port in [
            Port::new(OK, &[0, 0]),
            Port::new(ERROR, &[0, 0, 0, 0]),
            Port::new(0x01, &[0, 0, 0, 0]),
        ] {
            assert!(exchange(&mut port, b"request").is_err());
        }
        let mut other = Port::new(OK, &[0, 0, 0, 0]);
        other.answer.get_mut()[0] = b'X';
        assert!(exchange(&mut other, b"request").is_err());
        let mut short = Port::new(OK, &[0, 0, 0, 0]);
        short.answer.get_mut().truncate(HEADER + 2);
        assert!(exchange(&mut short, b"request").is_err());
    }
}
