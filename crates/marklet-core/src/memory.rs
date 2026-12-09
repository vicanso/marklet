use std::sync::OnceLock;

static ALLOCATOR_RECLAIM_HOOK: OnceLock<fn()> = OnceLock::new();

/// Registers the process-wide Rust allocator collection hook (for example `mi_collect(true)`).
pub fn register_allocator_reclaim_hook(hook: fn()) {
    let _ = ALLOCATOR_RECLAIM_HOOK.set(hook);
}

/// Prompts both the registered Rust global allocator and the platform C allocator
/// (macOS `malloc_zone_pressure_relief` / glibc `malloc_trim`) to return freed dirty pages to the OS.
pub fn reclaim_process_memory() {
    if let Some(hook) = ALLOCATOR_RECLAIM_HOOK.get() {
        hook();
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        unsafe {
            let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        unsafe {
            let _ = malloc_trim(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::reclaim_process_memory;

    #[test]
    fn reclaim_process_memory_runs_safely() {
        let mut buf: Vec<u8> = vec![42; 64 * 1024];
        buf.clear();
        drop(buf);
        reclaim_process_memory();
    }
}
