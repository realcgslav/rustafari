//! Windows that scripts open, each in a tab of its own.
//!
//! Tabs don't share an engine, so a page never gets the other window itself, only an object from `platform.js` that can
//! send a message, go to an address, close, and tell whether it is closed. The address of the other page can be read
//! only from the same origin, and nothing more of it.

use crate::{
    Runtime, chunks, events, frames,
    host::{Order, Travel},
    messages::{self, Inbox, Mail, lock},
    shelf,
    world::{R, arg_text, dom_err, world},
};
use rf_js::{Args, Value, Vm};
use rf_net::Url;
use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// What the others may know of a tab, by its number.
#[derive(Default)]
pub(crate) struct Window {
    /// Who opened this one, as long as they may know of each other.
    opener: Option<Opener>,
    /// Whether a script opened it, so a script may close it too.
    made: bool,
    name: String,
    /// Empty until the first page comes.
    page: Option<Page>,
}

/// The page that opened a window. Many pages live in one tab, and not all of them may be trusted.
struct Opener {
    tab: u64,
    /// Only a page of this origin in that tab may find the window by its name, lead it or close it.
    origin: String,
    /// When it is not the top page, but one in a frame. The top page is found by its tab.
    frame: Option<Page>,
    /// The number of that frame.
    id: u64,
}

impl Opener {
    fn is(&self, me: &Me) -> bool {
        self.tab == me.tab && self.origin == me.origin
    }
}

/// The page whose script runs.
struct Me {
    tab: u64,
    origin: String,
}

struct Page {
    url: Url,
    origin: String,
    /// `Cross-Origin-Opener-Policy`: no ties to other origins.
    alone: bool,
    inbox: Option<Arc<Inbox>>,
}

/// A page came to a tab. `run` takes messages for its scripts.
pub fn enter(tab: u64, url: &Url, origin: &str, alone: bool, run: Option<&Runtime>) {
    let inbox = run.and_then(Runtime::world).map(|w| w.inbox());
    let all = shelf::mine();
    let mut all = lock(&all.windows);
    let w = all.entry(tab).or_default();
    // The empty page a window begins with belongs to whoever opened it.
    w.page = (url.scheme != "about").then(|| Page { url: url.clone(), origin: origin.to_owned(), alone, inbox });
    let apart = |a: Option<&Window>, b: Option<&Window>| match (a.and_then(|w| w.page.as_ref()), b.and_then(|w| w.page.as_ref())) {
        (Some(a), Some(b)) => a.origin != b.origin && (a.alone || b.alone),
        _ => false,
    };
    let ties: Vec<(u64, u64)> = all.iter().filter_map(|(&k, w)| Some((k, w.opener.as_ref()?.tab))).filter(|&(k, o)| o == tab || k == tab).collect();
    for (k, o) in ties {
        if apart(all.get(&k), all.get(&o)) {
            all.get_mut(&k).unwrap().opener = None;
        }
    }
}

/// The name that the tab was opened with.
pub fn name_of(tab: u64) -> String {
    lock(&shelf::mine().windows).get(&tab).map(|w| w.name.clone()).unwrap_or_default()
}

/// The page of a tab, or of a frame in it, changed its address without loading.
pub fn moved(tab: u64, frame: Option<u64>, url: &Url) {
    let all = shelf::mine();
    let mut all = lock(&all.windows);
    match frame {
        None => all.get_mut(&tab).and_then(|w| w.page.as_mut()).into_iter().for_each(|p| p.url = url.clone()),
        Some(f) => {
            drop(all);
            opened_by(f, |w| w.opener.as_mut().and_then(|o| o.frame.as_mut()).unwrap().url = url.clone());
        }
    }
}

/// The window with this name that a page of this origin in the tab opened, if it is still there. Others in the tab, such
/// as an advertisement in a frame, must not find it, or they could lead a sign-in window to a false page.
pub fn named(tab: u64, origin: &str, name: &str) -> Option<u64> {
    let me = Me { tab, origin: origin.to_owned() };
    lock(&shelf::mine().windows).iter().find(|(_, w)| !name.is_empty() && w.name == name && w.opener.as_ref().is_some_and(|o| o.is(&me))).map(|w| *w.0)
}

/// Calls `f` for the windows that the frame with this number opened.
fn opened_by(frame: u64, f: impl FnMut(&mut Window)) {
    lock(&shelf::mine().windows).values_mut().filter(|w| w.opener.as_ref().is_some_and(|o| o.frame.is_some() && o.id == frame)).for_each(f);
}

/// Another page came to a frame. Windows that the frame opened belong to it still, but only a page of the origin that
/// opened them may lead them.
pub fn enter_frame(frame: u64, url: &Url, origin: &str, run: Option<&Runtime>) {
    opened_by(frame, |w| {
        let inbox = run.and_then(Runtime::world).map(|w| w.inbox());
        w.opener.as_mut().unwrap().frame = Some(Page { url: url.clone(), origin: origin.to_owned(), alone: false, inbox });
    });
}

/// A frame is gone, and nobody can answer in its place.
pub fn frame_gone(frame: u64) {
    opened_by(frame, |w| w.opener = None);
}

/// Whether some open window still counts on this tab.
pub fn is_opener(tab: u64) -> bool {
    lock(&shelf::mine().windows).values().any(|w| w.opener.as_ref().is_some_and(|o| o.tab == tab))
}

/// What the current page may know of another window.
struct Tie {
    /// Whether it opened the window, and doesn't just stand in one that the other opened.
    child: bool,
    /// The address of the page there and whether it is of the same origin. Nothing while a new window is empty.
    page: Option<(Url, bool)>,
    inbox: Option<Arc<Inbox>>,
    /// Whether that page is in a frame, so that the tab must not be led instead of it.
    framed: bool,
}

/// `None` when the two don't know of each other, or the other is closed.
fn tie(me: &Me, other: u64) -> Option<Tie> {
    let all = shelf::mine();
    let all = lock(&all.windows);
    let to = all.get(&other)?;
    let child = to.opener.as_ref().is_some_and(|o| o.is(me));
    let up = all.get(&me.tab)?.opener.as_ref().filter(|o| o.tab == other);
    let frame = if child { None } else { up?.frame.as_ref() };
    let page = frame.or(to.page.as_ref());
    Some(Tie { child, page: page.map(|p| (p.url.clone(), p.origin == me.origin)), inbox: page.and_then(|p| p.inbox.clone()), framed: frame.is_some() })
}

/// A number for a new tab. Those that the user opens count from one.
fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1 << 40);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn mine(vm: &Vm) -> Me {
    let w = world(vm);
    let h = w.host.borrow();
    Me { tab: h.tab(), origin: h.origin().to_string() }
}

fn other(vm: &mut Vm, a: &Args) -> Option<(u64, Tie)> {
    let v = a.at(vm, 0);
    let id = vm.to_number(v).ok()? as u64;
    Some((id, tie(&mine(vm), id)?))
}

/// The object with which the current page sees another window.
pub(crate) fn seen(vm: &mut Vm, id: u64) -> R {
    let f = chunks::export(vm, "windowOf")?;
    vm.call(f, Value::UNDEFINED, &[Value::num(id as f64)])
}

/// `window.open` for a page that wants to keep in touch with the new window.
pub(crate) fn open(vm: &mut Vm, name: &str, url: Option<Url>) -> R {
    let me = mine(vm);
    let w = world(vm);
    let name = if name.eq_ignore_ascii_case("_blank") { "" } else { name };
    if let Some(id) = named(me.tab, &me.origin, name) {
        if let Some(u) = url {
            w.host.borrow_mut().travel(Travel::Window(id, Order::Go(u)));
        }
        return seen(vm, id);
    }
    if !w.host.borrow().active(false) {
        return Ok(Value::NULL);
    }
    let (id, tab) = (fresh(), me.tab);
    let from = frames::frame(&w).filter(|f| f.parent().is_some());
    let page = |url: Url| Page { url, origin: me.origin.clone(), alone: false, inbox: Some(w.inbox()) };
    let frame = from.as_ref().map(|_| page(w.host.borrow().url().clone()));
    let tied = {
        let all = shelf::mine();
        let mut all = lock(&all.windows);
        // A top page that wants no ties to other origins has none through its frames either.
        let tied = all.entry(tab).or_default().page.as_ref().is_none_or(|p| !p.alone || p.origin == me.origin);
        let opener = Opener { tab, frame, id: from.map_or(0, |f| f.id()), origin: me.origin.clone() };
        all.insert(id, Window { opener: tied.then_some(opener), made: true, name: name.to_owned(), page: None });
        tied
    };
    if tied {
        shelf::copy_session(tab, id);
    }
    let first = url.unwrap_or_else(|| Url::parse("about:blank").unwrap());
    w.host.borrow_mut().travel(Travel::Window(id, Order::Open(first)));
    if tied { seen(vm, id) } else { Ok(Value::NULL) }
}

/// `window.opener`.
pub(crate) fn opener(vm: &mut Vm, _: Args) -> R {
    let me = mine(vm);
    let up = lock(&shelf::mine().windows).get(&me.tab).and_then(|w| Some(w.opener.as_ref()?.tab));
    match up.filter(|&u| tie(&me, u).is_some() && !frames::embedded(&world(vm))) {
        Some(u) => seen(vm, u),
        None => Ok(Value::NULL),
    }
}

/// `window.close()`: only a window that a script opened.
pub(crate) fn close(vm: &mut Vm, _: Args) -> R {
    let me = mine(vm).tab;
    let made = lock(&shelf::mine().windows).get(&me).is_some_and(|w| w.made);
    if made && !frames::embedded(&world(vm)) {
        world(vm).host.borrow_mut().travel(Travel::Window(me, Order::Close));
    }
    Ok(Value::UNDEFINED)
}

/// `$.farOpen(id)`: whether the window is there and they still know of each other.
fn is_open(vm: &mut Vm, a: Args) -> R {
    Ok(other(vm, &a).is_some().into())
}

/// `$.farURL(id)`: the address of a page of the same origin, `null` for another one.
fn url(vm: &mut Vm, a: Args) -> R {
    Ok(match other(vm, &a).and_then(|(_, t)| t.page) {
        Some((url, true)) => vm.string(url.to_string()),
        Some(_) => Value::NULL,
        None => vm.string("about:blank"),
    })
}

/// `$.farCut(id)`: a window this page opened forgets it, and this page forgets the window.
fn cut(vm: &mut Vm, a: Args) -> R {
    if let Some((id, Tie { child: true, .. })) = other(vm, &a) {
        leave_opener(id);
    }
    Ok(Value::UNDEFINED)
}
/// `window.opener = null`.
pub(crate) fn part_ways(vm: &mut Vm) -> R {
    leave_opener(mine(vm).tab);
    Ok(Value::UNDEFINED)
}
fn leave_opener(tab: u64) {
    if let Some(w) = lock(&shelf::mine().windows).get_mut(&tab) {
        w.opener = None;
    }
}

/// `$.farDo(id, what, address)`: `go`, `close`, `focus` or `reload`.
fn order(vm: &mut Vm, a: Args) -> R {
    let what = arg_text(vm, &a, 1, "window")?;
    let Some((id, t)) = other(vm, &a) else { return Ok(Value::UNDEFINED) };
    let w = world(vm);
    // A page that was opened must not lead the one it came from to an address of its choice, unless they are one site.
    let (child, near) = (t.child, t.page.as_ref().is_some_and(|p| p.1));
    let order = match &*what {
        "go" => {
            let s = arg_text(vm, &a, 2, "window")?;
            let to = w.host.borrow().base().join(&s);
            let Some(u) = to else { return Err(dom_err(vm, "SyntaxError", &format!("'{s}' is not a valid URL."))) };
            if !(child || near) {
                return Err(dom_err(vm, "SecurityError", "The current window does not have permission to navigate the target frame."));
            }
            if !u.is_http() && u.to_string() != "about:blank" {
                return Ok(Value::UNDEFINED);
            }
            Order::Go(u)
        }
        "close" if child => Order::Close,
        "reload" if near => Order::Reload,
        "focus" if w.host.borrow().active(false) => Order::Focus,
        _ => return Ok(Value::UNDEFINED),
    };
    let to = match order {
        // Only the frame itself knows its way around its tab. Without an inbox nothing happens, because the page around
        // it must never go there instead.
        Order::Go(u) if t.framed => Some(u),
        Order::Reload if t.framed => None,
        order => {
            w.host.borrow_mut().travel(Travel::Window(id, order));
            return Ok(Value::UNDEFINED);
        }
    };
    if let Some(i) = t.inbox {
        i.put(Mail::Lead(to));
    }
    Ok(Value::UNDEFINED)
}

/// `$.farPost(id, message, targetOrigin or options, transfer)`.
fn post(vm: &mut Vm, a: Args) -> R {
    let me = mine(vm).tab;
    let (load, from, only) = messages::address(vm, &a, 1)?;
    if let Some(i) = other(vm, &a).and_then(|(_, t)| t.inbox) {
        i.put(Mail::Window { load, origin: from, from: me, only });
    }
    Ok(Value::UNDEFINED)
}

/// A change in a storage, on its way to the other pages that use it.
#[derive(Clone)]
pub(crate) struct Stored {
    session: bool,
    key: Option<String>,
    old: Option<String>,
    new: Option<String>,
    url: String,
}

/// Tells the other pages with the same storage that it has changed.
pub(crate) fn stored(vm: &mut Vm, session: bool, key: Option<&str>, old: Option<String>, new: Option<String>) {
    let w = world(vm);
    let (me, place, url) = {
        let h = w.host.borrow();
        (h.tab(), h.place(), h.url().to_string())
    };
    let agent = w.agent.upgrade().expect("the engine runs");
    let s = Stored { session, key: key.map(str::to_owned), old, new, url };
    // Frames of this tab share its engine, so they need no post.
    for x in agent.each().filter(|x| !Rc::ptr_eq(x, &w) && x.host.try_borrow().is_ok_and(|h| h.place() == place)) {
        x.timers.borrow_mut().stored(s.clone());
    }
    if !session {
        let all = shelf::mine();
        let to: Vec<Arc<Inbox>> = lock(&all.windows).iter().filter(|t| *t.0 != me).filter_map(|(_, t)| t.page.as_ref().filter(|p| Some(&p.origin) == place.as_ref())?.inbox.clone()).collect();
        to.into_iter().for_each(|i| i.put(Mail::Stored(s.clone())));
    }
}

/// Fires `storage` on the current page.
pub(crate) fn heard(vm: &mut Vm, s: Stored) -> R<()> {
    let g: Value = vm.global().into();
    let k = vm.key(if s.session { "sessionStorage" } else { "localStorage" });
    let area = vm.get_v(g, k)?;
    let mut text = |t: Option<String>| t.map_or(Value::NULL, |t| vm.string(t));
    let fields = [("key", text(s.key)), ("oldValue", text(s.old)), ("newValue", text(s.new)), ("url", text(Some(s.url))), ("storageArea", area)];
    events::fire(vm, g, "StorageEvent", "storage", (false, false, true), &fields).map(drop)
}

pub(crate) const PRIMITIVES: &[crate::iface::Method] = &[("farOpen", 0, is_open), ("farURL", 0, url), ("farCut", 0, cut), ("farDo", 0, order), ("farPost", 0, post)];
