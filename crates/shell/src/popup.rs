//! Okienka nad stroną: lista pola `<select>`, podpowiedzi adresu i panel z zakładkami i historią.
//! Naraz otwarte jest najwyżej jedno.

use crate::{
    browser::{Browser, Focus, Overlay, Want},
    store::{Hint, Site, short},
    system,
    ui::{self, Row},
};
use rf_engine::{Download, Item, Key, NodeId, Rect, Request, State};
use rf_net::{Url, date};
use rf_text::Spec;
use std::sync::Arc;

/// Tyle wierszy pokazuje panel. Dalsze znajduje się szukaniem.
const ROWS: usize = 300;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Section {
    Marks,
    History,
    Files,
}

pub const SECTIONS: [(Section, &str); 3] = [(Section::Marks, "Zakładki"), (Section::History, "Historia"), (Section::Files, "Pobrane")];

pub enum Kind {
    Select { select: NodeId, options: Vec<Item> },
    Hints(Vec<Hint>),
    Panel { section: Section, sites: Vec<Site>, armed: Option<String> },
    Files(Vec<Arc<Download>>),
}

pub struct Popup {
    kind: Kind,
    /// Pozycja wskazana klawiaturą i liczba wszystkich.
    at: Option<usize>,
    count: usize,
}

impl Popup {
    /// Czy okienko ma własne pole, w którym się pisze.
    pub fn types(&self) -> bool {
        matches!(self.kind, Kind::Panel { .. } | Kind::Files(_))
    }

    pub fn is_select(&self) -> bool {
        matches!(self.kind, Kind::Select { .. })
    }

    pub fn is_hints(&self) -> bool {
        matches!(self.kind, Kind::Hints(_))
    }

    /// Czy da się wskazać pozycję `i`.
    fn free(&self, i: usize) -> bool {
        i < self.count && !matches!(&self.kind, Kind::Select { options, .. } if options[i].disabled)
    }
}

impl Browser {
    fn show_popup(&mut self, kind: Kind, count: usize, html: String, rect: Rect) {
        Overlay::show(&mut self.list, html, rect);
        self.popup = Some(Popup { kind, at: None, count });
        self.stale[0] = true;
    }

    pub fn close_list(&mut self) {
        if self.popup.take().is_some() {
            self.list = None;
            self.store.rest();
            self.stale[0] = true;
        }
    }

    fn point_at(&mut self, to: Option<usize>) {
        let (Some(p), Some(o)) = (&mut self.popup, &mut self.list) else { return };
        if let Some(old) = p.at {
            o.page.set_class(&format!("o{old}"), "o", false);
        }
        if let Some(new) = to {
            o.page.set_class(&format!("o{new}"), "o on", true);
        }
        p.at = to;
        self.stale[0] = true;
    }

    /// Klawisz, który przenosi wskazanie po pozycjach.
    fn step_key(&mut self, key: &Key) -> bool {
        let Some(p) = &self.popup else { return false };
        let (next, n) = (p.at.map_or(0, |a| a + 1), p.count);
        let free = |i: &usize| p.free(*i);
        let back = 0..p.at.unwrap_or(0);
        let to = match key {
            Key::Down => (next..n).find(free),
            Key::Up => back.rev().find(free),
            Key::PageDown => (next..n).filter(free).take(10).last(),
            Key::PageUp => back.rev().filter(free).take(10).last(),
            Key::Home if p.is_select() => (0..n).find(free),
            Key::End if p.is_select() => (0..n).rev().find(free),
            _ => return false,
        };
        match to {
            None if *key == Key::Up && p.is_hints() => self.point_at(None),
            None => {}
            to => self.point_at(to),
        }
        true
    }

    /// Klawisz przy otwartym okienku. `false` oznacza, że ma go dostać ktoś inny.
    pub fn popup_key(&mut self, key: &Key) -> bool {
        let Some(p) = &self.popup else { return false };
        if p.is_select() {
            self.select_key(key);
            return true;
        }
        if self.step_key(key) {
            return true;
        }
        let Some(p) = &self.popup else { return false };
        let shift = self.mods.shift;
        match key {
            Key::Delete if shift && p.at.is_some() => self.remove(p.at.unwrap_or(0)),
            Key::Enter if p.is_hints() => {
                let Some(i) = p.at else { return false };
                self.choose_row(i, self.mods.alt, true);
            }
            _ if p.is_hints() => return false,
            Key::Escape => self.close_list(),
            Key::Enter => {
                let own = self.list.as_ref().and_then(|l| l.page.focus().and_then(|(n, _)| l.page.id_of(n)).map(str::to_owned));
                match (own, p.at) {
                    (Some(id), _) if id != "query" => self.popup_click(&id, false),
                    (_, Some(i)) => self.choose_row(i, self.mods.ctrl, !self.mods.ctrl),
                    // Enter bez wskazania bierze jedyny wynik.
                    _ if p.count == 1 => self.choose_row(0, self.mods.ctrl, !self.mods.ctrl),
                    _ => {}
                }
            }
            _ => {
                let mods = self.mods;
                if let Some(l) = &mut self.list {
                    l.page.key(key, mods);
                }
                self.typed_popup();
            }
        }
        true
    }

    /// Kliknięcie elementu okienka.
    pub fn popup_click(&mut self, id: &str, middle: bool) {
        let number = |c: char| id.strip_prefix(c).and_then(|i| i.parse::<usize>().ok());
        let apart = middle || self.mods.ctrl;
        if let Some(i) = number('o') {
            return self.choose_row(i, apart, !apart);
        }
        if let Some(i) = number('x') {
            return self.remove(i);
        }
        if let Some((s, _)) = number('s').and_then(|i| SECTIONS.get(i)) {
            return self.open_panel(*s);
        }
        let Some(Popup { kind: Kind::Panel { armed, .. }, .. }) = &mut self.popup else { return };
        // Nieodwracalne działanie wymaga drugiego kliknięcia.
        if armed.as_deref() != Some(id) {
            *armed = Some(id.to_owned());
        } else {
            *armed = None;
            match id {
                "wipe" => self.store.wipe_history(),
                "cookies" => self.loader.client().wipe_cookies(),
                _ => {}
            }
        }
        self.refresh_panel();
    }

    /// Pole okienka mogło się zmienić.
    pub fn typed_popup(&mut self) {
        self.stale[0] = true;
        self.refresh_panel();
    }

    /// Wybiera pozycję: w bieżącej karcie albo w nowej, na wierzchu lub w tle.
    fn choose_row(&mut self, i: usize, apart: bool, show: bool) {
        let url = match self.popup.as_ref().filter(|p| p.free(i)).map(|p| &p.kind) {
            Some(Kind::Select { select, options }) => {
                let (select, option) = (*select, options[i].node);
                self.close_list();
                if let Some(page) = self.page_mut() {
                    page.pick(select, option);
                }
                return;
            }
            Some(Kind::Hints(list)) => &list[i].url,
            Some(Kind::Panel { sites, .. }) => &sites[i].url,
            Some(Kind::Files(list)) => {
                // Plików nie otwieramy: pobrany program mógłby się wtedy uruchomić.
                if let Some(p) = list[i].path() {
                    self.wants.push(Want::Copy(p.to_string_lossy().into_owned()));
                    self.say("Skopiowano ścieżkę do pliku".into());
                }
                return;
            }
            None => return,
        };
        let Some(url) = Url::parse(url) else { return };
        let request = Request::from(url);
        if apart {
            self.new_tab(Some(request), show);
        } else {
            self.close_list();
            self.open(request);
        }
    }

    /// Usuwa pozycję z historii albo z zakładek.
    fn remove(&mut self, i: usize) {
        let Some(p) = self.popup.as_ref().filter(|p| i < p.count) else { return };
        let at = p.at;
        match &p.kind {
            Kind::Hints(list) if !list[i].marked => {
                let url = list[i].url.clone();
                self.store.forget(&url);
                self.refresh_hints();
            }
            Kind::Panel { section, sites, .. } => {
                let (section, url) = (*section, sites[i].url.clone());
                if section == Section::Marks { self.store.mark(&url, None) } else { self.store.forget(&url) }
                self.stale[1] = true;
                self.refresh_panel();
            }
            Kind::Files(list) => {
                let d = list[i].clone();
                // Trwające pobieranie najpierw się przerywa, a dopiero następne kliknięcie zabiera je z listy.
                if d.is_running() { d.cancel() } else { self.files.retain(|f| !Arc::ptr_eq(f, &d)) }
                self.stale[1] = true;
                self.refresh_panel();
            }
            _ => return,
        }
        // Wskazanie zostaje w tym samym miejscu, żeby dało się usunąć kilka pozycji z rzędu.
        if let Some(at) = at
            && let Some(p) = self.popup.as_ref().filter(|p| p.count > 0)
        {
            self.point_at(Some(at.min(p.count - 1)));
        }
    }

    // --- Lista pola `<select>` ---

    pub fn open_list(&mut self, select: NodeId) {
        let (top, zoom, size) = (self.top(), self.tab().zoom, self.size);
        let Some(p) = self.page() else { return };
        let (options, Some(r)) = p.popup(select) else { return };
        if options.is_empty() {
            return;
        }
        let r = Rect { x0: r.x0 * zoom, x1: r.x1 * zoom, y0: r.y0 * zoom + top, y1: r.y1 * zoom + top };
        let spec = Spec { families: &["system-ui".into()], size: 14.0, weight: 600, italic: false, ..Spec::default() };
        let wide = options.iter().map(|o| self.fonts.width(&o.label, &spec)).fold(0.0, f32::max) + 34.0;
        let w = wide.max(r.w()).min(size.0);
        let full = options.len() as f32 * ui::ROW + 2.0;
        let (below, above) = (size.1 - r.y1 - 4.0, r.y0 - top - 4.0);
        // Lista zostaje nad stroną: nie zasłania paska przeglądarki.
        let up = below < full && above > below;
        let h = full.min(if up { above } else { below }).min(420.0).max(ui::ROW + 2.0);
        let y = if up { r.y0 - h } else { r.y1.min(size.1 - h) }.max(top);
        let at = options.iter().position(|o| o.chosen).unwrap_or(0);
        let html = ui::list(&options);
        let count = options.len();
        self.show_popup(Kind::Select { select, options }, count, html, Rect::new(r.x0.clamp(0.0, size.0 - w), y, w, h));
        self.point_at(Some(at));
    }

    fn select_key(&mut self, key: &Key) {
        if self.step_key(key) {
            return;
        }
        let Some(p) = &self.popup else { return };
        let Kind::Select { options, .. } = &p.kind else { return };
        let (at, n) = (p.at.unwrap_or(0), p.count);
        match key {
            Key::Escape => self.close_list(),
            Key::Enter | Key::Tab => self.choose_row(at, false, true),
            Key::Text(t) if t == " " => self.choose_row(at, false, true),
            Key::Text(t) => {
                let t = t.to_lowercase();
                let to = (at + 1..n).chain(0..at).find(|&i| p.free(i) && options[i].label.to_lowercase().starts_with(&t));
                if to.is_some() {
                    self.point_at(to);
                }
            }
            _ => {}
        }
    }

    // --- Podpowiedzi adresu ---

    /// Pokazuje strony pasujące do tekstu w pasku adresu.
    pub fn refresh_hints(&mut self) {
        let Some(b) = self.bar.as_ref().filter(|_| self.focus == Focus::Field) else { return };
        let text = b.page.text_in("field");
        let rect = b.page.by_id("address").and_then(|n| b.page.window_rect(n));
        let list = self.store.hints(&text);
        let (Some(r), false) = (rect, list.is_empty()) else {
            // Historia zostaje w pamięci do wyjścia z pola, bo zaraz przyda się znowu.
            if self.popup.take().is_some() {
                self.list = None;
                self.stale[0] = true;
            }
            return;
        };
        let rows: Vec<Row> = list.iter().map(|h| Row { title: if h.title.is_empty() { short(&h.url) } else { &h.title }, side: short(&h.url), star: h.marked, ..Row::default() }).collect();
        let h = (rows.len() as f32 * ui::LINE + 8.0).min(self.size.1 - r.y1);
        let html = ui::hints(&rows);
        let count = list.len();
        self.show_popup(Kind::Hints(list), count, html, Rect::new(r.x0, r.y1 + 2.0, r.w(), h));
    }

    // --- Panel ---

    /// Otwiera panel na wybranej części, a otwarty już na niej zamyka.
    pub fn toggle_panel(&mut self, to: Section) {
        let now = match self.popup.as_ref().map(|p| &p.kind) {
            Some(Kind::Panel { section, .. }) => Some(*section),
            Some(Kind::Files(_)) => Some(Section::Files),
            _ => None,
        };
        if now == Some(to) {
            return self.close_list();
        }
        self.open_panel(to);
    }

    fn open_panel(&mut self, section: Section) {
        self.close_list();
        if self.focus == Focus::Field {
            self.set_focus(Focus::Page);
        }
        if section == Section::Marks {
            self.store.refresh_marks();
        }
        let kind = if section == Section::Files { Kind::Files(vec![]) } else { Kind::Panel { section, sites: vec![], armed: None } };
        self.popup = Some(Popup { kind, at: None, count: 0 });
        self.refresh_panel();
        if let Some(l) = &mut self.list {
            l.page.focus_on("query");
        }
    }

    pub fn refresh_panel(&mut self) {
        let at = self.popup.as_ref().and_then(|p| p.at);
        let (section, armed) = match self.popup.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Panel { section, armed, .. }) => (*section, armed.take()),
            Some(Kind::Files(_)) => (Section::Files, None),
            _ => return,
        };
        let query = self.list.as_ref().map(|l| l.page.text_in("query")).unwrap_or_default();
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let fits = |s: &&Site| {
            let text = format!("{} {}", s.url, s.title).to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        if section == Section::Files {
            let files: Vec<_> = self.files.iter().filter(|d| words.iter().all(|w| d.name().to_lowercase().contains(w))).cloned().collect();
            let lines: Vec<_> = files.iter().map(|d| describe(d)).collect();
            let rows: Vec<Row> = lines.iter().map(|(title, under, part)| Row { title, under, part: *part, close: true, ..Row::default() }).collect();
            let empty = if words.is_empty() { "Od uruchomienia programu nic nie pobrano." } else { "Nic nie pasuje." };
            self.show_panel(section, &query, &rows, empty, &[], None, Kind::Files(files.clone()));
            // Lista odświeża się w trakcie pobierania, więc wskazanie musi zostać.
            return self.point_at(at.filter(|&i| i < files.len()));
        }
        let sites: Vec<Site> = match section {
            Section::Marks => self.store.marks().iter().rev().filter(fits).take(ROWS).cloned().collect(),
            _ => self.store.past().iter().filter(fits).take(ROWS).cloned().collect(),
        };
        let now = date::now() as i64;
        let local = |t: u64| t as i64 + system::time_offset(t as i64);
        let today = local(now as u64).div_euclid(86_400);
        let mut last = None;
        let labels: Vec<(String, String)> = sites
            .iter()
            .map(|s| {
                if section == Section::Marks {
                    return Default::default();
                }
                let t = local(s.time);
                let day = t.div_euclid(86_400);
                let head = if last.replace(day) == Some(day) { String::new() } else { ui::day(day, today) };
                (head, format!("{:02}:{:02}", t.rem_euclid(86_400) / 3600, t.rem_euclid(3600) / 60))
            })
            .collect();
        let rows: Vec<Row> = sites
            .iter()
            .zip(&labels)
            .map(|(s, (head, time))| Row { head, title: if s.title.is_empty() { short(&s.url) } else { &s.title }, under: short(&s.url), side: time, close: true, ..Row::default() })
            .collect();
        let empty = match (section, words.is_empty()) {
            (_, false) => "Nic nie pasuje.",
            (Section::Marks, _) => "Nie ma jeszcze zakładek. Dodaje je gwiazdka w pasku adresu albo Ctrl+D.",
            _ => "Historia jest pusta.",
        };
        let foot: &[(&str, &str, &str)] = match section {
            Section::Marks => &[],
            _ => &[("wipe", "Wyczyść historię", "Usunąć całą historię?"), ("cookies", "Usuń ciasteczka", "Wylogować ze wszystkich stron?")],
        };
        let kind = Kind::Panel { section, sites: sites.clone(), armed: armed.clone() };
        self.show_panel(section, &query, &rows, empty, foot, armed.as_deref(), kind);
    }

    #[allow(clippy::too_many_arguments)]
    fn show_panel(&mut self, section: Section, query: &str, rows: &[Row], empty: &str, foot: &[(&str, &str, &str)], armed: Option<&str>, kind: Kind) {
        let names: Vec<&str> = SECTIONS.iter().map(|s| s.1).collect();
        let at = SECTIONS.iter().position(|s| s.0 == section).unwrap_or(0);
        let html = ui::panel(&names, at, query, rows, empty, foot, armed);
        let (top, size) = (self.top(), self.size);
        let w = 440.0f32.min(size.0);
        let rect = Rect::new((size.0 - w - 12.0).max(0.0), top, w, (size.1 - top - 12.0).clamp(1.0, 600.0));
        self.show_popup(kind, rows.len(), html, rect);
    }
}

/// Nazwa pobranego pliku, jego stan słowami i postęp.
fn describe(d: &Download) -> (String, String, Option<f32>) {
    let host = d.url.host.clone();
    let from = if host.is_empty() { String::new() } else { format!(" · {host}") };
    let (got, total) = d.progress();
    let (text, part) = match (d.state(), total) {
        (State::Running, Some(t)) => (format!("{} z {}", ui::size(got), ui::size(t)), Some(got as f32 / t.max(1) as f32)),
        (State::Running, None) => (ui::size(got), Some(0.35)),
        (State::Done, _) => (ui::size(got), None),
        (State::Cancelled, _) => ("Przerwane".into(), None),
        (State::Failed(e), _) => (format!("Nie udało się: {e}"), None),
    };
    (d.name(), text + &from, part.map(|p| p.min(1.0)))
}
