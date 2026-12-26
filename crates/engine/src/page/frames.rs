//! Ramki: strony osadzone w innych przez `<iframe>`, `<object>` i `<embed>`.
//!
//! Drzewo ramek należy do strony głównej ([`Nest`]). Każda ramka ([`Nook`]) trwa dłużej niż strony, które się w niej
//! zmieniają, a każda strona ma swoją komórkę ([`Stage`]), bo skrypty jednej strony sięgają do dokumentu i układu innej.
//!
//! Gdy działa ramka, jej strona i wszystkie nad nią leżą w swoich komórkach. Stronę główną, którą trzyma przeglądarka,
//! odkłada tam na ten czas [`Page::lend`], a stronę ramki wyjmuje do pracy [`Nook::with`].

use super::{
    Page, Read, escape,
    live::{Live, SLICE, Stage, console},
};
use crate::{
    download,
    input::{Act, Key, Mods},
    loader::{Done, Event, Job, Loader},
};
use rf_css::style::Cursor;
use rf_dom::{Document, NodeId};
use rf_layout::Kind;
use rf_net::{Refer, Request, Response, Url, same_site, site};
use rf_render::{Inner, Rect, Seen, View, wide};
use rf_script::{Agent, Frame, Note, Order, Shared, enter_frame, find_frame, frame_gone, is_host, named_window};
use rf_text::Fonts;
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// Najwięcej ramek w karcie, tyle co w Chrome.
const MOST: usize = 1000;
/// How deep frames may lie in one another. Many places go through them one inside another, and the stack ends.
const DEEPEST: usize = 64;
/// Tak daleko pod oknem zaczyna się wczytywać ramka z `loading=lazy`.
const AHEAD: f32 = 1250.0;

/// Numery stron i ramek. Karty numerują swoje nawigacje od zera, więc się nie spotkają.
pub(crate) fn number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1 << 32);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Uprawnienia, które odbiera `sandbox`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Rules {
    pub scripts: bool,
    /// Czy strona zachowuje swoje pochodzenie.
    origin: bool,
    pub forms: bool,
    popups: bool,
    top: bool,
    /// Whether the page around has said itself that the frame may lead the whole tab, also when the reader hasn't touched it.
    leads: bool,
    pub downloads: bool,
}

const FREE: Rules = Rules { scripts: true, origin: true, forms: true, popups: true, top: true, leads: false, downloads: true };

impl Rules {
    /// Uprawnienia ramki w stronie o uprawnieniach `self`.
    fn within(self, sandbox: Option<&str>) -> Rules {
        let Some(s) = sandbox else { return self };
        let has = |name: &str| s.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case(name));
        Rules {
            scripts: self.scripts && has("allow-scripts"),
            origin: self.origin && has("allow-same-origin"),
            forms: self.forms && has("allow-forms"),
            popups: self.popups && has("allow-popups"),
            top: self.top && (has("allow-top-navigation") || has("allow-top-navigation-by-user-activation")),
            leads: self.top && has("allow-top-navigation"),
            downloads: self.downloads && has("allow-downloads"),
        }
    }
}

/// Whether a list of origins from `allow` or `Permissions-Policy` names `who`.
/// `own` is the origin of the page which wrote the list, `src` the address of the frame.
fn listed(list: &str, own: &str, src: Option<&str>, who: &str) -> bool {
    let list = list.trim();
    if list.is_empty() {
        return src == Some(who);
    }
    list.split_ascii_whitespace().map(|t| t.trim_matches(['(', ')', '"', '\''])).any(|t| match t {
        "*" => true,
        "self" => who == own,
        "src" => src == Some(who),
        _ => Url::parse(t).is_some_and(|u| u.is_http() && u.origin() == who),
    })
}

/// The list which the attribute `allow` gives to a feature.
fn allowed_by<'a>(allow: &'a str, feature: &str) -> Option<&'a str> {
    allow.split(';').map(str::trim).map(|d| d.split_once(|c: char| c.is_ascii_whitespace()).unwrap_or((d, ""))).find(|d| d.0.eq_ignore_ascii_case(feature)).map(|d| d.1)
}

/// The list which the header `Permissions-Policy` gives to a feature.
pub(super) fn policy_of(header: &str, feature: &str) -> Option<String> {
    header.split(',').filter_map(|d| d.split_once('=')).find(|d| d.0.trim() == feature).map(|d| d.1.split(';').next().unwrap_or_default().trim().to_owned())
}

/// Tells which origins may write to the clipboard in a frame.
type Copiers = Rc<dyn Fn(&str) -> bool>;

/// Co strona w ramce ma ze swojego miejsca.
pub(super) struct Frames {
    me: Weak<Nook>,
    /// Komórka tej strony.
    cell: Weak<RefCell<Stage>>,
    /// Całe drzewo. Ma je tylko strona główna.
    root: Option<(Rc<Nook>, Rc<Nest>)>,
    /// Pochodzenie, adres dla ciasteczek i adres bazowy strony, która nie przyszła z sieci.
    origin: Option<Rc<str>>,
    site: Option<Url>,
    base: Option<Url>,
    pub rules: Rules,
    /// Strony, w których leży ta, od najwyższej.
    within: Arc<[Url]>,
    /// Ramka, w której wciśnięto przycisk, i ta pod myszą.
    grab: Option<Rc<Nook>>,
    over: Option<Rc<Nook>>,
}

impl Frames {
    /// What painting the frames takes.
    fn still(&self) -> Frames {
        Frames { me: self.me.clone(), cell: Weak::new(), root: self.root.clone(), origin: self.origin.clone(), site: None, base: None, rules: self.rules, within: Arc::default(), grab: None, over: None }
    }
}

/// Skąd bierze się treść ramki.
#[derive(Clone)]
enum Source {
    Blank,
    /// Gotowa treść i adres strony z niej.
    Text(Rc<str>, Box<Url>),
    Net(Box<Request>),
}

/// To, co pusta strona dziedziczy po tej, która ją założyła.
#[derive(Clone)]
struct Heir {
    origin: Rc<str>,
    site: Url,
    base: Url,
    from: Url,
    refer: Refer,
}

impl Heir {
    fn of(page: &Shared) -> Heir {
        let p = page.borrow();
        Heir { origin: p.origin(), site: p.site(), base: p.base().clone(), from: p.url().clone(), refer: p.refer() }
    }
}

/// Rozpoczęte przejście.
struct Wait {
    source: Source,
    heir: Heir,
    /// Czy przejście zastępuje bieżący wpis historii.
    replace: bool,
}

/// Gdzie ramka leży względem okna.
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
enum Zone {
    /// Bez pudełka albo tak daleko, że nie warto trzymać jej układu.
    Far,
    Near,
    Seen,
}

pub(crate) struct Nook {
    id: u64,
    me: Weak<Nook>,
    nest: Weak<Nest>,
    /// Ramka strony nadrzędnej i element w niej.
    up: Option<(Weak<Nook>, NodeId)>,
    /// The name of that element, as `Sec-Fetch-Dest` has it.
    dest: Cell<&'static str>,
    /// Strony, w których leży ramka, od najwyższej. Zależą od nich ciasteczka. Zapisane od razu, bo strony nadrzędnej
    /// często nie można odczytać, gdy właśnie działa.
    within: Arc<[Url]>,
    page: RefCell<Rc<RefCell<Stage>>>,
    kids: RefCell<Vec<(NodeId, Rc<Nook>)>>,
    name: RefCell<String>,
    size: Cell<(f32, f32)>,
    zone: Cell<Zone>,
    /// Czy strona ma układ, który można uwolnić.
    awake: Cell<bool>,
    closed: Cell<bool>,
    /// Czy element dostał już `load` za bieżącą stronę.
    told: Cell<bool>,
    lazy: Cell<bool>,
    /// Czy `load` strony nadrzędnej nie czeka na tę ramkę.
    aside: Cell<bool>,
    /// `scrolling=no`: strony w ramce nie da się przewinąć.
    fixed: Cell<bool>,
    /// Czy ramka pokazuje jeszcze pustą stronę, z którą powstała.
    first: Cell<bool>,
    /// Numer strony, która jest w ramce, i tej, na którą czekamy.
    shows: Cell<u64>,
    turn: Cell<u64>,
    wait: RefCell<Option<Wait>>,
    /// How many times `document.open()` has started its page anew.
    stays: Cell<u32>,
    /// Skąd przyszła bieżąca strona. Potrzebne do cofania.
    last: RefCell<(Source, Heir)>,
    /// Uprawnienia dla następnej strony i te, które ma bieżąca.
    rules: Cell<Rules>,
    own: Cell<Rules>,
    copiers: RefCell<Copiers>,
    refresh: RefCell<Option<(Instant, Url)>>,
    /// The page, the state of its scripts and its size after a turn that left nothing to do. Any change of the page clears it.
    rest: Cell<Option<(u64, u32, (f32, f32))>>,
}

/// Wpis historii karty dodany bez zmiany strony głównej.
enum Past {
    /// Strona główna: `pushState` albo przejście do fragmentu.
    Own,
    Inside(Weak<Nook>),
    Frame(Weak<Nook>, (Source, Heir), (Source, Heir)),
}

/// Drzewo ramek karty.
pub(super) struct Nest {
    pub loader: Loader,
    pub(super) agent: OnceCell<Rc<Agent>>,
    /// Ramki od najstarszej, więc strona nadrzędna jest zawsze przed swoimi ramkami.
    nooks: RefCell<Vec<Weak<Nook>>>,
    acts: RefCell<Vec<Act>>,
    past: RefCell<(Vec<Past>, usize)>,
    /// Od której ramki zacząć następną pracę, gdy poprzednim razem zabrakło czasu.
    next: Cell<usize>,
    /// Numer karty i długość jej historii.
    pub tab: Cell<(u64, u32)>,
    /// Czy któraś ramka właśnie oddała układ.
    rested: Cell<bool>,
}

impl Drop for Nest {
    fn drop(&mut self) {
        self.list().iter().for_each(|n| n.cancel(&self.loader));
    }
}

impl Drop for Nook {
    fn drop(&mut self) {
        frame_gone(self.id);
    }
}

impl Nest {
    pub fn agent(&self) -> &Rc<Agent> {
        self.agent.get_or_init(|| Agent::new(console()))
    }

    pub fn heap(&self) -> usize {
        self.agent.get().map_or(0, |a| a.heap_bytes())
    }

    fn list(&self) -> Vec<Rc<Nook>> {
        self.nooks.borrow().iter().filter_map(Weak::upgrade).filter(|n| !n.closed.get()).collect()
    }

    fn find(&self, id: u64) -> Option<Rc<Nook>> {
        self.nooks.borrow().iter().filter_map(Weak::upgrade).find(|n| n.id == id)
    }

    /// Dopisuje wpis historii karty.
    fn record(&self, p: Past, main: &Url) {
        self.trail(p);
        self.acts.borrow_mut().push(Act::State { url: main.clone(), replace: false });
    }

    fn trail(&self, p: Past) {
        let (list, at) = &mut *self.past.borrow_mut();
        list.truncate(*at);
        list.push(p);
        *at += 1;
    }

    /// Oddaje stronę ramki `key` do malowania. `owner` to pochodzenie dokumentu, w którym leży.
    fn paint(&self, key: u64, decode: u64, scale: f32, owner: &str, f: &mut dyn FnMut(Inner)) {
        let Some(nook) = self.find(key) else { return };
        let page = nook.page.borrow().clone();
        let p = &page.borrow().0;
        let Some((tree, list)) = &p.view else { return };
        let Some(fonts) = p.fonts.as_deref() else { return };
        let caret = if p.focused && p.blink { p.caret(fonts) } else { None };
        let origin = p.origin();
        let inner = |key: u64, f: &mut dyn FnMut(Inner)| self.paint(key, decode, scale, &origin, f);
        f(Inner { foreign: *origin != *owner, list, tree, fonts, view: View { scroll: p.scroll, scale, marks: &p.marks, caret, decode: if p.waiting == 0 { decode } else { 0 }, bars: p.bars(), inner: Some(&inner) } });
    }
}

impl Frame for Nook {
    fn id(&self) -> u64 {
        self.id
    }
    fn page(&self) -> Shared {
        self.page.borrow().clone()
    }
    fn parent(&self) -> Option<Rc<dyn Frame>> {
        Some(self.above()?)
    }
    fn element(&self) -> Option<NodeId> {
        Some(self.up.as_ref()?.1)
    }
    fn children(&self) -> Vec<Rc<dyn Frame>> {
        self.kids.borrow().iter().map(|k| k.1.clone() as Rc<dyn Frame>).collect()
    }
    fn name(&self) -> String {
        self.name.borrow().clone()
    }
    fn rename(&self, name: &str) {
        *self.name.borrow_mut() = name.to_owned();
    }
    fn go(&self, url: Url, replace: bool, from: &Shared) -> bool {
        let (by, touched) = (from.borrow().frame().map(|f| f.id()), from.borrow().active(true));
        self.travel(url.into(), Heir::of(from), (by, touched), replace)
    }
    fn write(&self, html: String, url: Option<Url>, from: &Shared) {
        let heir = Heir::of(from);
        if self.up.is_some() && !self.closed.get() {
            let url = url.unwrap_or_else(|| self.page().borrow().url().clone());
            self.lazy.set(false);
            self.navigate(Source::Text(html.into(), url.into()), heir, true);
        }
    }
    fn stay(&self) {
        self.stays.set(self.stays.get() + 1);
        if self.up.is_some() && self.wait.take().is_some() && let Some(nest) = self.nest.upgrade() {
            nest.loader.cancel(self.turn.replace(0));
        }
    }
    fn stays(&self) -> u32 {
        self.stays.get()
    }
    fn closed(&self) -> bool {
        self.closed.get()
    }
    fn focus(&self) {
        // Od góry, żeby fokus dostała na końcu ta ramka.
        let Some(up) = self.above() else { return };
        up.focus();
        let page = up.page.borrow().clone();
        if let Ok(mut p) = page.try_borrow_mut() {
            p.0.set_focus(self.element(), false);
        }
    }
}

impl Nook {
    fn new(nest: &Weak<Nest>, up: Option<(Weak<Nook>, NodeId)>, within: Arc<[Url]>, shows: u64, page: Rc<RefCell<Stage>>, rules: Rules, heir: Heir) -> Rc<Nook> {
        Rc::new_cyclic(|me| Nook {
            id: number(),
            me: me.clone(),
            nest: nest.clone(),
            up,
            dest: Cell::new("document"),
            within,
            page: RefCell::new(page),
            kids: RefCell::default(),
            name: RefCell::default(),
            size: Cell::new((300.0, 150.0)),
            zone: Cell::new(Zone::Far),
            awake: Cell::new(false),
            closed: Cell::new(false),
            told: Cell::new(false),
            rest: Cell::new(None),
            lazy: Cell::new(false),
            aside: Cell::new(false),
            fixed: Cell::new(false),
            first: Cell::new(true),
            shows: Cell::new(shows),
            turn: Cell::new(0),
            wait: RefCell::default(),
            stays: Cell::new(0),
            last: RefCell::new((Source::Blank, heir)),
            rules: Cell::new(rules),
            own: Cell::new(rules),
            copiers: RefCell::new(Rc::new(|_| true)),
            refresh: RefCell::default(),
        })
    }

    /// Komórka strony, w której leży ramka.
    pub(super) fn outside(&self) -> Option<Rc<RefCell<Stage>>> {
        Some(self.above()?.page.borrow().clone())
    }

    /// Czy klawiatura należy do tej ramki albo do ramki w niej.
    fn focused(&self) -> bool {
        self.above().zip(self.up.as_ref()).is_none_or(|(up, (_, n))| up.focused() && up.peek(|p| p.state.focus == Some(*n)))
    }

    fn above(&self) -> Option<Rc<Nook>> {
        self.up.as_ref()?.0.upgrade()
    }

    fn kid(&self, n: NodeId) -> Option<Rc<Nook>> {
        self.kids.borrow().iter().find(|k| k.0 == n).map(|k| k.1.clone())
    }

    /// Czyta stronę, która leży na swoim miejscu.
    pub(crate) fn peek<T>(&self, f: impl FnOnce(&Page) -> T) -> T {
        let page = self.page.borrow().clone();
        let p = page.borrow();
        f(&p.0)
    }

    /// Zmienia stronę na jej miejscu. Skrypty w tym czasie nie działają, więc nic innego po nią nie sięgnie.
    fn poke<T>(&self, f: impl FnOnce(&mut Page) -> T) -> T {
        self.rest.set(None);
        let page = self.page.borrow().clone();
        let mut p = page.borrow_mut();
        f(&mut p.0)
    }

    /// Wyjmuje stronę na czas `f`. `None`, gdy ktoś już ją wyjął.
    fn with<T>(&self, f: impl FnOnce(&mut Page) -> T) -> Option<T> {
        self.rest.set(None);
        let cell = self.page.borrow().clone();
        let mut page = {
            let mut c = cell.try_borrow_mut().ok()?;
            if c.0.hollow() {
                return None;
            }
            std::mem::replace(&mut c.0, Page::empty())
        };
        let out = f(&mut page);
        cell.borrow_mut().0 = page;
        Some(out)
    }

    fn drawn(&self) -> bool {
        let (w, h) = self.size.get();
        w > 0.0 && h > 0.0
    }

    /// Porzuca wszystko, na co ramka czeka.
    fn cancel(&self, loader: &Loader) {
        for id in [self.turn.replace(0), self.shows.get()] {
            loader.cancel(id);
        }
    }

    /// Strony nie ma już na ekranie, razem ze wszystkim, co w niej leży.
    fn retire(&self) {
        std::mem::take(&mut *self.kids.borrow_mut()).into_iter().for_each(|k| k.1.close());
        let page = self.page.borrow().clone();
        if let Ok(mut p) = page.try_borrow_mut() {
            if let Some(r) = p.0.runtime() {
                r.leave();
            }
            p.0.sleep();
        }
    }

    fn close(&self) {
        self.closed.set(true);
        frame_gone(self.id);
        self.wait.take();
        self.retire();
        if let Some(nest) = self.nest.upgrade() {
            self.cancel(&nest.loader);
            nest.agent.get().iter().for_each(|a| a.removed(self.id));
            nest.nooks.borrow_mut().retain(|n| n.upgrade().is_some_and(|n| !n.closed.get()));
        }
    }

    /// Whether a page of the frame `by` may lead this frame to another address. `touched`: the reader has clicked or typed there.
    fn yields(&self, (by, touched): (Option<u64>, bool), nest: &Nest, heir: &Heir) -> bool {
        let Some(by) = by.filter(|&b| b != self.id) else { return true };
        let own = nest.find(by).map_or(FREE, |n| n.own.get());
        let above = |n: &Nook| std::iter::successors(n.above(), |n| n.above());
        if above(self).any(|n| n.id == by) {
            return true;
        }
        if self.up.is_none() {
            // An advertisement that nobody has clicked must not carry the reader away.
            return own.top && (touched || own.leads || same_site(&sender(&heir.origin, &heir.site), &nest.home()));
        }
        // Obca ramka obok to nie nasza sprawa. Wspólne pochodzenie z nią albo z czymś nad nią wystarcza.
        own == FREE && self.me.upgrade().into_iter().chain(above(self)).any(|n| n.page.borrow().try_borrow().is_ok_and(|p| p.0.origin() == heir.origin))
    }

    /// Przejście, o które poprosiła strona z ramki `by`. Zwraca, czy jej wolno.
    fn travel(&self, request: Request, heir: Heir, by: (Option<u64>, bool), replace: bool) -> bool {
        let Some(nest) = self.nest.upgrade().filter(|_| !self.closed.get()) else { return true };
        if !self.yields(by, &nest, &heir) {
            return false;
        }
        if self.up.is_none() {
            let request = Request { from: Some(heir.from), refer: heir.refer.or(request.refer), ..request };
            nest.acts.borrow_mut().push(Act::Go { request, tab: false, replace });
            return true;
        }
        let source = match request.url.scheme.as_str() {
            "about" => Source::Blank,
            "http" | "https" | "data" => Source::Net(request.into()),
            // Plik z dysku otworzy tylko strona z dysku.
            "file" if heir.site.scheme == "file" => Source::Net(request.into()),
            _ => return true,
        };
        self.lazy.set(false);
        self.navigate(source, heir, replace);
        true
    }

    fn navigate(&self, mut source: Source, heir: Heir, replace: bool) {
        let Some(nest) = self.nest.upgrade() else { return };
        if let Source::Net(r) = &mut source {
            let bare = |u: &Url| Url { fragment: None, ..u.clone() };
            let page = self.page.borrow().clone();
            if r.method == "GET" && r.url.fragment.is_some() && self.wait.borrow().is_none()
                && let Ok(mut p) = page.try_borrow_mut()
                && bare(&p.0.url) == bare(&r.url)
            {
                p.0.url = r.url.clone();
                p.0.fresh();
                p.0.to_fragment();
                if !replace {
                    nest.record(Past::Inside(self.me.clone()), &nest.home());
                }
                return;
            }
            // Strona może osadzić samą siebie raz, ale nie w nieskończoność.
            let same = std::iter::successors(self.above(), |n| n.above()).filter(|n| n.page.borrow().try_borrow().is_ok_and(|p| bare(&p.0.url) == bare(&r.url))).count();
            if same > 1 {
                source = Source::Blank;
            }
        }
        nest.loader.cancel(self.turn.replace(0));
        self.told.set(false);
        *self.wait.borrow_mut() = Some(Wait { source, heir, replace: replace || self.first.get() });
        if !self.lazy.get() {
            self.begin(&nest);
        }
    }

    /// Zamawia dokument z sieci. Treść wpisaną w stronę wstawi najbliższa praca.
    fn begin(&self, nest: &Nest) {
        self.lazy.set(false);
        let wait = self.wait.borrow();
        let Some(Wait { source: Source::Net(r), heir, .. }) = &*wait else { return };
        self.turn.set(number());
        let within = &self.within;
        nest.loader.push(self.turn.get(), &heir.from, within, heir.refer, Job::Document { request: Request { dest: self.dest.get(), from: Some(sender(&heir.origin, &heir.site)), within: within.clone(), refer: heir.refer.or(r.refer), ..(**r).clone() }, saves: self.rules.get().downloads, alone: !self.rules.get().origin });
    }

    /// Przyszedł dokument, na który ramka czekała.
    fn arrived(self: &Rc<Self>, r: Result<Response, String>, paper: Option<super::paper::Opened>) {
        let Some(wait) = self.wait.take() else { return };
        self.turn.set(0);
        let Source::Net(asked) = &wait.source else { return };
        let element = self.up.as_ref().and_then(|(up, n)| Some((up.upgrade()?, *n)));
        // Zły adres w `<object>` pokazuje treść zastępczą.
        let object = element.as_ref().filter(|(up, n)| up.peek(|p| !p.doc.is_html(*n, "iframe") && !p.doc.is_html(*n, "frame")));
        if let Some((up, n)) = object
            && !r.as_ref().is_ok_and(|r| r.status < 400 && page_like(r.header("content-type").unwrap_or_default()))
        {
            let n = *n;
            up.kids.borrow_mut().retain(|k| k.0 != n);
            self.close();
            return up.poke(|p| {
                p.stale.push(n);
                p.note(Note::Resource { node: n, ok: false });
            });
        }
        // Serwer nie ma nic do pokazania, więc zostaje to, co jest.
        if r.as_ref().is_ok_and(|r| matches!(r.status, 204 | 205) || r.header("content-disposition").is_some_and(|d| d.trim_start().to_ascii_lowercase().starts_with("attachment"))) {
            return self.told.set(true);
        }
        let (r, paper) = match r {
            Ok(r) if !self.embeds(&r) => (Err(format!("{} doesn't allow this page to be embedded.", r.url.host)), None),
            r => (r, paper),
        };
        let read = Read::from(r, paper.as_ref(), &asked.url);
        self.install(read, wait);
        if paper.is_some()
            && let Some(nest) = self.nest.upgrade()
        {
            self.with(|p| p.bring_paper(paper, &nest.loader));
        }
    }

    /// Czy serwer pozwala pokazać stronę w tej ramce: `frame-ancestors`, a bez niego `X-Frame-Options`.
    fn embeds(&self, r: &Response) -> bool {
        let above: Vec<Url> = std::iter::successors(self.above(), |n| n.above()).map(|n| n.peek(|p| sender(&p.origin(), &p.site()))).collect();
        let policies: Vec<&str> = r.headers.iter().filter(|h| h.0.eq_ignore_ascii_case("content-security-policy")).flat_map(|h| h.1.split([';', ','])).map(str::trim).collect();
        let lists: Vec<&str> = policies.iter().filter(|p| p.get(..15).is_some_and(|n| n.eq_ignore_ascii_case("frame-ancestors"))).map(|p| p[15..].trim()).collect();
        if !lists.is_empty() {
            return lists.iter().all(|l| above.iter().all(|u| l.split_ascii_whitespace().any(|s| allows(s, u, &r.url))));
        }
        r.headers.iter().filter(|h| h.0.eq_ignore_ascii_case("x-frame-options")).flat_map(|h| h.1.split(',')).all(|v| match &*v.trim().to_ascii_uppercase() {
            "DENY" => false,
            "SAMEORIGIN" => above.iter().all(|u| u.origin() == r.url.origin()),
            _ => true,
        })
    }

    /// Wstawia do ramki nową stronę.
    fn install(self: &Rc<Self>, read: Read, wait: Wait) {
        let Some(nest) = self.nest.upgrade() else { return };
        let Wait { source, heir, replace } = wait;
        // `javascript:''` daje taką samą pustą stronę, jaka tu jest. Zostaje, razem z oknem, na które ktoś mógł już czekać.
        if matches!(&source, Source::Text(s, _) if s.is_empty()) && self.peek(|p| p.origin() == heir.origin && p.blank()) {
            return self.told.set(false);
        }
        self.retire();
        nest.loader.cancel(self.shows.get());
        let rules = self.rules.get();
        let local = !read.url.is_http() && !matches!(source, Source::Net(_));
        let origin = match () {
            _ if !rules.origin || !read.trusted => Some(opaque()),
            _ if local => Some(heir.origin.clone()),
            _ if read.url.is_http() => None,
            _ => Some(opaque()),
        };
        let up = self.above();
        let fonts = up.as_ref().and_then(|n| n.peek(|p| p.fonts.as_ref().map(|f| Rc::new(f.for_page()))));
        let frames = Frames { me: self.me.clone(), cell: Weak::new(), root: None, origin, site: local.then(|| heir.site.clone()), base: local.then(|| heir.base.clone()), rules, within: self.within.clone(), grab: None, over: None };
        let scripted = read.trusted && rules.scripts && rf_script::preload(&read.html);
        let (copying, alone) = (read.copying, read.alone);
        let mut page = Page::new(read.url, if scripted { Document::default() } else { rf_html::page(&read.html, read.xml) }, number());
        (page.fonts, page.frames, page.copying, page.alone) = (fonts, Some(Box::new(frames)), copying, alone);
        page.refer = if local { heir.refer } else { read.refer };
        let refer = if let Source::Net(r) = &source { heir.refer.or(r.refer) } else { Refer::default() };
        let referrer = refer.text(&heir.from, &page.url).unwrap_or_default();
        self.shows.set(page.id);
        self.own.set(rules);
        self.told.set(false);
        self.awake.set(true);
        self.replace_page(page);
        let made = (source, heir);
        let old = std::mem::replace(&mut *self.last.borrow_mut(), made.clone());
        if !self.first.replace(false) && !replace {
            nest.record(Past::Frame(self.me.clone(), old, made), &nest.home());
        }
        if scripted {
            self.with(|p| p.start(&read.html, read.xml, Live::new(&nest.loader, referrer, read.modified)));
        } else {
            if let Some(a) = nest.agent.get() {
                a.switched(&(self.clone() as Rc<dyn Frame>));
            }
            self.with(|p| p.settle_in(&nest.loader));
        }
        self.peek(|p| enter_frame(self.id, &p.url, &p.origin(), p.runtime().as_ref()));
    }

    fn replace_page(&self, page: Page) {
        let cell = Rc::new(RefCell::new(Stage(page)));
        if let Some(f) = &mut cell.borrow_mut().0.frames {
            f.cell = Rc::downgrade(&cell);
        }
        *self.page.borrow_mut() = cell;
    }

    /// Posuwa stronę ramki naprzód.
    fn work(self: &Rc<Self>, nest: &Nest, fonts: &Fonts, end: Instant) -> Option<Duration> {
        if self.closed.get() {
            return None;
        }
        let near = self.zone.get() > Zone::Far;
        // A turn takes the whole page out and puts it back. A tab full of adverts has dozens of frames, and each timer of any
        // of them would cost a turn of them all.
        if self.rest.get().is_some_and(|r| r == self.state()) && (near || !self.awake.get()) {
            let due = self.due();
            if due != Some(Duration::ZERO) {
                return due;
            }
        }
        if self.lazy.get() && near {
            self.begin(nest);
        }
        let local = self.wait.borrow().as_ref().is_some_and(|w| !matches!(w.source, Source::Net(_)));
        if local && !self.lazy.get() {
            let wait = self.wait.take().unwrap();
            let read = match &wait.source {
                Source::Text(s, url) => Read { url: (**url).clone(), html: s.to_string(), trusted: true, xml: false, modified: None, copying: None, alone: false, refer: Refer::default() },
                _ => Read { url: about("blank"), html: String::new(), trusted: true, xml: false, modified: None, copying: None, alone: false, refer: Refer::default() },
            };
            self.install(read, wait);
        }
        let due = self.refresh.borrow().as_ref().map(|r| r.0);
        if due.is_some_and(|t| t <= Instant::now()) {
            let (_, url) = self.refresh.take().unwrap();
            let heir = self.peek(Page::heir);
            self.navigate(Source::Net(Request::from(url).into()), heir, true);
        }
        // `document.open()` starts the page anew.
        if self.told.get() && self.peek(Page::scripts_loading) {
            self.told.set(false);
        }
        let size = self.size.get();
        let wait = self.with(|p| {
            let mut wait = p.work_here(fonts, end);
            // Obrazy strony poznajemy z układu, więc przed `load` powstaje choć raz, nawet poza oknem.
            if !self.told.get() && p.live.is_none() && p.styled() && p.behind() && self.drawn() {
                p.relayout(size, fonts, Some(&nest.loader));
                // Backgrounds are known only from the paint commands.
                p.complete(fonts, Some(&nest.loader));
                self.awake.set(true);
            }
            if let Some((s, to)) = p.refresh.take() {
                *self.refresh.borrow_mut() = Some((Instant::now() + Duration::from_secs_f32(s.min(86400.0)), to));
                wait = Some(Duration::ZERO);
            }
            for act in p.live.as_mut().map(|l| std::mem::take(&mut l.acts)).unwrap_or_default() {
                match act {
                    Act::Reload(activated) => self.reload(p, activated),
                    Act::State { replace: true, .. } => {}
                    Act::State { .. } => nest.record(Past::Inside(self.me.clone()), &nest.home()),
                    // Okienko dostaje strona z fokusem, więc inna nie może go otworzyć.
                    Act::Pick(_) if !self.focused() => {}
                    act => self.pass_up(nest, act),
                }
            }
            wait
        });
        if !self.told.get() && !self.peek(Page::loading) && self.wait.borrow().is_none() {
            self.told.set(true);
            self.peek(Page::lighten);
            if let Some((up, n)) = &self.up
                && let Some(up) = up.upgrade()
            {
                up.poke(|p| p.note(Note::Resource { node: *n, ok: true }));
            }
        }
        // Strona daleko od okna ma już za sobą `load`, więc jej układ do niczego się teraz nie przyda.
        if self.told.get() && !near && self.awake.get() && wait.flatten().is_none_or(|w| w > SLICE) {
            self.awake.set(false);
            nest.rested.set(true);
            self.with(Page::sleep);
        }
        let idle = |p: &Page| p.media.is_none() && p.live.as_ref().is_none_or(|l| l.acts.is_empty());
        if self.told.get() && !self.lazy.get() && self.wait.borrow().is_none() && self.refresh.borrow().is_none() && self.peek(idle) {
            self.rest.set(Some(self.state()));
        }
        [wait.flatten(), due.map(|t| t.saturating_duration_since(Instant::now()))].into_iter().flatten().min()
    }

    /// Hands an act of this page over to the tab. An element that fills the screen needs all the frames around it to do the same.
    fn pass_up(&self, nest: &Nest, act: Act) {
        if let Act::Full(on) = act {
            let mut up = self.up.as_ref().and_then(|(up, n)| Some((up.upgrade()?, *n)));
            while let Some((k, n)) = up {
                if on {
                    k.poke(|p| p.set_full(Some(n)));
                }
                up = k.up.as_ref().and_then(|(up, n)| Some((up.upgrade()?, *n)));
            }
        }
        nest.acts.borrow_mut().push(act);
    }

    fn reload(&self, p: &Page, activated: bool) {
        // Now it is the page itself that asks for its address.
        let (source, heir) = match self.last.borrow().clone() {
            (Source::Net(r), _) => (Source::Net(Box::new(Request { url: p.url.clone(), reload: true, activated, ..*r })), p.heir()),
            other => other,
        };
        self.navigate(source, heir, true);
    }

    fn state(&self) -> (u64, u32, (f32, f32)) {
        (self.shows.get(), self.peek(|p| p.runtime().map_or(0, |r| r.version())), self.size.get())
    }

    /// Czy strona ma coś do zrobienia od razu: wiadomość albo zdarzenie od innej strony.
    fn due(&self) -> Option<Duration> {
        let fresh = self.wait.borrow().as_ref().is_some_and(|w| !matches!(w.source, Source::Net(_))) && !self.lazy.get();
        if fresh { Some(Duration::ZERO) } else { self.peek(Page::due) }
    }
}

fn about(what: &str) -> Url {
    Url::parse(&format!("about:{what}")).unwrap()
}

/// Pochodzenie, którego nie ma żadna inna strona.
fn opaque() -> Rc<str> {
    format!("null/{}", number()).into()
}

/// Adres, którym strona podpisuje swoje żądania. Strona bez pochodzenia nie podaje żadnego.
/// In whose name a page asks that has no origin.
pub(crate) fn nobody() -> Url {
    Url { scheme: "null".into(), host: String::new(), port: None, path: String::new(), fragment: None }
}

fn sender(origin: &str, site: &Url) -> Url {
    if origin.starts_with("null") && site.scheme != "file" { nobody() } else { site.clone() }
}

/// Czy treść tego typu pokazujemy jako stronę.
fn page_like(kind: &str) -> bool {
    let kind = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    !kind.starts_with("image/") && (kind.contains("html") || kind.contains("xml") || kind.starts_with("text/") || download::is_pdf(&kind))
}

/// Czy źródło z `frame-ancestors` obejmuje stronę `page`. `own` to adres osadzanej.
fn allows(source: &str, page: &Url, own: &Url) -> bool {
    match &*source.to_ascii_lowercase() {
        "'none'" => false,
        "'self'" => page.origin() == own.origin(),
        "*" => page.is_http(),
        s if s.ends_with(':') => page.scheme == s[..s.len() - 1] || s == "http:" && page.scheme == "https",
        s => {
            let (scheme, rest) = s.split_once("://").map_or((None, s), |(a, b)| (Some(a), b));
            let rest = rest.split('/').next().unwrap_or_default();
            let (host, port) = rest.rsplit_once(':').map_or((rest, None), |(h, p)| (h, Some(p)));
            let host_fits = match host.strip_prefix("*.") {
                Some(end) => page.host.len() > end.len() && page.host.ends_with(end) && page.host.as_bytes()[page.host.len() - end.len() - 1] == b'.',
                None => page.host == host,
            };
            let scheme_fits = scheme.map_or(page.scheme == own.scheme || page.scheme == "https", |s| page.scheme == s || s == "http" && page.scheme == "https");
            let port_fits = match port {
                Some("*") => true,
                Some(p) => p.parse() == Ok(page.port_or_default()),
                None => page.port.is_none(),
            };
            host_fits && scheme_fits && port_fits
        }
    }
}

impl Nest {
    /// Adres strony głównej.
    fn home(&self) -> Url {
        let top = self.list().first().and_then(|n| std::iter::successors(n.above(), |n| n.above()).last());
        top.and_then(|n| n.page.borrow().try_borrow().ok().map(|p| p.0.url.clone())).unwrap_or_else(|| about("blank"))
    }
}

impl Page {
    // --- Miejsce strony w drzewie ---

    fn frames(&self) -> Option<&Frames> {
        self.frames.as_deref()
    }

    /// Ramka strony, o ile strona nadal w niej jest.
    pub(super) fn nook(&self) -> Option<Rc<Nook>> {
        self.frames()?.me.upgrade().filter(|n| !n.closed.get() && n.shows.get() == self.id)
    }

    pub(super) fn nest(&self) -> Option<Rc<Nest>> {
        let f = self.frames()?;
        f.root.as_ref().map(|r| r.1.clone()).or_else(|| f.me.upgrade()?.nest.upgrade())
    }

    /// Ramki, które ta strona pokazuje. Bez nich nic nie kosztuje.
    fn kids(&self) -> Vec<(NodeId, Rc<Nook>)> {
        self.nook().map(|n| n.kids.borrow().clone()).unwrap_or_default()
    }

    /// The frames for a still of this page. `None` when one of them can't be painted now, because its own layout made this one start.
    pub(super) fn still_frames(&self) -> Option<Option<Box<Frames>>> {
        let Some(f) = self.frames() else { return Some(None) };
        let (_, nest) = f.root.as_ref()?;
        nest.list().iter().all(|k| k.page.borrow().try_borrow().is_ok_and(|p| !p.0.hollow())).then(|| Some(Box::new(f.still())))
    }

    /// Whether the point lies in an embedded frame that scrolls on its own there.
    pub fn frame_scrolls(&self, at: (f32, f32)) -> bool {
        let Some((tree, _)) = &self.view else { return false };
        self.hit_ready(at).and_then(|h| Some((h.at, &tree.boxes[h.id], self.kid(tree.boxes[h.id].node?)?))).is_some_and(|(p, b, k)| {
            let at = (p.0 - b.x - b.border.left - b.padding.left, p.1 - b.y - b.border.top - b.padding.top);
            k.peek(|p| p.reader_room().into_iter().any(wide) || !p.is_bare(at))
        })
    }

    fn has_kids(&self) -> bool {
        self.nook().is_some_and(|n| !n.kids.borrow().is_empty())
    }

    pub(super) fn kid(&self, n: NodeId) -> Option<Rc<Nook>> {
        self.nook()?.kid(n)
    }

    /// Czy strona leży w innej.
    pub(super) fn nested(&self) -> bool {
        self.frames().is_some_and(|f| f.root.is_none())
    }

    pub(super) fn cell(&self) -> Option<Rc<RefCell<Stage>>> {
        self.frames()?.cell.upgrade()
    }

    /// Zakłada drzewo ramek, gdy strona główna pierwszy raz go potrzebuje.
    pub(super) fn rooted(&mut self, loader: &Loader) {
        if self.frames.is_some() {
            return;
        }
        let nest = Rc::new(Nest { loader: loader.clone(), agent: OnceCell::new(), nooks: RefCell::default(), acts: RefCell::default(), past: RefCell::default(), next: Cell::new(0), tab: Cell::new((0, 1)), rested: Cell::new(false) });
        let cell = Rc::new(RefCell::new(Stage(Page::empty())));
        let nook = Nook::new(&Rc::downgrade(&nest), None, Arc::default(), self.id, cell.clone(), FREE, self.heir());
        nook.size.set(self.size);
        nook.zone.set(Zone::Seen);
        let origin = (!self.url.is_http()).then(opaque);
        self.frames = Some(Box::new(Frames { me: Rc::downgrade(&nook), cell: Rc::downgrade(&cell), root: Some((nook, nest)), origin, site: None, base: None, rules: FREE, within: Arc::default(), grab: None, over: None }));
    }

    /// Odkłada stronę do jej komórki na czas `f`, bo skrypty i ramki będą po nią sięgać.
    pub fn lend<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let Some(cell) = self.cell() else { return f() };
        std::mem::swap(self, &mut cell.borrow_mut().0);
        let out = f();
        std::mem::swap(self, &mut cell.borrow_mut().0);
        out
    }

    /// Wykonuje `f` na stronie z ramki `k`.
    pub(crate) fn into<T>(&mut self, k: &Rc<Nook>, f: impl FnOnce(&mut Page) -> T) -> Option<T> {
        self.lend(|| k.with(f))
    }

    pub(super) fn origin(&self) -> Rc<str> {
        match self.frames().and_then(|f| f.origin.clone()) {
            Some(o) => o,
            None => self.url.origin().into(),
        }
    }

    /// Adres, od którego zależą ciasteczka i dostęp do plików.
    pub(super) fn site(&self) -> Url {
        self.frames().and_then(|f| f.site.clone()).unwrap_or_else(|| self.url.clone())
    }

    /// Adres bazowy strony, która sama go nie ma.
    pub(super) fn fallback(&self) -> &Url {
        self.frames().and_then(|f| f.base.as_ref()).unwrap_or(&self.url)
    }

    pub(crate) fn within(&self) -> Arc<[Url]> {
        self.frames().map(|f| f.within.clone()).unwrap_or_default()
    }

    /// Adres, którym strona podpisuje żądania.
    pub(crate) fn sender(&self) -> Url {
        sender(&self.origin(), &self.site())
    }

    /// Strony od najwyższej do tej włącznie, od których zależą ciasteczka jej ramek.
    fn line(&self) -> Arc<[Url]> {
        self.within().iter().cloned().chain([self.sender()]).collect()
    }

    /// Czy strona leży w obcej witrynie, więc nie ma dostępu do swoich ciasteczek.
    pub(super) fn foreign(&self) -> bool {
        let own = self.sender();
        self.within().iter().any(|u| !same_site(u, &own))
    }

    /// Whether this page and all it lies in came over connections nobody could change. A page without an origin hides its address,
    /// but it could only get into a secure one over a secure connection.
    pub(super) fn secure(&self) -> bool {
        rf_script::trustworthy(&self.site()) && self.within().iter().all(|u| u.scheme == "null" || rf_script::trustworthy(u))
    }

    /// Whether the policies let this page write to the clipboard after the user's action.
    pub(super) fn may_copy(&self) -> bool {
        let own = self.origin();
        self.secure() && self.nook().is_none_or(|n| n.copiers.borrow()(&own)) && self.copying.as_ref().is_none_or(|list| !list.is_empty() && listed(list, &own, None, &own))
    }

    /// Who may write to the clipboard in the frame `n`: pages of the same origin, unless `allow` says otherwise.
    fn copiers(&self, n: NodeId) -> Copiers {
        let (may, own, header) = (self.may_copy(), self.origin(), self.copying.clone());
        let src = self.doc.attr(n, "src").and_then(|s| self.base().join(s)).map(|u| u.origin());
        let allow = self.doc.attr(n, "allow").and_then(|a| allowed_by(a, "clipboard-write")).map(str::to_owned);
        Rc::new(move |who| {
            let given = match &allow {
                Some(list) => listed(list, &own, src.as_deref(), who),
                None => who == &*own,
            };
            may && given && header.as_ref().is_none_or(|h| listed(h, &own, None, who))
        })
    }

    /// Klucz `localStorage`. Strona w obcej witrynie ma osobne miejsce, a bez pochodzenia żadnego.
    pub(super) fn storage(&self) -> Option<String> {
        let origin = self.origin();
        let top = self.within().first().filter(|_| self.foreign()).map(|u| site(u).1.to_owned());
        origin.starts_with("http").then(|| rf_script::place_of(&origin, top.as_deref()))
    }

    fn heir(&self) -> Heir {
        Heir { origin: self.origin(), site: self.site(), base: self.base().clone(), from: self.url.clone(), refer: self.refer }
    }

    pub(crate) fn forms(&self) -> bool {
        self.rules().forms
    }

    pub(super) fn rules(&self) -> Rules {
        self.frames().map_or(FREE, |f| f.rules)
    }

    pub(super) fn resize(&self, viewport: (f32, f32)) {
        self.nook().iter().for_each(|n| n.size.set(viewport));
    }

    /// Rozmiar okna strony: karty albo ramki.
    pub(super) fn port(&self) -> (f32, f32) {
        self.nook().map_or(self.size, |n| n.size.get())
    }

    // --- Osadzanie ---

    /// Arkusze i ramki strony bez skryptów.
    pub(super) fn settle_in(&mut self, loader: &Loader) {
        self.read_head();
        self.collect(Some(loader));
        let hosts: Vec<NodeId> = self.doc.all_descendants(NodeId::ROOT).filter(|&n| is_host(&self.doc, n)).collect();
        if !hosts.is_empty() {
            self.rooted(loader);
            hosts.into_iter().for_each(|n| _ = self.embed(n, None));
        }
        self.films_settle(loader);
    }

    /// Treść ramki w elemencie `n`. `None`, gdy element pokazuje co innego niż stronę.
    fn content_of(&self, n: NodeId) -> Option<Source> {
        let attr = |a: &str| self.doc.attr(n, a);
        let net = |href: &str| match self.base().join(href) {
            Some(u) if u.scheme == "about" => Some(Source::Blank),
            Some(u) if u.scheme != "blob" && self.allowed(&u) => Some(Source::Net(self.follows(n, u).into())),
            _ => None,
        };
        match self.doc.tag(n)? {
            "iframe" if attr("srcdoc").is_some() => Some(Source::Text(attr("srcdoc")?.into(), about("srcdoc").into())),
            "iframe" | "frame" => Some(attr("src").filter(|s| !s.trim().is_empty()).and_then(net).unwrap_or(Source::Blank)),
            tag => {
                let href = attr(if tag == "object" { "data" } else { "src" }).filter(|s| !s.trim().is_empty())?;
                let kind = attr("type").unwrap_or_default().trim().to_ascii_lowercase();
                let path = href.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
                let page = match &*kind {
                    "" if href.starts_with("data:") => href[5..].split([',', ';']).next().is_some_and(page_like),
                    "" => href.starts_with("about:") || [".html", ".htm", ".xhtml", ".xht", ".txt"].iter().any(|e| path.ends_with(e)),
                    k => page_like(k),
                };
                if page { net(href) } else { None }
            }
        }
    }

    /// Czy treść ramki daje skrypt: `javascript:` albo `blob:`.
    fn scripted_source(&self, n: NodeId) -> bool {
        rf_script::own_source(&self.doc, n).is_some()
    }

    fn fixes(&self, n: NodeId) -> bool {
        self.doc.attr(n, "scrolling").is_some_and(|s| ["no", "off", "noscroll"].iter().any(|w| s.eq_ignore_ascii_case(w)))
    }

    /// Czy ramka, w której leży strona, zabrania ją przewijać.
    pub(super) fn fixed(&self) -> bool {
        self.nook().is_some_and(|n| n.fixed.get())
    }

    /// Whether an `iframe` or `img` may wait until the window gets close to it.
    pub(super) fn lazy(&self, n: NodeId, tag: &str) -> bool {
        self.rules().scripts && self.doc.is_html(n, tag) && self.doc.attr(n, "loading").is_some_and(|l| l.eq_ignore_ascii_case("lazy"))
    }

    /// Element trafił do dokumentu albo zmienił się jego atrybut. Zwraca, czy pusta strona jest gotowa od razu.
    pub(super) fn embed(&mut self, n: NodeId, attr: Option<&str>) -> bool {
        let (Some(nook), Some(nest)) = (self.nook(), self.nest()) else { return false };
        let known = nook.kid(n);
        let get = |a: &str| self.doc.attr(n, a).map(str::to_owned);
        if let (Some("name" | "sandbox"), Some(k)) = (attr, &known) {
            k.rename(&get("name").unwrap_or_default());
            k.rules.set(self.rules().within(get("sandbox").as_deref()));
            return false;
        }
        if attr == Some("scrolling") {
            if let Some(k) = known {
                k.fixed.set(self.fixes(n));
                self.stale.push(n);
            }
            return false;
        }
        if attr == Some("loading") {
            if let Some(k) = known.filter(|k| k.lazy.get() && !self.lazy(n, "iframe")) {
                k.aside.set(false);
                k.begin(&nest);
            }
            return false;
        }
        if attr == Some("src") && self.doc.is_html(n, "iframe") && get("srcdoc").is_some() || attr.is_none() && known.is_some() {
            return false;
        }
        // Treść takiego adresu wstawi skrypt, a do tego czasu zostaje poprzednia strona.
        if known.is_some() && self.scripted_source(n) {
            return false;
        }
        let Some(source) = self.content_of(n) else {
            if known.is_some() {
                self.unembed(n);
                self.stale.push(n);
            }
            return false;
        };
        if known.is_none() && nook.within.len() >= DEEPEST {
            return false;
        }
        self.host(&nook, &nest, n, known, source)
    }

    /// `<object>` z czymś, co nie jest obrazem: może to strona.
    pub(super) fn try_page(&mut self, n: NodeId) {
        let href = self.doc.attr(n, if self.doc.is_html(n, "object") { "data" } else { "src" });
        let url = href.and_then(|h| self.resolve(h));
        if let (Some(nook), Some(nest), Some(u)) = (self.nook(), self.nest(), url)
            && nook.kid(n).is_none()
        {
            self.host(&nook, &nest, n, None, Source::Net(Request::from(u).into()));
        }
    }

    fn host(&mut self, nook: &Rc<Nook>, nest: &Rc<Nest>, n: NodeId, known: Option<Rc<Nook>>, source: Source) -> bool {
        let get = |a: &str| self.doc.attr(n, a);
        let heir = self.heir();
        let blank = matches!(source, Source::Blank);
        let copiers = self.copiers(n);
        if let Some(k) = known {
            *k.copiers.borrow_mut() = copiers;
            k.aside.set(!blank && self.lazy(n, "iframe"));
            k.lazy.set(k.aside.get() && k.zone.get() == Zone::Far);
            // Zmiana adresu, zanim strona się wczyta, nie jest krokiem użytkownika.
            k.navigate(source, heir, self.loading());
            return false;
        }
        if nest.list().len() >= MOST {
            return false;
        }
        let rules = self.rules().within(get("sandbox").filter(|_| self.doc.is_html(n, "iframe")));
        let within = self.line();
        let mut page = Page::new(about("blank"), rf_html::parse(""), number());
        let origin = if rules.origin { heir.origin.clone() } else { opaque() };
        page.fonts = self.fonts.as_ref().map(|f| Rc::new(f.for_page()));
        page.frames = Some(Box::new(Frames { me: Weak::new(), cell: Weak::new(), root: None, origin: Some(origin), site: Some(heir.site.clone()), base: Some(heir.base.clone()), rules, within: within.clone(), grab: None, over: None }));
        let k = Nook::new(&Rc::downgrade(nest), Some((Rc::downgrade(nook), n)), within, page.id, Rc::default(), rules, heir.clone());
        k.dest.set(["frame", "object", "embed"].into_iter().find(|t| self.doc.is_html(n, t)).unwrap_or("iframe"));
        page.frames.as_mut().unwrap().me = Rc::downgrade(&k);
        *k.copiers.borrow_mut() = copiers;
        k.replace_page(page);
        k.rename(get("name").unwrap_or_default());
        k.told.set(blank);
        k.aside.set(!blank && self.lazy(n, "iframe"));
        k.lazy.set(k.aside.get());
        k.fixed.set(self.fixes(n));
        nook.kids.borrow_mut().push((n, k.clone()));
        nest.nooks.borrow_mut().push(Rc::downgrade(&k));
        if !blank {
            k.navigate(source, heir, true);
        }
        if self.doc.is_html(n, "object") {
            self.stale.push(n);
        }
        blank
    }

    pub(super) fn unembed(&mut self, n: NodeId) {
        let Some(nook) = self.nook() else { return };
        let found = {
            let mut kids = nook.kids.borrow_mut();
            kids.iter().position(|k| k.0 == n).map(|i| kids.remove(i))
        };
        if let Some((_, k)) = found {
            k.close();
        }
    }

    /// Czy strona w ramce zgłosiła już swój koniec.
    pub(super) fn loaded(&self) -> bool {
        self.nook().is_some_and(|n| n.told.get())
    }

    /// Whether the frames that the `load` of the page waits for are done.
    pub(super) fn kids_done(&self) -> bool {
        // One that `document.open()` has started anew loads again, even before its turn to notice it. One whose script is
        // running right now can't be asked, and isn't done.
        let again = |k: &Nook| k.page.borrow().try_borrow().map_or(true, |p| p.0.scripts_loading());
        self.nook().is_none_or(|n| n.kids.borrow().iter().all(|(_, k)| k.told.get() && !again(k) || k.aside.get()))
    }

    // --- Praca ---

    /// Czy strona czeka na odpowiedź o tym numerze.
    pub fn holds(&self, page: u64) -> bool {
        page == self.id || self.nest().is_some_and(|n| n.list().iter().any(|k| k.turn.get() == page || k.shows.get() == page))
    }

    /// Wynik z tła dla którejś z ramek.
    pub(super) fn pass(&mut self, e: Event, loader: &Loader) -> bool {
        let Some(nest) = self.nest() else { return false };
        let Some(k) = nest.list().into_iter().find(|k| k.turn.get() == e.page || k.shows.get() == e.page) else { return false };
        self.lend(|| match e.done {
            Done::Document(r, paper) if k.turn.get() == e.page => k.arrived(r, paper),
            _ => _ = k.with(|p| p.accept(e, loader)),
        });
        k.zone.get() == Zone::Seen
    }

    /// Posuwa naprzód wszystkie ramki. Zwraca, za ile trzeba wrócić.
    pub(super) fn work_kids(&mut self, fonts: &Fonts) -> Option<Duration> {
        let nest = self.nest()?;
        let list = nest.list();
        if list.is_empty() {
            return None;
        }
        let end = Instant::now() + SLICE;
        let from = nest.next.replace(0) % list.len();
        let mut wait: Option<Duration> = None;
        self.lend(|| {
            for i in 0..list.len() {
                let at = (from + i) % list.len();
                wait = list[at].work(&nest, fonts, end).into_iter().chain(wait).min();
                if Instant::now() >= end && i + 1 < list.len() {
                    nest.next.set(at + 1);
                    wait = Some(Duration::ZERO);
                    break;
                }
            }
        });
        nest.list().iter().filter_map(|k| k.due()).chain(self.due()).chain(wait).min()
    }

    /// Ramki, które widać w oknie, od najstarszej.
    pub(super) fn seen(&self) -> Vec<Rc<Nook>> {
        let Some(nest) = self.nest().filter(|_| !self.nested()) else { return vec![] };
        nest.list().into_iter().filter(|k| k.zone.get() == Zone::Seen).collect()
    }

    pub(crate) fn any_kid(&self, f: impl Fn(&Page) -> bool) -> bool {
        self.seen().iter().any(|k| k.peek(&f))
    }

    /// Czy to pusta strona `about:blank`, której nikt nie ruszył.
    fn blank(&self) -> bool {
        self.url.scheme == "about" && self.doc.descendants(NodeId::ROOT).all(|n| matches!(self.doc.tag(n), Some("html" | "head" | "body")))
    }

    /// Czy któraś widoczna ramka ma nieaktualny układ. Ramka bez rozmiaru go nie potrzebuje.
    pub(super) fn kids_behind(&self) -> bool {
        self.seen().iter().any(|k| k.drawn() && k.peek(Page::behind))
    }

    /// Czy któraś ramka w karcie, także poza oknem, spełnia warunek.
    pub(super) fn any_nook(&self, f: impl Fn(&Page) -> bool) -> bool {
        !self.nested() && self.nest().is_some_and(|n| n.list().iter().any(|k| k.peek(&f)))
    }

    pub(crate) fn each_kid(&mut self, mut f: impl FnMut(&mut Page)) {
        for k in self.seen() {
            self.into(&k, &mut f);
        }
    }

    // --- Układ i obraz ---

    /// Prostokąt treści elementu z ramką we współrzędnych układu i numer jego pudełka.
    pub(super) fn hole(&self, n: NodeId) -> Option<(usize, Rect)> {
        let (tree, _) = self.view.as_ref()?;
        let id = tree.box_of(n).filter(|&i| tree.boxes[i].kind == Kind::Replaced)?;
        let b = &tree.boxes[id];
        let (e, p) = (&b.border, &b.padding);
        Some((id, Rect::new(b.x + e.left + p.left, b.y + e.top + p.top, (b.w - e.h() - p.h()).max(0.0), (b.h - e.v() - p.v()).max(0.0))))
    }

    /// Róg okna ramki w oknie tej strony.
    /// Whether an element here may fill the screen: every frame around has to be allowed to.
    pub(super) fn may_fill(&self) -> bool {
        let Some(nook) = self.nook() else { return true };
        let Some((up, &(_, n))) = nook.outside().zip(nook.up.as_ref()) else { return true };
        up.try_borrow().is_ok_and(|up| {
            let p = &up.0;
            let named = p.doc.attr(n, "allow").is_some_and(|a| a.split(';').any(|p| p.split_whitespace().next() == Some("fullscreen")));
            (named || p.doc.attr(n, "allowfullscreen").is_some() || p.origin() == self.origin()) && p.may_fill()
        })
    }

    pub(super) fn corner(&self, n: NodeId) -> Option<(f32, f32)> {
        let ((id, r), (tree, list)) = (self.hole(n)?, self.view.as_ref()?);
        let t = list.clips[list.clip_of(tree, id) as usize].total;
        Some((r.x0 + t.0 - self.scroll.0, r.y0 + t.1 - self.scroll.1))
    }

    /// Mówi ramkom, jak duże są i czy je widać.
    pub(super) fn place_kids(&mut self) {
        if !self.has_kids() || self.view.is_none() {
            return;
        }
        let own = self.nook().map_or(Zone::Far, |n| n.zone.get());
        let window = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        let around = |x: f32, y: f32| window.grow([y, x, y, x]);
        for (n, k) in self.kids() {
            let place = self.hole(n).and_then(|(id, r)| {
                let (x, y) = self.corner(n)?;
                let shown = self.view.as_ref().is_some_and(|v| v.0.boxes[id].style.visible && !v.0.boxes[id].style.rare.contain.skip);
                Some((Rect::new(x, y, r.w(), r.h()), shown))
            });
            let Some((r, shown)) = place else {
                k.size.set((0.0, 0.0));
                k.zone.set(Zone::Far);
                continue;
            };
            k.size.set((r.w().round(), r.h().round()));
            // Ramka bez rozmiaru też może być na miejscu: strony chowają w takich swoje narzędzia.
            let r = Rect { x1: r.x1.max(r.x0 + 1.0), y1: r.y1.max(r.y0 + 1.0), ..r };
            let zone = match () {
                _ if !r.and(&window).is_empty() => if shown { Zone::Seen } else { Zone::Near },
                _ if !r.and(&around(AHEAD.max(self.size.0), AHEAD.max(self.size.1))).is_empty() => Zone::Near,
                _ => Zone::Far,
            };
            k.zone.set(if own < zone { own } else { zone });
        }
    }

    /// Odświeża ramki w oknie, a tym daleko od niego odbiera układ i obrazy.
    pub(super) fn tend(&mut self, fonts: &Fonts, loader: Option<&Loader>) {
        if !self.has_kids() {
            return;
        }
        self.place_kids();
        let (ratio, focused, blink) = (self.ratio, self.focused, self.blink);
        for (n, k) in self.kids() {
            let size = k.size.get();
            match k.zone.get() {
                Zone::Seen if k.drawn() => {
                    let focus = focused && self.state.focus == Some(n);
                    k.awake.set(true);
                    self.into(&k, |p| {
                        (p.ratio, p.focused, p.blink) = (ratio, focus, blink);
                        if p.styled() {
                            p.update(size, fonts, loader);
                        }
                    });
                }
                Zone::Far if k.told.get() && k.awake.replace(false) => {
                    self.into(&k, Page::sleep);
                }
                _ => {}
            }
        }
    }

    /// Maluje stronę razem z ramkami. Zwraca obrazy, które widać.
    pub(super) fn draw(&self, view: View, fonts: &Fonts, glyphs: &mut rf_render::Glyphs, frame: &mut rf_render::Frame) -> Vec<Seen> {
        let Some((tree, list)) = &self.view else { return vec![] };
        self.painted_now();
        let nest = self.nest().filter(|_| self.has_kids());
        let origin = self.origin();
        let inner = |key: u64, f: &mut dyn FnMut(Inner)| {
            if let Some(n) = &nest {
                n.paint(key, view.decode, view.scale, &origin, f);
            }
        };
        rf_render::render(list, tree, fonts, glyphs, View { inner: nest.is_some().then_some(&inner), ..view }, frame)
    }

    pub(super) fn decode_kids(&self, seen: &[Seen], loader: Option<&Loader>) {
        if self.has_kids() {
            for k in self.seen() {
                k.poke(|p| p.decode(seen, k.id, loader));
            }
        }
    }

    pub(super) fn frame_key(&self, n: NodeId) -> Option<u64> {
        self.kid(n).map(|k| k.id)
    }

    /// Uwalnia układ i obrazy wszystkich ramek.
    /// Czy od ostatniego pytania któraś ramka oddała układ, więc jest co zwrócić systemowi.
    pub fn rested(&self) -> bool {
        self.nest().is_some_and(|n| n.rested.take())
    }

    pub(super) fn sleep_kids(&mut self) {
        if !self.nested() && let Some(nest) = self.nest() {
            nest.list().iter().for_each(|k| k.poke(Page::sleep));
        }
    }

    // --- Wejście ---

    /// Ramka pod punktem okna i ten punkt w jej oknie.
    pub(crate) fn under(&mut self, at: (f32, f32)) -> Option<(NodeId, Rc<Nook>, (f32, f32))> {
        if self.still || !self.has_kids() || self.on_bar(at) {
            return None;
        }
        let hit = self.hit(at)?;
        let n = self.view.as_ref()?.0.boxes[hit.id].node?;
        let (k, (_, r)) = (self.kid(n)?, self.hole(n)?);
        r.holds(hit.at).then(|| (n, k, (hit.at.0 - r.x0, hit.at.1 - r.y0)))
    }

    /// Ramka z fokusem.
    fn focus_kid(&self) -> Option<Rc<Nook>> {
        self.kid(self.state.focus?)
    }

    fn grabbed(&self, at: (f32, f32)) -> Option<(NodeId, Rc<Nook>, (f32, f32))> {
        let k = self.frames()?.grab.clone()?;
        let n = k.element()?;
        let c = self.corner(n)?;
        Some((n, k, (at.0 - c.0, at.1 - c.1)))
    }

    /// Ruch myszy nad ramkami. `None`, gdy mysz jest nad samą stroną.
    pub(crate) fn move_kids(&mut self, at: Option<(f32, f32)>) -> Option<bool> {
        if !self.has_kids() || self.drag.is_some() {
            return None;
        }
        let to = at.and_then(|p| self.grabbed(p).or_else(|| self.under(p)));
        let old = std::mem::replace(&mut self.frames.as_mut()?.over, to.as_ref().map(|t| t.1.clone()));
        let mut changed = false;
        if let Some(k) = old.filter(|o| to.as_ref().is_none_or(|t| !Rc::ptr_eq(&t.1, o)) && !o.closed.get()) {
            changed |= self.into(&k, |p| p.moved(None)).unwrap_or(false);
        }
        let (n, k, p) = to?;
        changed |= self.into(&k, |c| c.moved(Some(p))).unwrap_or(false);
        self.mouse = at;
        self.hover_kid(n);
        Some(changed || self.behind())
    }

    /// Wciśnięcie przycisku nad ramką.
    pub(crate) fn press_kid<T>(&mut self, at: (f32, f32), f: impl FnOnce(&mut Page, (f32, f32)) -> T) -> Option<T> {
        let (n, k, p) = self.under(at)?;
        self.frames.as_mut()?.grab = Some(k.clone());
        self.selection = None;
        self.set_focus(Some(n), false);
        self.remark();
        self.into(&k, |c| f(c, p))
    }

    /// Puszczenie przycisku, który wciśnięto nad ramką.
    pub(crate) fn release_kid(&mut self, at: (f32, f32), mods: Mods, middle: bool) -> Option<Option<Act>> {
        let (_, k, p) = self.grabbed(at)?;
        self.frames.as_mut()?.grab = None;
        self.into(&k, |c| c.release(p, mods, middle).1)
    }

    pub(crate) fn in_grabbed<T>(&mut self, f: impl FnOnce(&mut Page) -> T) -> Option<T> {
        let k = self.frames()?.grab.clone()?;
        self.into(&k, f)
    }

    /// Every visible frame, with a point of the window in its own coordinates.
    pub(crate) fn each_kid_at(&mut self, at: (f32, f32), mut f: impl FnMut(&mut Page, (f32, f32))) {
        for k in self.seen() {
            if let Some(c) = k.element().and_then(|n| self.corner(n)) {
                self.into(&k, |p| f(p, (at.0 - c.0, at.1 - c.1)));
            }
        }
    }

    /// The frame under the pressed button won't hear about its release.
    pub(crate) fn let_go(&mut self) {
        self.frames.iter_mut().for_each(|f| f.grab = None);
    }

    pub(crate) fn release_right_kid(&mut self, at: (f32, f32), mods: Mods) -> bool {
        let Some((_, k, p)) = self.grabbed(at) else { return false };
        self.let_go();
        self.into(&k, |c| c.release_right(p, mods)).is_some()
    }

    /// Kółko nad ramką. `true`, gdy ramka je wykorzystała.
    pub(crate) fn wheel_kid(&mut self, at: (f32, f32), f: impl FnOnce(&mut Page, (f32, f32)) -> bool) -> bool {
        let Some((_, k, p)) = self.under(at) else { return false };
        self.into(&k, |c| f(c, p)).unwrap_or(false)
    }

    /// Klawisz dla ramki z fokusem. `None`, gdy fokus ma sama strona, a `Some(None)`, gdy ramka klawisza nie użyła.
    pub(crate) fn key_kid(&mut self, key: &Key, mods: Mods) -> Option<Option<Act>> {
        let k = self.focus_kid()?;
        self.into(&k, |c| c.key(key, mods))
    }

    pub(crate) fn key_up_kid(&mut self, key: &Key, mods: Mods) -> bool {
        let Some(k) = self.focus_kid() else { return false };
        self.into(&k, |c| c.key_up(key, mods)).is_some()
    }

    /// Strona w ramce nie ma dokąd się przewinąć, więc klawisz należy do tej nad nią.
    pub(crate) fn unused(&self) -> bool {
        self.nested() && self.glide.is_none()
    }

    /// Tabulator wszedł na ramkę: fokus dostaje pierwszy albo ostatni element w niej.
    pub(crate) fn tab_into(&mut self, n: NodeId, back: bool) {
        if let Some(k) = self.kid(n) {
            self.into(&k, |c| {
                c.set_focus(None, false);
                c.tab(back)
            });
        }
    }

    pub(crate) fn can_enter(&self, n: NodeId) -> bool {
        self.kid(n).is_some_and(|k| k.zone.get() > Zone::Far)
    }

    /// Wykonuje `f` na ramce z fokusem.
    pub(crate) fn in_focus<T>(&mut self, f: impl FnOnce(&mut Page) -> T) -> Option<T> {
        let k = self.focus_kid()?;
        self.into(&k, f)
    }

    /// Czyta z ramki z fokusem albo spod myszy.
    pub(crate) fn focus_peek<T>(&self, f: impl FnOnce(&Page) -> T) -> Option<T> {
        Some(self.focus_kid()?.peek(f))
    }
    pub(crate) fn over_peek<T>(&self, f: impl FnOnce(&Page) -> T) -> Option<T> {
        Some(self.frames()?.over.as_ref().filter(|k| !k.closed.get())?.peek(f))
    }

    pub(crate) fn cursor_kid(&mut self) -> Option<Cursor> {
        let k = self.frames()?.over.clone().filter(|k| !k.closed.get())?;
        self.into(&k, Page::cursor)
    }

    /// Numer strony, do której trafia klawiatura: tej albo ramki w niej.
    pub fn keyboard(&self) -> u64 {
        self.focus_peek(Page::keyboard).unwrap_or(self.id)
    }

    /// Miejsce elementu ze strony z fokusem w oknie karty.
    pub fn place_of(&self, n: NodeId) -> Option<Rect> {
        let Some((k, frame)) = self.focus_kid().zip(self.state.focus) else { return self.window_rect(n) };
        let (r, (x, y)) = k.peek(|p| p.place_of(n)).zip(self.corner(frame))?;
        Some(Rect { x0: r.x0 + x, x1: r.x1 + x, y0: r.y0 + y, y1: r.y1 + y })
    }

    /// Wybór z listy, którą otworzyła strona z fokusem.
    pub fn pick(&mut self, select: NodeId, option: NodeId) {
        match self.focus_kid() {
            Some(k) => _ = self.into(&k, |p| p.pick(select, option)),
            None => self.choose(select, option),
        }
    }

    /// Prostokąt elementu z fokusem w oknie karty.
    pub fn focus_rect(&self) -> Option<Rect> {
        self.place_of(self.innermost()?)
    }

    fn innermost(&self) -> Option<NodeId> {
        self.focus_peek(|p| p.innermost()).flatten().or(self.state.focus)
    }

    // --- Nawigacja ---

    /// Pobranie pliku, o które prosi odnośnik z atrybutem `download`. `None` oznacza zwykłe przejście pod adres:
    /// obcy serwer sam decyduje, czy jego odpowiedź to plik.
    pub(crate) fn save(&self, link: NodeId, url: &Url, data: Option<(String, Vec<u8>)>) -> Option<Act> {
        let name = self.doc.attr(link, "download");
        if data.is_none() && (name.is_none() || !(url.scheme == "data" || url.is_http() && url.origin() == *self.origin())) {
            return None;
        }
        if !self.rules().downloads {
            return Some(Act::Done);
        }
        let request = Request { dest: "empty", from: Some(self.sender()), within: self.within(), refer: self.refer.or(self.follows(link, url.clone()).refer), ..url.clone().into() };
        Some(Act::Save { request, name: name.unwrap_or_default().to_owned(), data })
    }

    /// Przejście, które zaczęła ta strona: odnośnik, formularz albo skrypt. Zwraca to, czym ma się zająć karta.
    pub(crate) fn leave_for(&mut self, request: Request, target: Option<&str>, tab: bool, replace: bool) -> Act {
        let request = Request { refer: self.refer.or(request.refer), ..request };
        let base = || self.doc.descendants(NodeId::ROOT).find(|&n| self.doc.is_html(n, "base") && self.doc.attr(n, "target").is_some()).and_then(|n| self.doc.attr(n, "target"));
        let target = target.or_else(|| if self.has_kids() || self.nested() { base() } else { None }).unwrap_or_default();
        let tab = tab || target.eq_ignore_ascii_case("_blank");
        if let Some(id) = self.nest().and_then(|n| named_window(n.tab.get().0, &self.origin(), target)) {
            return Act::Window(id, Order::Go(Request { from: Some(self.sender()), ..request }));
        }
        let Some(nook) = self.nook().filter(|_| self.has_kids() || self.nested()) else { return Act::Go { request, tab, replace } };
        let request = Request { from: Some(self.sender()), ..request };
        let to = if tab { None } else { find_frame(nook.clone(), target) };
        match to {
            // Nieznana nazwa oznacza nową kartę, ale strona główna zawsze otwierała takie u siebie.
            None if tab || self.nested() => if self.rules().popups { Act::Go { request, tab: true, replace: false } } else { Act::Done },
            Some(f) if f.id() != nook.id || self.nested() => {
                let to = nook.nest.upgrade().and_then(|n| n.find(f.id()));
                match to {
                    Some(k) => {
                        // Własna strona jest teraz poza komórką, więc przejście do fragmentu robi tu sama.
                        let bare = |u: &Url| Url { fragment: None, ..u.clone() };
                        if k.id == nook.id && request.method == "GET" && request.url.fragment.is_some() && bare(&request.url) == bare(&self.url) {
                            self.url = request.url;
                            self.to_fragment();
                            if let (false, Some(nest)) = (replace, self.nest()) {
                                nest.record(Past::Inside(nook.me.clone()), &nest.home());
                            }
                        } else {
                            k.travel(request, self.heir(), (Some(nook.id), self.was_touched()), replace);
                        }
                        Act::Done
                    }
                    None if self.rules().top && (self.was_touched() || self.rules().leads || !self.foreign()) => Act::Go { request, tab: false, replace },
                    None => Act::Done,
                }
            }
            _ => Act::Go { request, tab: false, replace },
        }
    }

    /// Whether the reader has clicked or typed here. Without scripts nothing else can lead a page anywhere.
    fn was_touched(&self) -> bool {
        self.live.as_ref().is_none_or(|l| l.acted)
    }

    /// Whether `sandbox` lets the page open windows.
    pub(super) fn may_open(&self) -> bool {
        self.rules().popups
    }

    /// Prośby ramek do karty. Zapamiętuje też, które wpisy historii należą do samej strony.
    pub(super) fn nest_acts(&mut self, own: &[Act]) -> Vec<Act> {
        let Some(nest) = self.nest() else { return vec![] };
        own.iter().filter(|a| matches!(a, Act::State { replace: false, .. })).for_each(|_| nest.trail(Past::Own));
        nest.acts.take()
    }

    /// Karta dopisała wpis dla fragmentu tej strony.
    pub fn jumped(&mut self) {
        self.tell_address();
        if let Some(nest) = self.nest() {
            nest.trail(Past::Own);
        }
    }

    /// Ruch w historii między wpisami tej samej strony głównej.
    pub(super) fn retrace(&mut self, by: i32) -> Option<bool> {
        let nest = self.nest()?;
        if nest.past.borrow().0.iter().all(|p| matches!(p, Past::Own)) {
            return None;
        }
        let (mut own, mut done) = (0, false);
        let mut inside: Vec<(Rc<Nook>, i32)> = Vec::new();
        let mut go: Vec<(Rc<Nook>, (Source, Heir))> = Vec::new();
        {
            let (list, at) = &mut *nest.past.borrow_mut();
            for _ in 0..by.abs() {
                let i = if by < 0 { at.checked_sub(1) } else { Some(*at).filter(|&i| i < list.len()) };
                let Some(i) = i else { break };
                *at = if by < 0 { i } else { i + 1 };
                match &list[i] {
                    Past::Own => own += by.signum(),
                    Past::Inside(k) => inside.extend(k.upgrade().map(|k| (k, by.signum()))),
                    Past::Frame(k, from, to) => {
                        done = true;
                        go.extend(k.upgrade().map(|k| (k, if by < 0 { from.clone() } else { to.clone() })));
                    }
                }
            }
        }
        for (k, (source, heir)) in go {
            k.navigate(source, heir, true);
        }
        for (k, by) in inside {
            done = true;
            self.into(&k, |p| p.script(|r| r.step(by)));
        }
        if own != 0 {
            done |= self.script(|r| r.step(own)).unwrap_or(false);
        }
        Some(done)
    }
}

/// Strona z komunikatem zamiast tej, której nie ma.
pub(super) fn sorry(url: &Url, why: &str) -> String {
    format!(
        "<!doctype html><title>This page can't be opened</title><body style='font:16px/1.5 system-ui;max-width:560px;margin:15vh auto;color:#333'><h1 style='font-size:24px'>This page can't be opened</h1><p>{}<p style='color:#777'>{}",
        escape(&url.to_string()),
        escape(why)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_use_a_feature() {
        let (own, src) = ("https://a.pl", Some("https://b.pl"));
        for (allow, b, c) in [
            ("clipboard-write", true, false),
            ("fullscreen; Clipboard-Write *", true, true),
            ("clipboard-write 'src'", true, false),
            ("clipboard-write 'none'", false, false),
            ("clipboard-write 'self'", false, false),
            ("clipboard-write https://c.pl", false, true),
        ] {
            let list = allowed_by(allow, "clipboard-write").unwrap();
            assert_eq!((listed(list, own, src, "https://b.pl"), listed(list, own, src, "https://c.pl")), (b, c), "{allow}");
        }
        assert_eq!(allowed_by("clipboard-read; fullscreen *", "clipboard-write"), None);
        for (header, a, b) in [("camera=(), clipboard-write=()", false, false), ("clipboard-write=(self)", true, false), ("clipboard-write=*", true, true), ("clipboard-write=(self \"https://b.pl\")", true, true)] {
            let list = policy_of(header, "clipboard-write").unwrap();
            assert_eq!((listed(&list, own, None, own), listed(&list, own, None, "https://b.pl")), (a, b), "{header}");
        }
        assert_eq!(policy_of("camera=()", "clipboard-write"), None);
    }
}
