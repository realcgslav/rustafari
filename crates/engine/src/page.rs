//! Jedna otwarta strona.

use crate::{
    fonts,
    loader::{Done, Event, Job, Loader, Raw, decode, embedded},
    memory::Trim,
};
use rf_css::{Cascade, Sheet, State};
use rf_dom::{Document, NodeId, Ns};
use rf_layout::{Frag, Id, Kind, Natural, Tree};
use rf_net::Url;
use rf_render::{Frame, Glyphs, List, Picture, Scene, View};
use rf_text::{Display, Fonts};
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

/// Miejsce na arkusz. Kolejność miejsc to kolejność w kaskadzie.
struct Slot {
    id: u32,
    sheet: Option<Rc<Sheet>>,
    media: String,
}

pub struct Page {
    id: u64,
    pub url: Url,
    /// Adres z `<base>`, od którego liczą się adresy względne.
    base: Option<Url>,
    pub title: String,
    /// Przekierowanie z `<meta http-equiv="refresh">`: po ilu sekundach i dokąd.
    pub refresh: Option<(f32, Url)>,
    doc: Document,
    slots: Vec<Slot>,
    next_slot: u32,
    /// Obrazy po pełnym adresie. Brak wartości oznacza, że jeszcze nie przyszły albo się nie udały.
    images: HashMap<String, Option<Picture>>,
    /// Pobrane pliki SVG, które czekają na zamianę w sceny.
    sources: Vec<(String, String)>,
    /// Rysunki z elementów `<svg>` strony.
    drawings: HashMap<NodeId, Rc<Scene>>,
    /// Systemowe fonty razem z fontami tej strony.
    fonts: Option<Fonts>,
    waiting: usize,
    view: Option<(Tree, List)>,
    /// Czy trzeba przeliczyć układ.
    dirty: bool,
    /// Czy wystarczy odświeżyć listę malowania.
    repaint: bool,
    /// Proporcje obrazów założone w układzie. Zero oznacza, że nie były znane.
    assumed: HashMap<String, f32>,
    /// Musi być ostatnie: działa po zwolnieniu pozostałych pól. Pasek przeglądarki (`id` 0) powstaje co chwilę
    /// od nowa, więc go nie ma.
    _trim: Option<Trim>,
}

impl Page {
    /// Strona z gotowego HTML, np. interfejs przeglądarki.
    pub fn from_html(url: Url, html: &str) -> Page {
        Page::new(url, html, 0).with_styles(None)
    }

    /// Strona z odpowiedzi serwera. Zaczyna pobierać arkusze.
    pub fn from_event(e: Event, wanted: &Url, loader: &Loader) -> Option<Page> {
        let Done::Document(r) = e.done else { return None };
        let (url, html) = match r {
            Ok(r) => {
                let kind = r.header("content-type").unwrap_or("text/html").to_ascii_lowercase();
                let html = if kind.starts_with("image/") {
                    format!("<!doctype html><title>{0}</title><body style='margin:0;background:#1a1a1a;text-align:center'><img src='{0}' style='max-width:100%'>", escape(&r.url.to_string()))
                } else if kind.contains("html") || kind.contains("xml") {
                    decode(&r, true)
                } else {
                    format!("<!doctype html><pre style='white-space:pre-wrap'>{}", escape(&decode(&r, false)))
                };
                (r.url, html)
            }
            Err(err) => (
                wanted.clone(),
                format!(
                    "<!doctype html><title>Nie można otworzyć strony</title><body style='font:16px/1.5 system-ui;max-width:560px;margin:15vh auto;color:#333'><h1 style='font-size:24px'>Nie można otworzyć strony</h1><p>{}<p style='color:#777'>{}",
                    escape(&wanted.to_string()),
                    escape(&err)
                ),
            ),
        };
        Some(Page::new(url, &html, e.page).with_styles(Some(loader)))
    }

    fn new(url: Url, html: &str, id: u64) -> Page {
        Page { id, url, base: None, title: String::new(), refresh: None, doc: rf_html::parse(html), slots: vec![], next_slot: 0, images: HashMap::new(), fonts: None, sources: vec![], drawings: HashMap::new(), waiting: 0, view: None, dirty: true, repaint: false, assumed: HashMap::new(), _trim: (id != 0).then_some(Trim) }
    }

    fn with_styles(mut self, loader: Option<&Loader>) -> Page {
        let doc = &self.doc;
        let find = |tag: &str| doc.descendants(NodeId::ROOT).find(|&n| doc.is_html(n, tag));
        self.title = find("title").map(|t| doc.text_content(t).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if let Some(u) = find("base").and_then(|b| doc.attr(b, "href")).and_then(|h| self.url.join(h)).filter(Url::is_http) {
            self.base = Some(u);
        }
        self.refresh = doc
            .descendants(NodeId::ROOT)
            .filter(|&n| doc.is_html(n, "meta") && doc.attr(n, "http-equiv").is_some_and(|v| v.trim().eq_ignore_ascii_case("refresh")))
            .find_map(|n| {
                let (delay, target) = refresh(doc.attr(n, "content")?)?;
                // Bez adresu strona odświeża samą siebie. `data:` jest zakazane, bo służy do podszywania się.
                let url = if target.is_empty() { self.url.clone() } else { self.resolve(target).filter(|u| u.scheme != "data")? };
                Some((delay, url))
            });
        let mut found = Vec::new();
        for n in doc.descendants(NodeId::ROOT) {
            let media = doc.attr(n, "media").unwrap_or_default().trim().to_owned();
            if doc.is_html(n, "style") {
                found.push((media, Ok(doc.text_content(n))));
            } else if doc.is_html(n, "link")
                && let Some(rel) = doc.attr(n, "rel").map(str::to_ascii_lowercase)
                && rel.split_ascii_whitespace().any(|r| r == "stylesheet")
                && !rel.split_ascii_whitespace().any(|r| r == "alternate")
                && doc.attr(n, "disabled").is_none()
                && !media.eq_ignore_ascii_case("print")
                && let Some(u) = doc.attr(n, "href").and_then(|h| self.resolve(h))
            {
                found.push((media, Err(u)));
            }
        }
        let base = self.base().clone();
        for (media, source) in found {
            let at = self.slots.len();
            let id = self.slot(at, media);
            match (source, loader) {
                (Ok(css), _) => self.fill(id, &css, &base, loader),
                (Err(url), Some(l)) => self.request(id, url, l),
                _ => {}
            }
        }
        self
    }

    fn slot(&mut self, at: usize, media: String) -> u32 {
        self.next_slot += 1;
        self.slots.insert(at, Slot { id: self.next_slot, sheet: None, media });
        self.next_slot
    }

    fn request(&mut self, slot: u32, url: Url, loader: &Loader) {
        self.waiting += 1;
        loader.push(self.id, &self.url, Job::Sheet { slot, url });
    }

    fn fill(&mut self, slot: u32, css: &str, base: &Url, loader: Option<&Loader>) {
        let Some(at) = self.slots.iter().position(|s| s.id == slot) else { return };
        let css = absolute_urls(css, base);
        let media = &self.slots[at].media;
        let sheet = Sheet::parse(if media.is_empty() || media.eq_ignore_ascii_case("all") { css } else { format!("@media {media} {{{css}}}") });
        if let Some(l) = loader
            && self.slots.len() < 200
        {
            for (i, (url, media)) in sheet.imports.iter().enumerate() {
                if let Some(u) = base.join(url).filter(|u| self.allowed(u)) {
                    let id = self.slot(at + i, media.clone());
                    self.request(id, u, l);
                }
            }
        }
        if let Some(s) = self.slots.iter_mut().find(|s| s.id == slot) {
            s.sheet = Some(Rc::new(sheet));
        }
        self.dirty = true;
    }

    fn base(&self) -> &Url {
        self.base.as_ref().unwrap_or(&self.url)
    }

    /// Strona z sieci nie może czytać plików z dysku.
    fn allowed(&self, u: &Url) -> bool {
        u.is_http() || u.scheme == "data" || u.scheme == "file" && self.url.scheme == "file"
    }

    fn resolve(&self, href: &str) -> Option<Url> {
        self.base().join(href).filter(|u| self.allowed(u))
    }

    /// Otwiera adres i czeka na całą stronę, najwyżej 5 s na każdą kolejną odpowiedź.
    pub fn load(turn: u64, url: &Url, viewport: (f32, f32), fonts: &Fonts, loader: &Loader) -> Option<Page> {
        loader.open(turn, url.clone());
        let next = || loader.events.recv_timeout(Duration::from_secs(5)).ok();
        let mut page = loop {
            let e = next()?;
            if e.page == turn {
                break Page::from_event(e, url, loader)?;
            }
        };
        loop {
            // Układ liczymy dopiero, gdy nic nie czeka w kolejce.
            while let Ok(e) = loader.events.try_recv() {
                page.accept(e, loader);
            }
            if page.styled() {
                page.update(viewport, fonts, Some(loader));
            }
            if !page.loading() {
                return Some(page);
            }
            match next() {
                Some(e) => page.accept(e, loader),
                None => return Some(page),
            };
        }
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// Prostokąty elementów (lewo, góra, szerokość, wysokość). Element śródliniowy obejmuje wszystkie swoje części.
    pub fn rects(&self) -> HashMap<NodeId, [f32; 4]> {
        let mut out: HashMap<NodeId, [f32; 4]> = HashMap::new();
        let Some((tree, _)) = &self.view else { return out };
        for b in &tree.boxes {
            if let Some(n) = b.node.filter(|_| !matches!(b.kind, Kind::Text(_) | Kind::Inline | Kind::Break)) {
                out.insert(n, [b.x, b.y, b.w, b.h]); // Tabela z podpisem: późniejsze pudełko obejmuje całość.
            }
            for f in b.lines.iter().flat_map(|l| &l.frags) {
                let Frag::Box { owner, x, y, w, h, .. } = f else { continue };
                let Some(n) = tree.boxes[*owner].node else { continue };
                out.entry(n)
                    .and_modify(|r| {
                        let (x1, y1) = ((r[0] + r[2]).max(x + w), (r[1] + r[3]).max(y + h));
                        (r[0], r[1]) = (r[0].min(*x), r[1].min(*y));
                        (r[2], r[3]) = (x1 - r[0], y1 - r[1]);
                    })
                    .or_insert([*x, *y, *w, *h]);
            }
        }
        out
    }

    /// Przyjmuje wynik z tła. Zwraca, czy strona się zmieniła.
    pub fn accept(&mut self, e: Event, loader: &Loader) -> bool {
        if e.page != self.id {
            return false;
        }
        if let Done::FontsLate = e.done {
            let late = self.fonts.as_ref().is_some_and(Fonts::waiting);
            self.dirty |= late;
            return late;
        }
        self.waiting = self.waiting.saturating_sub(1);
        match e.done {
            Done::Sheet { slot, url, css } => self.fill(slot, &css, &url, Some(loader)),
            Done::Image { url, image } => match image {
                Some(Raw::Pixels(p)) => self.show(url, Picture::Pixels(p)),
                Some(Raw::Svg(s)) => {
                    self.sources.push((url, s));
                    self.repaint = true;
                }
                None => drop(self.images.insert(url, None)),
            },
            Done::Font { url, data } => {
                if let Some(f) = &self.fonts {
                    f.loaded(&url, data);
                    self.dirty = true;
                }
            }
            Done::Document(_) | Done::FontsLate => return false,
        }
        true
    }

    fn show(&mut self, url: String, picture: Picture) {
        // Układ zmienia tylko obraz o innych proporcjach, niż założyliśmy. Tło nigdy go nie zmienia.
        let real = picture.natural().ratio.unwrap_or(f32::NAN);
        self.dirty |= self.assumed.get(&url).is_some_and(|a| !((a / real - 1.0).abs() <= 0.02));
        self.repaint = true;
        self.images.insert(url, Some(picture));
    }

    /// Czy są już wszystkie style, więc wolno pokazać stronę bez skoku wyglądu.
    pub fn styled(&self) -> bool {
        self.slots.iter().all(|s| s.sheet.is_some())
    }

    pub fn loading(&self) -> bool {
        self.waiting > 0
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Przelicza układ, jeśli coś się zmieniło, i zamawia obrazy, których strona naprawdę używa.
    pub fn update(&mut self, viewport: (f32, f32), fonts: &Fonts, loader: Option<&Loader>) {
        if !self.dirty && !self.repaint {
            return;
        }
        for (url, source) in std::mem::take(&mut self.sources) {
            if let Some(s) = rf_svg::image(&source, fonts, &|u| nested(u, fonts)) {
                self.show(url, Picture::Scene(Rc::new(s)));
            }
        }
        self.repaint = false;
        let own = self.fonts.take().unwrap_or_else(|| fonts.for_page());
        if self.dirty {
            own.set_faces(fonts::faces(self.slots.iter().filter_map(|s| s.sheet.as_deref()), viewport));
        }
        let assumed = RefCell::new(std::mem::take(&mut self.assumed));
        let old = self.view.take().filter(|_| !self.dirty);
        let mut drawings = std::mem::take(&mut self.drawings);
        if old.is_none() {
            drawings.clear();
        }
        let wanted = RefCell::new(Vec::new());
        let doc = &self.doc;
        let image = |src: &str| -> Option<Picture> {
            let u = self.resolve(src)?;
            let key = u.to_string();
            match self.images.get(&key) {
                Some(p) => p.clone(),
                None => {
                    wanted.borrow_mut().push((key, u));
                    None
                }
            }
        };
        let of_node = |n: NodeId| if doc.is_html(n, "img") { image(source(doc, n)?) } else { None };
        let note = |n: NodeId, ratio: f32| {
            if let Some(u) = source(doc, n).and_then(|s| self.resolve(s)) {
                assumed.borrow_mut().insert(u.to_string(), ratio);
            }
        };
        let natural = |n: NodeId| {
            if doc.ns(n) == Some(Ns::Svg) {
                return Some(rf_svg::natural(doc, n));
            }
            note(n, 0.0);
            let attr = |a: &str| doc.attr(n, a).and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok()).filter(|v| *v > 0.0);
            // Dopóki obrazu nie ma, wymiary z atrybutów rezerwują miejsce i strona nie skacze.
            if let Some(p) = of_node(n) {
                return Some(p.natural());
            }
            let size = Some((attr("width")?, attr("height")?));
            size.inspect(|(w, h)| note(n, w / h)).map(|(w, h)| Natural::fixed(w, h))
        };
        // Obraz użyty w `<svg>` jest częścią sceny, więc po pobraniu trzeba ją złożyć od nowa.
        let inner = |src: &str| {
            let u = self.resolve(src)?;
            image(src).or_else(|| {
                assumed.borrow_mut().insert(u.to_string(), 0.0);
                None
            })
        };
        let tree = old.map(|v| v.0).or_else(|| {
            let sheets = self.slots.iter().filter_map(|s| s.sheet.clone()).collect();
            let mut cascade = Cascade::new(sheets, viewport, doc.quirks);
            let state = State::default();
            let tree = rf_layout::layout(doc, &mut cascade, &state, &own, &natural)?;
            let mut svg = rf_svg::Builder::new(doc, &mut cascade, &state, &own, &inner);
            for b in tree.boxes.iter().filter(|b| b.kind == Kind::Replaced) {
                if let Some(n) = b.node.filter(|&n| doc.ns(n) == Some(Ns::Svg)) {
                    let size = (b.w - b.border.h() - b.padding.h(), b.h - b.border.v() - b.padding.v());
                    drawings.insert(n, Rc::new(svg.scene(n, &b.style, size)));
                }
            }
            Some(tree)
        });
        let view = tree.map(|tree| {
            let replaced = |id: Id| {
                let n = tree.boxes[id].node?;
                drawings.get(&n).map(|s| Picture::Scene(s.clone())).or_else(|| of_node(n))
            };
            let list = rf_render::build(&tree, &own, &image, &replaced);
            (tree, list)
        });
        self.view = view;
        self.drawings = drawings;
        self.dirty = false;
        self.assumed = assumed.into_inner();
        for (key, u) in wanted.into_inner() {
            if let Some(l) = loader
                && !self.images.contains_key(&key)
            {
                self.images.insert(key, None);
                self.waiting += 1;
                l.push(self.id, &self.url, Job::Image(u));
            }
        }
        if let Some(l) = loader {
            self.request_fonts(&own, l);
        }
        if !self.loading() {
            own.forget_words();
        }
        self.fonts = Some(own);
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
                    loader.push(self.id, &self.url, Job::Font(u, key.to_string()));
                }
                None => {
                    fonts.loaded(&key, None);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn height(&self) -> f32 {
        self.view.as_ref().map_or(0.0, |v| v.1.height)
    }

    pub fn paint(&self, scroll: f32, scale: f32, fonts: &Fonts, glyphs: &mut Glyphs, frame: &mut Frame) {
        if let Some((tree, list)) = &self.view {
            rf_render::render(list, tree, fonts, glyphs, View { scroll: (0.0, scroll), scale }, frame);
        } else {
            frame.px.clear();
            frame.px.resize(frame.w * frame.h, 0xFFFF_FFFF);
        }
    }

    /// Najgłębszy element pod punktem strony.
    pub fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
        let (tree, _) = self.view.as_ref()?;
        let inside = |bx: f32, by: f32, w: f32, h: f32| x >= bx && x < bx + w && y >= by && y < by + h;
        for b in &tree.boxes {
            for l in b.lines.iter().filter(|l| y >= l.y - 4.0 && y < l.y + l.h + 4.0) {
                for f in l.frags.iter().rev() {
                    if let Frag::Text { owner, x: fx, w, .. } = f
                        && inside(*fx, l.y, *w, l.h)
                        && tree.boxes[*owner].style.visible
                    {
                        return tree.boxes[*owner].node;
                    }
                }
            }
        }
        let solid = |b: &&rf_layout::Box| !matches!(b.kind, Kind::Text(_) | Kind::Inline | Kind::Break) && b.style.visible && b.node.is_some();
        tree.boxes.iter().filter(solid).find(|b| inside(b.x, b.y, b.w, b.h)).and_then(|b| b.node)
    }

    /// Odnośnik, w którym leży element.
    pub fn link(&self, n: NodeId) -> Option<Url> {
        let a = std::iter::successors(Some(n), |&n| self.doc.parent(n)).find(|&n| self.doc.is_html(n, "a") && self.doc.attr(n, "href").is_some())?;
        self.base().join(self.doc.attr(a, "href")?)
    }

    /// Najbliższy identyfikator w górę drzewa.
    pub fn id_of(&self, n: NodeId) -> Option<&str> {
        std::iter::successors(Some(n), |&n| self.doc.parent(n)).find_map(|n| self.doc.attr(n, "id"))
    }

    /// Położenie elementu wskazanego przez `#fragment`.
    pub fn anchor(&self, fragment: &str) -> Option<f32> {
        if fragment.is_empty() {
            return Some(0.0);
        }
        let n = self.doc.descendants(NodeId::ROOT).find(|&n| self.doc.attr(n, "id") == Some(fragment))?;
        let (tree, _) = self.view.as_ref()?;
        // Element śródliniowy nie ma własnego położenia, więc bierzemy najbliższe pudełko.
        std::iter::successors(Some(n), |&n| self.doc.parent(n))
            .find_map(|n| tree.boxes.iter().find(|b| b.node == Some(n) && !matches!(b.kind, Kind::Text(_) | Kind::Inline | Kind::Break)))
            .map(|b| b.y)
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

/// Obraz z adresu `data:` wewnątrz pliku SVG. Sam może być plikiem SVG, ale już bez dalszych obrazów.
fn nested(url: &str, fonts: &Fonts) -> Option<Picture> {
    Some(match embedded(url)? {
        Raw::Pixels(p) => Picture::Pixels(p),
        Raw::Svg(s) => Picture::Scene(Rc::new(rf_svg::image(&s, fonts, &|_| None)?)),
    })
}

/// Adres obrazu. Gdy `src` brakuje, bierzemy pierwszy wariant z `srcset`.
fn source(doc: &Document, n: NodeId) -> Option<&str> {
    let real = |v: &&str| !v.trim().is_empty();
    doc.attr(n, "src").filter(real).or_else(|| doc.attr(n, "srcset")?.split_whitespace().next()).filter(real)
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
