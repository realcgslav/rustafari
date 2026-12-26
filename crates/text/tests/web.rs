//! Fonty ze stron: formaty, zamawianie na żądanie i odporność na uszkodzone pliki.

use rf_text::{Display, FontSource, Fonts, Spec, Tune, WebFace, decode_font};
use std::time::{Duration, Instant};
use swash::{FontRef, scale::ScaleContext};

const TTF: &[u8] = include_bytes!("data/t.ttf");
const WOFF: &[u8] = include_bytes!("data/t.woff");
const WOFF2: &[u8] = include_bytes!("data/t.woff2");

fn face(url: &str) -> WebFace {
    WebFace {
        family: "Strona".into(),
        sources: vec![FontSource::Url(url.into())],
        weight: None,
        upright: true,
        italic: false,
        stretch: None,
        ranges: vec![],
        features: vec![],
        variations: vec![],
        display: Display::Swap,
        tune: Tune::default(),
    }
}

fn spec(families: &[Box<str>]) -> Spec<'_> {
    Spec { families, size: 20.0, weight: 400, italic: false, ..Spec::default() }
}

fn same(a: &[u8], b: &[u8]) {
    let (a, b) = (FontRef::from_index(a, 0).unwrap(), FontRef::from_index(b, 0).unwrap());
    let count = a.metrics(&[]).glyph_count;
    assert_eq!(count, b.metrics(&[]).glyph_count);
    let (mut ca, mut cb) = (ScaleContext::new(), ScaleContext::new());
    for g in 0..count {
        assert_eq!(a.glyph_metrics(&[]).advance_width(g), b.glyph_metrics(&[]).advance_width(g));
        assert_eq!(a.glyph_metrics(&[]).lsb(g), b.glyph_metrics(&[]).lsb(g), "odstęp glifu {g}");
        let (x, y) = (ca.builder(a).build().scale_outline(g), cb.builder(b).build().scale_outline(g));
        assert_eq!(x.is_some(), y.is_some(), "glif {g}");
        if let (Some(x), Some(y)) = (x, y) {
            assert!(x.points() == y.points() && x.verbs() == y.verbs(), "kształt glifu {g}");
        }
    }
}

#[test]
fn formaty_daja_te_same_ksztalty() {
    for data in [TTF, WOFF, WOFF2] {
        let out = decode_font(data).unwrap();
        same(TTF, &out);
        assert!(out.len() < TTF.len(), "hinting i nazwy są zbędne");
    }
    assert!(decode_font(b"").is_none());
    assert!(decode_font(b"<!doctype html>").is_none());
    // Każde ucięcie pliku to błąd, a nie panika.
    assert!((0..WOFF2.len() - 4).all(|n| decode_font(&WOFF2[..n]).is_none()));
    assert!((0..WOFF.len() - 4).all(|n| decode_font(&WOFF[..n]).is_none()));
}

#[test]
fn pobiera_tylko_uzyte() {
    let system = Fonts::system();
    let fonts = system.for_page();
    let fam: Vec<Box<str>> = vec!["strona".into(), "Arial".into()];
    let latin = WebFace { ranges: vec![(0, 0x7F)], ..face("latin") };
    let rest = WebFace { ranges: vec![(0x100, 0x17F)], ..face("rest") };
    let bold = WebFace { weight: Some((700, 700)), ..face("bold") };
    fonts.set_faces(vec![latin.clone(), rest, bold]);
    assert!(fonts.take_wanted().is_empty(), "same reguły niczego nie pobierają");
    let before = fonts.shape("AM", &spec(&fam));
    assert_eq!(before[0].glyphs.len(), 2, "tekst jest od razu widoczny");
    assert_eq!(fonts.take_wanted(), ["latin".into()]);
    fonts.shape("AM", &spec(&fam));
    assert!(fonts.take_wanted().is_empty() && fonts.waiting());

    fonts.loaded("latin", decode_font(WOFF2));
    let after = fonts.shape("AM", &spec(&fam));
    assert!(after[0].face.web_data().is_some() && !before[0].face.web_data().is_some() && !fonts.waiting());
    assert!(fonts.rasterize(&after[0].face, after[0].glyphs[0].id, 20.0, 0.0, [0; 3]).is_some());
    // Inna strona i interfejs nie widzą tego fontu.
    assert!(!system.shape("AM", &spec(&fam))[0].face.web_data().is_some());

    // Nieudane pobranie przechodzi do następnego źródła.
    let two = WebFace { sources: vec![FontSource::Local("Nie Ma Takiego".into()), FontSource::Url("a".into()), FontSource::Url("b".into())], ..face("") };
    fonts.set_faces(vec![two]);
    fonts.shape(" ", &spec(&fam)); // Odstęp też ma szerokość z fontu strony.
    assert_eq!(fonts.take_wanted(), ["a".into()]);
    fonts.loaded("a", None);
    fonts.shape("A", &spec(&fam));
    assert_eq!(fonts.take_wanted(), ["b".into()]);
}

#[test]
fn sposoby_pokazywania() {
    let system = Fonts::system();
    let fam: Vec<Box<str>> = vec!["Strona".into(), "Arial".into()];
    let start = |display| {
        let f = system.for_page();
        f.set_faces(vec![WebFace { display, ..face("x") }]);
        let run = f.shape("A", &spec(&fam)).remove(0);
        let seen = f.rasterize(&run.face, run.glyphs[0].id, 20.0, 0.0, [0; 3]).is_some();
        (f, seen)
    };
    let (f, seen) = start(Display::Block);
    assert!(!seen, "miejsce na ikonę jest puste, a nie zajęte ramką");
    f.loaded("x", None);
    let run = f.shape("A", &spec(&fam)).remove(0);
    assert!(f.rasterize(&run.face, run.glyphs[0].id, 20.0, 0.0, [0; 3]).is_some());
    let (f, seen) = start(Display::Optional);
    assert!(seen);
    std::thread::sleep(Duration::from_millis(120));
    f.loaded("x", decode_font(TTF));
    assert!(!f.shape("A", &spec(&fam))[0].face.web_data().is_some(), "spóźniony font nie rusza tekstu");
}

#[test]
fn poprawki_wymiarow() {
    let fonts = Fonts::system().for_page();
    let fam: Vec<Box<str>> = vec!["Zapas".into()];
    let tune = Tune { size: 1.5, ascent: Some(0.9), descent: Some(0.2), line_gap: Some(0.0) };
    fonts.set_faces(vec![WebFace { family: "Zapas".into(), sources: vec![FontSource::Local("Arial".into())], tune, ..face("") }]);
    let arial = Fonts::system().width("Mama", &spec(&["Arial".into()]));
    assert!((fonts.width("Mama", &spec(&fam)) - arial * 1.5).abs() < 0.1);
    let m = fonts.metrics(&spec(&fam));
    assert_eq!((m.ascent, m.descent, m.line_gap), (27.0, 6.0, 0.0));
}

#[test]
fn zerowy_rozmiar() {
    let fonts = Fonts::system();
    assert!(fonts.width("Mama", &Spec { size: 0.0, ..spec(&["Arial".into()]) }) < 0.1);
}

/// Font ikon, w którym ligatura leży tylko w funkcji `rlig`, tak jak w Material Icons.
#[test]
fn ligatury_obowiazkowe() {
    let map = FontRef::from_index(TTF, 0).unwrap().charmap();
    let (a, m) = (map.map('A'), map.map('M'));
    let words: Vec<u16> = [
        &[1, 0, 10, 30, 44][..],                                   // wersja, spisy: pisma, funkcje, reguły
        &[1, 0x6C61, 0x746E, 8, 4, 0, 0, 0xFFFF, 1, 0],            // `latn` z funkcją 0
        &[1, 0x726C, 0x6967, 8, 0, 1, 0],                          // `rlig` z regułą 0
        &[1, 4, 4, 0, 1, 8, 1, 8, 1, 14, 1, 1, a, 1, 4, m, 2, m], // A i M razem dają M
    ]
    .concat();
    let gsub: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut font = TTF.to_vec();
    let entry = 12 + font[12..].chunks(16).position(|t| &t[..4] == b"GSUB").unwrap() * 16;
    let at = font.len() as u32;
    font[entry + 8..entry + 12].copy_from_slice(&at.to_be_bytes());
    font[entry + 12..entry + 16].copy_from_slice(&(gsub.len() as u32).to_be_bytes());
    font.extend(gsub);

    let fonts = Fonts::system().for_page();
    let fam: Vec<Box<str>> = vec!["Strona".into()];
    fonts.set_faces(vec![face("ikony")]);
    fonts.shape("AM", &spec(&fam));
    fonts.loaded("ikony", decode_font(&font));
    let glyphs: Vec<u16> = fonts.shape("AM", &spec(&fam))[0].glyphs.iter().map(|g| g.id).collect();
    assert_eq!(glyphs, [m]);
}

/// Zmienia losowe bajty i sprawdza, czy uszkodzony font nie wywraca programu.
#[test]
fn uszkodzone_fonty() {
    let clean = decode_font(TTF).unwrap();
    let fam: Vec<Box<str>> = vec!["Strona".into()];
    let system = Fonts::system();
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut usable = 0;
    for i in 0..3000 {
        let mut data = if i % 3 == 0 { WOFF2.to_vec() } else { clean.clone() };
        for _ in 0..1 + random(8) {
            let at = random(data.len());
            data[at] = [0, 0xFF, 0x7F, 0x80, random(256) as u8][random(5)];
        }
        let Some(data) = decode_font(&data) else { continue };
        usable += 1;
        let fonts = system.for_page();
        fonts.set_faces(vec![face("x")]);
        fonts.shape("A", &spec(&fam));
        fonts.loaded("x", Some(data));
        fonts.metrics(&spec(&fam));
        for run in fonts.shape("AMażółć fi. fififi", &spec(&fam)) {
            for g in run.glyphs.iter().take(50) {
                fonts.rasterize(&run.face, g.id, 20.0, 0.25, [0; 3]);
            }
        }
    }
    assert!(usable > 1000);
}

#[test]
fn wymiary_wiersza_zamawiaja_kroj_ze_spacja() {
    let families = [Box::from("Strona"), Box::from("serif")];
    // Tak samo robi Chrome: krój bez spacji nie wyznacza wysokości wiersza, więc sam wiersz go nie pobiera.
    for (ranges, expected) in [(vec![], 1), (vec![(0x20, 0x20)], 1), (vec![(0x58, 0x58)], 0)] {
        let fonts = Fonts::system();
        fonts.set_faces(vec![WebFace { ranges, ..face("a.woff2") }]);
        fonts.metrics(&spec(&families));
        assert_eq!(fonts.take_wanted().len(), expected);
        fonts.metrics(&spec(&families));
        assert!(fonts.take_wanted().is_empty(), "drugi raz już nie zamawia");
    }
}

/// Font testowy z dołożoną tabelą `COLR` i jednobarwną paletą.
fn colored(colr: &[u8]) -> Vec<u8> {
    with_tables(&[(b"COLR", colr), (b"CPAL", &[0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 14, 0, 0, 0, 0, 0, 255])])
}

/// The test font with tables added or replaced. CFF outlines replace its own.
fn with_tables(extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let font = decode_font(TTF).unwrap();
    let count = u16::from_be_bytes([font[4], font[5]]) as usize;
    let mut tables: Vec<(&[u8], &[u8])> = font[12..12 + count * 16]
        .chunks(16)
        .map(|r| {
            let at = |i: usize| u32::from_be_bytes(r[i..i + 4].try_into().unwrap()) as usize;
            (&r[..4], &font[at(8)..at(8) + at(12)])
        })
        .filter(|t| extra.iter().all(|e| e.0 != t.0 && (e.0 != b"CFF " || !matches!(t.0, b"glyf" | b"loca"))))
        .collect();
    tables.extend(extra.iter().map(|e| (&e.0[..], e.1)));
    tables.sort();
    let mut out = [&font[..4], &(tables.len() as u16).to_be_bytes(), &[0; 6]].concat();
    let mut at = 12 + tables.len() * 16;
    for (tag, data) in &tables {
        out.extend([tag, &[0; 4][..], &(at as u32).to_be_bytes(), &(data.len() as u32).to_be_bytes()].concat());
        at += data.len();
    }
    tables.iter().for_each(|t| out.extend(t.1));
    out
}

#[test]
fn kolorowe_glify() {
    let fam: Vec<Box<str>> = vec!["Strona".into()];
    let glyph = FontRef::from_index(TTF, 0).unwrap().charmap().map('A').to_be_bytes();
    // Wersja 0: jeden glif z jedną warstwą o podanym kolorze.
    let layer = |color: u8| [&[0, 0, 0, 1, 0, 0, 0, 14, 0, 0, 0, 20, 0, 1][..], &glyph, &[0, 0, 0, 1], &glyph, &[color; 2]].concat();
    let pixel = |color, ink| {
        let fonts = Fonts::system();
        fonts.set_faces(vec![face("x")]);
        fonts.shape("A", &spec(&fam));
        fonts.loaded("x", decode_font(&colored(&layer(color))));
        let run = &fonts.shape("A", &spec(&fam))[0];
        let b = fonts.rasterize(&run.face, run.glyphs[0].id, 40.0, 0.0, ink).unwrap();
        assert!(b.color);
        (run.face.tinted, b.data.chunks(4).max_by_key(|p| p[3]).unwrap().to_vec())
    };
    let (tinted, black) = pixel(0, [200, 100, 50]);
    assert!(!tinted && black[..3] == [0; 3], "kolor z palety");
    let (tinted, ink) = pixel(255, [200, 100, 50]);
    let near = |have: u8, want: u32| (have as i32 - want as i32).abs() <= 1;
    assert!(tinted && ink[3] > 200 && near(ink[0], 200) && near(ink[1], 100) && near(ink[2], 50), "kolor tekstu: {ink:?}");

    // Wersja 1: glif z konturem da się pokazać bez kolorów, a pusty (spacja) byłby niewidoczny.
    let v1 = |glyph: [u8; 2]| [&[0, 1][..], &[0; 12], &[0, 0, 0, 34], &[0; 16], &[0, 0, 0, 1], &glyph, &[0; 4]].concat();
    let space = FontRef::from_index(TTF, 0).unwrap().charmap().map(' ').to_be_bytes();
    assert!(decode_font(&colored(&v1(glyph))).is_some());
    assert!(decode_font(&colored(&v1(space))).is_none());
}

/// Tabela CFF, w której każdy glif woła podprogram zerowy. `routines` to treść kolejnych podprogramów.
fn cff(routines: &[Vec<u8>]) -> Vec<u8> {
    let index = |items: &[&[u8]]| {
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        let mut at = 1u32;
        out.push(4);
        out.extend(at.to_be_bytes());
        for i in items {
            at += i.len() as u32;
            out.extend(at.to_be_bytes());
        }
        out.extend(items.concat());
        out
    };
    let int = |v: usize| [&[29][..], &(v as u32).to_be_bytes()].concat();
    // Współrzędne `0 0 rmoveto`, wywołanie podprogramu zerowego i `endchar`.
    let glyph = [139, 139, 21, 32, 29, 14];
    let count = FontRef::from_index(TTF, 0).unwrap().metrics(&[]).glyph_count as usize;
    let routines = index(&routines.iter().map(|r| &r[..]).collect::<Vec<_>>());
    let start = |glyphs: usize| {
        let top = [int(glyphs), vec![17], int(0), int(glyphs), vec![18]].concat();
        [&[1, 0, 4, 4][..], &index(&[b"A"]), &index(&[&top]), &[0, 0], &routines].concat()
    };
    [start(start(0).len()), index(&vec![&glyph[..]; count])].concat()
}

/// Podprogramy CFF wołają się nawzajem po sto razy. Bez żadnego limitu jeden glif trwałby lata, a biblioteka
/// przerywa go po milionie kroków. To nadal dziesiątki milisekund, więc bardzo wolny font ma się wyłączyć.
#[test]
fn splatane_podprogramy_cff() {
    let draw = |routines: &[Vec<u8>], size: f32, limit: u64| {
        let data = decode_font(&with_tables(&[(b"CFF ", &cff(routines))])).unwrap();
        let fonts = Fonts::system().for_page();
        let fam: Vec<Box<str>> = vec!["Strona".into()];
        fonts.set_faces(vec![face("x")]);
        fonts.shape("A", &spec(&fam));
        fonts.loaded("x", Some(data));
        let run = fonts.shape("A", &spec(&fam)).remove(0);
        assert!(run.face.web_data().is_some());
        let start = Instant::now();
        let seen = (0..limit).filter(|i| fonts.rasterize(&run.face, run.glyphs[0].id, size + *i as f32, 0.0, [0; 3]).is_some_and(|b| b.width > 0)).count();
        (seen as u64, start.elapsed(), fonts.shape("A", &spec(&fam))[0].face.web_data().is_some())
    };
    // Zwykły kształt: prostokąt 100 na 100.
    let square = vec![239, 139, 139, 239, 39, 139, 5, 11];
    let (seen, _, own) = draw(&[square], 500.0, 100);
    assert!(seen == 100 && own);
    let calls = |k: usize, n| [[33 + k as u8, 29].repeat(n), vec![11]].concat();
    let mut endless: Vec<_> = (0..9).map(|k| calls(k, 100)).collect();
    endless.push(vec![11]);
    // Tuż poniżej limitu biblioteki: 430 tysięcy odcinków, które naprawdę trzeba narysować.
    let line = [[239, 139, 39, 239, 139, 39].repeat(8), vec![5]].concat();
    for routines in [endless, vec![calls(0, 95), calls(1, 95), [line.repeat(2), vec![11]].concat()]] {
        let (_, time, own) = draw(&routines, 2000.0, 100_000);
        assert!(!own, "tekst dostaje inny krój");
        assert!(time < Duration::from_secs(20), "{time:?}");
    }
}

/// Google's fonts for a consent dialog have `s` and an accent but no `ś`: the letter used to vanish.
#[test]
fn letters_put_together_from_parts() {
    let words = |w: &[u32]| w.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    let cmap = [&[0, 0, 0, 1, 0, 3, 0, 10, 0, 0, 0, 12, 0, 12, 0, 0][..], &words(&[40, 0, 2, 'a' as u32, 'a' as u32, 5, 0x301, 0x301, 9])].concat();
    let fonts = Fonts::system();
    fonts.set_faces(vec![face("x")]);
    let fam: Vec<Box<str>> = vec!["Strona".into()];
    fonts.shape("a", &spec(&fam));
    fonts.loaded("x", decode_font(&with_tables(&[(b"cmap", &cmap)])));
    let runs = fonts.shape("aáa", &spec(&fam));
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].glyphs.iter().map(|g| (g.id, g.cluster)).collect::<Vec<_>>(), [(5, 0), (5, 1), (9, 1), (5, 3)]);
}

/// Senders of letters fill the preview in a mailbox with marks nobody should see. A font that lacks them must not show boxes.
#[test]
fn marks_that_are_not_seen_leave_no_box() {
    let cmap = [&[0, 0, 0, 1, 0, 3, 0, 10, 0, 0, 0, 12, 0, 12, 0, 0][..], &[40u32, 0, 2, ' ' as u32, ' ' as u32, 3, 'a' as u32, 'a' as u32, 5].iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>()].concat();
    let fonts = Fonts::system();
    fonts.set_faces(vec![face("x")]);
    let fam: Vec<Box<str>> = vec!["Strona".into()];
    fonts.shape("a", &spec(&fam));
    fonts.loaded("x", decode_font(&with_tables(&[(b"cmap", &cmap)])));
    let plain = fonts.width("a  a", &spec(&fam));
    for text in ["a\u{34F} \u{34F}\u{200B} \u{AD}a", "a \u{34F}\u{200B} \u{AD}\u{34F}a"] {
        let ids: Vec<u16> = fonts.shape(text, &spec(&fam)).iter().flat_map(|r| &r.glyphs).map(|g| g.id).collect();
        assert!(!ids.contains(&0), "{text:?}: {ids:?}");
        assert!((fonts.width(text, &spec(&fam)) - plain).abs() < 0.01, "{text:?}");
    }
}

/// Everyday words of Hindi, Bengali and Gujarati that made the shaping library panic, and the page with it.
#[test]
fn words_that_break_the_shaper_are_still_shown() {
    let fonts = Fonts::system();
    for word in ["पार्टी", "शर्मा", "कार्यकर्ताओं", "কর্মজীবন", "কার্যক্রম", "કર્યો", "વર્ષ"] {
        let runs = fonts.shape(word, &spec(&[]));
        let glyphs = || runs.iter().flat_map(|r| &r.glyphs);
        assert!(glyphs().count() >= 2 && glyphs().any(|g| g.advance > 0.0), "{word}");
        // What comes later isn't touched by it.
        assert!(fonts.width("abc", &spec(&[])) > 0.0);
    }
}
