//! Obraz z pliku. W pamięci leży skompresowany plik, a piksele powstają dopiero, gdy są potrzebne,
//! i tylko tak duże, jakich używa ekran.

use crate::scene::Pixels;
use std::sync::{Arc, Mutex};

/// Dekoduje plik i zmniejsza go `level` razy o połowę.
pub type Decode = fn(&[u8], u32) -> Option<Pixels>;

pub struct Photo {
    pub w: u32,
    pub h: u32,
    source: Arc<[u8]>,
    decode: Decode,
    ready: Mutex<Ready>,
    /// Zajęte na czas dekodowania, żeby dwa wątki nie robiły tego samego.
    busy: Mutex<()>,
}

/// Gotowe piksele: rozmiar pomniejszony `first` razy o połowę i kolejne połowy.
#[derive(Default)]
struct Ready {
    first: u32,
    levels: Vec<Arc<Pixels>>,
}

impl Ready {
    fn find(&mut self, level: u32) -> Option<Arc<Pixels>> {
        let i = level.checked_sub(self.first)? as usize;
        while i >= self.levels.len() {
            let last = self.levels.last()?;
            // Tak wygląda też obraz, którego nie udało się rozkodować.
            if last.w == 1 || last.h == 1 {
                return Some(last.clone());
            }
            let next = half(last);
            self.levels.push(Arc::new(next));
        }
        Some(self.levels[i].clone())
    }
}

impl Photo {
    /// `size` to wymiary z nagłówka pliku.
    pub fn new((w, h): (u32, u32), source: Arc<[u8]>, decode: Decode) -> Self {
        Photo { w, h, source, decode, ready: Mutex::default(), busy: Mutex::default() }
    }

    /// Ile razy zmniejszyć obraz o połowę, żeby narysować go w rozmiarze `w` na `h` pikseli ekranu.
    /// Reszta pomniejszenia jest mniejsza niż dwukrotna, więc próbkowanie dwuliniowe nie gubi szczegółów.
    pub fn level(&self, w: f32, h: f32) -> u32 {
        level((self.w, self.h), (w, h))
    }

    /// Piksele, o ile są już gotowe.
    pub fn find(&self, level: u32) -> Option<Arc<Pixels>> {
        self.ready.lock().unwrap().find(level)
    }

    /// Największe gotowe piksele, choćby za małe.
    pub fn any(&self) -> Option<Arc<Pixels>> {
        self.ready.lock().unwrap().levels.first().cloned()
    }

    /// Whether the picture has at most `most` pixels and nobody is decoding it, so that nobody has to be waited for.
    pub fn quick(&self, most: u64) -> bool {
        most == u64::MAX || self.w as u64 * self.h as u64 <= most && self.busy.try_lock().is_ok()
    }

    /// The pixels, decoded at once when they are missing. A damaged file gives one transparent pixel.
    pub fn get(&self, level: u32) -> Arc<Pixels> {
        // Another thread may be decoding a different size for a long time.
        if let Some(p) = self.find(level) {
            return p;
        }
        let _one = self.busy.lock().unwrap();
        if let Some(p) = self.find(level) {
            return p;
        }
        let made = (self.decode)(&self.source, level);
        let (first, p) = made.map_or_else(|| (0, Pixels { w: 1, h: 1, data: vec![0] }), |p| (level, p));
        let p = Arc::new(p);
        *self.ready.lock().unwrap() = Ready { first, levels: vec![p.clone()] };
        p
    }

    /// Porzuca piksele większe niż potrzebne, a przy `None` wszystkie.
    pub fn trim(&self, level: Option<u32>) {
        let r = &mut *self.ready.lock().unwrap();
        let Some(level) = level else { return r.levels = Vec::new() };
        // Najmniejszy możliwy obraz zastępuje wszystkie mniejsze, więc zawsze zostaje.
        if r.find(level).is_some() {
            let extra = ((level - r.first) as usize).min(r.levels.len() - 1);
            r.levels.drain(..extra);
            r.first += extra as u32;
        }
    }

    /// Rozmiar gotowych pikseli w bajtach.
    pub fn bytes(&self) -> usize {
        self.ready.lock().unwrap().levels.iter().map(|p| p.data.len() * 4).sum()
    }
}

pub(crate) fn half(p: &Pixels) -> Pixels {
    let (w, h) = (p.w / 2, p.h / 2);
    let at = |x: u32, y: u32| p.data[(y * p.w + x) as usize];
    let data = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x * 2, y * 2)))
        .map(|(x, y)| {
            let q = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
            [0, 8, 16, 24].iter().map(|s| ((q.iter().map(|c| c >> s & 255).sum::<u32>() + 2) / 4) << s).sum()
        })
        .collect();
    Pixels { w, h, data }
}

/// How many halvings leave a picture at least twice as large as it will be seen.
pub fn level((from_w, from_h): (u32, u32), (w, h): (f32, f32)) -> u32 {
    let fits = |i: &u32| (from_w >> i) as f32 >= w * 2.0 && (from_h >> i) as f32 >= h * 2.0 && from_w >> i > 1 && from_h >> i > 1;
    (0..32).take_while(fits).count() as u32
}

/// Obraz o wymiarach `w` na `h` zmniejszony `level` razy o połowę. `row` wypełnia jeden wiersz pełnego rozmiaru.
/// Pełny obraz nie powstaje w całości, tylko pasami.
pub fn shrink(w: u32, h: u32, level: u32, mut row: impl FnMut(u32, &mut [u32])) -> Pixels {
    let mut out = Pixels { w: w >> level, h: h >> level, data: Vec::with_capacity((w >> level) as usize * (h >> level) as usize) };
    for y in 0..out.h {
        let mut strip = Pixels { w, h: 1 << level, data: vec![0; (w as usize) << level] };
        for (i, line) in strip.data.chunks_exact_mut(w as usize).enumerate() {
            row((y << level) + i as u32, line);
        }
        for _ in 0..level {
            strip = half(&strip);
        }
        out.data.extend(strip.data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Obraz 37 na 21, którego piksele zależą od położenia.
    fn decode(_: &[u8], level: u32) -> Option<Pixels> {
        Some(shrink(37, 21, level, |y, line| line.iter_mut().zip(0..).for_each(|(px, x)| *px = (x * 7 + y * 77) % 256 * 0x0101_0101)))
    }

    #[test]
    fn mniejszy_obraz_jest_taki_sam_jak_zmniejszany_po_kolei() {
        let full = Photo::new((37, 21), Arc::default(), decode);
        full.get(0);
        for (size, level) in [((37.0, 21.0), 0), ((18.0, 10.0), 1), ((19.0, 1.0), 0), ((9.0, 5.0), 2), ((0.1, 0.1), 4)] {
            let own = Photo::new((37, 21), Arc::default(), decode);
            assert_eq!(own.level(size.0, size.1), level, "{size:?}");
            assert!(own.find(level).is_none());
            let (a, b) = (own.get(level), full.find(level).unwrap());
            assert_eq!((a.w, a.h, &a.data), (b.w, b.h, &b.data));
            assert_eq!(own.bytes(), a.data.len() * 4, "zostaje tylko potrzebny rozmiar");
        }
    }

    #[test]
    fn porzucanie_pikseli() {
        let p = Photo::new((37, 21), Arc::default(), decode);
        p.get(0);
        p.find(2);
        p.trim(Some(1));
        assert!(p.find(0).is_none() && p.find(1).is_some());
        assert_eq!(p.any().unwrap().w, 18);
        p.trim(Some(0));
        assert_eq!(p.any().unwrap().w, 18, "większy obraz trzeba dopiero rozkodować");
        p.trim(Some(9));
        assert_eq!(p.bytes(), 2 * 4);
        p.trim(None);
        assert!(p.any().is_none());
        // Uszkodzony plik nie jest dekodowany w każdej klatce od nowa.
        let bad = Photo::new((9, 9), Arc::default(), |_, _| None);
        assert_eq!(bad.get(0).data, [0]);
        bad.trim(Some(2));
        assert_eq!(bad.find(2).unwrap().data, [0]);
    }

    /// A big picture takes up to half a second, and a frame must not stand behind the thread that decodes it.
    #[test]
    fn a_frame_does_not_wait_for_another_size() {
        use std::sync::mpsc::{Receiver, channel};
        static HOLD: Mutex<Option<Receiver<()>>> = Mutex::new(None);
        let p = Photo::new((37, 21), Arc::default(), |b, level| {
            if level == 0 {
                HOLD.lock().unwrap().take().unwrap().recv().unwrap();
            }
            decode(b, level)
        });
        p.get(1);
        assert!(p.quick(37 * 21) && !p.quick(37 * 21 - 1));
        let (go, hold) = channel();
        *HOLD.lock().unwrap() = Some(hold);
        std::thread::scope(|s| {
            s.spawn(|| p.get(0));
            while p.quick(1000) {
                std::thread::yield_now();
            }
            assert_eq!(p.get(1).w, 18, "what is ready is given at once");
            go.send(()).unwrap();
        });
        assert_eq!(p.find(0).unwrap().w, 37);
    }
}
