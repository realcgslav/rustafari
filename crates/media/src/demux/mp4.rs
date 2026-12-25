//! MP4 and its fragments. The tables of samples stay as the file has them, in runs: two hours of film take about 2 MB
//! instead of the 12 MB a list of samples would.

use super::{Codec, Demux, MAX_PACKET, MAX_TABLE, Micros, Packet, Source, Track, broken, bytes::Bytes, fill, micros, opus_head, piece};
use std::{collections::VecDeque, io, ops::Range};

/// The most samples a single fragment may have.
const MAX_FRAGMENT: usize = 1 << 20;

/// Where the samples of a track are and when they play.
#[derive(Default)]
struct Table {
    count: u32,
    /// Runs of samples: how many and how long each is.
    lengths: Vec<(u32, u32)>,
    /// Runs of samples: how many and how much later than decoded they are shown.
    delays: Vec<(u32, i32)>,
    /// From which chunk on, counted from one, how many samples are in each.
    chunks: Vec<(u32, u32)>,
    /// One size for all, or a list.
    size: u32,
    sizes: Vec<u32>,
    places: Vec<u64>,
    /// Samples where decoding can start, counted from one. `None` means all.
    keys: Option<Vec<u32>>,
}

impl Table {
    fn size_of(&self, i: u32) -> u32 {
        if self.size > 0 { self.size } else { self.sizes.get(i as usize).copied().unwrap_or(0) }
    }

    /// How many samples lie before the chunk, counted from zero.
    fn before(&self, chunk: usize) -> u32 {
        let runs = self.chunks.iter().enumerate().map(|(i, r)| {
            let first = r.0 as usize - 1;
            let last = self.chunks.get(i + 1).map_or(chunk, |n| chunk.min(n.0 as usize - 1));
            last.saturating_sub(first) as u64 * r.1 as u64
        });
        runs.sum::<u64>().min(self.count as u64) as u32
    }

    /// How many samples there are in each chunk of a run.
    fn in_chunk(&self, run: usize) -> u32 {
        self.chunks.get(run).map_or(0, |r| r.1)
    }

    /// The last sample at or before the time `to` where decoding can start.
    fn key_before(&self, to: i64) -> u32 {
        let (mut at, mut time) = (0u32, 0i64);
        for &(n, len) in &self.lengths {
            let span = n as i64 * len as i64;
            if time + span > to {
                at += ((to - time).max(0) / (len as i64).max(1)) as u32;
                break;
            }
            (at, time) = (at.saturating_add(n), time + span);
        }
        let at = at.min(self.count.saturating_sub(1));
        match &self.keys {
            None => at,
            Some(keys) => keys[..keys.partition_point(|&k| k <= at + 1)].last().map_or(0, |k| k.saturating_sub(1)),
        }
    }

    fn is_key(&self, i: u32) -> bool {
        self.keys.as_ref().is_none_or(|k| k.binary_search(&(i + 1)).is_ok())
    }
}

/// A place in a [`Table`].
#[derive(Clone, Default)]
struct Cursor {
    sample: u32,
    time: i64,
    /// The run and how many samples of it are behind.
    length: (usize, u32),
    delay: (usize, u32),
    chunk: usize,
    run: usize,
    /// How many samples of the chunk are behind and where the next one lies.
    inside: u32,
    offset: u64,
}

impl Cursor {
    fn start(t: &Table) -> Cursor {
        Cursor { offset: t.places.first().copied().unwrap_or(0), ..Cursor::default() }
    }

    fn at(t: &Table, sample: u32) -> Cursor {
        let mut c = Cursor { sample, ..Cursor::default() };
        let mut left = sample;
        while let Some(&(n, len)) = t.lengths.get(c.length.0) {
            let n = n.min(left);
            c.time += n as i64 * len as i64;
            left -= n;
            c.length = if left == 0 && n < t.lengths[c.length.0].0 { (c.length.0, n) } else { (c.length.0 + 1, 0) };
            if left == 0 {
                break;
            }
        }
        let mut left = sample;
        while let Some(&(n, _)) = t.delays.get(c.delay.0) {
            if left < n {
                c.delay.1 = left;
                break;
            }
            left -= n;
            c.delay.0 += 1;
        }
        let mut left = sample;
        for (run, &(first, each)) in t.chunks.iter().enumerate() {
            let first = first.saturating_sub(1);
            let last = t.chunks.get(run + 1).map_or(t.places.len() as u32, |n| n.0.saturating_sub(1)).max(first);
            let here = (last - first) as u64 * each as u64;
            if (left as u64) < here {
                c.run = run;
                c.chunk = (first + left / each) as usize;
                c.inside = left % each;
                break;
            }
            left -= here as u32;
            (c.run, c.chunk) = (run, usize::MAX);
        }
        let start = t.places.get(c.chunk).copied().unwrap_or(0);
        c.offset = (sample - c.inside..sample).fold(start, |o, i| o.saturating_add(t.size_of(i) as u64));
        c
    }

    fn length(&self, t: &Table) -> i64 {
        t.lengths.get(self.length.0).map_or(0, |r| r.1 as i64)
    }

    fn shown(&self, t: &Table) -> i64 {
        self.time + t.delays.get(self.delay.0).map_or(0, |r| r.1 as i64)
    }

    fn ends(&self, t: &Table) -> bool {
        self.sample >= t.count || self.chunk >= t.places.len()
    }

    fn advance(&mut self, t: &Table) {
        self.time += self.length(t);
        let step = |at: &mut (usize, u32), n: u32| {
            at.1 += 1;
            if at.1 >= n {
                *at = (at.0 + 1, 0);
            }
        };
        let (n, m) = (t.lengths.get(self.length.0).map_or(0, |r| r.0), t.delays.get(self.delay.0).map_or(0, |r| r.0));
        step(&mut self.length, n);
        step(&mut self.delay, m);
        self.offset = self.offset.saturating_add(t.size_of(self.sample) as u64);
        self.sample += 1;
        self.inside += 1;
        if self.inside >= t.in_chunk(self.run) {
            self.inside = 0;
            self.chunk += 1;
            if t.chunks.get(self.run + 1).is_some_and(|r| r.0 as usize <= self.chunk + 1) {
                self.run += 1;
            }
            self.offset = t.places.get(self.chunk).copied().unwrap_or(0);
        }
    }
}

/// What a fragment doesn't repeat for every sample.
#[derive(Clone, Copy, Default)]
struct Defaults {
    length: u32,
    size: u32,
    flags: u32,
}

struct Lane {
    id: u32,
    scale: u32,
    /// What is subtracted from the times in the file, because an edit starts later or earlier.
    shift: i64,
    table: Table,
    cursor: Cursor,
    defaults: Defaults,
    /// Where the next fragment without a time of its own starts.
    next: i64,
    on: bool,
}

struct Sample {
    lane: usize,
    offset: u64,
    size: u32,
    time: i64,
    shown: i64,
    length: u32,
    key: bool,
}

/// A sample of a fragment that comes in pieces: where its bytes will be, and its packet without them.
pub(super) struct Listed {
    pub offset: u64,
    pub size: u64,
    pub order: Micros,
    pub packet: Packet,
}

/// Places from which a fragmented file can be read.
#[derive(Clone, Copy, Debug)]
struct Entry {
    time: Micros,
    offset: u64,
}

pub struct Mp4 {
    tracks: Vec<Track>,
    lanes: Vec<Lane>,
    duration: Option<Micros>,
    /// In a fragmented file: where the next box is and the samples of the last fragment.
    fragments: Option<u64>,
    first: u64,
    queue: VecDeque<Sample>,
    index: Vec<Entry>,
}

/// The name of the box at `at`, where its content starts, and where it ends.
pub(super) fn header(s: &mut dyn Source, at: u64) -> io::Result<Option<([u8; 4], u64, u64)>> {
    let mut b = [0; 16];
    let n = fill(s, at, &mut b)?;
    if n < 8 {
        return Ok(None);
    }
    let name = [b[4], b[5], b[6], b[7]];
    let size = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64;
    let (from, len) = match size {
        0 => (8, s.size().map_or(u64::MAX - at, |all| all.saturating_sub(at))),
        1 if n == 16 => (16, u64::from_be_bytes(b[8..].try_into().unwrap())),
        _ => (8, size),
    };
    let end = at.checked_add(len).filter(|_| len >= from).ok_or_else(|| broken("a box shorter than its header"))?;
    Ok(Some((name, at + from, end)))
}

impl Mp4 {
    fn empty(first: u64) -> Mp4 {
        Mp4 { tracks: vec![], lanes: vec![], duration: None, fragments: None, first, queue: VecDeque::new(), index: vec![] }
    }

    /// A fragmented file known only from its tables.
    pub(super) fn from_tables(moov: &[u8]) -> Option<Mp4> {
        let mut m = Mp4::empty(0);
        m.read_moov(moov)?;
        (!m.tracks.is_empty()).then_some(m)
    }

    pub(super) fn known(&self) -> &[Track] {
        &self.tracks
    }

    pub(super) fn length(&self) -> Option<Micros> {
        self.duration
    }

    /// The samples of a fragment that starts at the place `at`.
    pub(super) fn list(&mut self, moof: &[u8], at: u64) -> Option<Vec<Listed>> {
        let list = self.read_moof(moof, at)?;
        let one = |x: Sample| Listed {
            offset: x.offset,
            size: x.size as u64,
            order: self.at(x.lane, x.time),
            packet: Packet { track: x.lane, time: self.at(x.lane, x.shown), length: self.at(x.lane, x.shown.saturating_add(x.length as i64)) - self.at(x.lane, x.shown), key: x.key || !self.tracks[x.lane].codec.is_video(), data: vec![] },
        };
        Some(list.into_iter().map(one).collect())
    }

    pub fn open(s: &mut dyn Source) -> io::Result<Mp4> {
        let mut at = 0;
        // Files made for the web have the tables first. In others they are behind the data, which one jump passes over.
        let (moov, end) = loop {
            let Some((name, from, end)) = header(s, at)? else { return Err(broken("no tables in the file")) };
            if name == *b"moov" {
                break (piece(s, from, end - from, MAX_TABLE)?, end);
            }
            at = end;
        };
        let mut m = Mp4::empty(end);
        m.read_moov(&moov).ok_or_else(|| broken("damaged tables"))?;
        if m.fragments.is_some() {
            m.fragments = Some(end);
            // A file without an index still plays, only without knowing its length.
            _ = m.find_index(s, end);
        }
        Ok(m)
    }

    fn read_moov(&mut self, moov: &[u8]) -> Option<()> {
        let mut all = Bytes(moov);
        let mut extends = None;
        let (mut scale, mut total) = (1, 0);
        while let Some((name, mut b)) = all.mp4_box() {
            match &name {
                b"mvhd" => {
                    let long = b.full()?.0 == 1;
                    b.skip(if long { 16 } else { 8 })?;
                    scale = b.u32()?;
                    total = b.wide(long)?;
                }
                // A track we can't read is left out, the rest plays.
                b"trak" => _ = self.read_trak(b, scale),
                b"mvex" => extends = Some(b),
                _ => {}
            }
        }
        if let Some(mut b) = extends {
            self.fragments = Some(0);
            while let Some((name, mut b)) = b.mp4_box() {
                let version = b.full()?.0;
                if name == *b"mehd" && total == 0 {
                    // The whole length, when the header only knows its own.
                    total = if version == 1 { b.u64()? } else { b.u32()? as u64 };
                } else if name == *b"trex" {
                    let id = b.u32()?;
                    b.skip(4)?;
                    let d = Defaults { length: b.u32()?, size: b.u32()?, flags: b.u32()? };
                    self.lanes.iter_mut().filter(|l| l.id == id).for_each(|l| l.defaults = d);
                }
            }
        }
        if total > 0 && total < u32::MAX as u64 * 1000 {
            self.duration = Some(micros(total as i64, scale));
        }
        Some(())
    }

    fn read_trak(&mut self, trak: Bytes, movie: u32) -> Option<()> {
        let mut head = trak.find(b"tkhd")?;
        let long = head.full()?.0 == 1;
        head.skip(if long { 16 } else { 8 })?;
        let id = head.u32()?;
        head.skip(if long { 12 } else { 8 } + 16)?;
        let turn = matrix(&mut head)?;
        let mdia = trak.find(b"mdia")?;
        let mut mdhd = mdia.find(b"mdhd")?;
        let long = mdhd.full()?.0 == 1;
        mdhd.skip(if long { 16 } else { 8 })?;
        let scale = mdhd.u32()?.max(1);
        let stbl = mdia.find(b"minf")?.find(b"stbl")?;
        let mut stsd = stbl.find(b"stsd")?;
        stsd.skip(8)?;
        let (name, entry) = stsd.mp4_box()?;
        let mut track = describe(&name, entry)?;
        track.turn = turn;
        let table = read_table(stbl).unwrap_or_default();
        let mut shift = 0;
        if let Some(mut b) = trak.find(b"edts").and_then(|e| e.find(b"elst")) {
            let long = b.full()?.0 == 1;
            // Only the first real edit counts: empty ones before it delay the track.
            for _ in 0..b.u32()? {
                let len = b.wide(long)?;
                let start = if long { b.u64()? as i64 } else { b.u32()? as i32 as i64 };
                b.skip(4)?;
                if start < 0 {
                    shift -= (len as i128 * scale as i128 / movie.max(1) as i128) as i64;
                } else {
                    shift = shift.saturating_add(start);
                    break;
                }
            }
        }
        let cursor = Cursor::start(&table);
        self.lanes.push(Lane { id, scale, shift, table, cursor, defaults: Defaults::default(), next: 0, on: true });
        self.tracks.push(track);
        Some(())
    }

    /// Looks for the places from which a fragmented file can be read: `sidx` at the start or `mfra` at the end.
    fn find_index(&mut self, s: &mut dyn Source, end: u64) -> io::Result<()> {
        if let Some((name, from, end)) = header(s, end)?
            && name == *b"sidx"
        {
            let b = piece(s, from, end - from, MAX_TABLE)?;
            if let Some(total) = self.read_sidx(&b, end) {
                self.duration = self.duration.or(Some(total));
            }
        } else if let Some(all) = s.size().filter(|n| *n > 16) {
            let tail = piece(s, all - 16, 16, 16)?;
            if tail[4..8] == *b"mfro" {
                let len = u32::from_be_bytes(tail[12..].try_into().unwrap()) as u64;
                if let Some((name, from, end)) = header(s, all.saturating_sub(len))?
                    && name == *b"mfra"
                {
                    let b = piece(s, from, end - from, MAX_TABLE)?;
                    self.read_mfra(&b);
                }
            }
        }
        if self.duration.is_none()
            && let Some(last) = self.index.last().copied()
        {
            // The last fragment says when the file ends.
            let found = self.fragment(s, last.offset)?.map(|f| f.0).unwrap_or_default();
            self.duration = found.iter().map(|x| self.at(x.lane, x.shown + x.length as i64)).max();
            self.lanes.iter_mut().for_each(|l| l.next = 0);
        }
        Ok(())
    }

    fn read_sidx(&mut self, b: &[u8], end: u64) -> Option<Micros> {
        let mut b = Bytes(b);
        let long = b.full()?.0 == 1;
        b.skip(4)?;
        let scale = b.u32()?;
        let (mut time, first) = (b.wide(long)? as i64, b.wide(long)?);
        let mut offset = end.checked_add(first)?;
        b.skip(2)?;
        for _ in 0..b.u16()? {
            let size = b.u32()?;
            let length = b.u32()?;
            b.skip(4)?;
            self.index.push(Entry { time: micros(time, scale), offset });
            time = time.checked_add(length as i64)?;
            offset = offset.checked_add(size as u64 & 0x7FFF_FFFF)?;
        }
        Some(micros(time, scale))
    }

    fn read_mfra(&mut self, b: &[u8]) -> Option<()> {
        let mut tfra = Bytes(b).find(b"tfra")?;
        let long = tfra.full()?.0 == 1;
        let id = tfra.u32()?;
        let lane = self.lanes.iter().position(|l| l.id == id)?;
        let sizes = tfra.u32()?;
        let extra: u32 = (0..3).map(|i| (sizes >> (i * 2) & 3) + 1).sum();
        for _ in 0..tfra.u32()? {
            let time = tfra.wide(long)? as i64;
            let offset = tfra.wide(long)?;
            tfra.skip(extra as usize)?;
            let entry = Entry { time: self.at(lane, time), offset };
            if self.index.last().is_none_or(|l| l.offset < offset) {
                self.index.push(entry);
            }
        }
        Some(())
    }

    /// A time from the file in microseconds of the film.
    fn at(&self, lane: usize, time: i64) -> Micros {
        let l = &self.lanes[lane];
        micros(time.saturating_sub(l.shift), l.scale)
    }

    /// The samples of the first fragment at or after `at`, and where to look for the next one.
    fn fragment(&mut self, s: &mut dyn Source, mut at: u64) -> io::Result<Option<(Vec<Sample>, u64)>> {
        loop {
            let Some((name, from, end)) = header(s, at)? else { return Ok(None) };
            if name == *b"moof" {
                let b = piece(s, from, end - from, MAX_TABLE)?;
                let list = self.read_moof(&b, at).ok_or_else(|| broken("a damaged fragment"))?;
                return Ok(Some((list, end)));
            }
            at = end;
        }
    }

    fn read_moof(&mut self, moof: &[u8], start: u64) -> Option<Vec<Sample>> {
        let mut out = Vec::new();
        let mut all = Bytes(moof);
        // Without a place of its own, data follows that of the previous track.
        let mut behind = start;
        while let Some((name, traf)) = all.mp4_box() {
            if name != *b"traf" {
                continue;
            }
            let mut b = traf.find(b"tfhd")?;
            let flags = b.full()?.1;
            let id = b.u32()?;
            let mut base = if flags & 0x2_0000 != 0 { start } else { behind };
            if flags & 1 != 0 {
                base = b.u64()?;
            }
            if flags & 2 != 0 {
                b.skip(4)?;
            }
            let Some(lane) = self.lanes.iter().position(|l| l.id == id) else { continue };
            let mut d = self.lanes[lane].defaults;
            for (bit, v) in [(8, &mut d.length), (16, &mut d.size), (32, &mut d.flags)] {
                if flags & bit != 0 {
                    *v = b.u32()?;
                }
            }
            let mut time = self.lanes[lane].next;
            if let Some(mut b) = traf.find(b"tfdt") {
                let long = b.full()?.0 == 1;
                time = i64::try_from(b.wide(long)?).ok()?;
            }
            let mut offset = base;
            let mut runs = traf;
            while let Some((name, mut b)) = runs.mp4_box() {
                if name != *b"trun" {
                    continue;
                }
                let (version, flags) = b.full()?;
                let n = b.u32()?;
                if flags & 1 != 0 {
                    offset = base.checked_add_signed(b.u32()? as i32 as i64)?;
                }
                let first = if flags & 4 != 0 { Some(b.u32()?) } else { None };
                for i in 0..n {
                    let mut one = d;
                    let mut delay = 0;
                    if flags & 0x100 != 0 {
                        one.length = b.u32()?;
                    }
                    if flags & 0x200 != 0 {
                        one.size = b.u32()?;
                    }
                    if flags & 0x400 != 0 {
                        one.flags = b.u32()?;
                    } else if i == 0 && let Some(f) = first {
                        one.flags = f;
                    }
                    if flags & 0x800 != 0 {
                        let v = b.u32()?;
                        delay = if version == 0 { v as i64 } else { v as i32 as i64 };
                    }
                    if out.len() >= MAX_FRAGMENT {
                        return None;
                    }
                    out.push(Sample { lane, offset, size: one.size, time, shown: time.checked_add(delay)?, length: one.length, key: one.flags & 0x1_0000 == 0 });
                    offset = offset.checked_add(one.size as u64)?;
                    time = time.checked_add(one.length as i64)?;
                }
            }
            behind = offset;
            self.lanes[lane].next = time;
        }
        Some(out)
    }

    /// When a fragment starts to be of use: with its first picture, or without pictures with its first sound.
    fn starts<'a>(&self, samples: impl Iterator<Item = &'a Sample>) -> Micros {
        let first = samples.filter(|x| self.lanes[x.lane].on).map(|x| (!self.tracks[x.lane].codec.is_video(), self.at(x.lane, x.shown))).min();
        first.map_or(Micros::MAX, |f| f.1)
    }

    /// Puts the samples of the next fragment in the queue. Returns whether there was one.
    fn load(&mut self, s: &mut dyn Source, at: u64) -> io::Result<bool> {
        let Some((mut list, next)) = self.fragment(s, at)? else { return Ok(false) };
        list.retain(|x| self.lanes[x.lane].on);
        list.sort_by_key(|x| self.at(x.lane, x.time));
        self.queue = list.into();
        self.fragments = Some(next);
        Ok(true)
    }

    fn packet(&self, s: &mut dyn Source, x: Sample) -> io::Result<Packet> {
        let l = &self.lanes[x.lane];
        let data = piece(s, x.offset, x.size as u64, MAX_PACKET)?;
        Ok(Packet { track: x.lane, time: self.at(x.lane, x.shown), length: micros(x.length as i64, l.scale), key: x.key, data })
    }
}

impl Demux for Mp4 {
    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn duration(&self) -> Option<Micros> {
        self.duration
    }

    fn select(&mut self, tracks: &[usize]) {
        self.lanes.iter_mut().enumerate().for_each(|(i, l)| l.on = tracks.contains(&i));
        let lanes = &self.lanes;
        self.queue.retain(|x| lanes[x.lane].on);
    }

    fn next(&mut self, s: &mut dyn Source) -> io::Result<Option<Packet>> {
        if let Some(at) = self.fragments {
            let mut at = at;
            while self.queue.is_empty() {
                if !self.load(s, at)? {
                    return Ok(None);
                }
                at = self.fragments.unwrap_or(at);
            }
            let x = self.queue.pop_front().unwrap();
            return self.packet(s, x).map(Some);
        }
        // In the order of time, even when the file keeps all the sound behind all the pictures.
        let due = |i: &usize| self.at(*i, self.lanes[*i].cursor.time);
        let Some(i) = (0..self.lanes.len()).filter(|&i| self.lanes[i].on && !self.lanes[i].cursor.ends(&self.lanes[i].table)).min_by_key(due) else { return Ok(None) };
        let Lane { table, cursor, .. } = &mut self.lanes[i];
        let x = Sample { lane: i, offset: cursor.offset, size: table.size_of(cursor.sample), time: cursor.time, shown: cursor.shown(table), length: cursor.length(table) as u32, key: table.is_key(cursor.sample) };
        cursor.advance(table);
        self.packet(s, x).map(Some)
    }

    fn seek(&mut self, s: &mut dyn Source, to: Micros) -> io::Result<()> {
        if self.fragments.is_some() {
            self.lanes.iter_mut().for_each(|l| l.next = 0);
            let mut known = self.index.partition_point(|e| e.time <= to);
            let mut at;
            // An index may tell when decoding starts, and the first picture is shown a little later.
            loop {
                known = known.saturating_sub(1);
                at = self.index.get(known).map_or(self.first, |e| e.offset);
                self.queue.clear();
                if !self.load(s, at)? || known == 0 || self.starts(self.queue.iter()) <= to {
                    break;
                }
            }
            // Without a complete index the fragments before the place have to be passed one by one.
            while !self.queue.is_empty() {
                let next = self.fragments.unwrap_or(at);
                if self.fragment(s, next)?.is_none_or(|f| self.starts(f.0.iter()) > to) {
                    break;
                }
                self.load(s, next)?;
                at = next;
            }
            // `fragment` has looked one further, which only matters for files without times.
            return Ok(());
        }
        let ticks = |l: &Lane, t: Micros| (t.max(0) as i128 * l.scale as i128 / 1_000_000) as i64 + l.shift;
        // The picture can only start at a key frame, and the sound follows it there.
        let mut start = to;
        for pass in [true, false] {
            for i in 0..self.lanes.len() {
                let l = &self.lanes[i];
                if !l.on || self.tracks[i].codec.is_video() != pass {
                    continue;
                }
                let key = l.table.key_before(ticks(l, start));
                let c = Cursor::at(&l.table, key);
                if pass {
                    start = start.min(self.at(i, c.time));
                }
                self.lanes[i].cursor = c;
            }
        }
        Ok(())
    }

    fn times(&self, parts: &[Range<u64>], size: Option<u64>) -> Vec<Range<Micros>> {
        let whole = |r: Range<Micros>| if r.start < 0 { 0..r.end } else { r };
        let end = self.duration.unwrap_or(0);
        if self.fragments.is_some() {
            let at = |b: u64| self.index[..self.index.partition_point(|e| e.offset <= b)].last().map_or(0, |e| e.time);
            let last = |b: u64| if size.is_some_and(|s| b >= s) { end } else { at(b) };
            return parts.iter().map(|p| at(p.start)..last(p.end)).filter(|r| r.start < r.end).map(whole).collect();
        }
        // The picture takes most of the bytes, so its chunks say where a time lies.
        let Some(i) = (0..self.lanes.len()).filter(|&i| self.lanes[i].on).max_by_key(|&i| self.tracks[i].codec.is_video()) else { return vec![] };
        let t = &self.lanes[i].table;
        let time = |chunk: usize| self.at(i, Cursor::at(t, t.before(chunk)).time);
        let find = |b: u64| t.places.partition_point(|&p| p < b);
        parts
            .iter()
            .map(|p| {
                let to = find(p.end);
                // The last chunk that starts in the part may not have come whole.
                let until = if size.is_some_and(|s| p.end >= s) { end } else if to == 0 { 0 } else { time(to - 1) };
                (if p.start == 0 { 0 } else { time(find(p.start)) })..until
            })
            .filter(|r| r.start < r.end)
            .map(whole)
            .collect()
    }
}

/// Quarter turns from the matrix of a track.
fn matrix(b: &mut Bytes) -> Option<u8> {
    let mut m = [0i32; 9];
    for v in &mut m {
        *v = b.u32()? as i32;
    }
    Some(match (m[0].signum(), m[1].signum(), m[3].signum(), m[4].signum()) {
        (0, 1, -1, 0) => 1,
        (-1, 0, 0, -1) => 2,
        (0, -1, 1, 0) => 3,
        _ => 0,
    })
}

fn read_table(stbl: Bytes) -> Option<Table> {
    let mut t = Table::default();
    // The number of entries is only a promise, so the lists grow with the bytes there really are.
    let list = |name: &[u8; 4]| {
        let mut b = stbl.find(name)?;
        let v = b.full()?.0;
        Some((v, b))
    };
    let pairs = |name: &[u8; 4]| {
        let (_, mut b) = list(name)?;
        let n = b.u32()?;
        Some((0..n).map_while(|_| Some((b.u32()?, b.u32()?))).collect::<Vec<_>>())
    };
    t.lengths = pairs(b"stts")?;
    t.delays = pairs(b"ctts").unwrap_or_default().into_iter().map(|(n, d)| (n, d as i32)).collect();
    let (_, mut b) = list(b"stsc")?;
    let n = b.u32()?;
    t.chunks = (0..n).map_while(|_| Some((b.u32()?, b.u32()?, b.u32()?))).map(|r| (r.0, r.1)).filter(|r| r.0 > 0 && r.1 > 0).collect();
    if !t.chunks.is_sorted_by(|a, b| a.0 < b.0) {
        return None;
    }
    if let Some((_, mut b)) = list(b"stsz") {
        t.size = b.u32()?;
        t.count = b.u32()?;
        if t.size == 0 {
            t.sizes = (0..t.count).map_while(|_| b.u32()).collect();
            t.count = t.sizes.len() as u32;
        }
    } else {
        let (_, mut b) = list(b"stz2")?;
        let bits = b.u32()? & 255;
        let n = b.u32()? as usize;
        t.sizes = match bits {
            16 => (0..n).map_while(|_| b.u16().map(u32::from)).collect(),
            8 => b.0.iter().take(n).map(|v| *v as u32).collect(),
            _ => b.0.iter().flat_map(|v| [*v as u32 >> 4, *v as u32 & 15]).take(n).collect(),
        };
        t.count = t.sizes.len() as u32;
    }
    t.places = match list(b"stco") {
        Some((_, mut b)) => {
            let n = b.u32()?;
            (0..n).map_while(|_| b.u32().map(u64::from)).collect()
        }
        None => {
            let (_, mut b) = list(b"co64")?;
            let n = b.u32()?;
            (0..n).map_while(|_| b.u64()).collect()
        }
    };
    if let Some((_, mut b)) = list(b"stss") {
        let n = b.u32()?;
        t.keys = Some((0..n).map_while(|_| b.u32()).collect()).filter(|k: &Vec<u32>| k.is_sorted());
    }
    Some(t)
}

/// A track from its description in `stsd`.
fn describe(name: &[u8; 4], mut b: Bytes) -> Option<Track> {
    b.skip(8)?;
    match name {
        b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"vp08" | b"vp09" | b"av01" => {
            b.skip(16)?;
            let (w, h) = (b.u16()? as u32, b.u16()? as u32);
            b.skip(50)?;
            let (codec, setup) = match name {
                b"avc1" | b"avc3" => (Codec::H264, Some(b"avcC")),
                b"hvc1" | b"hev1" => (Codec::Hevc, Some(b"hvcC")),
                b"av01" => (Codec::Av1, Some(b"av1C")),
                b"vp08" => (Codec::Vp8, None),
                _ => (Codec::Vp9, None),
            };
            let mut t = Track::new(codec);
            if let Some(name) = setup {
                t.setup = b.find(name)?.0.to_vec();
            }
            t.size = (w, h);
            // Pixels that aren't square: the picture gets wider or narrower.
            if let Some(mut p) = b.find(b"pasp")
                && let (Some(x), Some(y)) = (p.u32(), p.u32())
                && x > 0
                && y > 0
            {
                t.size.0 = (w as u64 * x as u64 / y as u64).clamp(1, 1 << 16) as u32;
            }
            Some(t)
        }
        b"mp4a" | b"Opus" | b"fLaC" | b".mp3" => {
            let version = b.u16()?;
            b.skip(6)?;
            let channels = b.u16()?;
            b.skip(6)?;
            let rate = b.u32()? >> 16;
            // QuickTime puts more numbers here.
            b.skip([0, 16, 36].get(version as usize).copied().unwrap_or(0))?;
            let mut t = match name {
                b"mp4a" => {
                    let esds = b.find(b"esds").or_else(|| b.find(b"wave")?.find(b"esds"))?;
                    let (kind, setup) = descriptor(esds)?;
                    let mut t = Track::new(match kind {
                        0x40 | 0x66..=0x68 => Codec::Aac,
                        0x69 | 0x6B => Codec::Mp3,
                        _ => return None,
                    });
                    t.setup = setup;
                    t
                }
                b"Opus" => {
                    let mut d = b.find(b"dOps")?;
                    d.skip(1)?;
                    let (channels, skip, rate, gain) = (d.u8()?, d.u16()?, d.u32()?, d.u16()? as i16);
                    let mut t = Track::new(Codec::Opus);
                    t.setup = opus_head(channels, skip, rate, gain, d.0);
                    t
                }
                b"fLaC" => {
                    let mut d = b.find(b"dfLa")?;
                    d.skip(8)?;
                    let mut t = Track::new(Codec::Flac);
                    t.setup = d.take(34)?.to_vec();
                    t
                }
                _ => Track::new(Codec::Mp3),
            };
            (t.rate, t.channels) = (rate, channels);
            Some(t)
        }
        _ => None,
    }
}

/// The kind of sound and the setup of its decoder from `esds`.
fn descriptor(mut b: Bytes) -> Option<(u8, Vec<u8>)> {
    fn next<'a>(b: &mut Bytes<'a>) -> Option<(u8, Bytes<'a>)> {
        let tag = b.u8()?;
        let mut len = 0usize;
        for _ in 0..4 {
            let v = b.u8()?;
            len = len << 7 | (v & 127) as usize;
            if v & 128 == 0 {
                break;
            }
        }
        Some((tag, Bytes(b.take(len.min(b.0.len()))?)))
    }
    b.full()?;
    let (3, mut es) = next(&mut b)? else { return None };
    es.skip(2)?;
    let flags = es.u8()?;
    if flags & 0x80 != 0 {
        es.skip(2)?;
    }
    if flags & 0x40 != 0 {
        let n = es.u8()?;
        es.skip(n as usize)?;
    }
    if flags & 0x20 != 0 {
        es.skip(2)?;
    }
    let (4, mut config) = next(&mut es)? else { return None };
    let kind = config.u8()?;
    config.skip(12)?;
    let setup = next(&mut config).filter(|d| d.0 == 5).map(|d| d.1.0.to_vec()).unwrap_or_default();
    Some((kind, setup))
}
