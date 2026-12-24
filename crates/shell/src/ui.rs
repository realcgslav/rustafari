//! Interfejs przeglądarki. To zwykłe strony HTML, które rysuje ten sam silnik.

use rf_engine::{Page, escape, urlencode};
use rf_net::Url;

/// Wysokość paska z adresem i paska kart.
pub const BAR: f32 = 48.0;
pub const TABS: f32 = 38.0;

const COLORS: &str = "* { box-sizing: border-box; user-select: none } body { margin: 0; font: 14px system-ui; color: #24221f; background: #fff }";

/// Closes the window. It reaches into the corner, so a maximized window closes without aiming.
const QUIT: &str = "<div id=quit><div><svg width=10 height=10 viewBox='0 0 10 10' fill=none stroke=currentColor stroke-width=1.5 stroke-linecap=round><path d='M1 1l8 8M9 1l-8 8'/></svg></div></div>";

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
#quit { flex: none; align-self: stretch; width: 44px; margin: 0 -12px 0 auto; display: flex; align-items: center; justify-content: center; color: #5d5850 }
#quit div { width: 28px; height: 28px; border-radius: 14px; display: flex; align-items: center; justify-content: center; background: #e6e3de }
#tabs #quit div { background: #dcd8d1 }
#quit:hover div, #tabs #quit:hover div { background: #c0392b; color: #fff }
.b:hover { background: #e6e3de }
.b:active { background: #dcd8d1 }
.b.off { color: #bdb8b0; background: none }
#tabs .b { height: 28px; width: 28px; margin-bottom: 2px }
#field { flex: 1; min-width: 0; height: 34px; margin: 0 6px; border-radius: 10px; background: #fff; border: 1px solid #dcd9d4; padding: 0 12px; font: 14px system-ui; color: #24221f }
.url { min-width: 0; overflow: hidden }
.title { flex: 1 1 0; min-width: 0; padding-left: 24px; text-align: right; overflow: hidden; text-overflow: ellipsis; color: #8b867e; font-size: 13px }
div#field { display: flex; line-height: 32px; overflow: hidden; white-space: pre; cursor: text }
input#field { border: 2px solid #1f7a4d; padding: 0 11px; outline: none; user-select: auto }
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
    /// Numery i tytuły kart oraz pozycja bieżącej.
    pub tabs: Vec<(u64, &'a str)>,
    pub at: usize,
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
        format!("<div id=tabs>{}{plus}{QUIT}</div>", l.tabs.iter().enumerate().map(tab).collect::<String>())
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
        // With a single tab there is no tab strip, so the page's title gets the room the address leaves.
        let title = match l.tabs[..] {
            [(_, title)] if !l.url.is_empty() && title != l.url => format!("<div class=title>{}</div>", escape(title)),
            _ => String::new(),
        };
        format!("<div id=field><div class=url>{text}</div>{title}</div>")
    };
    format!(
        "<!doctype html><style>{COLORS}{CSS}</style><body>{tabs}<div id=bar>{}{}{}{field}{}{}{}</div>{}",
        button("back", "←", l.back),
        button("forward", "→", l.forward),
        button("reload", if l.loading { "×" } else { "↻" }, true),
        if l.zoom == 1.0 { String::new() } else { format!("<div id=zoom>{:.0}%</div>", l.zoom * 100.0) },
        if l.tabs.len() > 1 { "" } else { &plus },
        if l.tabs.len() > 1 { "" } else { QUIT },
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
