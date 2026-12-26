//! Limits on the memory, time and nesting one load may use, set by the caller.
//!
//! A [`LoadBudget`] belongs to one load. The loader reports to its [`LoadWatch`] before it takes memory and as
//! it reads input. Once the watch refuses, every later request is refused too, and the load returns
//! [`Error::LoadStopped`]: a document is only ever returned complete.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::{Error, Object, ObjectId, Result, Stream};

/// Decides whether a load may go on. Every `Err` holds the caller's own reason, a number from 1 to 255.
pub trait LoadWatch: Send + Sync {
    /// `bytes` are about to be used, or have just been read.
    fn spend(&self, bytes: usize) -> std::result::Result<(), u8>;
    /// One more object is about to be kept.
    fn object(&self) -> std::result::Result<(), u8>;
    /// The objects in `content`, the decoded data of the object stream `stream`, are about to be parsed.
    fn object_stream(&self, stream: &Stream, content: &[u8]) -> std::result::Result<(), u8>;
    /// An object stream passes `LoadOptions::max_decompressed_size`. `Ok` leaves it out, as a load without a budget does.
    fn stream_too_large(&self) -> std::result::Result<(), u8>;
    /// The reason when looking up one object needs more than `max_depth` others, each inside the last.
    fn too_deep(&self) -> u8;
}

const SCAN: usize = 256 * 1024;

struct Shared {
    watch: Box<dyn LoadWatch>,
    step: usize,
    max_depth: usize,
    stopped: AtomicU8,
    owed: AtomicUsize,
    /// Held from the question whether there is room until the memory is taken.
    taking: Mutex<()>,
}

/// The limits of one load. Clones share the same state, so make a new one for each load.
#[derive(Clone)]
pub struct LoadBudget(Arc<Shared>);

impl std::fmt::Debug for LoadBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadBudget")
            .field("step", &self.0.step)
            .field("max_depth", &self.0.max_depth)
            .field("stopped", &self.stopped())
            .finish_non_exhaustive()
    }
}

impl LoadBudget {
    /// `step` is how many bytes may add up before the watch is asked again.
    pub fn new(watch: impl LoadWatch + 'static, step: usize, max_depth: usize) -> Self {
        Self(Arc::new(Shared {
            watch: Box::new(watch),
            step: step.max(1),
            max_depth,
            stopped: AtomicU8::new(0),
            owed: AtomicUsize::new(0),
            taking: Mutex::new(()),
        }))
    }

    /// The budget this thread works under, to pass on to threads that share its work.
    pub fn current() -> Option<Self> {
        current(None, |budget| Some(budget.clone()))
    }

    /// Runs `work` on this thread under this budget, so that checks made after the load count towards its limits.
    /// Look at [`LoadBudget::stopped`] afterwards.
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        let _scope = enter(Some(self));
        work()
    }

    /// For the caller's own work under [`LoadBudget::run`]: `bytes` are about to be used, or have just been read.
    /// `false` means it must stop. Without a budget the answer is always `true`.
    pub fn used(bytes: usize) -> bool {
        charge(bytes)
    }

    /// Why the load was stopped, if it was.
    pub fn stopped(&self) -> Option<u8> {
        match self.0.stopped.load(Ordering::Acquire) {
            0 => None,
            reason => Some(reason),
        }
    }

    fn stop(&self, reason: u8) {
        let _ = self
            .0
            .stopped
            .compare_exchange(0, reason.max(1), Ordering::AcqRel, Ordering::Acquire);
    }

    fn allow(&self, answer: impl FnOnce(&dyn LoadWatch) -> std::result::Result<(), u8>) -> bool {
        if self.stopped().is_some() {
            return false;
        }
        match answer(&*self.0.watch) {
            Ok(()) => true,
            Err(reason) => {
                self.stop(reason);
                false
            }
        }
    }

    fn settle(&self, owed: usize) {
        let total = self.0.owed.fetch_add(owed, Ordering::Relaxed).saturating_add(owed);
        if total >= self.0.step {
            self.0.owed.store(0, Ordering::Relaxed);
            self.allow(|watch| watch.spend(total));
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<LoadBudget>> = const { RefCell::new(None) };
    static STEP: Cell<usize> = const { Cell::new(usize::MAX) };
    static OWED: Cell<usize> = const { Cell::new(0) };
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Makes a budget the current one of this thread, and puts back the previous one when dropped.
pub(crate) struct Scope {
    previous: Option<LoadBudget>,
    step: usize,
    owed: usize,
    depth: usize,
}

pub(crate) fn enter(budget: Option<&LoadBudget>) -> Scope {
    let step = match budget {
        Some(budget) if budget.stopped().is_some() => 0,
        Some(budget) => budget.0.step,
        None => usize::MAX,
    };
    Scope {
        previous: CURRENT.with(|current| current.replace(budget.cloned())),
        step: STEP.replace(step),
        owed: OWED.replace(0),
        depth: DEPTH.replace(0),
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let owed = OWED.replace(self.owed);
        DEPTH.set(self.depth);
        let ended = CURRENT.with(|current| current.replace(self.previous.take()));
        if let Some(budget) = ended {
            budget.settle(owed);
        }
        let stopped = CURRENT.with(|current| current.borrow().as_ref().is_some_and(|budget| budget.stopped().is_some()));
        STEP.set(if stopped { 0 } else { self.step });
    }
}

fn current<T>(without: T, with: impl FnOnce(&LoadBudget) -> T) -> T {
    CURRENT.with(|current| match &*current.borrow() {
        Some(budget) => with(budget),
        None => without,
    })
}

fn noted(allowed: bool) -> bool {
    if !allowed {
        STEP.set(0);
    }
    allowed
}

/// Whether this thread is inside a load that has a budget.
pub(crate) fn active() -> bool {
    current(false, |_| true)
}

/// Counts `bytes` read or used. `false` means the load must stop.
#[inline]
pub(crate) fn charge(bytes: usize) -> bool {
    let owed = OWED.get().saturating_add(bytes);
    if owed < STEP.get() {
        OWED.set(owed);
        return true;
    }
    OWED.set(0);
    noted(current(true, |budget| budget.allow(|watch| watch.spend(owed))))
}

/// Counts input that was read but not kept. One long read counts as one step: it takes time, not memory.
pub(crate) fn scanned(bytes: usize) -> bool {
    charge(bytes.min(SCAN))
}

/// Runs `take`, which allocates up to `bytes`, if there is room for them. The threads of a load do this one after
/// another: each sees what the others have taken, once. `take` should only allocate; fill the memory afterwards.
pub(crate) fn with_room<T>(bytes: usize, take: impl FnOnce() -> T) -> Option<T> {
    if OWED.get().saturating_add(bytes) < STEP.get() {
        return charge(bytes).then(take);
    }
    let Some(budget) = current(None, |budget| Some(budget.clone())) else {
        return Some(take());
    };
    let owed = OWED.replace(0);
    let _taking = budget.0.taking.lock().unwrap_or_else(PoisonError::into_inner);
    noted(budget.allow(|watch| watch.spend(bytes.saturating_add(owed)))).then(take)
}

/// Makes room for `more` values.
pub(crate) fn reserve<T>(out: &mut Vec<T>, more: usize) -> bool {
    let needed = out.len().saturating_add(more);
    if needed <= out.capacity() {
        return true;
    }
    let capacity = needed.max(out.capacity().saturating_mul(2)).max(4);
    let extra = capacity - out.len();
    with_room(capacity.saturating_mul(size_of::<T>()), || out.reserve_exact(extra)).is_some()
}

pub(crate) fn push<T>(out: &mut Vec<T>, value: T) -> bool {
    let room = reserve(out, 1);
    if room {
        out.push(value);
    }
    room
}

pub(crate) fn extend(out: &mut Vec<u8>, bytes: &[u8]) -> bool {
    let room = reserve(out, bytes.len());
    if room {
        out.extend_from_slice(bytes);
    }
    room
}

pub(crate) fn copy(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = with_room(bytes.len(), || Vec::with_capacity(bytes.len()))?;
    out.extend_from_slice(bytes);
    Some(out)
}

/// About how much memory a value uses, with everything in it.
pub(crate) fn size(object: &Object) -> usize {
    let inside = match object {
        Object::String(bytes, _) | Object::Name(bytes) => bytes.len(),
        Object::Array(values) => values.iter().map(size).sum(),
        Object::Dictionary(dict) => dict.iter().map(|(key, value)| key.len() + 48 + size(value)).sum(),
        Object::Stream(stream) => {
            stream.content.len() + stream.dict.iter().map(|(key, value)| key.len() + 48 + size(value)).sum::<usize>()
        }
        _ => 0,
    };
    size_of::<Object>() + inside
}

pub(crate) fn duplicate(object: &Object) -> Option<Object> {
    with_room(if active() { size(object) } else { 0 }, || object.clone())
}

/// What keeping one more object costs besides its own contents: its place in the lists and maps of the load.
pub(crate) const PER_OBJECT: usize = 2 * size_of::<(ObjectId, Object)>();

/// Counts one object that is about to be kept.
pub(crate) fn object() -> bool {
    noted(current(true, |budget| budget.allow(|watch| watch.object())))
}

pub(crate) fn object_stream(stream: &Stream, content: &[u8]) -> bool {
    noted(current(true, |budget| {
        budget.allow(|watch| watch.object_stream(stream, content))
    }))
}

pub(crate) fn stream_too_large() {
    noted(current(true, |budget| budget.allow(|watch| watch.stream_too_large())));
}

/// One object being looked up from inside another.
pub(crate) struct Level;

pub(crate) fn level() -> Option<Level> {
    let depth = DEPTH.get();
    let allowed = noted(current(true, |budget| {
        budget.allow(|watch| {
            if depth < budget.0.max_depth {
                Ok(())
            } else {
                Err(watch.too_deep())
            }
        })
    }));
    allowed.then(|| {
        DEPTH.set(depth + 1);
        Level
    })
}

impl Drop for Level {
    fn drop(&mut self) {
        DEPTH.set(DEPTH.get().saturating_sub(1));
    }
}

/// The error for the current load after a refusal.
pub(crate) fn error() -> Error {
    Error::LoadStopped(current(None, LoadBudget::stopped).unwrap_or(u8::MAX))
}

pub(crate) fn ensure_scanned(bytes: usize) -> Result<()> {
    if scanned(bytes) { Ok(()) } else { Err(error()) }
}

pub(crate) fn ensure(bytes: usize) -> Result<()> {
    if charge(bytes) { Ok(()) } else { Err(error()) }
}
