// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! EventPipe providers of the profiler, and the events that it writes through them.
//!
//! A provider and its events are made during initialization, where the runtime may take
//! the lock of the EventPipe configuration and collect. An event then outlives that
//! callback, so it keeps what it needs to reach the runtime later, as an object handle
//! does: a reference to the profiling interface, and a share of the operation gate that
//! shutdown closes. See decision 0006.
use super::{ProfilerContext, Runtime, gate::Gate};
use crate::{Error, EventLevel, EventPipeProviderId, Result, error::check, sys};
use std::{
    fmt,
    marker::PhantomData,
    num::NonZeroUsize,
    ptr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The type of one value of an event, from `COR_PRF_EVENTPIPE_PARAM_TYPE`.
///
/// Each is written as the reader of an EventPipe stream expects it, in little-endian
/// byte order. A field is one value of a type or an array of them; see [`EventField`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EventType {
    /// A Boolean, written as four bytes that hold zero or one.
    Bool,
    /// A UTF-16 code unit, written as two bytes.
    Char,
    /// A signed 8-bit integer.
    I8,
    /// An unsigned 8-bit integer.
    U8,
    /// A signed 16-bit integer.
    I16,
    /// An unsigned 16-bit integer.
    U16,
    /// A signed 32-bit integer.
    I32,
    /// An unsigned 32-bit integer.
    U32,
    /// A signed 64-bit integer.
    I64,
    /// An unsigned 64-bit integer.
    U64,
    /// An IEEE 32-bit float.
    F32,
    /// An IEEE 64-bit float.
    F64,
    /// A GUID, written as its sixteen bytes in the native field layout.
    Guid,
    /// A string, written as UTF-16 code units and a terminating zero unit.
    String,
    /// A date and time, written as eight bytes that hold a Windows file time: the
    /// number of 100 nanosecond intervals since the start of the year 1601, in UTC.
    DateTime,
}

impl EventType {
    /// The native code of the type.
    const fn code(self) -> u32 {
        use sys::COR_PRF_EVENTPIPE_PARAM_TYPE as Native;
        match self {
            Self::Bool => Native::COR_PRF_EVENTPIPE_BOOLEAN.0,
            Self::Char => Native::COR_PRF_EVENTPIPE_CHAR.0,
            Self::I8 => Native::COR_PRF_EVENTPIPE_SBYTE.0,
            Self::U8 => Native::COR_PRF_EVENTPIPE_BYTE.0,
            Self::I16 => Native::COR_PRF_EVENTPIPE_INT16.0,
            Self::U16 => Native::COR_PRF_EVENTPIPE_UINT16.0,
            Self::I32 => Native::COR_PRF_EVENTPIPE_INT32.0,
            Self::U32 => Native::COR_PRF_EVENTPIPE_UINT32.0,
            Self::I64 => Native::COR_PRF_EVENTPIPE_INT64.0,
            Self::U64 => Native::COR_PRF_EVENTPIPE_UINT64.0,
            Self::F32 => Native::COR_PRF_EVENTPIPE_SINGLE.0,
            Self::F64 => Native::COR_PRF_EVENTPIPE_DOUBLE.0,
            Self::Guid => Native::COR_PRF_EVENTPIPE_GUID.0,
            Self::String => Native::COR_PRF_EVENTPIPE_STRING.0,
            Self::DateTime => Native::COR_PRF_EVENTPIPE_DATETIME.0,
        }
    }
}

/// One named field of an event: a value of a type, or an array of them.
///
/// ```
/// use clr_profiler::{EventField, EventType};
///
/// const FIELDS: &[EventField<'_>] = &[
///     EventField::new("Method", EventType::String),
///     EventField::array("Frames", EventType::U64),
/// ];
/// assert_eq!(FIELDS[0].name(), "Method");
/// assert!(FIELDS[1].is_array());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EventField<'a> {
    name: &'a str,
    kind: EventType,
    array: bool,
}

impl<'a> EventField<'a> {
    /// A field that holds one value of `kind`.
    #[must_use]
    pub const fn new(name: &'a str, kind: EventType) -> Self {
        Self {
            name,
            kind,
            array: false,
        }
    }

    /// A field that holds an array of values of `element`.
    ///
    /// An array is written as a 16-bit count and then its elements, so it holds at most
    /// 65535 of them.
    #[must_use]
    pub const fn array(name: &'a str, element: EventType) -> Self {
        Self {
            name,
            kind: element,
            array: true,
        }
    }

    /// The name of the field.
    #[must_use]
    pub const fn name(&self) -> &'a str {
        self.name
    }

    /// The type of the value, or of each element if the field is an array.
    #[must_use]
    pub const fn kind(&self) -> EventType {
        self.kind
    }

    /// Whether the field holds an array.
    #[must_use]
    pub const fn is_array(&self) -> bool {
        self.array
    }
}

/// What an event is: its name, its number and version, when it is enabled, and its fields.
///
/// A session that listens to the provider asks for keywords and a level. An event is
/// written to the session if its level is no more detailed than the one asked for and,
/// when it has keywords, if it shares one with those asked for.
///
/// ```
/// use clr_profiler::{EventDefinition, EventField, EventLevel, EventType};
///
/// const SAMPLE: EventDefinition<'_> = EventDefinition::new("Sample", 1)
///     .version(1)
///     .keywords(0x2)
///     .level(EventLevel::VERBOSE)
///     .fields(&[
///         EventField::new("Thread", EventType::U64),
///         EventField::array("Frames", EventType::U64),
///     ]);
/// assert_eq!(SAMPLE.name(), "Sample");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EventDefinition<'a> {
    name: &'a str,
    id: u32,
    version: u32,
    keywords: u64,
    level: EventLevel,
    opcode: u8,
    capture_stack: bool,
    fields: &'a [EventField<'a>],
}

impl<'a> EventDefinition<'a> {
    /// An event with a name and the number that readers know it by.
    ///
    /// It starts at version 0, with no keywords, at [`EventLevel::INFORMATIONAL`], with
    /// opcode 0, without a stack and without fields.
    #[must_use]
    pub const fn new(name: &'a str, id: u32) -> Self {
        Self {
            name,
            id,
            version: 0,
            keywords: 0,
            level: EventLevel::INFORMATIONAL,
            opcode: 0,
            capture_stack: false,
            fields: &[],
        }
    }

    /// The version of the event, which changes when its fields do.
    #[must_use]
    pub const fn version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }

    /// The keywords of the event, as a set of bits. An event without keywords is
    /// written whatever keywords a session asks for.
    #[must_use]
    pub const fn keywords(mut self, keywords: u64) -> Self {
        self.keywords = keywords;
        self
    }

    /// How severe or detailed the event is.
    #[must_use]
    pub const fn level(mut self, level: EventLevel) -> Self {
        self.level = level;
        self
    }

    /// The opcode of the event, which marks the start or the end of an activity for
    /// readers that follow one. Zero is an event on its own.
    #[must_use]
    pub const fn opcode(mut self, opcode: u8) -> Self {
        self.opcode = opcode;
        self
    }

    /// Whether the runtime records the managed stack of the thread that writes the
    /// event, in the sessions that keep stacks.
    #[must_use]
    pub const fn capture_stack(mut self, capture: bool) -> Self {
        self.capture_stack = capture;
        self
    }

    /// The fields of the event, in the order that their values are written.
    #[must_use]
    pub const fn fields(mut self, fields: &'a [EventField<'a>]) -> Self {
        self.fields = fields;
        self
    }

    /// The name of the event.
    #[must_use]
    pub const fn name(&self) -> &'a str {
        self.name
    }

    /// The number of the event.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }
}

/// Where the bytes of an event go: a buffer of exactly the length of the payload.
struct Writer<'a> {
    buffer: &'a mut [u8],
    at: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) {
        let end = self.at + bytes.len();
        self.buffer[self.at..end].copy_from_slice(bytes);
        self.at = end;
    }
}

/// A value that is written to an event.
trait Encode {
    /// The number of bytes that the value takes, if it can be written at all.
    fn length(&self) -> Result<usize>;
    /// Write the value. The writer has the room that [`Self::length`] asked for.
    fn put(&self, out: &mut Writer<'_>);
}

macro_rules! numbers {
    ($($number:ty),+) => {$(
        impl Encode for $number {
            fn length(&self) -> Result<usize> {
                Ok(size_of::<$number>())
            }
            fn put(&self, out: &mut Writer<'_>) {
                out.put(&self.to_le_bytes());
            }
        }
    )+};
}
numbers!(i8, u8, i16, u16, i32, u32, i64, u64, f32, f64);

impl Encode for bool {
    fn length(&self) -> Result<usize> {
        Ok(size_of::<u32>())
    }
    fn put(&self, out: &mut Writer<'_>) {
        out.put(&u32::from(*self).to_le_bytes());
    }
}

impl Encode for sys::GUID {
    fn length(&self) -> Result<usize> {
        Ok(16)
    }
    fn put(&self, out: &mut Writer<'_>) {
        out.put(&self.data1.to_le_bytes());
        out.put(&self.data2.to_le_bytes());
        out.put(&self.data3.to_le_bytes());
        out.put(&self.data4);
    }
}

impl Encode for &str {
    fn length(&self) -> Result<usize> {
        // The reader finds the end of a string by its zero unit.
        if self.contains('\0') {
            return Err(Error::InvalidInput("a string of an event contains NUL"));
        }
        self.encode_utf16()
            .count()
            .checked_add(1)
            .and_then(|units| units.checked_mul(2))
            .ok_or(TOO_LONG)
    }
    fn put(&self, out: &mut Writer<'_>) {
        for unit in self.encode_utf16() {
            out.put(&unit.to_le_bytes());
        }
        out.put(&[0, 0]);
    }
}

/// The file time of the Unix epoch: the 100 nanosecond intervals from 1601 to 1970.
pub(super) const UNIX_EPOCH_FILE_TIME: i128 = 116_444_736_000_000_000;
/// The file time of the last instant that a .NET `DateTime` holds, at the end of the
/// year 9999: its largest tick count less the ticks from the year 1 to the year 1601.
const LAST_FILE_TIME: i128 = 3_155_378_975_999_999_999 - 504_911_232_000_000_000;

/// The Windows file time of the instant that is a duration after the Unix epoch, or
/// a duration before it, if a .NET `DateTime` can hold it. A part of an interval is
/// dropped, so the time is never later than the instant.
fn file_time_at(offset: std::result::Result<Duration, Duration>) -> Result<i64> {
    let intervals = match offset {
        Ok(after) => {
            i128::try_from(after.as_nanos() / 100).map(|after| UNIX_EPOCH_FILE_TIME + after)
        }
        Err(before) => i128::try_from(before.as_nanos().div_ceil(100))
            .map(|before| UNIX_EPOCH_FILE_TIME - before),
    };
    intervals
        .ok()
        .filter(|intervals| (0..=LAST_FILE_TIME).contains(intervals))
        .and_then(|intervals| i64::try_from(intervals).ok())
        .ok_or(Error::InvalidInput(
            "a time of an event is not between the years 1601 and 9999",
        ))
}

/// The Windows file time of `time`, if a .NET `DateTime` can hold it.
fn file_time(time: SystemTime) -> Result<i64> {
    file_time_at(
        time.duration_since(UNIX_EPOCH)
            .map_err(|before| before.duration()),
    )
}

impl Encode for SystemTime {
    fn length(&self) -> Result<usize> {
        file_time(*self).map(|_| size_of::<i64>())
    }
    fn put(&self, out: &mut Writer<'_>) {
        // The length was asked for first, so the time is one that can be written.
        out.put(&file_time(*self).unwrap_or_default().to_le_bytes());
    }
}

const TOO_LONG: Error = Error::InvalidInput("the values of an event are too long");

fn array_length<T: Encode>(items: &[T]) -> Result<usize> {
    if items.len() > usize::from(u16::MAX) {
        return Err(Error::InvalidInput(
            "an array of an event has more than 65535 elements",
        ));
    }
    items.iter().try_fold(size_of::<u16>(), |length, item| {
        length.checked_add(item.length()?).ok_or(TOO_LONG)
    })
}

fn put_array<T: Encode>(items: &[T], out: &mut Writer<'_>) {
    // The length was asked for first, so the count fits.
    out.put(&u16::try_from(items.len()).unwrap_or(u16::MAX).to_le_bytes());
    for item in items {
        item.put(out);
    }
}

macro_rules! values {
    ($($(#[$doc:meta])* $scalar:ident, $array:ident: $rust:ty,)+) => {
        /// One value of an event, for one of its fields.
        ///
        /// The variant says which [`EventType`] the value is of, and whether it is one
        /// value or an array. [`EventPipeEvent::write`] takes one for each field of the
        /// event, in order, and refuses a value that is not of the type of its field.
        /// Most values convert with `into`:
        ///
        /// ```
        /// use clr_profiler::EventValue;
        ///
        /// let frames = [0x7ff8_1000_u64, 0x7ff8_2000];
        /// let values: [EventValue<'_>; 3] = [42_u32.into(), "name".into(), frames[..].into()];
        /// assert_eq!(values[0], EventValue::U32(42));
        /// assert_eq!(values[2], EventValue::U64s(&frames));
        /// ```
        #[derive(Clone, Copy, Debug, PartialEq)]
        #[non_exhaustive]
        pub enum EventValue<'a> {
            $($(#[$doc])* $scalar($rust),)+
            $(
                #[doc = concat!(
                    "An array of [`EventType::", stringify!($scalar), "`] values."
                )]
                $array(&'a [$rust]),
            )+
        }

        impl EventValue<'_> {
            /// The type of the value, and whether it is an array.
            fn shape(&self) -> (EventType, bool) {
                match self {
                    $(Self::$scalar(_) => (EventType::$scalar, false),)+
                    $(Self::$array(_) => (EventType::$scalar, true),)+
                }
            }

            fn length(&self) -> Result<usize> {
                match self {
                    $(Self::$scalar(value) => value.length(),)+
                    $(Self::$array(items) => array_length(items),)+
                }
            }

            fn put(&self, out: &mut Writer<'_>) {
                match self {
                    $(Self::$scalar(value) => value.put(out),)+
                    $(Self::$array(items) => put_array(items, out),)+
                }
            }
        }
    };
}

values! {
    /// A Boolean.
    Bool, Bools: bool,
    /// A UTF-16 code unit.
    Char, Chars: u16,
    /// A signed 8-bit integer.
    I8, I8s: i8,
    /// An unsigned 8-bit integer.
    U8, U8s: u8,
    /// A signed 16-bit integer.
    I16, I16s: i16,
    /// An unsigned 16-bit integer.
    U16, U16s: u16,
    /// A signed 32-bit integer.
    I32, I32s: i32,
    /// An unsigned 32-bit integer.
    U32, U32s: u32,
    /// A signed 64-bit integer.
    I64, I64s: i64,
    /// An unsigned 64-bit integer.
    U64, U64s: u64,
    /// An IEEE 32-bit float.
    F32, F32s: f32,
    /// An IEEE 64-bit float.
    F64, F64s: f64,
    /// A GUID.
    Guid, Guids: sys::GUID,
    /// A string without a NUL character.
    String, Strings: &'a str,
    /// A date and time between the years 1601 and 9999.
    DateTime, DateTimes: SystemTime,
}

macro_rules! conversions {
    ($($scalar:ident, $array:ident: $rust:ty,)+) => {$(
        impl<'a> From<$rust> for EventValue<'a> {
            fn from(value: $rust) -> Self {
                Self::$scalar(value)
            }
        }
        impl<'a> From<&'a [$rust]> for EventValue<'a> {
            fn from(items: &'a [$rust]) -> Self {
                Self::$array(items)
            }
        }
    )+};
}

// A 16-bit number converts to `U16`; a code unit is written as `Char` by name.
conversions! {
    Bool, Bools: bool,
    I8, I8s: i8,
    U8, U8s: u8,
    I16, I16s: i16,
    U16, U16s: u16,
    I32, I32s: i32,
    U32, U32s: u32,
    I64, I64s: i64,
    U64, U64s: u64,
    F32, F32s: f32,
    F64, F64s: f64,
    Guid, Guids: sys::GUID,
    String, Strings: &'a str,
    DateTime, DateTimes: SystemTime,
}

/// The number of bytes that `values` take as the payload of an event with `fields`.
fn payload_length(fields: &[(EventType, bool)], values: &[EventValue<'_>]) -> Result<usize> {
    if values.len() != fields.len() {
        return Err(Error::InvalidInput(
            "an event is written with one value for each of its fields",
        ));
    }
    let mut length = 0_usize;
    for (value, field) in values.iter().zip(fields) {
        if value.shape() != *field {
            return Err(Error::InvalidInput(
                "a value of an event is not of the type of its field",
            ));
        }
        length = length.checked_add(value.length()?).ok_or(TOO_LONG)?;
    }
    if u32::try_from(length).is_err() {
        return Err(TOO_LONG);
    }
    Ok(length)
}

/// Write `values` to `buffer`, which has the length that [`payload_length`] gave.
fn encode(values: &[EventValue<'_>], buffer: &mut [u8]) {
    let mut out = Writer { buffer, at: 0 };
    for value in values {
        value.put(&mut out);
    }
    debug_assert_eq!(out.at, out.buffer.len());
}

/// A name as the runtime takes it: UTF-16 with a terminating zero unit.
pub(super) fn native_name(name: &str) -> Result<Vec<u16>> {
    if name.is_empty() {
        return Err(Error::InvalidInput("an EventPipe name is empty"));
    }
    if name.contains('\0') {
        return Err(Error::InvalidInput("an EventPipe name contains NUL"));
    }
    Ok(name.encode_utf16().chain(Some(0)).collect())
}

/// An EventPipe provider of the profiler, for the length of initialization.
///
/// A provider is what a session asks for by name, and what the events of the profiler
/// belong to. It is made with [`ProfilerContext::create_event_pipe_provider`], and its
/// events are defined before initialization returns; the events are then kept and
/// written for as long as the profiler runs. The runtime keeps the provider until the
/// process exits.
///
/// ```compile_fail
/// use clr_profiler::EventPipeProvider;
/// fn require_send<T: Send>() {}
/// require_send::<EventPipeProvider<'static>>();
/// ```
pub struct EventPipeProvider<'scope> {
    runtime: &'scope Runtime,
    info: &'scope sys::ICorProfilerInfo12,
    provider: EventPipeProviderId,
    _scope: PhantomData<*mut ()>,
}

impl fmt::Debug for EventPipeProvider<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventPipeProvider")
            .field("id", &self.provider)
            .finish_non_exhaustive()
    }
}

impl EventPipeProvider<'_> {
    /// The identifier that the runtime knows the provider by.
    #[must_use]
    pub fn id(&self) -> EventPipeProviderId {
        self.provider
    }

    /// Define an event of the provider.
    ///
    /// The runtime describes the event to the readers of a session from the
    /// definition, so a reader needs no manifest. The number and the version of an
    /// event are not checked against those of the events defined before it.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] if the name of the event or of a field is empty or
    /// contains NUL, [`Error::Shutdown`] once shutdown has begun, [`Error::HResult`] if
    /// the runtime refuses the definition, and [`Error::InvalidNativeData`] if it
    /// reports success and gives no event, which it does when it is out of memory.
    pub fn define_event(&self, definition: &EventDefinition<'_>) -> Result<EventPipeEvent> {
        let name = native_name(definition.name)?;
        let names = definition
            .fields
            .iter()
            .map(|field| native_name(field.name))
            .collect::<Result<Vec<_>>>()?;
        let mut descriptors: Vec<_> = definition
            .fields
            .iter()
            .zip(&names)
            .map(|(field, name)| {
                let (kind, element) = if field.array {
                    (
                        sys::COR_PRF_EVENTPIPE_PARAM_TYPE::COR_PRF_EVENTPIPE_ARRAY.0,
                        field.kind.code(),
                    )
                } else {
                    (field.kind.code(), 0)
                };
                sys::COR_PRF_EVENTPIPE_PARAM_DESC {
                    r#type: kind,
                    elementType: element,
                    name: name.as_ptr(),
                }
            })
            .collect();
        let count = u32::try_from(descriptors.len())
            .map_err(|_| Error::InvalidInput("an event has too many fields"))?;
        // The runtime takes no descriptors as a null pointer.
        let descriptors = if descriptors.is_empty() {
            ptr::null_mut()
        } else {
            descriptors.as_mut_ptr()
        };
        let _operation = self.runtime.operations.enter()?;
        let mut event = 0;
        // SAFETY: the provider is one that the runtime gave during this callback, where
        // the runtime may take its configuration lock and collect; the names and the
        // descriptors are live, terminated and counted; `event` is writable; and the
        // gate keeps shutdown from completing during the call.
        check(unsafe {
            self.info.EventPipeDefineEvent(
                self.provider.as_raw(),
                name.as_ptr(),
                definition.id,
                definition.keywords,
                definition.version,
                definition.level.as_raw(),
                definition.opcode,
                i32::from(definition.capture_stack),
                count,
                descriptors,
                &mut event,
            )
        })?;
        let event = NonZeroUsize::new(event).ok_or(Error::InvalidNativeData(
            "the runtime defined an EventPipe event and gave none",
        ))?;
        Ok(EventPipeEvent {
            info: self.info.clone(),
            operations: Arc::clone(&self.runtime.operations),
            event,
            fields: definition
                .fields
                .iter()
                .map(|field| (field.kind, field.array))
                .collect(),
        })
    }
}

impl ProfilerContext<'_> {
    /// Create an EventPipe provider of the profiler, to define its events with.
    ///
    /// The provider is made here, during initialization, because the runtime takes the
    /// lock of its EventPipe configuration to make it and may collect, which it must
    /// not do inside most other callbacks.
    ///
    /// The runtime tells a profiler that monitors EventPipe about every new provider.
    /// It is not told about this one, which it has just been given; see
    /// [`Profiler::event_pipe_provider_created`](crate::Profiler::event_pipe_provider_created).
    ///
    /// # Errors
    /// [`Error::Unsupported`] on a runtime without EventPipe for profilers, which .NET 5
    /// brought; see [`Capabilities::event_pipe`](crate::Capabilities::event_pipe).
    /// [`Error::InvalidInput`] if the name is empty or contains NUL,
    /// [`Error::Shutdown`] once shutdown has begun, [`Error::HResult`] if the runtime
    /// refuses, and [`Error::InvalidNativeData`] if it reports success and gives no
    /// provider.
    pub fn create_event_pipe_provider(&self, name: &str) -> Result<EventPipeProvider<'_>> {
        let info = self
            .runtime
            .info12
            .as_ref()
            .ok_or(Error::Unsupported("EventPipe"))?;
        let name = native_name(name)?;
        // The runtime reports the provider to the profiler before the call returns,
        // on this thread, which the operation marks.
        let _operation = self.runtime.operations.enter()?;
        let mut provider = 0;
        // SAFETY: the name is live and terminated, `provider` is writable, the gate
        // keeps shutdown from completing during the call, and this is initialization,
        // where the runtime may take its configuration lock and collect.
        check(unsafe { info.EventPipeCreateProvider(name.as_ptr(), &mut provider) })?;
        if provider == 0 {
            return Err(Error::InvalidNativeData(
                "the runtime created an EventPipe provider and gave none",
            ));
        }
        Ok(EventPipeProvider {
            runtime: self.runtime,
            info,
            provider: EventPipeProviderId::from_raw(provider),
            _scope: PhantomData,
        })
    }
}

/// The payloads that are no longer than this are written from the stack.
const INLINE: usize = 256;

/// An event of the profiler, which any thread can write for as long as the profiler runs.
///
/// An event is defined with [`EventPipeProvider::define_event`] during initialization
/// and kept by the profiler, usually in the profiler itself:
///
/// ```no_run
/// use clr_profiler::prelude::*;
/// use clr_profiler::{
///     EventDefinition, EventField, EventPipeEvent, EventType, Result,
/// };
///
/// struct Allocations {
///     allocated: EventPipeEvent,
/// }
///
/// impl Profiler for Allocations {
///     fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
///         let provider = context.create_event_pipe_provider("My-Profiler")?;
///         let allocated = provider.define_event(
///             &EventDefinition::new("Allocated", 1).fields(&[
///                 EventField::new("Class", EventType::U64),
///                 EventField::new("Name", EventType::String),
///             ]),
///         )?;
///         context.set_event_mask(EventMask::OBJECT_ALLOCATED)?;
///         Ok(Self { allocated })
///     }
///
///     fn object_allocated(&self, _: &ObjectContext<'_>, event: ObjectAllocated) -> Result {
///         let class = event.class_id.as_raw() as u64;
///         self.allocated.write(&[class.into(), "a class".into()])
///     }
/// }
/// ```
///
/// Nothing is written, and no error is reported, while no session listens for the
/// event. The values are still checked and laid out first.
pub struct EventPipeEvent {
    info: sys::ICorProfilerInfo12,
    operations: Arc<Gate>,
    event: NonZeroUsize,
    /// The type of each field, and whether it is an array.
    fields: Box<[(EventType, bool)]>,
}

// SAFETY: the interface is free-threaded, the runtime allows an event to be written
// from any thread without an order between threads, and nothing else is shared but
// the gate and the description of the fields, which is never changed.
unsafe impl Send for EventPipeEvent {}
// SAFETY: as for `Send`; writing takes a shared reference and changes nothing here.
unsafe impl Sync for EventPipeEvent {}

impl fmt::Debug for EventPipeEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventPipeEvent")
            .field("fields", &self.fields.len())
            .finish_non_exhaustive()
    }
}

impl EventPipeEvent {
    /// Write the event with one value for each of its fields, in order.
    ///
    /// The event belongs to the activity of the thread that writes it, if the thread is
    /// one that runs managed code and has one. The runtime copies the values before
    /// the call returns, and drops the event without a report when a session has no
    /// room for it.
    ///
    /// The runtime delivers an event to the sessions of profilers on the thread that
    /// writes it, before the call returns. A profiler is not told about an event that
    /// it writes here; see
    /// [`Profiler::event_pipe_event_delivered`](crate::Profiler::event_pipe_event_delivered).
    /// An event can be written from inside that callback.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] if the values are not those of the fields: a different
    /// number of them, a value of another type, a string that contains NUL, an array of
    /// more than 65535 elements or a time outside the years 1601 to 9999. The runtime is
    /// not called then. [`Error::Shutdown`] once shutdown has begun, and
    /// [`Error::HResult`] if the runtime refuses the call.
    pub fn write(&self, values: &[EventValue<'_>]) -> Result {
        self.write_with_activity(None, None, values)
    }

    /// Write the event as [`Self::write`] does, as part of an activity that is named.
    ///
    /// `activity` is the activity that the event belongs to, in place of the one of the
    /// thread, and `related` is an activity that this one has to do with, such as the
    /// one that started it.
    ///
    /// # Errors
    /// As for [`Self::write`].
    pub fn write_with_activity(
        &self,
        activity: Option<&sys::GUID>,
        related: Option<&sys::GUID>,
        values: &[EventValue<'_>],
    ) -> Result {
        let length = payload_length(&self.fields, values)?;
        let mut inline = [0_u8; INLINE];
        let mut spilled = Vec::new();
        let payload = if length <= INLINE {
            &mut inline[..length]
        } else {
            spilled.resize(length, 0);
            &mut spilled[..]
        };
        encode(values, payload);
        let mut data = sys::COR_PRF_EVENT_DATA {
            ptr: payload.as_ptr() as usize as u64,
            // The length was checked to fit when it was worked out.
            size: u32::try_from(length).map_err(|_| TOO_LONG)?,
            reserved: 0,
        };
        // The runtime takes an event without fields as no data at all.
        let (count, data) = if values.is_empty() {
            (0, ptr::null_mut())
        } else {
            (1, &raw mut data)
        };
        let activity = activity.map_or(ptr::null(), ptr::from_ref);
        let related = related.map_or(ptr::null(), ptr::from_ref);
        // The runtime delivers the event to the profiler's own sessions before the
        // call returns, on this thread, which the operation marks.
        let _operation = self.operations.enter()?;
        // SAFETY: the event is one that the runtime defined and keeps until the process
        // exits; the payload, its descriptor and the activities are live for the call,
        // which copies them; and the gate keeps shutdown from completing during it.
        check(unsafe {
            self.info
                .EventPipeWriteEvent(self.event.get(), count, data, activity, related)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        HResult,
        runtime::{
            fake::{self, fake},
            inside_operation,
        },
    };
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    /// The object pointer of the functions of the interface that has EventPipe.
    type This = std::ptr::NonNull<std::ptr::NonNull<sys::ICorProfilerInfo12VTable>>;

    const PROVIDER: usize = 0x5000;
    const EVENT: usize = 0x6000;
    const GUID: sys::GUID = sys::GUID {
        data1: 0x176f_bed1,
        data2: 0xa55c,
        data3: 0x4796,
        data4: [0x98, 0xca, 0xa9, 0xda, 0x0e, 0xf8, 0x83, 0xe7],
    };

    /// What the fake was asked to define.
    #[derive(Debug, Default, PartialEq)]
    struct Defined {
        provider: usize,
        name: String,
        id: u32,
        keywords: u64,
        version: u32,
        level: u32,
        opcode: u8,
        stack: i32,
        /// The native type, the native element type and the name of each field.
        fields: Vec<(u32, u32, String)>,
    }

    /// What the fake was asked to write.
    #[derive(Debug, Default, PartialEq)]
    struct Written {
        event: usize,
        count: u32,
        size: Option<u32>,
        /// The bytes of the payload, which Miri cannot read through the address that
        /// the descriptor carries as a number.
        payload: Option<Vec<u8>>,
        activity: Option<sys::GUID>,
        related: Option<sys::GUID>,
    }

    #[repr(C)]
    struct Fake {
        object: fake::Object,
        /// The status and the value that each of the three functions gives.
        create: (i32, usize),
        define: (i32, usize),
        write: i32,
        provider: Mutex<Option<String>>,
        defined: Mutex<Vec<Defined>>,
        written: Mutex<Vec<Written>>,
        /// How many calls the fake has taken. Each finds its thread inside an operation.
        calls: AtomicUsize,
    }

    /// The text of a terminated UTF-16 string.
    ///
    /// # Safety
    /// `text` points to code units that end with a zero unit.
    unsafe fn text(text: *const u16) -> String {
        // SAFETY: the caller says so.
        unsafe {
            let length = (0..).find(|&at| *text.add(at) == 0).unwrap();
            String::from_utf16(std::slice::from_raw_parts(text, length)).unwrap()
        }
    }

    /// Count a call. The runtime reports a provider and delivers an event from here,
    /// on a thread that says that it is inside an operation of the SDK.
    fn call(fake: &Fake) {
        assert!(inside_operation());
        fake.calls.fetch_add(1, Ordering::Relaxed);
    }

    unsafe extern "system" fn create(this: This, name: *const u16, provider: *mut usize) -> i32 {
        // SAFETY: the tests keep the fake alive while a reference to it exists, and the
        // wrapper passes a terminated name and writable storage for the provider.
        unsafe {
            let fake: &Fake = fake(this);
            call(fake);
            *fake.provider.lock().unwrap() = Some(text(name));
            *provider = fake.create.1;
            fake.create.0
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the signature is that of the native function"
    )]
    unsafe extern "system" fn define(
        this: This,
        provider: usize,
        name: *const u16,
        id: u32,
        keywords: u64,
        version: u32,
        level: u32,
        opcode: u8,
        stack: i32,
        count: u32,
        descriptors: *mut sys::COR_PRF_EVENTPIPE_PARAM_DESC,
        event: *mut usize,
    ) -> i32 {
        // SAFETY: as for `create`, with as many descriptors as the count says.
        unsafe {
            let fake: &Fake = fake(this);
            call(fake);
            assert_eq!(descriptors.is_null(), count == 0);
            let fields = (0..count as usize)
                .map(|at| {
                    let field = *descriptors.add(at);
                    (field.r#type, field.elementType, text(field.name))
                })
                .collect();
            fake.defined.lock().unwrap().push(Defined {
                provider,
                name: text(name),
                id,
                keywords,
                version,
                level,
                opcode,
                stack,
                fields,
            });
            *event = fake.define.1;
            fake.define.0
        }
    }

    unsafe extern "system" fn write(
        this: This,
        event: usize,
        count: u32,
        data: *mut sys::COR_PRF_EVENT_DATA,
        activity: *const sys::GUID,
        related: *const sys::GUID,
    ) -> i32 {
        // SAFETY: as for `create`; the data and the activities are live or null.
        unsafe {
            let fake: &Fake = fake(this);
            call(fake);
            assert_eq!(data.is_null(), count == 0);
            let data = data.as_ref();
            fake.written.lock().unwrap().push(Written {
                event,
                count,
                size: data.map(|data| data.size),
                payload: data.filter(|_| !cfg!(miri)).map(|data| {
                    assert_eq!(data.reserved, 0);
                    std::slice::from_raw_parts(data.ptr as usize as *const u8, data.size as usize)
                        .to_vec()
                }),
                activity: activity.as_ref().copied(),
                related: related.as_ref().copied(),
            });
            fake.write
        }
    }

    /// The table of the fake, with the three EventPipe functions.
    fn table() -> &'static fake::Table {
        static TABLE: std::sync::OnceLock<Box<fake::Table>> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            // SAFETY: each function has the signature of the slot that it is written to.
            unsafe {
                fake::table(|table| {
                    let table = &raw mut (*table).parent;
                    (&raw mut (*table).EventPipeCreateProvider).write(create);
                    (&raw mut (*table).EventPipeDefineEvent).write(define);
                    (&raw mut (*table).EventPipeWriteEvent).write(write);
                })
            }
        })
    }

    impl Fake {
        fn new() -> Box<Self> {
            Box::new(Self {
                object: fake::Object::new(table()),
                create: (0, PROVIDER),
                define: (0, EVENT),
                write: 0,
                provider: Mutex::default(),
                defined: Mutex::default(),
                written: Mutex::default(),
                calls: AtomicUsize::new(0),
            })
        }

        fn runtime(&self, event_pipe: bool) -> Runtime {
            // SAFETY: the object is the first field of the fake, which every test keeps
            // until its runtime and its events are gone.
            unsafe { fake::Object::runtime(self, event_pipe) }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::Relaxed)
        }

        fn written(&self) -> Vec<Written> {
            std::mem::take(&mut self.written.lock().unwrap())
        }
    }

    fn context(runtime: &Runtime) -> ProfilerContext<'_> {
        ProfilerContext {
            runtime,
            _scope: PhantomData,
        }
    }

    /// An event of the fake with `fields`.
    fn event(runtime: &Runtime, fields: &[EventField<'_>]) -> EventPipeEvent {
        context(runtime)
            .create_event_pipe_provider("Provider")
            .unwrap()
            .define_event(&EventDefinition::new("Event", 1).fields(fields))
            .unwrap()
    }

    /// The payload that `values` make for an event whose fields they match.
    fn payload(values: &[EventValue<'_>]) -> Vec<u8> {
        let fields: Vec<_> = values.iter().map(EventValue::shape).collect();
        let mut payload = vec![0xaa; payload_length(&fields, values).unwrap()];
        encode(values, &mut payload);
        payload
    }

    #[test]
    fn a_provider_and_its_events_are_defined_as_they_are_described() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let context = context(&runtime);
        let provider = context.create_event_pipe_provider("My-Prövider").unwrap();
        assert_eq!(provider.id(), EventPipeProviderId::from_raw(PROVIDER));
        assert_eq!(
            fake.provider.lock().unwrap().as_deref(),
            Some("My-Prövider")
        );
        assert_eq!(fake.calls(), 1);
        assert!(!inside_operation());

        let event = provider
            .define_event(
                &EventDefinition::new("Sample", 7)
                    .version(3)
                    .keywords(0x8000_0000_0000_0001)
                    .level(EventLevel::VERBOSE)
                    .opcode(1)
                    .capture_stack(true)
                    .fields(&[
                        EventField::new("Name", EventType::String),
                        EventField::array("Frames", EventType::U64),
                        EventField::new("When", EventType::DateTime),
                    ]),
            )
            .unwrap();
        provider
            .define_event(&EventDefinition::new("Empty", 8))
            .unwrap();
        assert_eq!(
            *fake.defined.lock().unwrap(),
            [
                Defined {
                    provider: PROVIDER,
                    name: "Sample".into(),
                    id: 7,
                    keywords: 0x8000_0000_0000_0001,
                    version: 3,
                    level: 5,
                    opcode: 1,
                    stack: 1,
                    fields: vec![
                        (18, 0, "Name".into()),
                        (19, 12, "Frames".into()),
                        (16, 0, "When".into()),
                    ],
                },
                Defined {
                    provider: PROVIDER,
                    name: "Empty".into(),
                    id: 8,
                    level: 4,
                    ..Defined::default()
                },
            ]
        );
        assert_eq!(fake.calls(), 3);
        assert!(!inside_operation());
        assert_eq!(format!("{event:?}"), "EventPipeEvent { fields: 3, .. }");
        assert_eq!(
            format!("{provider:?}"),
            "EventPipeProvider { id: EventPipeProviderId(0x5000), .. }"
        );

        // The event keeps a reference to the interface, and gives it back.
        let before = fake.object.references();
        drop(event);
        assert_eq!(fake.object.references(), before - 1);
    }

    #[test]
    fn every_type_has_the_native_code_of_its_name() {
        let codes = [
            (EventType::Bool, 3),
            (EventType::Char, 4),
            (EventType::I8, 5),
            (EventType::U8, 6),
            (EventType::I16, 7),
            (EventType::U16, 8),
            (EventType::I32, 9),
            (EventType::U32, 10),
            (EventType::I64, 11),
            (EventType::U64, 12),
            (EventType::F32, 13),
            (EventType::F64, 14),
            (EventType::Guid, 17),
            (EventType::String, 18),
            (EventType::DateTime, 16),
        ];
        for (kind, code) in codes {
            assert_eq!(kind.code(), code, "{kind:?}");
        }
    }

    #[test]
    fn values_are_laid_out_as_a_reader_of_the_stream_expects_them() {
        // The values and the sizes of the runtime's own test of this interface.
        let when = UNIX_EPOCH + Duration::from_nanos(1_579_897_116_000_000_000);
        assert_eq!(file_time(when), Ok(132_243_707_160_000_000));
        let values = [
            EventValue::Bool(true),
            EventValue::Char(u16::from(b'A')),
            EventValue::I8(-124),
            EventValue::U8(125),
            EventValue::I16(-35),
            EventValue::U16(98),
            EventValue::I32(-560),
            EventValue::U32(561),
            EventValue::I64(2_147_483_648),
            EventValue::U64(2_147_483_649),
            EventValue::F32(3.0),
            EventValue::F64(3.023),
            EventValue::Guid(GUID),
            EventValue::String("Hi, ü𝄞"),
            EventValue::DateTime(when),
        ];
        let mut expected = Vec::new();
        expected.extend([1, 0, 0, 0]);
        expected.extend([0x41, 0]);
        expected.extend([0x84]);
        expected.extend([125]);
        expected.extend((-35_i16).to_le_bytes());
        expected.extend([98, 0]);
        expected.extend((-560_i32).to_le_bytes());
        expected.extend([0x31, 0x02, 0, 0]);
        expected.extend([0, 0, 0, 0x80, 0, 0, 0, 0]);
        expected.extend([1, 0, 0, 0x80, 0, 0, 0, 0]);
        expected.extend(3.0_f32.to_bits().to_le_bytes());
        expected.extend(3.023_f64.to_bits().to_le_bytes());
        expected.extend([
            0xd1, 0xbe, 0x6f, 0x17, 0x5c, 0xa5, 0x96, 0x47, 0x98, 0xca, 0xa9, 0xda, 0x0e, 0xf8,
            0x83, 0xe7,
        ]);
        // "Hi, ü" and a character outside the basic plane, as a surrogate pair, then
        // the terminator.
        expected.extend([
            0x48, 0, 0x69, 0, 0x2c, 0, 0x20, 0, 0xfc, 0, 0x34, 0xd8, 0x1e, 0xdd, 0, 0,
        ]);
        expected.extend(132_243_707_160_000_000_i64.to_le_bytes());
        assert_eq!(payload(&values), expected);

        // An array is a 16-bit count and then its elements, each as it is on its own.
        assert_eq!(
            payload(&[EventValue::I32s(&[100, -1])]),
            [2, 0, 100, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]
        );
        assert_eq!(
            payload(&[EventValue::Bools(&[true, false])]),
            [2, 0, 1, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            payload(&[EventValue::Strings(&["a", ""]), EventValue::U8s(&[])]),
            [2, 0, 0x61, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(payload(&[EventValue::Chars(&[0x41])]), [1, 0, 0x41, 0]);
        assert_eq!(
            payload(&[EventValue::Guids(&[GUID]), EventValue::DateTimes(&[when])]).len(),
            2 + 16 + 2 + 8
        );
        assert_eq!(payload(&[]), [0_u8; 0]);
    }

    #[test]
    fn a_time_is_written_only_if_a_reader_can_hold_it() {
        let interval = Duration::from_nanos(100);
        let refused = Err(Error::InvalidInput(
            "a time of an event is not between the years 1601 and 9999",
        ));
        assert_eq!(file_time(UNIX_EPOCH), Ok(116_444_736_000_000_000));
        assert_eq!(
            file_time(UNIX_EPOCH - 3 * interval),
            Ok(116_444_735_999_999_997)
        );
        // A part of an interval is dropped on either side of the epoch.
        assert_eq!(
            file_time_at(Ok(Duration::from_nanos(199))),
            Ok(116_444_736_000_000_001)
        );
        assert_eq!(
            file_time_at(Err(Duration::from_nanos(1))),
            Ok(116_444_735_999_999_999)
        );
        // The first instant of the year 1601 and the one before it.
        let start = Duration::from_secs(11_644_473_600);
        assert_eq!(file_time_at(Err(start)), Ok(0));
        assert_eq!(file_time_at(Err(start + Duration::from_nanos(1))), refused);
        // The last instant of the year 9999 and the one after it.
        let end = Duration::from_secs(253_402_300_800);
        assert_eq!(
            file_time_at(Ok(end - interval)),
            Ok(2_650_467_743_999_999_999)
        );
        assert_eq!(file_time_at(Ok(end)), refused);
        assert_eq!(file_time_at(Ok(Duration::MAX)), refused);
        assert_eq!(file_time_at(Err(Duration::MAX)), refused);

        // A time that cannot be written does not reach the runtime.
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let event = event(&runtime, &[EventField::new("When", EventType::DateTime)]);
        if let Some(early) = UNIX_EPOCH.checked_sub(start + interval) {
            assert_eq!(event.write(&[early.into()]), refused.map(|_| ()));
            assert_eq!(fake.written(), []);
        }
        event.write(&[UNIX_EPOCH.into()]).unwrap();
        assert_eq!(fake.written()[0].size, Some(8));
    }

    #[test]
    fn an_event_is_written_as_one_buffer_with_its_activities() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let fields = [
            EventField::new("Count", EventType::U32),
            EventField::new("Name", EventType::String),
            EventField::array("Frames", EventType::U64),
        ];
        let event = event(&runtime, &fields);
        let frames = [1_u64, 2];
        let values = [7_u32.into(), "x".into(), frames[..].into()];
        let expected = payload(&values);
        assert_eq!(expected.len(), 4 + 4 + 2 + 16);

        event.write(&values).unwrap();
        let other = sys::GUID { data1: 9, ..GUID };
        event
            .write_with_activity(Some(&GUID), Some(&other), &values)
            .unwrap();
        let written = fake.written();
        assert_eq!(
            written,
            [(None, None), (Some(GUID), Some(other))].map(|(activity, related)| Written {
                event: EVENT,
                count: 1,
                size: Some(26),
                payload: (!cfg!(miri)).then(|| expected.clone()),
                activity,
                related,
            })
        );
        // A creation, a definition and two writes.
        assert_eq!(fake.calls(), 4);
        assert!(!inside_operation());

        // An event without fields is written as no data at all.
        let empty = self::event(&runtime, &[]);
        empty.write(&[]).unwrap();
        assert_eq!(
            fake.written(),
            [Written {
                event: EVENT,
                ..Written::default()
            }]
        );
    }

    #[test]
    fn a_payload_of_any_length_is_written_whole() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let event = event(&runtime, &[EventField::array("Bytes", EventType::U8)]);
        // One byte less than the stack buffer holds, exactly what it holds, and more.
        for length in [INLINE - 3, INLINE - 2, INLINE - 1, 4 * INLINE] {
            let bytes: Vec<u8> = (0..length).map(|at| at as u8).collect();
            event.write(&[bytes[..].into()]).unwrap();
            let written = fake.written().pop().unwrap();
            assert_eq!(written.size, Some(length as u32 + 2));
            if let Some(payload) = written.payload {
                assert_eq!(payload[..2], (length as u16).to_le_bytes());
                assert_eq!(payload[2..], bytes);
            }
        }
    }

    #[test]
    fn values_that_are_not_those_of_the_fields_do_not_reach_the_runtime() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let fields = [
            EventField::new("Name", EventType::String),
            EventField::array("Ids", EventType::U16),
        ];
        let event = event(&runtime, &fields);
        let ids = [1_u16];
        let many = vec![0_u16; 65536];
        let count = Err(Error::InvalidInput(
            "an event is written with one value for each of its fields",
        ));
        let kind = Err(Error::InvalidInput(
            "a value of an event is not of the type of its field",
        ));
        let cases: [(&[EventValue<'_>], Result); 8] = [
            (&[], count),
            (&["a".into()], count),
            (&["a".into(), ids[..].into(), 1_u8.into()], count),
            // A value of another type, one value where an array is due, and an array
            // of code units where one of numbers is due.
            (&[1_u32.into(), ids[..].into()], kind),
            (&["a".into(), 1_u16.into()], kind),
            (&["a".into(), EventValue::Chars(&ids)], kind),
            (
                &["a\0b".into(), ids[..].into()],
                Err(Error::InvalidInput("a string of an event contains NUL")),
            ),
            (
                &["a".into(), many[..].into()],
                Err(Error::InvalidInput(
                    "an array of an event has more than 65535 elements",
                )),
            ),
        ];
        for (values, expected) in cases {
            assert_eq!(event.write(values), expected, "{values:?}");
        }
        assert_eq!(fake.written(), []);
        assert_eq!(fake.calls(), 2);

        // The largest array is written.
        event.write(&["a".into(), many[..65535].into()]).unwrap();
        assert_eq!(fake.written()[0].size, Some(4 + 2 + 2 * 65535));
    }

    #[test]
    fn names_that_the_runtime_cannot_take_are_refused() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let context = context(&runtime);
        let empty = Error::InvalidInput("an EventPipe name is empty");
        let nul = Error::InvalidInput("an EventPipe name contains NUL");
        assert_eq!(context.create_event_pipe_provider("").unwrap_err(), empty);
        assert_eq!(context.create_event_pipe_provider("a\0").unwrap_err(), nul);
        assert_eq!(*fake.provider.lock().unwrap(), None);

        let provider = context.create_event_pipe_provider("Provider").unwrap();
        let define = |name, field| {
            provider
                .define_event(
                    &EventDefinition::new(name, 1).fields(&[EventField::new(field, EventType::U8)]),
                )
                .unwrap_err()
        };
        assert_eq!(define("", "Field"), empty);
        assert_eq!(define("Ev\0ent", "Field"), nul);
        assert_eq!(define("Event", ""), empty);
        assert_eq!(define("Event", "\0"), nul);
        assert!(fake.defined.lock().unwrap().is_empty());
    }

    #[test]
    fn a_runtime_that_refuses_or_lacks_event_pipe_gives_nothing() {
        let refusal = HResult::from_raw(0x8000_4005_u32 as i32);
        let fake = Fake::new();
        let runtime = fake.runtime(false);
        assert_eq!(
            context(&runtime)
                .create_event_pipe_provider("Provider")
                .unwrap_err(),
            Error::Unsupported("EventPipe")
        );
        assert_eq!(*fake.provider.lock().unwrap(), None);
        drop(runtime);

        for (create, expected) in [
            ((refusal.as_raw(), PROVIDER), Error::HResult(refusal)),
            (
                (0, 0),
                Error::InvalidNativeData("the runtime created an EventPipe provider and gave none"),
            ),
        ] {
            let mut fake = Fake::new();
            fake.create = create;
            let runtime = fake.runtime(true);
            assert_eq!(
                context(&runtime)
                    .create_event_pipe_provider("Provider")
                    .unwrap_err(),
                expected
            );
            assert!(!inside_operation());
        }

        for (define, expected) in [
            ((refusal.as_raw(), EVENT), Error::HResult(refusal)),
            (
                (0, 0),
                Error::InvalidNativeData("the runtime defined an EventPipe event and gave none"),
            ),
        ] {
            let mut fake = Fake::new();
            fake.define = define;
            let runtime = fake.runtime(true);
            let before = fake.object.references();
            let context = context(&runtime);
            let provider = context.create_event_pipe_provider("Provider").unwrap();
            assert_eq!(
                provider
                    .define_event(&EventDefinition::new("Event", 1))
                    .unwrap_err(),
                expected
            );
            assert_eq!(fake.object.references(), before);
        }

        let mut fake = Fake::new();
        fake.write = refusal.as_raw();
        let runtime = fake.runtime(true);
        let event = event(&runtime, &[]);
        assert_eq!(event.write(&[]), Err(Error::HResult(refusal)));
        assert!(!inside_operation());
    }

    #[test]
    fn after_shutdown_nothing_is_created_defined_or_written() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let context = context(&runtime);
        let provider = context.create_event_pipe_provider("Provider").unwrap();
        let event = provider
            .define_event(&EventDefinition::new("Event", 1))
            .unwrap();
        runtime.operations.close_and_wait();
        assert_eq!(event.write(&[]), Err(Error::Shutdown));
        assert_eq!(
            provider
                .define_event(&EventDefinition::new("Late", 2))
                .unwrap_err(),
            Error::Shutdown
        );
        assert_eq!(
            context.create_event_pipe_provider("Late").unwrap_err(),
            Error::Shutdown
        );
        assert_eq!(fake.written(), []);
        assert_eq!(fake.defined.lock().unwrap().len(), 1);
        assert_eq!(fake.provider.lock().unwrap().as_deref(), Some("Provider"));
        // The event outlives the runtime that made it, and still gives its reference
        // to the interface back.
        let before = fake.object.references();
        drop(runtime);
        drop(event);
        assert!(fake.object.references() < before);
    }

    #[test]
    fn an_event_is_written_from_many_threads_at_once() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let event = event(&runtime, &[EventField::new("Thread", EventType::U32)]);
        drop(runtime);
        std::thread::scope(|scope| {
            for thread in 0..4_u32 {
                let event = &event;
                scope.spawn(move || {
                    for _ in 0..8 {
                        event.write(&[thread.into()]).unwrap();
                    }
                });
            }
        });
        let written = fake.written();
        assert_eq!(written.len(), 32);
        assert!(written.iter().all(|written| written.size == Some(4)));
        assert_eq!(fake.calls(), 2 + 32);
        // The event moves to another thread, which drops it.
        std::thread::spawn(move || drop(event)).join().unwrap();
    }
}
