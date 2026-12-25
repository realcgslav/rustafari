//! `HTMLMediaElement` and the whole screen, as scripts see them. The page does the work; ranges, promises and errors are in `media.js`.

use crate::{
    chunks, events,
    host::{Film, Play},
    iface::{Attr, Method},
    mse,
    world::{R, World, as_node, dom_err, this_element, world, wrap, wrap_opt},
};
use rf_dom::{Document, NodeId};
use rf_js::{Args, Value, Vm};

pub(crate) fn is_media(d: &Document, n: NodeId) -> bool {
    d.is_html(n, "video") || d.is_html(n, "audio")
}

/// The film that has something to do with the element: itself, or the parent of a `<source>`.
pub(crate) fn film_of(d: &Document, n: NodeId) -> Option<NodeId> {
    if is_media(d, n) { Some(n) } else { d.parent(n).filter(|&p| d.is_html(n, "source") && is_media(d, p)) }
}

pub(crate) fn ask(w: &World, n: NodeId, what: Play) {
    w.films.set(true);
    w.host.borrow_mut().film_ask(n, what);
}

pub(crate) fn found(w: &World, n: NodeId) {
    ask(w, n, Play::Found);
}

/// The subtree `n` has been taken out of the document. Films in it stop, and nothing in it fills the screen any more.
pub(crate) fn left(w: &World, n: NodeId) {
    let list: Vec<NodeId> = w.doc(|d| std::iter::once(n).chain(d.all_descendants(n)).collect());
    let full = w.host.borrow().state().full;
    if full.is_some_and(|f| list.contains(&f)) {
        w.host.borrow_mut().fill(None);
    }
    list.into_iter().filter(|&n| w.doc(|d| is_media(d, n))).for_each(|n| ask(w, n, Play::Gone));
}

/// Tells the page about an event of a film.
pub(crate) fn happened(vm: &mut Vm, n: NodeId, event: &'static str) -> R<()> {
    let w = world(vm);
    if event == "+blob" {
        let url = w.host.borrow().film(n).src;
        let url = vm.string(url);
        if w.exports.borrow().contains_key("mediaSource") {
            let target = wrap(vm, n);
            let source = crate::call_export(vm, "mediaSource", &[url, target])?;
            if !source.is_undefined() {
                ask(&w, n, mse::feed_of(vm, source).map_or(Play::Data(None), Play::Source));
                return Ok(());
            }
        }
        let data = crate::call_export(vm, "blobData", &[url])?;
        let data = data.as_obj().and_then(|b| vm.bytes(b)).map(<[u8]>::to_vec);
        ask(&w, n, Play::Data(data));
        return Ok(());
    }
    w.pictures.set(w.pictures.get() || event == "+frame");
    let target = wrap(vm, n);
    if !event.starts_with('+') {
        events::fire_simple(vm, target, event, event == "fullscreenchange")?;
    }
    // Without the module nobody holds a promise.
    if w.exports.borrow().contains_key("mediaEvent") {
        let event = vm.string(event);
        crate::call_export(vm, "mediaEvent", &[target, event])?;
    }
    Ok(())
}

fn film(vm: &mut Vm, a: &Args) -> R<Film> {
    let n = this_element(vm, a)?;
    Ok(world(vm).host.borrow().film(n))
}

fn number(vm: &mut Vm, a: &Args, what: &str) -> R<f64> {
    let v = a.at(vm, 0);
    let v = vm.to_number(v)?;
    if v.is_finite() { Ok(v) } else { Err(vm.type_error(&format!("Failed to set the '{what}' property on 'HTMLMediaElement': The provided double value is non-finite."))) }
}

macro_rules! read {
    ($($name:ident |$f:ident| $v:expr;)*) => { $(fn $name(vm: &mut Vm, a: Args) -> R { let $f = film(vm, &a)?; Ok($v) })* };
}
read! {
    paused |f| f.paused.into();
    ended |f| f.ended.into();
    seeking |f| f.seeking.into();
    ready |f| Value::int(f.ready as i32);
    network |f| Value::int(f.network as i32);
    duration |f| Value::num(f.duration);
    now |f| Value::num(f.now);
    volume |f| Value::num(f.volume);
    muted |f| f.muted.into();
    speed |f| Value::num(f.speed);
    width |f| Value::int(f.size.0 as i32);
    height |f| Value::int(f.size.1 as i32);
}

fn current_src(vm: &mut Vm, a: Args) -> R {
    let f = film(vm, &a)?;
    Ok(vm.string(f.src))
}
fn set_now(vm: &mut Vm, a: Args) -> R {
    let (n, v) = (this_element(vm, &a)?, number(vm, &a, "currentTime")?);
    ask(&world(vm), n, Play::Seek(v.max(0.0)));
    Ok(Value::UNDEFINED)
}
fn set_volume(vm: &mut Vm, a: Args) -> R {
    let (n, v) = (this_element(vm, &a)?, number(vm, &a, "volume")?);
    if !(0.0..=1.0).contains(&v) {
        return Err(dom_err(vm, "IndexSizeError", &format!("Failed to set the 'volume' property on 'HTMLMediaElement': The volume provided ({v}) is outside the range [0, 1].")));
    }
    ask(&world(vm), n, Play::Volume(v));
    Ok(Value::UNDEFINED)
}
fn set_muted(vm: &mut Vm, a: Args) -> R {
    let (n, v) = (this_element(vm, &a)?, a.at(vm, 0));
    let on = vm.truthy(v);
    ask(&world(vm), n, Play::Mute(on));
    Ok(Value::UNDEFINED)
}
fn set_speed(vm: &mut Vm, a: Args) -> R {
    let (n, v) = (this_element(vm, &a)?, number(vm, &a, "playbackRate")?);
    if v != 0.0 && !(0.0625..=16.0).contains(&v) {
        return Err(dom_err(vm, "NotSupportedError", &format!("Failed to set the 'playbackRate' property on 'HTMLMediaElement': The provided playback rate ({v}) is not in the supported playback range.")));
    }
    ask(&world(vm), n, Play::Speed(v));
    Ok(Value::UNDEFINED)
}
fn pause(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    ask(&world(vm), n, Play::Pause);
    Ok(Value::UNDEFINED)
}
fn load(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    ask(&world(vm), n, Play::Load);
    Ok(Value::UNDEFINED)
}
fn can_play(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let kind = vm.to_text(v)?;
    let answer = world(vm).host.borrow().can_play(&kind);
    Ok(vm.string(answer))
}
fn null(_: &mut Vm, _: Args) -> R {
    Ok(Value::NULL)
}
fn nothing(_: &mut Vm, _: Args) -> R {
    Ok(Value::UNDEFINED)
}

pub(crate) fn pairs(vm: &mut Vm, list: &[(f64, f64)]) -> Value {
    let list = list.iter().flat_map(|r| [Value::num(r.0), Value::num(r.1)]).collect();
    vm.array(list).into()
}
fn ranges(vm: &mut Vm, a: &Args, pick: fn(Film) -> Vec<(f64, f64)>) -> R {
    let list = pick(film(vm, a)?);
    let list = pairs(vm, &list);
    crate::call_export(vm, "mediaRanges", &[list])
}
fn buffered(vm: &mut Vm, a: Args) -> R {
    ranges(vm, &a, |f| f.buffered)
}
fn seekable(vm: &mut Vm, a: Args) -> R {
    ranges(vm, &a, |f| f.seekable)
}
fn played(vm: &mut Vm, a: Args) -> R {
    ranges(vm, &a, |f| f.played)
}
fn error(vm: &mut Vm, a: Args) -> R {
    let Some((code, text)) = film(vm, &a)?.error else { return Ok(Value::NULL) };
    let args = [a.this, Value::int(code as i32), vm.string(text)];
    crate::call_export(vm, "mediaError", &args)
}
fn play(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    chunks::forward(vm, a, "mediaPlay")
}
fn tracks(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "mediaTracks")
}
fn track_of(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "mediaTrackOf")
}
fn zero(_: &mut Vm, _: Args) -> R {
    Ok(Value::int(0))
}
fn add_track(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "mediaAddTrack")
}
fn quality(vm: &mut Vm, a: Args) -> R {
    let f = film(vm, &a)?;
    let args = [Value::num(f.frames.0 as f64), Value::num(f.frames.1 as f64)];
    crate::call_export(vm, "mediaQuality", &args)
}

fn watch(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    chunks::forward(vm, a, "mediaWatch")
}
fn unwatch(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    chunks::forward(vm, a, "mediaUnwatch")
}

pub(crate) const MEDIA: &[Attr] = &[
    ("paused", paused, None), ("ended", ended, None), ("seeking", seeking, None), ("readyState", ready, None), ("networkState", network, None), ("duration", duration, None), ("currentTime", now, Some(set_now)),
    ("volume", volume, Some(set_volume)), ("muted", muted, Some(set_muted)), ("playbackRate", speed, Some(set_speed)), ("defaultPlaybackRate", one, Some(nothing)), ("preservesPitch", yes, Some(nothing)), ("error", error, None),
    ("buffered", buffered, None), ("played", played, None), ("seekable", seekable, None), ("textTracks", tracks, None), ("srcObject", null, Some(nothing)), ("currentSrc", current_src, None),
];
pub(crate) const MEDIA_METHODS: &[Method] = &[("play", 0, play), ("pause", 0, pause), ("load", 0, load), ("canPlayType", 1, can_play), ("addTextTrack", 1, add_track)];
/// Subtitles aren't fetched yet, which is what 0 says.
pub(crate) const TRACK: &[Attr] = &[("track", track_of, None), ("readyState", zero, None)];
pub(crate) const VIDEO: &[Attr] = &[("videoWidth", width, None), ("videoHeight", height, None)];
pub(crate) const VIDEO_METHODS: &[Method] = &[("getVideoPlaybackQuality", 0, quality), ("requestVideoFrameCallback", 1, watch), ("cancelVideoFrameCallback", 1, unwatch)];

fn one(_: &mut Vm, _: Args) -> R {
    Ok(Value::int(1))
}
fn yes(_: &mut Vm, _: Args) -> R {
    Ok(Value::TRUE)
}

// --- The whole screen ---

pub(crate) fn request_full(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    chunks::forward(vm, a, "requestFullscreen")
}
pub(crate) fn exit_full(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "exitFullscreen")
}
pub(crate) fn full_element(vm: &mut Vm, _: Args) -> R {
    let w = world(vm);
    let n = w.host.borrow().state().full;
    // What is inside a component shows itself as the component.
    let n = n.map(|n| w.doc(|d| std::iter::successors(Some(n), |&n| Some(d.scope(n)).filter(|&s| s != NodeId::ROOT).and_then(|s| d.host(s))).last().unwrap_or(n)));
    Ok(wrap_opt(vm, n))
}
pub(crate) fn full_allowed(vm: &mut Vm, _: Args) -> R {
    Ok(world(vm).host.borrow().may_fill().into())
}

// --- For `media.js` ---

fn film_play(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    if let Some(n) = as_node(vm, v) {
        ask(&world(vm), n, Play::Play);
    }
    Ok(Value::UNDEFINED)
}
fn film_watch(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    if let Some(n) = as_node(vm, v) {
        ask(&world(vm), n, Play::Watch);
    }
    Ok(Value::UNDEFINED)
}
fn film_has(vm: &mut Vm, a: Args) -> R {
    let (film, source) = (a.at(vm, 0), a.at(vm, 1));
    let has = as_node(vm, film).and_then(|n| world(vm).host.borrow().film_source(n));
    Ok((has.is_some() && has == mse::feed_of(vm, source)).into())
}
fn film_shown(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let time = as_node(vm, v).map_or(0.0, |n| world(vm).host.borrow().film(n).shown);
    Ok(Value::num(time))
}
fn film_awaits(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let url = vm.to_text(v)?;
    Ok(world(vm).host.borrow().film_awaits(&url).into())
}
fn fill(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let n = as_node(vm, v);
    let w = world(vm);
    w.films.set(true);
    let done = w.host.borrow_mut().fill(n);
    Ok(done.into())
}
fn is_full(vm: &mut Vm, _: Args) -> R {
    let full = world(vm).host.borrow().state().full;
    Ok(full.is_some().into())
}
pub(crate) const PRIMITIVES: &[Method] = &[("filmPlay", 0, film_play), ("filmWatch", 0, film_watch), ("filmShown", 0, film_shown), ("filmHas", 0, film_has), ("filmAwaits", 0, film_awaits), ("fill", 0, fill), ("isFull", 0, is_full)];
