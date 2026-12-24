//! Rzeczy zależne od systemu operacyjnego.

use std::{
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
};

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

/// Katalogi, z których korzysta przeglądarka. Bez katalogu danych niczego nie zapisuje, a bez katalogu pobrań nie pobiera plików.
#[derive(Clone, Default, Debug)]
pub struct Dirs {
    pub data: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    /// Od niego zaczyna się wybór pliku do wysłania.
    pub home: PathBuf,
}

/// Niepusta zmienna środowiskowa ze ścieżką bezwzględną. Inne według specyfikacji XDG trzeba pominąć.
fn path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

impl Dirs {
    /// Tylko katalogi wskazane przez `RUSTAFARI_DANE` i `RUSTAFARI_POBRANE`, żeby testy nie ruszały danych użytkownika.
    pub fn given() -> Dirs {
        Dirs { data: path("RUSTAFARI_DANE"), downloads: path("RUSTAFARI_POBRANE"), home: home() }
    }

    /// Katalogi użytkownika.
    pub fn own() -> Dirs {
        let given = Dirs::given();
        Dirs { data: given.data.or_else(data), downloads: given.downloads.or_else(downloads), home: given.home }
    }
}

#[cfg(not(windows))]
fn home() -> PathBuf {
    path("HOME").unwrap_or_else(|| "/".into())
}

#[cfg(windows)]
fn home() -> PathBuf {
    path("USERPROFILE").unwrap_or_else(|| "C:\\".into())
}

#[cfg(not(windows))]
fn data() -> Option<PathBuf> {
    path("XDG_DATA_HOME").or_else(|| Some(path("HOME")?.join(".local/share"))).map(|d| d.join("rustafari"))
}

#[cfg(windows)]
fn data() -> Option<PathBuf> {
    path("LOCALAPPDATA").map(|d| d.join("Rustafari"))
}

fn downloads() -> Option<PathBuf> {
    #[cfg(not(windows))]
    {
        let home = path("HOME")?;
        let text = std::fs::read_to_string(path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("user-dirs.dirs")).unwrap_or_default();
        // Wiersz wygląda tak: XDG_DOWNLOAD_DIR="$HOME/Pobrane"
        let own = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR=")).map(|v| v.trim_matches('"'));
        let own = own.map(|v| v.strip_prefix("$HOME").map_or_else(|| PathBuf::from(v), |rest| home.join(rest.trim_start_matches('/'))));
        own.filter(|p| p.is_absolute()).or_else(|| Some(home.join("Downloads")))
    }
    #[cfg(windows)]
    Some(home().join("Downloads"))
}

/// O ile sekund czas miejscowy wyprzedza uniwersalny w chwili `at`.
pub fn time_offset(at: i64) -> i64 {
    #[cfg(target_os = "linux")]
    {
        /// Początek `struct tm`, taki sam w glibc i musl, z zapasem na resztę.
        #[repr(C)]
        struct Tm {
            fields: [i32; 9],
            offset: std::ffi::c_long,
            rest: [usize; 4],
        }
        unsafe extern "C" {
            fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
        }
        let mut out = Tm { fields: [0; 9], offset: 0, rest: [0; 4] };
        // SAFETY: `time_t` ma 64 bity na systemach 64-bitowych, a wynik trafia do bufora większego niż `struct tm`.
        if cfg!(target_pointer_width = "64") && !unsafe { localtime_r(&at, &mut out) }.is_null() {
            return out.offset as i64;
        }
    }
    let _ = at;
    0
}

/// Tworzy katalog, do którego ma dostęp tylko właściciel.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// Opcje otwarcia pliku, który po utworzeniu czyta tylko właściciel.
pub fn private_file() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o
}
