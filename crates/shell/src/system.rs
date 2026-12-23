//! Rzeczy zależne od systemu operacyjnego.

/// Oddaje systemowi wolną pamięć, którą alokator trzyma na zapas.
pub fn trim_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: funkcja z glibc bez wymagań wstępnych, bezpieczna przy wielu wątkach.
        unsafe { malloc_trim(0) };
    }
}

/// Pamięć procesu (PSS) w kilobajtach.
pub fn memory() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    s.lines().find_map(|l| l.strip_prefix("Pss:"))?.trim().trim_end_matches(" kB").parse().ok()
}
