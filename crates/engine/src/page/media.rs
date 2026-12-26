//! Films and sounds of a page: which file plays, what scripts hear about it, and what the reader does with the controls.
//!
//! Each `<video>` and `<audio>` has a [`Reel`]. Everything about files, decoders and clocks is in `rf-media`, on its own
//! threads. This side only compares what the player says now with what it said before, and tells the page the difference.

use super::{Page, controls::{Look, Part}};
use crate::{
    input::{Act, Drag, Key, Mods},
    loader::{Done, kept},
};
use rf_dom::{Document, NodeId};
use rf_media::{
    decoder,
    demux::Codec,
    mse::Feed,
    player::{Failure, Player, Ready, Screen, Status},
    stream::Fetch,
};
use rf_net::{Mark, Request};
use rf_render::{Film, Picture, Pixels, Rect};
use rf_script::{Note, Play};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How often a playing film tells its time.
const BEAT: Duration = Duration::from_millis(250);
/// How often a file that comes in says so.
const NEWS: Duration = Duration::from_millis(350);
/// How long the controls stay after the mouse stops.
const LINGER: Duration = Duration::from_millis(2500);
/// A film nobody has painted for so long is out of sight, perhaps in a hidden tab.
const UNSEEN: Duration = Duration::from_secs(1);
/// How many files that nobody plays may be opened at once. Every one of them has a decoder of its own for a moment.
const OPENING: usize = 3;

/// `HTMLMediaElement.networkState`.
const EMPTY: u8 = 0;
const IDLE: u8 = 1;
const LOADING: u8 = 2;
const NO_SOURCE: u8 = 3;
/// `MediaError.code`.
const BROKEN_NETWORK: u8 = 2;
const BROKEN_FILE: u8 = 3;
const UNSUPPORTED: u8 = 4;

/// Films may start with sound without waiting for the reader. Tests of the web platform expect it.
pub static ALL_MAY_START: AtomicBool = AtomicBool::new(false);

struct Store(Arc<Film>);

impl Screen for Store {
    fn show(&self, picture: rf_media::picture::Picture) {
        self.0.show(picture.size, picture.time, picture.due, Arc::new(Lent(Arc::new(picture))));
    }
    fn keep(&self) {
        self.0.keep();
    }
}

struct Lent(Arc<rf_media::picture::Picture>);

impl rf_render::Rows for Lent {
    fn row(&self, x: usize, y: usize, out: &mut [u32]) {
        self.0.row(x, y, out);
    }

    fn source(&self) -> Option<Arc<dyn std::any::Any + Send + Sync>> {
        self.0.lent()?;
        Some(self.0.clone())
    }
}

/// The state of one element.
struct Reel {
    show: rf_render::Player,
    player: Option<Player>,
    /// Where the film comes from, when a script puts it together.
    feed: Option<Arc<Feed>>,
    /// The address of the file and the `<source>` it came from.
    url: String,
    /// Another server sent it and hasn't let scripts read it.
    foreign: Mark,
    source: Option<NodeId>,
    /// Sources that have been tried already.
    tried: HashSet<NodeId>,
    /// The choice of a file waits for the end of the script that may still be setting attributes.
    choosing: bool,
    /// `loadstart` has been told.
    started: bool,
    /// The page was still loading when the film came, so its `load` waits for the first picture.
    awaited: bool,
    /// With `preload=none` nothing is fetched until somebody plays it.
    held: bool,
    network: u8,
    error: Option<(u8, String)>,
    paused: bool,
    /// Whether the attribute `autoplay` still counts, and whether it was what started the film.
    may_start: bool,
    by_itself: bool,
    muted: bool,
    volume: f64,
    speed: f64,
    /// A jump asked for before the file was open.
    jump: Option<f64>,
    last: Status,
    /// `loadeddata` and `canplaythrough` have been told.
    ready: bool,
    through: bool,
    /// The poster has given way to the film.
    begun: bool,
    /// A script waits for the next picture.
    watched: bool,
    /// The last picture that a script could hear about, as [`Film::turns`] counts them.
    heard: u64,
    told: Instant,
    came: (Instant, u64),
    played: Vec<(f64, f64)>,
    /// Since when a new picture has been waiting for somebody to paint it, and whether the film was on the screen the last time.
    waiting: Option<Instant>,
    seen: bool,
    /// The controls stay until this moment.
    until: Option<Instant>,
    hover: Option<Part>,
    /// Where the reader drags the time to.
    target: Option<f64>,
    /// The drawing of the controls as it is now.
    drawn: String,
}

impl Reel {
    /// Whether a script waits for the next picture and this is another one than the last time.
    fn turned(&mut self) -> bool {
        let now = self.show.film.turns();
        std::mem::replace(&mut self.heard, now) != now && std::mem::take(&mut self.watched)
    }

    fn new(muted: bool) -> Reel {
        let now = Instant::now();
        Reel {
            show: Default::default(),
            player: None,
            feed: None,
            url: String::new(),
            foreign: Mark::default(),
            source: None,
            tried: HashSet::new(),
            choosing: false,
            started: false,
            awaited: false,
            held: false,
            network: EMPTY,
            error: None,
            paused: true,
            may_start: true,
            by_itself: false,
            muted,
            volume: 1.0,
            speed: 1.0,
            jump: None,
            last: Status::default(),
            ready: false,
            through: false,
            begun: false,
            watched: false,
            heard: 0,
            told: now,
            came: (now, 0),
            played: vec![],
            waiting: None,
            seen: false,
            until: None,
            hover: None,
            target: None,
            drawn: String::new(),
        }
    }

    fn status(&self) -> Status {
        self.player.as_ref().map(Player::status).unwrap_or_default()
    }

    fn length(&self) -> Option<f64> {
        self.last.content.as_ref()?.duration.map(seconds)
    }

    fn set_volume(&self) {
        if let Some(p) = &self.player {
            p.set_volume(if self.muted { 0.0 } else { self.volume as f32 });
        }
    }

    fn seek(&mut self, to: f64) {
        self.through = false;
        self.begun = true;
        match &self.player {
            Some(p) if self.last.content.is_some() => {
                p.seek((to.clamp(0.0, 1e9) * 1e6) as i64);
                self.last = p.status();
            }
            _ => self.jump = Some(to),
        }
    }

    /// Remembers that the time up to `now` has been played.
    fn note_played(&mut self, now: f64) {
        match self.played.last_mut() {
            Some(l) if now >= l.0 && now - l.1 < 2.0 * self.speed.max(1.0) => l.1 = l.1.max(now),
            _ => self.played.push((now, now)),
        }
    }

    fn opening(&self) -> bool {
        self.choosing || self.player.is_some() && self.last.ready < Ready::Now && self.last.failure.is_none()
    }

    fn has_sound(&self) -> bool {
        self.last.content.as_ref().is_none_or(|c| c.audio)
    }
}

fn seconds(t: i64) -> f64 {
    t as f64 / 1e6
}

/// Joins ranges that touch each other, in order.
fn joined(mut list: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = vec![];
    for r in list.into_iter().filter(|r| r.1 > r.0) {
        match out.last_mut() {
            Some(l) if r.0 <= l.1 => l.1 = l.1.max(r.1),
            _ => out.push(r),
        }
    }
    out
}

/// The films of a page.
#[derive(Default)]
pub(super) struct Media {
    reels: HashMap<NodeId, Reel>,
    /// The reader has done something on the page, so it may make sounds.
    free: bool,
    /// Something looks different than in the last frame.
    fresh: Cell<bool>,
}

pub(super) fn is_media(d: &Document, n: NodeId) -> bool {
    d.is_html(n, "video") || d.is_html(n, "audio")
}

/// How sure we are that files of the type `kind` play, in the words of `canPlayType`.
pub(super) fn can_play(kind: &str) -> &'static str {
    let kind = kind.to_ascii_lowercase();
    let (container, rest) = kind.split_once(';').unwrap_or((&kind, ""));
    let video = [Codec::H264, Codec::Hevc, Codec::Av1, Codec::Vp9];
    let audio = [Codec::Aac, Codec::Mp3, Codec::Opus, Codec::Flac];
    let web = [Codec::Opus, Codec::Vorbis];
    let (fits, sure): (Vec<Codec>, bool) = match container.trim() {
        "video/mp4" | "video/x-m4v" => ([&video[..], &audio].concat(), false),
        "audio/mp4" | "audio/x-m4a" => (audio.to_vec(), false),
        "video/webm" => ([&[Codec::Vp8, Codec::Vp9, Codec::Av1][..], &web].concat(), false),
        "audio/webm" => (web.to_vec(), false),
        "audio/ogg" | "application/ogg" => ([&web[..], &[Codec::Flac]].concat(), false),
        "audio/mpeg" | "audio/mp3" | "audio/x-mp3" => (vec![Codec::Mp3], true),
        "audio/aac" | "audio/x-aac" => (vec![Codec::Aac], true),
        "audio/flac" | "audio/x-flac" => (vec![Codec::Flac], true),
        "audio/wav" | "audio/x-wav" | "audio/wave" => (vec![Codec::Pcm(rf_media::demux::Pcm::S16)], false),
        _ => return "",
    };
    let codecs = rest.split(';').find_map(|p| p.trim().strip_prefix("codecs")?.trim_start().strip_prefix('='));
    let names: Vec<&str> = codecs.into_iter().flat_map(|c| c.trim().trim_matches(['"', '\'']).split(',')).map(str::trim).filter(|c| !c.is_empty()).collect();
    let named = |name: &str| {
        let is = |p: &str| name == p || name.strip_prefix(p).is_some_and(|r| r.starts_with('.'));
        Some(match name {
            "1" => Codec::Pcm(rf_media::demux::Pcm::S16),
            "mp3" | "mp4a.69" | "mp4a.6b" => Codec::Mp3,
            "opus" => Codec::Opus,
            "vorbis" => Codec::Vorbis,
            "flac" | "fl.ac" => Codec::Flac,
            "vp8" | "vp8.0" => Codec::Vp8,
            _ if name.ends_with('.') => return None,
            _ if is("avc1") || is("avc3") => Codec::H264,
            _ if is("hvc1") || is("hev1") => Codec::Hevc,
            _ if is("av01") => Codec::Av1,
            _ if is("vp9") || is("vp09") => Codec::Vp9,
            _ if is("vp08") => Codec::Vp8,
            "mp4a.40" => return None,
            _ if is("mp4a.40") || name == "mp4a.67" => Codec::Aac,
            _ => return None,
        })
    };
    if names.is_empty() {
        return if !fits.iter().any(|&c| decoder::likely(c)) { "" } else if sure { "probably" } else { "maybe" };
    }
    if names.iter().all(|n| named(n).is_some_and(|c| fits.contains(&c) && decoder::likely(c))) { "probably" } else { "" }
}

impl Page {
    fn reel(&mut self, n: NodeId) -> &mut Reel {
        let muted = self.doc.attr(n, "muted").is_some();
        let awaited = self.view.is_none() || self.loading();
        self.media.get_or_insert_default().reels.entry(n).or_insert_with(|| Reel { awaited, ..Reel::new(muted) })
    }

    fn known_reel(&mut self, n: NodeId) -> Option<&mut Reel> {
        self.media.as_mut()?.reels.get_mut(&n)
    }

    fn tell(&mut self, node: NodeId, event: &'static str) {
        self.note(Note::Media { node, event });
    }

    fn films(&self) -> Vec<NodeId> {
        self.media.iter().flat_map(|m| m.reels.keys().copied()).collect()
    }

    fn is_film(&self, n: NodeId) -> bool {
        self.doc.is_html(n, "video")
    }

    /// The reader has done something here, so films may play with sound from now on.
    pub(super) fn free_sound(&mut self) {
        self.media.get_or_insert_default().free = true;
    }

    /// Whether films may make sounds without being asked by the reader. A frame needs a gesture inside it, or a permission from its page.
    pub(super) fn sound_free(&self) -> bool {
        if ALL_MAY_START.load(Ordering::Relaxed) || self.media.as_ref().is_some_and(|m| m.free) {
            return true;
        }
        let Some((nook, up)) = self.nook().and_then(|n| n.outside().map(|up| (n, up))) else { return false };
        let element = rf_script::Frame::element(&*nook);
        up.try_borrow().is_ok_and(|up| {
            let given = element.and_then(|n| up.0.doc.attr(n, "allow")).is_some_and(|a| a.split(';').any(|p| p.split_whitespace().next() == Some("autoplay")));
            (given || up.0.origin() == self.origin()) && up.0.sound_free()
        })
    }

    /// Whether the page or a frame in it plays something that can be heard.
    pub fn sounds(&self) -> bool {
        let one = |r: &Reel| !r.paused && !r.muted && r.volume > 0.0 && r.last.failure.is_none() && r.last.content.as_ref().is_some_and(|c| c.audio);
        let own = |p: &Page| p.media.as_ref().is_some_and(|m| m.reels.values().any(one));
        own(self) || self.any_nook(own)
    }

    // --- The choice of a file ---

    /// The element `n` came into the document, or something about its sources has changed.
    pub(super) fn film_found(&mut self, n: NodeId) {
        let has = self.doc.attr(n, "src").is_some() || self.doc.children(n).any(|c| self.doc.is_html(c, "source"));
        let r = self.reel(n);
        // A film with no source left takes the next one that comes.
        if has && (r.network == EMPTY || r.network == NO_SOURCE && !r.choosing && r.error.is_none()) {
            r.network = NO_SOURCE;
            r.choosing = true;
        }
    }

    /// Starts from scratch, as `load()` and a new `src` do.
    pub(super) fn film_load(&mut self, n: NodeId) {
        let r = self.reel(n);
        let was = r.network;
        let shown = r.last.content.is_some();
        let old = std::mem::replace(r, Reel::new(false));
        let r = self.reel(n);
        (r.muted, r.volume, r.awaited) = (old.muted, old.volume, old.awaited);
        r.show.controls = old.show.controls;
        (r.drawn, r.until, r.hover) = (old.drawn, old.until, old.hover);
        (r.seen, r.watched) = (old.seen, old.watched);
        (r.network, r.choosing) = (NO_SOURCE, true);
        if was == LOADING || was == IDLE {
            self.tell(n, "abort");
        }
        if was != EMPTY {
            self.tell(n, "emptied");
            self.tell(n, "+abort");
        }
        if shown {
            self.refill(n);
        }
        self.repaint = true;
    }

    /// Takes the next file to try.
    fn film_choose(&mut self, n: NodeId) {
        let r = self.reel(n);
        r.choosing = false;
        r.network = LOADING;
        let first = !std::mem::replace(&mut r.started, true);
        let tried = r.tried.clone();
        let attr = self.doc.attr(n, "src").map(str::to_owned);
        let sources: Vec<NodeId> = self.doc.children(n).filter(|&c| self.doc.is_html(c, "source")).collect();
        if attr.is_none() && sources.is_empty() {
            self.reel(n).network = EMPTY;
            return;
        }
        if first {
            self.tell(n, "loadstart");
        }
        if let Some(src) = attr {
            return self.film_open(n, src.trim());
        }
        for s in sources.into_iter().filter(|s| !tried.contains(s)) {
            let get = |a: &str| self.doc.attr(s, a).unwrap_or_default().trim().to_owned();
            let (src, kind, media) = (get("src"), get("type"), get("media"));
            let r = self.reel(n);
            r.tried.insert(s);
            if !media.is_empty() && !rf_css::sheet::media(&media, self.port()) {
                continue;
            }
            if src.is_empty() || !kind.is_empty() && can_play(&kind).is_empty() {
                self.tell(s, "error");
                continue;
            }
            self.reel(n).source = Some(s);
            return self.film_open(n, &src);
        }
        let r = self.reel(n);
        (r.network, r.source) = (NO_SOURCE, None);
        r.last.failure.get_or_insert(Failure::Unsupported(String::new()));
        self.tell(n, "+unsupported");
    }

    fn film_open(&mut self, n: NodeId, src: &str) {
        let blob = src.starts_with("blob:");
        let url = if blob { rf_net::Url::parse(src) } else { Some(src).filter(|s| !s.is_empty()).and_then(|s| self.resolve(s)) };
        let Some(url) = url else { return self.film_refused(n, Failure::Unsupported("the address is wrong".into())) };
        let lazy = self.doc.attr(n, "preload").is_some_and(|p| p.trim().eq_ignore_ascii_case("none")) && self.doc.attr(n, "autoplay").is_none();
        let r = self.reel(n);
        (r.url, r.foreign) = (url.to_string(), Mark::default());
        if lazy && r.paused && !blob {
            (r.held, r.network) = (true, IDLE);
            return self.tell(n, "suspend");
        }
        if blob {
            // Only the script knows what is behind such an address.
            return self.tell(n, "+blob");
        }
        let Some(loader) = self.nest().map(|n| n.loader.clone()) else { return };
        let (cors, credentials) = rf_net::Credentials::of(self.doc.attr(n, "crossorigin"));
        let dest = if self.doc.is_html(n, "audio") { "audio" } else { "video" };
        let request = Request { dest, rank: rf_net::Rank::Late, cors, credentials, within: self.within(), refer: self.refer, ..Request::part(url, &self.sender()) };
        // Nobody can agree to the reading of a file.
        let file = request.url.scheme == "file";
        if file {
            request.foreign.raise();
        }
        if file || !cors {
            self.reel(n).foreign = request.foreign.clone();
        }
        self.film_fetch(n, loader.stream(request));
    }

    /// The content behind a `blob:` address, from the script that made it.
    pub(super) fn film_data(&mut self, n: NodeId, data: Option<Vec<u8>>) {
        match data {
            Some(d) => self.film_fetch(n, kept(d.into())),
            None => self.film_refused(n, Failure::Unsupported("nothing is behind the address".into())),
        }
    }

    pub(super) fn film_source(&self, n: NodeId) -> Option<Arc<Feed>> {
        self.media.as_ref()?.reels.get(&n)?.feed.clone()
    }

    /// Whether a film has been given this address and hasn't asked yet what is behind it.
    pub(super) fn film_awaits(&self, url: &str) -> bool {
        self.media.iter().flat_map(|m| &m.reels).any(|(&n, r)| r.choosing && self.doc.attr(n, "src").is_some_and(|s| s.trim() == url) || r.player.is_none() && r.url == url)
    }

    fn film_fetch(&mut self, n: NodeId, fetch: Fetch) {
        self.film_start(n, |screen, news, eager| Player::new(fetch, eager, screen, news));
    }

    /// `make` gets the screen, what to call when something has changed, and whether to load as much as possible.
    fn film_start(&mut self, n: NodeId, make: impl FnOnce(Arc<Store>, Box<dyn Fn() + Send + Sync>, bool) -> Player) {
        let Some(loader) = self.nest().map(|n| n.loader.clone()) else { return };
        let eager = self.doc.attr(n, "autoplay").is_some() || self.doc.attr(n, "preload").is_some_and(|p| matches!(p.trim(), "auto" | ""));
        let news = loader.teller(self.id, move || Done::Media(n));
        let r = self.reel(n);
        r.show.film = Arc::default();
        let player = make(Arc::new(Store(r.show.film.clone())), Box::new(news), eager);
        player.set_speed(r.speed);
        if !r.paused {
            player.play();
        }
        r.player = Some(player);
        r.set_volume();
        r.player.iter().filter(|_| r.watched).for_each(Player::watch);
        (r.network, r.last, r.came, r.seen) = (LOADING, Status::default(), (Instant::now(), 0), false);
        self.film_place(n);
        self.repaint = true;
    }

    /// The chosen file can't be played. With `<source>` elements the next one gets its chance.
    fn film_refused(&mut self, n: NodeId, why: Failure) {
        let r = self.reel(n);
        r.player = None;
        if r.feed.take().is_some() {
            self.tell(n, "+left");
        }
        let r = self.reel(n);
        let text = match &why {
            Failure::Network(t) | Failure::Decode(t) | Failure::Unsupported(t) => t.clone(),
        };
        r.last.failure = Some(why);
        if let Some(s) = r.source.take() {
            r.choosing = true;
            return self.tell(s, "error");
        }
        (r.network, r.error) = (NO_SOURCE, Some((UNSUPPORTED, text)));
        self.tell(n, "error");
        self.tell(n, "+unsupported");
    }

    // --- Playing ---

    /// What a script asks for.
    pub(super) fn film_ask(&mut self, n: NodeId, ask: Play) {
        match ask {
            Play::Found => self.film_found(n),
            Play::Load => self.film_load(n),
            Play::Gone => self.film_pause(n),
            Play::Data(d) => self.film_data(n, d),
            Play::Source(f) => {
                self.film_start(n, |screen, news, _| Player::of_script(f.clone(), screen, news));
                let r = self.reel(n);
                // The script may never give it anything, so the page can't wait for it.
                (r.feed, r.awaited) = (Some(f), false);
            }
            Play::Watch => {
                let r = self.reel(n);
                r.watched = true;
                r.player.iter().for_each(Player::watch);
            }
            Play::Play => self.film_play(n, false),
            Play::Pause => {
                self.film_found(n);
                self.film_pause(n);
            }
            Play::Seek(to) => self.film_seek(n, to),
            Play::Volume(v) => {
                let r = self.reel(n);
                if r.volume != v {
                    r.volume = v;
                    r.set_volume();
                    self.tell(n, "volumechange");
                }
            }
            Play::Mute(on) => self.film_mute(n, on),
            Play::Speed(v) => {
                let r = self.reel(n);
                if r.speed != v {
                    r.speed = v;
                    // Outside this range Chrome refuses, and nobody would understand a word anyway.
                    r.player.iter().for_each(|p| p.set_speed(v.clamp(0.0625, 16.0)));
                    self.tell(n, "ratechange");
                }
            }
        }
    }

    fn film_mute(&mut self, n: NodeId, on: bool) {
        let r = self.reel(n);
        if r.muted == on {
            return;
        }
        r.muted = on;
        r.set_volume();
        let sneaky = !on && r.by_itself && !r.paused;
        self.tell(n, "volumechange");
        // A film that was allowed to start only because it was silent can't become loud on its own.
        if sneaky && !self.sound_free() {
            self.film_pause(n);
        }
    }

    fn film_seek(&mut self, n: NodeId, to: f64) {
        let poster = self.doc.attr(n, "poster").is_some();
        let r = self.reel(n);
        let open = r.last.content.is_some();
        let poster = poster && !r.begun;
        r.seek(to);
        if open {
            self.tell(n, "seeking");
        }
        self.repaint |= poster;
        self.see(n);
    }

    pub(super) fn film_play(&mut self, n: NodeId, by_reader: bool) {
        self.film_found(n);
        if by_reader {
            self.free_sound();
        }
        let film = self.is_film(n);
        let r = self.reel(n);
        if r.error.as_ref().is_some_and(|e| e.0 == UNSUPPORTED) {
            return self.tell(n, "+unsupported");
        }
        if !(film && r.muted) && !self.sound_free() {
            return self.tell(n, "+refused");
        }
        self.film_run(n);
        self.reel(n).by_itself = !by_reader && !self.sound_free();
    }

    fn film_run(&mut self, n: NodeId) {
        if self.reel(n).last.ended {
            self.film_seek(n, 0.0);
        }
        let r = self.reel(n);
        r.may_start = false;
        let going = r.last.ready >= Ready::Next;
        if std::mem::replace(&mut r.paused, false) {
            (r.told, r.until) = (Instant::now(), Some(Instant::now() + LINGER));
            r.player.iter().for_each(Player::play);
            let held = std::mem::take(&mut r.held);
            r.choosing |= held && r.source.is_none();
            let again = r.url.clone();
            let from_source = held && r.source.is_some();
            self.tell(n, "play");
            self.tell(n, if going { "playing" } else { "waiting" });
            if from_source {
                self.film_open(n, &again);
            }
        }
        if going {
            self.tell(n, "+play");
        }
        self.see(n);
    }

    pub(super) fn film_pause(&mut self, n: NodeId) {
        let Some(r) = self.known_reel(n) else { return };
        r.may_start = false;
        if !std::mem::replace(&mut r.paused, true) {
            r.player.iter().for_each(Player::pause);
            r.last.position = r.status().position;
            self.tell(n, "timeupdate");
            self.tell(n, "pause");
            self.tell(n, "+abort");
        }
        self.see(n);
    }

    pub(super) fn film_toggle(&mut self, n: NodeId) {
        if self.reel(n).paused { self.film_play(n, true) } else { self.film_pause(n) }
    }

    /// Compares what the player says with what it said before.
    pub(super) fn film_news(&mut self, n: NodeId) {
        let (looped, poster) = (self.doc.attr(n, "loop").is_some(), self.doc.attr(n, "poster").is_some());
        let hidden = self.nest().is_some_and(|n| n.agent.get().is_some_and(|a| a.is_hidden()));
        let Some(r) = self.known_reel(n) else { return };
        if r.player.is_none() || r.error.is_some() {
            return;
        }
        let s = r.status();
        let old = std::mem::replace(&mut r.last, s.clone());
        let mut tell: Vec<&'static str> = vec![];
        if let Some(why) = s.failure.clone() {
            if s.content.is_none() {
                return self.film_refused(n, why);
            }
            let (code, text) = match why {
                Failure::Network(t) => (BROKEN_NETWORK, t),
                Failure::Decode(t) | Failure::Unsupported(t) => (BROKEN_FILE, t),
            };
            (r.error, r.network) = (Some((code, text)), IDLE);
            self.tell(n, "error");
            self.tell(n, "+abort");
            return self.see(n);
        }
        let mut grown = false;
        match (&old.content, &s.content) {
            (None, Some(c)) => {
                r.show.size = c.video.then_some(c.size);
                grown = c.video;
                tell.push("durationchange");
                tell.extend(c.video.then_some("resize"));
                tell.push("loadedmetadata");
                if let Some(to) = r.jump.take().filter(|t| *t > 0.0) {
                    r.seek(to);
                    tell.push("seeking");
                }
            }
            (Some(a), Some(b)) => {
                tell.extend((a.duration != b.duration).then_some("durationchange"));
                if a.size != b.size {
                    r.show.size = Some(b.size);
                    grown = true;
                    tell.push("resize");
                }
            }
            _ => {}
        }
        if old.seeking && !r.last.seeking {
            tell.extend(["timeupdate", "seeked"]);
        }
        let (before, now) = (old.ready, r.last.ready);
        // One on the screen is told about with the frame that shows it. Out of sight pictures have no pixels, and only the player counts them.
        if !r.seen {
            r.show.film.turn(Instant::now(), false);
            r.heard = r.show.film.turns();
            if s.shown > old.shown && std::mem::take(&mut r.watched) {
                tell.push("+frame");
            }
        }
        if now >= Ready::Now && !std::mem::replace(&mut r.ready, true) {
            tell.push("loadeddata");
        }
        if now >= Ready::Next && before < Ready::Next {
            tell.push("canplay");
            if !r.paused {
                tell.extend(["playing", "+play"]);
            }
        }
        if now == Ready::Enough && !std::mem::replace(&mut r.through, true) {
            tell.push("canplaythrough");
        }
        // A jump is over in a moment, unless nothing is there yet.
        let waits = !r.last.seeking || r.feed.is_some() && !s.buffered.iter().any(|b| b.contains(&s.position));
        if now < Ready::Next && before >= Ready::Next && !r.paused && !s.ended && waits {
            r.through = false;
            tell.extend(["timeupdate", "waiting"]);
        }
        if s.loading {
            r.network = LOADING;
            if s.total > r.came.1 && r.came.0.elapsed() >= NEWS {
                r.came = (Instant::now(), s.total);
                tell.push("progress");
            }
        } else if r.network == LOADING && s.total > 0 {
            r.network = IDLE;
            tell.extend(["progress", "suspend"]);
        }
        let at = seconds(s.position);
        if !r.paused && !s.seeking && now >= Ready::Next {
            r.note_played(at);
            if r.told.elapsed() >= BEAT && old.position != s.position {
                r.told = Instant::now();
                tell.push("timeupdate");
            }
        }
        // The film takes the place of the poster with its first picture.
        let uncovered = !r.begun && !r.paused && (s.shown > 0 || s.content.as_ref().is_some_and(|c| !c.video) && now >= Ready::Next);
        r.begun |= uncovered;
        let poster = uncovered && poster;
        let fresh = r.show.film.is_fresh();
        let seen = r.seen;
        if hidden {
            r.show.film.forgive();
        }
        if fresh {
            r.waiting.get_or_insert_with(Instant::now);
        }
        // Also one that was paused out of sight and plays now, which nobody has painted since.
        if !r.paused && r.waiting.is_some_and(|w| w.elapsed() > UNSEEN) {
            (r.seen, r.waiting) = (false, None);
            r.player.iter().for_each(|p| p.set_size((0, 0), false));
        }
        let ended = s.ended && !old.ended && !r.paused;
        if ended && !looped {
            r.paused = true;
            r.player.iter().for_each(Player::pause);
            tell.extend(["timeupdate", "pause", "ended", "+abort"]);
        }
        tell.into_iter().for_each(|e| self.tell(n, e));
        if ended && looped {
            self.film_seek(n, 0.0);
        }
        if grown {
            self.refill(n);
        }
        self.repaint |= grown || poster;
        if fresh && seen && let Some(m) = &self.media {
            m.fresh.set(true);
        }
        if ended || now != before || old.content.is_none() {
            self.see(n);
        }
    }

    /// Does what is due for every film. Costs nothing on a page without any.
    pub(super) fn films_work(&mut self) {
        let Some(m) = &self.media else { return };
        if m.reels.is_empty() {
            return;
        }
        for n in self.films() {
            if self.film_may_open(n) {
                self.film_choose(n);
            }
            self.film_news(n);
            self.film_by_itself(n);
            self.see(n);
        }
    }

    /// Whether it is this film's turn to be opened. A page full of films opens them a few at a time, except for those somebody plays.
    fn film_may_open(&self, n: NodeId) -> bool {
        let Some(m) = &self.media else { return false };
        let script = self.doc.attr(n, "src").is_some_and(|s| s.starts_with("blob:"));
        let opening = |r: &&Reel| r.feed.is_none() && r.player.is_some() && r.last.ready == Ready::Nothing && r.last.failure.is_none() || r.feed.is_none() && r.last.ready == Ready::Content;
        m.reels.get(&n).is_some_and(|r| r.choosing && (!r.paused || script || m.reels.values().filter(opening).count() < OPENING))
    }

    /// The attribute `autoplay`: silent films play as long as they are in the window, others need the reader to have done something first.
    fn film_by_itself(&mut self, n: NodeId) {
        let auto = self.doc.attr(n, "autoplay").is_some();
        let Some(r) = self.known_reel(n) else { return };
        let (starts, stops) = (auto && r.may_start && r.paused && r.last.ready == Ready::Enough, r.by_itself && !r.paused && auto);
        if !starts && !stops {
            return;
        }
        let muted = r.muted;
        let window = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        let silent = self.is_film(n) && muted;
        let visible = !silent || self.view.is_some() && self.window_rect(n).is_some_and(|r| !r.and(&window).is_empty());
        if starts && visible && (silent || self.sound_free()) {
            self.film_run(n);
            self.reel(n).by_itself = silent;
        } else if stops && !visible {
            self.film_pause(n);
            let r = self.reel(n);
            r.may_start = true;
        }
    }

    /// When the films need attention again.
    pub(super) fn films_due(&self) -> Option<Duration> {
        let m = self.media.as_ref()?;
        let one = |(&n, r): (&NodeId, &Reel)| {
            if self.film_may_open(n) {
                return Some(Duration::ZERO);
            }
            let left = |from: Instant, every: Duration| every.saturating_sub(from.elapsed()).max(Duration::from_millis(5));
            let beat = (!r.paused && r.last.ready >= Ready::Next && r.error.is_none()).then(|| left(r.told, BEAT));
            let news = (r.player.is_some() && r.last.loading).then(|| left(r.came.0, NEWS).max(Duration::from_millis(50)));
            let hide = r.until.map(|u| u.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
            beat.into_iter().chain(news).chain(hide).min()
        };
        m.reels.iter().filter_map(one).min()
    }

    /// The nodes `alive` says no to are gone, and their films with them.
    pub(super) fn films_retain(&mut self, alive: &dyn Fn(&NodeId) -> bool) {
        self.media.iter_mut().for_each(|m| m.reels.retain(|n, _| alive(n)));
    }

    /// Whether some film looks different than in the last frame.
    pub(super) fn films_fresh(&self) -> bool {
        self.media.as_ref().is_some_and(|m| m.fresh.get())
    }

    pub(super) fn films_shown(&self) {
        // The next picture may be waiting for its frame already.
        self.media.iter().for_each(|m| m.fresh.set(m.reels.values().any(|r| r.seen && r.show.film.waits())));
    }

    /// A frame begins, and each film shows in it the picture that is due.
    pub(super) fn films_turn(&mut self) {
        let now = Instant::now();
        let reels = self.media.iter_mut().flat_map(|m| &mut m.reels);
        let told: Vec<NodeId> = reels.filter(|(_, r)| r.seen).filter_map(|(&n, r)| {
            r.show.film.turn(now, true);
            r.turned().then_some(n)
        }).collect();
        told.into_iter().for_each(|n| self.tell(n, "+frame"));
    }

    /// The page has just been painted: the decoders learn the size their pictures have on the screen.
    pub(super) fn films_painted(&mut self) {
        for r in self.media.iter_mut().flat_map(|m| m.reels.values_mut()) {
            let (size, direct) = (r.show.film.painted(), r.show.film.direct());
            r.seen = size != (0, 0);
            if !r.seen {
                r.show.film.forgive();
            }
            r.waiting = r.waiting.filter(|_| !r.seen);
            if (r.seen || !r.paused)
                && let Some(p) = &r.player
            {
                p.set_size(size, direct);
            }
        }
        self.films().into_iter().for_each(|n| self.film_place(n));
    }

    /// What the element shows. `poster` finds its picture, when there is one.
    pub(super) fn film(&self, n: NodeId, poster: impl FnOnce() -> Option<Picture>) -> Option<Picture> {
        let r = self.media.as_ref()?.reels.get(&n)?;
        let poster = if r.begun { None } else { poster() };
        Some(Picture::Film(Rc::new(rf_render::Player { poster, ..r.show.clone() })))
    }

    // --- What scripts read ---

    /// The picture of this moment for a script that draws it `on` so many pixels, its size, and whether the script may read it.
    pub(super) fn film_picture(&mut self, n: NodeId, on: Option<(f32, f32)>) -> Option<(Arc<Pixels>, (f32, f32), bool)> {
        let r = self.known_reel(n)?;
        let size = r.show.size.filter(|_| r.last.ready >= Ready::Now)?;
        let up_to = |v: f32, most: u32| (v.ceil() as u32).clamp(1, most.max(1));
        let want = on.map_or(size, |(w, h)| (up_to(w, size.0), up_to(h, size.1)));
        if !r.player.as_ref()?.lend(want) {
            return None;
        }
        r.show.film.turn(Instant::now(), r.seen);
        let still = r.show.film.still()?;
        Some((still.smaller(still.level(want.0, want.1)), (size.0 as f32, size.1 as f32), !r.foreign.is_on()))
    }

    pub(super) fn film_state(&self, n: NodeId) -> rf_script::Film {
        let muted = self.doc.attr(n, "muted").is_some();
        let Some(r) = self.media.as_ref().and_then(|m| m.reels.get(&n)) else {
            return rf_script::Film { muted, ..Default::default() };
        };
        let s = &r.last;
        // The time runs on between the events, but everything else has to agree with those that were told.
        let live = r.player.as_ref().map(Player::status);
        let position = live.as_ref().filter(|_| s.content.is_some() && !s.seeking).map_or(s.position, |l| l.position);
        let buffered: Vec<(f64, f64)> = live.as_ref().map_or(&s.buffered, |l| &l.buffered).iter().map(|b| (seconds(b.start), seconds(b.end))).collect();
        // What the script says about its own film counts at once.
        let length = match r.feed.as_ref().filter(|f| f.described()) {
            Some(f) => Some(f.duration()).filter(|d| d.is_finite()),
            None => r.length(),
        };
        let known = s.content.is_some() || r.feed.as_ref().is_some_and(|f| f.described());
        let end = buffered.last().map_or(0.0, |r| r.1);
        // Where a live film may go is what the script says, together with what is there.
        let seekable = match (length, r.feed.as_ref().and_then(|f| f.live())) {
            (Some(l), _) => (0.0, l),
            (None, Some((a, b))) => (a.min(buffered.first().map_or(a, |r| r.0)), b.max(end)),
            (None, None) => (0.0, end),
        };
        rf_script::Film {
            paused: r.paused,
            ended: s.ended && self.doc.attr(n, "loop").is_none(),
            seeking: s.seeking,
            ready: s.ready as u8,
            network: r.network,
            duration: if !known { f64::NAN } else { length.unwrap_or(f64::INFINITY) },
            now: r.jump.unwrap_or(seconds(position)),
            volume: r.volume,
            muted: r.muted,
            speed: r.speed,
            size: r.show.size.unwrap_or_default(),
            src: r.url.clone(),
            buffered,
            seekable: Some(seekable).filter(|_| known || r.feed.as_ref().is_some_and(|f| f.live().is_some())).into_iter().filter(|r| r.1 > r.0).collect(),
            played: joined(r.played.clone()),
            error: r.error.clone(),
            frames: (s.shown + s.dropped, s.dropped + r.show.film.missed().min(s.shown)),
            shown: seconds(r.show.film.still().filter(|_| r.seen).map_or(s.drawn, |p| p.time)),
        }
    }

    // --- Controls ---

    pub(crate) fn has_controls(&self, n: NodeId) -> bool {
        is_media(&self.doc, n) && (self.doc.attr(n, "controls").is_some() || self.state.full == Some(n) && self.is_film(n))
    }

    fn film_look<T>(&self, n: NodeId, f: impl FnOnce(&Look) -> T) -> Option<T> {
        let r = self.media.as_ref()?.reels.get(&n)?;
        let (_, area) = self.hole(n)?;
        let failed = r.error.is_some() || r.last.failure.is_some() && r.network == NO_SOURCE && !r.choosing;
        let trouble = if !failed {
            None
        } else if let Some(why) = decoder::trouble() {
            Some(why)
        } else if matches!(r.last.failure, Some(Failure::Network(_))) {
            Some("The file couldn't be loaded")
        } else if self.is_film(n) {
            Some("This video can't be played")
        } else {
            Some("This sound can't be played")
        };
        let loaded: Vec<(f64, f64)> = r.last.buffered.iter().map(|b| (seconds(b.start), seconds(b.end))).collect();
        let look = Look {
            size: (area.w(), area.h()),
            video: self.is_film(n),
            sound: r.has_sound(),
            playing: !r.paused,
            full: self.state.full == Some(n),
            now: r.target.or(r.jump).unwrap_or(seconds(r.last.position)),
            length: r.length(),
            loaded: &loaded,
            volume: if r.muted { 0.0 } else { r.volume },
            hover: r.hover,
            trouble,
        };
        Some(f(&look))
    }

    /// Draws the controls again if they should look different. They hide while the film plays and the mouse rests.
    fn see(&mut self, n: NodeId) {
        let film = self.is_film(n);
        let controls = self.has_controls(n);
        let held = matches!(self.drag, Some(Drag::Film(d, _)) if d == n);
        let Some(r) = self.known_reel(n) else { return };
        if !controls && r.drawn.is_empty() {
            r.until = None;
            return;
        }
        if r.until.is_some_and(|u| u <= Instant::now()) {
            r.until = None;
            r.hover = r.hover.filter(|_| r.paused || held);
        }
        let failed = r.error.is_some() || r.last.failure.is_some();
        let visible = controls && (!film || r.paused || held || r.until.is_some() || failed);
        let drawing = if visible { self.film_look(n, |l| l.draw()).unwrap_or_default() } else { String::new() };
        let Some(fonts) = self.fonts.clone() else { return };
        let r = self.reel(n);
        if r.drawn != drawing {
            *r.show.controls.borrow_mut() = rf_svg::image(&drawing, None, &fonts, &|_| None).map(Rc::new);
            r.drawn = drawing;
            self.media.iter().for_each(|m| m.fresh.set(true));
        }
    }

    /// After a new layout the controls may have another size.
    pub(super) fn films_laid(&mut self) {
        for n in self.films() {
            self.see(n);
            self.film_place(n);
        }
    }

    /// The first picture is made a little before anybody can see the film, and in the right size at once. Films further away wait.
    fn film_place(&mut self, n: NodeId) {
        if !self.known_reel(n).is_some_and(|r| r.player.is_some() && !r.seen && r.last.shown == 0) {
            return;
        }
        let (Some((_, area)), Some((x, y))) = (self.hole(n), self.corner(n)) else { return };
        let (w, h) = self.size;
        if x < w && x + area.w() > 0.0 && y < 2.0 * h && y + area.h() > -h {
            let size = ((area.w() * self.ratio) as u32, (area.h() * self.ratio) as u32);
            let r = self.reel(n);
            r.seen = true;
            r.player.iter().for_each(|p| p.set_size(size, false));
        }
    }

    /// The part of the controls of the film `n` under the point `at`, if they are shown.
    fn film_part(&self, n: NodeId, at: (f32, f32)) -> Option<Part> {
        if !self.has_controls(n) || self.media.as_ref()?.reels.get(&n)?.drawn.is_empty() {
            return None;
        }
        let c = self.corner(n)?;
        self.film_look(n, |l| l.plan().at((at.0 - c.0, at.1 - c.1)))?
    }

    /// Something is under the mouse. Controls come up there. `moved` when the mouse did that, and not the page under it.
    pub(crate) fn film_pointed(&mut self, moved: bool) {
        if self.media.is_none() {
            return;
        }
        let under = self.state.hover.filter(|&n| self.has_controls(n));
        for n in self.films() {
            let here = under == Some(n);
            let part = self.mouse.filter(|_| here).and_then(|at| self.film_part(n, at));
            // Also under the controls that a page has made itself. Starting a decoder takes longer than a click. A film that comes to
            // rest is painted once more, which must not wake it.
            let near = self.mouse.zip(self.window_rect(n)).is_some_and(|((x, y), r)| r.x0 <= x && x < r.x1 && r.y0 <= y && y < r.y1);
            let r = self.reel(n);
            r.player.iter().filter(|_| moved && near && r.paused).for_each(Player::expect);
            if here {
                r.until = Some(Instant::now() + LINGER);
            } else if r.until.is_some() && r.hover.is_some() {
                r.until = Some(Instant::now());
            }
            r.hover = part;
            self.see(n);
        }
    }

    /// A press on the controls. `false` means it belongs to the page.
    pub(crate) fn film_press(&mut self, n: NodeId, at: (f32, f32)) -> Option<Act> {
        let part = self.film_part(n, at)?;
        self.free_sound();
        self.set_focus(Some(n), false);
        self.selection = None;
        self.drag = Some(Drag::Film(n, part));
        self.film_dragged(n, part, at);
        Some(Act::Done)
    }

    pub(crate) fn film_dragged(&mut self, n: NodeId, part: Part, at: (f32, f32)) {
        let Some(c) = self.corner(n) else { return };
        let Some(k) = self.film_look(n, |l| l.plan().share(part, at.0 - c.0)).flatten() else { return };
        match part {
            Part::Volume => {
                self.film_ask(n, Play::Volume(k));
                self.film_mute(n, k == 0.0);
            }
            Part::Seek => {
                let r = self.reel(n);
                let to = k * r.length().unwrap_or(0.0);
                r.target = Some(to);
                // The film follows the hand as fast as it can, one place at a time.
                if !r.status().seeking {
                    self.film_seek(n, to);
                }
            }
            _ => {}
        }
        self.see(n);
    }

    /// The button pressed over the controls has been let go.
    pub(crate) fn film_released(&mut self, n: NodeId, part: Part, at: (f32, f32)) -> Act {
        if part == Part::Seek {
            let r = self.reel(n);
            let there = seconds(r.status().position);
            // Usually the press has already taken the film there.
            if let Some(to) = r.target.take().filter(|to| (to - there).abs() > 0.001) {
                self.film_seek(n, to);
            }
        } else if self.film_part(n, at) == Some(part) {
            match part {
                Part::Play => self.film_toggle(n),
                Part::Mute => {
                    let on = !self.reel(n).muted;
                    self.film_mute(n, on);
                    if !on && self.reel(n).volume == 0.0 {
                        self.film_ask(n, Play::Volume(0.5));
                    }
                }
                Part::Full => return self.film_full(n),
                _ => {}
            }
        }
        self.see(n);
        Act::Done
    }

    /// A click on the picture itself. The second of two quick ones fills the screen.
    pub(crate) fn film_clicked(&mut self, n: NodeId, clicks: u8) -> Option<Act> {
        if !self.is_film(n) || !self.has_controls(n) {
            return None;
        }
        self.film_toggle(n);
        Some(if clicks == 2 { self.film_full(n) } else { Act::Done })
    }

    fn film_full(&mut self, n: NodeId) -> Act {
        let on = self.state.full != Some(n);
        // Giving the screen back waits for the window, which tells every frame about it.
        if on {
            self.set_full(Some(n));
        }
        Act::Full(on)
    }

    /// Keys for the film with focus, or for the one that fills the screen.
    pub(crate) fn film_key(&mut self, key: &Key, mods: Mods) -> Option<Act> {
        let n = self.state.focus.filter(|&n| self.has_controls(n)).or(self.state.full.filter(|&n| self.has_controls(n)))?;
        if mods.ctrl || mods.alt {
            return None;
        }
        self.free_sound();
        let r = self.reel(n);
        r.until = Some(Instant::now() + LINGER);
        let (now, length, volume) = (r.target.unwrap_or(seconds(r.status().position)), r.length().unwrap_or(f64::MAX), r.volume);
        let mut act = Act::Done;
        match key {
            Key::Text(t) => match &*t.to_lowercase() {
                " " | "k" => self.film_toggle(n),
                "m" => {
                    let on = !r.muted;
                    self.film_mute(n, on);
                }
                "f" if self.is_film(n) => act = self.film_full(n),
                _ => return None,
            },
            Key::Enter => self.film_toggle(n),
            Key::Left => self.film_seek(n, (now - 5.0).max(0.0)),
            Key::Right => self.film_seek(n, (now + 5.0).min(length)),
            Key::Home => self.film_seek(n, 0.0),
            Key::End if length < f64::MAX => self.film_seek(n, length),
            Key::Up | Key::Down => {
                let v = (volume + if *key == Key::Up { 0.1 } else { -0.1 }).clamp(0.0, 1.0);
                self.film_ask(n, Play::Volume(v));
                self.film_mute(n, v == 0.0);
            }
            _ => return None,
        }
        self.see(n);
        Some(act)
    }

    // --- The whole screen ---

    /// Lets the element fill the page's window. The window itself grows when the shell gets `Act::Full`.
    pub(super) fn set_full(&mut self, n: Option<NodeId>) {
        let old = self.state.full;
        if old == n {
            return;
        }
        let chain = |n: NodeId| [n].into_iter().chain(self.doc.flat_ancestors(n));
        let mut touched: Vec<NodeId> = old.into_iter().chain(n).flat_map(chain).collect();
        touched.sort_by_key(|n| n.index());
        touched.dedup();
        self.change(rf_css::selector::stir::FULL, &touched, |p| p.state.full = n);
        self.restyle.extend(&touched);
        // The backdrop is a box of its own, made together with the element.
        for f in old.into_iter().chain(n).filter(|&n| self.doc.is_connected(n)).collect::<Vec<_>>() {
            self.refill(f);
            if let Some(r) = self.known_reel(f) {
                r.until = Some(Instant::now() + LINGER);
            }
        }
    }

    /// The window has taken the whole screen, or given it back. Scripts hear about it now, when the new size is known.
    pub fn filled(&mut self, on: bool) {
        self.each_kid(|p| p.filled(on));
        let Some(n) = self.state.full else { return };
        if !on {
            self.set_full(None);
        }
        self.tell(n, "fullscreenchange");
    }

    /// For tests: whether the first film rests without a decoder, and how many pictures it has shown.
    pub fn film_rests(&self) -> Option<(bool, u64)> {
        let s = self.media.as_ref()?.reels.values().find_map(|r| r.player.as_ref())?.status();
        Some((s.rests, s.shown))
    }

    /// Whether some element of the page fills the screen.
    pub fn is_full(&self) -> bool {
        self.state.full.is_some()
    }

    /// Makes room for the films of a page that has no scripts to find them.
    pub(super) fn films_settle(&mut self, loader: &crate::Loader) {
        let list: Vec<NodeId> = self.doc.descendants(NodeId::ROOT).filter(|&n| is_media(&self.doc, n)).collect();
        if !list.is_empty() {
            self.rooted(loader);
            list.into_iter().for_each(|n| self.film_found(n));
        }
    }

    /// Whether some film is still on its way to its first picture.
    pub(super) fn films_opening(&self) -> bool {
        let blank = |r: &Reel| r.seen && r.last.shown == 0 && r.last.failure.is_none() && r.last.content.as_ref().is_some_and(|c| c.video);
        self.media.iter().flat_map(|m| m.reels.values()).any(|r| r.opening() || blank(r))
    }

    /// Whether `load` still waits for a film.
    pub(super) fn films_awaited(&self) -> bool {
        self.media.iter().flat_map(|m| m.reels.values()).any(|r| r.awaited && !r.held && r.opening())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_are_judged_by_container_and_codecs() {
        for (kind, answer) in [
            ("video/mp4", "maybe"),
            ("video/mp4; codecs=\"avc1.42E01E, mp4a.40.2\"", "probably"),
            ("video/mp4;codecs=avc1.42E01E", "probably"),
            ("video/webm; codecs=\"vp9, opus\"", "probably"),
            ("video/webm; codecs=\"avc1.42E01E\"", ""),
            ("video/mp4; codecs=\"mp4a.40\"", ""),
            ("video/ogg; codecs=\"theora\"", ""),
            ("audio/mpeg", "probably"),
            ("audio/wav; codecs=\"1\"", "probably"),
            ("application/x-mpegURL", ""),
            ("application/vnd.apple.mpegurl", ""),
            ("", ""),
            ("nonsense", ""),
        ] {
            assert_eq!(can_play(kind), answer, "{kind}");
        }
    }

    #[test]
    fn played_ranges_join() {
        assert_eq!(joined(vec![(3.0, 4.0), (0.0, 1.0), (0.5, 2.0), (5.0, 5.0)]), [(0.0, 2.0), (3.0, 4.0)]);
    }
}
