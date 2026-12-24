//! Interfejs przeglądarki. To zwykłe strony HTML, które rysuje ten sam silnik.

use rf_engine::{Page, escape, urlencode};
use rf_net::{Url, date};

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
#bar.blank { border-color: transparent }
.b { flex: none; width: 34px; height: 34px; border-radius: 9px; display: flex; align-items: center; justify-content: center; font-size: 18px }
#quit { flex: none; align-self: stretch; width: 44px; margin: 0 -12px 0 auto; display: flex; align-items: center; justify-content: center; color: #5d5850 }
#quit div { width: 28px; height: 28px; border-radius: 14px; display: flex; align-items: center; justify-content: center; background: #e6e3de }
#tabs #quit div { background: #dcd8d1 }
#quit:hover div, #tabs #quit:hover div { background: #c0392b; color: #fff }
.b:hover { background: #e6e3de }
.b:active { background: #dcd8d1 }
.b.off { color: #bdb8b0; background: none }
#tabs .b { height: 28px; width: 28px; margin-bottom: 2px }
#address { flex: 1; min-width: 0; display: flex; position: relative; margin: 0 6px }
#field { flex: 1; min-width: 0; height: 34px; border-radius: 10px; background: #fff; border: 1px solid #dcd9d4; padding: 0 12px; font: 14px system-ui; color: #24221f }
.url { min-width: 0; overflow: hidden }
.title { flex: 1 1 0; min-width: 0; padding-left: 24px; text-align: right; overflow: hidden; text-overflow: ellipsis; color: #8b867e; font-size: 13px }
div#field { display: flex; padding-right: 36px; line-height: 32px; overflow: hidden; white-space: pre; cursor: text }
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
    /// An empty tab: the address field is on the start page and there is nowhere to go back to.
    pub blank: bool,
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
        format!("<div id=tabs>{}{plus}{QUIT}</div>", l.tabs.iter().enumerate().map(tab).collect::<String>())
    } else {
        String::new()
    };
    let field = if l.blank {
        String::new()
    } else if l.typing {
        format!("<input id=field value='{}'>", escape(l.url))
    } else {
        // Poza edycją wyróżniamy nazwę serwera, bo to ona mówi, gdzie jesteśmy.
        let host = Url::parse(l.url).filter(Url::is_http).map(|u| u.authority());
        let text = match host.as_ref().and_then(|h| l.url.split_once(h.as_str()).map(|(a, b)| (a, h, b))) {
            Some((a, h, b)) => format!("<span class=dim>{}</span>{}<span class=dim>{}</span>", escape(a), escape(h), escape(b)),
            None if l.url.is_empty() => "<span class=dim>Search or enter address</span>".into(),
            None => escape(l.url),
        };
        let star = l.marked.map(|on| format!("<div id=star>{}</div>", star(on))).unwrap_or_default();
        // With a single tab there is no tab strip, so the page's title gets the room the address leaves.
        let title = match l.tabs[..] {
            [(_, title)] if !l.url.is_empty() && title != l.url => format!("<div class=title>{}</div>", escape(title)),
            _ => String::new(),
        };
        format!("<div id=field><div class=url>{text}</div>{title}</div>{star}")
    };
    let files = l.files.map(|part| {
        let done = part.map(|p| format!("<div id=all><div id=part style='width:{:.0}%'></div></div>", p * 100.0)).unwrap_or_default();
        button("files", &format!("{FILES}{done}"), true)
    }).unwrap_or_default();
    format!(
        "<!doctype html><style>{COLORS}{CSS}</style><body>{tabs}<div id=bar{}>{}<div id=address>{field}</div>{}{}{}{}</div>{}",
        if l.blank { " class=blank" } else { "" },
        if l.blank {
            String::new()
        } else {
            button("back", "←", l.back) + &button("forward", "→", l.forward) + &button("reload", if l.loading { "×" } else { "↻" }, true)
        },
        if l.zoom == 1.0 { String::new() } else { format!("<div id=zoom>{:.0}%</div>", l.zoom * 100.0) },
        files + &button("books", MENU, true),
        if l.tabs.len() > 1 { "" } else { &plus },
        if l.tabs.len() > 1 { "" } else { QUIT },
        if l.loading { "<div id=load></div>" } else { "" }
    )
}

/// The start page: the lion, and under it the address field shaped like one of its locks.
pub fn start() -> String {
    format!(
        "<!doctype html><style>{COLORS}
        body {{ height: 100vh; background: #f6f5f3; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: min(44px, 5vh) }}
        svg {{ display: block; height: min(260px, 36vh); margin-top: -6vh }}
        #address {{ width: min(600px, 100% - 48px) }}
        #field {{ display: block; width: 100%; height: 60px; border: 0; border-radius: 30px; padding: 0 28px; background: #161513; color: #f6f5f3; font: 20px system-ui; outline: none; user-select: auto; cursor: text }}
        #field::placeholder {{ color: #a9a49b }}
        </style><body>{}<div id=address><input id=field placeholder='Search or enter address'></div>",
        include_str!("../../../assets/logo/mark.svg")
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
    /// Znak przed nazwą.
    pub sign: &'a str,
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
            "{head}<div class=o id=o{i}>{}<div class=main><div class=n>{}</div>{under}{}</div>{side}{}{}</div>",
            r.sign,
            escape(r.title),
            r.part.map(|p| format!("<div class=p><div class=q style='width:{:.0}%'></div></div>", p * 100.0)).unwrap_or_default(),
            if r.star { star(true) } else { String::new() },
            if r.close { format!("<div class=x id=x{i}>×</div>") } else { String::new() }
        )
    };
    list.iter().enumerate().map(row).collect()
}

pub const UP: &str = "<svg width=18 height=18 viewBox='0 0 18 18' fill=none stroke=#8b867e stroke-width=1.4 stroke-linecap=round stroke-linejoin=round><path d='M9 14.5V4M5 8l4-4 4 4'/></svg>";
pub const FOLDER: &str = "<svg width=18 height=18 viewBox='0 0 18 18' fill=#dfeee6 stroke=#1f7a4d stroke-width=1.3 stroke-linejoin=round><path d='M2 4.5h5l1.5 2H16v8H2z'/></svg>";
pub const PAPER: &str = "<svg width=18 height=18 viewBox='0 0 18 18' fill=none stroke=#8b867e stroke-width=1.3 stroke-linejoin=round><path d='M4 2h6.5L14 5.5V16H4zM10.5 2v3.5H14'/></svg>";
pub const EMPTY: &str = "<svg width=18 height=18 viewBox='0 0 18 18' fill=none stroke=#8b867e stroke-width=1.3><rect x=3 y=3 width=12 height=12 rx=3 /></svg>";
pub const CHECKED: &str = "<svg width=18 height=18 viewBox='0 0 18 18' fill=none stroke=#fff stroke-width=1.8 stroke-linecap=round stroke-linejoin=round><rect x=2.5 y=2.5 width=13 height=13 rx=3 fill=#1f7a4d stroke=none /><path d='M5.8 9.2l2.2 2.2 4.3-4.6'/></svg>";

const FIELD: &str = "html { border: 1px solid #c9c4bc } button { font: 13px system-ui; border: 0; border-radius: 8px; background: none; color: #5d5850; height: 28px; padding: 0 10px } button:hover { background: #eceae6 }";

/// Kalendarz z gotowymi polami dni albo miesięcy.
pub fn calendar(title: &str, columns: usize, grid: &str, now: &str) -> String {
    format!(
        "<!doctype html><style>{COLORS}{FIELD}
        body {{ padding: 8px }}
        #top {{ display: flex; align-items: center; height: 32px }} #title {{ flex: 1; text-align: center; font-weight: 600 }}
        .b {{ width: 32px; height: 32px; border-radius: 8px; text-align: center; line-height: 30px; font-size: 17px }} .b:hover {{ background: #eceae6 }}
        #grid {{ display: grid; grid-template-columns: repeat({columns}, 1fr); height: 234px }}
        .w {{ text-align: center; font-size: 12px; color: #8b867e; line-height: 30px }}
        .c {{ display: flex; align-items: center; justify-content: center; border-radius: 8px; border: 2px solid transparent }}
        .c:hover {{ background: #f0eeea }} .out {{ color: #a9a49b }} .now {{ color: #1f7a4d; font-weight: 600 }} .off {{ color: #d3cec6; background: none }}
        .on {{ background: #1f7a4d; color: #fff }} .c.at {{ border-color: #1f7a4d }} .on.at {{ border-color: #155536 }}
        #foot {{ display: flex; justify-content: space-between; margin-top: 4px }}
        </style><body><div id=top><div class=b id=prev>‹</div><div id=title>{title}</div><div class=b id=next>›</div></div>
        <div id=grid>{grid}</div><div id=foot><button id=today>{now}</button><button id=clear>Clear</button></div>"
    )
}

pub const SWATCHES: [&str; 12] = ["#000000", "#5d5850", "#a9a49b", "#ffffff", "#c0392b", "#e67e22", "#f1c40f", "#1f7a4d", "#16a085", "#2471a3", "#6c3483", "#d5639b"];

/// Wybór koloru: barwa, nasycenie, jasność, zapis szesnastkowy i gotowe próbki.
pub fn colors(now: &str) -> String {
    let slider = |id: &str, name: &str, max: u32| format!("<label><span>{name}</span><input type=range id={id} max={max} value=0></label>");
    let swatches: String = SWATCHES.iter().enumerate().map(|(i, c)| format!("<div class=w id=w{i} style='background: {c}'></div>")).collect();
    format!(
        "<!doctype html><style>{COLORS}{FIELD}
        body {{ padding: 10px 12px }}
        label {{ display: flex; align-items: center; height: 30px }} span {{ width: 76px; font-size: 13px; color: #5d5850 }}
        input[type=range] {{ appearance: none; flex: 1; min-width: 0; margin: 0; height: 16px; border-radius: 8px; accent-color: #fff; outline: 1px solid #c9c4bc }}
        input[type=range]:focus-visible {{ outline: 2px solid #1f7a4d; outline-offset: 1px }}
        #h {{ background: linear-gradient(to right, #f00, #ff0 16.7%, #0f0 33.3%, #0ff 50%, #00f 66.7%, #f0f 83.3%, #f00) }}
        #row {{ display: flex; align-items: center; gap: 8px; margin: 8px 0 }}
        #now {{ width: 68px; height: 30px; border-radius: 8px; border: 1px solid #c9c4bc }}
        #hex {{ flex: 1; min-width: 0; height: 30px; border: 1px solid #dcd9d4; border-radius: 8px; padding: 0 9px; font: 14px system-ui; outline: none; user-select: auto }} #hex:focus {{ border-color: #1f7a4d }}
        #all {{ display: grid; grid-template-columns: repeat(6, 1fr); gap: 5px }} .w {{ height: 22px; border-radius: 6px; border: 1px solid #c9c4bc }} .w:hover {{ border-color: #24221f }}
        </style><body>{}{}{}<div id=row><div id=now></div><input id=hex value='{now}'></div><div id=all>{swatches}</div>",
        slider("h", "Hue", 360),
        slider("s", "Saturation", 100),
        slider("v", "Brightness", 100)
    )
}

/// Podpowiedzi pod paskiem adresu.
pub fn hints(list: &[Row]) -> String {
    format!("<!doctype html><style>{COLORS}{ROWS} html {{ border: 1px solid #c9c4bc }} body {{ padding: 3px }}</style><body>{}", rows(list))
}

/// Panel z częściami `names`. `foot` to przyciski na dole: identyfikator, napis i pytanie przed wykonaniem.
#[allow(clippy::too_many_arguments)]
pub fn panel(names: &[&str], at: usize, hint: &str, query: &str, list: &[Row], empty: &str, foot: &[(&str, &str, &str)], armed: Option<&str>) -> String {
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
        #foot {{ flex: none; display: flex; gap: 4px; padding: 6px 8px; border-top: 1px solid #dcd9d4 }} .sure {{ background: #f6e4e1; color: #b3361e }} #ok {{ background: #1f7a4d; color: #fff }} #ok:hover {{ background: #18633e }}
        </style><body><div id=names>{}</div><input id=query placeholder='{hint}' value='{}'><div id=rows>{body}</div>{}",
        names.iter().enumerate().map(tab).collect::<String>(),
        escape(query),
        if foot.is_empty() { String::new() } else { format!("<div id=foot>{foot}</div>") }
    )
}

pub const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Nazwa dnia liczonego od początku 1970 roku.
pub fn day(day: i64, today: i64) -> String {
    let (y, m, d) = date::civil(day);
    match today - day {
        0 => "Today".into(),
        1 => "Yesterday".into(),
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
    if unit == "B" || v >= 99.95 { format!("{v:.0} {unit}") } else { format!("{v:.1} {unit}") }
}

/// Takes the place of a page that crashed.
pub fn crashed(url: &Url) -> String {
    let url = escape(&url.to_string());
    format!(
        "<!doctype html><title>This page crashed</title><style>{COLORS}
        body {{ background: #f6f5f3; padding: 18vh 24px 0; text-align: center }} h1 {{ font-size: 22px; font-weight: 600; margin: 0 0 8px }}
        p {{ margin: 0 auto 24px; max-width: 460px; line-height: 21px; color: #5d5850 }}
        a {{ display: inline-block; padding: 0 18px; line-height: 36px; border-radius: 10px; background: #1f7a4d; color: #fff; text-decoration: none }}
        </style><body><h1>This page crashed</h1><p>Rustafari hit a bug while showing it. Your other tabs are fine.</p><a id=again href='{url}'>Try again</a>"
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
    if let Some(u) = Url::parse(s).filter(|u| u.is_http() || matches!(u.scheme.as_str(), "file" | "data") || u.to_string() == "about:blank") {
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
