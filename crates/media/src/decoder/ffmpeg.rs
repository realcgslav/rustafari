//! The system's FFmpeg, loaded while the program runs. All foreign code is called from here, and only in the decoder's process.
//!
//! Every version of FFmpeg lays its structures out differently. We use:
//! - functions, and settings by name (`av_opt_*`), which don't depend on the layout;
//! - the fields at the start of `AVFrame`, `AVPacket` and `AVCodecParameters`, whose places haven't changed from
//!   version 4 to 9. [`Ffmpeg::load`] checks each of them on a real object before it trusts them;
//! - the time of a frame, whose place does change. It is found in a fresh frame, where it is the first field that
//!   holds "no time".
//!
//! Safety, for the whole module: pointers come from FFmpeg's own allocators and are freed once, by `Drop`. Slices made
//! from them live no longer than the borrow of the object they come from. Nothing here is `Sync`, and a decoder moves
//! between threads only as a whole.

use super::{
    paint::{Colours, Painter, Plane},
    wire::Planar,
};
use crate::demux::{Codec, Micros};
use std::{
    cell::Cell,
    ffi::{CStr, CString, c_char, c_int, c_void},
    mem::transmute_copy,
    ptr::{null, null_mut},
    sync::Arc,
};

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

type Ptr = *mut c_void;

/// Versions of libavcodec, libavutil and libswscale that belong together, from the newest: FFmpeg 9 to 4.
const VERSIONS: [(u32, u32, u32); 6] = [(63, 61, 10), (62, 60, 9), (61, 59, 8), (60, 58, 7), (59, 57, 6), (58, 56, 5)];
const NO_TIME: i64 = i64::MIN;
const AGAIN: c_int = -11;

macro_rules! functions {
    ($($library:ident { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)* })*) => {
        /// The functions we call, under their own names.
        #[allow(non_snake_case)]
        struct Table { $($($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*)* }

        impl Table {
            #[allow(non_snake_case)]
            fn load($($library: Ptr),*) -> Option<Table> {
                $($(
                    // SAFETY: the library is open and the name ends with a zero.
                    let $name = unsafe { dlsym($library, concat!(stringify!($name), "\0").as_ptr().cast()) };
                    if $name.is_null() {
                        return None;
                    }
                )*)*
                // SAFETY: these are the types from FFmpeg's headers, the same in all the versions above.
                Some(unsafe { Table { $($($name: transmute_copy(&$name),)*)* } })
            }
        }
    };
}

functions! {
    codec {
        avcodec_version: fn() -> u32;
        avcodec_find_decoder_by_name: fn(*const c_char) -> Ptr;
        avcodec_alloc_context3: fn(Ptr) -> Ptr;
        avcodec_free_context: fn(*mut Ptr);
        avcodec_open2: fn(Ptr, Ptr, *mut Ptr) -> c_int;
        avcodec_send_packet: fn(Ptr, Ptr) -> c_int;
        avcodec_receive_frame: fn(Ptr, Ptr) -> c_int;
        avcodec_flush_buffers: fn(Ptr);
        avcodec_parameters_alloc: fn() -> Ptr;
        avcodec_parameters_free: fn(*mut Ptr);
        avcodec_parameters_from_context: fn(Ptr, Ptr) -> c_int;
        avcodec_parameters_to_context: fn(Ptr, Ptr) -> c_int;
        av_packet_alloc: fn() -> Ptr;
        av_packet_free: fn(*mut Ptr);
        av_packet_unref: fn(Ptr);
        av_new_packet: fn(Ptr, c_int) -> c_int;
    }
    util {
        av_frame_alloc: fn() -> Ptr;
        av_frame_free: fn(*mut Ptr);
        av_mallocz: fn(usize) -> Ptr;
        av_opt_set_int: fn(Ptr, *const c_char, i64, c_int) -> c_int;
        av_opt_set: fn(Ptr, *const c_char, *const c_char, c_int) -> c_int;
        av_opt_get_int: fn(Ptr, *const c_char, c_int, *mut i64) -> c_int;
        av_get_sample_fmt_name: fn(c_int) -> *const c_char;
        av_get_pix_fmt: fn(*const c_char) -> c_int;
        av_log_set_level: fn(c_int);
    }
    scale {
        sws_getCachedContext: fn(Ptr, c_int, c_int, c_int, c_int, c_int, c_int, c_int, Ptr, Ptr, *const f64) -> Ptr;
        sws_getCoefficients: fn(c_int) -> *const c_int;
        sws_setColorspaceDetails: fn(Ptr, *const c_int, c_int, *const c_int, c_int, c_int, c_int, c_int) -> c_int;
        sws_scale: fn(Ptr, *const *const u8, *const c_int, c_int, c_int, *const *mut u8, *const c_int) -> c_int;
        sws_freeContext: fn(Ptr);
    }
}

/// The start of `AVFrame`.
#[repr(C)]
struct RawFrame {
    data: [*mut u8; 8],
    stride: [c_int; 8],
    extended: *mut *mut u8,
    width: c_int,
    height: c_int,
    samples: c_int,
    format: c_int,
}

/// The start of `AVPacket`.
#[repr(C)]
struct RawPacket {
    buf: Ptr,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
}

/// The start of `AVCodecParameters`.
#[repr(C)]
struct RawSetup {
    kind: c_int,
    id: c_int,
    tag: u32,
    extra: *mut u8,
    extra_size: c_int,
}

pub struct Ffmpeg {
    f: Table,
    /// Where in a frame its time is.
    time_at: usize,
    bgra: c_int,
    /// Formats with three planes: their numbers, bits of a sample, and how many pixels share a colour across and down.
    planar: Vec<(c_int, u32, (usize, usize))>,
}

/// The names of decoders to try, from the best.
fn names(c: Codec) -> &'static [&'static CStr] {
    match c {
        Codec::H264 => &[c"h264"],
        Codec::Hevc => &[c"hevc"],
        Codec::Vp8 => &[c"vp8", c"libvpx"],
        Codec::Vp9 => &[c"vp9", c"libvpx-vp9"],
        Codec::Av1 => &[c"libdav1d", c"libaom-av1"],
        Codec::Aac => &[c"aac", c"libfdk_aac"],
        Codec::Mp3 => &[c"mp3float", c"mp3"],
        Codec::Opus => &[c"opus", c"libopus"],
        Codec::Vorbis => &[c"vorbis", c"libvorbis"],
        Codec::Flac => &[c"flac"],
        Codec::Pcm(_) => &[],
    }
}

impl Ffmpeg {
    pub fn load() -> Option<Arc<Ffmpeg>> {
        let open = |name: &str, version: u32| {
            let name = CString::new(format!("lib{name}.so.{version}")).unwrap();
            // SAFETY: the name ends with a zero. 1 is RTLD_LAZY.
            let library = unsafe { dlopen(name.as_ptr(), 1) };
            (!library.is_null()).then_some(library)
        };
        let f = VERSIONS.iter().find_map(|&(codec, util, scale)| {
            let t = Table::load(open("avcodec", codec)?, open("avutil", util)?, open("swscale", scale)?)?;
            // SAFETY: takes nothing.
            (unsafe { (t.avcodec_version)() } >> 16 == codec).then_some(t)
        })?;
        // SAFETY: only fresh objects are looked at, far within their sizes, and they are freed here.
        unsafe {
            (f.av_log_set_level)(-8);
            let mut frame = (f.av_frame_alloc)();
            let mut packet = (f.av_packet_alloc)();
            if frame.is_null() || packet.is_null() {
                return None;
            }
            let raw = &*frame.cast::<RawFrame>();
            let fresh = raw.data.iter().all(|d| d.is_null()) && (raw.width, raw.height, raw.samples, raw.format) == (0, 0, 0, -1);
            let from = size_of::<RawFrame>();
            let time_at = (from..from + 64).step_by(8).find(|&at| frame.cast::<u8>().add(at).cast::<i64>().read() == NO_TIME);
            let packed = (f.av_new_packet)(packet, 1234) == 0 && {
                let raw = &*packet.cast::<RawPacket>();
                (raw.pts, raw.dts, raw.size) == (NO_TIME, NO_TIME, 1234) && !raw.data.is_null()
            };
            (f.av_frame_free)(&mut frame);
            (f.av_packet_free)(&mut packet);
            let bgra = (f.av_get_pix_fmt)(c"bgra".as_ptr());
            let mut planar = vec![];
            for (kind, share) in [("420", (2, 2)), ("422", (2, 1)), ("440", (1, 2)), ("444", (1, 1))] {
                for (name, bits) in [("yuv", 8), ("yuvj", 8), ("yuv", 10), ("yuv", 12)] {
                    let name = CString::new(format!("{name}{kind}p{}", if bits > 8 { format!("{bits}le") } else { String::new() })).unwrap();
                    planar.push(((f.av_get_pix_fmt)(name.as_ptr()), bits, share));
                }
            }
            planar.retain(|p| p.0 >= 0);
            (fresh && packed && bgra >= 0).then(|| Arc::new(Ffmpeg { time_at: time_at.unwrap_or(0), f, bgra, planar })).filter(|x| x.time_at > 0)
        }
    }

    /// The codecs it can decode, a bit for each.
    pub fn codecs(&self) -> u32 {
        // SAFETY: the names end with a zero.
        let has = |c: Codec| names(c).iter().any(|n| unsafe { !(self.f.avcodec_find_decoder_by_name)(n.as_ptr()).is_null() });
        Codec::ALL.iter().filter(|c| has(**c)).map(|c| 1 << super::wire::number(*c)).sum()
    }
}

pub struct Decoder {
    lib: Arc<Ffmpeg>,
    context: Ptr,
    packet: Ptr,
    frame: Ptr,
    scaler: Ptr,
    painter: Painter,
    hurries: Cell<bool>,
}

// SAFETY: FFmpeg's objects may be used from any thread, one at a time, which `&mut` guarantees.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn open(lib: &Arc<Ffmpeg>, codec: Codec, setup: &[u8], threads: usize) -> Result<Decoder, &'static str> {
        names(codec).iter().find_map(|n| Decoder::by_name(lib, n, setup, threads)).ok_or("the decoder didn't start")
    }

    fn by_name(lib: &Arc<Ffmpeg>, name: &CStr, setup: &[u8], threads: usize) -> Option<Decoder> {
        let f = &lib.f;
        // SAFETY: every pointer is checked before use. `Drop` frees what has been made, also when opening fails.
        unsafe {
            let codec = (f.avcodec_find_decoder_by_name)(name.as_ptr());
            if codec.is_null() {
                return None;
            }
            let d = Decoder { lib: lib.clone(), context: (f.avcodec_alloc_context3)(codec), packet: (f.av_packet_alloc)(), frame: (f.av_frame_alloc)(), scaler: null_mut(), painter: Painter::default(), hurries: Cell::default() };
            if d.context.is_null() || d.packet.is_null() || d.frame.is_null() {
                return None;
            }
            let mut par = (f.avcodec_parameters_alloc)();
            if par.is_null() {
                return None;
            }
            let mut ok = (f.avcodec_parameters_from_context)(par, d.context) >= 0;
            if ok && !setup.is_empty() {
                let raw = &mut *par.cast::<RawSetup>();
                // FFmpeg reads a little past the end, so zeros have to follow.
                let extra = (f.av_mallocz)(setup.len() + 64).cast::<u8>();
                ok = raw.kind <= 1 && raw.extra.is_null() && raw.extra_size == 0 && !extra.is_null();
                if ok {
                    extra.copy_from_nonoverlapping(setup.as_ptr(), setup.len());
                    (raw.extra, raw.extra_size) = (extra, setup.len() as c_int);
                    ok = (f.avcodec_parameters_to_context)(d.context, par) >= 0;
                }
            }
            (f.avcodec_parameters_free)(&mut par);
            d.set(c"threads", threads as i64);
            // Sound in one plane for each channel, which most of these decoders make anyway.
            (f.av_opt_set)(d.context, c"request_sample_fmt".as_ptr(), c"fltp".as_ptr(), 0);
            // The sound to throw away at the start is cut by its time.
            (f.av_opt_set)(d.context, c"flags2".as_ptr(), c"+skip_manual".as_ptr(), 0);
            (ok && (f.avcodec_open2)(d.context, codec, null_mut()) >= 0).then_some(d)
        }
    }

    fn set(&self, name: &CStr, v: i64) {
        // SAFETY: the context is alive and the name ends with a zero.
        unsafe { (self.lib.f.av_opt_set_int)(self.context, name.as_ptr(), v, 0) };
    }

    fn get(&self, name: &CStr) -> i64 {
        let mut v = 0;
        // SAFETY: as above, and the result goes to a live number.
        unsafe { (self.lib.f.av_opt_get_int)(self.context, name.as_ptr(), 0, &mut v) };
        v
    }

    /// Whether the decoder should leave out pictures that no other picture needs.
    pub fn hurry(&self, on: bool) {
        if self.hurries.replace(on) != on {
            self.set(c"skip_frame", if on { 8 } else { 0 });
        }
    }

    /// Puts a packet in, or with `None` says that there are no more. `false` means that frames have to be taken out first.
    pub fn send(&mut self, packet: Option<(Micros, &[u8])>) -> Result<bool, &'static str> {
        let f = &self.lib.f;
        // SAFETY: `av_new_packet` makes room for `data`, with the zeros FFmpeg wants after it.
        let code = unsafe {
            match packet {
                None => (f.avcodec_send_packet)(self.context, null_mut()),
                Some((time, data)) => {
                    let Ok(n) = c_int::try_from(data.len()) else { return Err("a packet is too long") };
                    if (f.av_new_packet)(self.packet, n) < 0 {
                        return Err("no memory for a packet");
                    }
                    let raw = &mut *self.packet.cast::<RawPacket>();
                    raw.data.copy_from_nonoverlapping(data.as_ptr(), data.len());
                    (raw.pts, raw.dts) = (time, NO_TIME);
                    let code = (f.avcodec_send_packet)(self.context, self.packet);
                    (f.av_packet_unref)(self.packet);
                    code
                }
            }
        };
        // Damaged packets are common after a jump, and the decoder recovers at the next good one.
        Ok(code != AGAIN)
    }

    /// Takes the next frame out, if there is one.
    pub fn frame(&mut self) -> Option<Frame<'_>> {
        // SAFETY: both objects are alive. The frame keeps its data until the next call, and `Frame` borrows `self`.
        let ok = unsafe { (self.lib.f.avcodec_receive_frame)(self.context, self.frame) >= 0 };
        ok.then_some(Frame { d: self })
    }

    pub fn flush(&mut self) {
        // SAFETY: the context is open.
        unsafe { (self.lib.f.avcodec_flush_buffers)(self.context) }
    }

    /// The sample rate of the last frame of sound.
    pub fn rate(&self) -> u32 {
        self.get(c"ar").clamp(0, u32::MAX as i64) as u32
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let f = &self.lib.f;
        // SAFETY: each function accepts a pointer to null, and nobody has the objects any more.
        unsafe {
            (f.avcodec_free_context)(&mut self.context);
            (f.av_packet_free)(&mut self.packet);
            (f.av_frame_free)(&mut self.frame);
            (f.sws_freeContext)(self.scaler);
        }
    }
}

pub struct Frame<'a> {
    d: &'a mut Decoder,
}

impl Frame<'_> {
    /// As [`Decoder::hurry`].
    pub fn hurry(&self, on: bool) {
        self.d.hurry(on);
    }

    fn raw(&self) -> &RawFrame {
        // SAFETY: the frame is alive and starts with these fields.
        unsafe { &*self.d.frame.cast::<RawFrame>() }
    }

    pub fn time(&self) -> Option<Micros> {
        // SAFETY: `load` has found the place of the time in this very structure.
        let t = unsafe { self.d.frame.cast::<u8>().add(self.d.lib.time_at).cast::<i64>().read() };
        (t != NO_TIME).then_some(t)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.raw().width.max(0) as u32, self.raw().height.max(0) as u32)
    }

    /// The numbers of the matrix and of the range.
    fn colours(&self) -> Colours {
        let (w, h) = self.size();
        // Files rarely name their colours. Then small pictures have those of old television and large ones those of new.
        let matrix = match self.d.get(c"colorspace") {
            m @ (1 | 4..=7 | 9) => m,
            10 => 9,
            _ if h >= 720 || w >= 1280 => 1,
            _ => 5,
        };
        Colours { matrix, full: self.d.get(c"color_range") == 2 }
    }

    /// Lets `f` work on the three planes of the picture and on the bits their samples have. `None` when it has other planes.
    fn planes<T>(&mut self, f: impl FnOnce(&mut Painter, &[Plane; 3], u32) -> T) -> Option<T> {
        let (w, h) = self.size();
        let (w, h) = (w as usize, h as usize);
        let raw = self.raw();
        let (data, stride, format) = (raw.data.map(|p| p.cast_const()), raw.stride, raw.format);
        let &(_, bits, share) = self.d.lib.planar.iter().find(|p| p.0 == format).filter(|_| w > 0 && h > 0)?;
        let half = (w.div_ceil(share.0), h.div_ceil(share.1));
        let plane = |i: usize| {
            let (size, stride) = (if i == 0 { (w, h) } else { half }, usize::try_from(stride[i]).ok()?);
            let row = size.0 * bits.div_ceil(8) as usize;
            // SAFETY: a plane of this format has that many rows, `stride` bytes apart, and the frame keeps it alive.
            (row <= stride && !data[i].is_null()).then(|| Plane { data: unsafe { std::slice::from_raw_parts(data[i], stride * (size.1 - 1) + row) }, stride, size })
        };
        let planes = [plane(0)?, plane(1)?, plane(2)?];
        Some(f(&mut self.d.painter, &planes, bits))
    }

    /// Writes the picture as planes for somebody who can stretch them and make pixels of them, so it is never larger than in the film.
    /// `None` when it has to be pixels.
    pub fn leave(&mut self, to: (u32, u32), out: &mut [u8]) -> Option<Planar> {
        let (full, colours) = (self.size(), self.colours());
        let size = (to.0.min(full.0), to.1.min(full.1));
        // Half of the samples of a smaller picture would be fewer than the film has.
        let p = Planar { size, dense: size != full, colours };
        let known = matches!(colours.matrix, 1 | 5 | 6 | 9) && p.size.0 > 0 && p.size.1 > 0;
        let out = out.get_mut(..p.len()).filter(|_| known)?;
        self.planes(|painter, planes, bits| painter.planes(planes, bits, &p, out))?;
        Some(p)
    }

    /// Writes the picture in the size `to` as pixels in the browser's order.
    pub fn scale(&mut self, to: (u32, u32), out: &mut [u8]) -> Result<(), &'static str> {
        let (w, h) = self.size();
        let (raw, lib) = (self.raw(), self.d.lib.clone());
        if w == 0 || h == 0 || to.0 == 0 || to.1 == 0 || to.0.max(to.1) > 1 << 15 || raw.data[0].is_null() || (out.len() as u64) < to.0 as u64 * to.1 as u64 * 4 + 64 {
            return Err("a picture without a size");
        }
        let (data, stride, format) = (raw.data.map(|p| p.cast_const()), raw.stride, raw.format);
        let colours = self.colours();
        let pixels = &mut out[..to.0 as usize * to.1 as usize * 4];
        if self.planes(|painter, planes, bits| painter.paint(planes, bits, colours, true, (to.0 as usize, to.1 as usize), pixels)).is_some() {
            return Ok(());
        }
        // The rare rest. Bilinear, wide enough not to skip pixels, with colour spread smoothly over the pixels that share it.
        const FLAGS: c_int = 2 | 0x2000 | 0x4000 | 0x40000;
        let f = &lib.f;
        // SAFETY: the planes and their widths come from the frame that is still alive. `out` has room for all the rows and for
        // the few bytes past the end that the fast paths may touch, as checked above.
        unsafe {
            self.d.scaler = (f.sws_getCachedContext)(self.d.scaler, w as c_int, h as c_int, format, to.0 as c_int, to.1 as c_int, lib.bgra, FLAGS, null_mut(), null_mut(), null());
            if self.d.scaler.is_null() {
                return Err("an unknown kind of pixels");
            }
            (f.sws_setColorspaceDetails)(self.d.scaler, (f.sws_getCoefficients)(colours.matrix as c_int), colours.full as c_int, (f.sws_getCoefficients)(1), 1, 0, 1 << 16, 1 << 16);
            let (planes, strides) = ([out.as_mut_ptr(), null_mut(), null_mut(), null_mut()], [to.0 as c_int * 4, 0, 0, 0]);
            let rows = (f.sws_scale)(self.d.scaler, data.as_ptr(), stride.as_ptr(), 0, h as c_int, planes.as_ptr(), strides.as_ptr());
            if rows > 0 { Ok(()) } else { Err("the picture couldn't be scaled") }
        }
    }

    /// The sound mixed down to two channels.
    pub fn sound(&self) -> Result<Vec<f32>, &'static str> {
        let raw = self.raw();
        let n = raw.samples.max(0) as usize;
        // SAFETY: the name is a constant of the library.
        let name = unsafe {
            let p = (self.d.lib.f.av_get_sample_fmt_name)(raw.format);
            if p.is_null() { c"" } else { CStr::from_ptr(p) }
        };
        let name = name.to_bytes();
        let planar = name.ends_with(b"p");
        let channels = raw.data.iter().take_while(|p| !p.is_null()).count();
        if !planar && channels != 1 || channels == 0 {
            return Err("an unknown layout of sound");
        }
        let kind = name.strip_suffix(b"p").unwrap_or(name);
        let width = match kind {
            b"flt" | b"s32" => 4,
            b"s16" => 2,
            _ => return Err("an unknown kind of samples"),
        };
        // Sound that isn't in planes comes only from decoders that ignored our wish. Its channels follow from its size.
        let inside = if planar { 1 } else { (raw.stride[0].max(0) as usize / (width * n.max(1))).clamp(1, 8) };
        if raw.stride[0].max(0) as usize / width < n * inside {
            return Err("sound shorter than it claims");
        }
        let plane = |c: usize| {
            // SAFETY: every plane has at least `stride[0]` bytes, which was just compared with what we read.
            let bytes = unsafe { std::slice::from_raw_parts(raw.data[c].cast_const(), n * inside * width) };
            let read = |b: &[u8]| match kind {
                b"flt" => f32::from_ne_bytes(b.try_into().unwrap()),
                b"s32" => i32::from_ne_bytes(b.try_into().unwrap()) as f32 / 2_147_483_648.0,
                _ => i16::from_ne_bytes(b.try_into().unwrap()) as f32 / 32768.0,
            };
            bytes.chunks_exact(width).map(read).collect::<Vec<f32>>()
        };
        let planes: Vec<Vec<f32>> = (0..channels).map(plane).collect();
        let total = if planar { channels } else { inside };
        let at = |c: usize, i: usize| if planar { planes[c][i] } else { planes[0][i * inside + c] };
        // How much of each channel goes to the left and to the right, in FFmpeg's order of channels.
        const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;
        type Mix = (f32, f32);
        const L: Mix = (1.0, 0.0);
        const R: Mix = (0.0, 1.0);
        const C: Mix = (HALF, HALF);
        const X: Mix = (0.0, 0.0);
        const BL: Mix = (HALF, 0.0);
        const BR: Mix = (0.0, HALF);
        let mix: &[Mix] = match total {
            1 => &[(1.0, 1.0)],
            2 => &[L, R],
            3 => &[L, R, C],
            4 => &[L, R, BL, BR],
            5 => &[L, R, C, BL, BR],
            6 => &[L, R, C, X, BL, BR],
            7 => &[L, R, C, X, (0.5, 0.5), BL, BR],
            _ => &[L, R, C, X, BL, BR, BL, BR],
        };
        let most = mix.iter().map(|m| m.0).sum::<f32>().max(1.0);
        let mut out = Vec::with_capacity(n * 2);
        for i in 0..n {
            let (l, r) = mix.iter().enumerate().fold((0.0, 0.0), |(l, r), (c, m)| (l + at(c, i) * m.0, r + at(c, i) * m.1));
            out.extend([l / most, r / most]);
        }
        Ok(out)
    }
}
