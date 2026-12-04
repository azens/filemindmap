use std::sync::{Mutex, MutexGuard};

// Concurrent headless rendering can crash Windows WARP (egui issue #8918).
// Hold this guard for the whole test, including renderer creation and drop.
static UI_RENDER_LOCK: Mutex<()> = Mutex::new(());

pub(super) fn rendering_guard() -> MutexGuard<'static, ()> {
    // Only scheduling is protected; an assertion failure cannot invalidate ().
    UI_RENDER_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
