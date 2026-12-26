//! Whole files through the closed process: what a page shows, what it says, where it leads, and what happens when it is damaged.

use rf_pdf::{Book, News, PROGRAM, Reader, Sheet, Target, Trouble, View};
use std::{
    fmt::Write,
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

/// The other side: this program started once more by the tests below.
#[test]
fn reader_process() {
    if std::env::var_os("RUSTAFARI_READER").is_some() {
        rf_pdf::serve::serve();
    }
}

struct Open {
    reader: Reader,
    book: Book,
    news: Receiver<()>,
}

fn open(data: &[u8]) -> Result<Open, Trouble> {
    PROGRAM.get_or_init(|| {
        // Only the child may see the variable, so another program sets it.
        let me = std::env::current_exe().unwrap().to_str().unwrap().to_string();
        ("/usr/bin/env".into(), ["RUSTAFARI_READER=1", &me, "--exact", "reader_process", "--nocapture"].map(String::from).to_vec())
    });
    let (reader, book) = Reader::open(data.into())?;
    let (tx, news) = channel();
    reader.start(move || _ = tx.send(()));
    Ok(Open { reader, book, news })
}

impl Open {
    fn next(&self) -> News {
        self.news.recv_timeout(Duration::from_secs(60)).unwrap();
        self.reader.news().pop().unwrap()
    }

    fn draw(&self, page: u32, w: u32, h: u32) -> Option<Vec<u32>> {
        self.reader.draw([View { page, full: (w, h), part: [0, 0, w, h] }]);
        match self.next() {
            News::Picture(_, p) => p.map(|p| p.data.clone()),
            _ => panic!("no picture"),
        }
    }

    fn read(&self, page: u32) -> Sheet {
        self.reader.read([page]);
        match self.next() {
            News::Sheet(n, s) if n == page => s,
            _ => panic!("no text"),
        }
    }
}

/// A file of these objects, the first of which is its root.
fn file(objects: &[&str]) -> Vec<u8> {
    let (mut out, mut table) = (String::from("%PDF-1.7\n"), String::new());
    for (i, o) in objects.iter().enumerate() {
        _ = writeln!(table, "{:010} 00000 n ", out.len());
        _ = writeln!(out, "{} 0 obj\n{o}\nendobj", i + 1);
    }
    let (at, n) = (out.len(), objects.len() + 1);
    _ = write!(out, "xref\n0 {n}\n0000000000 65535 f \n{table}trailer\n<</Size {n}/Root 1 0 R/Info<</Title(\\376\\377\\001\\101\\0003)>>>>\nstartxref\n{at}\n%%EOF\n");
    out.into_bytes()
}

fn stream(dict: &str, s: &str) -> String {
    format!("<<{dict}/Length {}>>stream\n{s}\nendstream", s.len())
}

/// Two pages of 200 by 100 points with text, a red box, links, and everything that a file may want and doesn't get.
fn sample() -> Vec<u8> {
    let page = stream("", "1 0 0 rg 0 0 100 50 re f 0 g BT /F 20 Tf 10 70 Td (Good  day) Tj 0 -20 Td (to you) Tj ET");
    let font = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding<</Differences[33/aogonek/lslash]>>>>";
    let link = |action: &str| format!("<</Subtype/Link/Rect[0 0 50 20]{action}>>");
    let links = [
        link("/A<</S/URI/URI(https://example.com/a?b=c)>>"),
        link("/Dest[4 0 R/XYZ 0 60 0]"),
        link("/A<</S/GoTo/D(there)>>"),
        link("/A<</S/URI/URI(javascript:alert\\(1\\))>>"),
        link("/A<</S/URI/URI(file:///etc/passwd)>>"),
        link("/A<</S/Launch/F(/bin/sh)>>"),
        link("/A<</S/JavaScript/JS(app.launchURL\\('https://example.com'\\))>>"),
        link("/A<</S/SubmitForm/F(https://example.com)>>"),
        link("/A<</S/GoToR/F(https://example.com/x.pdf)/D[0/Fit]>>"),
    ];
    let first = format!("<</Type/Page/Parent 2 0 R/Contents 5 0 R/Annots[{}]>>", links.concat());
    file(&[
        "<</Type/Catalog/Pages 2 0 R/OpenAction<</S/JavaScript/JS(while\\(1\\);)>>/Names<</Dests<</Kids[7 0 R]>>>>>>",
        "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 200 100]/Resources<</Font<</F 6 0 R>>>>>>",
        &first,
        "<</Type/Page/Parent 2 0 R/Contents 8 0 R>>",
        &page,
        font,
        "<</Limits[(a)(z)]/Names[(there)[4 0 R/FitH 100]]>>",
        &stream("", "BT /F 20 Tf 10 70 Td (!\") Tj ET"),
    ])
}

#[test]
fn a_page_with_its_text_and_links() {
    let f = open(&sample()).unwrap();
    assert_eq!((f.book.title.as_str(), &f.book.pages[..]), ("Ł3", &[(200.0, 100.0); 2][..]));
    let px = f.draw(0, 200, 100).unwrap();
    assert_eq!((px[99 * 200], px[99 * 200 + 99], px[99 * 200 + 100], px[20 * 200 + 190]), (0xFFFF_0000, 0xFFFF_0000, !0, !0));
    assert!(px[..45 * 200].iter().any(|c| c & 0xFF < 60), "letters");
    let s = f.read(0);
    let text: Vec<String> = s.lines.iter().map(|l| l.words.iter().map(|w| &*w.text).collect()).collect();
    assert_eq!(text, ["Good day", "to you"]);
    assert_eq!((s.lines[0].at, s.lines[0].size.round()), ((10.0, 30.0), 20.0));
    // Links to the web and inside the file. Nothing else a file asks for leaves the closed process.
    let to: Vec<String> = s.links.iter().map(|l| match &l.to { Target::Url(u) => u.clone(), Target::Page(p, y) => format!("{p} {y}") }).collect();
    assert_eq!(to, ["https://example.com/a?b=c", "1 40", "1 0"]);
    assert_eq!(s.links[0].place, [0.0, 80.0, 50.0, 20.0]);
    assert_eq!(f.read(1).lines[0].words[0].text, "ął");
}

#[test]
fn a_part_is_the_same_as_in_the_whole() {
    let f = open(&sample()).unwrap();
    let whole = f.draw(0, 400, 200).unwrap();
    f.reader.draw([View { page: 0, full: (400, 200), part: [30, 20, 150, 100] }]);
    let News::Picture(_, Some(p)) = f.next() else { panic!() };
    for (y, row) in p.data.chunks(150).enumerate() {
        assert_eq!(row, &whole[(y + 20) * 400 + 30..][..150], "row {y}");
    }
}

#[test]
fn a_dead_process_is_replaced() {
    let f = open(&sample()).unwrap();
    let before = f.draw(1, 200, 100).unwrap();
    let old = f.reader.process().unwrap();
    assert!(std::process::Command::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    // The question that finds it dead has no answer. The next one has.
    assert!(f.draw(0, 200, 100).is_none());
    assert_eq!(f.draw(1, 200, 100).unwrap(), before);
    assert_ne!(f.reader.process().unwrap(), old);
}

#[test]
fn what_cannot_be_opened() {
    let trouble = |d: &[u8]| open(d).err();
    assert_eq!(trouble(b""), Some(Trouble::Broken));
    assert_eq!(trouble(b"%PDF-1.7\nnothing"), Some(Trouble::Broken));
    assert_eq!(trouble(&[0xFF; 100_000]), Some(Trouble::Broken));
}

/// Files that call themselves, are absurdly large, or never end.
#[test]
fn traps() {
    let page = |contents: &str, more: &[&str]| {
        let c = stream("", contents);
        let mut all = vec!["<</Pages 2 0 R>>", "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 100 100]>>", "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</XObject<</X 5 0 R>>/Pattern<</X 5 0 R>>/Font<</X 5 0 R>>>>>>", &c];
        all.extend(more);
        file(&all)
    };
    let own = "/Resources<</XObject<</X 5 0 R>>/Pattern<</X 5 0 R>>/Font<</X 5 0 R>>>>";
    let form = stream(&format!("/Type/XObject/Subtype/Form/BBox[0 0 100 100]{own}"), "/X Do /X Do");
    let tiles = stream(&format!("/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 1 1]/XStep .001/YStep .001{own}"), "/Pattern cs /X scn 0 0 1 1 re f");
    let image = stream("/Type/XObject/Subtype/Image/Width 2000000000/Height 2000000000/BitsPerComponent 8/ColorSpace/DeviceRGB", "x");
    let letters = format!("<</Subtype/Type3/FontBBox[0 0 1 1]/FontMatrix[1 0 0 1 0 0]/FirstChar 97/LastChar 97/Widths[1]/Encoding<</Differences[97/a]>>/CharProcs<</a 6 0 R>>{own}>>");
    let files = [
        page("/X Do", &[&form]),
        page("/Pattern cs /X scn 0 0 100 100 re f", &[&tiles]),
        page("100 0 0 100 0 0 cm /X Do", &[&image]),
        page("BT /X 10 Tf (aaa) Tj ET", &[&letters, &stream("", "BT /X 1 Tf (aaa) Tj ET")]),
        page(&"q ".repeat(300_000), &[]),
        page(&"/A BMC ".repeat(100_000), &[]),
        page("1e38 0 0 1e38 1e38 1e38 cm 1e38 w 0 0 m 1e38 1e38 l S [1e-30] 0 d 0 0 m 1 1 l S", &[]),
        page("0 0 1e-30 1e-30 re f 1 0 0 0 0 0 cm 0 0 10 10 re f BT /X 1e38 Tf (a) Tj ET", &[]),
        file(&["<</Pages 2 0 R>>", "<</Type/Pages/Count 2000000000/Kids[2 0 R 2 0 R 3 0 R]>>", "<</Type/Page/MediaBox[0 0 1e30 1e30]>>"]),
        file(&["<</Pages 2 0 R>>", "<</Type/Pages/Kids[3 0 R]>>", "<</Type/Page/MediaBox[-1e9 5 5 -1e9]/Rotate 45/UserUnit -5>>"]),
    ];
    for (i, f) in files.iter().enumerate() {
        let Ok(f) = open(f) else { continue };
        assert!(f.book.pages.len() < 100 && f.book.pages.iter().all(|p| p.0 > 0.0 && p.1 > 0.0 && p.0.is_finite() && p.1.is_finite()), "file {i}: {:?}", f.book.pages);
        // Either the page or an honest refusal, but always an answer.
        _ = f.draw(0, 100, 100);
        _ = f.read(0);
    }
}

/// `SEED` and `COUNT` run other cases and more of them, `FILES` a directory of files to damage.
#[test]
fn damaged_files_always_get_an_answer() {
    let var = |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().unwrap());
    let mut files = vec![sample(), long()];
    if let Ok(dir) = std::env::var("FILES") {
        files = std::fs::read_dir(dir).unwrap().map(|f| std::fs::read(f.unwrap().path()).unwrap()).filter(|f| f.len() < 300_000).collect();
    }
    let (from, mut opened, mut painted, mut died) = (var("SEED", 1), 0, 0, 0);
    for seed in from..from + var("COUNT", 60) {
        let mut dice = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut below = |n: usize| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            (dice >> 11) as usize % n.max(1)
        };
        let mut data = files[below(files.len())].clone();
        for _ in 0..1 + below(8) {
            let at = below(data.len());
            match below(4) {
                0 => data[at] = below(256) as u8,
                // Numbers are what a reader trusts too easily.
                1 => {
                    let digits: Vec<usize> = data.iter().enumerate().filter(|(_, b)| b.is_ascii_digit()).map(|(i, _)| i).collect();
                    if !digits.is_empty() {
                        data[digits[below(digits.len())]] = b"0193-."[below(6)];
                    }
                }
                2 => data.truncate(at.max(1)),
                _ => {
                    let part: Vec<u8> = data[at..(at + below(200)).min(data.len())].to_vec();
                    let to = below(data.len());
                    data.splice(to..to, part);
                }
            }
        }
        // The same in parts. It opens or not, but it ends.
        _ = early(&data);
        let Ok(f) = open(&data) else { continue };
        opened += 1;
        let process = f.reader.process();
        painted += usize::from(f.draw(0, 120, 160).is_some());
        _ = f.read(0);
        if f.reader.process() != process {
            died += 1;
            eprintln!("seed {seed} ended the process");
        }
    }
    eprintln!("{opened} opened, {painted} painted, {died} processes ended");
    assert!(opened > 0 && painted > 0);
}

/// A file whose first page needs something from its end, with a long second page in between.
fn long() -> Vec<u8> {
    file(&[
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 200 100]/Resources<</XObject<</A 7 0 R>>>>>>",
        "<</Type/Page/Parent 2 0 R/Contents 5 0 R>>",
        "<</Type/Page/Parent 2 0 R/Contents 6 0 R/MediaBox[0 0 50 50]>>",
        &stream("", "/A Do"),
        &stream("", &format!("%{}\n0 0 50 50 re f", "-".repeat(400_000))),
        // `A` is also the key of what a link does, which the picture doesn't need.
        &stream("/Type/XObject/Subtype/Form/BBox[0 0 200 100]", "1 0 0 rg 0 0 100 100 re f"),
    ])
}

/// Opens a file from parts, and says how many bytes that took.
fn early(d: &[u8]) -> (Option<(Reader, Book)>, usize) {
    let mut taken = 0;
    let mut fetch = |parts: &[std::ops::Range<usize>]| {
        taken += parts.iter().map(|r| r.len()).sum::<usize>();
        Some(parts.iter().map(|r| d[r.clone()].to_vec()).collect())
    };
    let first = [0..1000.min(d.len()), d.len().saturating_sub(1500)..d.len()];
    (Reader::early(d.len(), &first, &mut fetch), taken)
}

#[test]
fn the_first_page_before_the_rest() {
    let d = long();
    let whole = open(&d).unwrap().draw(0, 200, 100).unwrap();
    assert_eq!(whole[0], 0xFFFF_0000);
    let (o, taken) = early(&d);
    let (reader, book) = o.unwrap();
    assert!(taken < 10_000, "{taken}");
    // The second one is smaller, but nobody knows that yet.
    assert_eq!(book.pages, [(200.0, 100.0); 2]);
    assert!(reader.data().is_none());
    let (tx, news) = channel();
    reader.start(move || _ = tx.send(()));
    let rest = reader.rest();
    let f = Open { reader, book, news };
    assert!(f.draw(0, 200, 100).unwrap() == whole);
    rest.come(Some(d.clone().into()));
    let News::Whole(Ok(book)) = f.next() else { panic!() };
    assert_eq!(book.pages, [(200.0, 100.0), (50.0, 50.0)]);
    assert_eq!(f.draw(1, 50, 50).unwrap()[0], 0xFF00_0000);
    assert_eq!(f.reader.data().unwrap()[..], d[..]);
    // A rest that never comes takes nothing away.
    let (reader, book) = early(&d).0.unwrap();
    let (tx, news) = channel();
    reader.start(move || _ = tx.send(()));
    reader.rest().come(None);
    let f = Open { reader, book, news };
    assert!(matches!(f.next(), News::Whole(Err(_))));
}

#[test]
fn text_as_it_was_written() {
    let part = |n: u32, y: u32, what: &str| format!("/P<</MCID {n}>>BDC BT /F 10 Tf 10 {y} Td {what} ET EMC\n");
    // Painted from the bottom up. The words from the right stand for shapes that say nothing, and for the same in the order on paper.
    let text = part(0, 20, "/Span<</ActualText<FEFF05D005D105D2>>>BDC (xyz) Tj EMC") + &part(1, 40, "(second) Tj") + &part(2, 80, "(first) Tj");
    let d = file(&[
        "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 6 0 R>>",
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 200 100]/Resources<</Font<</F 5 0 R>>>>>>",
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/StructParents 0>>",
        &stream("", &text),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
        "<</Type/StructTreeRoot/K 7 0 R/ParentTree<</Nums[0[9 0 R 8 0 R 8 0 R]]>>>>",
        "<</S/Document/P 6 0 R/K[8 0 R 9 0 R]>>",
        "<</S/P/P 7 0 R/K[2 1]>>",
        "<</S/P/P 7 0 R/K 0>>",
    ]);
    let s = open(&d).unwrap().read(0);
    let lines: Vec<String> = s.lines.iter().map(|l| l.words.iter().map(|w| &*w.text).collect()).collect();
    assert_eq!(lines, ["first", "second", "אבג"]);
    assert_eq!(s.lines.iter().map(|l| l.rtl).collect::<Vec<_>>(), [false, false, true]);
}
