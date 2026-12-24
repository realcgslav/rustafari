//! Rzeczy zależne od systemu operacyjnego.

/// Ogranicza alokator do dwóch obszarów pamięci. Domyślnie każdy wątek dostaje własny,
/// a dziury w nich zostają po zamknięciu strony. Trzeba wywołać przed startem wątków.
pub fn limit_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        const M_ARENA_MAX: i32 = -8;
        // SAFETY: funkcja z glibc, wywołana zanim powstaną inne wątki.
        unsafe { mallopt(M_ARENA_MAX, 2) };
    }
}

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

/// Czy użytkownik wyłączył w systemie animacje. Zmienna `RUSTAFARI_BEZ_RUCHU` ma pierwszeństwo.
pub fn calm() -> bool {
    if let Ok(v) = std::env::var("RUSTAFARI_BEZ_RUCHU") {
        return v != "0";
    }
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME").map(|h| format!("{h}/.config"));
        let dir = std::env::var("XDG_CONFIG_HOME").or(home).unwrap_or_default();
        let has = |file: &str, off: &[&str]| std::fs::read_to_string(format!("{dir}/{file}")).is_ok_and(|s| s.lines().any(|l| off.contains(&&*l.replace(' ', ""))));
        let gtk = ["gtk-enable-animations=0", "gtk-enable-animations=false"];
        return has("kdeglobals", &["AnimationDurationFactor=0"]) || ["gtk-4.0", "gtk-3.0"].iter().any(|v| has(&format!("{v}/settings.ini"), &gtk));
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Pamięć procesu (PSS) w kilobajtach.
pub fn memory() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    s.lines().find_map(|l| l.strip_prefix("Pss:"))?.trim().trim_end_matches(" kB").parse().ok()
}

/// Czas procesora zużyty przez cały program, w sekundach.
pub fn cpu() -> Option<f32> {
    let tasks = std::fs::read_dir("/proc/self/task").ok()?;
    let spent = |t: std::fs::DirEntry| std::fs::read_to_string(t.path().join("schedstat")).ok()?.split(' ').next()?.parse::<u64>().ok();
    Some(tasks.flatten().filter_map(spent).sum::<u64>() as f32 / 1e9)
}
