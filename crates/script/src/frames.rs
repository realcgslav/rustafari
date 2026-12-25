//! Okna ramek: `WindowProxy`, dostęp między stronami i wiadomości.
//!
//! Wszystkie strony jednej karty dzielą silnik JavaScript, a każda ma swój realm. Strona dostaje prawdziwe obiekty tylko
//! ze stron o tym samym pochodzeniu. Okno obcej witryny jest osobnym obiektem [`Remote`], który przepuszcza wyłącznie to,
//! na co pozwala specyfikacja, więc nie trzeba niczego sprawdzać przy zwykłym dostępie do właściwości.

use crate::{
    Agent, Runtime, call_export, chunks, messages,
    host::{Frame, Host},
    window,
    world::{R, World, as_node, dom_err, part, world, wrap},
};
use rf_dom::{Document, NodeId};
use rf_js::{Args, HostClass, ObjId, PropKey, Value, Vm};
use rf_net::Url;
use std::{cell::RefCell, rc::Rc};

pub(crate) type Page = Rc<RefCell<dyn Host>>;

// --- Strony i ich okna ---

/// Zakłada środowisko skryptów strony. Jej okno zastępuje poprzednie okno tej samej ramki, o ile pochodzenie jest to samo.
pub(crate) fn attach(vm: &mut Vm, agent: &Rc<Agent>, page: Page) -> Rc<World> {
    attach_as(vm, agent, page, window::setup)
}

/// The same with another global object, which `setup` makes.
pub(crate) fn attach_as(vm: &mut Vm, agent: &Rc<Agent>, page: Page, setup: fn(&mut Vm)) -> Rc<World> {
    let key = {
        let p = page.borrow();
        p.frame().map(|f| (f.id(), p.origin()))
    };
    let known = key.as_ref().and_then(|k| agent.windows.borrow().get(k).and_then(|h| h.obj(vm)));
    let realm = match known {
        Some(o) => vm.renew_realm(o),
        None if agent.first.replace(false) => vm.current_realm(),
        None => vm.new_realm(),
    };
    let w = vm.in_realm(realm, |vm| {
        let w = Rc::new(World::new(vm, page.clone(), agent, realm));
        vm.set_host(w.clone());
        vm.scope(setup);
        if let Some(k) = key {
            let h = vm.handle(vm.global());
            agent.windows.borrow_mut().insert(k, h);
        }
        w
    });
    {
        let mut all = agent.worlds.borrow_mut();
        all.retain(|w| w.strong_count() > 0);
        all.push(Rc::downgrade(&w));
    }
    page.borrow_mut().set_runtime(Runtime::of(agent, &w));
    w
}

/// Środowisko strony, która jest teraz w ramce. Ramka bez skryptów dostaje je dopiero, gdy ktoś o nie zapyta.
fn inside(vm: &mut Vm, page: &Page) -> Rc<World> {
    let known = page.borrow().runtime().and_then(|r| r.world());
    known.unwrap_or_else(|| {
        let agent = world(vm).agent.upgrade().expect("silnik działa");
        let w = attach(vm, &agent, page.clone());
        crate::scripts::adopt_loaded(&w);
        w
    })
}

/// Czy bieżąca strona i strona w ramce mają to samo pochodzenie.
fn near(vm: &Vm, f: &Rc<dyn Frame>) -> bool {
    let mine = world(vm).host.borrow().origin();
    let page = f.page();
    let theirs = page.borrow().origin();
    mine == theirs
}

/// Okno ramki widziane przez bieżącą stronę.
pub(crate) fn window_of(vm: &mut Vm, f: &Rc<dyn Frame>) -> Value {
    let w = world(vm);
    let agent = w.agent.upgrade().expect("silnik działa");
    let key = (f.id(), w.host.borrow().origin());
    let known = agent.windows.borrow().get(&key).map(|h| h.get(vm));
    if let Some(v) = known {
        return v;
    }
    if near(vm, f) {
        let r = inside(vm, &f.page()).realm;
        return vm.in_realm(r, |vm| vm.global()).into();
    }
    let o = vm.object_with_proto(None);
    vm.replace_window(o, Rc::new(Remote), Box::new(f.clone()));
    agent.windows.borrow_mut().insert(key, vm.handle(o));
    o.into()
}

/// Ramka pokazuje nową stronę: okna trzymane przez skrypty mają ją od razu widzieć albo stać się oknami obcej witryny.
pub(crate) fn switched(vm: &mut Vm, agent: &Rc<Agent>, f: &Rc<dyn Frame>) {
    let page = f.page();
    let origin = page.borrow().origin();
    let held: Vec<_> = agent.windows.borrow().iter().filter(|(k, _)| k.0 == f.id()).filter_map(|(k, h)| Some((k.1.clone(), h.obj(vm)?))).collect();
    for (from, o) in held {
        if from == origin {
            if page.borrow().runtime().is_none() {
                let w = attach(vm, agent, page.clone());
                crate::scripts::adopt_loaded(&w);
            }
        } else if vm.host_data::<Rc<dyn Frame>>(o).is_none() {
            // Obiekt ma działać w realmie kogoś, kto z tego pochodzenia nadal patrzy.
            let viewer = agent.each().find(|w| w.host.borrow().origin() == from && w.active()).map(|w| w.realm);
            let r = viewer.unwrap_or(vm.current_realm());
            vm.in_realm(r, |vm| vm.replace_window(o, Rc::new(Remote), Box::new(f.clone())));
        }
    }
}

/// Ramka strony, o ile strona nadal w niej jest.
pub(crate) fn frame(w: &World) -> Option<Rc<dyn Frame>> {
    w.host.borrow().frame()
}

fn child(vm: &mut Vm, a: &Args) -> R<Option<Rc<dyn Frame>>> {
    let n = crate::world::this_element(vm, a)?;
    Ok(world(vm).host.borrow().child(n))
}
/// `iframe.contentWindow`.
pub(crate) fn content_window(vm: &mut Vm, a: Args) -> R {
    Ok(child(vm, &a)?.map_or(Value::NULL, |f| window_of(vm, &f)))
}
/// `iframe.contentDocument` i `getSVGDocument()`.
pub(crate) fn content_document(vm: &mut Vm, a: Args) -> R {
    let Some(f) = child(vm, &a)?.filter(|f| near(vm, f)) else { return Ok(Value::NULL) };
    let r = inside(vm, &f.page()).realm;
    Ok(vm.in_realm(r, |vm| wrap(vm, NodeId::ROOT)))
}

/// `parent` i `top`. Strona wyjęta z ramki nie ma już żadnego.
fn above(vm: &mut Vm, f: impl Fn(Rc<dyn Frame>) -> Rc<dyn Frame>) -> R {
    let w = world(vm);
    let page = frame(&w);
    Ok(match page {
        Some(p) => {
            let to = f(p);
            window_of(vm, &to)
        }
        None if w.detached() => Value::NULL,
        None => vm.global().into(),
    })
}
pub(crate) fn parent(vm: &mut Vm, _: Args) -> R {
    above(vm, |f| f.parent().unwrap_or(f))
}
pub(crate) fn top(vm: &mut Vm, _: Args) -> R {
    above(vm, |f| std::iter::successors(Some(f), |f| f.parent()).last().unwrap())
}
pub(crate) fn frame_element(vm: &mut Vm, _: Args) -> R {
    let Some(f) = frame(&world(vm)) else { return Ok(Value::NULL) };
    let (Some(up), Some(n)) = (f.parent(), f.element()) else { return Ok(Value::NULL) };
    if !near(vm, &up) {
        return Ok(Value::NULL);
    }
    let r = inside(vm, &up.page()).realm;
    Ok(vm.in_realm(r, |vm| wrap(vm, n)))
}
pub(crate) fn length(vm: &mut Vm, _: Args) -> R {
    let n = frame(&world(vm)).map_or(0, |f| f.children().len());
    Ok(Value::int(n as i32))
}
pub(crate) fn closed(vm: &mut Vm, _: Args) -> R {
    Ok(world(vm).detached().into())
}
/// Ramka strony o podanym numerze albo nazwie.
pub(crate) fn nested(vm: &mut Vm, key: PropKey) -> Option<Value> {
    let list = frame(&world(vm))?.children();
    pick(vm, &list, key).map(|f| window_of(vm, &f))
}
fn pick(vm: &mut Vm, list: &[Rc<dyn Frame>], key: PropKey) -> Option<Rc<dyn Frame>> {
    if list.is_empty() || vm.is_symbol(key) {
        return None;
    }
    if let Some(i) = key.as_index() {
        return list.get(i as usize).cloned();
    }
    let name = vm.key_text(key);
    list.iter().find(|f| !name.is_empty() && f.name() == name).cloned()
}
pub(crate) fn focus(vm: &mut Vm, _: Args) -> R {
    if let Some(f) = frame(&world(vm)) {
        f.focus();
    }
    Ok(Value::UNDEFINED)
}

/// Czy element może pokazać inną stronę.
pub fn is_host(d: &Document, n: NodeId) -> bool {
    d.ns(n) == Some(rf_dom::Ns::Html) && matches!(d.tag(n), Some("iframe" | "object" | "embed" | "frame"))
}

/// Wszystkie strony karty.
pub(crate) fn all(vm: &Vm) -> impl Iterator<Item = Rc<World>> + use<> {
    world(vm).agent.upgrade().into_iter().flat_map(|a| a.each())
}

/// Element trafił do dokumentu albo dostał nowy adres. Pusta ramka jest gotowa od razu.
/// `attr` to zmieniony atrybut, a bez niego element właśnie dołączono.
pub(crate) fn embed(vm: &mut Vm, n: NodeId, attr: Option<&str>) -> R<()> {
    let w = world(vm);
    w.framed.set(true);
    let ready = w.host.borrow_mut().embed(n, attr);
    if let Some(url) = w.doc(|d| own_source(d, n))
        && (ready || matches!(attr, Some("src" | "srcdoc")))
    {
        let f = vm.native_fn("", 4, |vm, a| {
            let (Some(n), url, first) = (as_node(vm, a.at(vm, 0)), a.at(vm, 1), a.at(vm, 2)) else { return Ok(Value::UNDEFINED) };
            // The page has written into the frame meanwhile, as every application made with GWT does after `javascript:""`.
            if a.at(vm, 3) != stays(vm, n) {
                return Ok(Value::UNDEFINED);
            }
            let url = vm.to_text(url)?;
            if !fill(vm, n, &url)? && first == Value::TRUE {
                crate::scripts::resource(vm, n, true)?;
            }
            Ok(Value::UNDEFINED)
        });
        let args = vec![wrap(vm, n), vm.string(url), ready.into(), stays(vm, n)];
        w.timers.borrow_mut().queue(f.into(), args);
        return Ok(());
    }
    if ready { crate::scripts::resource(vm, n, true) } else { Ok(()) }
}

/// Adres ramki, którego treść zna tylko skrypt: `javascript:` albo `blob:`.
pub fn own_source(d: &Document, n: NodeId) -> Option<String> {
    let src = d.attr(n, "src").filter(|_| (d.is_html(n, "iframe") || d.is_html(n, "frame")) && d.attr(n, "srcdoc").is_none())?.trim();
    ["javascript:", "blob:"].iter().any(|p| src.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p))).then(|| src.to_owned())
}

/// How many times a script has opened the document of the frame.
fn stays(vm: &Vm, n: NodeId) -> Value {
    Value::int(world(vm).host.borrow().child(n).map_or(0, |f| f.stays()) as i32)
}

/// Wstawia do ramki treść z adresu `javascript:` albo `blob:`. Zwraca, czy ramka dostała nową stronę.
fn fill(vm: &mut Vm, n: NodeId, src: &str) -> R<bool> {
    let w = world(vm);
    let Some(f) = w.host.borrow().child(n) else { return Ok(false) };
    if src.as_bytes()[0].eq_ignore_ascii_case(&b'j') {
        let page = f.page();
        let scripting = page.borrow().scripting();
        if !scripting || !near(vm, &f) {
            return Ok(false);
        }
        let r = inside(vm, &page).realm;
        return vm.in_realm(r, |vm| crate::scripts::run_url(vm, &src[11..]));
    }
    let Some(html) = blob_page(vm, src)? else { return Ok(false) };
    f.write(html, Url::parse(src), &w.host);
    Ok(true)
}

/// The page under a `blob:` address made here or in another frame of the same origin.
fn blob_page(vm: &mut Vm, src: &str) -> R<Option<String>> {
    let own = world(vm);
    let origin = own.host.borrow().origin();
    // Whoever has made such an address has these functions already.
    let others = all(vm).filter(|w| w.realm != own.realm && w.exports.borrow().contains_key("blobPage") && w.host.borrow().origin() == origin);
    for realm in std::iter::once(own.realm).chain(others.map(|w| w.realm)) {
        let html = vm.in_realm(realm, |vm| -> R<_> {
            let arg = vm.string(src);
            let b = call_export(vm, "blobPage", &[arg])?;
            Ok(b.as_obj().and_then(|b| vm.bytes(b)).map(|b| String::from_utf8_lossy(b).into_owned()))
        })?;
        if html.is_some() {
            return Ok(html);
        }
    }
    Ok(None)
}

/// `location = "blob:..."` in a frame. The page that asks has to be of the same origin.
pub(crate) fn go_blob(vm: &mut Vm, url: Url) -> R<()> {
    let w = world(vm);
    let Some(f) = frame(&w).filter(|f| f.parent().is_some()) else { return Ok(()) };
    let asks = vm.in_realm(vm.outer_realm(), |vm| world(vm).host.clone());
    let same = asks.borrow().origin() == w.host.borrow().origin();
    if let Some(html) = if same { blob_page(vm, &url.to_string())? } else { None } {
        f.write(html, Some(url), &asks);
    }
    Ok(())
}

// --- The `load` of the element ---

/// The page that a frame shows now.
fn showing(f: &Rc<dyn Frame>) -> (u64, usize) {
    (f.id(), Rc::as_ptr(&f.page()).cast::<()>() as usize)
}

/// Tells the element of a frame that its page has loaded. A page that is opened by `document.open()` in the middle of it keeps
/// quiet about its next end, or a frame that is written in its own `load` would never be done.
pub(crate) fn loaded(vm: &mut Vm, n: NodeId, tell: impl FnOnce(&mut Vm) -> R<()>) -> R<()> {
    let w = world(vm);
    let (Some(f), Some(agent)) = (w.host.borrow().child(n), w.agent.upgrade()) else { return tell(vm) };
    let page = showing(&f);
    let i = agent.loads.borrow().iter().position(|l| l.0 == page && l.1);
    if let Some(i) = i {
        agent.loads.borrow_mut().remove(i);
        return Ok(());
    }
    agent.loads.borrow_mut().push((page, false));
    let out = tell(vm);
    // What was opened meanwhile stays here until its end.
    agent.loads.borrow_mut().retain(|l| l.0 != page || l.1);
    out
}

/// The page starts anew with `document.open()`.
pub(crate) fn opened(w: &World) {
    if let (Some(f), Some(agent)) = (frame(w), w.agent.upgrade()) {
        let page = showing(&f);
        agent.loads.borrow_mut().iter_mut().filter(|l| l.0 == page).for_each(|l| l.1 = true);
        f.stay();
    }
}

// --- Węzły z innych stron ---

/// Wykonuje `f` na stronie, do której należy węzeł.
pub(crate) fn at_node<T>(vm: &mut Vm, v: Value, f: impl FnOnce(&mut Vm) -> T) -> T {
    let r = vm.realm_of(v).unwrap_or(vm.current_realm());
    vm.in_realm(r, f)
}
pub(crate) fn is_node(vm: &mut Vm, v: Value) -> bool {
    vm.realm_of(v).is_some() && at_node(vm, v, |vm| as_node(vm, v).is_some())
}

/// Numer węzła na bieżącej stronie. Węzeł z innej strony przenosi się na nią z całym poddrzewem, a jego obiekty zostają te same.
pub(crate) fn take_in(vm: &mut Vm, v: Value) -> R<Option<NodeId>> {
    if let Some(n) = as_node(vm, v) {
        return Ok(Some(n));
    }
    if !is_node(vm, v) {
        return Ok(None);
    }
    let from = vm.realm_of(v).unwrap();
    let moved = vm.in_realm(from, |vm| -> R<_> {
        let n = as_node(vm, v).unwrap();
        let w = world(vm);
        if w.doc(|d| d.data(n) == rf_dom::NodeData::Document || d.host(n).is_some()) {
            return Ok(None);
        }
        crate::mutate::remove(vm, n)?;
        Ok(Some((w, n)))
    })?;
    let Some((old, n)) = moved else {
        return Err(dom_err(vm, "HierarchyRequestError", "Nodes of this type may not be inserted inside this node."));
    };
    crate::mutate::full(vm)?;
    let new = world(vm);
    let pairs = old.edit(|from| new.edit(|to| to.transplant(from, n)));
    for &(a, b) in &pairs {
        if let Some(o) = old.unlink(a) {
            vm.move_foreign(o, b.raw());
            new.link(b, o);
            // Obiekty zależne, np. `style`, pamiętają dawną stronę.
            for k in [new.keys.parts, new.keys.style, new.keys.nodes] {
                vm.set_hidden(o, k, Value::UNDEFINED);
            }
        }
    }
    Ok(Some(pairs[0].1))
}

// --- Okno obcej witryny ---

/// Okno strony o innym pochodzeniu.
struct Remote;
/// Jego `location`: można tylko pójść dalej.
struct Place;

fn denied(vm: &mut Vm) -> rf_js::Throw {
    let mine = world(vm).host.borrow().origin();
    dom_err(vm, "SecurityError", &format!("Blocked a frame with origin \"{}\" from accessing a cross-origin frame.", shown(&mine)))
}

/// Pochodzenie do pokazania stronie. Nieprzezroczyste to `null`.
pub(crate) fn shown(origin: &str) -> &str {
    if origin.starts_with("http") { origin } else { "null" }
}

/// Nazwy, o które język pyta sam, więc muszą dać `undefined` zamiast błędu.
fn quiet(vm: &mut Vm, key: PropKey) -> bool {
    let symbols = ["toStringTag", "hasInstance", "isConcatSpreadable"];
    if vm.is_symbol(key) { symbols.iter().any(|s| vm.well_known(s) == key) } else { vm.key_text(key) == "then" }
}

fn remote(vm: &mut Vm, v: Value) -> R<Rc<dyn Frame>> {
    match vm.host_data::<Rc<dyn Frame>>(v) {
        Some(f) => Ok(f.clone()),
        None => Err(vm.type_error("Illegal invocation")),
    }
}

impl HostClass for Remote {
    fn exotic(&self) -> bool {
        true
    }
    fn overrides(&self) -> bool {
        true
    }
    fn names_enumerable(&self) -> bool {
        false
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        let f = remote(vm, this.into())?;
        let list = f.children();
        if let Some(c) = pick(vm, &list, key) {
            return Ok(Some(window_of(vm, &c)));
        }
        let name = if vm.is_symbol(key) || key.as_index().is_some() { String::new() } else { vm.key_text(key) };
        Ok(Some(match &*name {
            "window" | "self" | "frames" => this.into(),
            "parent" => window_of(vm, &f.parent().unwrap_or(f)),
            "top" => {
                let top = std::iter::successors(Some(f), |f| f.parent()).last().unwrap();
                window_of(vm, &top)
            }
            "opener" => Value::NULL,
            "length" => Value::int(list.len() as i32),
            "closed" => f.closed().into(),
            "location" => part(vm, this.into(), "location", |vm| {
                let o = vm.object_with_proto(None);
                vm.replace_window(o, Rc::new(Place), Box::new(f));
                Ok(o.into())
            })?,
            "postMessage" => part(vm, this.into(), "postMessage", |vm| Ok(vm.native_fn("postMessage", 1, messages::post_message).into()))?,
            "focus" => part(vm, this.into(), "focus", |vm| {
                let g = vm.native_fn("focus", 0, |vm, a| {
                    remote(vm, a.this)?.focus();
                    Ok(Value::UNDEFINED)
                });
                Ok(g.into())
            })?,
            "blur" | "close" => part(vm, this.into(), &name, |vm| Ok(vm.native_fn(&name, 0, crate::nothing).into()))?,
            _ if quiet(vm, key) => return Ok(None),
            _ => return Err(denied(vm)),
        }))
    }
    fn set(&self, vm: &mut Vm, this: ObjId, key: PropKey, value: Value) -> R<bool> {
        if !vm.is_symbol(key) && vm.key_text(key) == "location" {
            let f = remote(vm, this.into())?;
            go(vm, &f, value, false)?;
            return Ok(true);
        }
        Err(denied(vm))
    }
    fn delete(&self, vm: &mut Vm, _: ObjId, _: PropKey) -> R<Option<bool>> {
        Err(denied(vm))
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let n = remote(vm, this.into())?.children().len();
        let names = ["window", "self", "location", "close", "closed", "focus", "blur", "frames", "length", "top", "opener", "parent", "postMessage"];
        Ok((0..n as u32).map(PropKey::index).chain(names.into_iter().map(|k| vm.key(k)).collect::<Vec<_>>()).collect())
    }
}

impl HostClass for Place {
    fn exotic(&self) -> bool {
        true
    }
    fn overrides(&self) -> bool {
        true
    }
    fn names_enumerable(&self) -> bool {
        false
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        if !vm.is_symbol(key) && vm.key_text(key) == "replace" {
            let f = |vm: &mut Vm, a: Args| {
                let (f, v) = (remote(vm, a.this)?, a.at(vm, 0));
                go(vm, &f, v, true).map(|_| Value::UNDEFINED)
            };
            return part(vm, this.into(), "replace", |vm| Ok(vm.native_fn("replace", 1, f).into())).map(Some);
        }
        if quiet(vm, key) { Ok(None) } else { Err(denied(vm)) }
    }
    fn set(&self, vm: &mut Vm, this: ObjId, key: PropKey, value: Value) -> R<bool> {
        if !vm.is_symbol(key) && vm.key_text(key) == "href" {
            let f = remote(vm, this.into())?;
            go(vm, &f, value, false)?;
            return Ok(true);
        }
        Err(denied(vm))
    }
    fn delete(&self, vm: &mut Vm, _: ObjId, _: PropKey) -> R<Option<bool>> {
        Err(denied(vm))
    }
    fn keys(&self, vm: &mut Vm, _: ObjId) -> R<Vec<PropKey>> {
        Ok(["href", "replace"].into_iter().map(|k| vm.key(k)).collect())
    }
}

/// Przejście ramki pod adres liczony względem strony, która o nie prosi.
fn go(vm: &mut Vm, f: &Rc<dyn Frame>, v: Value, replace: bool) -> R<()> {
    let s = vm.to_text(v)?;
    let w = world(vm);
    let url = w.host.borrow().base().join(&s);
    let Some(url) = url else { return Err(dom_err(vm, "SyntaxError", &format!("'{s}' is not a valid URL."))) };
    // Kod uruchomiony w obcej stronie miałby jej prawa.
    if url.scheme != "javascript" && !f.go(url, replace, &w.host) {
        return Err(dom_err(vm, "SecurityError", "The current window does not have permission to navigate the target frame."));
    }
    Ok(())
}

/// Przejście bieżącej strony, o które mogła poprosić inna przez jej `location`. Zwraca, czy tak było.
pub(crate) fn sent(vm: &mut Vm, url: &Url, replace: bool) -> R<bool> {
    let from = vm.outer_realm();
    let own = frame(&world(vm));
    let Some(f) = own.filter(|_| from != vm.current_realm()) else { return Ok(false) };
    let asks = vm.in_realm(from, |vm| world(vm).host.clone());
    if f.go(url.clone(), replace, &asks) { Ok(true) } else { Err(dom_err(vm, "SecurityError", "The current window does not have permission to navigate the target frame.")) }
}

/// Czy strona leży w ramce.
pub(crate) fn embedded(w: &World) -> bool {
    frame(w).is_some_and(|f| f.parent().is_some())
}

// --- Reszta okna ---

/// `location = adres` na oknie innej strony: adres liczy się względem strony, która to pisze.
pub(crate) fn set_location(vm: &mut Vm, a: Args) -> R {
    let from = vm.caller_realm();
    let s = {
        let v = a.at(vm, 0);
        vm.to_text(v)?
    };
    let s = if from == vm.current_realm() {
        s
    } else {
        let base = vm.in_realm(from, |vm| world(vm).host.borrow().base().clone());
        base.join(&s).map_or(s, |u| u.to_string())
    };
    let l = chunks::export(vm, "location")?.as_obj().unwrap();
    let (k, v) = (vm.key("href"), vm.string(s));
    vm.set(l, k, v)?;
    Ok(Value::UNDEFINED)
}

/// Nazwa ramki. `None` poza ramką silnika.
pub(crate) fn name(vm: &Vm) -> Option<String> {
    frame(&world(vm)).map(|f| f.name())
}
pub(crate) fn rename(vm: &Vm, s: &str) -> bool {
    frame(&world(vm)).inspect(|f| f.rename(s)).is_some()
}
