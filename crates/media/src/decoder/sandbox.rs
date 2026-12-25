//! The walls around the decoder: after [`close_in`] the process can compute, use its two open files, get memory and start
//! threads, and nothing else. It can't open a file, reach the network, start a program or make memory executable.
//! The lists are for Linux on x86-64 and ARM64. Elsewhere [`close_in`] fails, and films don't play.

use std::{
    ffi::{c_int, c_long, c_ulong, c_void},
    fs::File,
    io,
    os::fd::AsRawFd,
    ptr::null_mut,
};

unsafe extern "C" {
    fn mmap(at: *mut c_void, len: usize, access: c_int, flags: c_int, file: c_int, from: i64) -> *mut c_void;
    fn munmap(at: *mut c_void, len: usize) -> c_int;
    fn prctl(what: c_int, a: c_ulong, b: c_ulong, c: c_ulong, d: c_ulong) -> c_int;
    fn syscall(number: c_long, ...) -> c_long;
    fn close(file: c_int) -> c_int;
    fn setrlimit(what: c_int, limit: *const [u64; 2]) -> c_int;
}

/// A part of the file with the pictures. The decoder writes to it, and the browser only copies from it.
pub struct Mapped {
    at: *mut u8,
    len: usize,
}

// SAFETY: it is plain memory with a single owner.
unsafe impl Send for Mapped {}
// SAFETY: through a shared reference it can only be copied from.
unsafe impl Sync for Mapped {}

impl Mapped {
    /// `write` is for the process that makes the pictures.
    pub fn new(file: &File, from: u64, len: usize, write: bool) -> io::Result<Mapped> {
        // SAFETY: a new mapping doesn't touch existing memory. 1 is reading, 2 is writing, and the other 1 is sharing.
        let at = unsafe { mmap(null_mut(), len, if write { 3 } else { 1 }, 1, file.as_raw_fd(), from as i64) };
        if at as isize == -1 { Err(io::Error::last_os_error()) } else { Ok(Mapped { at: at.cast(), len }) }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the mapping lives as long as `self`. The browser reads it only with copies, and only after it is told that
        // the picture is ready.
        unsafe { std::slice::from_raw_parts_mut(self.at, self.len) }
    }

    /// Copies pixels, the first of them number `at`. The other process may be hostile and write at the same time, so nothing here
    /// makes a slice of this memory: at worst the copy has wrong colours. It can't make the file shorter, see the test below.
    pub fn read(&self, at: usize, out: &mut [u32]) {
        assert!((at + out.len()) * 4 <= self.len);
        // SAFETY: both places are long enough, `out` is ours alone, and any bytes make a number.
        unsafe { std::ptr::copy_nonoverlapping(self.at.add(at * 4), out.as_mut_ptr().cast::<u8>(), out.len() * 4) };
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: this is exactly what `mmap` returned.
        unsafe { munmap(self.at.cast(), self.len) };
    }
}

/// One instruction of the filter for system calls.
#[repr(C)]
#[derive(Clone, Copy)]
struct Step {
    code: u16,
    yes: u8,
    no: u8,
    value: u32,
}

#[repr(C)]
struct Program {
    len: u16,
    steps: *const Step,
}

#[cfg(target_arch = "x86_64")]
mod calls {
    pub const ARCH: u32 = 0xC000_003E;
    pub const SECCOMP: i64 = 317;
    pub const MMAP: u32 = 9;
    pub const MPROTECT: u32 = 10;
    pub const CLONE: u32 = 56;
    pub const PRCTL: u32 = 157;
    /// read write close poll fstat lseek munmap brk rt_sigaction rt_sigprocmask rt_sigreturn pread pwrite readv writev sched_yield
    /// mremap madvise nanosleep getpid sendto recvfrom sendmsg recvmsg shutdown exit gettimeofday sigaltstack gettid
    /// futex sched_getaffinity clock_gettime clock_nanosleep exit_group set_robust_list getrandom membarrier rseq
    pub const FREE: &[u32] = &[0, 1, 3, 7, 5, 8, 11, 12, 13, 14, 15, 17, 18, 19, 20, 24, 25, 28, 35, 39, 44, 45, 46, 47, 48, 60, 96, 131, 186, 202, 204, 228, 230, 231, 273, 318, 324, 334];
}

#[cfg(target_arch = "aarch64")]
mod calls {
    pub const ARCH: u32 = 0xC000_00B7;
    pub const SECCOMP: i64 = 277;
    pub const MMAP: u32 = 222;
    pub const MPROTECT: u32 = 226;
    pub const CLONE: u32 = 220;
    pub const PRCTL: u32 = 167;
    /// The same calls as on x86-64.
    pub const FREE: &[u32] = &[63, 64, 57, 73, 80, 62, 215, 214, 134, 135, 139, 67, 68, 65, 66, 124, 216, 233, 101, 172, 206, 207, 211, 212, 210, 93, 169, 132, 178, 98, 123, 113, 115, 94, 99, 278, 283, 293];
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn filter() -> Vec<Step> {
    // Where the number of the call, the architecture and the arguments are.
    const NUMBER: u32 = 0;
    const ARCH: u32 = 4;
    let argument = |i: u32| 16 + 8 * i;
    let load = |value| Step { code: 0x20, yes: 0, no: 0, value };
    let equal = |value, yes, no| Step { code: 0x15, yes, no, value };
    let bits = |value, yes, no| Step { code: 0x45, yes, no, value };
    let end = |value| Step { code: 0x06, yes: 0, no: 0, value };
    let (allow, refuse, kill) = (end(0x7FFF_0000), end(0x0005_0000 | 1), end(0x8000_0000));
    // "There is no such call" makes the C library use the older `clone`, whose flags can be checked.
    let missing = end(0x0005_0000 | 38);
    const CLONE3: u32 = 435;
    let mut out = vec![load(ARCH), equal(calls::ARCH, 1, 0), kill, load(NUMBER)];
    for &c in calls::FREE {
        out.extend([equal(c, 0, 1), allow]);
    }
    out.extend([equal(CLONE3, 0, 1), missing]);
    // Memory, but not executable.
    for c in [calls::MMAP, calls::MPROTECT] {
        out.extend([equal(c, 0, 4), load(argument(2)), bits(4, 0, 1), refuse, allow]);
    }
    // Threads, but not processes.
    out.extend([equal(calls::CLONE, 0, 4), load(argument(0)), bits(0x1_0000, 1, 0), refuse, allow]);
    // The name of a thread.
    out.extend([equal(calls::PRCTL, 0, 4), load(argument(0)), equal(15, 1, 0), refuse, allow]);
    out.push(refuse);
    out
}

/// Closes every file but the first three. The browser's libraries open some without asking for them to be closed in new
/// programs, and nothing in here has any business with them. Returns whether it worked.
pub fn drop_files() -> bool {
    let Ok(list) = std::fs::read_dir("/proc/self/fd") else { return false };
    let list: Vec<c_int> = list.flatten().filter_map(|f| f.file_name().to_str()?.parse().ok()).filter(|f| *f > 2).collect();
    // SAFETY: nothing in this process has opened a file yet. The list itself is closed already, so that call fails and does nothing.
    list.into_iter().for_each(|f| _ = unsafe { close(f) });
    true
}

/// Closes the process in. Returns whether the walls stand.
pub fn close_in(room: u64) -> bool {
    // SAFETY: these calls take numbers, or pointers to structures that live through the call.
    unsafe {
        const DATA: c_int = 2;
        const CORE: c_int = 4;
        const FILE: c_int = 1;
        // Two gigabytes are enough for any film a browser plays. No image of the memory is left after a crash.
        for (what, most) in [(DATA, 2 << 30), (CORE, 0), (FILE, room)] {
            setrlimit(what, &[most, most]);
        }
        // It can't get rights it doesn't have. There is no "die with the parent" here: that signal comes when the *thread* that
        // started us ends. The socket closes with the browser, and that ends us.
        if prctl(38, 1, 0, 0, 0) != 0 {
            return false;
        }
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let steps = filter();
            let program = Program { len: steps.len() as u16, steps: steps.as_ptr() };
            // 1 sets a filter, and the next 1 is for all threads.
            syscall(calls::SECCOMP as c_long, 1 as c_ulong, 1 as c_ulong, &program as *const Program) == 0
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        false
    }
}

#[cfg(all(test, any(target_arch = "x86_64", target_arch = "aarch64")))]
mod tests {
    use super::*;
    use std::process::Command;

    const INSIDE: &str = "RUSTAFARI_INSIDE";

    /// The walls can't be taken down again, so they are tried in a process of their own.
    #[test]
    fn nothing_outside_can_be_touched() {
        if std::env::var_os(INSIDE).is_none() {
            let me = std::env::current_exe().unwrap();
            let out = Command::new(me).args(["--exact", "decoder::sandbox::tests::nothing_outside_can_be_touched", "--nocapture"]).env(INSIDE, "1").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        let shared = crate::decoder::memory().unwrap();
        shared.set_len(4096).unwrap();
        assert!(close_in(1 << 30));
        assert!(File::open("/etc/passwd").is_err());
        assert!(File::create("/tmp/rustafari-escape").is_err());
        assert!(std::net::TcpStream::connect(("127.0.0.1", 1)).is_err_and(|e| e.raw_os_error() == Some(1)));
        assert!(std::os::unix::net::UnixStream::pair().is_err());
        assert!(Command::new("/bin/true").spawn().is_err());
        // The browser reads the shared file through its memory, and a shorter file would end it.
        assert!(shared.set_len(1).is_err());
        // SAFETY: asks for memory with a wish that has to be refused.
        assert_eq!(unsafe { mmap(null_mut(), 4096, 7, 0x22, -1, 0) } as isize, -1);
        // Work goes on.
        assert_eq!(std::thread::spawn(|| vec![1u8; 5 << 20].len()).join().unwrap(), 5 << 20);
    }
}
