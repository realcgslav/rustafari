//! Okna ramek: `WindowProxy`, dostęp między stronami i wiadomości.
//!
//! Wszystkie strony jednej karty dzielą silnik JavaScript, a każda ma swój realm. Strona dostaje prawdziwe obiekty tylko
//! ze stron o tym samym pochodzeniu. Okno obcej witryny jest osobnym obiektem [`Remote`], który przepuszcza wyłącznie to,
//! na co pozwala specyfikacja, więc nie trzeba niczego sprawdzać przy zwykłym dostępie do właściwości.

use crate::{
    canvas, Agent, Runtime, call_export, chunks, events,
    host::{Frame, Host},
    window,
    world::{R, World, as_node, dom_err, part, world, wrap},
};
use rf_dom::{Document, NodeId};
use rf_js::{Args, HostClass, Marker, ObjId, Packed, PropKey, Value, Vm};
use rf_net::Url;
use std::{cell::RefCell, rc::Rc};

pub(crate) type Page = Rc<RefCell<dyn Host>>;

// --- Strony i ich okna ---

/// Zakłada środowisko skryptów strony. Jej okno zastępuje poprzednie okno tej samej ramki, o ile pochodzenie jest to samo.
pub(crate) fn attach(vm: &mut Vm, agent: &Rc<Agent>, page: Page) -> Rc<World> {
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
        vm.scope(window::setup);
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
fn frame(w: &World) -> Option<Rc<dyn Frame>> {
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
        let f = vm.native_fn("", 3, |vm, a| {
            let (Some(n), url, first) = (as_node(vm, a.at(vm, 0)), a.at(vm, 1), a.at(vm, 2)) else { return Ok(Value::UNDEFINED) };
            let url = vm.to_text(url)?;
            if !fill(vm, n, &url)? && first == Value::TRUE {
                crate::scripts::resource(vm, n, true)?;
            }
            Ok(Value::UNDEFINED)
        });
        let args = vec![wrap(vm, n), vm.string(url), ready.into()];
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
    let arg = vm.string(src);
    let b = call_export(vm, "blobPage", &[arg])?;
    let Some(html) = b.as_obj().and_then(|b| vm.bytes(b)).map(|b| String::from_utf8_lossy(b).into_owned()) else { return Ok(false) };
    f.write(html, Url::parse(src), &w.host);
    Ok(true)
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
            "postMessage" => part(vm, this.into(), "postMessage", |vm| Ok(vm.native_fn("postMessage", 1, post_message).into()))?,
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

// --- Wiadomości ---

/// Obiekt przeglądarki rozłożony na czas drogi do innej strony.
pub(crate) enum Thing {
    Blob { bytes: Vec<u8>, kind: String, file: Option<(String, f64)> },
    /// A `CryptoKey` as text.
    Key(String),
    /// Klasa i liczby do konstruktora.
    Numbers(&'static str, Vec<f64>),
    Exception(String, String),
    Port(Value),
    Pixels(u32, u32, Vec<u8>),
    /// `ImageBitmap` albo `OffscreenCanvas`.
    Canvas(&'static str, canvas::Moved),
}

/// Wiadomość w kolejce zadań strony.
pub(crate) struct Letter {
    /// Port albo kanał. Bez niego wiadomość dostaje okno.
    pub to: Option<Value>,
    data: Packed,
    things: Vec<Thing>,
    /// Przeniesione porty w kolejności z listy.
    ports: Vec<Value>,
    origin: String,
    source: Option<Rc<dyn Frame>>,
    /// Pochodzenie, które musi mieć odbiorca.
    only: Option<String>,
}

impl Letter {
    pub fn trace(&self, m: &mut Marker) {
        self.to.iter().chain(&self.ports).for_each(|&v| m.value(v));
        self.things.iter().for_each(|t| if let Thing::Port(v) = t { m.value(*v) });
        self.data.trace(m);
    }
}

pub(crate) fn clone_error(vm: &mut Vm) -> rf_js::Throw {
    dom_err(vm, "DataCloneError", "The object could not be cloned.")
}

/// Rozkłada obiekt napisany w plikach JS. `None` oznacza zwykły obiekt strony.
fn thing(vm: &mut Vm, o: ObjId, moved: &[Value], out: &mut Vec<Thing>) -> R<Option<usize>> {
    const CLASSES: &[&str] = &["MessagePort", "CryptoKey", "File", "Blob", "FileList", "DOMRect", "DOMRectReadOnly", "DOMPoint", "DOMPointReadOnly", "DOMException", "ImageData", "ImageBitmap", "OffscreenCanvas"];
    let w = world(vm);
    let chain: Vec<ObjId> = std::iter::successors(vm.prototype(o), |&p| vm.prototype(p)).take(8).collect();
    // Obiekt z samym `Object.prototype` należy do strony.
    if chain.len() < 2 {
        return Ok(None);
    }
    let ctors: Vec<(String, ObjId)> = w.exports.borrow().iter().filter_map(|(k, v)| Some((k.clone(), v.as_obj()?))).collect();
    let known: Vec<String> = ctors.into_iter().filter(|c| vm.is_ctor(c.1.into()) && vm.get(c.1, w.keys.prototype).ok().and_then(Value::as_obj).is_some_and(|p| chain.contains(&p))).map(|c| c.0).collect();
    let Some(&class) = CLASSES.iter().find(|c| known.iter().any(|k| k == *c)) else {
        // Zdarzenia, `Headers` i inne obiekty przeglądarki nie dają się kopiować.
        let ours = !known.is_empty() || w.ifaces.borrow().iter().flatten().any(|i| chain.contains(&i.1));
        return if ours { Err(clone_error(vm)) } else { Ok(None) };
    };
    let num = |vm: &mut Vm, k: &str| -> R<f64> {
        let k = vm.key(k);
        let v = vm.get(o, k)?;
        vm.to_number(v)
    };
    let t = match class {
        "MessagePort" if moved.contains(&o.into()) => Thing::Port(o.into()),
        "Blob" | "File" => {
            let b = call_export(vm, "blobBytes", &[o.into()])?;
            let bytes = b.as_obj().and_then(|b| vm.bytes(b)).unwrap_or_default().to_vec();
            let mut text = |k: &str| -> R<String> {
                let k = vm.key(k);
                let v = vm.get(o, k)?;
                vm.to_text(v)
            };
            let (kind, name) = (text("type")?, if class == "File" { Some(text("name")?) } else { None });
            let file = name.map(|n| num(vm, "lastModified").map(|t| (n, t))).transpose()?;
            Thing::Blob { bytes, kind, file }
        }
        "CryptoKey" => {
            let t = call_export(vm, "keyData", &[o.into()])?;
            Thing::Key(vm.to_text(t)?)
        }
        "DOMRect" | "DOMRectReadOnly" => Thing::Numbers(class, vec![num(vm, "x")?, num(vm, "y")?, num(vm, "width")?, num(vm, "height")?]),
        "DOMPoint" | "DOMPointReadOnly" => Thing::Numbers(class, vec![num(vm, "x")?, num(vm, "y")?, num(vm, "z")?, num(vm, "w")?]),
        "FileList" => Thing::Numbers(class, vec![]),
        "DOMException" => {
            let mut text = |k: &str| -> R<String> {
                let k = vm.key(k);
                let v = vm.get(o, k)?;
                vm.to_text(v)
            };
            Thing::Exception(text("message")?, text("name")?)
        }
        "ImageBitmap" | "OffscreenCanvas" => {
            let gone = moved.contains(&o.into());
            if class == "OffscreenCanvas" && !gone {
                return Err(clone_error(vm));
            }
            let Some(m) = canvas::lift(vm, o.into()).filter(|m| m.size != (0, 0) || class == "OffscreenCanvas") else { return Err(clone_error(vm)) };
            if gone {
                call_export(vm, "detach", &[o.into()])?;
            }
            Thing::Canvas(class, m)
        }
        "ImageData" => {
            let k = vm.key("data");
            let data = vm.get(o, k)?.as_obj().and_then(|d| vm.bytes(d)).unwrap_or_default().to_vec();
            Thing::Pixels(num(vm, "width")? as u32, num(vm, "height")? as u32, data)
        }
        _ => return Err(clone_error(vm)),
    };
    out.push(t);
    Ok(Some(out.len() - 1))
}

/// Składa obiekt przeglądarki z klas bieżącej strony.
fn build(vm: &mut Vm, t: Thing, ports: &[(Value, Value)]) -> R {
    let make = |vm: &mut Vm, class: &str, args: &[Value]| -> R {
        let c = chunks::export(vm, class)?.as_obj().unwrap();
        vm.construct(c, args, c).map(Value::from)
    };
    match t {
        Thing::Port(p) => Ok(ports.iter().find(|x| x.0 == p).map_or(Value::NULL, |x| x.1)),
        Thing::Numbers(class, list) => {
            let args: Vec<Value> = list.into_iter().map(Value::num).collect();
            make(vm, class, &args)
        }
        Thing::Exception(message, name) => {
            let args = [vm.string(message), vm.string(name)];
            make(vm, "DOMException", &args)
        }
        Thing::Pixels(w, h, data) => {
            let data = vm.array_buffer(data);
            call_export(vm, "imageData", &[data.into(), Value::num(w as f64), Value::num(h as f64)])
        }
        Thing::Canvas(class, m) => {
            let size = [Value::num(m.size.0 as f64), Value::num(m.size.1 as f64)];
            let o = call_export(vm, if class == "ImageBitmap" { "bitmap" } else { "offscreen" }, &size)?;
            canvas::drop_in(vm, o, m);
            Ok(o)
        }
        Thing::Key(text) => {
            let text = vm.string(text);
            call_export(vm, "keyOf", &[text])
        }
        Thing::Blob { bytes, kind, file } => {
            let (bytes, kind) = (vm.uint8_array(bytes), vm.string(kind));
            let (name, time) = file.map_or((Value::NULL, Value::ZERO), |(n, t)| (vm.string(n), Value::num(t)));
            call_export(vm, "blobOf", &[bytes.into(), kind, name, time])
        }
    }
}

/// Przenoszone obiekty: tablica albo, gdzie wolno (`options`), także `{ transfer }`.
fn transfer(vm: &mut Vm, v: Value, options: bool) -> R<Vec<Value>> {
    let k = vm.well_known("iterator");
    let list = match v.as_obj().filter(|_| options) {
        Some(o) if vm.get(o, k)?.is_undefined() => {
            let k = vm.key("transfer");
            vm.get(o, k)?
        }
        None if options => return Ok(vec![]),
        _ => v,
    };
    if list.is_undefined() {
        return Ok(vec![]);
    }
    let list = vm.iterate(list)?;
    let keys = Ports::of(vm);
    for (i, &v) in list.iter().enumerate() {
        if !v.is_object() {
            return Err(vm.type_error("The transfer list contains a value that is not an object."));
        }
        let fits = canvas::loose(vm, v) || v.as_obj().is_some_and(|o| vm.is_buffer(o) || !vm.hidden(o, keys.home).is_undefined() && vm.hidden(o, keys.gone).is_undefined());
        if !fits || list[..i].contains(&v) {
            return Err(clone_error(vm));
        }
    }
    Ok(list)
}

struct Load {
    data: Packed,
    things: Vec<Thing>,
    ports: Vec<Value>,
}

/// Rozkłada wartość w realmie nadawcy.
fn pack(vm: &mut Vm, data: Value, list: Vec<Value>) -> R<Load> {
    if data.as_obj().is_none() && !data.is_symbol() && list.is_empty() {
        return Ok(Load { data: Packed::plain(data), things: vec![], ports: vec![] });
    }
    let (buffers, ports): (Vec<Value>, Vec<Value>) = list.into_iter().partition(|v| v.as_obj().is_some_and(|o| vm.is_buffer(o)));
    let buffers: Vec<ObjId> = buffers.into_iter().filter_map(Value::as_obj).collect();
    let mut things = Vec::new();
    let data = vm.pack(data, &buffers, &mut |vm, o| thing(vm, o, &ports, &mut things))?;
    let ports: Vec<Value> = ports.into_iter().filter(|&p| !canvas::loose(vm, p)).collect();
    let keys = Ports::of(vm);
    ports.iter().filter_map(|p| p.as_obj()).for_each(|p| vm.set_hidden(p, keys.gone, true.into()));
    Ok(Load { data, things, ports })
}

/// Składa wartość w realmie odbiorcy. Oddaje ją i nowe porty.
fn unpack(vm: &mut Vm, load: Load) -> R<(Value, Vec<Value>)> {
    let mut ports = Vec::new();
    for p in load.ports {
        ports.push((p, move_port(vm, p.as_obj().unwrap())?));
    }
    let mut things: Vec<Option<Thing>> = load.things.into_iter().map(Some).collect();
    let v = vm.unpack(load.data, &mut |vm, i| build(vm, things[i].take().unwrap(), &ports))?;
    Ok((v, ports.into_iter().map(|p| p.1).collect()))
}

const KEY: &[u8] = b"key";

/// The bytes of a value for `IndexedDB`. Besides plain data only files and keys can be kept.
pub(crate) fn freeze(vm: &mut Vm, v: Value) -> R<Vec<u8>> {
    let load = pack(vm, v, vec![])?;
    let mut out = Vec::new();
    let mut put = |b: &[u8]| {
        out.extend((b.len() as u32).to_le_bytes());
        out.extend(b);
    };
    put(&load.data.bytes(vm));
    for t in &load.things {
        // Four fields each. The last one is the time of a file, nothing for other data, `KEY` for a key.
        let four: [&[u8]; 4] = match t {
            Thing::Blob { bytes, kind, file: None } => [bytes, kind.as_bytes(), b"", b""],
            Thing::Blob { bytes, kind, file: Some((name, time)) } => [bytes, kind.as_bytes(), name.as_bytes(), &time.to_le_bytes()],
            Thing::Key(text) => [text.as_bytes(), b"", b"", KEY],
            _ => return Err(clone_error(vm)),
        };
        four.into_iter().for_each(&mut put);
    }
    Ok(out)
}

/// The value from [`freeze`], or `undefined` when the file it was in is damaged.
pub(crate) fn thaw(vm: &mut Vm, bytes: &[u8]) -> R {
    let mut rest = bytes;
    let fields: Vec<&[u8]> = std::iter::from_fn(|| {
        let (n, b) = rest.split_first_chunk::<4>()?;
        let (field, b) = b.split_at_checked(u32::from_le_bytes(*n) as usize)?;
        rest = b;
        Some(field)
    })
    .collect();
    let Some((data, files)) = fields.split_first() else { return Ok(Value::UNDEFINED) };
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let mut things: Vec<Option<Thing>> = files.as_chunks().0.iter().map(|&[bytes, kind, name, time]| {
        Some(if time == KEY { Thing::Key(text(bytes)) } else { Thing::Blob { bytes: bytes.to_vec(), kind: text(kind), file: time.try_into().ok().map(|t| (text(name), f64::from_le_bytes(t))) } })
    }).collect();
    let Some(data) = vm.packed(data) else { return Ok(Value::UNDEFINED) };
    vm.unpack(data, &mut |vm, i| things.get_mut(i).and_then(Option::take).map_or(Ok(Value::NULL), |t| build(vm, t, &[])))
}

/// `structuredClone(wartość, { transfer })`.
pub(crate) fn structured_clone(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 1, "structuredClone' on 'Window")?;
    let list = {
        let o = a.at(vm, 1);
        transfer(vm, o, true)?
    };
    let load = pack(vm, a.at(vm, 0), list)?;
    unpack(vm, load).map(|x| x.0)
}

/// `okno.postMessage(dane, pochodzenie, transfer)` albo `postMessage(dane, { targetOrigin, transfer })`.
pub(crate) fn post_message(vm: &mut Vm, a: Args) -> R {
    // Nadawcą jest strona, której kod woła tę funkcję, a nie ta, do której funkcja należy.
    let from = vm.caller_realm();
    let to = vm.host_data::<Rc<dyn Frame>>(a.this).cloned();
    let home = world(vm);
    vm.in_realm(from, |vm| {
        vm.need_args(&a, 1, "postMessage' on 'Window")?;
        let me = world(vm);
        let (second, third) = (a.at(vm, 1), a.at(vm, 2));
        let options = second.as_obj().is_some();
        let target = match second.as_obj() {
            Some(o) => {
                let k = vm.key("targetOrigin");
                vm.get(o, k)?
            }
            None => second,
        };
        let target = if target.is_undefined() || target.is_null() && options { "/".to_owned() } else { vm.to_text(target)? };
        let mine = me.host.borrow().origin();
        let only = match &*target {
            "*" => None,
            "/" => Some(mine.to_string()),
            t => match Url::parse(t) {
                Some(u) => Some(u.origin()),
                None => return Err(dom_err(vm, "SyntaxError", &format!("Failed to execute 'postMessage' on 'Window': Invalid target origin '{t}' in a call to 'postMessage'."))),
            },
        };
        let list = if options {
            let k = vm.key("transfer");
            let v = vm.get(second.as_obj().unwrap(), k)?;
            transfer(vm, v, false)?
        } else {
            transfer(vm, third, false)?
        };
        let load = pack(vm, a.at(vm, 0), list)?;
        let target = match &to {
            Some(f) => {
                let page = f.page();
                // Obca strona bez skryptów nie ma komu oddać wiadomości.
                let r = page.borrow().runtime().and_then(|r| r.world());
                r
            }
            None => Some(home),
        };
        if let Some(t) = target {
            let letter = Letter { to: None, data: load.data, things: load.things, ports: load.ports, origin: shown(&mine).to_owned(), source: frame(&me), only };
            t.timers.borrow_mut().mail(letter);
        }
        Ok(Value::UNDEFINED)
    })
}

/// Oddaje wiadomość: okno albo port dostaje zdarzenie `message`.
pub(crate) fn deliver(vm: &mut Vm, l: Letter) -> R<()> {
    let w = world(vm);
    if l.only.as_ref().is_some_and(|o| **o != *w.host.borrow().origin()) {
        return Ok(());
    }
    let port = l.to.and_then(Value::as_obj);
    if let Some(p) = port {
        let keys = Ports::of(vm);
        // Port mógł w międzyczasie wyjechać do innej strony albo jeszcze nie zacząć odbierać.
        let channel = w.channels.borrow().iter().any(|c| c.1 == p.into());
        if !vm.hidden(p, keys.gone).is_undefined() || vm.hidden(p, keys.home).is_undefined() && !channel {
            w.parked.borrow_mut().push(l);
            return Ok(());
        }
        if !vm.hidden(p, keys.waits).is_undefined() {
            w.parked.borrow_mut().push(l);
            return Ok(());
        }
    }
    let Letter { data, things, ports, origin, source, .. } = l;
    let source = match source {
        Some(f) => window_of(vm, &f),
        None if port.is_none() => vm.global().into(),
        None => Value::NULL,
    };
    let target = port.map_or(vm.global().into(), Value::from);
    let origin = vm.string(origin);
    let (kind, data, ports) = match unpack(vm, Load { data, things, ports }) {
        Ok((d, p)) => ("message", d, p),
        Err(t) if t.is_termination() => return Err(t),
        Err(_) => ("messageerror", Value::NULL, vec![]),
    };
    let ports = vm.array(ports);
    events::fire(vm, target, "MessageEvent", kind, (false, false, true), &[("data", data), ("origin", origin), ("source", source), ("ports", ports.into())]).map(drop)
}

// --- Porty i kanały ---

/// Ukryte pola portu. Porty jednej pary trzymają się nawzajem, więc żyją i znikają razem.
struct Ports {
    other: PropKey,
    /// Numer strony, do której port należy.
    home: PropKey,
    /// Port wyjechał do innej strony.
    gone: PropKey,
    /// Port nie zaczął jeszcze odbierać.
    waits: PropKey,
}

impl Ports {
    fn of(vm: &mut Vm) -> Ports {
        Ports { other: vm.private_key("port.other"), home: vm.private_key("port.home"), gone: vm.private_key("port.gone"), waits: vm.private_key("port.waits") }
    }
}

fn home_of(vm: &mut Vm, port: ObjId) -> Option<Rc<World>> {
    let k = Ports::of(vm);
    let id = vm.hidden(port, k.home).as_int()?;
    let agent = world(vm).agent.upgrade()?;
    agent.each().find(|w| w.serial == id as u32)
}

/// `$.joinPorts(a, b)` albo `$.joinPorts(a)` dla portu, który dopiero przejmie miejsce innego.
pub(crate) fn join_ports(vm: &mut Vm, a: Args) -> R {
    let (Some(x), y) = (a.at(vm, 0).as_obj(), a.at(vm, 1).as_obj()) else { return Ok(Value::UNDEFINED) };
    let (k, home) = (Ports::of(vm), Value::int(world(vm).serial as i32));
    for (p, other) in [(Some(x), y), (y, Some(x))] {
        let Some(p) = p else { continue };
        vm.set_hidden(p, k.other, other.map_or(Value::UNDEFINED, Value::from));
        vm.set_hidden(p, k.home, home);
        vm.set_hidden(p, k.waits, true.into());
    }
    Ok(Value::UNDEFINED)
}

/// Nowy port bieżącej strony przejmuje miejsce portu, który przyjechał z innej.
fn move_port(vm: &mut Vm, old: ObjId) -> R {
    let k = Ports::of(vm);
    let from = home_of(vm, old);
    let new = call_export(vm, "newPort", &[])?;
    let n = new.as_obj().unwrap();
    let other = vm.hidden(old, k.other);
    vm.set_hidden(n, k.other, other);
    if let Some(o) = other.as_obj() {
        vm.set_hidden(o, k.other, new);
    }
    vm.set_hidden(old, k.other, Value::UNDEFINED);
    // Wiadomości, które przyszły przed przeprowadzką, jadą za portem.
    if let Some(w) = from {
        let mut parked = w.parked.borrow_mut();
        let (mine, rest): (Vec<Letter>, Vec<Letter>) = std::mem::take(&mut *parked).into_iter().partition(|l| l.to == Some(old.into()));
        *parked = rest;
        drop(parked);
        let late = w.timers.borrow_mut().take_mail(old.into());
        world(vm).parked.borrow_mut().extend(mine.into_iter().chain(late).map(|l| Letter { to: Some(new), ..l }));
    }
    Ok(new)
}

/// `$.portPost(port, dane, transfer)`.
pub(crate) fn port_post(vm: &mut Vm, a: Args) -> R {
    let Some(p) = a.at(vm, 0).as_obj() else { return Ok(Value::UNDEFINED) };
    let list = {
        let v = a.at(vm, 2);
        transfer(vm, v, true)?
    };
    let k = Ports::of(vm);
    if list.contains(&p.into()) {
        return Err(dom_err(vm, "DataCloneError", "Port at index 0 contains the source port."));
    }
    let load = pack(vm, a.at(vm, 1), list)?;
    let to = if vm.hidden(p, k.gone).is_undefined() { vm.hidden(p, k.other) } else { Value::UNDEFINED };
    if let Some(w) = to.as_obj().and_then(|o| home_of(vm, o)) {
        let l = Letter { to: Some(to), data: load.data, things: load.things, ports: load.ports, origin: String::new(), source: None, only: None };
        w.timers.borrow_mut().mail(l);
    }
    Ok(Value::UNDEFINED)
}
/// `$.portStart(port)`: odtąd wiadomości zamieniają się w zdarzenia.
pub(crate) fn port_start(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let Some(p) = v.as_obj() else { return Ok(Value::UNDEFINED) };
    let k = Ports::of(vm);
    if vm.hidden(p, k.waits).is_undefined() {
        return Ok(Value::UNDEFINED);
    }
    vm.set_hidden(p, k.waits, Value::UNDEFINED);
    let w = world(vm);
    let (mine, rest): (Vec<Letter>, Vec<Letter>) = w.parked.take().into_iter().partition(|l| l.to == Some(v));
    *w.parked.borrow_mut() = rest;
    w.timers.borrow_mut().mail_first(mine);
    Ok(Value::UNDEFINED)
}
pub(crate) fn port_close(vm: &mut Vm, a: Args) -> R {
    let k = Ports::of(vm);
    if let Some(p) = a.at(vm, 0).as_obj()
        && let Some(o) = vm.hidden(p, k.other).as_obj()
    {
        vm.set_hidden(o, k.other, Value::UNDEFINED);
        vm.set_hidden(p, k.other, Value::UNDEFINED);
    }
    Ok(Value::UNDEFINED)
}

/// `$.channel(kanał, nazwa)` zapisuje kanał, a bez nazwy go zamyka. Zwraca, czy kanał był otwarty.
pub(crate) fn channel(vm: &mut Vm, a: Args) -> R {
    let (me, name) = (a.at(vm, 0), a.at(vm, 1));
    let w = world(vm);
    if !name.is_undefined() {
        let name = vm.to_text(name)?;
        w.channels.borrow_mut().push((name, me));
        return Ok(true.into());
    }
    let mut list = w.channels.borrow_mut();
    let n = list.len();
    list.retain(|c| c.1 != me);
    Ok((list.len() < n).into())
}
/// `$.broadcast(kanał, dane)` do wszystkich kanałów tej nazwy na stronach tego samego pochodzenia.
pub(crate) fn broadcast(vm: &mut Vm, a: Args) -> R {
    let me = a.at(vm, 0);
    let w = world(vm);
    let Some(name) = w.channels.borrow().iter().find(|c| c.1 == me).map(|c| c.0.clone()) else { return Ok(false.into()) };
    let origin = w.host.borrow().origin();
    let agent = w.agent.upgrade().expect("silnik działa");
    let same: Vec<Rc<World>> = agent.each().filter(|x| x.host.borrow().origin() == origin).collect();
    // Bez odbiorców dane i tak muszą dać się skopiować.
    pack(vm, a.at(vm, 1), vec![])?;
    for x in same {
        let to: Vec<Value> = x.channels.borrow().iter().filter(|c| c.0 == name && c.1 != me).map(|c| c.1).collect();
        for t in to {
            let load = pack(vm, a.at(vm, 1), vec![])?;
            x.timers.borrow_mut().mail(Letter { to: Some(t), data: load.data, things: load.things, ports: vec![], origin: shown(&origin).to_owned(), source: None, only: None });
        }
    }
    Ok(true.into())
}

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
