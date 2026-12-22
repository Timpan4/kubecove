//! Allocator settings of the desktop client. The speed harness applies them too.

/// Keeps glibc from holding on to memory the client has freed. Allocating threads get their own
/// arenas, up to eight per core, and freed per-frame buffers stay resident in each.
///
/// Threads wait for each other when they share too few arenas. At 10,000 Pods the ownership map
/// loaded in 77 ms with two arenas and one thread building it, and in 33 ms with eight and Rayon.
///
/// Mapping large buffers on their own cut heap and anonymous memory after a 10,000-event watch
/// burst from 330 MiB to 260 MiB.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn tune() {
    /// `M_ARENA_MAX` in glibc's `malloc.h`.
    const M_ARENA_MAX: std::ffi::c_int = -8;
    const MAX_ARENAS: std::ffi::c_int = 8;

    unsafe extern "C" {
        fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    }
    // SAFETY: mallopt only sets allocator tunables, and it runs before any other thread starts.
    unsafe {
        mallopt(M_ARENA_MAX, MAX_ARENAS);
    }
    kubecove_lib::commands::map_large_allocations();
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn tune() {}
