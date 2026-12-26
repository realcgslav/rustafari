//! Gives the engine a number made of its own sources. What it left on disk is read again only by the same engine.

fn main() {
    println!("cargo::rerun-if-changed=src");
    let mut files: Vec<_> = std::fs::read_dir("src").expect("sources").flatten().map(|f| f.path()).filter(|p| p.is_file()).collect();
    files.sort();
    let bytes = files.iter().flat_map(|p| std::fs::read(p).expect("a source"));
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    println!("cargo::rustc-env=ENGINE={hash:016x}");
}
