//! Jedna otwarta strona.

pub(crate) mod controls;
mod drawing;
mod frames;
mod lent;
mod live;
mod media;
mod motion;
pub(crate) mod paper;

pub(crate) use frames::{Nook, nobody, number};
use lent::{Drift, Habits};
pub use lent::Lent;
pub use media::ALL_MAY_START;

use crate::{
    edit::Edit,
    find::Find,
    fonts,
    input::{Drag, Glide},
    loader::{Done, Event, Job, Loader, Raw, decode, embedded},
    marks::Marked,
    text::Pos,
};
use rf_css::{Cascade, Container, Containers, Sheet, State, Style, cascade::Known, style::{Content, Image, Outside}, selector::stir};
use rf_dom::{Document, FastMap, NodeId, Ns};
use rf_layout::{Changes, Frag, Id, Kind, Natural, Old, Tree};
use rf_net::{Credentials, Refer, Request, Response, Url, trace};
use rf_render::{Frame, Glyphs, List, Mark, Motion, Photo, Picture, Rect, Scene, Seen, View, thumb, wide};
use rf_script::{Fit, Note};
use rf_text::{Display, Fonts};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const FRAME: Duration = Duration::from_millis(16);
/// Najdłuższe czekanie na odpowiedź i czas dla skryptów po wczytaniu, gdy strona działa bez okna.
const PATIENCE: Duration = Duration::from_secs(5);
/// What keeps its place in the window through a new layout.
struct Hold {
    node: NodeId,
    /// The place in a text, for a page whose lines break differently afterwards.
    text: Option<Pos>,
    /// Which part of the height of the line or of the element is held.
    part: f32,
    /// The height in the window it ends up at.
    y: f32,
}

/// How close to the window a lazy image starts loading, in pixels. Chrome uses the same distance on a fast connection.
const NEAR: f32 = 1250.0;
/// How many frames of movement at the current speed are added to that: half a second.
const AHEAD: f32 = 30.0;
/// How many elements the first picture of a long page is made of. They fill a few windows of nearly any page.
const START: usize = 4000;
const SETTLE: Duration = Duration::from_secs(3);

/// The first picture of a long page shows only its start.
#[derive(Clone, Copy, PartialEq)]
enum Early {
    No,
    Making,
    /// The rest of the page waits for the next layout.
    Shown,
}

/// Miejsce na arkusz. Kolejność miejsc to kolejność w kaskadzie.
struct Slot {
    id: u32,
    sheet: Option<Rc<Sheet>>,
    /// Whether it comes from another server, which hasn't let scripts read it.
    foreign: bool,
    /// The headers of the blocks around the sheet's text, such as `@media print{`.
    wrap: String,
    /// Whether the page waits for it before it shows anything. A sheet for another medium doesn't hold the page back.
    blocks: bool,
    /// The tree in which the sheet works: the document or a shadow root.
    scope: NodeId,
    /// The sheet's element and a hash of its source. Imported sheets have the same as the sheet which imports them.
    owner: (NodeId, u64),
}

impl Slot {
    /// The text of a sheet inside its blocks.
    fn wrapped(&self, css: String) -> String {
        if self.wrap.is_empty() { css } else { format!("{}{css}{}", self.wrap, "}".repeat(self.wrap.matches('{').count())) }
    }

    /// The sheet's text without the blocks around it.
    fn text(&self) -> Option<&str> {
        let text = self.sheet.as_ref()?.source();
        let closing = self.wrap.matches('{').count();
        Some(text.strip_prefix(&*self.wrap).and_then(|t| t.get(..t.len() - closing)).unwrap_or(text))
    }

    /// Pages use such sheets to load the rest of their styles without waiting: `media="print" onload="this.media='all'"`.
    fn prints(&self) -> bool {
        self.wrap.starts_with(PRINT)
    }
}

const PRINT: &str = "@media print{";

/// Arkusz znaleziony w dokumencie: treść albo adres.
struct Found {
    scope: NodeId,
    wrap: String,
    blocks: bool,
    owner: (NodeId, u64),
    source: Result<String, Url>,
}

fn hash(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

pub struct Page {
    /// What its requests say about where they come from.
    pub refer: Refer,
    id: u64,
    pub url: Url,
    /// Adres z `<base>`, od którego liczą się adresy względne.
    base: Option<Url>,
    pub title: String,
    /// The colour schemes from `<meta name="color-scheme">`.
    scheme: Option<Box<str>>,
    /// Przekierowanie z `<meta http-equiv="refresh">`: po ilu sekundach i dokąd.
    pub refresh: Option<(f32, Url)>,
    pub(crate) doc: Document,
    slots: Vec<Slot>,
    next_slot: u32,
    /// Obrazy po pełnym adresie. Brak wartości oznacza, że jeszcze nie przyszły albo się nie udały.
    images: HashMap<String, Option<Picture>>,
    /// Images with `loading=lazy` that are still far from the window.
    later: HashMap<String, Url>,
    /// Those that are on their way. `load` doesn't wait for them, or a reader who scrolls would put it off again and again.
    late: HashSet<String>,
    /// How wide the place of a picture with `sizes="auto"` was when its file was chosen.
    places: HashMap<NodeId, f32>,
    /// Boxes of those images, until the next layout.
    lazy: Option<Vec<Id>>,
    /// Where the page was when lazy images were last looked for.
    passed: (f32, f32),
    /// Missing pictures that something other than an element's own content asked for, such as a background.
    grounds: HashSet<String>,
    /// Adresy obrazów z obcych serwerów, których pikseli skrypt nie może czytać.
    foreign: HashSet<String>,
    /// Czy od ostatniej klatki przyszedł jakiś obraz.
    arrived: bool,
    /// Obrazy, które dekoduje tło, i czy któreś miejsce w oknie na nie czeka.
    decoding: HashMap<*const Photo, bool>,
    /// Pobrane pliki SVG, które czekają na zamianę w sceny.
    sources: Vec<(String, String)>,
    /// Rysunki z elementów `<svg>` strony i rozmiary, dla których powstały.
    drawings: HashMap<NodeId, (Rc<Scene>, (f32, f32), Rc<Style>)>,
    pointed: Option<drawing::Pointed>,
    /// Drawings that changed when a script wanted only a place. They are drawn when somebody looks, once for all such changes.
    undrawn: HashSet<NodeId>,
    /// Whether the layout is only for an answer to a script.
    asking: bool,
    /// Systemowe fonty razem z fontami tej strony.
    pub(crate) fonts: Option<Rc<Fonts>>,
    waiting: usize,
    pub(crate) view: Option<(Tree, List)>,
    /// Reguły z indeksem. Zostają między przeliczeniami, bo pyta o nie każdy ruch myszy.
    pub(crate) cascade: Option<Cascade>,
    /// Rozmiary kontenerów `@container` z poprzedniego układu. Dzięki nim następny zwykle trafia za pierwszym razem.
    containers: Containers,
    /// Style elementów z poprzedniego przeliczenia. Tylko na stronach ze skryptami, bo inne rzadko się zmieniają.
    known: FastMap<NodeId, Known>,
    /// Czy trzeba przeliczyć układ.
    /// The whole page has to be styled and laid out again.
    dirty: bool,
    /// The whole page has to be laid out again, but the known styles still hold.
    reflow: bool,
    early: Early,
    /// The list of sheets changed, or what is in them.
    resheet: bool,
    /// There may be other fonts in the sheets.
    new_faces: bool,
    /// Czy wystarczy odświeżyć listę malowania.
    pub(crate) repaint: bool,
    /// Czy ruch zmienił samą listę poleceń, bez potrzeby budowania jej od nowa.
    touched: bool,
    /// The elements with a picture from this address and the size the layout assumed for each. Zeros stand for an unknown one.
    assumed: HashMap<String, HashMap<NodeId, (f32, f32)>>,
    /// Elementy, którym zmieniły się reguły, i takie, którym zmieniła się treść.
    font_version: u32,
    pub(crate) restyle: Vec<NodeId>,
    pub(crate) stale: Vec<NodeId>,
    /// Like `restyle` and `stale`, but the styles inside are known, except for those already removed from `known`.
    soft: (Vec<NodeId>, Vec<NodeId>),
    /// Elements whose insides have to be styled again.
    forget: Vec<NodeId>,
    pub(crate) state: State,
    /// Rozmiar okna strony w pikselach CSS.
    pub(crate) size: (f32, f32),
    pub(crate) scroll: (f32, f32),
    /// How much further the reader has scrolled than the running script knows.
    lead: (f32, f32),
    /// Where the running script thinks the window is, while the reader has the page.
    pub(crate) told: Option<(f32, f32)>,
    /// Whether this is only the picture of a page that is being laid out, see `lent.rs`.
    still: bool,
    /// Przewinięcia pudełek na stronie. Przeżywają przeliczenie układu.
    pub(crate) offsets: HashMap<NodeId, (f32, f32)>,
    pub(crate) glide: Option<Glide>,
    pub(crate) habits: Habits,
    pub(crate) mouse: Option<(f32, f32)>,
    pub(crate) drag: Option<Drag>,
    /// Które z kolei było ostatnie wciśnięcie przycisku.
    pub(crate) clicks: u8,
    /// The buttons of the mouse that are down, as events count them.
    pub(crate) buttons: f64,
    /// What the pressed button could carry away, or already does.
    pub(crate) lift: Option<crate::drag::Lift>,
    /// What is held over the page.
    pub(crate) over: Option<crate::drag::Over>,
    /// Tekst pola, w którym się pisze. Należy do elementu z fokusem.
    pub(crate) edit: Option<Edit>,
    /// Początek i koniec zaznaczenia tekstu strony.
    pub(crate) selection: Option<(Pos, Pos)>,
    pub(crate) find: Find,
    pub(crate) marks: Vec<Mark>,
    pub(crate) marked: Marked,
    /// Where the page stood after it last looked for the place from its address, until it has loaded.
    heading: Option<(f32, f32)>,
    /// Co po przeliczeniu układu trzeba mieć w oknie.
    pub(crate) reveal: Option<NodeId>,
    /// What keeps its place in the window when the layout changes.
    top: Option<Hold>,
    /// A zoom that follows fingers: how much bigger the finished layout is painted, and the point of the window that stays in place.
    pub loupe: Option<(f32, (f32, f32))>,
    /// Ruch kursora o tyle wierszy i czy rozciąga zaznaczenie.
    pub(crate) vertical: Option<(isize, bool)>,
    /// Czy strona ma fokus klawiatury i czy kursor jest w widocznej fazie mrugania.
    pub focused: bool,
    pub blink: bool,
    /// Piksele ekranu na piksel CSS.
    pub ratio: f32,
    /// Whether anyone has seen the page yet.
    pub shown: bool,
    /// Whether `autofocus` has nothing more to do.
    settled_focus: bool,
    /// Przejścia i animacje.
    motion: rf_css::motion::Handle,
    clock: motion::Clock,
    /// Films and sounds. A page without them pays nothing.
    media: Option<Box<media::Media>>,
    /// The PDF file which the page shows.
    pub(crate) paper: Option<Box<paper::Paper>>,
    /// Skrypty strony. Strona bez nich nie ma tu nic i nic za nie nie płaci.
    live: Option<Box<live::Live>>,
    /// Files with shapes for `<use>`, without the fragment of the address: `None` until they come, then `Some(None)` when they can't be used.
    sprites: HashMap<String, Option<Option<Rc<rf_svg::Sprite>>>>,
    /// The page's place in the tree of frames. A page without scripts and frames has none.
    frames: Option<Box<frames::Frames>>,
    /// Who may write to the clipboard, from the header of this page.
    copying: Option<String>,
    /// `Cross-Origin-Opener-Policy`: the page has no ties to windows of other origins.
    alone: bool,
}

/// Podane węzły i wszystko, co dziedziczy po nich style: potomkowie, zawartość cieni i treść wstawiona w sloty.
fn within(doc: &Document, mut from: Vec<NodeId>, mut each: impl FnMut(NodeId)) {
    while let Some(n) = from.pop() {
        from.extend(std::iter::once(n).chain(doc.all_descendants(n)).inspect(|&n| each(n)).flat_map(|n| doc.assigned_nodes(n)));
    }
}

/// Dokument z sieci gotowy do pokazania.
struct Read {
    url: Url,
    html: String,
    /// Czy treść pochodzi z serwera, a nie z komunikatu o błędzie.
    trusted: bool,
    /// Czy to XHTML, który czyta się jak XML.
    xml: bool,
    modified: Option<String>,
    /// Who may write to the clipboard, when `Permissions-Policy` says so.
    copying: Option<String>,
    /// `Cross-Origin-Opener-Policy`: the page has no ties to windows of other origins.
    alone: bool,
    refer: Refer,
}

impl Read {
    fn from(r: Result<Response, String>, paper: Option<&paper::Opened>, wanted: &Url) -> Read {
        let modified = r.as_ref().ok().and_then(|r| r.header("last-modified").map(str::to_owned));
        let copying = r.as_ref().ok().and_then(|r| r.header("permissions-policy")).and_then(|h| frames::policy_of(h, "clipboard-write"));
        let alone = r.as_ref().ok().and_then(|r| r.header("cross-origin-opener-policy")).is_some_and(|h| matches!(h.split(';').next().unwrap_or("").trim(), "same-origin" | "same-origin-plus-coep" | "noopener-allow-popups"));
        let refer = r.as_ref().map_or(Refer::default(), |r| crate::loader::policy(&r.headers));
        match r {
            Ok(r) => {
                // Plik z dysku nie ma nagłówków, więc o typie mówi rozszerzenie.
                let xhtml = r.url.scheme == "file" && [".xht", ".xhtml"].iter().any(|e| r.url.path.ends_with(e));
                let kind = r.header("content-type").unwrap_or(if xhtml { "application/xhtml+xml" } else { "text/html" }).to_ascii_lowercase();
                let html = if let Some(p) = paper {
                    paper::html(&r.url, p)
                } else if kind.starts_with("image/") {
                    format!("<!doctype html><title>{0}</title><body style='margin:0;height:100vh;background:#0e0e0e;display:grid'><img src='{0}' style='margin:auto;max-width:100%;max-height:100vh'>", escape(&r.url.to_string()))
                } else if kind.contains("html") || kind.contains("xml") {
                    decode(&r, true)
                } else {
                    format!("<!doctype html><pre style='white-space:pre-wrap'>{}", escape(&decode(&r, false)))
                };
                Read { url: r.url, html, trusted: true, xml: paper.is_none() && kind.contains("xml"), modified, copying, alone, refer }
            }
            Err(e) => Read { url: wanted.clone(), html: frames::sorry(wanted, &e), trusted: false, xml: false, modified, copying, alone, refer },
        }
    }
}

/// Pictures that something new needs: those to order, and those that will take new commands when they come.
#[derive(Default)]
struct Asks {
    wanted: RefCell<Vec<(String, Url)>>,
    grounds: RefCell<HashSet<String>>,
    /// Files with shapes for `<use>`.
    sprites: RefCell<Vec<(String, Url)>>,
}

/// Puts the content of scrolled areas, from the given one on, where the reader left it.
fn restore(tree: &Tree, list: &mut List, from: usize, offsets: &HashMap<NodeId, (f32, f32)>) {
    for i in from..list.clips.len() {
        if let Motion::Scroll(s) = &list.clips[i].motion
            && let Some(&to) = tree.boxes[s.id].node.and_then(|n| offsets.get(&n))
        {
            list.scroll(i, to);
        }
    }
}

/// With so many elements to compute again a layout takes long enough for the reader to notice.
const MANY: usize = 300;

impl Page {
    /// Strona z gotowego HTML, np. interfejs przeglądarki.
    pub fn from_html(url: Url, html: &str) -> Page {
        let mut page = Page::new(url, rf_html::parse(html), 0);
        page.read_head();
        page.collect(None);
        page
    }

    /// Strona z odpowiedzi serwera. Zaczyna pobierać arkusze.
    pub fn from_event(e: Event, wanted: &Url, loader: &Loader) -> Option<Page> {
        let Done::Document(r, paper) = e.done else { return None };
        let Read { url, html, trusted, xml, modified, copying, alone, refer } = Read::from(r, paper.as_ref(), wanted);
        if trusted && paper.is_none() && rf_script::preload(&html) {
            let mut page = Page::new(url, Document::default(), e.page);
            (page.copying, page.alone, page.refer) = (copying, alone, refer);
            page.rooted(loader);
            page.start(&html, xml, live::Live::new(loader, String::new(), modified));
            return Some(page);
        }
        let mut page = Page::new(url, rf_html::page(&html, xml), e.page);
        page.refer = refer;
        page.settle_in(loader);
        page.bring_paper(paper, loader);
        Some(page)
    }

    fn new(url: Url, doc: Document, id: u64) -> Page {
        let heading = url.fragment.as_ref().map(|_| (0.0, 0.0));
        Page { id, url, base: None, title: String::new(), refresh: None, doc, slots: vec![], next_slot: 0, images: HashMap::new(), later: HashMap::new(), late: HashSet::new(), places: HashMap::new(), lazy: None, passed: (0.0, 0.0), grounds: HashSet::new(), foreign: HashSet::new(), arrived: false, decoding: HashMap::new(), sources: vec![], fonts: None, font_version: 0, drawings: HashMap::new(), waiting: 0, view: None, cascade: None, containers: Containers::default(), known: FastMap::default(), dirty: true, reflow: false, early: Early::No, resheet: false, new_faces: false, repaint: false, touched: false, assumed: HashMap::new(), restyle: vec![], stale: vec![], soft: Default::default(), forget: vec![], state: State::default(), size: (0.0, 0.0), scroll: (0.0, 0.0), lead: (0.0, 0.0), told: None, still: false, offsets: HashMap::new(), glide: None, habits: Default::default(), mouse: None, drag: None, clicks: 1, buttons: 0.0, edit: None, selection: None, find: Find::default(), marks: vec![], marked: Marked::default(), heading, reveal: None, top: None, loupe: None, vertical: None, focused: true, blink: true, ratio: 1.0, shown: false, settled_focus: false, motion: Default::default(), clock: Default::default(), sprites: HashMap::new(), media: None, paper: None, live: None, frames: None, copying: None, alone: false, pointed: None, undrawn: HashSet::new(), asking: false, refer: Refer::default(), scheme: None, lift: None, over: None }
    }

    /// Atrapa, która zajmuje miejsce strony, gdy ta jest gdzie indziej.
    fn empty() -> Page {
        Page::new(Url { scheme: "about".into(), host: String::new(), port: None, path: String::new(), fragment: None }, Document::default(), u64::MAX)
    }

    fn hollow(&self) -> bool {
        self.id == u64::MAX
    }

    fn base_of(&self, base: NodeId) -> Option<Url> {
        self.fallback().join(self.doc.attr(base, "href")?).filter(Url::is_http)
    }

    /// Scripts and pictures ask for the base address before the first layout reads the whole head. It stands in `<head>`; in the
    /// rare page that has it elsewhere it waits for `read_head`.
    fn read_base(&mut self) {
        let doc = &self.doc;
        let inside = |n: NodeId, tag: &'static str| doc.children(n).find(move |&c| doc.is_html(c, tag));
        if let Some(b) = inside(NodeId::ROOT, "html").and_then(|h| inside(h, "head")).and_then(|h| inside(h, "base")) {
            self.base = self.base_of(b);
        }
        self.read_policy();
    }

    /// `<meta name=referrer>`. What the server said stays until the page says otherwise.
    fn read_policy(&mut self) {
        let doc = &self.doc;
        let inside = |n: NodeId, tag: &'static str| doc.children(n).filter(move |&c| doc.is_html(c, tag));
        let metas = inside(NodeId::ROOT, "html").flat_map(|h| inside(h, "head")).flat_map(|h| inside(h, "meta"));
        let last = metas.filter(|&m| doc.attr(m, "name").is_some_and(|n| n.trim().eq_ignore_ascii_case("referrer"))).filter_map(|m| Refer::read(doc.attr(m, "content")?)).last();
        self.refer = last.unwrap_or(self.refer);
    }

    /// The request of a link, which may hide more about the page than the page itself does.
    pub(crate) fn follows(&self, link: NodeId, url: Url) -> Request {
        let silent = self.doc.attr(link, "rel").is_some_and(|r| r.split_ascii_whitespace().any(|w| w.eq_ignore_ascii_case("noreferrer")));
        let refer = if silent { Refer::Nothing } else { self.doc.attr(link, "referrerpolicy").and_then(Refer::read).unwrap_or_default() };
        Request { refer, ..url.into() }
    }

    /// Czyta z dokumentu tytuł, adres bazowy i przekierowanie.
    fn read_head(&mut self) {
        let doc = &self.doc;
        let find = |tag: &str| doc.descendants(NodeId::ROOT).find(|&n| doc.is_html(n, tag));
        self.title = find("title").map(|t| doc.text_content(t).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        self.base = find("base").and_then(|b| self.base_of(b));
        self.read_policy();
        let doc = &self.doc;
        self.refresh = doc
            .descendants(NodeId::ROOT)
            .filter(|&n| doc.is_html(n, "meta") && doc.attr(n, "http-equiv").is_some_and(|v| v.trim().eq_ignore_ascii_case("refresh")))
            .find_map(|n| {
                let (delay, target) = refresh(doc.attr(n, "content")?)?;
                // Bez adresu strona odświeża samą siebie. `data:` jest zakazane, bo służy do podszywania się.
                let url = if target.is_empty() { self.url.clone() } else { self.resolve(target).filter(|u| !matches!(&*u.scheme, "data" | "blob"))? };
                Some((delay, url))
            });
        let valid = |s: &str| {
            let words: Vec<_> = s.split_ascii_whitespace().map(str::to_ascii_lowercase).collect();
            // `only` alone says nothing, and `normal` stands alone.
            words.iter().any(|w| w != "only") && (words.len() == 1 || words.iter().all(|w| w != "normal")) && words.iter().all(|w| w.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '-' | '_')))
        };
        let schemes = doc.descendants(NodeId::ROOT).filter(|&n| doc.is_html(n, "meta") && doc.attr(n, "name").is_some_and(|v| v.eq_ignore_ascii_case("color-scheme")));
        let scheme = schemes.filter_map(|n| doc.attr(n, "content")).find(|s| valid(s)).map(Box::from);
        if self.scheme != scheme {
            self.scheme = scheme;
            (self.cascade, self.dirty) = (None, true);
        }
    }

    /// Address of the icon the page asks for, or the one every server may have.
    pub fn icon(&self) -> Option<Url> {
        let doc = &self.doc;
        let is = |n: NodeId, name: &str, word: &str| doc.attr(n, name).is_some_and(|v| v.split_ascii_whitespace().any(|w| w.eq_ignore_ascii_case(word)));
        let links = || doc.descendants(NodeId::ROOT).filter(|&n| doc.is_html(n, "link") && is(n, "rel", "icon"));
        let best = links().find(|&n| is(n, "sizes", "32x32") || is(n, "sizes", "any")).or_else(|| links().next());
        match best.and_then(|n| doc.attr(n, "href")) {
            Some(href) => self.resolve(href).filter(|u| u.is_http() || u.scheme == "data" || u.scheme == self.url.scheme),
            None => self.url.is_http().then(|| self.url.join("/favicon.ico")).flatten(),
        }
    }

    /// The system's colours changed, so every rule that depends on them has to be checked again.
    pub fn recolor(&mut self) {
        (self.cascade, self.dirty) = (None, true);
        self.each_kid(Page::recolor);
    }

    /// Zbiera arkusze z dokumentu. Te, które już są, zostają na swoich miejscach w kaskadzie, a nowe się wczytują.
    fn collect(&mut self, loader: Option<&Loader>) {
        let doc = &self.doc;
        let mut found = Vec::new();
        for n in doc.all_descendants(NodeId::ROOT) {
            let (style, link) = (doc.is_html(n, "style"), doc.is_html(n, "link"));
            if !style && !link {
                continue;
            }
            let media = doc.attr(n, "media").unwrap_or_default().trim();
            let print = media.eq_ignore_ascii_case("print");
            let wrap = if media.is_empty() || media.eq_ignore_ascii_case("all") { String::new() } else if print { PRINT.into() } else { format!("@media {media}{{") };
            let blocks = wrap.is_empty() || !print && rf_css::sheet::media(media, self.port());
            let mut add = |source: Result<String, Url>| {
                let owner = (n, hash(source.as_ref().map_err(Url::to_string)));
                found.push(Found { scope: doc.scope(n), wrap: wrap.clone(), blocks, owner, source });
            };
            // Treść zmieniona przez skrypt ma pierwszeństwo przed tą z dokumentu.
            if let Some(css) = self.live.as_ref().and_then(|l| l.texts.get(&n)) {
                add(Ok(css.clone()));
            } else if style {
                add(Ok(doc.text_content(n)));
            } else if let Some(rel) = doc.attr(n, "rel").map(str::to_ascii_lowercase)
                && rel.split_ascii_whitespace().any(|r| r == "stylesheet")
                && !rel.split_ascii_whitespace().any(|r| r == "alternate")
                && doc.attr(n, "disabled").is_none()
                // Without scripts nobody can put it to another use.
                && (!print || self.live.is_some())
                && let Some(u) = doc.attr(n, "href").and_then(|h| self.resolve(h))
            {
                add(Err(u));
            }
        }
        for (n, css) in self.live.iter().flat_map(|l| &l.adopted).filter(|a| doc.is_connected(a.0)) {
            found.push(Found { scope: *n, wrap: String::new(), blocks: true, owner: (*n, hash(css)), source: Ok(css.clone()) });
        }
        let base = self.base().clone();
        let mut old = std::mem::take(&mut self.slots);
        let before: Vec<u32> = old.iter().filter(|s| s.sheet.is_some()).map(|s| s.id).collect();
        let mut fresh = Vec::new();
        for f in found {
            let (mut keep, rest): (Vec<Slot>, _) = old.into_iter().partition(|s| s.owner == f.owner && s.scope == f.scope);
            old = rest;
            let Some(main) = keep.last() else {
                fresh.push((self.slot(self.slots.len(), f.scope, f.wrap, f.blocks, f.owner), f.source));
                continue;
            };
            if main.wrap != f.wrap {
                // Only the `media` attribute is different, so nothing has to be loaded again.
                let was = main.wrap.clone();
                for s in &mut keep {
                    let text = s.text().map(str::to_owned);
                    s.wrap = format!("{}{}", f.wrap, s.wrap.strip_prefix(&*was).unwrap_or(&s.wrap));
                    s.sheet = text.map(|t| Rc::new(Sheet::parse(s.wrapped(t))));
                }
                self.resheet = true;
            }
            self.slots.extend(keep);
        }
        // A new sheet counts only once it is there.
        if !before.into_iter().eq(self.slots.iter().filter(|s| s.sheet.is_some()).map(|s| s.id)) {
            self.resheet = true;
        }
        for (id, source) in fresh {
            match (source, loader) {
                (Ok(css), _) => self.fill(id, &css, &base, loader),
                (Err(url), Some(l)) => {
                    let owner = self.slots.iter().find(|s| s.id == id).map(|s| s.owner.0);
                    let consent = Credentials::of(owner.and_then(|n| self.doc.attr(n, "crossorigin")));
                    self.request(id, url, consent, l);
                }
                _ => {}
            }
        }
    }

    fn slot(&mut self, at: usize, scope: NodeId, wrap: String, blocks: bool, owner: (NodeId, u64)) -> u32 {
        self.next_slot += 1;
        self.slots.insert(at, Slot { id: self.next_slot, sheet: None, foreign: false, wrap, blocks, scope, owner });
        self.next_slot
    }

    fn request(&mut self, slot: u32, url: Url, consent: (bool, Credentials), loader: &Loader) {
        self.waiting += 1;
        self.push(loader, Job::Sheet { slot, url, consent });
    }

    fn fill(&mut self, slot: u32, css: &str, base: &Url, loader: Option<&Loader>) {
        let Some(at) = self.slots.iter().position(|s| s.id == slot) else { return };
        let start = Instant::now();
        let css = absolute_urls(css, base);
        let slot = &self.slots[at];
        let (id, scope, owner, blocks, prints, outer) = (slot.id, slot.scope, slot.owner, slot.blocks, slot.prints(), slot.wrap.clone());
        // Inside a block `@import` means nothing, so the imports come from the bare text.
        let imports = if !outer.is_empty() && css.contains("@import") { Sheet::parse(css.clone()).imports } else { vec![] };
        let css = slot.wrapped(css);
        // A component repeats its sheet with every use, and pages link to the same file several times. One copy is enough,
        // unless it has layers without a name: every copy makes new ones.
        let same = self.slots.iter().filter_map(|s| s.sheet.as_ref()).find(|s| s.source() == css && !s.layers.iter().any(|l| l.contains('\0'))).cloned();
        let sheet = same.unwrap_or_else(|| Rc::new(Sheet::parse(css)));
        trace(Some(start), || format!("sheet {} B", sheet.source().len()));
        if let Some(l) = loader
            && self.slots.len() < 200
        {
            for (i, (url, wrap)) in sheet.imports.iter().chain(&imports).enumerate() {
                if let Some(u) = base.join(url).filter(|u| self.allowed(u)) {
                    let id = self.slot(at + i, scope, format!("{outer}{wrap}"), blocks, owner);
                    self.request(id, u, Credentials::of(None), l);
                }
            }
        }
        if let Some(s) = self.slots.iter_mut().find(|s| s.id == id) {
            s.sheet = Some(sheet.clone());
        }
        if prints {
            return;
        }
        self.resheet = true;
    }

    /// Puts new, changed and removed sheets into use, all at once.
    pub(super) fn restyle(&mut self) {
        if !std::mem::take(&mut self.resheet) {
            return;
        }
        self.new_faces = true;
        let Some(mut old) = self.cascade.take().filter(|_| !self.dirty && self.view.is_some()) else {
            self.dirty = true;
            return;
        };
        let mut new = self.cascade(self.size);
        old.known = Some(std::mem::take(&mut self.known));
        match new.succeed(old, &self.doc, &self.state) {
            Some(changed) => {
                self.known = new.known.take().unwrap_or_default();
                self.cascade = Some(new);
                changed.into_iter().for_each(|n| self.redo(n));
            }
            None => self.dirty = true,
        }
    }

    /// All the sheets of the page.
    fn cascade(&self, viewport: (f32, f32)) -> Cascade {
        let sheets = |scope: NodeId| self.slots.iter().filter(|s| s.scope == scope).filter_map(|s| s.sheet.clone()).collect();
        let mut c = Cascade::new(sheets(NodeId::ROOT), viewport, self.doc.quirks);
        let shadows: HashSet<NodeId> = self.slots.iter().map(|s| s.scope).filter(|&s| s != NodeId::ROOT).collect();
        shadows.into_iter().for_each(|root| c.add_shadow(root, sheets(root)));
        if let Some(s) = &self.scheme {
            c.page_scheme(s);
        }
        c
    }

    /// Orders something. What is behind a `blob:` address only the script that made it knows.
    fn push(&mut self, loader: &Loader, job: Job) {
        if let Job::Sheet { url, .. } | Job::Image(url, _) | Job::Font(url, _) = &job
            && url.scheme == "blob"
            && let Some(l) = &mut self.live
        {
            let url = url.to_string();
            l.blobs.push(job);
            return self.note(Note::Blob(url));
        }
        loader.push(self.id, &self.sender(), &self.within(), self.refer, job);
    }

    pub(crate) fn base(&self) -> &Url {
        self.base.as_ref().unwrap_or_else(|| self.fallback())
    }

    /// Strona z sieci nie może czytać plików z dysku.
    fn allowed(&self, u: &Url) -> bool {
        u.is_http() || matches!(&*u.scheme, "data" | "blob") || u.scheme == "file" && self.site().scheme == "file"
    }

    fn resolve(&self, href: &str) -> Option<Url> {
        self.base().join(href).filter(|u| self.allowed(u))
    }

    /// Otwiera adres i czeka na całą stronę.
    pub fn load(turn: u64, url: &Url, viewport: (f32, f32), fonts: &Fonts, loader: &Loader) -> Option<Page> {
        loader.open(turn, url.clone().into());
        let next = || loader.events.recv_timeout(Duration::from_secs(5)).ok();
        let mut page = loop {
            let e = next()?;
            if e.page == turn {
                break Page::from_event(e, url, loader)?;
            }
        };
        page.run(viewport, fonts, loader);
        Some(page)
    }

    /// Prowadzi stronę bez okna, aż się wczyta i ucichnie. Na każdą odpowiedź czeka najwyżej 5 s.
    /// Zwraca, czy bez zdarzeń z zewnątrz nic się już na niej nie zmieni.
    pub fn run(&mut self, viewport: (f32, f32), fonts: &Fonts, loader: &Loader) -> bool {
        let mut heard = Instant::now();
        let mut loaded: Option<Instant> = None;
        loop {
            // Układ liczymy dopiero, gdy nic nie czeka w kolejce.
            while let Ok(e) = loader.events.try_recv() {
                self.accept(e, loader);
                heard = Instant::now();
            }
            let mut wait = self.work(viewport, fonts);
            if self.wants_frame() && !self.scripts_loading() {
                // Sama animacja może trwać bez końca, więc nie każe czekać na następną klatkę.
                let asked = self.asks_frame();
                self.frame();
                // A script may have asked for the next one only now.
                if asked || self.asks_frame() {
                    wait = Some(wait.unwrap_or(FRAME).min(FRAME));
                }
            }
            if self.styled() && self.live.as_ref().is_none_or(|_| !self.scripts_loading()) {
                self.update(viewport, fonts, Some(loader));
            }
            if !self.loading() && loaded.is_none() {
                loaded = Some(Instant::now());
            }
            // Zegary i animacje mogą działać bez końca, więc po wczytaniu strona ma na nie tylko chwilę.
            if loaded.is_some() && self.settling(SETTLE) && !self.outdated() {
                self.skip(SETTLE);
                self.update(viewport, fonts, Some(loader));
            }
            let resting = self.settling(SETTLE);
            let quiet = !self.fetching() && !self.fills_in() && !self.films_opening() && !self.paper_awaited() && !resting && wait.is_none_or(|w| w > 6 * FRAME);
            let late = loaded.is_some_and(|t| t.elapsed() > SETTLE);
            if loaded.is_some() && quiet && !self.loading() && !self.behind() && !self.kids_behind() || late || heard.elapsed() > PATIENCE && wait != Some(Duration::ZERO) {
                return quiet && wait.is_none() && self.moves_in().is_none() && !self.has_workers();
            }
            if wait == Some(Duration::ZERO) {
                continue;
            }
            let rest = if resting { FRAME } else { PATIENCE.saturating_sub(heard.elapsed()).max(FRAME) };
            if let Ok(e) = loader.events.recv_timeout(wait.unwrap_or(rest).min(rest)) {
                self.accept(e, loader);
                heard = Instant::now();
            }
        }
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// Prostokąty elementów (lewo, góra, szerokość, wysokość). Element śródliniowy obejmuje wszystkie swoje części.
    pub fn rects(&self) -> HashMap<NodeId, [f32; 4]> {
        let mut out: HashMap<NodeId, [f32; 4]> = HashMap::new();
        let Some((tree, _)) = &self.view else { return out };
        for (id, b) in tree.boxes.iter().enumerate() {
            if let Some(n) = b.node.filter(|_| !matches!(b.kind, Kind::Text(_) | Kind::Inline | Kind::Break)) {
                out.insert(n, [b.x, b.y, b.w, b.h]); // Tabela z podpisem: późniejsze pudełko obejmuje całość.
            }
            for f in b.lines.iter().flat_map(|l| &l.frags) {
                let Frag::Box { owner, x, y, w, h, .. } = f else { continue };
                let Some(n) = tree.boxes[*owner].node else { continue };
                let (x, y, w, h) = tree.turn(id).rect((*x, *y, *w, *h));
                out.entry(n)
                    .and_modify(|r| {
                        let (x1, y1) = ((r[0] + r[2]).max(x + w), (r[1] + r[3]).max(y + h));
                        (r[0], r[1]) = (r[0].min(x), r[1].min(y));
                        (r[2], r[3]) = (x1 - r[0], y1 - r[1]);
                    })
                    .or_insert([x, y, w, h]);
            }
        }
        out
    }

    /// Przyjmuje wynik z tła. Zwraca, czy strona się zmieniła.
    pub fn accept(&mut self, e: Event, loader: &Loader) -> bool {
        if e.page != self.id {
            return self.pass(e, loader);
        }
        if let Done::Fetch { id, reply } = e.done {
            self.deliver(id, reply);
            return self.outdated();
        }
        // The next call of `work` finds the mail.
        if let Done::Mail = e.done {
            return false;
        }
        if let Done::FontsLate = e.done {
            let late = self.fonts.as_ref().is_some_and(|f| f.waiting());
            self.reflow |= late;
            return late;
        }
        if let Done::Media(n) = e.done {
            self.film_news(n);
            return self.outdated();
        }
        if let Done::Paper = e.done {
            return self.paper_news();
        }
        if let Done::Decoded(p) = &e.done {
            // Obraz spoza okna nie zmienia tego, co widać.
            let shown = self.decoding.remove(&Arc::as_ptr(p)) == Some(true);
            self.waiting = self.waiting.saturating_sub(shown as usize);
            return shown;
        }
        self.waiting = self.waiting.saturating_sub(1);
        match e.done {
            Done::Sheet { slot, url, css, ok, foreign } => {
                self.slots.iter_mut().filter(|s| s.id == slot).for_each(|s| s.foreign = foreign);
                self.sheet_arrived(slot, ok);
                self.fill(slot, &css, &url, Some(loader));
            }
            Done::Image { url, image, foreign } => {
                self.late.remove(&url);
                if foreign {
                    self.foreign.insert(url.clone());
                } else {
                    self.foreign.remove(&url);
                }
                let image = match image {
                    Some(Raw::Photo(p)) => Some(Picture::Photo(p)),
                    // The first answer with this address is for the elements of the file, if anything asked for them.
                    image if self.sprites.get(&url).is_some_and(|s| s.is_none()) => {
                        let sprite = image.filter(|_| !foreign).and_then(|i| if let Raw::Svg(s) = i { rf_svg::Sprite::new(&s) } else { None });
                        self.sprites.insert(url, Some(sprite.map(Rc::new)));
                        self.drawings.clear();
                        self.reflow = true;
                        return true;
                    }
                    Some(Raw::Svg(s)) => {
                        self.sources.push((url, s));
                        self.repaint = true;
                        return true;
                    }
                    None => None,
                };
                self.arrived(url, image);
            }
            Done::Font { url, data } => {
                if let Some(f) = &self.fonts {
                    f.loaded(&url, data);
                    self.reflow = true;
                    self.note(rf_script::Note::Fonts);
                }
            }
            Done::Document(..) | Done::Paper | Done::Download(_) | Done::Decoded(_) | Done::FontsLate | Done::Mail | Done::Icon(_) | Done::Fetch { .. } | Done::Media(_) => return false,
        }
        true
    }

    fn arrived(&mut self, url: String, picture: Option<Picture>) {
        if let Some(p) = &picture {
            // Only a picture of other proportions than assumed changes the layout, or one of another width where that is
            // looked at. A background never does.
            let real = p.natural();
            let near = |a: f32, b: Option<f32>| b.is_some_and(|b| (a / b - 1.0).abs() <= 0.02);
            let fits = |n: NodeId, (w, h): (f32, f32)| {
                let wide = || real.w.map(|w| w / self.choice(n).map_or(1.0, |c| c.density));
                near(w / h, real.ratio) && (near(w, wide()) || !self.view.as_ref().is_some_and(|v| v.0.minds_width(n)))
            };
            let wrong: Vec<NodeId> = self.assumed.get(&url).into_iter().flatten().filter(|&(&n, &size)| !fits(n, size)).map(|(&n, _)| n).collect();
            let wrong_size = !wrong.is_empty();
            for n in wrong {
                if n == NodeId::ROOT {
                    self.drawings.clear();
                    self.reflow = true;
                } else {
                    self.refill(n);
                }
            }
            self.arrived = true;
            self.repaint |= wrong_size;
            if (self.grounds.contains(&url) || !self.put_picture(&url, p))
                && let Some((_, list)) = &mut self.view
            {
                list.empty();
            }
        }
        self.image_arrived(&url, picture.as_ref());
        self.images.insert(url, picture);
    }

    /// Puts a picture in the places the finished list keeps for it. Building the whole list again for each of the hundreds
    /// of pictures that come while scrolling is what used to make the page stutter.
    fn put_picture(&mut self, url: &str, picture: &Picture) -> bool {
        let Some((tree, list)) = &mut self.view else { return false };
        let Some(nodes) = self.assumed.get(url) else { return true };
        // A poster lies under the controls of its film, so there is no empty place waiting for it.
        if nodes.keys().any(|&n| media::is_media(&self.doc, n)) {
            return false;
        }
        let ids = tree.boxes.iter().enumerate().filter(|(_, b)| b.kind == Kind::Replaced && b.node.is_some_and(|n| nodes.contains_key(&n)));
        let ids: HashSet<Id> = ids.map(|(id, _)| id).collect();
        list.place(tree, &ids, picture);
        true
    }

    /// Czy są już wszystkie style, więc wolno pokazać stronę bez skoku wyglądu.
    pub fn styled(&self) -> bool {
        self.slots.iter().all(|s| s.sheet.is_some() || !s.blocks)
    }

    pub fn loading(&self) -> bool {
        self.awaits() || self.scripts_loading() || !self.kids_done() || self.films_awaited()
    }

    /// Numer nawigacji, z której powstała strona.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Przestaje czekać na wyniki, które już nie przyjdą. Obrazy powstają odtąd przy rysowaniu.
    pub fn detach(&mut self) {
        self.waiting = 0;
        self.late.clear();
        self.decoding.clear();
    }

    /// Kończy wczytywanie z tym, co już przyszło.
    pub fn stop(&mut self) {
        self.detach();
        // Arkusz, którego nie ma, liczy się jak pusty, więc strona pokaże się bez niego.
        for s in &mut self.slots {
            s.sheet.get_or_insert_with(|| Rc::new(Sheet::parse(String::new())));
        }
        (self.cascade, self.dirty) = (None, true);
    }

    /// After a change of width the page scrolls to what was at the top of the window, unless something else is being held.
    fn keep_place(&mut self) {
        if self.scroll.1 > 0.0 && self.top.is_none() {
            let top = self.boxed_at((self.size.0 / 2.0, 4.0));
            let at = |n: NodeId| self.rect(n).map(|(r, _)| Hold { node: n, text: None, part: (self.scroll.1 - r.y0) / r.h().max(1.0), y: 0.0 });
            self.top = top.and_then(at);
        }
    }

    /// What lies at `at` in the window will lie at the height `y` after the next layout: the same word, or the same part of an element.
    pub fn hold(&mut self, at: (f32, f32), y: f32) {
        let line = at.1 + self.scroll.1;
        let hold = |node, text, (top, tall): (f32, f32)| Hold { node, text, part: (line - top) / tall.max(1.0), y };
        let word = self.pos_at(at).and_then(|p| self.row_of(p).filter(|r| (r.0 - 4.0..r.0 + r.1 + 4.0).contains(&line)).map(|r| hold(p.node, Some(p), r)));
        self.top = word.or_else(|| self.boxed_at(at).and_then(|n| self.rect(n).map(|(r, _)| hold(n, None, (r.y0, r.h())))));
    }

    /// Where the page would be scrolled for the picture under the loupe, and the point of the window the fingers are really over.
    /// The picture stops at the top and the bottom of the page, so nothing has to jump back when the page is laid out again.
    pub fn magnified(&self) -> Option<((f32, f32), (f32, f32))> {
        let (k, p) = self.loupe?;
        let y = self.window_room()[1];
        let low = (self.height() - self.size.1 / k).max(y.0);
        let to = (self.scroll.0 + p.0 - p.0 / k, (self.scroll.1 + p.1 - p.1 / k).clamp(y.0, low));
        Some((to, (to.0 + p.0 / k - self.scroll.0, to.1 + p.1 / k - self.scroll.1)))
    }

    /// Changes the state of the kind `on` of the elements `touched` and remembers only those whose rules changed with it.
    /// Most movements of the mouse leave nothing to do.
    pub(crate) fn change(&mut self, on: u8, touched: &[NodeId], f: impl FnOnce(&mut Self)) {
        let hits = |p: &Page| p.cascade.as_ref().map(|c| c.dynamic_hits(on, &p.doc, touched, &p.state)).unwrap_or_default();
        let before = hits(self);
        f(self);
        if let Some(c) = &mut self.cascade {
            c.touched();
        }
        let after = hits(self);
        if before != after {
            let gone = before.iter().filter(|h| !after.contains(h));
            let new = after.iter().filter(|h| !before.contains(h));
            gone.chain(new).for_each(|h| self.redo(h.2));
        }
    }

    /// The style of `n` may be different now.
    pub(super) fn expire(&mut self, n: NodeId) {
        self.known.get_mut(&n).into_iter().for_each(Known::expire);
    }

    /// The style of `n` alone has to be computed again. What others inherit from it follows by itself.
    fn redo(&mut self, n: NodeId) {
        self.expire(n);
        self.soft.0.push(n);
    }

    /// Czy przed malowaniem trzeba coś przeliczyć, tu albo w widocznej ramce.
    pub fn outdated(&self) -> bool {
        self.behind() || self.clock.adrift || self.painted() || !self.undrawn.is_empty() || self.kids_behind() || self.any_kid(Page::painted)
    }

    /// Czy ta strona, bez swoich ramek, ma nieaktualny układ.
    fn behind(&self) -> bool {
        self.dirty || self.resheet || self.reflow || self.early == Early::Shown || self.repaint || !self.restyle.is_empty() || !self.stale.is_empty() || self.soft != (vec![], vec![]) || self.live.as_ref().is_some_and(|l| l.sheets) || self.motion.borrow().is_touched()
    }

    /// Przelicza stronę i ramki, które widać.
    pub fn update(&mut self, viewport: (f32, f32), fonts: &Fonts, loader: Option<&Loader>) {
        self.resize(viewport);
        self.lay_paper(viewport.0);
        if self.is_long(loader) {
            // The reader sees the start of the page at once, and all of it a moment later.
            self.early = Early::Making;
            self.relayout(viewport, fonts, loader);
            if self.early == Early::Shown && self.height() > 1.5 * viewport.1 {
                return self.complete(fonts, loader);
            }
        }
        self.relayout(viewport, fonts, loader);
        // The place from the address may come with a later part of the page or from a script. Whoever scrolls first gives up on it.
        if self.heading.take() == Some(self.scroll) {
            self.to_fragment();
            // The rules for `:target` may have shown or moved the place.
            if self.behind() {
                self.relayout(viewport, fonts, loader);
                self.to_fragment();
            }
            self.heading = self.scripts_loading().then_some(self.scroll);
        }
        // An animation on a scroll timeline may change the layout, and with it the timeline. The page settles here, so that it
        // can rest afterwards.
        for _ in 0..3 {
            self.follow();
            if !self.behind() {
                break;
            }
            self.relayout(viewport, fonts, loader);
        }
        // Scripts learn about it in a frame.
        self.clock.adrift |= self.motion.borrow_mut().stirred() && self.live.is_some();
        loader.into_iter().for_each(|l| self.approach(l));
        self.complete(fonts, loader);
        self.tend(fonts, loader);
    }

    /// Whether the first picture is worth making from the start of the page alone.
    fn is_long(&self, loader: Option<&Loader>) -> bool {
        let start = self.scroll == (0.0, 0.0) && self.url.fragment.is_none();
        let first = !self.shown && self.view.is_none() && loader.is_some() && !self.nested();
        first && start && self.doc.descendants(NodeId::ROOT).filter(|&n| self.doc.element_name(n).is_some()).nth(3 * START).is_some()
    }

    /// Whether the layout has only the start of the page, for the first picture.
    pub fn is_early(&self) -> bool {
        self.early == Early::Shown
    }

    /// Przelicza to, co się zmieniło, i zamawia obrazy, których strona naprawdę używa.
    fn relayout(&mut self, viewport: (f32, f32), fonts: &Fonts, loader: Option<&Loader>) {
        if viewport != self.size {
            // Zmiana szerokości okna też nie może zgubić miejsca, w którym się czyta.
            if viewport.0 != self.size.0 && self.view.is_some() {
                self.keep_place();
            }
            (self.size, self.cascade, self.dirty) = (viewport, None, true);
        }
        let touched = self.motion.borrow_mut().take_touched();
        touched.into_iter().filter(|&n| n != NodeId::ROOT).for_each(|n| self.redo(n));
        // These may take the finished commands with them, so they go first.
        for (url, source) in std::mem::take(&mut self.sources) {
            let fragment = url.split_once('#').map(|(_, f)| f);
            let picture = rf_svg::image(&source, fragment, fonts, &|u| nested(u, fonts)).map(|s| Picture::Scene(Rc::new(s)));
            self.arrived(url, picture);
        }
        // A long layout lets the reader see only what is ready to be painted, and two layouts of one script leave nothing ready
        // between them. With changed sheets the styles that the commands need are gone after `prepare`.
        let shown = self.live.is_some() && !self.nested();
        let broad = self.dirty || self.resheet || self.reflow || self.live.as_ref().is_some_and(|l| l.sheets);
        if shown && broad {
            self.complete_ready(fonts, loader);
        }
        self.prepare();
        if shown && !broad && self.restyle.iter().flat_map(|&n| self.doc.descendants(n)).nth(MANY).is_some() {
            self.complete_ready(fonts, loader);
        }
        let making = self.early == Early::Making;
        let marks = self.reveal.is_some() || self.marked.chosen.is_some() || self.marked.fresh || self.behind();
        if self.behind() {
            let start = Instant::now();
            let why = [(self.dirty, "all styles"), (self.reflow, "whole layout"), (self.repaint, "list"), (!self.restyle.is_empty(), "styles"), (!self.stale.is_empty() || !self.soft.1.is_empty(), "parts")];
            self.recompute(viewport, fonts, loader);
            trace(Some(start), || {
                let why: Vec<&str> = why.into_iter().filter_map(|(on, name)| on.then_some(name)).collect();
                format!("layout{}, height {}: {}", if self.nested() { " of a frame" } else { "" }, self.height(), why.join(", "))
            });
            rf_script::hurry();
        }
        if making {
            // Nobody but the reader learns about this layout.
            self.settle();
        } else if marks {
            let fonts = &*self.own(fonts);
            self.move_rows(fonts);
            self.autofocus();
            if let Some(n) = self.reveal.take() {
                self.show(n, fonts);
            }
            self.settle();
            self.stale.clear();
            self.remark();
            self.updated();
            self.films_laid();
            self.place_kids();
        }
    }

    /// Whether something that `load` waits for is still on its way.
    pub(crate) fn awaits(&self) -> bool {
        self.waiting > self.late.len()
    }

    /// Whether pictures with `loading=lazy` are on their way, here or in a frame.
    pub fn fills_in(&self) -> bool {
        !self.late.is_empty() || self.any_nook(|p| !p.late.is_empty())
    }

    /// Orders an image that the layout uses.
    fn want(&mut self, key: String, url: Url, loader: &Loader) {
        self.waiting += 1;
        let consent = asked_consent(&self.doc, self.assumed.get(&key));
        self.push(loader, Job::Image(url, consent));
        self.images.insert(key, None);
    }

    /// The file that an element shows as its picture.
    fn choice(&self, n: NodeId) -> Option<rf_css::picture::Choice<'_>> {
        rf_css::picture::choose(&self.doc, n, self.size, 1.0, self.places.get(&n).copied())
    }

    /// The places of these pictures are known now, so the smallest file that fills them will do.
    fn fit_places(&mut self, places: Vec<(NodeId, f32)>) {
        for (n, w) in places {
            let Some(old) = self.image_key(n).map(|u| u.to_string()) else { continue };
            self.places.insert(n, w);
            let Some(url) = self.image_key(n).filter(|u| u.to_string() != old) else { continue };
            let size = self.assumed.get_mut(&old).and_then(|a| a.remove(&n)).unwrap_or_default();
            let key = url.to_string();
            self.assumed.entry(key.clone()).or_default().insert(n, size);
            match self.images.get(&key) {
                Some(Some(p)) => self.arrived(key, Some(p.clone())),
                Some(None) => {}
                None => _ = self.later.insert(key, url),
            }
        }
        let assumed = &self.assumed;
        self.later.retain(|k, _| assumed.get(k).is_none_or(|a| !a.is_empty()));
    }

    /// Orders the images with `loading=lazy` that the window is getting close to.
    fn approach(&mut self, loader: &Loader) {
        self.turn_leaves();
        // The faster the page moves, the further ahead: an image has to arrive before it comes into view, not when it does.
        let from = std::mem::replace(&mut self.passed, self.scroll);
        let step = (self.scroll.0 - from.0).hypot(self.scroll.1 - from.1);
        // A step longer than the window is a jump, and nothing on the way will be seen.
        let near = NEAR + if step < self.size.1 { AHEAD * step } else { 0.0 };
        if self.later.is_empty() {
            return;
        }
        let Some((tree, list)) = &self.view else { return };
        let lazy = self.lazy.get_or_insert_with(|| {
            let nodes: HashSet<NodeId> = self.later.keys().filter_map(|k| self.assumed.get(k)).flat_map(|a| a.keys().copied()).collect();
            let boxes = tree.boxes.iter().enumerate().filter(|(_, b)| !matches!(b.kind, Kind::Text(_)) && b.node.is_some_and(|n| nodes.contains(&n)));
            boxes.map(|(id, _)| id).collect()
        });
        let reached = |&&id: &&Id| {
            let b = &tree.boxes[id];
            // A carousel moves its pictures with a transform.
            let r = list.in_window(tree, id, self.scroll);
            let gap = |from: f32, len: f32, size: f32| (from - size).max(-from - len);
            // An image shown as its description has no place of its own.
            matches!(b.kind, Kind::Inline | Kind::Break) || gap(r.x0, r.w(), self.size.0).max(gap(r.y0, r.h(), self.size.1)) < near
        };
        let close: HashSet<NodeId> = lazy.iter().filter(reached).filter_map(|&id| tree.boxes[id].node).collect();
        if close.is_empty() {
            return;
        }
        let wide = |id: Id| (tree.boxes[id].w - tree.boxes[id].border.h() - tree.boxes[id].padding.h()).max(0.0);
        let places: Vec<(NodeId, f32)> = lazy.iter().filter_map(|&id| Some((tree.boxes[id].node?, wide(id)))).collect();
        let places = places.into_iter().filter(|(n, w)| *w > 0.0 && close.contains(n) && rf_css::picture::auto_sized(&self.doc, *n)).collect();
        self.fit_places(places);
        self.lazy = None;
        let ready: Vec<(String, Url)> = self.later.extract_if(|k, _| self.assumed.get(k).is_some_and(|a| a.keys().any(|n| close.contains(n)))).collect();
        for (key, url) in ready {
            if !self.images.contains_key(&key) {
                self.late.insert(key.clone());
                self.want(key, url, loader);
            }
        }
    }

    fn own(&mut self, fonts: &Fonts) -> Rc<Fonts> {
        self.fonts.get_or_insert_with(|| Rc::new(fonts.for_page())).clone()
    }

    fn recompute(&mut self, viewport: (f32, f32), fonts: &Fonts, loader: Option<&Loader>) {
        self.stale.append(&mut self.soft.1);
        let own = self.own(fonts);
        if std::mem::take(&mut self.new_faces) || self.dirty {
            own.set_faces(fonts::faces(&self.slots.iter().filter_map(|s| s.sheet.clone()).collect::<Vec<_>>(), viewport));
        }
        let asks = Asks::default();
        let assumed = RefCell::new(std::mem::take(&mut self.assumed));
        self.note_styles();
        let measures = self.font_version != own.version();
        let whole = self.view.is_none() || self.dirty || self.reflow || self.early != Early::No;
        let old = self.take_view();
        self.clock.moving.clear();
        self.motion.borrow_mut().begin(self.dirty || measures);
        let mut drawings = std::mem::take(&mut self.drawings);
        let mut undrawn = std::mem::take(&mut self.undrawn);
        let mut known = std::mem::take(&mut self.known);
        if self.dirty || measures {
            drawings.clear();
        }
        let deep = std::mem::take(&mut self.forget);
        if self.dirty || self.cascade.is_none() {
            known.values_mut().for_each(Known::expire);
        } else {
            within(&self.doc, deep.clone(), |n| known.get_mut(&n).into_iter().for_each(Known::expire));
        }
        let mut cascade = self.cascade.take().unwrap_or_else(|| {
            let mut c = self.cascade(viewport);
            c.containers = std::mem::take(&mut self.containers);
            c.motion = Some(self.motion.clone());
            let fonts = own.clone();
            c.measure = Some(Rc::new(move |s| rf_layout::font_units(&fonts, s)));
            c
        });
        cascade.known = self.live.is_some().then_some(known);
        self.font_version = own.version();
        if measures {
            cascade.fonts_changed();
        }
        let doc = &self.doc;
        let bare = loader.is_none();
        let image = |src: &str| self.image(src, fonts, bare, &asks);
        let source = |n: NodeId| self.choice(n);
        let ground = |src: &str| self.ground(src, fonts, bare, &asks);
        let of_node = |n: NodeId| image(source(n)?.url);
        let note = |n: NodeId, size: (f32, f32)| {
            if let Some(u) = source(n).and_then(|s| self.resolve(s.url)) {
                assumed.borrow_mut().entry(u.to_string()).or_default().insert(n, size);
            }
        };
        let natural = |n: NodeId, content: Option<&str>| {
            if let Some(src) = content {
                assumed.borrow_mut().entry(self.resolve(src)?.to_string()).or_default().insert(n, Default::default());
                return image(src).map(|p| p.natural());
            }
            if doc.ns(n) == Some(Ns::Svg) {
                return Some(rf_svg::natural(doc, n));
            }
            if doc.is_html(n, "canvas") {
                let (w, h) = rf_script::canvas_size(doc, n);
                return Some(Natural::fixed(w as f32, h as f32));
            }
            if self.frame_key(n).is_some() {
                return Some(Natural::default());
            }
            note(n, Default::default());
            if let Some(p) = self.film(n, || of_node(n)).map(|p| p.natural()).filter(|p| p.w.is_some()) {
                return Some(p);
            }
            let choice = source(n);
            let sized = choice.as_ref().map_or(n, |c| c.sized);
            let attr = |a: &str| doc.attr(sized, a).and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok()).filter(|v| *v > 0.0);
            // Dopóki obrazu nie ma, wymiary z atrybutów rezerwują miejsce i strona nie skacze.
            if let Some(p) = of_node(n) {
                // Gęstszy plik zajmuje tyle samo miejsca, tylko ma więcej szczegółów.
                let (k, n) = (choice.map_or(1.0, |c| c.density), p.natural());
                return Some(Natural { w: n.w.map(|v| v / k), h: n.h.map(|v| v / k), ..n });
            }
            let size = Some((attr("width")?, attr("height")?));
            size.inspect(|&size| note(n, size)).map(|(w, h)| Natural::fixed(w, h))
        };
        // Obraz użyty w `<svg>` jest częścią sceny, więc po pobraniu trzeba ją złożyć od nowa.
        let inner = |src: &str| self.inner_picture(src, fonts, bare, &asks, &assumed);
        let sprites = |src: &str| self.sprite(src, &asks);
        let outline = |n: Option<NodeId>, s: &Style, b: &rf_layout::Outlined| {
            if let (Some(n), Some(Outside::Image(Image::Url(u)))) = (n, s.rare.shape_outside.as_deref()) {
                natural(n, Some(u));
            }
            rf_render::outline(s, b, &ground)
        };
        let (offsets, window) = (&self.offsets, self.scroll);
        let scrolled = |n: Option<NodeId>| n.map_or(window, |n| offsets.get(&n).copied().unwrap_or_default());
        // Zmiana wewnątrz rysunku dotyczy tylko jego sceny, bo jego części nie mają pudełek.
        let drawn = |n: NodeId| doc.ns(n) == Some(Ns::Svg) && doc.parent(n).is_some_and(|p| doc.ns(p) == Some(Ns::Svg));
        let pick = |l: &[NodeId]| l.iter().copied().filter(|&n| !drawn(n)).collect::<HashSet<_>>();
        let changes = Changes { nodes: pick(&[&self.restyle[..], &self.stale].concat()), deep: pick(&deep), looks: self.stale.is_empty() };
        let (old, mut kept) = old.unzip();
        let still = !whole && !measures && changes.nodes.is_empty() && changes.deep.is_empty();
        let most = if self.early == Early::Making { START } else { usize::MAX };
        let mut drift = None;
        let mut rest = |tree: &mut Tree| self.breathe(tree, &mut kept, &mut drift);
        let mut tree = if still { old } else { rf_layout::layout_start(doc, &mut cascade, &self.state, &own, &natural, &outline, &scrolled, old.map(|tree| Old { tree, changes: Some(&changes).filter(|_| !whole && !measures), void: measures, rest: Some(&mut rest) }), most) };
        kept = kept.filter(|_| !measures);
        // What a new plan may still learn from.
        let mut gone = None;
        // The finished list stays as long as nothing but colours changes in the tree.
        let painted = tree.as_mut().and_then(|t| if still { Some(vec![]) } else { t.painted.take() });
        if let (Some(tree), Some(list)) = (&tree, &mut kept) {
            // Any other picture may have changed without a trace in the style.
            let drawn = |&(i, _): &(Id, _)| tree.boxes[i].kind != Kind::Replaced || tree.boxes[i].node.is_some_and(|n| doc.ns(n) == Some(Ns::Svg));
            if self.repaint || list.linked || !painted.as_ref().is_some_and(|p| p.iter().all(drawn)) {
                // The commands say something else now, but in the same places.
                list.empty();
            }
            if list.is_stale() || !painted.is_some_and(|p| list.recolor(tree, &own, &p)) {
                gone = kept.take().or(gone);
            } else if !tree.anew.is_empty() {
                // The rest of the plan is as it was, but everything has to be painted again.
                match list.mend(tree, &tree.anew) {
                    Some(first) => restore(tree, list, first, offsets),
                    None => gone = kept.take().or(gone),
                }
            }
        }
        // Style zależne od rozmiaru kontenera znamy dopiero po ułożeniu strony. Każdy obrót ustala kolejny poziom zagnieżdżenia.
        for _ in 0..4 {
            let found = tree.as_ref().map(rf_layout::containers).unwrap_or_default();
            let same = |(n, c): (&NodeId, &Container)| cascade.containers.get(n).is_some_and(|o| o.size == c.size);
            let mut turned: Vec<NodeId> = found.iter().filter(|c| !same(*c)).map(|c| *c.0).collect();
            turned.extend(cascade.containers.keys().filter(|n| !found.contains_key(n)));
            cascade.containers = found;
            if turned.is_empty() {
                break;
            }
            gone = kept.take().or(gone);
            cascade.forget();
            within(doc, turned.clone(), |n| {
                cascade.known.iter_mut().filter_map(|k| k.get_mut(&n)).for_each(Known::expire);
                drawings.remove(&n);
            });
            let changes = Changes { deep: turned.into_iter().collect(), ..Changes::default() };
            tree = rf_layout::layout(doc, &mut cascade, &self.state, &own, &natural, &outline, &scrolled, tree.take().map(|tree| Old { tree, changes: Some(&changes), void: false, rest: None }));
        }
        // Wnętrza rysunków nie zapamiętujemy, bo zostają całe sceny.
        let known = cascade.known.take().unwrap_or_default();
        let mut svg = rf_svg::Builder::new(doc, &mut cascade, &self.state, &own, &inner);
        svg.sprites = &sprites;
        if let Some(tree) = &tree {
            // What is inside inherits only through the style of the drawing. A part with other rules is on these lists by itself,
            // unless it moved together with everything around it.
            let touched: HashSet<NodeId> = self.restyle.iter().chain(&self.stale).copied().collect();
            let above: HashSet<NodeId> = touched.iter().chain(&deep).flat_map(|&n| doc.flat_ancestors(n)).collect();
            let deep: HashSet<NodeId> = deep.iter().copied().collect();
            for b in tree.boxes.iter().filter(|b| b.kind == Kind::Replaced) {
                let Some(n) = b.node.filter(|&n| doc.ns(n) == Some(Ns::Svg)) else { continue };
                let size = (b.w - b.border.h() - b.padding.h(), b.h - b.border.v() - b.padding.v());
                let changed = undrawn.contains(&n) || above.contains(&n) || touched.contains(&n) || std::iter::once(n).chain(doc.flat_ancestors(n)).any(|p| deep.contains(&p));
                if changed || drawings.get(&n).is_none_or(|d| d.1 != size || !Rc::ptr_eq(&d.2, &b.style) && d.2 != b.style) {
                    // Where something moves, the old styles are known only now.
                    if self.asking && !self.motion.borrow().watches(|m| self.drawing_of(m) == Some(n)) {
                        undrawn.insert(n);
                        kept = kept.filter(|_| drawings.get(&n).is_some_and(|d| d.1 == size));
                        continue;
                    }
                    undrawn.remove(&n);
                    let new = Rc::new(svg.scene(n, &b.style, size));
                    match (drawings.insert(n, (new.clone(), size, b.style.clone())), &mut kept) {
                        (Some(old), Some(list)) if old.1 == size => list.redraw(&old.0, &new),
                        _ => gone = kept.take().or(gone),
                    }
                }
            }
        }
        // Elements that nobody asked about stayed as they were, or went away with something that changed.
        let above = |n: NodeId| std::iter::once(n).chain(doc.flat_ancestors(n)).any(|p| changes.nodes.contains(&p) || changes.deep.contains(&p));
        let boxed = std::cell::OnceCell::<HashSet<NodeId>>::new();
        self.motion.borrow_mut().finish(|n| whole || !doc.is_connected(n) || above(n) && !boxed.get_or_init(|| tree.iter().flat_map(|t| &t.boxes).filter_map(|b| b.node).collect()).contains(&n));
        let settled = kept.is_some() && tree.as_ref().is_some_and(|t| t.anew.is_empty());
        let view = tree.map(|mut tree| {
            if let Some(list) = kept {
                tree.planned();
                return (tree, list);
            }
            let start = Instant::now();
            let mut list = rf_render::rearrange(&tree, gone);
            trace(Some(start), || format!("geometry of {} boxes, {} looked at", tree.boxes.len(), list.looked));
            tree.planned();
            restore(&tree, &mut list, 0, &self.offsets);
            (tree, list)
        });
        cascade.forget();
        self.containers = cascade.containers.clone();
        (self.view, self.cascade, self.assumed, self.known) = (view, Some(cascade), assumed.into_inner(), known);
        (self.drawings, self.undrawn) = (drawings, undrawn);
        if !settled {
            self.grounds.clear();
        }
        let mut behind = vec![];
        if let Some(Drift { lead, glide, moved, .. }) = drift {
            (self.lead, self.glide) = (lead, glide);
            behind = moved;
        }
        self.lazy = self.lazy.take().filter(|_| settled);
        (self.dirty, self.reflow, self.repaint) = (false, false, false);
        self.early = if self.early == Early::Making { Early::Shown } else { Early::No };
        self.restyle.clear();
        self.stale.clear();
        self.forget.clear();
        // Where the reader has moved the areas inside the page during this layout.
        behind.into_iter().for_each(|(n, to)| _ = self.scroll_target(Some(n), to));
        self.order(asks, loader);
        if let Some(l) = loader {
            self.request_fonts(&own, l);
        }
        if !self.loading() {
            self.lighten();
        }
        self.scroll_to(self.scroll);
        if let Some(h) = self.top.take()
            && let Some((y, tall)) = h.text.and_then(|p| self.row_of(p)).or_else(|| self.rect(h.node).map(|(r, _)| (r.y0, r.h())))
        {
            self.scroll_to((self.scroll.0, y + h.part * tall - h.y));
        }
    }

    /// Makes the paint commands, unless they are there. Every frame and every search under the mouse starts here, while scripts
    /// that only ask for positions never pay for it.
    pub(crate) fn complete(&mut self, fonts: &Fonts, loader: Option<&Loader>) {
        self.draw_late(fonts, loader);
        self.complete_ready(fonts, loader);
    }

    /// The same with the drawings as they were, for a look at the page while it is laid out again.
    fn complete_ready(&mut self, fonts: &Fonts, loader: Option<&Loader>) {
        let window = Rect::new(self.scroll.0, self.scroll.1, self.size.0, self.size.1);
        // While the page is being laid out, its cascade is away and only what is ready can be shown.
        if self.cascade.is_none() || self.view.as_ref().is_none_or(|v| v.1.covers(&window)) {
            return;
        }
        let (Some((tree, mut list)), Some(mut cascade)) = (self.view.take(), self.cascade.take()) else { return };
        let (own, asks, start) = (self.own(fonts), Asks::default(), Instant::now());
        let doc = &self.doc;
        let bare = loader.is_none();
        let ground = |src: &str| self.ground(src, fonts, bare, &asks);
        let replaced = |id: Id| {
            if let Some([Content::Url(u)]) = tree.boxes[id].style.content.as_deref() {
                return ground(u);
            }
            let n = tree.boxes[id].node?;
            let of_node = || self.image(self.choice(n)?.url, fonts, bare, &asks);
            let frame = || self.frame_key(n).map(Picture::Frame);
            self.drawings.get(&n).map(|d| Picture::Scene(d.0.clone())).or_else(frame).or_else(|| self.canvas(n)).or_else(|| self.paper_picture(n)).or_else(|| self.film(n, of_node)).or_else(of_node)
        };
        if list.is_stale() {
            list = rf_render::arrange(&tree);
            restore(&tree, &mut list, 0, &self.offsets);
            list.settle(&window);
        }
        let known = cascade.known.take();
        let sprites = |src: &str| self.sprite(src, &asks);
        let mut svg = rf_svg::Builder::new(doc, &mut cascade, &self.state, &own, &ground);
        svg.sprites = &sprites;
        list.fill(&tree, &window, &own, &ground, &replaced, &mut svg);
        cascade.known = known;
        // Nothing has scrolled since the last time, so whoever needed another layout for it has asked already.
        list.settle(&window);
        trace(Some(start), || format!("commands for {} boxes", tree.boxes.len()));
        (self.view, self.cascade) = (Some((tree, list)), Some(cascade));
        self.order(asks, loader);
        // A clip made of letters is seen here for the first time.
        if let Some(l) = loader {
            self.request_fonts(&own, l);
        }
    }

    /// [`Page::complete`] outside a frame.
    pub(crate) fn completed(&mut self) {
        if let Some(fonts) = self.fonts.clone() {
            let loader = self.nest().map(|n| n.loader.clone());
            self.complete(&fonts, loader.as_ref());
        }
    }

    /// A picture used in an `<svg>`. The scene is made again when it comes, together with a layout, so a mark on the document is enough.
    fn inner_picture(&self, src: &str, fonts: &Fonts, bare: bool, asks: &Asks, assumed: &RefCell<HashMap<String, HashMap<NodeId, (f32, f32)>>>) -> Option<Picture> {
        let u = self.resolve(src)?;
        self.ground(src, fonts, bare, asks).or_else(|| {
            assumed.borrow_mut().entry(u.to_string()).or_default().insert(NodeId::ROOT, Default::default());
            None
        })
    }

    /// A picture of the page. The missing ones are noted down.
    fn image(&self, src: &str, fonts: &Fonts, bare: bool, asks: &Asks) -> Option<Picture> {
        let u = self.resolve(src)?;
        let key = u.to_string();
        match self.images.get(&key) {
            Some(p) => p.clone(),
            // A page of the interface has only the small pictures it carries.
            None if bare => nested(&key, fonts),
            None => {
                asks.wanted.borrow_mut().push((key, u));
                None
            }
        }
    }

    /// Everything but the content of an element may use a picture in ways that only new commands can show.
    fn ground(&self, src: &str, fonts: &Fonts, bare: bool, asks: &Asks) -> Option<Picture> {
        self.image(src, fonts, bare, asks).or_else(|| {
            asks.grounds.borrow_mut().extend(self.resolve(src).map(|u| u.to_string()));
            None
        })
    }

    /// A file with shapes for `<use>`, from the same server only. A missing one is noted down.
    fn sprite(&self, src: &str, asks: &Asks) -> Option<Rc<rf_svg::Sprite>> {
        let u = self.resolve(src).map(|u| Url { fragment: None, ..u }).filter(|u| u.scheme == "file" || u.origin() == *self.origin())?;
        let key = u.to_string();
        match self.sprites.get(&key) {
            Some(s) => s.clone().flatten(),
            None => {
                asks.sprites.borrow_mut().push((key, u));
                None
            }
        }
    }

    /// Orders the pictures that were missing.
    fn order(&mut self, asks: Asks, loader: Option<&Loader>) {
        self.grounds.extend(asks.grounds.into_inner());
        for (key, u) in asks.sprites.into_inner() {
            if let Some(l) = loader
                && !self.sprites.contains_key(&key)
            {
                self.waiting += 1;
                self.push(l, Job::Sprite(u, Credentials::of(None)));
                self.sprites.insert(key, None);
            }
        }
        for (key, u) in asks.wanted.into_inner() {
            if let Some(l) = loader
                && !self.images.contains_key(&key)
            {
                if self.assumed.get(&key).is_some_and(|a| a.keys().all(|&n| self.lazy(n, "img"))) {
                    self.later.insert(key, u);
                } else {
                    self.want(key, u, l);
                }
            }
        }
    }

    /// Zamawia fonty, których zabrakło przy układaniu tekstu.
    fn request_fonts(&mut self, fonts: &Fonts, loader: &Loader) {
        let wanted = fonts.take_wanted();
        if !wanted.is_empty() {
            loader.later(self.id, Display::HIDDEN, Done::FontsLate);
        }
        for key in wanted {
            match Url::parse(&key).filter(|u| self.allowed(u)) {
                Some(u) => {
                    self.waiting += 1;
                    self.push(loader, Job::Font(u, key.to_string()));
                }
                None => {
                    fonts.loaded(&key, None);
                    self.reflow = true;
                }
            }
        }
    }

    /// Uwalnia wszystko, co da się odtworzyć: układ, reguły i piksele obrazów.
    pub fn sleep(&mut self) {
        self.take_view();
        (self.cascade, self.dirty) = (None, true);
        (self.drawings, self.known) = (HashMap::new(), FastMap::default());
        self.photos().for_each(|p| p.trim(None));
        self.rest_paper();
        self.marks = Vec::new();
        self.sleep_kids();
    }

    /// Zwalnia to, co przydawało się tylko w trakcie wczytywania, gdy strona układała się wiele razy.
    pub fn lighten(&self) {
        self.fonts.iter().for_each(|f| f.forget_words());
    }

    /// Ile bajtów zajmują rozkodowane obrazy.
    pub fn decoded(&self) -> usize {
        self.photos().map(|p| p.bytes()).sum::<usize>() + self.paper_bytes()
    }

    /// Whether some picture in the window isn't there yet: still loading, or waiting to be decoded.
    pub fn missing(&self) -> bool {
        let Some((tree, list)) = &self.view else { return false };
        let nodes: HashSet<NodeId> = self.assumed.iter().filter(|(k, _)| matches!(self.images.get(*k), None | Some(None))).flat_map(|(_, a)| a.keys().copied()).collect();
        let boxes = tree.boxes.iter().enumerate().filter(|(_, b)| b.kind == Kind::Replaced && b.node.is_some_and(|n| nodes.contains(&n)));
        let seen = |id: Id, b: &rf_layout::Box| {
            let moved = list.clips[list.clip_of(tree, id) as usize].total;
            let r = Rect::new(b.x + moved.0 - self.scroll.0, b.y + moved.1 - self.scroll.1, b.w, b.h);
            !r.and(&Rect::new(0.0, 0.0, self.size.0, self.size.1)).is_empty()
        };
        self.decoding() || boxes.into_iter().any(|(id, b)| seen(id, b))
    }

    /// Whether a picture in the window waits for its pixels, also in a frame.
    pub fn decoding(&self) -> bool {
        self.decoding.values().any(|shown| *shown) || self.paper_awaited() || self.any_kid(Page::decoding)
    }

    fn photos(&self) -> impl Iterator<Item = &Arc<Photo>> {
        self.images.values().filter_map(|p| if let Some(Picture::Photo(p)) = p { Some(p) } else { None })
    }

    // --- Przewijanie ---

    /// Najmniejsze i największe przesunięcie strony w poziomie i w pionie.
    pub(crate) fn window_room(&self) -> [(f32, f32); 2] {
        let Some((tree, list)) = self.view.as_ref().filter(|_| !self.fixed()) else { return [(0.0, 0.0); 2] };
        let axis = |back: bool, start: f32, far: f32| if back { (start.min(0.0), 0.0) } else { (0.0, far.max(0.0)) };
        let x = axis(tree.back.0, list.start.0, list.width - self.size.0);
        [if wide(x) { x } else { (0.0, 0.0) }, axis(tree.back.1, list.start.1, list.height - self.size.1)]
    }

    /// The part of `window_room` the reader may use. `overflow: hidden` holds the page where a script has put it.
    pub(crate) fn reader_room(&self) -> [(f32, f32); 2] {
        let (room, at) = (self.window_room(), [self.scroll.0, self.scroll.1]);
        let free = self.view.as_ref().map_or([true; 2], |v| v.1.free);
        [0, 1].map(|i| if free[i] { room[i] } else { (at[i], at[i]) })
    }

    /// Przewija stronę w dozwolonych granicach. Zwraca, czy się ruszyła.
    pub fn scroll_to(&mut self, to: (f32, f32)) -> bool {
        // Dopóki nie ma układu, granice nie są znane, więc miejsce z historii czeka bez zmian.
        let [x, y] = if self.view.is_some() { self.window_room() } else { [(f32::MIN, f32::MAX); 2] };
        let to = (to.0.clamp(x.0, x.1), to.1.clamp(y.0, y.1));
        let moved = std::mem::replace(&mut self.scroll, to) != to;
        if moved {
            self.settle();
            self.scrolled(None);
        }
        moved
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll.1
    }

    pub(crate) fn settle(&mut self) {
        let window = Rect::new(self.scroll.0, self.scroll.1, self.size.0, self.size.1);
        if let Some((tree, list)) = &mut self.view
            && list.settle(&window)
        {
            // Po przewinięciu element z miejscami zapasowymi może potrzebować innego. Liczy się wtedy cały układ, ale style zostają.
            self.stale.extend(tree.boxes[tree.root].node);
        }
    }

    /// Suwaki okna: położenie w oknie strony dla osi poziomej i pionowej.
    pub(crate) fn bars(&self) -> [Option<Rect>; 2] {
        let ([mut x, mut y], s) = (self.reader_room(), self.size);
        if self.view.as_ref().is_some_and(|(t, _)| t.boxes[t.root].style.rare.scrollbar_none) {
            (x, y) = ((0.0, 0.0), (0.0, 0.0));
        }
        let x = wide(x).then(|| thumb(self.scroll.0, s.0, x)).map(|(a, l)| Rect::new(a, s.1 - 8.0, l, 5.0));
        let y = wide(y).then(|| thumb(self.scroll.1, s.1, y)).map(|(a, l)| Rect::new(s.0 - 8.0, a, 5.0, l));
        [x, y]
    }

    pub fn height(&self) -> f32 {
        self.view.as_ref().map_or(0.0, |v| v.1.height)
    }

    /// Rysuje okno strony. Obrazy z okolicy okna dekoduje na zapas `loader`, a bez niego strona powstaje od razu cała.
    pub fn paint(&mut self, scale: f32, fonts: &Fonts, glyphs: &mut Glyphs, frame: &mut Frame, loader: Option<&Loader>) {
        if self.view.is_none() {
            return frame.blank();
        }
        // A script in the middle of its work may have laid the page out without an update.
        self.complete(fonts, loader);
        self.each_kid(|p| p.complete(fonts, loader));
        let caret = if self.over.is_some() || self.focused && self.blink { self.caret(self.fonts.as_deref().unwrap_or(fonts)) } else { None };
        // Once the page has loaded, a frame decodes a million pixels itself, about 10 ms of work, so a jump shows a complete page. A big
        // picture takes up to half a second: it is ordered ahead, and when the reader is faster, it comes when it is ready.
        let decode = match loader {
            None => u64::MAX,
            Some(_) if std::mem::take(&mut self.arrived) || self.waiting > 0 => 0,
            Some(_) => 1 << 20,
        };
        let (scroll, scale, bars) = match (self.magnified(), self.loupe) {
            (Some((to, _)), Some((k, _))) => (to, scale * k, [None; 2]),
            _ => (self.scroll, scale, self.bars()),
        };
        self.films_turn();
        self.each_kid(|p| p.films_turn());
        let start = Instant::now();
        let seen = self.draw(View { scroll, scale, marks: &self.marks, caret, decode, bars, inner: None }, fonts, glyphs, frame);
        trace(Some(start), || format!("paint {}x{}", frame.w, frame.h));
        self.note_drawn();
        self.films_painted();
        if self.any_kid(|p| p.media.is_some()) {
            self.each_kid(Page::films_painted);
        }
        self.decode(&seen, 0, loader);
        self.decode_kids(&seen, loader);
    }

    /// Zamawia piksele obrazów w oknie i tuż obok, a porzuca te daleko od niego.
    fn decode(&mut self, seen: &[Seen], key: u64, loader: Option<&Loader>) {
        let mut levels: HashMap<*const Photo, u32> = HashMap::new();
        let seen = || seen.iter().filter(|s| s.frame == key);
        for s in seen() {
            levels.entry(Arc::as_ptr(&s.photo)).and_modify(|l| *l = s.level.min(*l)).or_insert(s.level);
        }
        self.photos().for_each(|p| p.trim(levels.get(&Arc::as_ptr(p)).copied()));
        let Some(loader) = loader.filter(|_| !self.still) else { return };
        for s in seen().filter(|s| s.zone < 2 && s.photo.find(s.level).is_none()) {
            if !self.decoding.contains_key(&Arc::as_ptr(&s.photo)) {
                self.push(loader, Job::Decode(s.photo.clone(), s.level));
            }
            let shown = self.decoding.entry(Arc::as_ptr(&s.photo)).or_insert(false);
            if s.zone == 0 && !std::mem::replace(shown, true) {
                self.waiting += 1;
            }
        }
    }

    /// Odnośnik, w którym leży element.
    pub fn link(&self, n: NodeId) -> Option<Url> {
        self.base().join(self.doc.attr(self.anchor_of(n)?, "href")?)
    }

    pub(crate) fn anchor_of(&self, n: NodeId) -> Option<NodeId> {
        let link = |&n: &NodeId| (self.doc.is_html(n, "a") || self.doc.is_html(n, "area")) && self.doc.attr(n, "href").is_some();
        [n].into_iter().chain(self.doc.flat_ancestors(n)).find(link)
    }

    /// Najbliższy identyfikator w górę drzewa.
    pub fn id_of(&self, n: NodeId) -> Option<&str> {
        std::iter::successors(Some(n), |&n| self.doc.parent(n)).find_map(|n| self.doc.attr(n, "id"))
    }

    /// The element for `:target`. Its rules may show it, so its place is known only after another layout.
    fn set_target(&mut self, n: Option<NodeId>) {
        if self.state.target != n {
            let touched: Vec<NodeId> = self.state.target.into_iter().chain(n).collect();
            self.change(stir::TARGET, &touched, |p| p.state.target = n);
            self.fresh();
        }
    }

    /// Goes to the place named by the page's address, now and once more after the next layout.
    pub fn head_for_fragment(&mut self) {
        self.to_fragment();
        self.heading = Some(self.scroll);
    }

    /// Scrolls to the place named by the fragment of the page's address.
    pub(crate) fn to_fragment(&mut self) {
        self.marked.cited.clear();
        let Some(f) = self.url.fragment.clone() else { return self.set_target(None) };
        // The words to look for stand behind the name: `#name:~:text=words`.
        let (f, words) = f.split_once(":~:").map_or((&*f, None), |(f, w)| (f, Some(w)));
        let decoded = String::from_utf8_lossy(&rf_net::percent_decode(f)).into_owned();
        let named = |f: &str| {
            let is = |n: &NodeId| self.doc.attr(*n, "id") == Some(f) || self.doc.is_html(*n, "a") && self.doc.attr(*n, "name") == Some(f);
            self.doc.descendants(NodeId::ROOT).find(is)
        };
        let target = named(f).or_else(|| named(&decoded)).filter(|_| !f.is_empty());
        self.set_target(target);
        if let Some(p) = words.and_then(|w| self.cite(w)) {
            self.remark();
            self.repaint = true;
            let spot = self.texts().into_iter().find(|&t| self.view.as_ref().is_some_and(|v| v.0.boxes[t].node == Some(p.node))).and_then(|t| self.spot(t, p.at as u32));
            if let Some((r, id)) = spot {
                let clip = self.view.as_ref().map_or(0, |v| v.1.clip_of_lines(&v.0, id));
                self.bring(id, clip, r, [Fit::Near(0.0), Fit::Center]);
            }
            return;
        }
        if f.is_empty() && words.is_some() {
            return;
        }
        match target {
            Some(n) => self.bring_node(n, [Fit::Near(0.0), Fit::Start]),
            None if f.is_empty() || decoded.eq_ignore_ascii_case("top") => _ = self.scroll_to((self.scroll.0, 0.0)),
            None => {}
        }
    }
}

/// Rozkłada treść `refresh`, np. `0; url='/dalej'`, na sekundy i adres.
fn refresh(s: &str) -> Option<(f32, &str)> {
    let s = s.trim_start();
    let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    let whole = s[..end].split('.').next().unwrap_or_default();
    let delay = if whole.is_empty() && s.starts_with('.') { 0.0 } else { whole.parse().ok()? };
    let rest = &s[end..];
    if !rest.is_empty() && !rest.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, ';' | ',')) {
        return None;
    }
    let rest = rest.trim_start().trim_start_matches([';', ',']).trim();
    let target = match rest.get(..3) {
        Some(p) if p.eq_ignore_ascii_case("url") => rest[3..].trim_start().strip_prefix('=').map_or(rest, str::trim_start),
        _ => rest,
    };
    let target = match target.chars().next() {
        Some(q @ ('"' | '\'')) => target[1..].split(q).next().unwrap_or_default(),
        _ => target,
    };
    Some((delay, target))
}

/// Czy któryś z elementów z tym obrazem prosi o zgodę na czytanie jego pikseli.
fn asked_consent<S>(doc: &Document, nodes: Option<&HashMap<NodeId, S>>) -> (bool, Credentials) {
    Credentials::of(nodes.into_iter().flat_map(|n| n.keys()).find_map(|&n| doc.attr(n, "crossorigin")))
}

/// Obraz z adresu `data:` wewnątrz pliku SVG. Sam może być plikiem SVG, ale już bez dalszych obrazów.
fn nested(url: &str, fonts: &Fonts) -> Option<Picture> {
    Some(match embedded(url)? {
        Raw::Photo(p) => Picture::Photo(p),
        Raw::Svg(s) => Picture::Scene(Rc::new(rf_svg::image(&s, None, fonts, &|_| None)?)),
    })
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('\'', "&#39;").replace('"', "&quot;")
}

/// Adresy w arkuszu są względne wobec arkusza, a nie strony, więc od razu zamieniamy je na pełne.
fn absolute_urls(css: &str, base: &Url) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("url(") {
        let (before, after) = rest.split_at(i + 4);
        out += before;
        let trimmed = after.trim_start();
        let quote = trimmed.chars().next().filter(|c| matches!(c, '"' | '\''));
        let body = &trimmed[quote.map_or(0, |_| 1)..];
        let Some(end) = body.find(quote.unwrap_or(')')) else {
            rest = after;
            continue;
        };
        let target = &body[..end];
        let joined = Some(target.trim()).filter(|t| !t.starts_with("data:") && !t.starts_with('#') && !t.contains('\\')).and_then(|t| base.join(t));
        match joined {
            Some(u) => {
                out += "\"";
                out += &u.to_string();
                out += "\"";
                rest = &body[end + quote.map_or(0, |_| 1)..];
            }
            None => {
                let used = after.len() - body.len() + end;
                out += &after[..used];
                rest = &after[used..];
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn przekierowanie_z_meta() {
        for (text, want) in [
            ("0;URL=https://a.pl/?x=1;2", Some((0.0, "https://a.pl/?x=1;2"))),
            ("0; url='/b' reszta", Some((0.0, "/b"))),
            ("5", Some((5.0, ""))),
            ("1.5, url = \"c\"", Some((1.0, "c"))),
            ("3 d.html", Some((3.0, "d.html"))),
            ("x; url=a", None),
            ("0url=a", None),
        ] {
            assert_eq!(refresh(text), want, "{text}");
        }
        let page = |c: &str| Page::from_html(Url::parse("https://a.pl/b/").unwrap(), &format!("<noscript><meta http-equiv=Refresh content=\"{c}\"></noscript>"));
        assert_eq!(page("0;url=c").refresh.unwrap().1.to_string(), "https://a.pl/b/c");
        assert!(page("0;url=data:text/html,x").refresh.is_none());
        assert!(page("0;url=file:///etc/passwd").refresh.is_none());
        assert!(page("0;url=javascript:alert(1)").refresh.is_none());
    }

    #[test]
    fn adresy_w_arkuszu() {
        let base = Url::parse("https://a.pl/css/x.css").unwrap();
        let f = |s: &str| absolute_urls(s, &base);
        assert_eq!(f("a{b:url(i.png)} c{d:url( '../j.png' ) no-repeat}"), "a{b:url(\"https://a.pl/css/i.png\")} c{d:url(\"https://a.pl/j.png\" ) no-repeat}");
        assert_eq!(f("a{b:url(data:x,y)}url(#z)"), "a{b:url(data:x,y)}url(#z)");
        assert_eq!(f("a{b:url("), "a{b:url(");
    }
}
