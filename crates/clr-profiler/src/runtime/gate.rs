// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Drain native operations before returning from CLR Shutdown.
//!
//! No guard may span a user callback, user closure or profiler-worker wait.
//! Otherwise Shutdown could wait for code that itself needs Shutdown to progress.
use crate::{Error, Result};
use std::sync::atomic::{AtomicUsize, Ordering};

const CLOSED: usize = 1usize << (usize::BITS - 1);

#[derive(Default)]
pub(super) struct Gate(AtomicUsize);

pub(super) struct Operation<'a>(&'a Gate);

impl Gate {
    pub(super) fn enter(&self) -> Result<Operation<'_>> {
        // One atomic modification linearizes entry against close. Separate
        // "is open" and increment operations would leave a shutdown race.
        self.0
            .try_update(Ordering::Acquire, Ordering::Relaxed, |state| {
                (state < CLOSED - 1).then(|| state + 1)
            })
            .map_err(|_| Error::Shutdown)?;
        Ok(Operation(self))
    }

    pub(super) fn close_and_wait(&self) {
        self.0.fetch_or(CLOSED, Ordering::AcqRel);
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
    fn unwinding_releases_the_operation() {
        let gate = Gate::default();
        let result = std::panic::catch_unwind(|| {
            let _operation = gate.enter().unwrap();
            panic!("operation failed");
        });
        assert!(result.is_err());
        gate.close_and_wait();
        assert!(matches!(gate.enter(), Err(Error::Shutdown)));
    }
}
