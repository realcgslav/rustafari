//! Lists the packets of a file, to compare with `ffprobe`: `packets FILE [SEEK]`.

use rf_media::demux::{Demux, open};

fn main() {
    let mut args = std::env::args().skip(1);
    let file = std::fs::read(args.next().expect("a file")).expect("readable");
    let mut s = &file[..];
    let mut d: Box<dyn Demux> = open(&mut s).expect("a known kind of file");
    eprintln!("{:?} {:?}", d.duration(), d.tracks().iter().map(|t| (t.codec, t.setup.len(), t.size, t.turn, t.rate, t.channels)).collect::<Vec<_>>());
    if let Some(to) = args.next().and_then(|a| a.parse::<f64>().ok()) {
        d.seek(&mut s, (to * 1e6) as i64).expect("a place");
    }
    while let Some(p) = d.next(&mut s).expect("a packet") {
        println!("{} {} {} {} {}", p.track, p.time, p.length, p.data.len(), if p.key { "K" } else { "_" });
    }
}
