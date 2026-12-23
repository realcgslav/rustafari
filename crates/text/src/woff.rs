//! Fonty pobrane ze stron: TTF, OTF, WOFF i WOFF2 zamieniamy na jeden zwykły zestaw tabel.
//!
//! Zostają tylko tabele, z których korzystamy. Hinting, nazwy i bitmapy odpadają, więc font zajmuje
//! mniej pamięci niż oryginał, a wrogi plik ma mniej miejsc, którymi może zaszkodzić.

use crate::limits;
use std::{borrow::Cow, io::Read};

/// Największy font po rozpakowaniu. Pełne fonty chińskie mają ok. 20 MB.
const MAX: usize = 32 << 20;

/// `post` jest skracane do nagłówka, bo reszta to nazwy glifów.
const KEEP: [&[u8; 4]; 22] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"OS/2", b"post", b"glyf", b"loca", b"CFF ", b"CFF2", b"fvar", b"avar", b"gvar", b"HVAR", b"MVAR", b"GDEF",
    b"GSUB", b"GPOS", b"kern", b"COLR", b"CPAL",
];
const POST_HEADER: usize = 32;

type Tag = [u8; 4];
type Table<'a> = (Tag, Cow<'a, [u8]>);

/// Zwraca font gotowy do użycia albo `None`, gdy plik jest uszkodzony, za duży lub w nieznanym formacie.
pub fn decode(data: &[u8]) -> Option<Vec<u8>> {
    let mut tables = match data.get(..4)? {
        b"wOF2" => woff2(data)?,
        b"wOFF" => woff1(data)?,
        b"ttcf" => sfnt(data, Bytes(data.get(12..)?).u32()? as usize)?,
        _ => sfnt(data, 0)?,
    };
    // Kolejność według znacznika jest wymagana, bo tabel szuka się połowieniem.
    tables.sort_by_key(|t| t.0);
    let get = |tag: &Tag| find(&tables, tag);
    let wide = Bytes(get(b"head")?.get(50..)?).u16()? != 0;
    if let (Some(glyf), Some(loca)) = (get(b"glyf"), get(b"loca"))
        && !limits::composites(glyf, loca, wide)
    {
        return None;
    }
    if get(b"COLR").is_some_and(|c| unpainted(c, get(b"glyf"), get(b"loca"), wide).is_some()) {
        return None;
    }
    let em = Bytes(get(b"head")?.get(18..54)?).u16()?;
    let outlines = get(b"glyf").is_some() && get(b"loca").is_some() || get(b"CFF ").is_some() || get(b"CFF2").is_some();
    let complete = [b"cmap", b"hhea", b"hmtx", b"maxp"].iter().all(|t| get(t).is_some());
    // Skrajna liczba jednostek na em zamienia zwykły glif w obraz na gigabajty.
    if !(16..=16384).contains(&em) || !outlines || !complete {
        return None;
    }
    let out = assemble(&tables);
    // Bez tych tabel tekst nadal jest czytelny, traci tylko ligatury albo kerning.
    let bad: Vec<Tag> = [*b"GSUB", *b"GPOS"].into_iter().filter(|tag| place(&out, tag).is_some_and(|at| !limits::layout(&out[at..], tag == b"GPOS"))).collect();
    if bad.is_empty() {
        return Some(out);
    }
    tables.retain(|t| !bad.contains(&t.0));
    Some(assemble(&tables))
}

/// `Some`, gdy rysunki są tylko w `COLR` w wersji 1, której nie umiemy narysować. Tekst byłby
/// niewidoczny, więc lepiej wziąć następny font z listy. Rozstrzyga pierwszy kolorowy glif.
fn unpainted(colr: &[u8], glyf: Option<&[u8]>, loca: Option<&[u8]>, wide: bool) -> Option<()> {
    let mut head = Bytes(colr);
    let (version, old) = (head.u16()?, head.u16()?);
    let base = Bytes(colr.get(14..)?).u32()? as usize;
    let mut list = Bytes(colr.get(base..)?);
    if version == 0 || old > 0 || base == 0 || list.u32()? == 0 {
        return None;
    }
    let glyph = list.u16()? as usize;
    let width = if wide { 4 } else { 2 };
    let mut ends = loca?.get(glyph * width..)?.chunks_exact(width);
    (glyf.is_some() && ends.next()? == ends.next()?).then_some(())
}

/// Położenie tabeli w gotowym foncie.
fn place(font: &[u8], tag: &Tag) -> Option<usize> {
    let records = font.get(12..)?.chunks_exact(16).take(Bytes(font.get(4..)?).u16()? as usize);
    let at = records.into_iter().find(|r| r.starts_with(tag))?;
    Bytes(&at[8..]).u32().map(|v| v as usize)
}

fn assemble(tables: &[Table]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + tables.iter().map(|t| 20 + t.1.len()).sum::<usize>());
    let kind: &[u8] = if find(tables, b"glyf").is_some() { &[0, 1, 0, 0] } else { b"OTTO" };
    out.extend_from_slice(kind);
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    // Trzy pola pomocnicze do szukania. Nikt ich dziś nie czyta.
    out.extend_from_slice(&[0; 6]);
    let mut at = 12 + 16 * tables.len();
    for (tag, t) in tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(t.len() as u32).to_be_bytes());
        at += t.len().next_multiple_of(4);
    }
    for (_, t) in tables {
        out.extend_from_slice(t);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

fn find<'a>(tables: &'a [Table], tag: &Tag) -> Option<&'a [u8]> {
    tables.iter().find(|t| t.0 == *tag).map(|t| &*t.1)
}

/// Dokłada tabelę, jeśli jest potrzebna, pilnując rozmiaru całości.
fn add<'a>(tables: &mut Vec<Table<'a>>, tag: Tag, mut data: Cow<'a, [u8]>) -> Option<()> {
    if KEEP.contains(&&tag) && find(tables, &tag).is_none() {
        if tag == *b"post" && data.len() > POST_HEADER {
            data = Cow::Owned(data[..POST_HEADER].to_vec());
        }
        let total: usize = tables.iter().map(|t| t.1.len()).sum();
        if total + data.len() > MAX {
            return None;
        }
        tables.push((tag, data));
    }
    Some(())
}

/// Czytnik liczb zapisanych od najstarszego bajtu.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    /// `UIntBase128` z WOFF2.
    fn base128(&mut self) -> Option<usize> {
        let mut v = 0u32;
        for i in 0..5 {
            let b = self.u8()?;
            if i == 0 && b == 0x80 || v & 0xFE00_0000 != 0 {
                return None;
            }
            v = v << 7 | (b & 0x7F) as u32;
            if b & 0x80 == 0 {
                return Some(v as usize);
            }
        }
        None
    }

    /// `255UInt16` z WOFF2.
    fn short(&mut self) -> Option<usize> {
        Some(match self.u8()? {
            253 => self.u16()? as usize,
            255 => self.u8()? as usize + 253,
            254 => self.u8()? as usize + 506,
            b => b as usize,
        })
    }
}

fn sfnt(data: &[u8], start: usize) -> Option<Vec<Table<'_>>> {
    let mut b = Bytes(data.get(start..)?);
    if !matches!(&b.array::<4>()?, [0, 1, 0, 0] | b"OTTO" | b"true") {
        return None;
    }
    let count = b.u16()?;
    b.take(6)?;
    let mut tables = Vec::new();
    for _ in 0..count {
        let (tag, _, at, len) = (b.array()?, b.u32()?, b.u32()? as usize, b.u32()? as usize);
        add(&mut tables, tag, Cow::Borrowed(data.get(at..at.checked_add(len)?)?))?;
    }
    Some(tables)
}

fn woff1(data: &[u8]) -> Option<Vec<Table<'_>>> {
    let count = Bytes(data.get(12..)?).u16()?;
    let mut b = Bytes(data.get(44..)?);
    let mut tables = Vec::new();
    for _ in 0..count {
        let (tag, at, packed, len, _) = (b.array()?, b.u32()? as usize, b.u32()? as usize, b.u32()? as usize, b.u32()?);
        let raw = data.get(at..at.checked_add(packed)?)?;
        let table = if packed < len { Cow::Owned(unpack(flate2::read::ZlibDecoder::new(raw), len)?) } else { Cow::Borrowed(raw) };
        add(&mut tables, tag, table)?;
    }
    Some(tables)
}

/// Rozpakowuje dokładnie `len` bajtów.
fn unpack(r: impl Read, len: usize) -> Option<Vec<u8>> {
    if len > MAX {
        return None;
    }
    let mut out = Vec::new();
    r.take(len as u64).read_to_end(&mut out).ok()?;
    (out.len() == len).then_some(out)
}

const KNOWN: &[u8; 63 * 4] = b"cmapheadhheahmtxmaxpnameOS/2postcvt fpgmglyflocaprepCFF VORGEBDTEBLCgasphdmxkernLTSHPCLTVDMXvheavmtxBASEGDEFGPOSGSUBEBSCJSTFMATHCBDTCBLCCOLRCPALSVG sbixacntavarbdatblocbslncvarfdscfeatfmtxfvargvarhstyjustlcarmortmorxopbdproptrakZapfSilfGlatGlocFeatSill";

fn woff2(data: &[u8]) -> Option<Vec<Table<'_>>> {
    let mut b = Bytes(data);
    b.take(4)?;
    if &b.array::<4>()? == b"ttcf" {
        return None;
    }
    b.take(4)?;
    let count = b.u16()?;
    b.take(6)?;
    let packed = b.u32()? as usize;
    b.take(24)?;
    let mut entries = Vec::new();
    let mut total = 0usize;
    for _ in 0..count {
        let flags = b.u8()?;
        let tag: Tag = match (flags & 63) as usize {
            63 => b.array()?,
            i => KNOWN[i * 4..][..4].try_into().ok()?,
        };
        let mut len = b.base128()?;
        // Dla `glyf` i `loca` przekształcenie oznacza zero, a dla pozostałych każda inna wartość.
        let changed = (flags >> 6 != 0) != matches!(&tag, b"glyf" | b"loca");
        if changed {
            len = b.base128()?;
        }
        total = total.checked_add(len)?;
        entries.push((tag, len, changed));
    }
    let raw = unpack(brotli_decompressor::Decompressor::new(b.take(packed)?, 4096), total)?;
    let mut rest = Bytes(&raw);
    let mut tables = Vec::new();
    let mut widths = None;
    let mut long_offsets = false;
    for (tag, len, changed) in entries {
        let t = rest.take(len)?;
        match (&tag, changed) {
            (_, false) => add(&mut tables, tag, Cow::Owned(t.to_vec()))?,
            (b"glyf", _) => {
                let (glyf, loca) = glyphs(t)?;
                add(&mut tables, *b"glyf", glyf.into())?;
                add(&mut tables, *b"loca", loca.into())?;
                long_offsets = true;
            }
            (b"loca", _) => {}
            (b"hmtx", _) => widths = Some(t),
            _ => return None,
        }
    }
    if long_offsets {
        let head = tables.iter_mut().find(|t| t.0 == *b"head")?;
        head.1.to_mut().get_mut(50..52)?.copy_from_slice(&[0, 1]);
    }
    if let Some(t) = widths {
        let hmtx = metrics(t, &tables)?;
        add(&mut tables, *b"hmtx", hmtx.into())?;
    }
    Some(tables)
}

/// Odtwarza `hmtx`: pominięte odstępy z lewej to po prostu lewe krawędzie glifów.
fn metrics(t: &[u8], tables: &[Table]) -> Option<Vec<u8>> {
    let long = Bytes(find(tables, b"hhea")?.get(34..)?).u16()? as usize;
    let count = Bytes(find(tables, b"maxp")?.get(4..)?).u16()? as usize;
    let (glyf, loca) = (find(tables, b"glyf")?, find(tables, b"loca")?);
    let wide = Bytes(find(tables, b"head")?.get(50..)?).u16()? != 0;
    let offset = |i: usize| if wide { Bytes(loca.get(i * 4..)?).u32() } else { Some(Bytes(loca.get(i * 2..)?).u16()? as u32 * 2) };
    let left = |i: usize| -> [u8; 2] {
        let at = offset(i).filter(|&a| offset(i + 1) != Some(a));
        at.and_then(|a| Bytes(glyf.get(a as usize + 2..)?).array()).unwrap_or_default()
    };
    let mut b = Bytes(t);
    let flags = b.u8()?;
    if long == 0 || long > count {
        return None;
    }
    let mut advances = Bytes(b.take(long * 2)?);
    let mut out = Vec::with_capacity(count * 2 + long * 2);
    for i in 0..count {
        let implied = if i < long {
            out.extend_from_slice(advances.take(2)?);
            flags & 1 != 0
        } else {
            flags & 2 != 0
        };
        out.extend_from_slice(&if implied { left(i) } else { b.array()? });
    }
    Some(out)
}

/// Odtwarza `glyf` i `loca`. Instrukcje hintingu pomijamy.
fn glyphs(t: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut b = Bytes(t);
    b.u16()?;
    let (options, count, _) = (b.u16()?, b.u16()? as usize, b.u16()?);
    let mut sizes = [0; 7];
    for s in &mut sizes {
        *s = b.u32()? as usize;
    }
    let mut stream = |i: usize| b.take(sizes[i]).map(Bytes);
    let (mut contours, mut points, mut flags, mut data, mut composite, mut boxes) = (stream(0)?, stream(1)?, stream(2)?, stream(3)?, stream(4)?, stream(5)?);
    stream(6)?;
    let overlaps = if options & 1 != 0 { b.take(count.div_ceil(8))? } else { &[] };
    let boxed = boxes.take(count.div_ceil(32) * 4)?;
    let bit = |map: &[u8], i: usize| map.get(i / 8).is_some_and(|b| b >> (7 - i % 8) & 1 != 0);

    let mut glyf = Vec::with_capacity(t.len() * 5 / 4);
    let mut loca = Vec::with_capacity(count * 4 + 4);
    let mut ends = Vec::new();
    let (mut kinds, mut xs, mut ys) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..count {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        if glyf.len() > MAX {
            return None;
        }
        let n = contours.u16()?;
        let frame = if bit(boxed, i) { Some(boxes.take(8)?) } else { None };
        match n {
            0 if frame.is_some() => return None,
            0 => continue,
            0xFFFF => {
                glyf.extend_from_slice(&[0xFF; 2]);
                glyf.extend_from_slice(frame?);
                if parts(&mut composite, &mut glyf)? {
                    data.short()?;
                }
            }
            n => {
                ends.clear();
                let mut total = 0usize;
                for _ in 0..n {
                    total += points.short()?;
                    // Punkty numeruje się dwoma bajtami.
                    ends.extend_from_slice(&u16::try_from(total.checked_sub(1)?).ok()?.to_be_bytes());
                }
                outline(flags.take(total)?, &mut data, bit(overlaps, i), (&mut kinds, &mut xs, &mut ys)).map(|own| {
                    glyf.extend_from_slice(&n.to_be_bytes());
                    glyf.extend_from_slice(frame.unwrap_or(&own));
                })?;
                data.short()?;
                glyf.extend_from_slice(&ends);
                glyf.extend_from_slice(&[0; 2]);
                for part in [&kinds, &xs, &ys] {
                    glyf.extend_from_slice(part);
                }
            }
        }
        glyf.resize(glyf.len().next_multiple_of(2), 0);
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    glyf.shrink_to_fit();
    Some((glyf, loca))
}

/// Kopiuje składniki glifu złożonego. Zwraca, czy miał instrukcje.
fn parts(src: &mut Bytes, out: &mut Vec<u8>) -> Option<bool> {
    const INSTRUCTIONS: u16 = 0x100;
    let mut hinted = false;
    loop {
        let flags = src.u16()?;
        let scale = if flags & 0x08 != 0 { 2 } else if flags & 0x40 != 0 { 4 } else if flags & 0x80 != 0 { 8 } else { 0 };
        out.extend_from_slice(&(flags & !INSTRUCTIONS).to_be_bytes());
        out.extend_from_slice(src.take(2 + if flags & 1 != 0 { 4 } else { 2 } + scale)?);
        hinted |= flags & INSTRUCTIONS != 0;
        if flags & 0x20 == 0 {
            return Some(hinted);
        }
    }
}

/// Zamienia punkty z zapisu WOFF2 na zapis TrueType. Zwraca prostokąt otaczający glif.
fn outline(flags: &[u8], data: &mut Bytes, overlap: bool, (kinds, xs, ys): (&mut Vec<u8>, &mut Vec<u8>, &mut Vec<u8>)) -> Option<[u8; 8]> {
    kinds.clear();
    xs.clear();
    ys.clear();
    let (mut x, mut y) = (0i32, 0i32);
    let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
    // Ostatnia flaga i liczba jej powtórzeń.
    let mut last = None;
    for (i, &flag) in flags.iter().enumerate() {
        let (dx, dy) = step(flag & 0x7F, data)?;
        (x, y) = (x.wrapping_add(dx), y.wrapping_add(dy));
        lo = (lo.0.min(x), lo.1.min(y));
        hi = (hi.0.max(x), hi.1.max(y));
        let mut kind = (flag >> 7 ^ 1) | if overlap && i == 0 { 0x40 } else { 0 };
        for (d, out, short, same) in [(dx, &mut *xs, 0x02, 0x10), (dy, &mut *ys, 0x04, 0x20)] {
            match d {
                0 => kind |= same,
                -255..=255 => {
                    kind |= short | if d > 0 { same } else { 0 };
                    out.push(d.unsigned_abs() as u8);
                }
                _ => out.extend_from_slice(&(d as i16).to_be_bytes()),
            }
        }
        match &mut last {
            Some((k, n)) if *k == kind && *n < 255 => {
                *n += 1u8;
                let at = kinds.len();
                if *n == 1 {
                    kinds[at - 1] |= 0x08;
                    kinds.push(1);
                } else {
                    kinds[at - 1] = *n;
                }
            }
            _ => {
                kinds.push(kind);
                last = Some((kind, 0));
            }
        }
    }
    let mut frame = [0; 8];
    for (v, out) in [lo.0, lo.1, hi.0, hi.1].into_iter().zip(frame.chunks_mut(2)) {
        out.copy_from_slice(&(v.clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_be_bytes());
    }
    Some(frame)
}

/// Przesunięcie punktu według tabeli trójek z rozdziału 5.2 specyfikacji WOFF2.
fn step(flag: u8, data: &mut Bytes) -> Option<(i32, i32)> {
    let f = flag as i32;
    let mut byte = || data.u8().map(i32::from);
    let sign = |bit: i32, v: i32| if f >> bit & 1 != 0 { v } else { -v };
    Some(match flag {
        0..10 => (0, sign(0, ((f & 14) << 7) + byte()?)),
        10..20 => (sign(0, (((f - 10) & 14) << 7) + byte()?), 0),
        20..84 => {
            let (a, b) = (f - 20, byte()?);
            (sign(0, 1 + (a & 0x30) + (b >> 4)), sign(1, 1 + ((a & 0x0C) << 2) + (b & 15)))
        }
        84..120 => {
            let a = f - 84;
            (sign(0, 1 + (a / 12 << 8) + byte()?), sign(1, 1 + (a % 12 >> 2 << 8) + byte()?))
        }
        120..124 => {
            let (a, b, c) = (byte()?, byte()?, byte()?);
            (sign(0, (a << 4) + (b >> 4)), sign(1, ((b & 15) << 8) + c))
        }
        _ => (sign(0, (byte()? << 8) + byte()?), sign(1, (byte()? << 8) + byte()?)),
    })
}
