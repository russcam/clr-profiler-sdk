// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Hold managed objects with weak, strong and pinned handles, read them again in a later
//! callback, and destroy them from a thread of the profiler.
use clr_profiler::{ClassId, Error, HandleKind, ObjectHandle, ObjectId, Result, prelude::*};
use std::{
    cell::Cell,
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// What the allocation of a type of the fixture asks the profiler to do.
#[derive(Clone, Copy)]
enum Marker {
    /// Hold the object with a handle of this kind.
    Hold(HandleKind),
    /// Hold the object weakly, for the thread of the profiler to watch.
    Watch,
    /// Say what the handles refer to now.
    Report,
    /// Destroy the handles.
    Release,
}

fn marker(name: &str) -> Option<Marker> {
    Some(match name.strip_prefix("HandleFixture.")? {
        "WeaklyHeld" => Marker::Hold(HandleKind::Weak),
        "StronglyHeld" => Marker::Hold(HandleKind::Strong),
        "PinnedHeld" => Marker::Hold(HandleKind::Pinned),
        "Watched" => Marker::Watch,
        "Report" => Marker::Report,
        "Release" => Marker::Release,
        _ => return None,
    })
}

/// A handle, and what its object was when the handle was made.
struct Held {
    handle: ObjectHandle,
    name: String,
    size: usize,
    address: ObjectId,
}

/// What the callbacks and the thread of the profiler share.
///
/// The locks guard the two fields and nothing else: a handle leaves its lock before the
/// runtime is called with it.
#[derive(Default)]
struct Shared {
    held: Mutex<Vec<Held>>,
    watched: Mutex<Option<ObjectHandle>>,
    /// Set once the fixture has asked for the handles to be destroyed.
    release: AtomicBool,
    stop: AtomicBool,
}

/// What the thread of the profiler did.
#[derive(Default)]
struct Watch {
    polls: usize,
    alive: bool,
    destroyed: usize,
    errors: usize,
    stopped: Option<Error>,
}

struct Handles {
    /// Which marker a class is. A class of the fixture is never unloaded, so its
    /// identifier always means the same class.
    classes: RwLock<HashMap<ClassId, Option<Marker>>>,
    shared: Arc<Shared>,
    watcher: Mutex<Option<JoinHandle<Watch>>>,
    /// Handles that the runtime reported, and how many of those reports arrived inside
    /// a call that made one of the handles of this profiler.
    notified: AtomicUsize,
    reentered: AtomicUsize,
}

thread_local! {
    /// Whether this thread is inside `create_handle`.
    static CREATING: Cell<bool> = const { Cell::new(false) };
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Destroy the handles when asked, and watch one object until the runtime shuts down.
///
/// The thread is not a thread of the runtime: it destroys handles and asks what a handle
/// refers to, which a handle allows from any thread, and never touches an object.
fn watch(shared: &Shared) -> Watch {
    let mut watch = Watch::default();
    let mut watched = None;
    loop {
        // Read before anything else, so that the last round sees everything that
        // happened before shutdown began.
        let stopping = shared.stop.load(Ordering::Acquire);
        if shared.release.load(Ordering::Acquire) {
            // From the request on, whatever is held is destroyed, here and not in a
            // callback: no callback waits for this thread.
            let held = std::mem::take(&mut *lock(&shared.held));
            for Held { handle, .. } in held {
                match handle.destroy() {
                    Ok(()) => watch.destroyed += 1,
                    Err(_) => watch.errors += 1,
                }
            }
        }
        if watched.is_none() {
            watched = lock(&shared.watched).take();
        }
        if let Some(handle) = &watched {
            match handle.is_alive() {
                Ok(alive) => {
                    watch.polls += 1;
                    watch.alive = alive;
                }
                // Shutdown has begun: the handle can no longer reach the runtime.
                Err(error) => {
                    watch.stopped = Some(error);
                    return watch;
                }
            }
        }
        if stopping {
            return watch;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

impl Handles {
    fn marker(&self, context: &ObjectContext<'_>, class: ClassId) -> Option<Marker> {
        let known = self
            .classes
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&class)
            .copied();
        known.unwrap_or_else(|| {
            // A type that the runtime does not name here, such as an array, is no marker.
            let found = context.class().ok().and_then(|class| marker(&class.name));
            self.classes
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(class, found);
            found
        })
    }

    fn hold(&self, context: &ObjectContext<'_>, kind: HandleKind) -> Result<ObjectHandle> {
        CREATING.set(true);
        let handle = context.create_handle(kind);
        CREATING.set(false);
        handle
    }

    /// Say which handles still refer to an object, and read those objects again.
    fn report(&self, context: &ObjectContext<'_>) -> Result {
        // The handles leave the lock while the runtime is called, and go back after.
        let held = std::mem::take(&mut *lock(&self.shared.held));
        let read = Self::read(context, &held);
        lock(&self.shared.held).extend(held);
        read
    }

    fn read(context: &ObjectContext<'_>, handles: &[Held]) -> Result {
        // [alive, total] for weak, strong and pinned handles.
        let mut counts = [[0usize; 2]; 3];
        let (mut same, mut moved) = (0, [0usize; 3]);
        for held in handles {
            let kind = match held.handle.kind() {
                HandleKind::Weak => 0,
                HandleKind::Strong => 1,
                HandleKind::Pinned => 2,
                _ => continue,
            };
            counts[kind][1] += 1;
            // A handle is read as an object only here, inside an object callback, where
            // the object stays put.
            let Some(object) = context.resolve(&held.handle)? else {
                continue;
            };
            counts[kind][0] += 1;
            if object.class()?.name == held.name && object.size()? == held.size {
                same += 1;
            }
            if held.handle.object_id()? != Some(held.address) {
                moved[kind] += 1;
            }
        }
        let [weak, strong, pinned] = counts;
        println!(
            "SDK_HANDLES_HELD weak={}/{} strong={}/{} pinned={}/{} same={same} \
             pinned_moved={} strong_moved={}",
            weak[0], weak[1], strong[0], strong[1], pinned[0], pinned[1], moved[2], moved[1]
        );
        Ok(())
    }
}

impl Profiler for Handles {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        println!(
            "SDK_INITIALIZED runtime={} object_handles={}",
            context.runtime_info().version,
            context.capabilities().object_handles
        );
        // Monitoring collections makes the runtime report every handle of the process.
        context.set_event_mask(
            EventMask::OBJECT_ALLOCATED | EventMask::ENABLE_OBJECT_ALLOCATED | EventMask::GC,
        )?;
        let shared = Arc::new(Shared::default());
        let watcher = thread::spawn({
            let shared = Arc::clone(&shared);
            move || watch(&shared)
        });
        Ok(Self {
            classes: RwLock::default(),
            shared,
            watcher: Mutex::new(Some(watcher)),
            notified: AtomicUsize::new(0),
            reentered: AtomicUsize::new(0),
        })
    }

    fn object_allocated(&self, context: &ObjectContext<'_>, event: ObjectAllocated) -> Result {
        let Some(marker) = self.marker(context, event.class_id) else {
            return Ok(());
        };
        match marker {
            Marker::Hold(kind) => {
                let held = Held {
                    handle: self.hold(context, kind)?,
                    name: context.class()?.name,
                    size: context.size()?,
                    address: event.object_id,
                };
                lock(&self.shared.held).push(held);
            }
            Marker::Watch => {
                let handle = self.hold(context, HandleKind::Weak)?;
                *lock(&self.shared.watched) = Some(handle);
            }
            Marker::Report => self.report(context)?,
            // The thread of the profiler destroys the handles: no callback waits for it.
            Marker::Release => self.shared.release.store(true, Ordering::Release),
        }
        Ok(())
    }

    unsafe fn raw_handle_created(&self, _: usize, _: usize) -> Result {
        self.notified.fetch_add(1, Ordering::Relaxed);
        if CREATING.get() {
            self.reentered.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn shutdown(&self) -> Result {
        // The runtime can no longer be called. The thread of the profiler finds that out
        // from its handle, and is gone before this callback returns.
        self.shared.stop.store(true, Ordering::Release);
        let watch = lock(&self.watcher)
            .take()
            .and_then(|watcher| watcher.join().ok())
            .unwrap_or_default();
        println!(
            "SDK_SHUTDOWN destroyed={} errors={} polls={} watched_alive={} after_shutdown={} \
             notified={} reentered={}",
            watch.destroyed,
            watch.errors,
            watch.polls,
            watch.alive,
            watch
                .stopped
                .map_or_else(|| "none".to_string(), |error| format!("{error:?}")),
            self.notified.load(Ordering::Relaxed),
            self.reentered.load(Ordering::Relaxed)
        );
        Ok(())
    }
}

export_profiler!(Handles, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
