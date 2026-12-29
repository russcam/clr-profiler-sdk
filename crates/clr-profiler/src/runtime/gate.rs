// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Drain native operations before returning from CLR Shutdown.
//!
//! No guard may span a user callback, user closure or profiler-worker wait.
//! Otherwise Shutdown could wait for code that itself needs Shutdown to progress.
//!
//! Only the callbacks after which the runtime lets go of the profiler wait: `Shutdown`
//! and `ProfilerDetachSucceeded`, where no lock of the runtime that an operation
//! needs is held around the callback. A request to detach closes the gate without
//! waiting, because it can be made in any callback, where an operation of another
//! thread may be waiting for that very callback to return, as one that waits for a
//! collection does while a collection callback runs.
//!
//! Some native functions tell the profiler what they did before they return, on the
//! thread that called them: the runtime reports a handle from inside the call that
//! makes it. Such a callback would run under a guard, and inside a safe function that
//! the profiler may have called with a lock of its own held. A guard therefore marks
//! its thread for as long as it lives, and the dispatch of the callbacks that the
//! runtime makes this way returns without calling the profiler on a marked thread.
//! See decisions 0003 and 0006.
use crate::{Error, Result};
use std::{
    cell::Cell,
    marker::PhantomData,
    sync::atomic::{AtomicUsize, Ordering},
};

const CLOSED: usize = 1usize << (usize::BITS - 1);

thread_local! {
    /// How many operations this thread is inside.
    ///
    /// The value has no destructor, so it can be read while a thread is going away.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Whether this thread is inside a native operation of the SDK, so that a callback
/// on it is a report from inside that operation.
pub(crate) fn inside_operation() -> bool {
    DEPTH.get() != 0
}

/// Run `f` as a native operation of the SDK runs on this thread.
#[cfg(test)]
pub(crate) fn as_inside_operation<T>(f: impl FnOnce() -> T) -> T {
    let gate = Gate::default();
    let _operation = gate.enter().unwrap();
    f()
}

#[derive(Default)]
pub(super) struct Gate(AtomicUsize);

/// An operation that shutdown waits for. It ends on the thread that it began on.
pub(super) struct Operation<'a>(&'a Gate, PhantomData<*mut ()>);

impl Gate {
    pub(super) fn enter(&self) -> Result<Operation<'_>> {
        // One atomic modification linearizes entry against close. Separate
        // "is open" and increment operations would leave a shutdown race.
        self.0
            .try_update(Ordering::Acquire, Ordering::Relaxed, |state| {
                (state < CLOSED - 1).then(|| state + 1)
            })
            .map_err(|_| Error::Shutdown)?;
        DEPTH.set(DEPTH.get() + 1);
        Ok(Operation(self, PhantomData))
    }

    /// Refuse every operation from here on, and leave the ones under way to finish.
    pub(super) fn close(&self) {
        self.0.fetch_or(CLOSED, Ordering::AcqRel);
    }

    pub(super) fn close_and_wait(&self) {
        self.close();
        // Only shutdown waits. Ordinary operations never wait for another
        // operation or take a mutex. Release/Acquire orders all native use
        // before shutdown completes. A timeout cannot safely reopen the gate
        // or return while a native call is still using the runtime.
        while self.0.load(Ordering::Acquire) != CLOSED {
            std::thread::yield_now();
        }
    }
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        DEPTH.set(DEPTH.get() - 1);
        self.0.0.fetch_sub(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, mpsc};

    #[test]
    fn shutdown_drains_entered_operations_and_rejects_late_entry() {
        let gate = Arc::new(Gate::default());
        let operation = gate.enter().unwrap();
        let nested = gate.enter().unwrap();
        let (done, completed) = mpsc::channel();
        let closer = Arc::clone(&gate);
        let thread = std::thread::spawn(move || {
            closer.close_and_wait();
            done.send(()).unwrap();
        });
        while gate.0.load(Ordering::Acquire) & CLOSED == 0 {
            std::thread::yield_now();
        }
        assert!(matches!(gate.enter(), Err(Error::Shutdown)));
        assert!(matches!(
            completed.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        drop(nested);
        assert!(matches!(
            completed.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        drop(operation);
        completed.recv().unwrap();
        thread.join().unwrap();
        assert!(matches!(gate.enter(), Err(Error::Shutdown)));
        gate.close_and_wait(); // Idempotent shutdown.
    }

    #[test]
    fn a_gate_that_is_closed_without_a_wait_lets_its_operations_finish() {
        let gate = Gate::default();
        let operation = gate.enter().unwrap();
        // The thread that closes may itself be inside an operation.
        gate.close();
        assert!(matches!(gate.enter(), Err(Error::Shutdown)));
        assert!(inside_operation());
        drop(operation);
        assert!(!inside_operation());
        // Nothing is left to wait for.
        gate.close();
        gate.close_and_wait();
        assert!(matches!(gate.enter(), Err(Error::Shutdown)));
    }

    #[test]
    fn a_thread_is_inside_its_own_operations_and_for_no_longer() {
        let gate = Gate::default();
        assert!(!inside_operation());
        let operation = gate.enter().unwrap();
        assert!(inside_operation());
        let nested = gate.enter().unwrap();
        // Another thread is not inside the operations of this one.
        std::thread::scope(|scope| {
            scope.spawn(|| assert!(!inside_operation()));
        });
        drop(operation);
        assert!(inside_operation());
        drop(nested);
        assert!(!inside_operation());
        // An operation that is refused leaves no mark.
        gate.close_and_wait();
        assert!(gate.enter().is_err());
        assert!(!inside_operation());
        as_inside_operation(|| assert!(inside_operation()));
        assert!(!inside_operation());
    }

    #[test]
    fn unwinding_releases_the_operation() {
        let gate = Gate::default();
        let result = std::panic::catch_unwind(|| {
            let _operation = gate.enter().unwrap();
            panic!("operation failed");
        });
        assert!(result.is_err());
        assert!(!inside_operation());
        gate.close_and_wait();
        assert!(matches!(gate.enter(), Err(Error::Shutdown)));
    }
}
