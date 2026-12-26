//! Granica między skryptami a stroną. Silnik strony daje to, czego skrypt nie policzy sam: układ, sieć i nawigację.

use crate::flow::{Flow, Wire};
use rf_dom::{Document, NodeId};
use rf_css::Style;
use rf_net::{Credentials, Redirects, Refer, Request, Response, Url};
use rf_render::{Picture, Surface};
use rf_text::Fonts;
use std::{cell::RefCell, rc::Rc, sync::Arc};

/// Zmiana drzewa, po której strona może wymagać przeliczenia.
#[derive(Clone, Debug)]
pub enum Change<'a> {
    /// Atrybut elementu i jego poprzednia wartość. Nowa jest już w dokumencie.
    Attr { node: NodeId, name: &'a str, old: Option<&'a str> },
    /// Do `parent` doszło poddrzewo albo z niego zniknęło (wtedy `node` nie ma już rodzica).
    Child { parent: NodeId, node: NodeId },
    /// The parser added content inside these nodes, but what had been there before is as it was.
    Grown(&'a [NodeId]),
    /// Treść węzła tekstowego.
    Text(NodeId),
    /// Stan pola: wartość albo zaznaczenie.
    Field(NodeId),
    /// Arkusze: element `<style>` lub `<link>` pojawił się, zniknął albo zmienił treść.
    Sheets,
}

/// The place an element takes in an area scrolled for it, along one axis.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fit {
    /// The smallest move after which it is visible, with some room around.
    Near(f32),
    Start,
    Center,
    End,
    /// In the middle, unless it is visible already.
    Needed,
}

impl Fit {
    /// The offset of an area seen between `lo` and `hi`, after which the part from `a` to `b` takes its place.
    pub fn place(self, offset: f32, (a, b): (f32, f32), (lo, hi): (f32, f32)) -> f32 {
        match self {
            Fit::Near(gap) => {
                let (start, end) = (a - gap - lo, b + gap - hi);
                // What is too long shows its beginning.
                if offset > start { start } else { offset.max(end).min(start.max(offset)) }
            }
            Fit::Needed if offset <= a - lo && offset >= b - hi => offset,
            Fit::Start => a - lo,
            Fit::Center | Fit::Needed => (a + b - lo - hi) / 2.0,
            Fit::End => b - hi,
        }
    }
}

/// Wymiary pudełka elementu do `offset*`, `client*` i `scroll*`.
#[derive(Clone, Copy, Default, Debug)]
pub struct Metrics {
    /// Prostokąt obramowania w układzie strony, bez przewinięć i przekształceń.
    pub rect: [f32; 4],
    /// Bieżące przesunięcie elementu z `position: sticky`.
    pub stuck: (f32, f32),
    /// Obramowanie: góra, prawo, dół, lewo.
    pub border: [f32; 4],
    pub padding: [f32; 4],
    /// Przewinięcie i rozmiar treści, gdy pudełko się przewija.
    pub scroll: (f32, f32),
    pub content: (f32, f32),
    pub inline: bool,
    /// The `zoom` in effect. The lengths above include it, and scripts see them without it.
    pub zoom: f32,
}

impl Metrics {
    /// How many screen lengths make one length the element sees.
    pub fn scale(&self) -> f32 {
        if self.zoom > 0.0 { self.zoom } else { 1.0 }
    }

    /// Lengths as the element sees them. Its place stays in the units of the page.
    pub fn own(mut self) -> Metrics {
        let k = self.scale();
        if k != 1.0 {
            self.rect[2..].iter_mut().chain(&mut self.border).chain(&mut self.padding).for_each(|v| *v /= k);
            self.scroll = (self.scroll.0 / k, self.scroll.1 / k);
            self.content = (self.content.0 / k, self.content.1 / k);
        }
        self
    }
}

/// Żądanie do sieci. Zasady pochodzenia sprawdza strona skryptowa jeszcze przed wysłaniem.
pub struct Fetch {
    pub id: u64,
    pub url: Url,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Czy odpowiedź z innego serwera wymaga jego zgody (CORS).
    pub cors: bool,
    /// The mode `same-origin`, see `Request`.
    pub own: bool,
    pub dest: &'static str,
    pub credentials: Credentials,
    /// Whether another server has to agree in advance to what forms can't send.
    pub asks: bool,
    pub redirects: Redirects,
    /// What the script lets the server know about the page, when it says so.
    pub refer: Refer,
    /// The parser waits for this script, so it goes before the rest.
    pub urgent: bool,
    /// Where the content may go while it comes, instead of into the answer.
    pub flow: Option<Arc<Flow>>,
}

impl Fetch {
    /// The request of the page at `from`, embedded in the pages `within`.
    pub fn request(self, from: &Url, within: Arc<[Url]>, refer: Refer) -> Request {
        let refer = refer.or(self.refer);
        let Fetch { method, headers, body, cors, own, dest, credentials, asks, redirects, urgent, .. } = self;
        Request { method, headers, body: body.into(), cors, own, dest, credentials, asks, redirects, awaited: urgent, within, refer, ..Request::part(self.url, from) }
    }
}

/// A WebSocket that a script opens. `url` has the scheme of HTTP.
pub struct Socket {
    pub id: u64,
    pub url: Url,
    pub protocols: Vec<String>,
    pub wire: Arc<Wire>,
}

/// Wynik żądania. `Err` to błąd sieci albo brak zgody serwera.
pub type Reply = Result<Response, String>;

/// Przejście, o które poprosił skrypt.
#[derive(Clone, Debug, PartialEq)]
pub enum Travel {
    Go { url: Url, replace: bool },
    Reload,
    /// `history.go(n)`.
    Step(i32),
    /// Zmiana adresu bez wczytywania. `true` zastępuje bieżący wpis historii.
    State { url: Url, replace: bool, scroll: bool },
    Submit { form: NodeId, button: Option<NodeId> },
    /// A new tab without ties. `true`: it doesn't learn where the reader comes from either.
    Open(Url, bool),
    /// Something for a window opened by a script, by the number of its tab.
    Window(u64, Order<Url>),
    /// Text for the system clipboard.
    Copy(String),
    /// Okienko pola: wybór plików, koloru, dnia albo pozycji listy.
    Pick(NodeId),
}

/// What a page asks of another window. `Open` makes a new one.
#[derive(Clone, Debug, PartialEq)]
pub enum Order<T> {
    Open(T),
    Go(T),
    Reload,
    Focus,
    Close,
}

/// Zdarzenie, które strona wywołała w odpowiedzi na działanie skryptu, np. zmianę fokusu.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    Focus { from: Option<NodeId>, to: Option<NodeId> },
    Scroll(Option<NodeId>),
    /// Zasób elementu (obraz, arkusz) przyszedł albo się nie udał.
    Resource { node: NodeId, ok: bool },
    /// Asks what is behind a `blob:` address. The answer comes with [`Host::blob`].
    Blob(String),
    /// Przyszedł font albo minął czas czekania na niego.
    Fonts,
    /// The page was drawn for the first time.
    Painted,
    /// Użytkownik skończył zmieniać pole.
    Changed(NodeId),
    /// An event of a film. A name that starts with `+` is a message to `media.js` and not an event.
    Media { node: NodeId, event: &'static str },
    /// Zaczęło się albo skończyło przejście lub animacja.
    Motion(rf_css::motion::Event),
}

/// What a script, or a change it made, asks of a film or a sound.
#[derive(Clone, Debug, PartialEq)]
pub enum Play {
    /// The element came into the document, or got another source.
    Found,
    /// Start from scratch with the file the attributes name now.
    Load,
    /// The element left the document.
    Gone,
    Play,
    Pause,
    Seek(f64),
    Volume(f64),
    Mute(bool),
    Speed(f64),
    /// The content of the `blob:` address asked for with the note `+blob`.
    Data(Option<Vec<u8>>),
    /// A `MediaSource` is behind that address.
    Source(Arc<rf_media::mse::Feed>),
    /// The next picture should be told with the note `+frame`.
    Watch,
}

/// The state of a film or a sound, as `HTMLMediaElement` shows it.
#[derive(Clone, Debug)]
pub struct Film {
    pub paused: bool,
    pub ended: bool,
    pub seeking: bool,
    pub ready: u8,
    pub network: u8,
    pub duration: f64,
    pub now: f64,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub size: (u32, u32),
    pub src: String,
    pub buffered: Vec<(f64, f64)>,
    pub seekable: Vec<(f64, f64)>,
    pub played: Vec<(f64, f64)>,
    /// The code of `MediaError` and its message.
    pub error: Option<(u8, String)>,
    /// All pictures so far, and those that came too late.
    pub frames: (u64, u64),
    /// The time of the picture shown last.
    pub shown: f64,
}

impl Default for Film {
    fn default() -> Film {
        Film { paused: true, ended: false, seeking: false, ready: 0, network: 0, duration: f64::NAN, now: 0.0, volume: 1.0, muted: false, speed: 1.0, size: (0, 0), src: String::new(), buffered: vec![], seekable: vec![], played: vec![], error: None, frames: (0, 0), shown: 0.0 }
    }
}

/// Miejsce na stronę: okno karty albo ramka. Trwa dłużej niż strony, które się w nim zmieniają.
pub trait Frame {
    fn id(&self) -> u64;
    /// Strona, która jest tu teraz.
    fn page(&self) -> Shared;
    fn parent(&self) -> Option<Rc<dyn Frame>>;
    /// Element strony nadrzędnej, w którym leży ramka.
    fn element(&self) -> Option<NodeId>;
    fn children(&self) -> Vec<Rc<dyn Frame>>;
    fn name(&self) -> String;
    fn rename(&self, name: &str);
    /// Przejście, o które prosi strona `from`. Zwraca, czy jej wolno.
    fn go(&self, url: Url, replace: bool, from: &Shared) -> bool;
    /// Zastępuje stronę treścią od skryptu strony `from`. Bez adresu zostaje dotychczasowy.
    fn write(&self, html: String, url: Option<Url>, from: &Shared);
    /// A script opens the document with `document.open()`: whatever the frame waited for doesn't come any more.
    fn stay(&self) {}
    /// How many times that has happened.
    fn stays(&self) -> u32 {
        0
    }
    /// Czy ramkę usunięto ze strony.
    fn closed(&self) -> bool;
    fn focus(&self);
}

/// Ramka o podanej nazwie widziana z ramki `from`: słowa `_self`, `_parent` i `_top`, potem ramki wewnątrz niej
/// i wreszcie całe drzewo.
pub fn find_frame(from: Rc<dyn Frame>, name: &str) -> Option<Rc<dyn Frame>> {
    let top = || std::iter::successors(Some(from.clone()), |f| f.parent()).last();
    match &*name.to_ascii_lowercase() {
        "" | "_self" => return Some(from),
        "_parent" => return from.parent().or(Some(from)),
        "_top" => return top(),
        _ => {}
    }
    fn within(f: Rc<dyn Frame>, name: &str) -> Option<Rc<dyn Frame>> {
        if f.name() == name { Some(f) } else { f.children().into_iter().find_map(|c| within(c, name)) }
    }
    within(from.clone(), name).or_else(|| within(top()?, name))
}

/// Strona, do której skrypty innych stron też mają dostęp.
pub type Shared = Rc<RefCell<dyn Host>>;

/// Whether nobody on the way could have changed what came from this address or listen to it: the network of the computer
/// itself never leaves it.
pub fn trustworthy(u: &Url) -> bool {
    let own = |h: &str| h == "localhost" || h.ends_with(".localhost") || h == "[::1]" || h.parse().is_ok_and(|ip: std::net::Ipv4Addr| ip.is_loopback());
    matches!(&*u.scheme, "https" | "file") || own(&u.host)
}

/// Strona widziana ze skryptu. Metody liczące układ robią to tylko wtedy, gdy coś się zmieniło.
pub trait Host {
    /// Ramka strony. `None`, gdy strony nie ma już na ekranie.
    fn frame(&self) -> Option<Rc<dyn Frame>> {
        None
    }
    /// Pochodzenie: serwer albo niepowtarzalna nazwa strony, która do żadnego nie należy.
    fn origin(&self) -> Rc<str> {
        self.url().origin().into()
    }
    /// Adres, od którego zależy dostęp do ciasteczek i pamięci. Pusta ramka ma go po stronie, która ją założyła.
    fn site(&self) -> Url {
        self.url().clone()
    }
    /// Whether the page may use what the standards give only to secure contexts.
    fn secure(&self) -> bool {
        trustworthy(&self.site())
    }
    /// Whether the policies let the page write to the clipboard. It also needs the user's action: `active`.
    fn may_copy(&self) -> bool {
        false
    }
    /// Nazwa miejsca na `localStorage`. `None`, gdy strona nie może nic zapisywać.
    fn place(&self) -> Option<String> {
        self.url().is_http().then(|| self.url().origin())
    }
    /// The network for a worker that the page starts at this address. `None` when it can't have workers.
    fn net(&self, _worker: &Url) -> Option<Arc<dyn crate::Net>> {
        None
    }
    /// Wakes the loop that calls [`crate::Runtime::work`], from any thread.
    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(|| {})
    }
    /// Środowisko skryptów strony, jeśli już powstało.
    fn runtime(&self) -> Option<crate::Runtime> {
        None
    }
    fn set_runtime(&mut self, _: crate::Runtime) {}
    /// Czy `sandbox` pozwala stronie na skrypty.
    fn scripting(&self) -> bool {
        true
    }
    /// Ramka w elemencie `<iframe>`, `<object>` albo `<embed>`.
    fn child(&self, _: NodeId) -> Option<Rc<dyn Frame>> {
        None
    }
    /// Element trafił do dokumentu albo zmienił się jego atrybut `attr`. Zwraca, czy pusta strona jest gotowa od razu.
    fn embed(&mut self, _: NodeId, _attr: Option<&str>) -> bool {
        false
    }
    /// Element zniknął z dokumentu razem ze swoją stroną.
    fn unembed(&mut self, _: NodeId) {}
    fn doc(&self) -> &Document;
    fn doc_mut(&mut self) -> &mut Document;
    fn changed(&mut self, change: Change);
    fn url(&self) -> &Url;
    fn base(&self) -> &Url;
    /// Adres strony, z której tu przyszliśmy, albo pusty napis.
    fn referrer(&self) -> String;
    /// What requests of the page say about where they come from.
    fn refer(&self) -> Refer {
        Refer::default()
    }

    fn viewport(&self) -> (f32, f32);
    /// Piksele ekranu na piksel CSS.
    fn ratio(&self) -> f32;
    /// Czy zapytanie `@media` jest teraz spełnione.
    fn media(&self, query: &str) -> bool;
    fn scroll(&self) -> (f32, f32);
    fn scroll_to(&mut self, target: Option<NodeId>, to: (f32, f32));
    fn reveal(&mut self, n: NodeId, fit: [Fit; 2]);
    /// Rozmiar całego dokumentu.
    fn extent(&mut self) -> (f32, f32);
    fn metrics(&mut self, n: NodeId) -> Option<Metrics>;
    /// Prostokąty elementu w oknie strony: x, y, szerokość, wysokość.
    fn rects(&mut self, n: NodeId) -> Vec<[f32; 4]>;
    /// Whether the box of the element cuts what sticks out of it.
    fn cuts(&mut self, n: NodeId) -> bool;
    fn node_at(&mut self, at: (f32, f32)) -> Option<NodeId>;
    /// The same with the parts of the same drawing below it.
    fn nodes_at(&mut self, at: (f32, f32)) -> Vec<NodeId> {
        self.node_at(at).into_iter().collect()
    }
    /// A part of an `<svg>` or the whole: its box in its own units, and the way from them to the nearest `<svg>` and to the window.
    fn place_in_drawing(&mut self, _: NodeId) -> Option<([f32; 4], [[f32; 6]; 2])> {
        None
    }
    /// The letters of a text in a drawing: x, the line, the width, the top, the height, and whether it is the second half of one.
    fn letters(&mut self, _: NodeId) -> Vec<[f32; 6]> {
        vec![]
    }
    /// Whether a point is in the fill or on the stroke of a shape in a drawing.
    fn touches(&mut self, _: NodeId, _at: (f32, f32), _stroke: bool) -> bool {
        false
    }
    /// Where the caret stands in a place of the document: x, y and height in the window.
    fn caret_box(&mut self, _place: (NodeId, usize)) -> Option<[f32; 3]> {
        None
    }
    /// The place nearest to a point of the window, looked for in the element or under the point.
    fn place_at(&mut self, _at: (f32, f32), _inside: Option<NodeId>) -> Option<(NodeId, usize)> {
        None
    }
    /// The rectangles of the text between two places.
    fn range_boxes(&mut self, _ends: [(NodeId, usize); 2]) -> Vec<[f32; 4]> {
        vec![]
    }
    /// Wartość obliczona. `pseudo` to np. `::before`.
    fn css(&mut self, n: NodeId, pseudo: &str, name: &str) -> Option<String>;
    /// The computed `position`, and whether the element is a frame of reference for what is placed absolutely in it.
    fn position(&mut self, _: NodeId) -> Option<(rf_css::style::Position, bool)> {
        None
    }
    fn has_box(&mut self, n: NodeId) -> bool;
    /// Przejścia i animacje strony.
    fn motion(&self) -> rf_css::motion::Handle;
    /// Where a timeline that runs with scrolling is now, and the element that scrolls: the root of the document for the window.
    fn timeline(&mut self, _at: rf_css::motion::Place, _line: &rf_css::timeline::Line) -> Option<(rf_css::timeline::Reading, NodeId)> {
        None
    }
    /// Przelicza style i układ, jeśli coś się zmieniło.
    fn flush(&mut self);
    /// Stan obrazu `<img>`: `None`, gdy jeszcze nie przyszedł, a zerowy rozmiar, gdy się nie udał.
    fn image(&self, n: NodeId) -> Option<(f32, f32)>;
    /// The address of the file chosen for an `<img>`.
    fn image_url(&self, _: NodeId) -> Option<String> {
        None
    }
    fn film(&self, _: NodeId) -> Film {
        Film::default()
    }
    fn film_ask(&mut self, _: NodeId, _: Play) {}
    /// The picture a film shows now, for drawing it `on` so many pixels, its own size, and whether the page may read it.
    fn film_picture(&mut self, _: NodeId, _on: Option<(f32, f32)>) -> Option<(Arc<rf_render::Pixels>, (f32, f32), bool)> {
        None
    }
    /// The source a script has put behind the film.
    fn film_source(&self, _: NodeId) -> Option<Arc<rf_media::mse::Feed>> {
        None
    }
    /// Whether a film has been given this address and hasn't asked yet what is behind it.
    fn film_awaits(&self, _url: &str) -> bool {
        false
    }
    /// The answer of `canPlayType`.
    fn can_play(&self, _kind: &str) -> &'static str {
        ""
    }
    /// Whether elements of the page may fill the screen.
    fn may_fill(&self) -> bool {
        false
    }
    /// Asks for the whole screen for an element, or gives it back. `false` means a refusal.
    fn fill(&mut self, _: Option<NodeId>) -> bool {
        false
    }
    /// Powierzchnia, na której rysuje element `<canvas>`.
    fn set_surface(&mut self, _: NodeId, _: Rc<Surface>) {}
    /// Powierzchnia elementu wygląda inaczej niż w ostatniej klatce.
    fn surface_drawn(&mut self, _: NodeId) {}
    /// Pobrany obraz elementu i to, czy strona może czytać jego piksele.
    fn picture(&mut self, _: NodeId) -> Option<(Picture, bool)> {
        None
    }
    /// Obraz z treści pliku.
    fn open(&self, _file: Vec<u8>) -> Option<Picture> {
        None
    }
    /// Plik podanego typu z pikseli RGBA i typ, który naprawdę powstał.
    fn encode(&self, _kind: &str, _quality: Option<f32>, _size: (u32, u32), _rgba: Vec<u8>) -> Option<(&'static str, Vec<u8>)> {
        None
    }
    fn fonts(&mut self) -> Option<Rc<Fonts>> {
        None
    }
    /// Pobiera fonty, których zabrakło przy ostatnim składaniu tekstu.
    fn want_fonts(&mut self) {}
    fn style(&mut self, _: NodeId) -> Option<Rc<Style>> {
        None
    }
    /// Changes the text of an element's sheet, for the CSSOM. `None` brings the loaded one back.
    fn set_sheet(&mut self, owner: NodeId, css: Option<String>);
    /// The text of an element's sheet. `Some(None)`: it's from another server, which hasn't let scripts read it.
    fn sheet(&self, owner: NodeId) -> Option<Option<String>>;
    /// Arkusze z `adoptedStyleSheets` dokumentu albo cienia, sklejone.
    fn adopt(&mut self, scope: NodeId, css: String);

    /// Stan, od którego zależą selektory takie jak `:hover`.
    fn state(&self) -> rf_css::State;
    fn focus(&self) -> Option<NodeId>;
    fn set_focus(&mut self, n: Option<NodeId>);
    fn set_value(&mut self, n: NodeId, v: &str);
    fn set_checked(&mut self, n: NodeId, on: bool);
    /// Zaznaczenie w polu tekstowym, w bajtach.
    fn selection(&self, n: NodeId) -> (usize, usize);
    fn set_selection(&mut self, n: NodeId, from: usize, to: usize);
    /// What the user selected on the page since the last question, from the place where they began to the other end.
    /// `Some(None)` when nothing is selected any more.
    fn selected(&mut self) -> Option<Option<[(NodeId, usize); 2]>>;
    /// The selected text with its lines as they are shown, or `None` when nothing is shown at all.
    fn selected_text(&mut self) -> Option<String> {
        None
    }
    /// What is behind an address asked for with [`Note::Blob`], or `None` when there is nothing any more.
    fn blob(&mut self, _url: &str, _content: Option<rf_net::Response>) {}
    /// Selects a range of the document, given in its order, and tells whether it runs backwards.
    fn select(&mut self, range: Option<([(NodeId, usize); 2], bool)>);
    /// The ranges from `CSS.highlights` with their names, from the lowest one.
    fn highlight(&mut self, ranges: Vec<(u64, [(NodeId, usize); 2])>);
    /// Zdarzenia powstałe od ostatniego pytania.
    fn notes(&mut self) -> Vec<Note>;

    /// Whether the mouse is on the label of a `<details>` that has no `<summary>`.
    fn on_label(&self, _: NodeId) -> bool {
        false
    }

    /// Zamawia obraz elementu `<img>`, którego może nie być w układzie.
    fn want_image(&mut self, n: NodeId);
    /// Domyślne działanie klikniętego odnośnika. Zwraca adres, gdy prowadzi do miejsca na tej samej stronie:
    /// taki wpis w historii należy do skryptów.
    fn follow(&mut self, link: NodeId) -> Option<Url>;
    /// Kliknięty odnośnik prowadzi do treści `blob:`, którą strona ma u siebie, więc zapisuje ją jako plik typu `kind`.
    fn save(&mut self, _link: NodeId, _kind: String, _data: Vec<u8>) {}
    /// Domyślne działanie przycisku czyszczącego formularz.
    fn reset(&mut self, form: NodeId);

    fn fetch(&mut self, f: Fetch);
    /// Gives up a request or a WebSocket.
    fn abort(&mut self, id: u64);
    fn socket(&mut self, s: Socket);
    fn travel(&mut self, t: Travel);
    /// Whether the user has just done something here, so the page may open a tab or write to the clipboard. With `ever`: whether at any time.
    fn active(&self, _ever: bool) -> bool {
        false
    }
    fn cookies(&self) -> String;
    fn set_cookie(&mut self, s: &str);
    /// Numer karty. Dzieli `sessionStorage` między kartami.
    fn tab(&self) -> u64;
    /// Nagłówek `Last-Modified` strony.
    fn modified(&self) -> Option<String>;
    /// Długość historii karty.
    fn history_len(&self) -> u32;
    /// Czy arkusze przed bieżącym miejscem już są, więc wolno uruchomić skrypt.
    fn styled(&mut self) -> bool;
    /// Czy obrazy, arkusze i fonty przyszły, więc można zgłosić `load`.
    fn settled(&mut self) -> bool;
}
