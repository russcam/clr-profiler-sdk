// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! The hooks that compiled code calls when a function is entered and left.
use super::{JitContext, MethodInfo, ModuleMetadata, Result, RuntimeInfo, check};
use crate::{Error, EventMask, FunctionId, ProfilerContext, sys};
use std::{
    ffi::c_void,
    fmt,
    marker::PhantomData,
    num::NonZeroUsize,
    ptr::{self, NonNull},
    sync::atomic::{AtomicPtr, Ordering},
};

bitflags::bitflags! {
    /// Which hooks the compiled code of a function calls; see
    /// [`ProfilerContext::set_enter_leave_hooks`].
    ///
    /// ```
    /// use clr_profiler::EnterLeaveHooks;
    ///
    /// let hooks = EnterLeaveHooks::ENTER | EnterLeaveHooks::LEAVE;
    /// assert!(EnterLeaveHooks::all().contains(hooks));
    /// assert!(!hooks.contains(EnterLeaveHooks::TAIL_CALL));
    /// ```
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct EnterLeaveHooks: u8 {
        /// [`Profiler::function_enter`](crate::Profiler::function_enter), when a
        /// function is entered.
        const ENTER = 1;
        /// [`Profiler::function_leave`](crate::Profiler::function_leave), when a
        /// function returns.
        const LEAVE = 1 << 1;
        /// [`Profiler::function_tail_call`](crate::Profiler::function_tail_call), when
        /// a function leaves by a tail call.
        const TAIL_CALL = 1 << 2;
    }
}

/// What [`Profiler::map_function`](crate::Profiler::map_function) answers for a
/// function that the runtime is about to compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FunctionMapping {
    /// The code of the function calls no hook.
    Skip,
    /// The code of the function calls the hooks with the identifier of the function,
    /// which is [`FunctionId::as_raw`].
    Hook,
    /// The code of the function calls the hooks with this value, such as an index
    /// into a table of the profiler, so that a hook has nothing to look up.
    HookAs(NonZeroUsize),
}

/// The scope of [`Profiler::map_function`](crate::Profiler::map_function): the
/// function that the runtime is about to compile.
pub struct FunctionContext<'a> {
    pub(crate) function: JitContext<'a>,
}

impl fmt::Debug for FunctionContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FunctionContext")
            .field("function", &self.function.function)
            .finish_non_exhaustive()
    }
}

impl<'a> FunctionContext<'a> {
    pub(crate) fn new(runtime: &'a super::Runtime, function: FunctionId) -> Self {
        Self {
            function: JitContext {
                runtime,
                function,
                // The runtime asks in the middle of the compilation, in preemptive
                // mode and where it may take locks and collect.
                safe_to_block: true,
                _scope: PhantomData,
            },
        }
    }

    /// Copy the metadata of the function.
    ///
    /// # Errors
    /// [`Error::Shutdown`] once shutdown has begun, and [`Error::HResult`] if the
    /// runtime fails.
    pub fn method(&self) -> Result<MethodInfo> {
        self.function.method()
    }

    /// Borrow the metadata of the module of the function for this callback.
    ///
    /// # Errors
    /// As [`FunctionContext::method`].
    pub fn metadata(&self) -> Result<ModuleMetadata<'_>> {
        self.function.metadata()
    }

    /// Return the runtime identity copied during initialization; no native call is made.
    #[must_use]
    pub fn runtime_info(&self) -> &RuntimeInfo {
        self.function.runtime_info()
    }
}

/// The functions that the dispatch of one profiler type gives the runtime, and the
/// callback object that they find the profiler through.
pub(crate) struct HookEntries {
    pub object: NonNull<c_void>,
    pub enter: sys::FunctionEnter3WithInfo,
    pub leave: sys::FunctionLeave3WithInfo,
    pub tail_call: sys::FunctionTailcall3WithInfo,
    pub mapper: sys::FunctionIDMapper2,
}

/// The callback object whose profiler the hooks call.
///
/// A hook gets nothing from the runtime but the identifier of a function, so the
/// object is found here. It is set when the hooks are given to the runtime and
/// cleared when the object is freed. The runtime takes hooks from one profiler of a
/// process, so one object is enough.
pub(crate) static HOOKED: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// Forget `object` as the one that the hooks call, if it is.
pub(crate) fn release(object: *mut c_void) {
    let _ = HOOKED.compare_exchange(object, ptr::null_mut(), Ordering::AcqRel, Ordering::Acquire);
}

const FLAGS: Error = Error::InvalidInput(
    "the event mask needs ENTERLEAVE and one of ENABLE_FRAME_INFO, ENABLE_FUNCTION_ARGS and \
     ENABLE_FUNCTION_RETVAL before the hooks are set",
);

impl ProfilerContext<'_> {
    /// Have the code that the runtime compiles call the profiler when a function is
    /// entered and left: [`Profiler::function_enter`](crate::Profiler::function_enter),
    /// [`Profiler::function_leave`](crate::Profiler::function_leave) and
    /// [`Profiler::function_tail_call`](crate::Profiler::function_tail_call), as
    /// `hooks` selects. The runtime also asks
    /// [`Profiler::map_function`](crate::Profiler::map_function) about each function
    /// that it compiles, which decides whether the function calls the hooks.
    ///
    /// Set the event mask first, with [`EventMask::ENTERLEAVE`] and
    /// [`EventMask::ENABLE_FRAME_INFO`]: the first makes the compiler emit the calls,
    /// and the second has the runtime make them through a helper that keeps the
    /// registers of the function, so that a hook is an ordinary function.
    ///
    /// ```no_run
    /// use clr_profiler::{EnterLeaveHooks, Result, prelude::*};
    /// use std::sync::atomic::{AtomicU64, Ordering};
    ///
    /// struct Calls(AtomicU64);
    ///
    /// impl Profiler for Calls {
    ///     fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
    ///         context.set_event_mask(EventMask::ENTERLEAVE | EventMask::ENABLE_FRAME_INFO)?;
    ///         context.set_enter_leave_hooks(EnterLeaveHooks::ENTER)?;
    ///         Ok(Self(AtomicU64::new(0)))
    ///     }
    ///
    ///     fn function_enter(&self, _: usize) {
    ///         self.0.fetch_add(1, Ordering::Relaxed);
    ///     }
    /// }
    /// ```
    ///
    /// Only code that the runtime compiles after this calls the hooks, which for a
    /// profiler that is loaded at startup is all code but the precompiled code of
    /// the framework. A profiler with hooks cannot be detached.
    ///
    /// # Errors
    /// [`Error::InvalidState`] for a profiler that was attached, because code has
    /// been compiled without the calls, and when another profiler object of this
    /// library has set hooks. [`Error::InvalidInput`] when `hooks` is empty or the
    /// event mask lacks the flags above. [`Error::Shutdown`] once shutdown has
    /// begun, and [`Error::HResult`] if the runtime refuses.
    pub fn set_enter_leave_hooks(&self, hooks: EnterLeaveHooks) -> Result {
        let runtime = self.runtime;
        if runtime.attached {
            return Err(Error::InvalidState(
                "enter and leave hooks are for a profiler that is loaded at startup",
            ));
        }
        if hooks.is_empty() {
            return Err(Error::InvalidInput("no enter or leave hook was selected"));
        }
        let entries = runtime
            .hooks
            .as_ref()
            .ok_or(Error::Unsupported("enter and leave hooks"))?;
        let _operation = runtime.operations.enter()?;
        let mut low = 0;
        // SAFETY: the interface is live during initialization and the output is
        // initialized storage of the native type.
        check(unsafe { runtime.info.GetEventMask(&mut low) })?;
        let mask = EventMask::from_bits_retain(u64::from(low));
        let with_info = EventMask::ENABLE_FRAME_INFO
            | EventMask::ENABLE_FUNCTION_ARGS
            | EventMask::ENABLE_FUNCTION_RETVAL;
        if !mask.contains(EventMask::ENTERLEAVE) || !mask.intersects(with_info) {
            return Err(FLAGS);
        }
        let object = entries.object.as_ptr();
        let claimed = match HOOKED.compare_exchange(
            ptr::null_mut(),
            object,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            // The object has hooks already, and sets them again.
            Err(other) if other == object => false,
            Err(_) => {
                return Err(Error::InvalidState(
                    "another profiler object of this library has set enter and leave hooks",
                ));
            }
        };
        // SAFETY: the functions have the native signatures and stay in the library,
        // which the runtime does not unload while hooks are set. They find the
        // profiler through the object above, which is cleared before it is freed.
        let set = unsafe {
            check(
                runtime.info3.SetEnterLeaveFunctionHooks3WithInfo(
                    hooks
                        .contains(EnterLeaveHooks::ENTER)
                        .then_some(entries.enter),
                    hooks
                        .contains(EnterLeaveHooks::LEAVE)
                        .then_some(entries.leave),
                    hooks
                        .contains(EnterLeaveHooks::TAIL_CALL)
                        .then_some(entries.tail_call),
                ),
            )
            .and_then(|()| {
                // The runtime hands the object back to the mapper with each call.
                check(
                    runtime
                        .info3
                        .SetFunctionIDMapper2(Some(entries.mapper), object.cast_const()),
                )
            })
        };
        // The hooks that the runtime took before still call the object.
        if set.is_err() && claimed {
            release(object);
        }
        set
    }
}
