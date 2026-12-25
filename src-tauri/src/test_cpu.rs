//! Test only: the processor time a piece of work takes, for budgets that guard against slow algorithms. A
//! wall clock also counts the time spent waiting for a processor or the disk, so those budgets failed on a
//! loaded machine. It is not for work that sleeps, waits or runs in another process: none of that is counted.
use std::time::Duration;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};

/// Kernel plus user time of the calling thread. Windows counts it in steps of about 16 ms.
fn thread_time() -> Duration {
    let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) }.unwrap();
    let ticks = |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

/// Runs `work` on a pool of one thread and returns that thread's processor time for it. The parallel parts of
/// the work (lopdf parses and decodes on rayon) run on the same thread, so they are counted and no other
/// test's work is.
pub(crate) fn cpu_timed<R: Send>(work: impl FnOnce() -> R + Send) -> (R, Duration) {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    pool.install(|| {
        let started = thread_time();
        let result = work();
        (result, thread_time() - started)
    })
}

#[test]
fn cpu_timed_counts_work_and_parallel_parts_on_one_thread_but_not_waiting() {
    use rayon::prelude::*;
    let (threads, _) = cpu_timed(|| {
        let here = std::thread::current().id();
        (0..256).into_par_iter().map(|_| std::thread::current().id() == here).collect::<Vec<_>>()
    });
    assert!(threads.iter().all(|&same| same), "parallel work left the timed thread");
    let (_, waiting) = cpu_timed(|| std::thread::sleep(Duration::from_millis(500)));
    assert!(waiting < Duration::from_millis(250), "sleeping was counted: {waiting:?}");
    let (_, working) = cpu_timed(|| {
        let start = thread_time();
        while thread_time() - start < Duration::from_millis(50) {
            std::hint::spin_loop();
        }
    });
    assert!(working >= Duration::from_millis(50), "{working:?}");
}
