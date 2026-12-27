//! Memory that is not needed any more goes back to the system, as it does with the Go server.
//!
//! glibc would keep it for this process, even that of a whole cache. Other allocators need no help.

use tokio::runtime::Handle;

/// Has to be called at the start, before there are other threads.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn configure() {
    // By default threads have pools of their own, and up to 64 MB at the end of each stay with it.
    // GStreamer starts many threads. The common pool can be returned as a whole, and is as fast.
    // SAFETY: only sets a number
    unsafe { libc::mallopt(libc::M_ARENA_MAX, 1) };
}

/// Returns free memory to the system a moment later, when connections have ended as well.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn give_back(runtime: &Handle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    static IS_PLANNED: AtomicBool = AtomicBool::new(false);
    /// It is no longer planned once this is dropped, also if the runtime ends before.
    struct Plan;
    impl Drop for Plan {
        fn drop(&mut self) {
            IS_PLANNED.store(false, Ordering::Release);
        }
    }

    if IS_PLANNED.swap(true, Ordering::AcqRel) {
        return;
    }
    let plan = Plan;
    runtime.spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        tokio::task::spawn_blocking(move || {
            drop(plan);
            // SAFETY: it may be called at any time and from any thread
            unsafe { libc::malloc_trim(0) };
        });
    });
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn configure() {}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn give_back(_: &Handle) {}
