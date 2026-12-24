//! Interfejs przeglądarki. To zwykłe strony HTML, które rysuje ten sam silnik.

use rf_engine::{Page, escape, urlencode};
use rf_net::{Url, date};

/// Wysokość paska z adresem i paska kart.
pub const BAR: f32 = 48.0;
pub const TABS: f32 = 38.0;

const COLORS: &str = "* { box-sizing: border-box; user-select: none } body { margin: 0; font: 14px system-ui; color: #24221f; background: #fff }";

const CSS: &str = "
body { background: #f6f5f3 }
#tabs { height: 38px; display: flex; align-items: flex-end; gap: 2px; padding: 0 12px; background: #e9e6e1 }
.t { flex: 0 1 220px; min-width: 0; height: 32px; display: flex; align-items: center; gap: 4px; padding: 0 6px 0 12px; border-radius: 9px 9px 0 0; color: #5d5850 }
.t:hover { background: #f0eeea }
.t.on { background: #f6f5f3; color: #24221f }
.name { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; font-size: 13px }
.x { flex: none; width: 20px; height: 20px; border-radius: 6px; text-align: center; line-height: 19px; color: #8b867e }
.x:hover { background: #dcd8d1; color: #24221f }
#bar { height: 48px; display: flex; align-items: center; gap: 4px; padding: 0 12px; border-bottom: 1px solid #dcd9d4 }
.b { flex: none; width: 34px; height: 34px; border-radius: 9px; display: flex; align-items: center; justify-content: center; font-size: 18px }
.b:hover { background: #e6e3de }
.b:active { background: #dcd8d1 }
.b.off { color: #bdb8b0; background: none }
#tabs .b { height: 28px; width: 28px; margin-bottom: 2px }
#address { flex: 1; min-width: 0; display: flex; position: relative; margin: 0 6px }
#field { flex: 1; min-width: 0; height: 34px; border-radius: 10px; background: #fff; border: 1px solid #dcd9d4; padding: 0 12px; font: 14px system-ui; color: #24221f }
div#field { line-height: 32px; padding-right: 38px; overflow: hidden; white-space: pre; cursor: text }
input#field { border: 2px solid #1f7a4d; padding: 0 11px; outline: none; user-select: auto }
#star { position: absolute; right: 3px; top: 3px; width: 28px; height: 28px; border-radius: 8px; display: flex; align-items: center; justify-content: center }
#star:hover { background: #eceae6 }
#files { position: relative }
#all { position: absolute; left: 6px; right: 6px; bottom: 2px; height: 3px; border-radius: 2px; background: #dcd8d1; overflow: hidden }
#part { height: 3px; background: #1f7a4d }
.dim { color: #8b867e }
#zoom { flex: none; height: 26px; line-height: 26px; padding: 0 9px; border-radius: 8px; font-size: 12px; background: #e6e3de }
#load { position: absolute; left: 0; bottom: 0; height: 2px; width: 35%; background: #1f7a4d }
";

pub struct Look<'a> {
    pub url: &'a str,
    /// Czy pisze się w pasku adresu.
    pub typing: bool,
    pub back: bool,
    pub forward: bool,
    pub loading: bool,
    pub zoom: f32,
    /// Czy strona jest w zakładkach. Pusta karta nie ma gwiazdki.
    pub marked: Option<bool>,
    /// Czy coś pobrano, a w trakcie pobierania jaka część już jest.
    pub files: Option<Option<f32>>,
    /// Numery i tytuły kart oraz pozycja bieżącej.
    pub tabs: Vec<(u64, &'a str)>,
    pub at: usize,
}

const MENU: &str = "<svg width=18 height=18 viewBox='0 0 18 18' fill=none stroke=currentColor stroke-width=1.6 stroke-linecap=round><path d='M3 5h12M3 9h12M3 13h12'/></svg>";

const FILES: &str = "<svg width=18 height=18 viewBox='0 0 18 18' fill=none stroke=currentColor stroke-width=1.6 stroke-linecap=round stroke-linejoin=round><path d='M9 3v8M5.5 7.8L9 11.3l3.5-3.5M3.5 14.5h11'/></svg>";

/// Gwiazdka zakładki, pusta albo pełna.
fn star(on: bool) -> String {
    let (fill, stroke) = if on { ("#1f7a4d", "#1f7a4d") } else { ("none", "#8b867e") };
    format!("<svg width=16 height=16 viewBox='0 0 16 16' fill='{fill}' stroke='{stroke}' stroke-width=1.3 stroke-linejoin=round><path d='M8 1.6l1.95 4.1 4.45.6-3.25 3.1.8 4.45L8 11.7l-3.95 2.15.8-4.45L1.6 6.3l4.45-.6z'/></svg>")
}

pub fn bar(l: &Look) -> String {
    let button = |id: &str, sign: &str, on: bool| format!("<div class='b{}' id={id}>{sign}</div>", if on { "" } else { " off" });
    let plus = button("new", "+", true);
    // Jedna karta nie potrzebuje paska kart, więc strona dostaje jego miejsce.
    let tabs = if l.tabs.len() > 1 {
        let tab = |(i, (id, title)): (usize, &(u64, &str))| {
            let on = if i == l.at { " on" } else { "" };
            format!("<div class='t{on}' id=t{id}><div class=name>{}</div><div class=x id=x{id}>×</div></div>", escape(title))
        };
        format!("<div id=tabs>{}{plus}</div>", l.tabs.iter().enumerate().map(tab).collect::<String>())
    } else {
        String::new()
    };
    let field = if l.typing {
        format!("<input id=field value='{}'>", escape(l.url))
    } else {
        // Poza edycją wyróżniamy nazwę serwera, bo to ona mówi, gdzie jesteśmy.
        let host = Url::parse(l.url).filter(Url::is_http).map(|u| u.authority());
        let text = match host.as_ref().and_then(|h| l.url.split_once(h.as_str()).map(|(a, b)| (a, h, b))) {
            Some((a, h, b)) => format!("<span class=dim>{}</span>{}<span class=dim>{}</span>", escape(a), escape(h), escape(b)),
            None if l.url.is_empty() => "<span class=dim>Wpisz adres lub szukaj</span>".into(),
            None => escape(l.url),
        };
        let star = l.marked.map(|on| format!("<div id=star>{}</div>", star(on))).unwrap_or_default();
        format!("<div id=field>{text}</div>{star}")
    };
    let files = l.files.map(|part| {
        let done = part.map(|p| format!("<div id=all><div id=part style='width:{:.0}%'></div></div>", p * 100.0)).unwrap_or_default();
        button("files", &format!("{FILES}{done}"), true)
    }).unwrap_or_default();
    format!(
        "<!doctype html><style>{COLORS}{CSS}</style><body>{tabs}<div id=bar>{}{}{}<div id=address>{field}</div>{}{}{}</div>{}",
        button("back", "←", l.back),
        button("forward", "→", l.forward),
        button("reload", if l.loading { "×" } else { "↻" }, true),
        if l.zoom == 1.0 { String::new() } else { format!("<div id=zoom>{:.0}%</div>", l.zoom * 100.0) },
        files + &button("books", MENU, true),
        if l.tabs.len() > 1 { "" } else { &plus },
        if l.loading { "<div id=load></div>" } else { "" }
    )
}

/// Pasek szukania na stronie.
pub fn find(text: &str, (at, all): (usize, usize)) -> String {
    let count = if text.is_empty() { String::new() } else if all == 0 { "brak".into() } else { format!("{at} z {all}") };
    format!(
        "<!doctype html><style>{COLORS}
        body {{ height: 46px; border: 1px solid #dcd9d4; border-top: 0; display: flex; align-items: center; gap: 2px; padding: 0 6px 0 8px }}
        #query {{ flex: 1; min-width: 0; height: 30px; border: 1px solid #dcd9d4; border-radius: 8px; padding: 0 9px; font: 14px system-ui; outline: none; user-select: auto }}
        #query:focus {{ border-color: #1f7a4d }}
        #count {{ flex: none; width: 74px; text-align: right; padding-right: 6px; font-size: 12px; color: {} }}
        .b {{ flex: none; width: 28px; height: 28px; border-radius: 7px; text-align: center; line-height: 27px }} .b:hover {{ background: #e6e3de }}
        </style><body><input id=query value='{}'><div id=count>{count}</div><div class=b id=prev>↑</div><div class=b id=next>↓</div><div class=b id=close>×</div>",
        if all == 0 { "#b3361e" } else { "#8b867e" },
        escape(text)
    )
}

/// Krótki napis nad stroną: adres odnośnika albo komunikat.
pub fn bubble(text: &str) -> String {
    format!("<!doctype html><style>{COLORS} body {{ height: 26px; line-height: 24px; padding: 0 9px; border: 1px solid #dcd9d4; background: #f6f5f3; font-size: 12px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis }}</style><body>{}", escape(text))
}

/// Wysokość pozycji rozwijanej listy.
pub const ROW: f32 = 28.0;

/// Rozwinięta lista pola `<select>`.
pub fn list(items: &[rf_engine::Item]) -> String {
    let row = |(i, o): (usize, &rf_engine::Item)| {
        let class = if o.group { "g" } else if o.disabled { "d" } else if o.chosen { "on" } else { "" };
        format!("<div id=o{i} class='o {class}'>{}</div>", escape(&o.label))
    };
    format!(
        "<!doctype html><style>{COLORS} html {{ border: 1px solid #c9c4bc }}
        .o {{ height: 28px; line-height: 28px; padding: 0 10px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis }}
        .o:hover {{ background: #eceae6 }} .o.on {{ background: #1f7a4d; color: #fff }}
        .o.d {{ color: #a9a49b; background: none }} .o.g {{ font-weight: 600; background: none }}
        </style><body>{}",
        items.iter().enumerate().map(row).collect::<String>()
    )
}

/// Wiersz podpowiedzi albo panelu.
#[derive(Default)]
pub struct Row<'a> {
    /// Nagłówek nad wierszem.
    pub head: &'a str,
    pub title: &'a str,
    pub under: &'a str,
    pub side: &'a str,
    pub star: bool,
    /// Postęp pobierania od 0 do 1.
    pub part: Option<f32>,
    /// Czy wiersz da się usunąć.
    pub close: bool,
}

/// Wysokość podpowiedzi.
pub const LINE: f32 = 34.0;

const ROWS: &str = "
.o { display: flex; align-items: center; gap: 8px; min-height: 34px; padding: 0 10px; border-radius: 8px }
.o:hover { background: #f0eeea } .o.on { background: #dfeee6 }
.main { flex: 1; min-width: 0 }
.n, .u { overflow: hidden; white-space: nowrap; text-overflow: ellipsis }
.u { font-size: 12px; color: #8b867e; line-height: 16px }
.v { flex: none; font-size: 12px; color: #8b867e; max-width: 50%; overflow: hidden; white-space: nowrap; text-overflow: ellipsis }
.x { flex: none; width: 24px; height: 24px; border-radius: 6px; text-align: center; line-height: 23px; color: #8b867e }
.x:hover { background: #dcd8d1; color: #24221f }
.p { height: 4px; margin: 4px 0 2px; border-radius: 2px; background: #e6e3de; overflow: hidden } .q { height: 4px; background: #1f7a4d }
.h { padding: 12px 10px 4px; font-size: 12px; font-weight: 600; color: #5d5850 }
";

fn rows(list: &[Row]) -> String {
    let row = |(i, r): (usize, &Row)| {
        let head = if r.head.is_empty() { String::new() } else { format!("<div class=h>{}</div>", escape(r.head)) };
        let under = if r.under.is_empty() { String::new() } else { format!("<div class=u>{}</div>", escape(r.under)) };
        let side = if r.side.is_empty() { String::new() } else { format!("<div class=v>{}</div>", escape(r.side)) };
        format!(
            "{head}<div class=o id=o{i}><div class=main><div class=n>{}</div>{under}{}</div>{side}{}{}</div>",
            escape(r.title),
            r.part.map(|p| format!("<div class=p><div class=q style='width:{:.0}%'></div></div>", p * 100.0)).unwrap_or_default(),
            if r.star { star(true) } else { String::new() },
            if r.close { format!("<div class=x id=x{i}>×</div>") } else { String::new() }
        )
    };
    list.iter().enumerate().map(row).collect()
}

/// Podpowiedzi pod paskiem adresu.
pub fn hints(list: &[Row]) -> String {
    format!("<!doctype html><style>{COLORS}{ROWS} html {{ border: 1px solid #c9c4bc }} body {{ padding: 3px }}</style><body>{}", rows(list))
}

/// Panel z częściami `names`. `foot` to przyciski na dole: identyfikator, napis i pytanie przed wykonaniem.
pub fn panel(names: &[&str], at: usize, query: &str, list: &[Row], empty: &str, foot: &[(&str, &str, &str)], armed: Option<&str>) -> String {
    let tab = |(i, n): (usize, &&str)| format!("<button class='s{}' id=s{i}>{n}</button>", if i == at { " on" } else { "" });
    let button = |(id, name, ask): &(&str, &str, &str)| if armed == Some(id) { format!("<button class='f sure' id={id}>{ask}</button>") } else { format!("<button class=f id={id}>{name}</button>") };
    let body = if list.is_empty() { format!("<div id=none>{empty}</div>") } else { rows(list) };
    let foot: String = foot.iter().map(button).collect();
    format!(
        "<!doctype html><style>{COLORS}{ROWS} html {{ border: 1px solid #c9c4bc }}
        body {{ height: calc(100vh - 2px); display: flex; flex-direction: column }}
        button {{ font: 13px system-ui; border: 0; border-radius: 8px; background: none; color: #5d5850; height: 30px; padding: 0 12px }}
        button:hover {{ background: #eceae6 }} button:focus-visible {{ outline: 2px solid #1f7a4d; outline-offset: -2px }}
        #names {{ flex: none; display: flex; gap: 4px; padding: 8px 8px 0 }} .s.on {{ background: #e6e3de; color: #24221f; font-weight: 600 }}
        #query {{ flex: none; margin: 8px; height: 32px; border: 1px solid #dcd9d4; border-radius: 8px; padding: 0 10px; font: 14px system-ui; outline: none; user-select: auto }}
        #query:focus {{ border-color: #1f7a4d }}
        #rows {{ flex: 1; min-height: 0; overflow-y: auto; padding: 0 8px 8px }} .o {{ min-height: 46px }}
        #none {{ padding: 24px 10px; color: #8b867e; line-height: 20px }}
        #foot {{ flex: none; display: flex; gap: 4px; padding: 6px 8px; border-top: 1px solid #dcd9d4 }} .sure {{ background: #f6e4e1; color: #b3361e }}
        </style><body><div id=names>{}</div><input id=query placeholder=Szukaj value='{}'><div id=rows>{body}</div>{}",
        names.iter().enumerate().map(tab).collect::<String>(),
        escape(query),
        if foot.is_empty() { String::new() } else { format!("<div id=foot>{foot}</div>") }
    )
}

/// Nazwa dnia liczonego od początku 1970 roku.
pub fn day(day: i64, today: i64) -> String {
    const MONTHS: [&str; 12] = ["stycznia", "lutego", "marca", "kwietnia", "maja", "czerwca", "lipca", "sierpnia", "września", "października", "listopada", "grudnia"];
    let (y, m, d) = date::civil(day);
    match today - day {
        0 => "Dzisiaj".into(),
        1 => "Wczoraj".into(),
        _ => format!("{d} {} {y}", MONTHS[m as usize - 1]),
    }
}

/// Rozmiar pliku w jednostkach dziesiętnych.
pub fn size(bytes: u64) -> String {
    let (mut v, mut unit) = (bytes as f64, "B");
    for next in ["kB", "MB", "GB", "TB"] {
        if v < 999.5 {
            break;
        }
        (v, unit) = (v / 1000.0, next);
    }
    if unit == "B" || v >= 99.95 { format!("{v:.0} {unit}") } else { format!("{v:.1} {unit}").replace('.', ",") }
}

/// Strona interfejsu z gotowego HTML.
pub fn page(html: &str) -> Page {
    Page::from_html(Url::parse("about:ui").expect("stały adres"), html)
}

/// Zamienia wpisany tekst na adres albo wyszukiwanie.
pub fn address(s: &str) -> Option<Url> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(u) = Url::parse(s).filter(|u| u.is_http() || matches!(u.scheme.as_str(), "file" | "data")) {
        return Some(u);
    }
    if s.starts_with('/') {
        return Url::parse(&format!("file://{s}"));
    }
    let host = s.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host.split(':').next().unwrap_or_default();
    if !s.contains(' ') && (name == "localhost" || name.contains('.') && !name.starts_with('.') && !name.ends_with('.')) {
        let local = name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok();
        return Url::parse(&format!("{}://{s}", if local { "http" } else { "https" }));
    }
    let mut query = String::from("https://html.duckduckgo.com/html/?q=");
    urlencode(s, &mut query);
    Url::parse(&query)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpisany_tekst() {
        for (text, want) in [
            ("example.com/a", "https://example.com/a"),
            ("localhost:3000", "http://localhost:3000/"),
            ("http://x.pl", "http://x.pl/"),
            ("żółw morski", "https://html.duckduckgo.com/html/?q=%C5%BC%C3%B3%C5%82w+morski"),
            ("rust", "https://html.duckduckgo.com/html/?q=rust"),
            ("/tmp/a.html", "file:///tmp/a.html"),
        ] {
            assert_eq!(address(text).unwrap().to_string(), want);
        }
    }
}
