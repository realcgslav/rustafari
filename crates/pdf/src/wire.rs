//! What the browser and the reader say to each other. Both ends are the same program, so the numbers have no versions.
//! The reader may have been taken over by the file it reads, so the browser believes nothing about lengths and numbers.

use std::io::{self, Read, Write};

/// The longest file, and the longest answer: a picture of [`crate::MOST`] pixels fits.
const FILE: usize = 1 << 30;
const ANSWER: usize = 80 << 20;
/// More pages than that nobody reads, and each costs a box.
pub const PAGES: usize = 20_000;

/// Which part of a page to paint: the size of the whole page in pixels, and a rectangle of it (left, top, width, height).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct View {
    pub page: u32,
    pub full: (u32, u32),
    pub part: [u32; 4],
}

/// From the browser.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Open(Vec<u8>),
    /// The text and the links of a page.
    Read(u32),
    Draw(View),
    /// The answer to [`Answer::Font`]: the file and the number of the face in it.
    Font(Option<(Vec<u8>, u32)>),
    /// A file of this length will come in parts.
    Begin(u32),
    /// A part and where it belongs.
    Put(u32, Vec<u8>),
    /// Whether its first page can be painted now. The answer is [`Answer::Opened`] or [`Answer::Missing`].
    Try,
}

/// What a file is, before any page is looked at.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Book {
    pub title: String,
    /// The sizes of the pages in points.
    pub pages: Vec<(f32, f32)>,
}

/// A word with the space after it, and where it begins, counted from the start of its line.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub at: f32,
}

/// A line of text in points from the top left corner of the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// The left end of the baseline.
    pub at: (f32, f32),
    /// The direction in which it runs.
    pub way: (f32, f32),
    pub size: f32,
    pub width: f32,
    pub look: Look,
    /// It is read from the right. The places of its words still count along the text, from its first letter.
    pub rtl: bool,
    /// Its letters stand upright under one another, and `at` is the middle of its top.
    pub down: bool,
    pub words: Vec<Word>,
}

/// What a font is like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Look {
    pub serif: bool,
    pub mono: bool,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Url(String),
    /// A page and the height on it, in points from its top.
    Page(u32, f32),
}

/// Left, top, width and height in points.
pub type Place = [f32; 4];

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub place: Place,
    pub to: Target,
}

/// Everything about a page except its picture.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Sheet {
    pub lines: Vec<Line>,
    pub links: Vec<Link>,
}

/// From the reader.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// Whether it is closed in its sandbox.
    Hello(bool),
    /// `None` for a file that can't be read, and `Some(None)` for one with a password.
    Opened(Option<Option<Book>>),
    Read(Sheet),
    /// Pixels of the part that was asked for.
    Drawn(Vec<u32>),
    /// It needs a font that is not in the file.
    Font { name: String, look: Look },
    /// The parts that the first page still needs, from and to. None when only the whole file will do.
    Missing(Vec<(u32, u32)>),
}

/// Whether a link may lead there. The browser checks it, because a file that has taken over the reader can send any address.
fn safe(url: &str) -> bool {
    url.len() < 8192 && ["http://", "https://", "mailto:"].iter().any(|s| url.get(..s.len()).is_some_and(|u| u.eq_ignore_ascii_case(s)))
}

struct Put(Vec<u8>);

impl Put {
    fn new(kind: u8) -> Put {
        Put(vec![0, 0, 0, 0, kind])
    }

    fn u32(&mut self, v: u32) -> &mut Put {
        self.0.extend(v.to_le_bytes());
        self
    }

    fn all<const N: usize>(&mut self, v: [f32; N]) -> &mut Put {
        v.into_iter().for_each(|v| _ = self.u32(v.to_bits()));
        self
    }

    fn text(&mut self, s: &str) -> &mut Put {
        self.u32(s.len() as u32).0.extend(s.as_bytes());
        self
    }

    fn look(&mut self, l: Look) -> &mut Put {
        self.0.push(l.serif as u8 | (l.mono as u8) << 1 | (l.bold as u8) << 2 | (l.italic as u8) << 3);
        self
    }

    fn send(&mut self, to: &mut impl Write) -> io::Result<()> {
        let n = u32::try_from(self.0.len() - 4).map_err(|_| io::ErrorKind::InvalidInput)?;
        self.0[..4].copy_from_slice(&n.to_le_bytes());
        to.write_all(&self.0)
    }
}

struct Take(Vec<u8>, usize);

impl Take {
    fn next(from: &mut impl Read, most: usize) -> io::Result<Take> {
        let mut n = [0; 4];
        from.read_exact(&mut n)?;
        let n = u32::from_le_bytes(n) as usize;
        if n == 0 || n > most {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Memory is taken as the bytes come, not for a promise.
        let mut data = Vec::new();
        from.take(n as u64).read_to_end(&mut data)?;
        if data.len() < n { Err(io::ErrorKind::UnexpectedEof.into()) } else { Ok(Take(data, 0)) }
    }

    fn bytes(&mut self, n: usize) -> io::Result<&[u8]> {
        let from = self.1;
        self.1 = from.saturating_add(n);
        self.0.get(from..self.1).ok_or(io::ErrorKind::InvalidData.into())
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }

    /// Numbers that go into a layout: finite, and not absurd.
    fn all<const N: usize>(&mut self) -> io::Result<[f32; N]> {
        let mut out = [0.0; N];
        for v in &mut out {
            let n = f32::from_bits(self.u32()?);
            *v = if n.is_finite() { n.clamp(-1e6, 1e6) } else { 0.0 };
        }
        Ok(out)
    }

    fn text(&mut self) -> io::Result<String> {
        let n = self.u32()? as usize;
        // Control characters mean nothing in a line of text.
        Ok(String::from_utf8_lossy(self.bytes(n)?).chars().filter(|c| !c.is_control()).collect())
    }

    /// A list whose items take `least` bytes or more.
    fn count(&mut self, least: usize) -> io::Result<usize> {
        let n = self.u32()? as usize;
        if n > (self.0.len() - self.1) / least { Err(io::ErrorKind::InvalidData.into()) } else { Ok(n) }
    }

    fn look(&mut self) -> io::Result<Look> {
        let b = self.u8()?;
        Ok(Look { serif: b & 1 > 0, mono: b & 2 > 0, bold: b & 4 > 0, italic: b & 8 > 0 })
    }

    fn rest(mut self) -> Vec<u8> {
        self.0.split_off(self.1)
    }
}

/// Sends a file without making another copy of it.
pub fn open(data: &[u8], to: &mut impl Write) -> io::Result<()> {
    if data.len() >= FILE {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    to.write_all(&(data.len() as u32 + 1).to_le_bytes())?;
    to.write_all(&[0])?;
    to.write_all(data)
}

impl Ask {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Ask::Open(data) => open(data, to),
            Ask::Read(page) => Put::new(1).u32(*page).send(to),
            Ask::Draw(v) => {
                let mut p = Put::new(2);
                [v.page, v.full.0, v.full.1].into_iter().chain(v.part).for_each(|n| _ = p.u32(n));
                p.send(to)
            }
            Ask::Font(None) => Put::new(3).send(to),
            Ask::Font(Some((data, index))) => {
                let mut p = Put::new(4);
                p.u32(*index).0.extend(data);
                p.send(to)
            }
            Ask::Begin(len) => Put::new(5).u32(*len).send(to),
            Ask::Put(at, data) => {
                let mut p = Put::new(6);
                p.u32(*at).0.extend(data);
                p.send(to)
            }
            Ask::Try => Put::new(7).send(to),
        }
    }

    pub fn read(from: &mut impl Read) -> io::Result<Ask> {
        let mut t = Take::next(from, FILE)?;
        Ok(match t.u8()? {
            0 => Ask::Open(t.rest()),
            1 => Ask::Read(t.u32()?),
            2 => {
                let mut n = || t.u32();
                Ask::Draw(View { page: n()?, full: (n()?, n()?), part: [n()?, n()?, n()?, n()?] })
            }
            3 => Ask::Font(None),
            4 => {
                let index = t.u32()?;
                Ask::Font(Some((t.rest(), index)))
            }
            5 => Ask::Begin(t.u32()?),
            6 => {
                let at = t.u32()?;
                Ask::Put(at, t.rest())
            }
            7 => Ask::Try,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}

impl Answer {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Answer::Hello(closed) => Put::new(*closed as u8).send(to),
            Answer::Opened(None) => Put::new(2).send(to),
            Answer::Opened(Some(None)) => Put::new(3).send(to),
            Answer::Opened(Some(Some(b))) => {
                let mut p = Put::new(4);
                p.text(&b.title).u32(b.pages.len() as u32);
                b.pages.iter().for_each(|s| _ = p.all([s.0, s.1]));
                p.send(to)
            }
            Answer::Read(s) => {
                let mut p = Put::new(5);
                p.u32(s.lines.len() as u32);
                for l in &s.lines {
                    p.all([l.at.0, l.at.1, l.way.0, l.way.1, l.size, l.width]).look(l.look).u32(l.rtl as u32 | (l.down as u32) << 1).u32(l.words.len() as u32);
                    l.words.iter().for_each(|w| _ = p.all([w.at]).text(&w.text));
                }
                p.u32(s.links.len() as u32);
                for l in &s.links {
                    p.all(l.place);
                    match &l.to {
                        Target::Url(u) => p.u32(0).text(u),
                        Target::Page(n, y) => p.u32(1).u32(*n).all([*y]),
                    };
                }
                p.send(to)
            }
            Answer::Drawn(px) => {
                let mut p = Put::new(6);
                p.0.extend(px.iter().flat_map(|v| v.to_le_bytes()));
                p.send(to)
            }
            Answer::Font { name, look } => Put::new(7).look(*look).text(name).send(to),
            Answer::Missing(parts) => {
                let mut p = Put::new(8);
                p.u32(parts.len() as u32);
                parts.iter().for_each(|r| _ = p.u32(r.0).u32(r.1));
                p.send(to)
            }
        }
    }

    pub fn read(from: &mut impl Read) -> io::Result<Answer> {
        let mut t = Take::next(from, ANSWER)?;
        Ok(match t.u8()? {
            n @ (0 | 1) => Answer::Hello(n == 1),
            2 => Answer::Opened(None),
            3 => Answer::Opened(Some(None)),
            4 => {
                let title = t.text()?;
                let n = t.count(8)?.min(PAGES);
                let size = |t: &mut Take| t.all().map(|[w, h]| (w.clamp(1.0, 20_000.0), h.clamp(1.0, 20_000.0)));
                Answer::Opened(Some(Some(Book { title, pages: (0..n).map(|_| size(&mut t)).collect::<io::Result<_>>()? })))
            }
            5 => {
                let word = |t: &mut Take| Ok(Word { at: t.all::<1>()?[0], text: t.text()? });
                let line = |t: &mut Take| {
                    let [x, y, dx, dy, size, width] = t.all()?;
                    let (look, sort) = (t.look()?, t.u32()?);
                    let words = (0..t.count(8)?).map(|_| word(t)).collect::<io::Result<_>>()?;
                    Ok(Line { at: (x, y), way: (dx, dy), size: size.max(0.1), width: width.max(0.0), look, rtl: sort & 1 != 0, down: sort & 2 != 0, words })
                };
                let link = |t: &mut Take| {
                    let place = t.all()?;
                    Ok(Link { place, to: if t.u32()? == 0 { Target::Url(t.text()?) } else { Target::Page(t.u32()?, t.all::<1>()?[0]) } })
                };
                let lines = (0..t.count(33)?).map(|_| line(&mut t)).collect::<io::Result<_>>()?;
                let mut links = (0..t.count(24)?).map(|_| link(&mut t)).collect::<io::Result<Vec<_>>>()?;
                links.retain(|l| if let Target::Url(u) = &l.to { safe(u) } else { true });
                Answer::Read(Sheet { lines, links })
            }
            6 => Answer::Drawn(t.0[1..].as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()),
            7 => Answer::Font { look: t.look()?, name: t.text()? },
            8 => Answer::Missing((0..t.count(8)?).map(|_| Ok((t.u32()?, t.u32()?))).collect::<io::Result<_>>()?),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_cannot_send_a_link_that_runs_or_opens_files() {
        let to = ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", " javascript:1", "HTTPS://a.pl/", "mailto:a@b.c"];
        let links = to.map(|u| Link { place: [1.0; 4], to: Target::Url(u.into()) }).to_vec();
        let mut b = Vec::new();
        Answer::Read(Sheet { lines: vec![], links: links.clone() }).send(&mut b).unwrap();
        assert_eq!(Answer::read(&mut &b[..]).unwrap(), Answer::Read(Sheet { lines: vec![], links: links[4..].to_vec() }));
    }

    #[test]
    fn everything_survives_the_way() {
        let view = View { page: 3, full: (800, 1100), part: [0, 512, 800, 588] };
        for a in [Ask::Open(vec![1, 2]), Ask::Read(7), Ask::Draw(view), Ask::Font(None), Ask::Font(Some((vec![5], 2))), Ask::Begin(9), Ask::Put(3, vec![4]), Ask::Try] {
            let mut b = Vec::new();
            a.send(&mut b).unwrap();
            assert_eq!(Ask::read(&mut &b[..]).unwrap(), a);
        }
        let look = Look { bold: true, mono: true, ..Look::default() };
        let line = Line { at: (1.0, 2.0), way: (1.0, 0.0), size: 12.0, width: 30.0, look, rtl: true, down: false, words: vec![Word { text: "zażółć ".into(), at: 0.0 }] };
        let links = vec![Link { place: [1.0; 4], to: Target::Url("https://a.pl/".into()) }, Link { place: [2.0; 4], to: Target::Page(4, 50.0) }];
        let answers = [
            Answer::Hello(true),
            Answer::Opened(None),
            Answer::Opened(Some(None)),
            Answer::Opened(Some(Some(Book { title: "Ź".into(), pages: vec![(595.0, 842.0)] }))),
            Answer::Read(Sheet { lines: vec![line], links }),
            Answer::Drawn(vec![1, 2, 3]),
            Answer::Font { name: "Arial".into(), look },
            Answer::Missing(vec![(1, 2)]),
        ];
        for a in answers {
            let mut b = Vec::new();
            a.send(&mut b).unwrap();
            assert_eq!(Answer::read(&mut &b[..]).unwrap(), a);
            // Whatever comes instead, reading it only fails.
            for i in 0..b.len() {
                _ = Answer::read(&mut &b[..i]);
                let mut c = b.clone();
                c[i] ^= 0xFF;
                _ = Answer::read(&mut &c[..]);
            }
        }
    }
}
