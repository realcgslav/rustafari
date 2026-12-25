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
    /// The tab whose script opened this one, as long as they may know of each other.
    opener: Option<u64>,
    /// Whether a script opened it, so a script may close it too.
    made: bool,
    name: String,
    /// Empty until the first page comes.
    page: Option<Page>,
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
    let up = w.opener;
    let apart = |a: Option<&Window>, b: Option<&Window>| match (a.and_then(|w| w.page.as_ref()), b.and_then(|w| w.page.as_ref())) {
        (Some(a), Some(b)) => a.origin != b.origin && (a.alone || b.alone),
        _ => false,
    };
    let ties: Vec<(u64, u64)> = all.iter().filter_map(|(&k, w)| Some((k, w.opener?))).filter(|&(k, o)| o == tab || k == tab && up == Some(o)).collect();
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

/// The page of a tab changed its address without loading.
pub fn moved(tab: u64, url: &Url) {
    if let Some(p) = lock(&shelf::mine().windows).get_mut(&tab).and_then(|w| w.page.as_mut()) {
        p.url = url.clone();
    }
}

/// The window with this name that a script of the tab opened, if it is still there.
pub fn named(tab: u64, name: &str) -> Option<u64> {
    lock(&shelf::mine().windows).iter().find(|(_, w)| w.opener == Some(tab) && !name.is_empty() && w.name == name).map(|w| *w.0)
}

/// Whether some open window still counts on this tab.
pub fn is_opener(tab: u64) -> bool {
    lock(&shelf::mine().windows).values().any(|w| w.opener == Some(tab))
}

/// Whether two tabs know of each other.
fn tied(me: u64, other: u64) -> bool {
    let all = shelf::mine();
    let all = lock(&all.windows);
    let up = |a: u64, b: u64| all.get(&a).is_some_and(|w| w.opener == Some(b));
    all.contains_key(&me) && all.contains_key(&other) && (up(me, other) || up(other, me))
}

/// A number for a new tab. Those that the user opens count from one.
fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1 << 40);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The number of the tab with the current page.
fn mine(vm: &Vm) -> u64 {
    world(vm).host.borrow().tab()
}

fn other(vm: &mut Vm, a: &Args) -> Option<u64> {
    let v = a.at(vm, 0);
    let id = vm.to_number(v).ok()? as u64;
    tied(mine(vm), id).then_some(id)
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
    if let Some(id) = named(me, name) {
        if let Some(u) = url {
            w.host.borrow_mut().travel(Travel::Window(id, Order::Go(u)));
        }
        return seen(vm, id);
    }
    if !w.host.borrow().active(false) {
        return Ok(Value::NULL);
    }
    let id = fresh();
    {
        let all = shelf::mine();
        let mut all = lock(&all.windows);
        all.entry(me).or_default();
        all.insert(id, Window { opener: Some(me), made: true, name: name.to_owned(), page: None });
    }
    shelf::copy_session(me, id);
    let first = url.unwrap_or_else(|| Url::parse("about:blank").unwrap());
    w.host.borrow_mut().travel(Travel::Window(id, Order::Open(first)));
    seen(vm, id)
}

/// `window.opener`.
pub(crate) fn opener(vm: &mut Vm, _: Args) -> R {
    let me = mine(vm);
    let up = lock(&shelf::mine().windows).get(&me).and_then(|w| w.opener);
    match up.filter(|&u| tied(me, u) && !frames::embedded(&world(vm))) {
        Some(u) => seen(vm, u),
        None => Ok(Value::NULL),
    }
}

/// `window.close()`: only a window that a script opened.
pub(crate) fn close(vm: &mut Vm, _: Args) -> R {
    let me = mine(vm);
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
    let origin = world(vm).host.borrow().origin();
    let to = other(vm, &a);
    let s = {
        let all = shelf::mine();
        let all = lock(&all.windows);
        match to.and_then(|t| all.get(&t)?.page.as_ref()) {
            Some(p) if *p.origin == *origin => Some(p.url.to_string()),
            Some(_) => None,
            None => Some("about:blank".into()),
        }
    };
    Ok(s.map_or(Value::NULL, |s| vm.string(s)))
}

/// `$.farCut(id)`: a window this page opened forgets it, and this page forgets the window.
fn cut(vm: &mut Vm, a: Args) -> R {
    let me = mine(vm);
    if let Some(id) = other(vm, &a) {
        leave_opener(id, Some(me));
    }
    Ok(Value::UNDEFINED)
}
/// `window.opener = null`.
pub(crate) fn part_ways(vm: &mut Vm) -> R {
    leave_opener(mine(vm), None);
    Ok(Value::UNDEFINED)
}
fn leave_opener(tab: u64, opener: Option<u64>) {
    if let Some(w) = lock(&shelf::mine().windows).get_mut(&tab).filter(|w| opener.is_none() || w.opener == opener) {
        w.opener = None;
    }
}

/// `$.farDo(id, what, address)`: `go`, `close`, `focus` or `reload`.
fn order(vm: &mut Vm, a: Args) -> R {
    let what = arg_text(vm, &a, 1, "window")?;
    let Some(id) = other(vm, &a) else { return Ok(Value::UNDEFINED) };
    let me = mine(vm);
    let w = world(vm);
    let origin = w.host.borrow().origin();
    // A page that was opened must not lead the one it came from to an address of its choice, unless they are one site.
    let (child, near) = {
        let all = shelf::mine();
        let all = lock(&all.windows);
        let to = &all[&id];
        (to.opener == Some(me), to.page.as_ref().is_some_and(|p| *p.origin == *origin))
    };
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
    w.host.borrow_mut().travel(Travel::Window(id, order));
    Ok(Value::UNDEFINED)
}

/// `$.farPost(id, message, targetOrigin or options, transfer)`.
fn post(vm: &mut Vm, a: Args) -> R {
    let me = mine(vm);
    let (load, from, only) = messages::address(vm, &a, 1)?;
    if let Some(id) = other(vm, &a) {
        let inbox = lock(&shelf::mine().windows).get(&id).and_then(|w| w.page.as_ref()?.inbox.clone());
        if let Some(i) = inbox {
            i.put(Mail::Window { load, origin: from, from: me, only });
        }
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
