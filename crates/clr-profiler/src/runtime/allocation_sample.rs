// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Allocation samples, read from the events of the runtime's own EventPipe provider.
//!
//! The runtime reports a sample of the objects that are allocated in two ways. Since
//! .NET 10 it picks bytes at random, one in 102400 on average, and writes an
//! `AllocationSampled` event for the object that holds each one. Every runtime writes
//! a `GCAllocationTick` event for the object that takes the bytes allocated on a heap
//! past each 100 KB, unless a session listens for the first kind.
use super::{EventPipeContext, EventPipeProviderConfig};
use crate::{ClassId, EventLevel, EventPipeEventDelivered, Result};
use std::{
    fmt,
    sync::atomic::{AtomicUsize, Ordering},
};

/// The number of the `AllocationSampled` event.
const SAMPLED: u32 = 303;
/// The number of the `GCAllocationTick` event.
const TICK: u32 = 10;
/// The first version of the `GCAllocationTick` event that has every field read here.
const TICK_VERSION: u32 = 4;
/// The bytes that the runtime allocates between two sampled bytes, on average.
const MEAN: f64 = 102_400.0;

/// The heap that an object is allocated on, as the events of the runtime report it.
///
/// This is an open type with associated constants, like the other native values: a
/// kind that this SDK version has no name for stays representable.
///
/// ```
/// use clr_profiler::AllocationKind;
///
/// assert_eq!(AllocationKind::LARGE.as_raw(), 1);
/// assert_eq!(format!("{:?}", AllocationKind::PINNED), "PINNED");
/// assert_eq!(format!("{:?}", AllocationKind::from_raw(9)), "AllocationKind(9)");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct AllocationKind(u32);

impl AllocationKind {
    /// The small object heap.
    pub const SMALL: Self = Self(0);
    /// The large object heap.
    pub const LARGE: Self = Self(1);
    /// The pinned object heap.
    pub const PINNED: Self = Self(2);

    /// Wrap a native value, including one this SDK version has no constant for.
    #[must_use]
    pub const fn from_raw(value: u32) -> Self {
        Self(value)
    }

    /// The native value.
    #[must_use]
    pub const fn as_raw(self) -> u32 {
        self.0
    }
}

/// Formats a named kind as its constant, and any other as the type name and the number.
impl fmt::Debug for AllocationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::SMALL => f.write_str("SMALL"),
            Self::LARGE => f.write_str("LARGE"),
            Self::PINNED => f.write_str("PINNED"),
            Self(value) => write!(f, "AllocationKind({value})"),
        }
    }
}

/// Why the runtime reported an object as a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AllocationSampleSource {
    /// The object holds a byte that the runtime picked at random, which is the
    /// `AllocationSampled` event of .NET 10 and later.
    Randomized {
        /// How far into the object the picked byte is.
        sampled_byte_offset: u64,
    },
    /// The object took the bytes allocated on its heap past 100 KB since the last
    /// such report, which is the `GCAllocationTick` event.
    Tick {
        /// The bytes allocated on the heap since the last report, by objects of any type.
        allocated_bytes: u64,
        /// The number of the heap, which is zero unless the collector has one for
        /// each processor.
        heap: u32,
    },
}

/// One allocated object that the runtime reported as a sample of the allocations.
///
/// The name of the type is borrowed from the event, for the length of the callback.
///
/// ```
/// use clr_profiler::{AllocationSample, AllocationSampleSource};
///
/// /// The bytes that the samples of one type stand for.
/// fn total(samples: &[AllocationSample<'_>]) -> f64 {
///     samples.iter().map(AllocationSample::estimated_bytes).sum()
/// }
///
/// fn is_randomized(sample: &AllocationSample<'_>) -> bool {
///     matches!(sample.source, AllocationSampleSource::Randomized { .. })
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AllocationSample<'a> {
    /// The heap that the object is allocated on.
    pub kind: AllocationKind,
    /// CLR `ClassID` of the object; retaining it does not retain the type.
    pub class_id: ClassId,
    /// The name of the type as UTF-16 code units, each a little-endian pair, without
    /// the zero unit that ends it. See [`Self::type_name`].
    pub type_name_units: &'a [u8],
    /// Where the object is. The runtime has not yet written the type into the object
    /// when it reports a randomized sample, and the object can move or die as soon as
    /// the callback returns: this is a number to tell objects apart by, and not an
    /// `ObjectID`.
    pub address: usize,
    /// The size of the object in bytes, with the padding that the heap adds.
    pub object_size: u64,
    /// Why the object was reported.
    pub source: AllocationSampleSource,
}

impl<'a> AllocationSample<'a> {
    /// Read a sample from an event of the runtime's provider, whose name is
    /// [`AllocationSampling::PROVIDER`]. The result is `None` for an event that is not
    /// an allocation sample.
    ///
    /// An event says which provider it is of by an identifier and not by name, and
    /// this function does not look: given an event of another provider that has the
    /// number of one of the two events, it reads values that mean something else.
    /// [`AllocationSampling::sample`] checks the provider first.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`](crate::Error::InvalidNativeData) if the values of
    /// the event end before the fields of a sample do.
    pub fn parse(event: &EventPipeEventDelivered<'a>) -> Result<Option<Self>> {
        let mut payload = event.payload();
        match (event.event_id, event.event_version) {
            // Kind, runtime instance, type, type name, address, size, offset.
            (SAMPLED, _) => {
                let kind = AllocationKind(payload.u32()?);
                payload.u16()?;
                Ok(Some(Self {
                    kind,
                    class_id: ClassId::from_raw(payload.pointer()?),
                    type_name_units: payload.string_units()?,
                    address: payload.pointer()?,
                    object_size: payload.u64()?,
                    source: AllocationSampleSource::Randomized {
                        sampled_byte_offset: payload.u64()?,
                    },
                }))
            }
            // Amount in 32 bits, kind, runtime instance, amount, type, type name, heap,
            // address, size.
            (TICK, TICK_VERSION..) => {
                payload.u32()?;
                let kind = AllocationKind(payload.u32()?);
                payload.u16()?;
                let allocated_bytes = payload.u64()?;
                let class_id = ClassId::from_raw(payload.pointer()?);
                let type_name_units = payload.string_units()?;
                let heap = payload.u32()?;
                Ok(Some(Self {
                    kind,
                    class_id,
                    type_name_units,
                    address: payload.pointer()?,
                    object_size: payload.u64()?,
                    source: AllocationSampleSource::Tick {
                        allocated_bytes,
                        heap,
                    },
                }))
            }
            _ => Ok(None),
        }
    }

    /// The name of the type, such as `System.String` or `System.Int32[]`.
    ///
    /// The name is copied into a new string. A profiler that counts by type on the
    /// allocating thread uses [`Self::class_id`](Self#structfield.class_id) or
    /// compares [`Self::type_name_units`](Self#structfield.type_name_units), and
    /// makes strings elsewhere.
    #[must_use]
    pub fn type_name(&self) -> String {
        let units = self
            .type_name_units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit));
        char::decode_utf16(units)
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    }

    /// Whether the name of the type is `name`, without making a string of it.
    #[must_use]
    pub fn is_type(&self, name: &str) -> bool {
        self.type_name_units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .eq(name.encode_utf16())
    }

    /// The bytes of allocation that this sample stands for.
    ///
    /// The sum over the samples of a type, a thread or a call site estimates what
    /// that type, thread or call site allocated while the session listened.
    ///
    /// For a randomized sample this is the size of the object divided by the chance
    /// that an object of that size is sampled, which is the unbiased estimate of the
    /// runtime's design. A small object stands for about 102400 bytes and a large one
    /// for little more than itself. The estimate is good to a few percent from about
    /// a thousand samples, and poor from ten.
    ///
    /// For a tick this is everything that was allocated on the heap since the last
    /// tick. The sum is then what was allocated, but each part is credited to the one
    /// object that crossed the line, so a big object is credited more than its share.
    #[must_use]
    pub fn estimated_bytes(&self) -> f64 {
        match self.source {
            AllocationSampleSource::Randomized { .. } => {
                // Bytes are sampled independently, so an object of `size` bytes holds
                // none of them with the chance (1 - 1/MEAN)^size. A size is far below
                // the 2^53 that a double holds exactly.
                let size = self.object_size as f64;
                // The functions are good to a unit in the last place, which near
                // certainty could make the chance more than one, and a sample stand
                // for less than the object that it is.
                let sampled = (-(size * (-1.0 / MEAN).ln_1p()).exp_m1()).min(1.0);
                if sampled > 0.0 { size / sampled } else { 0.0 }
            }
            AllocationSampleSource::Tick {
                allocated_bytes, ..
            } => allocated_bytes as f64,
        }
    }
}

/// The allocation samples of the runtime: what a session asks for to get them, and
/// the reader that picks them out of the events that are delivered.
///
/// A profiler keeps one of these, starts a session with [`Self::RANDOMIZED`] or
/// [`Self::TICKS`] in `initialize`, and gives each delivered event to [`Self::sample`].
///
/// ```
/// use clr_profiler::{AllocationSampling, Result, prelude::*};
/// use std::sync::atomic::{AtomicU64, Ordering};
///
/// struct Allocations {
///     sampling: AllocationSampling,
///     strings: AtomicU64,
/// }
///
/// impl Profiler for Allocations {
///     fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
///         // The session runs until the process exits.
///         context.start_event_pipe_session(&[AllocationSampling::RANDOMIZED])?;
///         Ok(Self { sampling: AllocationSampling::new(), strings: AtomicU64::new(0) })
///     }
///
///     fn event_pipe_event_delivered(
///         &self,
///         context: &EventPipeContext<'_>,
///         event: EventPipeEventDelivered<'_>,
///     ) -> Result {
///         if let Some(sample) = self.sampling.sample(context, &event)?
///             && sample.is_type("System.String")
///         {
///             // The callback runs inside the allocation: count, and do the rest later.
///             self.strings.fetch_add(sample.estimated_bytes() as u64, Ordering::Relaxed);
///         }
///         Ok(())
///     }
/// }
/// ```
#[derive(Debug, Default)]
pub struct AllocationSampling {
    /// The identifier of the runtime's provider once an event has shown it, and zero
    /// until then. The runtime creates the provider before it loads a profiler and
    /// keeps it until the process ends, so the identifier does not come to mean another.
    provider: AtomicUsize,
}

impl AllocationSampling {
    /// The name of the provider of the runtime's events.
    pub const PROVIDER: &'static str = "Microsoft-Windows-DotNETRuntime";

    /// What a session asks for to get randomized samples, which .NET 10 and later
    /// write: the allocation sampling keyword at the informational level.
    ///
    /// While any session in the process asks for this, the runtime writes no ticks
    /// to any session. An earlier runtime does not know the keyword and writes nothing.
    pub const RANDOMIZED: EventPipeProviderConfig<'static> =
        EventPipeProviderConfig::new(Self::PROVIDER, 0x800_0000_0000, EventLevel::INFORMATIONAL);

    /// What a session asks for to get ticks: the collector keyword at the verbose level.
    ///
    /// The session then also gets the other events of the collector, which
    /// [`Self::sample`] passes over.
    pub const TICKS: EventPipeProviderConfig<'static> =
        EventPipeProviderConfig::new(Self::PROVIDER, 0x1, EventLevel::VERBOSE);

    /// A reader that has not yet seen the provider of the runtime.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            provider: AtomicUsize::new(0),
        }
    }

    /// Read an allocation sample from a delivered event, or `None` from any other event.
    ///
    /// The provider of the event is checked: by name the first time that an event
    /// with the number of a sample arrives, and by identifier from then on. An event
    /// that is not a sample costs two comparisons.
    ///
    /// The callback that this is called from runs on the allocating thread, inside
    /// the allocation. It must not allocate a managed object, wait for another
    /// thread or take a lock that a thread can hold while it allocates.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`](crate::Error::InvalidNativeData) if the values of
    /// the event end before the fields of a sample do, and the errors of
    /// [`EventPipeContext::provider_name`] the first time.
    pub fn sample<'a>(
        &self,
        context: &EventPipeContext<'_>,
        event: &EventPipeEventDelivered<'a>,
    ) -> Result<Option<AllocationSample<'a>>> {
        if !matches!(
            (event.event_id, event.event_version),
            (SAMPLED, _) | (TICK, TICK_VERSION..)
        ) {
            return Ok(None);
        }
        let provider = event.provider.as_raw();
        match self.provider.load(Ordering::Relaxed) {
            0 => {
                if context.provider_name()? != Self::PROVIDER {
                    return Ok(None);
                }
                self.provider.store(provider, Ordering::Relaxed);
            }
            known if known != provider => return Ok(None),
            _ => {}
        }
        AllocationSample::parse(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Error, EventPipeProviderId, ThreadId,
        runtime::{
            Runtime,
            fake::{self, fake},
        },
        sys,
    };
    use std::marker::PhantomData;

    /// The object pointer of the functions of the interface that has EventPipe.
    type This = std::ptr::NonNull<std::ptr::NonNull<sys::ICorProfilerInfo12VTable>>;

    /// The provider of the runtime and another one, as the fake knows them.
    const RUNTIME: usize = 0x5000;
    const OTHER: usize = 0x6000;

    #[repr(C)]
    struct Fake {
        object: fake::Object,
        /// How many times a provider was named.
        lookups: AtomicUsize,
    }

    /// Names the two providers, with the length that the runtime gives.
    unsafe extern "system" fn name(
        this: This,
        provider: usize,
        capacity: u32,
        length: *mut u32,
        name: *mut u16,
    ) -> i32 {
        let units: Vec<u16> = match provider {
            RUNTIME => AllocationSampling::PROVIDER.encode_utf16().collect(),
            OTHER => "Another-Provider".encode_utf16().collect(),
            _ => return 0x8007_0057_u32 as i32,
        };
        // SAFETY: the tests keep the fake alive while a reference to it exists, and the
        // wrapper passes a buffer of `capacity` units and writable storage for the
        // length.
        unsafe {
            let fake: &Fake = fake(this);
            fake.lookups.fetch_add(1, Ordering::Relaxed);
            assert!(units.len() + 1 < capacity as usize);
            *length = units.len() as u32 + 1;
            std::ptr::copy_nonoverlapping(units.as_ptr(), name, units.len());
            *name.add(units.len()) = 0;
        }
        0
    }

    fn table() -> &'static fake::Table {
        static TABLE: std::sync::OnceLock<Box<fake::Table>> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            // SAFETY: the function has the signature of the slot that it is written to.
            unsafe {
                fake::table(|table| {
                    let table = &raw mut (*table).parent;
                    (&raw mut (*table).EventPipeGetProviderInfo).write(name);
                })
            }
        })
    }

    impl Fake {
        fn new() -> Box<Self> {
            Box::new(Self {
                object: fake::Object::new(table()),
                lookups: AtomicUsize::new(0),
            })
        }

        fn runtime(&self) -> Runtime {
            // SAFETY: the object is the first field of the fake, which every test keeps
            // until its runtime is gone.
            unsafe { fake::Object::runtime(self, true) }
        }

        fn lookups(&self) -> usize {
            self.lookups.load(Ordering::Relaxed)
        }
    }

    fn context(runtime: &Runtime, provider: usize) -> EventPipeContext<'_> {
        EventPipeContext {
            runtime,
            provider: EventPipeProviderId::from_raw(provider),
            _scope: PhantomData,
        }
    }

    fn event(provider: usize, id: u32, version: u32, data: &[u8]) -> EventPipeEventDelivered<'_> {
        EventPipeEventDelivered {
            provider: EventPipeProviderId::from_raw(provider),
            event_id: id,
            event_version: version,
            metadata: &[],
            data,
            activity_id: None,
            related_activity_id: None,
            thread: ThreadId::from_raw(0),
            stack: crate::EventStack::new(&[]),
        }
    }

    fn text(name: &str) -> Vec<u8> {
        name.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    const NAME: &str = "Fixture.Caf\u{e9}`1[System.Int64][]";
    const TYPE: usize = 0x7ff8_1234_5678_usize;
    const ADDRESS: usize = 0x1f00_0040_usize;

    /// The values of an `AllocationSampled` event, as the manifest of the runtime
    /// lays them out.
    fn sampled(kind: u32, size: u64, offset: u64) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend(kind.to_le_bytes());
        data.extend(9_u16.to_le_bytes());
        data.extend(TYPE.to_le_bytes());
        data.extend(text(NAME));
        data.extend(ADDRESS.to_le_bytes());
        data.extend(size.to_le_bytes());
        data.extend(offset.to_le_bytes());
        data
    }

    /// The values of a `GCAllocationTick` event of version 4.
    fn tick(kind: u32, amount: u64, heap: u32, size: u64) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend((amount as u32).to_le_bytes());
        data.extend(kind.to_le_bytes());
        data.extend(9_u16.to_le_bytes());
        data.extend(amount.to_le_bytes());
        data.extend(TYPE.to_le_bytes());
        data.extend(text(NAME));
        data.extend(heap.to_le_bytes());
        data.extend(ADDRESS.to_le_bytes());
        data.extend(size.to_le_bytes());
        data
    }

    #[test]
    fn a_randomized_sample_is_read_field_by_field() {
        let data = sampled(1, 160_024, 77);
        let sample = AllocationSample::parse(&event(RUNTIME, 303, 0, &data))
            .unwrap()
            .unwrap();
        assert_eq!(sample.kind, AllocationKind::LARGE);
        assert_eq!(sample.class_id, ClassId::from_raw(TYPE));
        assert_eq!(sample.type_name(), NAME);
        assert!(sample.is_type(NAME));
        assert!(!sample.is_type(&NAME[1..]));
        assert!(!sample.is_type(""));
        assert_eq!(sample.address, ADDRESS);
        assert_eq!(sample.object_size, 160_024);
        assert_eq!(
            sample.source,
            AllocationSampleSource::Randomized {
                sampled_byte_offset: 77
            }
        );

        // A later version of the event can only add fields after these.
        let mut longer = data.clone();
        longer.extend([1, 2, 3]);
        assert_eq!(
            AllocationSample::parse(&event(RUNTIME, 303, 1, &longer)).unwrap(),
            Some(sample)
        );
    }

    #[test]
    fn a_tick_is_read_field_by_field() {
        // An amount that does not fit the 32 bits that the event starts with.
        let data = tick(2, 0x1_0000_2000, 3, 4096);
        let sample = AllocationSample::parse(&event(RUNTIME, 10, 4, &data))
            .unwrap()
            .unwrap();
        assert_eq!(sample.kind, AllocationKind::PINNED);
        assert_eq!(sample.class_id, ClassId::from_raw(TYPE));
        assert_eq!(sample.type_name(), NAME);
        assert_eq!(sample.address, ADDRESS);
        assert_eq!(sample.object_size, 4096);
        assert_eq!(
            sample.source,
            AllocationSampleSource::Tick {
                allocated_bytes: 0x1_0000_2000,
                heap: 3
            }
        );
        assert_eq!(sample.estimated_bytes(), 4_294_975_488.0);

        let mut longer = data.clone();
        longer.extend([1, 2, 3]);
        assert_eq!(
            AllocationSample::parse(&event(RUNTIME, 10, 5, &longer)).unwrap(),
            Some(sample)
        );
        // The versions before the fourth lack the address or the size.
        for version in 0..4 {
            assert_eq!(
                AllocationSample::parse(&event(RUNTIME, 10, version, &data)),
                Ok(None)
            );
        }
    }

    #[test]
    fn another_event_is_not_a_sample_and_a_short_one_is_an_error() {
        let data = sampled(0, 24, 0);
        for id in [0, 1, 9, 11, 302, 304] {
            assert_eq!(
                AllocationSample::parse(&event(RUNTIME, id, 0, &data)),
                Ok(None)
            );
        }
        for (id, version, data) in [(303, 0, data), (10, 4, tick(0, 102_500, 0, 24))] {
            for length in 0..data.len() {
                assert!(matches!(
                    AllocationSample::parse(&event(RUNTIME, id, version, &data[..length])),
                    Err(Error::InvalidNativeData(_))
                ));
            }
        }
    }

    #[test]
    fn a_randomized_sample_stands_for_its_size_over_the_chance_of_sampling_it() {
        let estimate = |size: u64| {
            let data = sampled(0, size, 0);
            AllocationSample::parse(&event(RUNTIME, 303, 0, &data))
                .unwrap()
                .unwrap()
                .estimated_bytes()
        };
        // The chance that none of `size` independent bytes is picked, the long way.
        let chance = |size: i32| 1.0 - (1.0 - 1.0 / 102_400.0_f64).powi(size);
        // The largest of these is sampled with a chance that a double cannot tell
        // from one, where the estimate is the size and never below it.
        for size in [24, 80, 4096, 102_400, 160_024, 3_000_000, 10_000_000] {
            let expected = f64::from(size) / chance(size);
            let actual = estimate(u64::from(size.unsigned_abs()));
            assert!((actual / expected - 1.0).abs() < 1e-9, "{size}: {actual}");
            assert!(actual >= f64::from(size));
        }
        // A small object stands for about the mean distance between samples, and an
        // object far above it for itself.
        assert!((102_411.0..102_412.0).contains(&estimate(24)));
        assert!((161_990.0..162_000.0).contains(&estimate(102_400)));
        // The chance is within a unit in the last place of one, and never above it.
        let far = (1_u64 << 40) as f64;
        assert!((far..far * (1.0 + 1e-12)).contains(&estimate(1 << 40)));
        assert_eq!(estimate(0), 0.0);
    }

    #[test]
    fn only_events_of_the_runtime_provider_are_read_and_it_is_named_once() {
        let fake = Fake::new();
        let runtime = fake.runtime();
        let sampling = AllocationSampling::new();
        let data = sampled(0, 24, 3);

        // An event that has no number of a sample is passed over without a question.
        assert_eq!(
            sampling.sample(&context(&runtime, RUNTIME), &event(RUNTIME, 1, 0, &data)),
            Ok(None)
        );
        assert_eq!(fake.lookups(), 0);

        // Another provider can have an event with the number, and can be deleted and
        // its identifier given to a later one, so that it is not one is not remembered.
        for lookups in 1..=2 {
            assert_eq!(
                sampling.sample(&context(&runtime, OTHER), &event(OTHER, 303, 0, &data)),
                Ok(None)
            );
            assert_eq!(fake.lookups(), lookups);
        }

        for _ in 0..3 {
            let sample = sampling
                .sample(&context(&runtime, RUNTIME), &event(RUNTIME, 303, 0, &data))
                .unwrap()
                .unwrap();
            assert_eq!(sample.object_size, 24);
            assert_eq!(fake.lookups(), 3);
        }
        let ticked = tick(0, 102_500, 0, 24);
        assert!(
            sampling
                .sample(&context(&runtime, RUNTIME), &event(RUNTIME, 10, 4, &ticked))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            sampling.sample(&context(&runtime, OTHER), &event(OTHER, 303, 0, &data)),
            Ok(None)
        );
        assert_eq!(fake.lookups(), 3);
    }

    #[test]
    fn a_provider_that_cannot_be_named_gives_an_error_until_the_runtime_provider_is_known() {
        let fake = Fake::new();
        let runtime = fake.runtime();
        let data = sampled(0, 24, 3);
        let delivered = event(RUNTIME, 303, 0, &data);

        let unknown = AllocationSampling::new();
        assert!(matches!(
            unknown.sample(&context(&runtime, 0x9000), &event(0x9000, 303, 0, &data)),
            Err(Error::HResult(_))
        ));

        let known = AllocationSampling::default();
        assert!(
            known
                .sample(&context(&runtime, RUNTIME), &delivered)
                .unwrap()
                .is_some()
        );

        // After shutdown the runtime is not asked, and need not be for a known provider.
        runtime.operations.close_and_wait();
        assert_eq!(
            unknown.sample(&context(&runtime, RUNTIME), &delivered),
            Err(Error::Shutdown)
        );
        assert!(
            known
                .sample(&context(&runtime, RUNTIME), &delivered)
                .unwrap()
                .is_some()
        );
        assert_eq!(fake.lookups(), 1);
    }

    #[test]
    fn a_session_asks_for_samples_by_the_keywords_of_the_runtime() {
        let randomized = AllocationSampling::RANDOMIZED;
        assert_eq!(randomized.name(), "Microsoft-Windows-DotNETRuntime");
        assert_eq!(randomized.keywords(), 0x0000_0800_0000_0000);
        assert_eq!(randomized.level(), EventLevel::INFORMATIONAL);

        let ticks = AllocationSampling::TICKS;
        assert_eq!(ticks.name(), "Microsoft-Windows-DotNETRuntime");
        assert_eq!(ticks.keywords(), 1);
        assert_eq!(ticks.level(), EventLevel::VERBOSE);
    }
}
