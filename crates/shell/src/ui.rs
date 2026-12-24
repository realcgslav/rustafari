//! The browser's interface: ordinary HTML pages drawn by the same engine.
//!
//! One idea holds it together, taken from the logo: whatever is current is a lock, a solid ink pill. Red is kept for what
//! is alive: the caret, loading, a running download, a bookmark. Something wrong is told by a sign and words, not by red alone.

use rf_engine::{Page, escape, urlencode};
use rf_net::{Url, date};

/// Height of the bar with the address and of the tab strip above it.
pub const BAR: f32 = 48.0;
pub const TABS: f32 = 38.0;
/// Tabs are this wide, or narrower when they don't fit. Below `SLIM` there is only room for the icon.
pub const TAB: f32 = 220.0;
const SLIM: f32 = 76.0;
/// What the tab strip needs besides the tabs.
const STRIP: f32 = 104.0;

/// Colours and base styles of every interface page. All text pairs have a contrast of at least 4.5.
const BASE: &str = "<!doctype html><style>
:root { --ink: #161513; --paper: #f6f5f3; --card: #fff; --soft: #e8e5e0; --line: #dad6cf; --dim: #625d54; --off: #b9b4ab; --red: #ff3b2f; --alert: #c8261b }
@media (prefers-color-scheme: dark) { :root { --ink: #f6f5f3; --paper: #1b1a18; --card: #262421; --soft: #35322e; --line: #45413c; --dim: #a9a49b; --off: #6b665e; --alert: #ff7468 } }
* { box-sizing: border-box; user-select: none } body { margin: 0; font: 14px system-ui; color: var(--ink); background: var(--card) }
svg { display: block; flex: none } input { user-select: auto; outline: none; color: var(--ink); caret-color: var(--red) }
";

const CSS: &str = "
body { background: var(--paper) }
#tabs { height: 38px; display: flex; align-items: center; gap: 4px; padding: 4px 8px 0 }
.t { flex: none; height: 30px; display: flex; align-items: center; gap: 8px; padding: 0 5px; border-radius: 15px; color: var(--dim); font-size: 13px }
.t:hover { background: var(--soft); color: var(--ink) }
.t.on { background: var(--ink); color: var(--paper) }
.name { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis }
.i { flex: none; width: 20px; height: 20px; border-radius: 10px; overflow: hidden; display: flex; align-items: center; justify-content: center; font-size: 11px; font-weight: 600; text-transform: uppercase; background: var(--soft); color: var(--ink) }
.i.pic { border-radius: 5px; background: none } .on .i.pic { background: #fff } .i img { width: 16px; height: 16px }
.slim { justify-content: center; padding: 0 } .slim .name { display: none }
.x { flex: none; width: 20px; height: 20px; border-radius: 10px; display: flex; align-items: center; justify-content: center }
.x:hover { background: var(--line) } .on .x:hover { background: var(--dim) }
#bar { position: relative; height: 48px; display: flex; align-items: center; gap: 2px; padding: 0 8px; border-bottom: 1px solid var(--line) }
#bar.blank { border-color: transparent }
.b { flex: none; width: 32px; height: 32px; border-radius: 16px; display: flex; align-items: center; justify-content: center }
.b:hover { background: var(--soft) } .b:active { background: var(--line) } .b.off { color: var(--off); background: none }
#quit { flex: none; align-self: stretch; width: 44px; margin: 0 -8px 0 auto; display: flex; align-items: center; justify-content: center }
#tabs #quit { margin-top: -4px }
#quit div { width: 26px; height: 26px; border-radius: 13px; display: flex; align-items: center; justify-content: center; background: var(--soft) }
#quit:hover div { background: var(--ink); color: var(--paper) }
#address { flex: 1; min-width: 0; display: flex; position: relative; margin: 0 6px }
#field { flex: 1; min-width: 0; height: 34px; border-radius: 17px; background: var(--card); border: 1px solid var(--line); padding: 0 15px; font: 14px system-ui }
div#field { display: flex; align-items: center; padding-right: 38px; overflow: hidden; white-space: pre; cursor: text }
div#field:hover { border-color: var(--off) }
input#field { border: 2px solid var(--ink); padding: 0 14px }
.url { min-width: 0; overflow: hidden; text-overflow: ellipsis }
.title { flex: 1 1 0; min-width: 0; padding-left: 24px; text-align: right; overflow: hidden; text-overflow: ellipsis; color: var(--dim); font-size: 13px }
#open { flex: none; display: flex; align-items: center; gap: 5px; margin: 0 9px 0 -9px; padding: 0 9px 0 7px; height: 22px; border-radius: 11px; background: var(--soft); font-size: 12px }
#star { position: absolute; right: 3px; top: 3px; width: 28px; height: 28px; border-radius: 14px; display: flex; align-items: center; justify-content: center; color: var(--dim) }
#star:hover { background: var(--soft) }
#files { position: relative }
#all { position: absolute; left: 6px; right: 6px; bottom: 1px; height: 3px; border-radius: 2px; background: var(--line); overflow: hidden }
#part { height: 3px; background: var(--red) }
.dim { color: var(--dim) }
#zoom { flex: none; height: 26px; line-height: 26px; padding: 0 10px; border-radius: 13px; font-size: 12px; background: var(--soft) }
#load { position: absolute; left: 0; bottom: -1px; height: 2px; background: var(--red) }
";

/// A drawing made of lines on a square of 16, in the colour of the text around it.
fn icon(path: &str) -> String {
    format!("<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.6 stroke-linecap=round stroke-linejoin=round><path d='{path}'/></svg>")
}

const BACK: &str = "M13 8H3.5M7.5 3.500L3 8l4.5 4.5";
const FORWARD: &str = "M3 8h9.500M8.5 3.500L13 8l-4.5 4.5";
const RELOAD: &str = "M13 8a5 5 0 1 1-1.6-3.700L13 5.800M13 2.500v3.300H9.7";
const CROSS: &str = "M4 4l8 8M12 4l-8 8";
const PLUS: &str = "M8 3v10M3 8h10";
const MENU: &str = "M2.5 4.500h11M2.5 8h11M2.5 11.500h11";
const DOWNLOAD: &str = "M8 2.500v7.500M4.7 7L8 10.3 11.3 7M3 13.500h10";
const HIGHER: &str = "M8 13V3.500M4 7.200L8 3l4 4.2";
const LOWER: &str = "M8 3v9.500M4 8.800L8 13l4-4.2";
const WARNING: &str = "M8 2.300L14.2 13H1.800zM8 6.500v3M8 11.300v.1";
pub const SEARCH: &str = "M11 11l3 3M7 12A5 5 0 1 1 7 2a5 5 0 0 1 0 10z";
pub const GLOBE: &str = "M8 14A6 6 0 1 1 8 2a6 6 0 0 1 0 12zM2 8h12M8 2c-4 4-4 8 0 12M8 2c4 4 4 8 0 12";
pub const TABBED: &str = "M4.5 5.5V4a1.5 1.5 0 0 1 1.5-1.5h6A1.5 1.5 0 0 1 13.5 4v5a1.5 1.5 0 0 1-1.5 1.5h-1.5M4 5.5h5A1.5 1.5 0 0 1 10.5 7v5A1.5 1.5 0 0 1 9 13.5H4A1.5 1.5 0 0 1 2.5 12V7A1.5 1.5 0 0 1 4 5.5z";
pub const PAST: &str = "M8 14A6 6 0 1 1 8 2a6 6 0 0 1 0 12zM8 4.800V8l2.3 1.5";

/// The bookmark star, empty or full.
fn star(on: bool) -> String {
    let (fill, stroke) = if on { ("#ff3b2f", "#ff3b2f") } else { ("none", "currentColor") };
    format!("<svg width=16 height=16 viewBox='0 0 16 16' fill='{fill}' stroke='{stroke}' stroke-width=1.3 stroke-linejoin=round><path d='M8 1.6l1.95 4.1 4.45.6-3.25 3.1.8 4.45L8 11.7l-3.95 2.15.8-4.45L1.6 6.3l4.45-.6z'/></svg>")
}

/// The lion's nose stands in for a tab's icon while its page loads.
const NOSE: &str = "<svg width=14 height=14 viewBox='0 0 14 14'><path fill=#ff3b2f stroke=#ff3b2f stroke-width=2 stroke-linejoin=round d='M2.5 4.200h9L7 10z'/></svg>";

pub struct Tab<'a> {
    pub id: u64,
    pub title: &'a str,
    /// The page's icon as a `data:` address.
    pub icon: Option<&'a str>,
    pub host: String,
    pub loading: bool,
    pub blank: bool,
}

pub struct Look<'a> {
    /// An empty tab: the address field is on the start page and there is nowhere to go back to.
    pub blank: bool,
    pub url: &'a str,
    /// Whether the address is being typed.
    pub typing: bool,
    pub back: bool,
    pub forward: bool,
    /// How much of the page is here, from 0 to 1, while it loads.
    pub loading: Option<f32>,
    /// The zoom, when it is not the usual one.
    pub zoom: Option<f32>,
    /// Whether the page is bookmarked. An empty tab has no star.
    pub marked: Option<bool>,
    /// Whether anything was downloaded, and how far the running downloads are.
    pub files: Option<Option<f32>>,
    pub tabs: Vec<Tab<'a>>,
    pub at: usize,
    /// Width of one tab.
    pub width: f32,
}

/// Width of one of `n` tabs in a window this wide.
pub fn tab_width(n: usize, window: f32) -> f32 {
    ((window - STRIP) / n as f32 - 4.0).clamp(12.0, TAB).floor()
}

fn tab(t: &Tab, on: bool, width: f32) -> String {
    let sign = match t.icon {
        _ if t.loading => format!("<div class=i>{NOSE}</div>"),
        _ if t.blank => format!("<div class='i pic'>{}</div>", include_str!("../../../assets/logo/favicon.svg").replacen("<svg", "<svg width=20 height=20", 1)),
        Some(src) => format!("<div class='i pic'><img src='{}'></div>", escape(src)),
        None => format!("<div class=i>{}</div>", escape(&t.host.chars().chain(t.title.chars()).next().unwrap_or('·').to_string())),
    };
    let slim = width < SLIM;
    // A narrow tab has no room for a cross that could be hit by accident; the middle button and Ctrl+W still close it.
    let cross = if slim || width < 110.0 && !on { String::new() } else { format!("<div class=x id=x{}>{}</div>", t.id, icon(CROSS).replace("=16 ", "=12 ")) };
    let class = format!("t{}{}", if on { " on" } else { "" }, if slim { " slim" } else { "" });
    format!("<div class='{class}' id=t{} style='width: {width}px'>{sign}<div class=name>{}</div>{cross}</div>", t.id, escape(t.title))
}

pub fn bar(l: &Look) -> String {
    let button = |id: &str, sign: &str, on: bool| format!("<div class='b{}' id={id}>{}</div>", if on { "" } else { " off" }, icon(sign));
    let plus = button("new", PLUS, true);
    // Closes the window. It reaches into the corner, so a maximized window closes without aiming.
    let quit = format!("<div id=quit><div>{}</div></div>", icon(CROSS).replace("1.6", "1.8"));
    // A single tab needs no strip, so the page gets its place.
    let strip = l.tabs.len() > 1;
    let tabs = if strip {
        let all: String = l.tabs.iter().enumerate().map(|(i, t)| tab(t, i == l.at, l.width)).collect();
        format!("<div id=tabs>{all}{plus}{quit}</div>")
    } else {
        String::new()
    };
    let field = if l.blank {
        String::new()
    } else if l.typing {
        format!("<input id=field value='{}'>", escape(l.url))
    } else {
        // The server's name stands out, because it says where we are.
        let site = Url::parse(l.url).filter(Url::is_http);
        let host = site.as_ref().map(Url::authority);
        let text = match host.as_ref().and_then(|h| l.url.split_once("://")?.1.split_once(h.as_str()).map(|(_, b)| (h, b))) {
            Some((h, b)) => format!("{}<span class=dim>{}</span>", escape(h), if b == "/" { String::new() } else { escape(b) }),
            None if l.url.is_empty() => "<span class=dim>Search or enter address</span>".into(),
            None => escape(l.url),
        };
        let open = site.filter(|u| u.scheme == "http" && !local(&u.host)).map(|_| format!("<div id=open>{}Not secure</div>", icon(WARNING))).unwrap_or_default();
        let star = l.marked.map(|on| format!("<div id=star>{}</div>", star(on))).unwrap_or_default();
        // Without the tab strip the page's title gets the room the address leaves.
        let title = match &l.tabs[..] {
            [t] if !l.url.is_empty() && t.title != l.url => format!("<div class=title>{}</div>", escape(t.title)),
            _ => String::new(),
        };
        format!("<div id=field>{open}<div class=url>{text}</div>{title}</div>{star}")
    };
    let files = l.files.map(|part| {
        let done = part.map(|p| format!("<div id=all><div id=part style='width:{:.0}%'></div></div>", p * 100.0)).unwrap_or_default();
        format!("<div class=b id=files>{}{done}</div>", icon(DOWNLOAD))
    }).unwrap_or_default();
    format!(
        "{BASE}{CSS}</style><body>{tabs}<div id=bar{}>{}<div id=address>{field}</div>{}{files}{}{}{}{}</div>",
        if l.blank { " class=blank" } else { "" },
        if l.blank {
            String::new()
        } else {
            button("back", BACK, l.back) + &button("forward", FORWARD, l.forward) + &button("reload", if l.loading.is_some() { CROSS } else { RELOAD }, true)
        },
        l.zoom.map(|z| format!("<div id=zoom>{:.0}%</div>", z * 100.0)).unwrap_or_default(),
        button("books", MENU, true),
        if strip { "" } else { &plus },
        if strip { "" } else { &quit },
        l.loading.map(|p| format!("<div id=load style='width:{:.0}%'></div>", p * 100.0)).unwrap_or_default()
    )
}

/// The start page: the lion, and under it the address field shaped like one of its locks.
pub fn start() -> String {
    format!(
        "{BASE}
        body {{ height: 100vh; background: var(--paper); display: flex; flex-direction: column; align-items: center; justify-content: center; gap: min(44px, 5vh) }}
        svg {{ height: min(260px, 36vh); margin-top: -6vh }}
        #address {{ width: min(600px, 100% - 48px) }}
        #field {{ display: block; width: 100%; height: 60px; border: 0; border-radius: 30px; padding: 0 28px; background: var(--ink); color: var(--paper); font: 20px system-ui; cursor: text }}
        #field::placeholder {{ color: #a9a49b }} @media (prefers-color-scheme: dark) {{ #field::placeholder {{ color: #625d54 }} }}
        </style><body>{}<div id=address><input id=field placeholder='Search or enter address'></div>",
        mark()
    )
}

/// The bar for finding text on the page.
pub fn find(text: &str, (at, all): (usize, usize)) -> String {
    let count = if text.is_empty() { String::new() } else if all == 0 { "No matches".into() } else { format!("{at} of {all}") };
    format!(
        "{BASE}{POPUP}
        body {{ height: 44px; display: flex; align-items: center; gap: 2px; padding: 0 6px }}
        #query {{ flex: 1; min-width: 0 }} #count {{ flex: none; min-width: 72px; text-align: right; padding: 0 8px; font-size: 12px; color: {} }}
        </style><body><input id=query placeholder='Find on this page' value='{}'><div id=count>{count}</div><div class=b id=prev>{}</div><div class=b id=next>{}</div><div class=b id=close>{}</div>",
        if all == 0 { "var(--alert)" } else { "var(--dim)" },
        escape(text),
        icon(HIGHER),
        icon(LOWER),
        icon(CROSS)
    )
}

/// A short note over the page: the address of a link, or a message.
pub fn bubble(text: &str) -> String {
    format!("{BASE} body {{ height: 28px; line-height: 28px; padding: 0 12px; background: var(--ink); color: var(--paper); font-size: 12px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis }}</style><body>{}", escape(text))
}

/// Corner radius of everything that floats over the page. The browser cuts the corners and casts the shadow.
pub const ROUND: f32 = 14.0;

/// What popups have in common.
const POPUP: &str = "
html { border: 1px solid var(--line); border-radius: 14px }
button { display: flex; align-items: center; gap: 6px; font: 13px system-ui; border: 0; border-radius: 15px; background: none; color: var(--dim); height: 30px; padding: 0 13px }
button:hover { background: var(--soft); color: var(--ink) } button:focus-visible { outline: 2px solid var(--ink); outline-offset: -2px }
.b { flex: none; width: 30px; height: 30px; border-radius: 15px; display: flex; align-items: center; justify-content: center } .b:hover { background: var(--soft) }
#query, #hex { height: 32px; border: 1px solid var(--line); border-radius: 16px; padding: 0 13px; font: 14px system-ui; background: var(--paper) } #query:focus, #hex:focus { border: 2px solid var(--ink); padding: 0 12px }
";

/// Height of a row of a drop-down list.
pub const ROW: f32 = 28.0;

/// The open list of a `<select>`.
pub fn list(items: &[rf_engine::Item]) -> String {
    let row = |(i, o): (usize, &rf_engine::Item)| {
        let class = if o.group { "g" } else if o.disabled { "d" } else if o.chosen { "on" } else { "" };
        format!("<div id=o{i} class='o {class}'>{}</div>", escape(&o.label))
    };
    format!(
        "{BASE}{POPUP} body {{ padding: 4px }}
        .o {{ height: 28px; line-height: 28px; padding: 0 12px; border-radius: 14px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis }}
        .o:hover {{ background: var(--soft) }} .o.on {{ background: var(--ink); color: var(--paper) }}
        .o.d {{ color: var(--off); background: none }} .o.g {{ color: var(--dim); font-weight: 600; background: none }}
        </style><body>{}",
        items.iter().enumerate().map(row).collect::<String>()
    )
}

/// A row of suggestions or of a panel.
#[derive(Default)]
pub struct Row<'a> {
    /// A heading over the row.
    pub head: &'a str,
    pub title: &'a str,
    pub under: &'a str,
    pub side: &'a str,
    /// A drawing before the title.
    pub sign: &'a str,
    pub star: bool,
    /// Progress of a download, from 0 to 1.
    pub part: Option<f32>,
    /// Whether the row can be removed.
    pub close: bool,
}

/// Height of a suggestion.
pub const LINE: f32 = 36.0;

const ROWS: &str = "
.o { display: flex; align-items: center; gap: 10px; min-height: 36px; padding: 0 12px; border-radius: 18px }
.o > svg { color: var(--dim) } .o:hover { background: var(--soft) }
.o.on { background: var(--ink); color: var(--paper) } .o.on .u, .o.on .v, .o.on .x, .o.on > svg { color: inherit }
.main { flex: 1; min-width: 0 }
.n, .u { overflow: hidden; white-space: nowrap; text-overflow: ellipsis }
.u { font-size: 12px; color: var(--dim); line-height: 16px }
.v { flex: none; font-size: 12px; color: var(--dim); max-width: 50%; overflow: hidden; white-space: nowrap; text-overflow: ellipsis }
.x { flex: none; width: 24px; height: 24px; border-radius: 12px; display: flex; align-items: center; justify-content: center; color: var(--dim) }
.x:hover { background: var(--line) } .on .x:hover { background: var(--dim) }
.p { height: 4px; margin: 4px 0 2px; border-radius: 2px; background: var(--line); overflow: hidden } .q { height: 4px; background: var(--red) }
.h { padding: 12px 12px 4px; font-size: 12px; font-weight: 600; color: var(--dim) }
";

fn rows(list: &[Row]) -> String {
    let row = |(i, r): (usize, &Row)| {
        let head = if r.head.is_empty() { String::new() } else { format!("<div class=h>{}</div>", escape(r.head)) };
        let under = if r.under.is_empty() { String::new() } else { format!("<div class=u>{}</div>", escape(r.under)) };
        let side = if r.side.is_empty() { String::new() } else { format!("<div class=v>{}</div>", escape(r.side)) };
        format!(
            "{head}<div class=o id=o{i}>{}<div class=main><div class=n>{}</div>{under}{}</div>{side}{}{}</div>",
            if r.sign.is_empty() { String::new() } else { icon(r.sign) },
            escape(r.title),
            r.part.map(|p| format!("<div class=p><div class=q style='width:{:.0}%'></div></div>", p * 100.0)).unwrap_or_default(),
            if r.star { star(true) } else { String::new() },
            if r.close { format!("<div class=x id=x{i}>{}</div>", icon(CROSS)) } else { String::new() }
        )
    };
    list.iter().enumerate().map(row).collect()
}

pub const UP: &str = HIGHER;
pub const FOLDER: &str = "M1.8 3.500h4.500l1.5 2h6.400v7.500H1.800z";
pub const PAPER: &str = "M3.5 1.800h6L12.5 5v9.200h-9zM9.5 1.800V5h3";
pub const EMPTY: &str = "M4.5 2.500h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2z";
pub const CHECKED: &str = "M4.5 2.500h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2zM5.2 8.200l2 2 3.7-4";

/// The calendar with ready fields for days or months.
pub fn calendar(title: &str, columns: usize, grid: &str, now: &str) -> String {
    format!(
        "{BASE}{POPUP}
        body {{ padding: 8px }}
        #top {{ display: flex; align-items: center; height: 32px }} #title {{ flex: 1; text-align: center; font-weight: 600 }}
        #grid {{ display: grid; grid-template-columns: repeat({columns}, 1fr); height: 234px }}
        .w {{ text-align: center; font-size: 12px; color: var(--dim); line-height: 30px }}
        .c {{ display: flex; align-items: center; justify-content: center; border-radius: 17px; border: 2px solid transparent }}
        .c:hover {{ background: var(--soft) }} .out {{ color: var(--dim) }} .now {{ color: var(--alert); font-weight: 600 }} .off {{ color: var(--off); background: none }}
        .c.at {{ border-color: var(--ink) }} .c.on {{ background: var(--ink); color: var(--paper) }} .c.on.at {{ border-color: var(--dim) }}
        #foot {{ display: flex; justify-content: space-between; margin-top: 4px }}
        </style><body><div id=top><div class=b id=prev>{}</div><div id=title>{title}</div><div class=b id=next>{}</div></div>
        <div id=grid>{grid}</div><div id=foot><button id=today>{now}</button><button id=clear>Clear</button></div>",
        icon(BACK),
        icon(FORWARD)
    )
}

pub const SWATCHES: [&str; 12] = ["#000000", "#5d5850", "#a9a49b", "#ffffff", "#ff3b2f", "#e67e22", "#f1c40f", "#1f7a4d", "#16a085", "#2471a3", "#6c3483", "#d5639b"];

/// Picking a colour: hue, saturation, brightness, the hex code and ready swatches.
pub fn colors(now: &str) -> String {
    let slider = |id: &str, name: &str, max: u32| format!("<label><span>{name}</span><input type=range id={id} max={max} value=0></label>");
    let swatches: String = SWATCHES.iter().enumerate().map(|(i, c)| format!("<div class=w id=w{i} style='background: {c}'></div>")).collect();
    format!(
        "{BASE}{POPUP}
        body {{ padding: 10px 12px }}
        label {{ display: flex; align-items: center; height: 30px }} span {{ width: 76px; font-size: 13px; color: var(--dim) }}
        input[type=range] {{ appearance: none; flex: 1; min-width: 0; margin: 0; height: 16px; border-radius: 8px; accent-color: #fff; outline: 1px solid var(--line) }}
        input[type=range]:focus-visible {{ outline: 2px solid var(--ink); outline-offset: 1px }}
        #h {{ background: linear-gradient(to right, #f00, #ff0 16.7%, #0f0 33.3%, #0ff 50%, #00f 66.7%, #f0f 83.3%, #f00) }}
        #row {{ display: flex; align-items: center; gap: 8px; margin: 8px 0 }}
        #now {{ width: 68px; height: 32px; border-radius: 16px; border: 1px solid var(--line) }} #hex {{ flex: 1; min-width: 0 }}
        #all {{ display: grid; grid-template-columns: repeat(6, 1fr); gap: 5px }} .w {{ height: 22px; border-radius: 11px; border: 1px solid var(--line) }} .w:hover {{ border-color: var(--ink) }}
        </style><body>{}{}{}<div id=row><div id=now></div><input id=hex value='{now}'></div><div id=all>{swatches}</div>",
        slider("h", "Hue", 360),
        slider("s", "Saturation", 100),
        slider("v", "Brightness", 100)
    )
}

/// Suggestions under the address field.
pub fn hints(list: &[Row]) -> String {
    format!("{BASE}{POPUP}{ROWS} body {{ padding: 5px }} .o {{ padding: 0 10px }}</style><body>{}", rows(list))
}

/// Height of a menu's row and of the line between its parts.
pub const ITEM: f32 = 32.0;
pub const RULE: f32 = 9.0;

/// A menu. An item has a label and its keyboard shortcut; an empty label draws a line.
pub fn menu(items: &[(&str, &str)]) -> String {
    let row = |(i, (label, keys)): (usize, &(&str, &str))| match *label {
        "" => "<div class=r></div>".into(),
        _ => format!("<div class=o id=o{i}><div class='main n'>{}</div><div class=v>{keys}</div></div>", escape(label)),
    };
    format!(
        "{BASE}{POPUP}{ROWS} body {{ padding: 5px }} .o {{ min-height: 32px; border-radius: 16px }} .r {{ height: 1px; margin: 4px 12px; background: var(--line) }}</style><body>{}",
        items.iter().enumerate().map(row).collect::<String>()
    )
}

/// The sign of a two-finger swipe that goes back or forward once the fingers lift.
pub fn swipe(back: bool, ready: bool) -> String {
    let colors = if ready { "background: var(--ink); color: var(--paper)" } else { "background: var(--card); color: var(--dim)" };
    format!("{BASE} body {{ height: 48px; display: flex; align-items: center; justify-content: center; {colors} }}</style><body>{}", icon(if back { BACK } else { FORWARD }))
}

/// A panel with sections `names`. `foot` holds the buttons at the bottom: an identifier, a label and a question to ask first.
#[allow(clippy::too_many_arguments)]
pub fn panel(names: &[&str], at: usize, hint: &str, query: &str, list: &[Row], empty: &str, foot: &[(&str, &str, &str)], armed: Option<&str>) -> String {
    let tab = |(i, n): (usize, &&str)| format!("<button class='s{}' id=s{i}>{n}</button>", if i == at { " on" } else { "" });
    let button = |(id, name, ask): &(&str, &str, &str)| if armed == Some(id) { format!("<button class=sure id={id}>{}{ask}</button>", icon(WARNING)) } else { format!("<button id={id}>{name}</button>") };
    let body = if list.is_empty() { format!("<div id=none>{empty}</div>") } else { rows(list) };
    let foot: String = foot.iter().map(button).collect();
    format!(
        "{BASE}{POPUP}{ROWS}
        body {{ height: calc(100vh - 2px); display: flex; flex-direction: column }}
        #names {{ flex: none; display: flex; gap: 2px; padding: 10px 10px 0 }} .s.on {{ background: var(--ink); color: var(--paper) }}
        #query {{ flex: none; margin: 10px }}
        #rows {{ flex: 1; min-height: 0; overflow-y: auto; padding: 0 10px 10px }} .o {{ min-height: 46px; border-radius: 23px; padding: 0 16px }}
        #none {{ padding: 24px 14px; color: var(--dim); line-height: 20px }}
        #foot {{ flex: none; display: flex; gap: 2px; padding: 7px 10px; border-top: 1px solid var(--line) }}
        .sure {{ background: none; color: var(--alert); outline: 2px solid var(--alert); outline-offset: -2px; font-weight: 600 }} #ok {{ background: var(--ink); color: var(--paper) }}
        </style><body><div id=names>{}</div><input id=query placeholder='{hint}' value='{}'><div id=rows>{body}</div>{}",
        names.iter().enumerate().map(tab).collect::<String>(),
        escape(query),
        if foot.is_empty() { String::new() } else { format!("<div id=foot>{foot}</div>") }
    )
}

/// A kind of data that the settings can delete.
pub struct Data {
    pub id: &'static str,
    pub title: &'static str,
    /// How much of it there is.
    pub now: String,
    /// What exactly goes and what stays.
    pub ask: String,
    pub act: &'static str,
}

/// The sheet with settings. A choice is a groove with a lock in it, as everywhere: the solid pill is the current one.
#[allow(clippy::too_many_arguments)]
pub fn settings(look: usize, engine: usize, restore: bool, zoom: f32, folder: &str, data: &[Data], armed: Option<&str>) -> String {
    let choice = |id: &str, names: &[&str], at: usize| {
        let one = |(i, n): (usize, &&str)| format!("<button id={id}{i}{}>{n}</button>", if i == at { " class=on" } else { "" });
        format!("<div class=c>{}</div>", names.iter().enumerate().map(one).collect::<String>())
    };
    let row = |title: &str, now: &str, control: &str| format!("<div class=r><div class=l>{title}{}</div>{control}</div>", if now.is_empty() { String::new() } else { format!("<div class=u>{}</div>", escape(now)) });
    let engines: Vec<&str> = ENGINES.iter().map(|e| e.0).collect();
    let steps = format!("<div class=c><button id=less aria-label=Smaller>{}</button><div id=size>{:.0}%</div><button id=more aria-label=Bigger>{}</button></div>", icon("M3.5 8h9"), zoom * 100.0, icon(PLUS));
    let clear = |d: &Data| {
        if armed == Some(d.id) {
            // The question stands where the button was, and the way out comes first.
            return format!("<div class='r ask'><div class=l>{}<div class=u>{}</div></div><div class=c2><button id=keep>Keep</button><button class=sure id={}>{}</button></div></div>", d.title, escape(&d.ask), d.id, d.act);
        }
        row(d.title, &d.now, &format!("<button class=plain id={}>Delete…</button>", d.id))
    };
    format!(
        "{BASE}{POPUP}
        body {{ height: calc(100vh - 2px); overflow-y: auto }} #all {{ padding: 20px 24px 14px }}
        #top {{ display: flex; align-items: center; margin-bottom: 8px }} h1 {{ flex: 1; margin: 0; font-size: 20px; font-weight: 600 }} #done {{ width: 32px; height: 32px; padding: 0; justify-content: center; margin-right: -8px }}
        .r {{ display: flex; align-items: center; flex-wrap: wrap; gap: 6px 16px; min-height: 58px; padding: 10px 0; border-top: 1px solid var(--line) }} .r.first {{ border: 0 }}
        .l {{ flex: 1; min-width: 130px; font-weight: 600 }} .u {{ font-weight: 400; font-size: 13px; line-height: 18px; color: var(--dim); overflow-wrap: anywhere }}
        .c {{ flex: none; display: flex; align-items: center; padding: 3px; border-radius: 18px; background: var(--soft) }} .c button:hover {{ background: var(--line) }}
        .c .on, .c .on:hover {{ background: var(--ink); color: var(--paper) }} #size {{ width: 48px; text-align: center; font-size: 13px }} #less, #more {{ padding: 0; width: 30px; justify-content: center }}
        .plain {{ background: var(--soft); color: var(--ink) }} .plain:hover {{ background: var(--line) }}
        .ask {{ flex-direction: column; align-items: stretch }} .ask .u {{ color: var(--ink); font-size: 14px; line-height: 20px; margin-top: 2px }} .c2 {{ display: flex; justify-content: flex-end; gap: 6px }}
        #keep {{ background: var(--ink); color: var(--paper) }} .sure {{ color: var(--alert); outline: 2px solid var(--alert); outline-offset: -2px; font-weight: 600 }}
        </style><body><div id=all><div id=top><h1>Settings</h1><button id=done aria-label=Close>{}</button></div>{}{}{}{}{}{}</div>",
        icon(CROSS),
        row("Appearance", "", &choice("look", &["System", "Light", "Dark"], look)).replacen("class=r", "class='r first'", 1),
        row("Search with", "", &choice("engine", &engines, engine)),
        row("Start with", "", &choice("start", &["Start page", "Last tabs"], usize::from(restore))),
        row("Page zoom", "", &steps),
        row("Downloads", folder, "<button class=plain id=folder>Change…</button>"),
        data.iter().map(clear).collect::<String>()
    )
}

pub const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Name of a day counted from the start of 1970.
pub fn day(day: i64, today: i64) -> String {
    let (y, m, d) = date::civil(day);
    match today - day {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => format!("{d} {} {y}", MONTHS[m as usize - 1]),
    }
}

/// File size in decimal units.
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

/// Takes the place of a page that couldn't be opened. `why` comes from the network code.
pub fn failed(url: &Url, why: &str, engine: &str) -> String {
    let low = why.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    let (title, text, search) = match () {
        _ if url.scheme == "file" => ("This file can't be opened", "Check that it exists and that you may read it.", false),
        _ if has(&["lookup", "name or service", "resolve", "no address"]) => ("No such site", "Nothing answers under this name. Check the spelling and your connection.", true),
        _ if has(&["refused"]) => ("The site refused the connection", "The server is there, but it isn't serving pages right now.", false),
        _ if has(&["timed out", "timeout"]) => ("The site takes too long", "It didn't answer in time. It may be busy, or your connection may be down.", false),
        _ if has(&["certificate", "tls", "handshake"]) => ("This connection can't be trusted", "The site couldn't prove that it is what it claims to be, so nothing was sent to it.", false),
        _ => ("This page can't be opened", "The connection broke before the page arrived.", false),
    };
    let mut query = String::from(engine);
    urlencode(&url.host, &mut query);
    let search = if search { format!("<a class=second href='{query}'>Search for {}</a>", escape(&url.host)) } else { String::new() };
    trouble(title, text, url, &format!("{search}<details><summary>Details</summary><div>{}</div><div>{}</div></details>", escape(&url.to_string()), escape(why)))
}

/// Takes the place of a page that crashed.
pub fn crashed(url: &Url) -> String {
    trouble("This page crashed", "Rustafari hit a bug while showing it. Your other tabs are fine.", url, "")
}

fn trouble(title: &str, text: &str, url: &Url, more: &str) -> String {
    format!(
        "{BASE}
        body {{ background: var(--paper); padding: 16vh 24px 0; text-align: center; user-select: auto }} svg {{ margin: 0 auto 28px; height: 96px }}
        h1 {{ font-size: 24px; font-weight: 600; margin: 0 0 8px }} p {{ margin: 0 auto 28px; max-width: 460px; font-size: 15px; line-height: 23px; color: var(--dim) }}
        a {{ display: inline-block; margin: 0 4px; padding: 0 22px; line-height: 40px; border-radius: 20px; background: var(--ink); color: var(--paper); text-decoration: none }}
        a.second {{ background: var(--soft); color: var(--ink) }} a:focus-visible {{ outline: 2px solid var(--ink); outline-offset: 2px }}
        details {{ margin: 36px auto 0; max-width: 560px; font-size: 12px; line-height: 18px; color: var(--dim); overflow-wrap: anywhere }} details * {{ user-select: text }} summary {{ cursor: pointer }}
        </style><title>{title}</title><body>{}<h1>{title}</h1><p>{text}</p><a id=again href='{}'>Try again</a>{more}",
        mark(),
        escape(&url.to_string())
    )
}

/// The lion for light or dark surroundings.
fn mark() -> &'static str {
    if rf_css::sheet::dark() { include_str!("../../../assets/logo/mark-dark.svg") } else { include_str!("../../../assets/logo/mark.svg") }
}

/// Whether the server is this very computer, so nobody can listen in.
fn local(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost") || host.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback()) || host == "[::1]"
}

/// An interface page from ready HTML.
pub fn page(html: &str) -> Page {
    Page::from_html(Url::parse("about:ui").expect("a constant address"), html)
}

/// Search engines: the name and the address up to the query. The first one is the default.
pub const ENGINES: [(&str, &str); 4] = [
    ("DuckDuckGo", "https://html.duckduckgo.com/html/?q="),
    ("Google", "https://www.google.com/search?q="),
    ("Brave", "https://search.brave.com/search?q="),
    ("Bing", "https://www.bing.com/search?q="),
];

/// The steps of the zoom.
pub const ZOOMS: [f32; 15] = [0.3, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];

/// Turns typed text into an address or a search with `engine`.
pub fn address(s: &str, engine: &str) -> Option<Url> {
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
    search(s, engine)
}

/// The search engine's answer to `text`.
pub fn search(text: &str, engine: &str) -> Option<Url> {
    let mut query = String::from(engine);
    urlencode(text.trim(), &mut query);
    Url::parse(&query)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text() {
        for (text, want) in [
            ("example.com/a", "https://example.com/a"),
            ("localhost:3000", "http://localhost:3000/"),
            ("http://x.pl", "http://x.pl/"),
            ("żółw morski", "https://html.duckduckgo.com/html/?q=%C5%BC%C3%B3%C5%82w+morski"),
            ("rust", "https://html.duckduckgo.com/html/?q=rust"),
            ("/tmp/a.html", "file:///tmp/a.html"),
        ] {
            assert_eq!(address(text, ENGINES[0].1).unwrap().to_string(), want);
        }
    }
}
