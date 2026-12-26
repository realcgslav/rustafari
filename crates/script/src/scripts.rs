//! Skrypty strony: kiedy który się uruchamia, moduły i `document.write`.

use crate::{
    call_export, enter, events,
    host::Change,
    mutate,
    net, tables,
    world::{R, Stage, World, world, wrap},
};
use rf_dom::{Document, NodeData, NodeId, Ns};
use rf_html::Parser;
use rf_js::{Handle, ModuleId, Throw, Value, Vm};
use rf_net::{Credentials, Response, Url, trace};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    mem::take,
    time::Instant,
};

/// Co uruchomić, gdy przyjdzie kolej.
enum Source {
    Text { src: String, name: String },
    Module(ModuleId),
    Failed,
}

struct Item {
    id: u64,
    node: NodeId,
    /// Skrypt z adresu zgłasza `load`, a wpisany w stronę nie.
    external: bool,
}

/// Moduł o danym adresie.
enum Entry {
    Loading,
    Ready(ModuleId),
    Failed(Handle),
}

enum Waiter {
    Script(u64),
    Import(Handle),
}

#[derive(Default)]
pub(crate) struct Scripts {
    /// Skrypty, których już nie wolno uruchomić.
    pub started: HashSet<NodeId>,
    /// Wstawione przez parser, a nie przez kod.
    pub parsed: HashSet<NodeId>,
    /// Skrypt z kodu ustawił `async`, więc sam decyduje o kolejności.
    pub ordered_flag: HashSet<NodeId>,
    pub current: Option<NodeId>,
    /// The script that runs now for the first time is from another server that did not allow the page to read it.
    pub quiet: bool,
    parser: Option<Parser>,
    /// Opened by `document.open()` and not closed yet.
    pub opened: bool,
    /// Opened by a script at least once.
    written: bool,
    blocking: Option<Item>,
    deferred: VecDeque<Item>,
    ordered: VecDeque<Item>,
    soon: Vec<Item>,
    ready: HashMap<u64, Source>,
    modules: HashMap<String, Entry>,
    /// Modules asked for together with cookies, because of `crossorigin=use-credentials` on the script they came from.
    trusting: HashSet<String>,
    waiters: Vec<(String, Waiter)>,
    imports: Option<Handle>,
    /// Obrazy, które zamówi koniec bieżącego kodu.
    images: HashSet<NodeId>,
    /// Od tego węzła zaczynają się dodane przez parser po ostatnim sprawdzeniu.
    fresh: usize,
    interactive: bool,
    content_loaded: bool,
    /// Skrypty strony czekające na sieć; do ich końca nie ma `load`.
    pending: usize,
}

impl Scripts {
    pub fn nodes(&self) -> Vec<NodeId> {
        let items = self.blocking.iter().chain(&self.deferred).chain(&self.ordered).chain(&self.soon);
        items.map(|i| i.node).chain(self.current).collect()
    }
    pub fn is_parsing(&self) -> bool {
        self.parser.is_some()
    }
}

pub(crate) fn setup(vm: &mut Vm) {
    vm.set_import_handler(|vm, req| {
        let promise = req.promise.clone();
        if let Err(t) = import(vm, req)
            && !t.is_termination()
        {
            let _ = finish_import(vm, &promise, Err(t.value()));
        }
    });
    vm.set_import_meta_handler(|vm, meta, name| {
        let url = vm.string(name);
        vm.define_value(meta, "url", url, true);
        let name = name.to_owned();
        let f = vm.function("resolve", 1, move |vm, a| {
            let s = a.at(vm, 0);
            let s = vm.to_text(s)?;
            let u = resolve(vm, &s, &name)?;
            Ok(vm.string(u.to_string()))
        });
        vm.define_value(meta, "resolve", f.into(), true);
    });
}

// --- Parsowanie ---

pub(crate) fn open(vm: &mut Vm, html: &str, xml: bool) -> R<()> {
    let w = world(vm);
    w.scripts.borrow_mut().parser = Some(if xml { Parser::xml(html, true) } else { Parser::new(html, true) });
    w.edit(|d| *d = Document::new());
    Ok(())
}

/// Wykonuje `f` na parserze, który na ten czas dostaje dokument strony.
fn parse<T>(w: &World, f: impl FnOnce(&mut Parser) -> T) -> Option<T> {
    let mut s = w.scripts.borrow_mut();
    let p = s.parser.as_mut()?;
    w.edit(|d| std::mem::swap(d, &mut p.doc));
    let out = f(p);
    w.edit(|d| std::mem::swap(d, &mut p.doc));
    Some(out)
}

/// Parser dodał węzły: układ, obserwatory i własne elementy muszą się o nich dowiedzieć.
fn grown(vm: &mut Vm) -> R<()> {
    let w = world(vm);
    let from = w.scripts.borrow().fresh;
    let to = w.doc(|d| d.slots_used());
    w.scripts.borrow_mut().fresh = to;
    let mut growth = parse(&w, |p| std::mem::take(&mut p.growth)).unwrap_or_default();
    let new = || (from..to).filter_map(|i| NodeId::from_raw(i as u32 + 1));
    // Sheets, the title and the base address are looked for in the whole document, so only when there may be another one.
    let sheets = growth.disturbed || w.doc(|d| new().flat_map(|n| [Some(n), d.parent(n)]).flatten().chain(growth.places.iter().copied()).any(|n| mutate::told_by(d, n)));
    if growth.disturbed || growth.content {
        // What is new itself has no layout yet.
        growth.places.retain(|n| n.index() < from);
        growth.places.sort_unstable_by_key(|n| n.index());
        growth.places.dedup();
        w.changed(if growth.disturbed { Change::Child { parent: NodeId::ROOT, node: NodeId::ROOT } } else { Change::Grown(&growth.places) });
    } else {
        for node in growth.hidden {
            if let Some(parent) = w.doc(|d| d.parent(node)) {
                w.changed(Change::Child { parent, node });
            }
        }
    }
    if from == to {
        return Ok(());
    }
    if sheets {
        w.changed(Change::Sheets);
    }
    mutate::parsed(vm, new().collect())
}

/// Jeden krok strony: kolejny kawałek HTML albo skrypt, na który przyszła pora. `false`, gdy trzeba czekać.
pub(crate) fn step(vm: &mut Vm) -> R<bool> {
    let w = world(vm);
    // Węzły, które doszły między kolejnymi krokami, dodał skrypt, a nie parser.
    w.scripts.borrow_mut().fresh = w.doc(|d| d.slots_used());
    // Skrypty asynchroniczne nie czekają na nikogo.
    let soon = {
        let mut s = w.scripts.borrow_mut();
        let at = s.soon.iter().position(|i| s.ready.contains_key(&i.id));
        at.map(|i| s.soon.remove(i))
    };
    if let Some(i) = soon {
        run(vm, i)?;
        return Ok(true);
    }
    if let Some(i) = next(&w, |s| &mut s.ordered) {
        run(vm, i)?;
        return Ok(true);
    }
    if w.scripts.borrow().parser.is_some() {
        if w.scripts.borrow().blocking.is_some() {
            let ready = w.scripts.borrow().blocking.as_ref().is_some_and(|i| w.scripts.borrow().ready.contains_key(&i.id));
            if !ready || !w.host.borrow_mut().styled() {
                return Ok(false);
            }
            let i = w.scripts.borrow_mut().blocking.take().unwrap();
            run(vm, i)?;
            return Ok(true);
        }
        let start = Instant::now();
        // Nobody knows yet what else will be written into an opened document.
        let opened = w.scripts.borrow().opened;
        let found = parse(&w, |p| if opened { p.run_to(0) } else { p.run() }).flatten();
        grown(vm)?;
        trace(Some(start), || "parse".into());
        match found {
            Some(n) => {
                w.scripts.borrow_mut().parsed.insert(n);
                prepare(vm, n)?;
            }
            None if opened => return Ok(false),
            None => {
                let mut s = w.scripts.borrow_mut();
                // Parser zwalniamy razem ze źródłem; dokument jest już w stronie.
                s.parser = None;
                s.interactive = true;
            }
        }
        return Ok(true);
    }
    if w.scripts.borrow_mut().interactive {
        w.scripts.borrow_mut().interactive = false;
        ready(vm, "interactive")?;
        return Ok(true);
    }
    if w.ready.get() == "loading" {
        return Ok(false);
    }
    if !w.scripts.borrow().content_loaded {
        if !w.scripts.borrow().deferred.is_empty() {
            if !w.host.borrow_mut().styled() {
                return Ok(false);
            }
            let Some(i) = next(&w, |s| &mut s.deferred) else { return Ok(false) };
            run(vm, i)?;
            return Ok(true);
        }
        w.scripts.borrow_mut().content_loaded = true;
        let doc = wrap(vm, NodeId::ROOT);
        w.reach(Stage::ContentStart);
        events::fire_simple(vm, doc, "DOMContentLoaded", true)?;
        w.reach(Stage::ContentEnd);
        return Ok(true);
    }
    if w.ready.get() == "interactive" {
        let waits = {
            let s = w.scripts.borrow();
            s.pending > 0 || !s.soon.is_empty() || !s.ordered.is_empty()
        };
        if waits || !w.host.borrow_mut().settled() {
            return Ok(false);
        }
        ready(vm, "complete")?;
        let g = vm.global().into();
        w.reach(Stage::LoadStart);
        events::fire_simple(vm, g, "load", false)?;
        w.reach(Stage::LoadEnd);
        events::fire(vm, g, "PageTransitionEvent", "pageshow", (false, false, false), &[])?;
        return Ok(true);
    }
    Ok(false)
}

fn ready(vm: &mut Vm, state: &'static str) -> R<()> {
    let w = world(vm);
    trace(None, || format!("{} {state}", if w.host.borrow().frame().is_some_and(|f| f.parent().is_some()) { "frame" } else { "document" }));
    w.ready.set(state);
    w.reach(if state == "complete" { Stage::Complete } else { Stage::Interactive });
    let doc = wrap(vm, NodeId::ROOT);
    events::fire_simple(vm, doc, "readystatechange", false).map(drop)
}

/// Pierwszy z kolejki, o ile już przyszedł.
fn next(w: &World, queue: fn(&mut Scripts) -> &mut VecDeque<Item>) -> Option<Item> {
    let mut s = w.scripts.borrow_mut();
    let id = queue(&mut s).front()?.id;
    if s.ready.contains_key(&id) { queue(&mut s).pop_front() } else { None }
}

/// Doczytuje stronę bez uruchamiania skryptów, gdy te zostały wyłączone.
pub(crate) fn finish_quietly(w: &World) {
    if parse(w, |p| while p.run().is_some() {}).is_some() {
        w.scripts.borrow_mut().parser = None;
        w.changed(Change::Child { parent: NodeId::ROOT, node: NodeId::ROOT });
        w.changed(Change::Sheets);
        let hosts: Vec<NodeId> = w.doc(|d| d.all_descendants(NodeId::ROOT).filter(|&n| crate::is_host(d, n)).collect());
        w.doc(|d| d.all_descendants(NodeId::ROOT).filter(|&n| crate::media::is_media(d, n)).collect::<Vec<_>>()).into_iter().for_each(|n| crate::media::ask(w, n, crate::Play::Found));
        hosts.into_iter().filter(|&n| w.host.borrow().child(n).is_none()).for_each(|n| _ = w.host.borrow_mut().embed(n, None));
    }
    w.ready.set("complete");
}

/// Strona wczytała się, zanim ktokolwiek zapytał o jej okno: skryptów nie miała, a zdarzenia końca może mieć jeszcze przed sobą.
pub(crate) fn adopt_loaded(w: &World) {
    let settled = w.host.borrow_mut().settled();
    w.framed.set(true);
    w.scripts.borrow_mut().content_loaded = true;
    w.ready.set(if settled { "complete" } else { "interactive" });
}

// --- document.write ---

pub(crate) fn write(vm: &mut Vm, s: &str) -> R<()> {
    let w = world(vm);
    if w.scripts.borrow().parser.is_none() {
        // Writing starts a loaded page anew. A page still loading whose parser has ended is written into by mistake,
        // unless a script wrote all of it.
        if w.ready.get() != "complete" && !w.scripts.borrow().written {
            return Ok(());
        }
        reopen(vm)?;
    }
    w.scripts.borrow_mut().fresh = w.doc(|d| d.slots_used());
    let Some(mark) = parse(&w, |p| p.write(s)) else { return Ok(()) };
    if w.scripts.borrow().blocking.is_some() {
        return Ok(());
    }
    loop {
        let found = parse(&w, |p| p.run_to(mark)).flatten();
        grown(vm)?;
        let Some(n) = found else { return Ok(()) };
        w.scripts.borrow_mut().parsed.insert(n);
        prepare(vm, n)?;
        if w.scripts.borrow().blocking.is_some() {
            return Ok(());
        }
    }
}

/// `document.open()`: an empty document that the page writes from the start. Whoever listened to the old one is forgotten,
/// or a page that writes itself in its own `load` would never end.
pub(crate) fn reopen(vm: &mut Vm) -> R<()> {
    let w = world(vm);
    if w.scripts.borrow().parser.is_some() {
        return Ok(());
    }
    crate::frames::opened(&w);
    mutate::replace_all(vm, NodeId::ROOT, None)?;
    events::forget(vm);
    w.ready.set("loading");
    let mut s = w.scripts.borrow_mut();
    (s.opened, s.written, s.content_loaded) = (true, true, false);
    s.parser = Some(w.edit(|d| {
        let mut p = Parser::inside(take(d), NodeId::ROOT, "", true);
        *d = take(&mut p.doc);
        p
    }));
    Ok(())
}

pub(crate) fn close(vm: &mut Vm) -> R<()> {
    // The document is interactive at once, and the rest of its events come in the next steps.
    let w = world(vm);
    if take(&mut w.scripts.borrow_mut().opened) {
        while step(vm)? && w.scripts.borrow().parser.is_some() {}
        if w.scripts.borrow().interactive {
            step(vm)?;
        }
    }
    Ok(())
}

// --- Przygotowanie skryptu ---

const JAVASCRIPT: &[&str] = &[
    "", "text/javascript", "application/javascript", "application/x-javascript", "text/ecmascript", "application/ecmascript", "text/jscript", "text/livescript", "text/x-javascript", "text/x-ecmascript",
    "text/javascript1.0", "text/javascript1.1", "text/javascript1.2", "text/javascript1.3", "text/javascript1.4", "text/javascript1.5",
];

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Classic,
    Module,
    ImportMap,
    Data,
}

fn kind(d: &Document, n: NodeId) -> Kind {
    let t = match (d.attr(n, "type"), d.attr(n, "language")) {
        (Some(t), _) => t.trim().to_ascii_lowercase(),
        (None, Some(l)) if !l.is_empty() => format!("text/{}", l.to_ascii_lowercase()),
        _ => String::new(),
    };
    match &*t {
        "module" => Kind::Module,
        "importmap" => Kind::ImportMap,
        t if JAVASCRIPT.contains(&t) => Kind::Classic,
        _ => Kind::Data,
    }
}

/// Czy znacznik `<script>` w ogóle wymaga silnika JavaScript.
pub fn preload(html: &str) -> bool {
    let b = html.as_bytes();
    let tag = |at: usize| b.get(at..at + 7).is_some_and(|t| t.eq_ignore_ascii_case(b"<script"));
    b.iter().enumerate().any(|(i, &c)| c == b'<' && tag(i)) || has_handler(b)
}

/// Atrybut `on*` z małej litery po białym znaku, np. ` onclick=`.
fn has_handler(b: &[u8]) -> bool {
    b.windows(3).enumerate().any(|(i, w)| {
        w[0].is_ascii_whitespace() && w[1].eq_ignore_ascii_case(&b'o') && w[2].eq_ignore_ascii_case(&b'n') && {
            let rest = &b[i + 3..];
            let n = rest.iter().take_while(|c| c.is_ascii_alphabetic()).count();
            (4..24).contains(&n) && rest[n..].iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'=')
        }
    }) || b.windows(11).any(|w| w.eq_ignore_ascii_case(b"javascript:"))
}

/// Skrypt trafił do dokumentu albo dostał treść. Uruchamia go lub ustawia w kolejce.
pub(crate) fn prepare(vm: &mut Vm, n: NodeId) -> R<()> {
    let w = world(vm);
    if w.scripts.borrow().started.contains(&n) || !w.host.borrow().scripting() {
        return Ok(());
    }
    let parsed = w.scripts.borrow().parsed.contains(&n);
    let (kind, src, text, has_async, defer, nomodule, connected, svg) = w.doc(|d| {
        let svg = d.ns(n) == Some(Ns::Svg);
        let src = d.attr(n, "src").or_else(|| d.attr(n, "href").or(d.attr(n, "xlink:href")).filter(|_| svg)).map(str::to_owned);
        let text: String = d.children(n).filter(|&c| matches!(d.data(c), NodeData::Text(_))).filter_map(|c| d.text(c)).collect();
        (kind(d, n), src, text, d.attr(n, "async").is_some(), d.attr(n, "defer").is_some(), d.attr(n, "nomodule").is_some(), d.is_connected(n), svg)
    });
    if kind == Kind::Data || !connected || src.is_none() && text.is_empty() {
        return Ok(());
    }
    w.scripts.borrow_mut().started.insert(n);
    if kind == Kind::Classic && nomodule || svg && kind != Kind::Classic {
        return Ok(());
    }
    if kind == Kind::ImportMap {
        return enter(vm, |vm| import_map(vm, &text));
    }
    let id = w.new_id();
    let external = src.is_some();
    let item = Item { id, node: n, external };
    let base = w.host.borrow().base().to_string();
    if !external && kind == Kind::Classic {
        let name = w.host.borrow().url().to_string();
        w.scripts.borrow_mut().ready.insert(id, Source::Text { src: text, name });
        // Skrypt po arkuszu musi widzieć jego style.
        if parsed && !w.host.borrow_mut().styled() && w.scripts.borrow().parser.is_some() {
            w.scripts.borrow_mut().blocking = Some(item);
            return Ok(());
        }
        return run(vm, item);
    }
    let async_ = has_async || !parsed && !w.scripts.borrow().ordered_flag.contains(&n);
    let blocks = kind == Kind::Classic && parsed && !async_ && !defer;
    let start = |vm: &mut Vm| -> R<()> {
        let Some(src) = &src else {
            // Moduł wpisany w stronę ma jej adres, ale nie może trafić pod ten sam klucz co inne.
            let name = format!("{}#modul-{id}", base.split('#').next().unwrap_or_default());
            return match vm.compile_module(&text, &base) {
                Ok(m) => {
                    settle_module(vm, &name, m)?;
                    wait_module(vm, name, Waiter::Script(id))
                }
                Err(t) if t.is_termination() => Err(t),
                Err(t) => {
                    events::report(vm, t)?;
                    failed(vm, id);
                    Ok(())
                }
            };
        };
        let url = if src.trim().is_empty() { None } else { world(vm).host.borrow().base().join(src) };
        let Some(url) = url else {
            failed(vm, id);
            return Ok(());
        };
        if kind == Kind::Module {
            let name = Url { fragment: None, ..url }.to_string();
            let attribute = world(vm).doc(|d| Credentials::module(d.attr(n, "crossorigin")));
            if attribute == Credentials::Include {
                w.scripts.borrow_mut().trusting.insert(name.clone());
            }
            load_module(vm, &name, "", false)?;
            wait_module(vm, name, Waiter::Script(id))
        } else {
            let consent = world(vm).doc(|d| Credentials::of(d.attr(n, "crossorigin")));
            net::script(vm, url, id, consent, blocks);
            Ok(())
        }
    };
    {
        let mut s = w.scripts.borrow_mut();
        s.pending += 1;
        if blocks {
            s.blocking = Some(item);
        } else if parsed && !async_ {
            s.deferred.push_back(item);
        } else if !async_ {
            s.ordered.push_back(item);
        } else {
            s.soon.push(item);
        }
    }
    start(vm)
}

fn failed(vm: &Vm, id: u64) {
    done(&world(vm), id, Source::Failed);
}

fn done(w: &World, id: u64, s: Source) {
    let mut x = w.scripts.borrow_mut();
    x.pending = x.pending.saturating_sub(1);
    x.ready.insert(id, s);
}

/// Przyszła treść skryptu z sieci.
pub(crate) fn arrived(vm: &mut Vm, id: u64, reply: Result<Response, String>) {
    let w = world(vm);
    let s = match reply {
        Ok(r) if !r.may_run() => {
            w.print("error", &format!("{}: \"{}\" is not the type of a script", r.url, r.kind()));
            Source::Failed
        }
        Ok(r) if (200..300).contains(&r.status) || r.url.scheme == "data" => {
            let charset = r.header("content-type").and_then(net::charset);
            Source::Text { src: net::decode(&r.body, charset.as_deref()), name: r.url.to_string() }
        }
        Ok(r) => {
            w.print("error", &format!("{}: answer {}", r.url, r.status));
            Source::Failed
        }
        Err(e) => {
            w.print("error", &format!("skrypt: {e}"));
            Source::Failed
        }
    };
    done(&w, id, s);
}

fn run(vm: &mut Vm, i: Item) -> R<()> {
    let w = world(vm);
    let Some(source) = w.scripts.borrow_mut().ready.remove(&i.id) else { return Ok(()) };
    let el = wrap(vm, i.node);
    let ok = match source {
        Source::Failed => false,
        Source::Text { src, name } => {
            let shadowed = w.doc(|d| d.root(i.node) != NodeId::ROOT);
            let old = std::mem::replace(&mut w.scripts.borrow_mut().current, Some(i.node).filter(|_| !shadowed));
            let start = Instant::now();
            let quiet = w.is_muted(&name);
            let before = std::mem::replace(&mut w.scripts.borrow_mut().quiet, quiet);
            let out = enter(vm, |vm| tables::run(vm, &src, &name).map(drop));
            w.scripts.borrow_mut().quiet = before;
            trace(Some(start), || format!("script {} B {name}", src.len()));
            w.scripts.borrow_mut().current = old;
            out?;
            true
        }
        Source::Module(m) => {
            let start = Instant::now();
            enter(vm, |vm| {
                let p = vm.run_module(m)?;
                // Błąd w module trafia do konsoli tak samo jak błąd skryptu.
                let f = vm.native_fn("", 1, |vm, a| {
                    let e = a.at(vm, 0);
                    events::report(vm, Throw::new(e))?;
                    Ok(Value::UNDEFINED)
                });
                vm.on_settled(p, Value::UNDEFINED, f.into());
                Ok(())
            })?;
            trace(Some(start), || format!("module {}", vm.module_name(m)));
            true
        }
    };
    if i.external {
        events::fire_simple(vm, el, if ok { "load" } else { "error" }, false)?;
    }
    Ok(())
}

/// Uruchamia kod z adresu `javascript:`. Wynik tekstowy zastępuje stronę w ramce. Zwraca, czy tak się stało.
pub(crate) fn run_url(vm: &mut Vm, code: &str) -> R<bool> {
    let src = rf_net::percent_decode(code);
    let name = world(vm).host.borrow().url().to_string();
    let mut replaced = false;
    if !world(vm).host.borrow().scripting() {
        return Ok(false);
    }
    enter(vm, |vm| {
        let v = vm.eval(&String::from_utf8_lossy(&src), &name)?;
        let w = world(vm);
        let page = w.host.borrow().frame();
        let Some(f) = page.filter(|f| v.is_string() && f.parent().is_some()) else { return Ok(()) };
        f.write(vm.to_text(v)?, None, &w.host);
        replaced = true;
        Ok(())
    })?;
    Ok(replaced)
}

/// Atrybut `src` obrazu się zmienił. Obraz może się wczytywać, nawet gdy nie ma go w dokumencie.
/// Zamówienie czeka do końca bieżącego kodu, bo strona często ustawia po `src` jeszcze `crossOrigin`.
pub(crate) fn image_changed(vm: &mut Vm, n: NodeId) {
    if world(vm).scripts.borrow_mut().images.insert(n) {
        let f = vm.native_fn("", 1, |vm, a| {
            if let Some(n) = crate::world::as_node(vm, a.at(vm, 0)) {
                let w = world(vm);
                w.scripts.borrow_mut().images.remove(&n);
                w.host.borrow_mut().want_image(n);
            }
            Ok(Value::UNDEFINED)
        });
        let el = wrap(vm, n);
        vm.queue_microtask(f.into(), &[el]);
    }
}

// --- Moduły ---

fn import_map(vm: &mut Vm, text: &str) -> R<()> {
    let base = world(vm).host.borrow().base().to_string();
    let args = [vm.string(text), vm.string(base)];
    let map = call_export(vm, "importMap", &args)?;
    let h = vm.handle(map);
    world(vm).scripts.borrow_mut().imports = Some(h);
    Ok(())
}

/// Adres modułu z nazwy użytej w `import`.
fn resolve(vm: &mut Vm, spec: &str, referrer: &str) -> R<Url> {
    let map = world(vm).scripts.borrow().imports.as_ref().map(|h| h.get(vm));
    if let Some(map) = map {
        let args = [map, vm.string(spec), vm.string(referrer)];
        let v = call_export(vm, "importResolve", &args)?;
        if !v.is_null()
            && let Some(u) = Url::parse(&vm.to_text(v)?)
        {
            return Ok(u);
        }
    }
    let relative = spec.starts_with('/') || spec.starts_with("./") || spec.starts_with("../");
    let url = if relative { Url::parse(referrer).or_else(|| Some(world(vm).host.borrow().base().clone())).and_then(|b| b.join(spec)) } else { Url::parse(spec) };
    match url {
        Some(u) => Ok(u),
        None => Err(vm.type_error(&format!("Failed to resolve module specifier \"{spec}\". Relative references must start with either \"/\", \"./\", or \"../\"."))),
    }
}

/// Zaczyna pobieranie modułu, jeśli jeszcze go nie znamy.
fn load_module(vm: &mut Vm, url: &str, ty: &str, dynamic: bool) -> R<()> {
    let w = world(vm);
    let key = module_key(url, ty);
    if w.scripts.borrow().modules.contains_key(&key) {
        return Ok(());
    }
    if let Some(u) = Url::parse(url) {
        w.scripts.borrow_mut().modules.insert(key, Entry::Loading);
        let credentials = if w.scripts.borrow().trusting.contains(url) { Credentials::Include } else { Credentials::Same };
        net::module(vm, u, url.to_owned(), ty.to_owned(), credentials, dynamic);
    }
    Ok(())
}

fn module_key(url: &str, ty: &str) -> String {
    if ty.is_empty() { url.to_owned() } else { format!("{ty}:{url}") }
}

/// Przyszła treść modułu.
pub(crate) fn module_arrived(vm: &mut Vm, url: String, ty: String, reply: Result<Response, String>) -> R<()> {
    let key = module_key(&url, &ty);
    let made = match reply {
        Ok(r) if (200..300).contains(&r.status) || r.url.scheme == "data" => {
            let text = net::decode(&r.body, None);
            match &*ty {
                // Such a module gives its content away, and a page from the disk must not read other files.
                "json" | "css" if r.url.scheme == "file" => Err(vm.type_error(&format!("Failed to load module: a page can't read the file {url}"))),
                "json" => {
                    let s = vm.string(text);
                    call_export(vm, "parseJSON", &[s]).map(|v| vm.value_module(&key, v))
                }
                "css" => {
                    let s = vm.string(text);
                    call_export(vm, "sheetModule", &[s]).map(|v| vm.value_module(&key, v))
                }
                // A file has no type. Anything else has to say that it is a script.
                _ if r.url.scheme != "file" && !r.is_script() => {
                    let kind = r.header("content-type").unwrap_or_default();
                    Err(vm.type_error(&format!("Failed to load module script: {url} has the type \"{kind}\" and not that of a script")))
                }
                _ => {
                    let known = tables::known(vm, &text, true);
                    vm.compile_module_known(&text, &r.url.to_string(), known)
                }
            }
        }
        Ok(r) => Err(vm.type_error(&format!("Failed to fetch dynamically imported module: {url} ({})", r.status))),
        Err(_) => Err(vm.type_error(&format!("Failed to fetch dynamically imported module: {url}"))),
    };
    match made {
        Ok(m) => settle_module(vm, &key, m)?,
        Err(t) if t.is_termination() => return Err(t),
        Err(t) => {
            let h = vm.handle(t.value());
            world(vm).scripts.borrow_mut().modules.insert(key, Entry::Failed(h));
        }
    }
    wake(vm)
}

/// Moduł jest skompilowany: zapamiętuje go i zamawia zależności.
fn settle_module(vm: &mut Vm, key: &str, m: ModuleId) -> R<()> {
    let w = world(vm);
    w.scripts.borrow_mut().modules.insert(key.to_owned(), Entry::Ready(m));
    let trusting = w.scripts.borrow().trusting.contains(key);
    for (spec, ty) in vm.module_requests(m) {
        match dep(vm, m, &spec) {
            Ok(u) => {
                if trusting {
                    w.scripts.borrow_mut().trusting.insert(u.clone());
                }
                load_module(vm, &u, &ty, false)?
            }
            Err(t) if t.is_termination() => return Err(t),
            Err(t) => {
                let h = vm.handle(t.value());
                w.scripts.borrow_mut().modules.insert(key.to_owned(), Entry::Failed(h));
                return Ok(());
            }
        }
    }
    Ok(())
}

fn dep(vm: &mut Vm, m: ModuleId, spec: &str) -> R<String> {
    let referrer = vm.module_name(m).to_owned();
    let u = resolve(vm, spec, &referrer)?;
    Ok(Url { fragment: None, ..u }.to_string())
}

fn wait_module(vm: &mut Vm, key: String, who: Waiter) -> R<()> {
    world(vm).scripts.borrow_mut().waiters.push((key, who));
    wake(vm)
}

enum Graph {
    Waiting,
    Ready(ModuleId),
    Failed(Value),
}

/// Sprawdza moduł ze wszystkimi zależnościami i łączy je, gdy są komplet.
fn graph(vm: &mut Vm, key: &str) -> R<Graph> {
    let w = world(vm);
    let mut seen: HashSet<String> = HashSet::from([key.to_owned()]);
    let mut todo = vec![key.to_owned()];
    let mut links: Vec<(ModuleId, Vec<ModuleId>)> = Vec::new();
    let mut waiting = false;
    while let Some(k) = todo.pop() {
        let m = match w.scripts.borrow().modules.get(&k) {
            Some(Entry::Ready(m)) => *m,
            Some(Entry::Failed(h)) => return Ok(Graph::Failed(h.get(vm))),
            _ => {
                waiting = true;
                continue;
            }
        };
        let mut deps = Vec::new();
        for (spec, ty) in vm.module_requests(m) {
            let k = module_key(&dep(vm, m, &spec)?, &ty);
            if let Some(Entry::Ready(d)) = w.scripts.borrow().modules.get(&k) {
                deps.push(*d);
            }
            if seen.insert(k.clone()) {
                todo.push(k);
            }
        }
        links.push((m, deps));
    }
    if waiting {
        return Ok(Graph::Waiting);
    }
    let root = links[0].0;
    links.iter().for_each(|(m, deps)| vm.set_module_deps(*m, deps));
    Ok(Graph::Ready(root))
}

fn finish_import(vm: &mut Vm, promise: &rf_js::Handle, m: Result<ModuleId, Value>) -> R<()> {
    if let Some(i) = world(vm).worker.get() {
        _ = i.broken.set(m.is_err());
    }
    vm.finish_import(promise, m)
}

/// Uruchamia tych, którzy czekali na moduły, gdy te są już gotowe.
fn wake(vm: &mut Vm) -> R<()> {
    let w = world(vm);
    let list = take(&mut w.scripts.borrow_mut().waiters);
    for (key, who) in list {
        let g = graph(vm, &key)?;
        match (g, who) {
            (Graph::Waiting, who) => w.scripts.borrow_mut().waiters.push((key, who)),
            (Graph::Ready(m), Waiter::Script(id)) => done(&w, id, Source::Module(m)),
            (Graph::Ready(m), Waiter::Import(p)) => finish_import(vm, &p, Ok(m))?,
            (Graph::Failed(e), Waiter::Script(id)) => {
                events::report(vm, Throw::new(e))?;
                done(&w, id, Source::Failed);
            }
            (Graph::Failed(e), Waiter::Import(p)) => finish_import(vm, &p, Err(e))?,
        }
    }
    Ok(())
}

fn import(vm: &mut Vm, req: rf_js::ImportRequest) -> R<()> {
    let u = resolve(vm, &req.specifier, &req.referrer)?;
    let url = Url { fragment: None, ..u }.to_string();
    load_module(vm, &url, &req.kind, true)?;
    wait_module(vm, module_key(&url, &req.kind), Waiter::Import(req.promise))
}

/// Zdarzenie `load` albo `error` elementu, którego zasób przyszedł.
pub(crate) fn resource(vm: &mut Vm, n: NodeId, ok: bool) -> R<()> {
    crate::frames::loaded(vm, n, |vm| {
        let el = wrap(vm, n);
        events::fire_simple(vm, el, if ok { "load" } else { "error" }, false).map(drop)
    })
}
