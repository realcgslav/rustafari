//! The clipboard, the primary selection and dragging on Wayland.
//!
//! `winit` knows none of them, so this has a queue of its own on the connection of the window. One thread listens; whoever reads or
//! writes the data of another program does it on a thread that nobody waits for, so a program that hangs can't stop the browser.
//! `smithay-clipboard`, which was here before, carried only text, waited for the other program without end and knew no dragging.

use crate::clipboard::Carried;
use rf_engine::{COPY, Freight, LINK, Load, MOVE, Parcel};
use std::{
    ffi::c_void,
    fs::File,
    io::{ErrorKind, PipeWriter, Read, Write, pipe},
    os::fd::{AsFd, OwnedFd},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    thread::{JoinHandle, sleep, spawn},
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    backend::Backend,
    delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::WlCallback,
        wl_compositor::WlCompositor,
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1 as MarkManager,
    zwp_primary_selection_device_v1::{self as mark_device, ZwpPrimarySelectionDeviceV1 as MarkDevice},
    zwp_primary_selection_offer_v1::{self as mark_offer, ZwpPrimarySelectionOfferV1 as MarkOffer},
    zwp_primary_selection_source_v1::{self as mark_source, ZwpPrimarySelectionSourceV1 as MarkSource},
};

/// No more than this comes from another program at once.
const MOST: u64 = 256 << 20;
/// The names under which programs offer plain text, the best first. The last ones come from X11.
const TEXT: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];

type Tell = Arc<dyn Fn(Carried) + Send + Sync>;
/// What an offer has told about itself: the kinds of its data and what may be done with it.
#[derive(Default)]
struct Told(Mutex<(Vec<String>, Option<DndAction>)>);

impl Told {
    fn get(&self) -> MutexGuard<'_, (Vec<String>, Option<DndAction>)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The browser's end.
pub struct Desk {
    all: Arc<Mutex<Inner>>,
    conn: Connection,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Inner {
    tools: Option<Tools>,
    seats: Vec<Seat>,
    /// The seat that was used last.
    last: usize,
    /// What the browser itself has copied and marked, as long as nobody else has.
    copied: Option<(WlDataSource, Arc<Load>)>,
    marked: Option<(MarkSource, Arc<Load>)>,
    /// What is carried out of the window, with its little picture.
    lifted: Option<(WlDataSource, WlSurface)>,
    /// What the system would do with it now.
    done: u8,
    /// What is over the window, and what was dropped on it and is still being taken.
    over: Vec<Over>,
    /// Counts what has been over the window.
    turn: u32,
    quit: bool,
}

/// What the system offers to the whole connection.
struct Tools {
    qh: QueueHandle<Ear>,
    data: WlDataDeviceManager,
    marks: Option<MarkManager>,
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    tell: Tell,
}

struct Seat {
    seat: WlSeat,
    name: u32,
    device: WlDataDevice,
    marks: Option<MarkDevice>,
    hands: (Option<WlPointer>, Option<WlKeyboard>),
    /// The numbers of the last input and of the last press. The system believes only who names them.
    serial: u32,
    press: u32,
    /// The window under the mouse.
    surface: Option<WlSurface>,
    offer: Option<WlDataOffer>,
    mark: Option<MarkOffer>,
}

/// Something held over the window.
struct Over {
    turn: u32,
    offer: WlDataOffer,
    serial: u32,
    allowed: DndAction,
    chosen: DndAction,
    /// What was last answered, so that every movement doesn't answer anew.
    said: Option<DndAction>,
    dropped: bool,
}

/// Whoever listens. Its events arrive on the thread of this module.
struct Ear(Arc<Mutex<Inner>>);

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn kinds(offer: &impl Proxy) -> Vec<String> {
    offer.data::<Told>().map(|t| t.get().0.clone()).unwrap_or_default()
}

/// The effects as the system knows them. It has no links, so those are copied.
fn action(effect: u8) -> DndAction {
    let mut a = DndAction::empty();
    a.set(DndAction::Copy, effect & (COPY | LINK) != 0);
    a.set(DndAction::Move, effect & MOVE != 0);
    a
}

fn effect(a: DndAction) -> u8 {
    let link = if a.contains(DndAction::Copy) { COPY } else { 0 };
    link | if a.contains(DndAction::Move) { MOVE } else { 0 }
}

impl Desk {
    /// Listens on the connection of the window. `display` has to live longer than the result.
    ///
    /// # Safety
    /// `display` is a live `wl_display`.
    pub unsafe fn new(display: *mut c_void, tell: impl Fn(Carried) + Send + Sync + 'static) -> Desk {
        // SAFETY: the caller promises that the display is alive, and `Drop` ends the thread before the display goes away.
        let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
        let all = Arc::new(Mutex::new(Inner::default()));
        let (c, ear, tell) = (conn.clone(), Ear(all.clone()), Arc::new(tell));
        let thread = spawn(move || {
            if let Err(e) = listen(&c, ear, tell) {
                eprintln!("no clipboard: {e}");
            }
        });
        Desk { all, conn, thread: Some(thread) }
    }

    /// Runs a request and sends it at once.
    fn ask<T>(&self, f: impl FnOnce(&mut Inner) -> Option<T>) -> Option<T> {
        let out = f(&mut lock(&self.all));
        _ = self.conn.flush();
        out
    }

    pub fn copy(&self, load: Load) {
        self.ask(|a| {
            let t = a.tools.as_ref()?;
            let s = a.seats.get(a.last)?;
            let load = Arc::new(load);
            let source = t.data.create_data_source(&t.qh, load.clone());
            offered(&load).into_iter().for_each(|k| source.offer(k));
            s.device.set_selection(Some(&source), s.serial);
            if let Some((old, _)) = a.copied.replace((source, load)) {
                old.destroy();
            }
            Some(())
        });
    }

    /// Text that the middle button pastes.
    pub fn mark(&self, text: &str) {
        self.ask(|a| {
            if a.marked.as_ref().is_some_and(|m| m.1.text("text/plain") == Some(text)) {
                return None;
            }
            let t = a.tools.as_ref()?;
            let s = a.seats.get(a.last)?;
            let load = Arc::new(Load::plain(text));
            let source = t.marks.as_ref()?.create_source(&t.qh, load.clone());
            offered(&load).into_iter().for_each(|k| source.offer(k));
            s.marks.as_ref()?.set_selection(Some(&source), s.serial);
            if let Some((old, _)) = a.marked.replace((source, load)) {
                old.destroy();
            }
            Some(())
        });
    }

    /// Asks for what is on the clipboard, or for the marked text. `then` gets it on another thread, unless the browser itself owns it.
    pub fn paste(&self, marked: bool, then: impl FnOnce(Load) + Send + 'static) {
        let pipes = {
            let a = lock(&self.all);
            let own = if marked { a.marked.as_ref().map(|m| m.1.clone()) } else { a.copied.as_ref().map(|c| c.1.clone()) };
            if let Some(load) = own {
                drop(a);
                return then((*load).clone());
            }
            // The offer belongs to the seat that has the keyboard, and only one has it.
            match marked {
                true => a.seats.iter().find_map(|s| s.mark.as_ref()).map(|o| fetch(&kinds(o), |k, fd| o.receive(k, fd.as_fd()))),
                false => a.seats.iter().find_map(|s| s.offer.as_ref()).map(|o| fetch(&kinds(o), |k, fd| o.receive(k, fd.as_fd()))),
            }
        };
        _ = self.conn.flush();
        match pipes {
            Some(p) => _ = spawn(move || then(gather(p))),
            None => then(Load::default()),
        }
    }

    /// Gives what the mouse carries to the system. `icon` is a picture with transparency, and `k` how many of its pixels make one of the window.
    pub fn lift(&self, f: &Freight, icon: Option<(usize, usize, Vec<u32>)>, k: i32) {
        self.ask(|a| {
            let t = a.tools.as_ref()?;
            let s = a.seats.get(a.last)?;
            let source = t.data.create_data_source(&t.qh, Arc::new(outward(&f.load)));
            offered(source.data::<Arc<Load>>()?).into_iter().for_each(|k| source.offer(k));
            // A page may drag something without any data. The system needs a kind that the window can accept all the same.
            source.offer("application/x-rustafari".into());
            if source.version() >= 3 {
                // Unless the page has decided, everything may happen that this thing allows.
                source.set_actions(action(match f.allowed {
                    rf_engine::UNSET if f.moves => COPY | MOVE,
                    rf_engine::UNSET => COPY,
                    a => a,
                }));
            }
            let flag = t.compositor.as_ref()?.create_surface(&t.qh, ());
            s.device.start_drag(Some(&source), s.surface.as_ref()?, Some(&flag), s.press);
            if let Some(b) = icon.and_then(|(w, h, px)| buffer(t, w, h, &px)) {
                flag.set_buffer_scale(k);
                flag.attach(Some(&b), 0, 0);
                flag.damage(0, 0, i32::MAX, i32::MAX);
                if flag.version() >= 5 {
                    // A little beside the mouse, so that it doesn't cover what lies under it.
                    flag.offset(12, 10);
                }
                flag.commit();
            }
            a.lifted = Some((source, flag));
            a.done = 0;
            Some(())
        });
    }

    /// Tells the system what would become of what is held over the window, 0 when nobody wants it.
    pub fn answer(&self, turn: u32, effect: u8) {
        self.ask(|a| {
            let o = a.over.iter_mut().find(|o| o.turn == turn)?;
            // With Ctrl the system has chosen to copy by itself. Asking for a copy would keep it after Ctrl goes up.
            let forced = o.said == Some(DndAction::Move) && o.chosen == DndAction::Copy && effect != 0;
            let want = if forced { DndAction::Move } else { action(effect) };
            if o.said.replace(want) != Some(want) {
                o.offer.accept(o.serial, if want.is_empty() { None } else { kinds(&o.offer).into_iter().next() });
                if o.offer.version() >= 3 {
                    o.offer.set_actions(if want.is_empty() { want } else { o.allowed & (DndAction::Copy | DndAction::Move) }, want);
                }
            }
            Some(())
        });
    }

    /// The thing over the window has been taken.
    pub fn taken(&self, turn: u32, effect: u8) {
        self.ask(|a| {
            let o = a.over.swap_remove(a.over.iter().position(|o| o.turn == turn)?);
            // Ending a thing that nobody has taken is an error for which the system closes the window.
            if effect != 0 && o.offer.version() >= 3 && !o.chosen.is_empty() && o.said.is_some_and(|s| !s.is_empty()) {
                o.offer.finish();
            }
            o.offer.destroy();
            Some(())
        });
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let qh = {
            let mut a = lock(&self.all);
            a.quit = true;
            a.tools.as_ref().map(|t| t.qh.clone())
        };
        // The answer to this wakes the thread. The connection is about to close, so the thread has to be gone by then.
        if let Some(qh) = qh {
            self.conn.display().sync(&qh, ());
            _ = self.conn.flush();
        }
        if let Some(t) = self.thread.take() {
            _ = t.join();
        }
    }
}

/// Hears events until the browser ends.
fn listen(conn: &Connection, mut ear: Ear, tell: Tell) -> Result<(), Box<dyn std::error::Error>> {
    let (globals, mut queue) = registry_queue_init::<Ear>(conn)?;
    let qh = queue.handle();
    let tools = Tools {
        data: globals.bind(&qh, 1..=3, ())?,
        marks: globals.bind(&qh, 1..=1, ()).ok(),
        compositor: globals.bind(&qh, 1..=6, ()).ok(),
        shm: globals.bind(&qh, 1..=1, ()).ok(),
        qh: qh.clone(),
        tell,
    };
    let seats: Vec<_> = globals.contents().with_list(|l| l.iter().filter(|g| g.interface == WlSeat::interface().name).map(|g| (g.name, g.version)).collect());
    {
        let mut a = lock(&ear.0);
        a.tools = Some(tools);
        seats.into_iter().for_each(|(name, version)| a.seat(globals.registry(), name, version));
    }
    while !lock(&ear.0).quit {
        queue.blocking_dispatch(&mut ear)?;
    }
    Ok(())
}

impl Inner {
    fn seat(&mut self, r: &WlRegistry, name: u32, version: u32) {
        let Some(t) = &self.tools else { return };
        let seat: WlSeat = r.bind(name, version.min(5), &t.qh, ());
        let device = t.data.get_data_device(&seat, &t.qh, ());
        let marks = t.marks.as_ref().map(|m| m.get_device(&seat, &t.qh, ()));
        self.seats.push(Seat { seat, name, device, marks, hands: (None, None), serial: 0, press: 0, surface: None, offer: None, mark: None });
    }

    fn used(&mut self, serial: u32, own: impl Fn(&Seat) -> bool) -> Option<&mut Seat> {
        self.last = self.seats.iter().position(own)?;
        let s = &mut self.seats[self.last];
        s.serial = serial;
        Some(s)
    }

    fn tell(&self, c: Carried) {
        if let Some(t) = &self.tools {
            (t.tell)(c);
        }
    }

    /// What was carried out of the window has found its end.
    fn landed(&mut self, source: &WlDataSource, done: u8) {
        if let Some((s, flag)) = self.lifted.take_if(|l| l.0 == *source) {
            s.destroy();
            flag.destroy();
            self.tell(Carried::Done(done));
        }
    }
}

/// What may leave the browser. A page could offer a file of the reader's by its address, and the program that gets it would read it.
fn outward(load: &Load) -> Load {
    let mut l = Load { files: vec![], ..load.clone() };
    for t in l.texts.iter_mut().filter(|t| t.0 == "text/uri-list") {
        let web = |s: &&str| s.starts_with("http://") || s.starts_with("https://");
        t.1 = t.1.lines().filter(web).map(|s| format!("{s}\r\n")).collect();
    }
    l.texts.retain(|t| !t.1.is_empty());
    l
}

/// The kinds under which a load is offered to other programs.
fn offered(load: &Load) -> Vec<String> {
    let mut all = Vec::new();
    for (k, _) in &load.texts {
        match &**k {
            "text/plain" => all.extend(TEXT.map(str::to_owned)),
            "text/html" | "text/uri-list" => all.push(k.clone()),
            _ => {}
        }
    }
    all
}

/// Writes one kind of a load to whoever asked for it.
fn give(load: &Arc<Load>, kind: String, fd: OwnedFd) {
    let load = load.clone();
    spawn(move || {
        let kind = if TEXT.contains(&&*kind) { "text/plain" } else { &kind };
        let (mut to, mut rest) = (File::from(fd), load.text(kind).unwrap_or_default().as_bytes());
        // GTK gives a pipe that says "later" when it is full, and not one that waits. Whoever ignores it sends 64 KB and no more.
        // The other program may also go away in the middle, or stop reading for good.
        let mut idle = 0;
        while !rest.is_empty() && idle < 30_000 {
            match to.write(rest) {
                Ok(n) => (rest, idle) = (&rest[n..], 0),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    idle += 1;
                    sleep(Duration::from_millis(1));
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    });
}

/// Orders the kinds that the browser understands. Every one comes through a pipe of its own.
fn fetch(kinds: &[String], ask: impl Fn(String, &PipeWriter)) -> Vec<(String, std::io::PipeReader)> {
    let has = |k: &str| kinds.iter().any(|x| x == k);
    let text = TEXT.into_iter().find(|k| has(k));
    let image = ["image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp"].into_iter().find(|k| has(k));
    let other = ["text/html", "text/uri-list"].into_iter().filter(|k| has(k));
    text.into_iter().chain(other).chain(image).filter_map(|k| {
        let (r, w) = pipe().ok()?;
        ask(k.to_owned(), &w);
        Some((k.to_owned(), r))
    }).collect()
}

/// Reads what was ordered. A program that has gone away closes its pipes, so what it hasn't sent is empty.
fn gather(pipes: Vec<(String, std::io::PipeReader)>) -> Load {
    let mut load = Load::default();
    for (kind, r) in pipes {
        let mut data = Vec::new();
        if r.take(MOST).read_to_end(&mut data).is_err() || data.is_empty() {
            continue;
        }
        if let Some(what) = kind.strip_prefix("image/") {
            load.files.push(Parcel::Made { name: format!("image.{what}"), kind, data: data.into() });
            continue;
        }
        // Some programs end the text with a zero, as in C.
        let text = if kind == "STRING" { data.iter().map(|&b| b as char).collect() } else { String::from_utf8_lossy(&data).into_owned() };
        let text = text.trim_end_matches('\0').to_owned();
        if kind == "text/uri-list" {
            let (files, links): (Vec<_>, Vec<_>) = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).partition(|l| l.starts_with("file:"));
            load.files.extend(Freight::files(&files.into_iter().filter_map(path).collect::<Vec<_>>()).load.files);
            if !links.is_empty() {
                load.texts.push((kind, links.join("\r\n")));
            }
        } else {
            load.texts.push((if TEXT.contains(&&*kind) { "text/plain".into() } else { kind }, text));
        }
    }
    // File managers add the paths as a text. A page may read a file it was given, but where it lies on the disk is not its business.
    if load.files.iter().any(|f| matches!(f, Parcel::Disk(_))) {
        load.files.retain(|f| matches!(f, Parcel::Disk(_)));
        load.texts.clear();
    }
    load
}

/// The path in the address of a file on this computer.
fn path(url: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = url.strip_prefix("file:")?;
    // `file:/a`, `file:///a` and `file://name/a` all happen.
    let path = if let Some(r) = rest.strip_prefix("//") { &r[r.find('/')?..] } else { rest };
    Some(std::ffi::OsString::from_vec(rf_net::percent_decode(path).into()).into())
}

/// A picture as the system takes it: through a file that has no name.
fn buffer(t: &Tools, w: usize, h: usize, px: &[u32]) -> Option<WlBuffer> {
    let at = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(format!("rustafari-{}", std::process::id()));
    let mut f = File::options().read(true).write(true).create_new(true).open(&at).ok()?;
    std::fs::remove_file(&at).ok()?;
    f.write_all(&px.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>()).ok()?;
    let pool = t.shm.as_ref()?.create_pool(f.as_fd(), (w * h * 4) as i32, &t.qh, ());
    let b = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, Format::Argb8888, &t.qh, ());
    pool.destroy();
    Some(b)
}

// --- Events ---

impl Dispatch<WlRegistry, GlobalListContents> for Ear {
    fn event(ear: &mut Ear, r: &WlRegistry, e: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Ear>) {
        let mut a = lock(&ear.0);
        match e {
            wl_registry::Event::Global { name, interface, version } if interface == WlSeat::interface().name => a.seat(r, name, version),
            wl_registry::Event::GlobalRemove { name } => {
                a.seats.retain(|s| s.name != name);
                a.last = 0;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for Ear {
    fn event(ear: &mut Ear, seat: &WlSeat, e: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Ear>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e else { return };
        let mut a = lock(&ear.0);
        let Some(s) = a.seats.iter_mut().find(|s| s.seat == *seat) else { return };
        if c.contains(wl_seat::Capability::Pointer) {
            s.hands.0.get_or_insert_with(|| seat.get_pointer(qh, ()));
        }
        if c.contains(wl_seat::Capability::Keyboard) {
            s.hands.1.get_or_insert_with(|| seat.get_keyboard(qh, ()));
        }
    }
}

impl Dispatch<WlPointer, ()> for Ear {
    fn event(ear: &mut Ear, p: &WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Ear>) {
        let own = |s: &Seat| s.hands.0.as_ref() == Some(p);
        match e {
            wl_pointer::Event::Enter { surface, .. } => {
                if let Some(s) = lock(&ear.0).seats.iter_mut().find(|s| own(s)) {
                    s.surface = Some(surface);
                }
            }
            wl_pointer::Event::Button { serial, state, .. } => {
                if let Some(s) = lock(&ear.0).used(serial, own)
                    && state == WEnum::Value(wl_pointer::ButtonState::Pressed)
                {
                    s.press = serial;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Ear {
    fn event(ear: &mut Ear, k: &WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Ear>) {
        // Only what the reader does counts. Coming to the window doesn't.
        if let wl_keyboard::Event::Key { serial, .. } = e {
            lock(&ear.0).used(serial, |s| s.hands.1.as_ref() == Some(k));
        }
    }
}

impl Dispatch<WlDataDevice, ()> for Ear {
    fn event(ear: &mut Ear, d: &WlDataDevice, e: wl_data_device::Event, _: &(), conn: &Connection, _: &QueueHandle<Ear>) {
        let mut a = lock(&ear.0);
        match e {
            wl_data_device::Event::Selection { id } => {
                if let Some(s) = a.seats.iter_mut().find(|s| s.device == *d)
                    && let Some(old) = std::mem::replace(&mut s.offer, id)
                {
                    old.destroy();
                }
            }
            wl_data_device::Event::Enter { serial, x, y, id, .. } => {
                let at = (x as f32, y as f32);
                a.turn += 1;
                let turn = a.turn;
                let Some(offer) = id else { return };
                // It comes before this, together with the kinds. Old systems only know copying.
                let allowed = offer.data::<Told>().and_then(|t| t.get().1).unwrap_or(DndAction::Copy);
                let own = a.lifted.is_some();
                a.tell(Carried::Enter { turn, at, own });
                if !own && let Some(t) = &a.tools {
                    let (pipes, tell) = (fetch(&kinds(&offer), |k, fd| offer.receive(k, fd.as_fd())), t.tell.clone());
                    _ = conn.flush();
                    let allowed = effect(allowed) | LINK;
                    spawn(move || tell(Carried::Brought { turn, freight: Freight { load: gather(pipes), allowed, ..Freight::default() } }));
                }
                a.over.push(Over { turn, offer, serial, allowed, chosen: DndAction::empty(), said: None, dropped: false });
            }
            wl_data_device::Event::Motion { x, y, .. } => a.tell(Carried::Move((x as f32, y as f32))),
            wl_data_device::Event::Leave => {
                // After a drop the offer is still being read.
                if let Some(i) = a.over.iter().position(|o| !o.dropped) {
                    a.over.swap_remove(i).offer.destroy();
                    a.tell(Carried::Leave);
                }
            }
            wl_data_device::Event::Drop => {
                a.over.iter_mut().for_each(|o| o.dropped = true);
                a.tell(Carried::Drop);
            }
            _ => {}
        }
    }

    event_created_child!(Ear, WlDataDevice, [wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Default::default())]);
}

impl Dispatch<WlDataOffer, Told> for Ear {
    fn event(ear: &mut Ear, o: &WlDataOffer, e: wl_data_offer::Event, told: &Told, _: &Connection, _: &QueueHandle<Ear>) {
        match e {
            wl_data_offer::Event::Offer { mime_type } => told.get().0.push(mime_type),
            wl_data_offer::Event::SourceActions { source_actions: WEnum::Value(s) } => told.get().1 = Some(s),
            wl_data_offer::Event::Action { dnd_action: WEnum::Value(s) } => {
                let mut a = lock(&ear.0);
                if let Some(over) = a.over.iter_mut().find(|x| x.offer == *o) {
                    over.chosen = s;
                    // The keyboard is silent during a drag, so this is how Ctrl is known.
                    let ctrl = s == DndAction::Copy && over.said == Some(DndAction::Move);
                    a.tell(Carried::Ctrl(ctrl));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, Arc<Load>> for Ear {
    fn event(ear: &mut Ear, s: &WlDataSource, e: wl_data_source::Event, load: &Arc<Load>, _: &Connection, _: &QueueHandle<Ear>) {
        let mut a = lock(&ear.0);
        match e {
            wl_data_source::Event::Send { mime_type, fd } => give(load, mime_type, fd),
            wl_data_source::Event::Action { dnd_action: WEnum::Value(d) } => a.done = effect(d),
            wl_data_source::Event::DndFinished => {
                let done = a.done;
                a.landed(s, done);
            }
            wl_data_source::Event::Cancelled => {
                // Somebody else has copied something, or nobody wanted what was carried.
                if a.copied.take_if(|c| c.0 == *s).is_some() {
                    s.destroy();
                }
                a.landed(s, 0);
            }
            _ => {}
        }
    }
}

impl Dispatch<MarkDevice, ()> for Ear {
    fn event(ear: &mut Ear, d: &MarkDevice, e: mark_device::Event, _: &(), _: &Connection, _: &QueueHandle<Ear>) {
        if let mark_device::Event::Selection { id } = e
            && let Some(s) = lock(&ear.0).seats.iter_mut().find(|s| s.marks.as_ref() == Some(d))
            && let Some(old) = std::mem::replace(&mut s.mark, id)
        {
            old.destroy();
        }
    }

    event_created_child!(Ear, MarkDevice, [mark_device::EVT_DATA_OFFER_OPCODE => (MarkOffer, Default::default())]);
}

impl Dispatch<MarkOffer, Told> for Ear {
    fn event(_: &mut Ear, _: &MarkOffer, e: mark_offer::Event, told: &Told, _: &Connection, _: &QueueHandle<Ear>) {
        if let mark_offer::Event::Offer { mime_type } = e {
            told.get().0.push(mime_type);
        }
    }
}

impl Dispatch<MarkSource, Arc<Load>> for Ear {
    fn event(ear: &mut Ear, s: &MarkSource, e: mark_source::Event, load: &Arc<Load>, _: &Connection, _: &QueueHandle<Ear>) {
        match e {
            mark_source::Event::Send { mime_type, fd } => give(load, mime_type, fd),
            mark_source::Event::Cancelled => {
                if lock(&ear.0).marked.take_if(|m| m.0 == *s).is_some() {
                    s.destroy();
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(Ear: ignore WlCallback);
delegate_noop!(Ear: ignore WlDataDeviceManager);
delegate_noop!(Ear: ignore MarkManager);
delegate_noop!(Ear: ignore WlCompositor);
delegate_noop!(Ear: ignore WlSurface);
delegate_noop!(Ear: ignore WlShm);
delegate_noop!(Ear: ignore WlShmPool);
delegate_noop!(Ear: ignore WlBuffer);
