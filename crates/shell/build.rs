fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let is = |name, value| std::env::var(name).is_ok_and(|v| v == value);
    // The places to fill in at start as a map of bits instead of a table: 1.4 MB less to read before the first frame. glibc 2.36.
    if is("CARGO_CFG_TARGET_OS", "linux") && is("CARGO_CFG_TARGET_ENV", "gnu") {
        println!("cargo::rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    }
    // Linux gives the main thread 8 MB and Windows 1 MB, which is too little for the layout of the deepest page (`DEEPEST` in the layout).
    if is("CARGO_CFG_TARGET_OS", "windows") {
        let arg = if is("CARGO_CFG_TARGET_ENV", "msvc") { "/STACK:8388608" } else { "-Wl,--stack,8388608" };
        println!("cargo::rustc-link-arg-bins={arg}");
    }
}
