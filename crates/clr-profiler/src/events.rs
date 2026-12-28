// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Callback values. IDs are opaque and may be invalid immediately after a callback.
//!
//! The SDK creates these values, and later versions may add fields: each type is
//! `#[non_exhaustive]`, so other crates read the fields but cannot build one with a
//! struct expression or match it without `..`.
use crate::{
    ClassId, FunctionId, GcGeneration, GcReason, HResult, ModuleId, ObjectId, RejitId, sys,
};
use std::{
    fmt,
    hash::{Hash, Hasher},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A function is about to be compiled; use the accompanying [`crate::JitContext`] for metadata or IL.
#[non_exhaustive]
pub struct JitCompilationStarted {
    /// Opaque CLR `FunctionID`; observing it does not keep the function or module alive.
    pub function_id: FunctionId,
    /// Whether the CLR permits this callback to block. Metadata operations reject `false`.
    pub safe_to_block: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A JIT compilation attempt has completed. A function can be compiled more than once.
#[non_exhaustive]
pub struct JitCompilationFinished {
    /// Opaque CLR `FunctionID`; observing it does not keep the function or module alive.
    pub function_id: FunctionId,
    /// The outcome reported by the CLR; check it with [`HResult::is_ok`].
    pub status: HResult,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A module load attempt has completed; inspect `status` before treating it as loaded.
#[non_exhaustive]
pub struct ModuleLoadFinished {
    /// Opaque CLR `ModuleID`; this value does not prevent unloading.
    pub module_id: ModuleId,
    /// The outcome reported by the CLR; check it with [`HResult::is_ok`].
    pub status: HResult,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// An allocation observed by the CLR allocation callback.
#[non_exhaustive]
pub struct ObjectAllocated {
    /// Callback-scoped CLR `ObjectID`. It is not a GC root and may move or become invalid.
    pub object_id: ObjectId,
    /// CLR `ClassID` of the allocated object; retaining it does not retain the type.
    pub class_id: ClassId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A managed exception has been thrown, whether or not it will be caught.
#[non_exhaustive]
pub struct ExceptionThrown {
    /// Callback-scoped CLR `ObjectID`. It is not a GC root and may move or become invalid.
    pub object_id: ObjectId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A ReJIT compilation attempt has completed for one function and recompilation ID.
#[non_exhaustive]
pub struct RejitCompilationFinished {
    /// Opaque CLR `FunctionID`; observing it does not keep the function or module alive.
    pub function_id: FunctionId,
    /// CLR `ReJITID` identifying this recompilation of the function.
    pub rejit_id: RejitId,
    /// The outcome reported by the CLR; check it with [`HResult::is_ok`].
    pub status: HResult,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// The generations and reason reported at the start of a garbage collection.
#[non_exhaustive]
pub struct GarbageCollectionStarted<'a> {
    /// The generations being collected, borrowed from the CLR for this callback.
    pub generations: CollectedGenerations<'a>,
    /// Why the collection started.
    pub reason: GcReason,
}

/// The generations a garbage collection covers.
///
/// This borrows the flags the CLR reports for the duration of the callback, one per
/// generation or heap that the runtime knows about.
///
/// ```
/// use clr_profiler::{GarbageCollectionStarted, GcGeneration};
///
/// fn is_full_collection(event: &GarbageCollectionStarted<'_>) -> bool {
///     event.generations.contains(GcGeneration::GEN_2)
/// }
///
/// fn collected(event: &GarbageCollectionStarted<'_>) -> Vec<GcGeneration> {
///     event.generations.iter().collect()
/// }
/// ```
#[derive(Clone, Copy)]
pub struct CollectedGenerations<'a> {
    flags: &'a [sys::BOOL],
}

impl<'a> CollectedGenerations<'a> {
    /// Wrap the native flags, one per generation, where nonzero means collected.
    pub(crate) const fn new(flags: &'a [sys::BOOL]) -> Self {
        Self { flags }
    }

    /// Whether `generation` is being collected.
    ///
    /// A generation the runtime did not report on is not being collected.
    #[must_use]
    pub fn contains(&self, generation: GcGeneration) -> bool {
        usize::try_from(generation.as_raw())
            .ok()
            .and_then(|index| self.flags.get(index))
            .is_some_and(|&flag| flag != 0)
    }

    /// The generations being collected, youngest first.
    pub fn iter(&self) -> impl Iterator<Item = GcGeneration> + use<'a> {
        self.flags
            .iter()
            .zip(0u32..)
            .filter(|&(&flag, _)| flag != 0)
            .map(|(_, index)| GcGeneration::from_raw(index))
    }

    /// How many generations and heaps the runtime reported on, collected or not.
    #[must_use]
    pub fn reported(&self) -> usize {
        self.flags.len()
    }
}

/// Two views are equal when the runtime reported on the same number of generations and
/// the same ones are being collected.
impl PartialEq for CollectedGenerations<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.reported() == other.reported() && self.iter().eq(other.iter())
    }
}

impl Eq for CollectedGenerations<'_> {}

impl Hash for CollectedGenerations<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.reported().hash(state);
        for generation in self.iter() {
            generation.hash(state);
        }
    }
}

/// Formats the collected generations as a list, such as `[GEN_0, GEN_1]`.
impl fmt::Debug for CollectedGenerations<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collected_generations_follow_the_native_flags() {
        // Generations 0 and 1 and the pinned object heap; any nonzero flag counts.
        let generations = CollectedGenerations::new(&[1, -1, 0, 0, 7]);
        assert!(generations.contains(GcGeneration::GEN_0));
        assert!(generations.contains(GcGeneration::GEN_1));
        assert!(!generations.contains(GcGeneration::GEN_2));
        assert!(!generations.contains(GcGeneration::LARGE_OBJECT_HEAP));
        assert!(generations.contains(GcGeneration::PINNED_OBJECT_HEAP));
        assert_eq!(
            generations.iter().collect::<Vec<_>>(),
            [
                GcGeneration::GEN_0,
                GcGeneration::GEN_1,
                GcGeneration::PINNED_OBJECT_HEAP
            ]
        );
        assert_eq!(generations.reported(), 5);
        assert_eq!(
            format!("{generations:?}"),
            "[GEN_0, GEN_1, PINNED_OBJECT_HEAP]"
        );
    }

    #[test]
    fn equality_compares_the_collected_generations_not_the_native_flag_values() {
        let hash = |generations: CollectedGenerations<'_>| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            generations.hash(&mut hasher);
            hasher.finish()
        };
        let one = CollectedGenerations::new(&[1, 0, 1]);
        let other = CollectedGenerations::new(&[-1, 0, 5]);
        assert_eq!(one, other);
        assert_eq!(hash(one), hash(other));
        assert_ne!(one, CollectedGenerations::new(&[1, 1, 1]));
        // The same collected generation, but a different number reported on.
        assert_ne!(
            CollectedGenerations::new(&[1]),
            CollectedGenerations::new(&[1, 0])
        );
    }

    #[test]
    fn generations_the_runtime_did_not_report_are_not_collected() {
        let older_runtime = CollectedGenerations::new(&[1, 1, 1, 1]);
        assert!(!older_runtime.contains(GcGeneration::PINNED_OBJECT_HEAP));
        assert!(!older_runtime.contains(GcGeneration::from_raw(u32::MAX)));
        let none = CollectedGenerations::new(&[]);
        assert_eq!(none.reported(), 0);
        assert_eq!(none.iter().count(), 0);
        assert_eq!(format!("{none:?}"), "[]");
        // A later runtime can report a generation this SDK version has no constant for.
        let newer_runtime = CollectedGenerations::new(&[0, 0, 0, 0, 0, 1]);
        assert!(newer_runtime.contains(GcGeneration::from_raw(5)));
        assert_eq!(
            newer_runtime.iter().collect::<Vec<_>>(),
            [GcGeneration::from_raw(5)]
        );
    }
}
