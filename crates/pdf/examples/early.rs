//! How much of each file has to come before its first page can be painted, and in how many rounds.
use rf_pdf::early::{Early, join};

fn main() {
    std::thread::Builder::new().stack_size(64 << 20).spawn(run).unwrap().join().unwrap()
}

fn run() {
    let k = 1 << 10;
    for f in std::env::args().skip(1) {
        let d = std::fs::read(&f).unwrap();
        let n = d.len();
        let mut all = Early::new(n);
        all.put(0, &d);
        let full = all.open().map(|p| p.1);
        let mut early = Early::new(n);
        let mut parts = join(vec![0..n.min(128 * k), n.saturating_sub(32 * k)..n], 0);
        parts.iter().for_each(|p| early.put(p.start, &d[p.clone()]));
        let (mut rounds, mut asked) = (0, 1);
        let last = loop {
            match early.open().map(|p| p.1) {
                Err(m) if !m.is_empty() && rounds < 20 => {
                    let m = join(m, 32 * k);
                    (rounds, asked) = (rounds + 1, asked + m.len());
                    m.iter().for_each(|p| early.put(p.start, &d[p.start..p.end.min(n)]));
                    parts = join([parts, m].concat(), 0);
                }
                r => break r,
            }
        };
        // With a folder in OUT, the file as it was when its first page was ready, holes and all.
        if let (Ok(_), Ok(out)) = (&last, std::env::var("OUT")) {
            let b = early.open().unwrap().0;
            std::fs::write(format!("{out}/{}", f.rsplit('/').next().unwrap()), b.data()).unwrap();
        }
        let have: usize = parts.iter().map(|r| r.len()).sum();
        println!("{}\t{}k\tpages {:?}\t{} rounds {rounds} asked {asked} have {}%", f.rsplit('/').next().unwrap(), n / k, full.as_ref().ok(), if last.is_ok() { "yes" } else { "NO" }, have * 100 / n);
    }
}
