//! Things that depend on the operating system.

use std::{
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
};

/// Limits the allocator to two arenas. By default every thread gets its own,
/// and their holes stay after a page is closed. It has to be called before any thread starts.
pub fn limit_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        const M_ARENA_MAX: i32 = -8;
        // SAFETY: a glibc function, called before there are any other threads.
        unsafe { mallopt(M_ARENA_MAX, 2) };
    }
}

/// Returns to the system the free memory that the allocator keeps in reserve.
pub fn trim_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: a glibc function without preconditions, safe with many threads.
        unsafe { malloc_trim(0) };
    }
}

/// Where programs keep the user's settings.
#[cfg(target_os = "linux")]
fn config() -> PathBuf {
    path("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config"))
}

/// Whether the user turned animations off in the system. `RUSTAFARI_REDUCED_MOTION` wins over the system.
pub fn calm() -> bool {
    if let Ok(v) = std::env::var("RUSTAFARI_REDUCED_MOTION") {
        return v != "0";
    }
    #[cfg(target_os = "linux")]
    {
        let dir = config();
        let has = |file: &str, off: &[&str]| std::fs::read_to_string(dir.join(file)).is_ok_and(|s| s.lines().any(|l| off.contains(&&*l.replace(' ', ""))));
        let gtk = ["gtk-enable-animations=0", "gtk-enable-animations=false"];
        return has("kdeglobals", &["AnimationDurationFactor=0"]) || ["gtk-4.0", "gtk-3.0"].iter().any(|v| has(&format!("{v}/settings.ini"), &gtk));
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Memory of the process (PSS) in kilobytes.
pub fn memory() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    s.lines().find_map(|l| l.strip_prefix("Pss:"))?.trim().trim_end_matches(" kB").parse().ok()
}

/// Processor time used by the whole program, also by threads that have ended, in seconds. The system counts it in hundredths.
pub fn cpu() -> Option<f32> {
    let s = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The name of the program, in brackets, may contain anything.
    let ticks: Vec<u64> = s.rsplit_once(')')?.1.split_whitespace().skip(11).take(2).filter_map(|v| v.parse().ok()).collect();
    Some(ticks.iter().sum::<u64>() as f32 / 100.0)
}

/// Folders the browser uses. Without a data folder it saves nothing, and without a download folder it downloads nothing.
#[derive(Clone, Default, Debug)]
pub struct Dirs {
    pub data: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    /// Choosing a file to send starts here.
    pub home: PathBuf,
}

/// A non-empty environment variable with an absolute path. The XDG specification says to ignore others.
fn path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

impl Dirs {
    /// Only the folders given by `RUSTAFARI_DATA` and `RUSTAFARI_DOWNLOADS`, so that tests never touch the user's data.
    pub fn given() -> Dirs {
        Dirs { data: path("RUSTAFARI_DATA"), downloads: path("RUSTAFARI_DOWNLOADS"), home: home() }
    }

    /// The user's folders.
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
        // The line looks like this: XDG_DOWNLOAD_DIR="$HOME/Downloads"
        let own = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR=")).map(|v| v.trim_matches('"'));
        let own = own.map(|v| v.strip_prefix("$HOME").map_or_else(|| PathBuf::from(v), |rest| home.join(rest.trim_start_matches('/'))));
        own.filter(|p| p.is_absolute()).or_else(|| Some(home.join("Downloads")))
    }
    #[cfg(windows)]
    Some(home().join("Downloads"))
}

/// By how many seconds local time is ahead of universal time at `at`.
pub fn time_offset(at: i64) -> i64 {
    #[cfg(target_os = "linux")]
    {
        /// The start of `struct tm`, the same in glibc and musl, with room for the rest.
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
        // SAFETY: `time_t` is 64-bit on 64-bit systems, and the result goes into a buffer larger than `struct tm`.
        if cfg!(target_pointer_width = "64") && !unsafe { localtime_r(&at, &mut out) }.is_null() {
            return out.offset as i64;
        }
    }
    let _ = at;
    0
}

/// Creates a folder only its owner can use.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// Options for opening a file that only its owner can read once created.
pub fn private_file() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o
}

/// Whether the user's system is set to dark colours. `RUSTAFARI_DARK` wins over the system.
pub fn dark() -> bool {
    if let Ok(v) = std::env::var("RUSTAFARI_DARK") {
        return v != "0";
    }
    #[cfg(target_os = "linux")]
    {
        let dir = config();
        // GNOME keeps settings in a binary file that holds only values different from the defaults, and rewrites it whole.
        // The portal would give the same answer for the price of a D-Bus library.
        let has = |file: &str, text: &[u8]| std::fs::read(dir.join(file)).is_ok_and(|b| b.windows(text.len()).any(|w| w == text));
        return has("dconf/user", b"prefer-dark") || has("gtk-4.0/settings.ini", b"gtk-application-prefer-dark-theme=1") || has("gtk-4.0/settings.ini", b"gtk-application-prefer-dark-theme=true") || has("kdeglobals", b"ColorScheme=BreezeDark");
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Whether the user's windows have buttons for minimizing and maximizing. GNOME has none unless the user asked for them.
pub fn window_buttons() -> bool {
    #[cfg(target_os = "linux")]
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("GNOME")) {
        let text = b"minimize,";
        return std::fs::read(config().join("dconf/user")).is_ok_and(|b| b.windows(text.len()).any(|w| w == text));
    }
    true
}

/// Runs a program without waiting for it, and says whether it did what it was asked.
fn started(program: &str, args: &[&std::ffi::OsStr]) -> bool {
    use std::process::{Command, Stdio};
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Opens a file in the program the user has for it.
pub fn launch(path: PathBuf) {
    std::thread::spawn(move || started(if cfg!(windows) { "explorer" } else { "xdg-open" }, &[path.as_ref()]));
}

/// Shows a file in its folder, pointed at if the file manager can do that.
pub fn reveal(path: PathBuf) {
    std::thread::spawn(move || {
        let mut item = std::ffi::OsString::new();
        if cfg!(windows) {
            item.push("/select,");
            item.push(&path);
            started("explorer", &[&item]);
            return;
        }
        // A comma would divide the list, and other signs would end the address.
        item.push("array:string:file://");
        item.push(path.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>());
        let args = ["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"].map(std::ffi::OsStr::new);
        if !started("dbus-send", &[&args[..], &[&item, std::ffi::OsStr::new("string:")]].concat())
            && let Some(dir) = path.parent()
        {
            started("xdg-open", &[dir.as_ref()]);
        }
    });
}
