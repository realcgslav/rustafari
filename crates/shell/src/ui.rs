//! The browser's interface: ordinary HTML pages drawn by the same engine.
//!
//! The page is what matters, so the interface takes one line: the tabs, and the active one is the address. What is current is
//! told by a lighter surface and darker letters, never by a loud colour. Red has one meaning: something is on its way.

use rf_engine::{Frame, Glyphs, Page, Question, escape, urlencode};
use rf_net::{Url, date};
use rf_text::Fonts;

/// Height of the bar.
pub const BAR: f32 = 44.0;
/// Where the tabs begin: after the margin and three buttons.
pub const FIRST: f32 = 108.0;
/// The space between tabs.
pub const GAP: f32 = 4.0;
/// Tabs are this wide, or narrower when they don't fit. Below `WHOLE` the active one can't tell its site any more, so the address
/// gets a place of its own before the tabs. Below `SLIM` a tab has room only for its icon.
const TAB: f32 = 240.0;
const WHOLE: f32 = 160.0;
const SLIM: f32 = 72.0;
const SITE: f32 = 212.0;
const LEAST: f32 = 24.0;
/// Width of the address while it is being typed.
pub const FIELD: f32 = 600.0;

/// The only place with colours, and what every interface page shares. Spaces are multiples of 4, corners are 8, or 14 around
/// everything that floats, letters are 12, 13 and 15 pixels tall. All pairs of text and background have a contrast of at least 4.5.
/// `fill` lies on anything, so it is transparent.
const BASE: &str = "<!doctype html><style>
:root { --bar: #f1f1ef; --card: #fff; --tab: #fff; --on: #fff; --fill: #1c1c1b12; --press: #1c1c1b20; --line: #1c1c1b1c; --ink: #1c1c1b; --dim: #63635d; --off: #aeaea8; --ring: #85857e; --mark: #d3d3ce; --red: #ff3b2f; --alert: #c0271c }
@media (prefers-color-scheme: dark) { :root { --bar: #1b1b1a; --card: #2b2b29; --tab: #353533; --on: #4b4b48; --fill: #ececea14; --press: #ececea24; --line: #ececea1c; --ink: #ececea; --dim: #a9a9a3; --off: #666661; --ring: #8d8d87; --mark: #5b5b57; --alert: #ff8378 } }
* { box-sizing: border-box; user-select: none } body { margin: 0; font: 13px system-ui; color: var(--ink); background: var(--card) }
svg { display: block; flex: none } input { user-select: auto; outline: none; color: var(--ink); caret-color: var(--ink) } input::placeholder { color: var(--dim) } input::selection { background: var(--mark); color: var(--ink) }
.b { flex: none; width: 32px; height: 32px; border-radius: 8px; display: flex; align-items: center; justify-content: center; color: var(--dim) }
.at { outline: 2px solid var(--ring); outline-offset: -2px; color: var(--ink) } .b:hover { background: var(--fill); color: var(--ink) } .b:active { background: var(--press) } .b.off { color: var(--off); background: none }
.dim { color: var(--dim) }
";

const CSS: &str = "
body { background: var(--bar) }
#bar { position: relative; height: 44px; display: flex; align-items: center; padding: 0 6px }
#nav { flex: none; width: 102px; display: flex } .blank #nav { visibility: hidden }
#tabs { flex: 1; min-width: 0; display: flex; align-items: center; gap: 4px; overflow: hidden }
.t { position: relative; flex: none; height: 32px; display: flex; align-items: center; gap: 8px; padding: 0 8px; border-radius: 8px; color: var(--dim) }
.t:hover { background: var(--fill); color: var(--ink) } .t.on, .t.cur { background: var(--tab); color: var(--ink) } .t.on { padding: 0 6px 0 0; gap: 0 }
.field { flex: 1; min-width: 0; height: 32px; display: flex; align-items: center; gap: 8px; padding-left: 8px }
.name { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis } .name .dim { margin-left: 8px }
.i { flex: none; width: 16px; height: 16px; border-radius: 4px; overflow: hidden; display: flex; align-items: center; justify-content: center; font-size: 10px; font-weight: 600; text-transform: uppercase; background: var(--press); color: var(--ink) }
.i.pic { background: none; color: inherit } .i img { width: 16px; height: 16px } .flip { filter: invert(1) hue-rotate(180deg) }
.slim { justify-content: center; padding: 0 }
.x { flex: none; width: 24px; height: 24px; border-radius: 6px; display: flex; align-items: center; justify-content: center; color: var(--dim) }
.x:hover { background: var(--press); color: var(--ink) } .t:not(.on) .x { display: none; margin: 0 -4px } .t:not(.on):hover .x { display: flex }
#star { display: none } .t:hover #star, #star.yes, #star.at { display: flex } #star.yes { color: var(--ink) }
#load { position: absolute; left: 8px; right: 8px; bottom: 0; height: 2px } .part { height: 2px; border-radius: 1px; background: var(--red) }
#quit { flex: none; align-self: stretch; display: flex; align-items: center; margin-right: -6px; padding-right: 6px } #quit:hover .b { background: var(--fill); color: var(--ink) }
#files { position: relative } #all { position: absolute; left: 7px; right: 7px; bottom: 3px; height: 2px; border-radius: 1px; background: var(--line) }
#zoom { flex: none; height: 32px; line-height: 32px; padding: 0 8px; border-radius: 8px; font-size: 12px; color: var(--dim) } #zoom:hover { background: var(--fill); color: var(--ink) }
#address { position: absolute; z-index: 2; top: 6px; height: 32px }
#address svg { position: absolute; left: 8px; top: 8px; color: var(--dim) }
#address input { width: 100%; height: 32px; border: 1px solid var(--ring); border-radius: 8px; background: var(--card); padding: 0 12px 0 31px; font: 13px system-ui }
";

/// A drawing made of lines on a square of 16, in the colour of the text around it.
fn icon(path: &str) -> String {
    format!("<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.5 stroke-linecap=round stroke-linejoin=round><path d='{path}'/></svg>")
}

const BACK: &str = "M9.8 3.500L5.300 8l4.5 4.5";
const FORWARD: &str = "M6.2 3.500L10.700 8l-4.5 4.5";
const RELOAD: &str = "M13 8a5 5 0 1 1-1.6-3.700L13 5.800M13 2.500v3.300H9.7";
const CROSS: &str = "M4.5 4.500l7 7M11.5 4.500l-7 7";
const PLUS: &str = "M8 3.500v9M3.5 8h9";
const MINUS: &str = "M3.5 8h9";
const MOST: &str = "M4 4.500h8v7H4z";
const MENU: &str = "M3 4.500h10M3 8h10M3 11.500h10";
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
    let fill = if on { "currentColor" } else { "none" };
    format!("<svg width=16 height=16 viewBox='0 0 16 16' fill={fill} stroke=currentColor stroke-width=1.3 stroke-linejoin=round><path d='M8 1.6l1.95 4.1 4.45.6-3.25 3.1.8 4.45L8 11.7l-3.95 2.15.8-4.45L1.6 6.3l4.45-.6z'/></svg>")
}

/// The lion's nose stands in for a tab's icon while its page loads.
const NOSE: &str = "<svg width=12 height=12 viewBox='0 0 14 14'><path fill=#ff3b2f stroke=#ff3b2f stroke-width=2 stroke-linejoin=round d='M2.5 4.200h9L7 10z'/></svg>";

pub struct Tab<'a> {
    pub id: u64,
    pub title: &'a str,
    /// The page's icon as a `data:` address.
    pub icon: Option<&'a str>,
    pub host: String,
    pub loading: bool,
    pub blank: bool,
    /// Whether the icon is lost on the bar, and has to be shown with its light and dark swapped.
    pub lost: bool,
    /// How far the tab is from its place, while it is dragged or makes room.
    pub slide: f32,
}

pub struct Look<'a> {
    /// Address of the active tab.
    pub url: &'a str,
    /// Whether the address is being typed. An empty tab has its field on the start page.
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
    /// The first visible tab.
    pub from: usize,
    pub strip: Strip,
    /// The button that has the keyboard.
    pub ring: &'a str,
    pub window: f32,
    /// Whether the user's windows have buttons for minimizing and maximizing.
    pub buttons: bool,
}

/// Where the tabs lie. All are equally wide, so switching never moves them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Strip {
    /// Where the first visible tab begins.
    pub start: f32,
    pub width: f32,
    /// Width of the address that stands before crowded tabs. Without it the active tab is the address.
    pub apart: Option<f32>,
    /// How many tabs are visible.
    pub fit: usize,
}

impl Strip {
    /// The layout of `n` tabs in a window this wide, where `extra` is taken by buttons that come and go.
    pub fn new(n: usize, window: f32, extra: f32) -> Strip {
        // The new tab button, the menu, the closing of the window, margins, and a place to grab the window by.
        let grab = if window > 700.0 { 48.0 } else { 0.0 };
        let room = window - FIRST - 32.0 - 2.0 * GAP - 32.0 - 38.0 - extra - grab;
        let width = (room / n as f32 - GAP).min(TAB).floor();
        if width >= WHOLE || n == 1 {
            return Strip { start: FIRST, width, apart: None, fit: n };
        }
        let apart = (room * 0.45).clamp(64.0, SITE).floor();
        let rest = room - apart - GAP;
        let width = (rest / n as f32 - GAP).floor().max(LEAST);
        Strip { start: FIRST + apart + GAP, width, apart: Some(apart), fit: ((rest / (width + GAP)) as usize).clamp(1, n) }
    }

    pub fn step(&self) -> f32 {
        self.width + GAP
    }
}

/// The site an address belongs to, as people say it: without `www.` and without the rest of the address.
pub fn site(url: &str) -> Option<String> {
    let u = Url::parse(url)?;
    match &*u.scheme {
        "http" | "https" => Some(u.authority().trim_start_matches("www.").to_owned()),
        "file" => Some(u.path.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/").to_owned()),
        _ => None,
    }
}

/// The end of a name of a server that is too long for `room` pixels. The end says whose it is, and anybody can put a known name
/// at the beginning of theirs. Letters count as wide as they get, so the end itself never falls off.
pub fn tail(host: &str, room: f32) -> String {
    let wide = |c: char| match c {
        'i' | 'j' | 'l' | '.' | ':' | '-' => 5.0,
        'm' | 'w' => 12.0,
        _ => 8.5,
    };
    if host.chars().map(wide).sum::<f32>() <= room {
        return host.to_owned();
    }
    let mut left = room - 12.0;
    let from = host.char_indices().rev().take_while(|c| {
        left -= wide(c.1);
        left >= 0.0
    }).last().map_or(host.len(), |c| c.0);
    format!("…{}", &host[from..])
}

/// Whether anyone on the way can read what this page sends.
fn open(url: &str) -> bool {
    Url::parse(url).is_some_and(|u| u.scheme == "http" && !local(&u.host))
}

fn sign(t: &Tab) -> String {
    match t.icon {
        _ if t.loading => format!("<div class='i pic'>{NOSE}</div>"),
        _ if t.blank => format!("<div class='i pic'>{}</div>", icon(SEARCH)),
        Some(src) => format!("<div class='i pic'><img{} src='{}'></div>", if t.lost { " class=flip" } else { "" }, escape(src)),
        None => format!("<div class=i>{}</div>", escape(&t.host.chars().chain(t.title.chars()).next().unwrap_or('·').to_string())),
    }
}

/// Paints an icon alone on the bar and tells whether it can't be seen there, like a black drawing on a dark bar.
pub fn lost(src: &str, fonts: &Fonts) -> bool {
    let mut page = page(&format!("{BASE} body {{ background: var(--bar) }}</style><body><svg id=s width=16 height=16></svg><img width=16 height=16 src='{}' style='position: absolute; left: 0; top: 0'>", escape(src)));
    let mut f = Frame::new(17, 16);
    page.update((17.0, 16.0), fonts, None);
    page.paint(1.0, fonts, &mut Glyphs::default(), &mut f, None);
    let light = |p: u32| [(16, 0.2126), (8, 0.7152), (0, 0.0722)].iter().map(|&(s, k)| k * ((p >> s & 255) as f32 / 255.0).powf(2.2)).sum::<f32>() + 0.05;
    // The last column has only the bar.
    let bar = light(f.px[16]);
    let seen = f.px.iter().filter(|&&p| light(p).max(bar) / light(p).min(bar) > 1.8).count();
    seen < 20
}

/// A tab that isn't the address: the icon, and the title if there is room.
fn tab(t: &Tab, current: bool, l: &Look) -> String {
    let slim = l.strip.width < SLIM;
    let head = format!("<div class='t{}{}' id=t{} style='width: {}px{}'>{}", if slim { " slim" } else { "" }, if current { " cur" } else { "" }, t.id, l.strip.width, slide(t), sign(t));
    // A narrow tab has no room for a cross that could be hit by accident; the middle button and Ctrl+W still close it.
    if slim { head + "</div>" } else { format!("{head}<div class=name>{}</div>{}</div>", escape(t.title), cross(t, l)) }
}

/// A moving tab lies over the ones that make room for it.
fn slide(t: &Tab) -> String {
    if t.slide == 0.0 { String::new() } else { format!("; left: {:.1}px", t.slide) }
}

fn cross(t: &Tab, l: &Look) -> String {
    let id = format!("x{}", t.id);
    format!("<div class='x{}' id={id}>{}</div>", if l.ring == id { " at" } else { "" }, icon(CROSS).replace("=16 ", "=14 "))
}

/// The active tab as the address, or the address alone before crowded tabs.
fn current(t: &Tab, l: &Look) -> String {
    let apart = l.strip.apart;
    let width = apart.unwrap_or(l.strip.width);
    let head = match apart {
        Some(w) => format!("<div class='t on' id=apart style='width: {w}px'>"),
        None => format!("<div class='t on' id=t{} style='width: {width}px{}; z-index: 1'>", t.id, slide(t)),
    };
    // Tabs without room for a cross are closed here.
    let cross = if apart.is_none() || l.strip.width < SLIM { cross(t, l) } else { String::new() };
    let sign = if apart.is_none() { sign(t) } else { String::new() };
    if t.blank {
        return format!("{head}<div class=field>{sign}<div class=name>{}</div></div>{cross}</div>", escape(t.title));
    }
    // The site first, and after it what the page is about, or that the way to it is open to others. A scrap of a title tells nothing.
    let room = |s: &str| apart.is_none() && width - 72.0 - 7.0 * s.chars().count() as f32 > 56.0;
    let fits = |s: String| tail(&s, width - 72.0);
    let name = match site(l.url).map(fits) {
        Some(s) if open(l.url) => format!("{}<span class=dim>Not secure</span>", escape(&s)),
        Some(s) if t.title != l.url && room(&s) => format!("{}<span class=dim>{}</span>", escape(&s), escape(t.title)),
        Some(s) => escape(&s),
        None => escape(t.title),
    };
    let sign = if open(l.url) && !t.loading { icon(WARNING) } else { sign };
    let class = |on: bool| if l.ring == "star" { " at" } else if on { " yes" } else { "" };
    let star = l.marked.filter(|_| width >= WHOLE).map(|on| format!("<div class='x{}' id=star>{}</div>", class(on), star(on).replace("=16 ", "=14 "))).unwrap_or_default();
    let load = l.loading.map(|p| format!("<div id=load><div class=part style='width: {:.0}%'></div></div>", p * 100.0)).unwrap_or_default();
    // While the address is being typed, the field with this name is another one.
    let field = if l.typing { "field" } else { "field id=field" };
    format!("{head}<div class={field}>{sign}<div class=name>{name}</div></div>{star}{cross}{load}</div>")
}

pub fn bar(l: &Look) -> String {
    let button = |id: &str, sign: &str, on: bool| format!("<div class='b{}{}' id={id}>{}</div>", if on { "" } else { " off" }, if l.ring == id { " at" } else { "" }, icon(sign));
    let blank = l.tabs[l.at].blank;
    let apart = l.strip.apart.is_some();
    // A new window has only its start page, and nothing to say about it.
    let tabs = if blank && l.tabs.len() == 1 {
        String::new()
    } else {
        let all = l.tabs.iter().enumerate().skip(l.from).take(l.strip.fit).map(|(i, t)| if i == l.at && !apart { current(t, l) } else { tab(t, i == l.at, l) });
        let address = if apart { current(&l.tabs[l.at], l) } else { String::new() };
        address + &all.collect::<String>() + &button("new", PLUS, true)
    };
    let field = if l.typing && !blank {
        // The address opens where it stood, over the other tabs, so nothing moves.
        let wide = FIELD.min(l.window - 12.0);
        let x = if apart { FIRST } else { FIRST + l.at as f32 * l.strip.step() }.min(l.window - wide - 6.0);
        format!("<div id=address style='left: {x}px; width: {wide}px'><input id=field value='{}'>{}</div>", escape(l.url), icon(SEARCH))
    } else {
        String::new()
    };
    let files = l.files.map(|part| {
        let done = part.map(|p| format!("<div id=all><div class=part style='width: {:.0}%'></div></div>", p * 100.0)).unwrap_or_default();
        format!("<div class='b{}' id=files>{}{done}</div>", if l.ring == "files" { " at" } else { "" }, icon(DOWNLOAD))
    }).unwrap_or_default();
    format!(
        "{BASE}{CSS}</style><body><div id=bar{}><div id=nav>{}{}{}</div><div id=tabs>{tabs}</div>{}{files}{}{}{}{field}</div>",
        if blank { " class=blank" } else { "" },
        button("back", BACK, l.back),
        button("forward", FORWARD, l.forward),
        button("reload", if l.loading.is_some() { CROSS } else { RELOAD }, true),
        l.zoom.map(|z| format!("<div id=zoom{}>{:.0}%</div>", if l.ring == "zoom" { " class=at" } else { "" }, z * 100.0)).unwrap_or_default(),
        button("books", MENU, true),
        if l.buttons { button("least", MINUS, true) + &button("most", MOST, true) } else { String::new() },
        // The last one reaches into the corner, so a maximized window closes without aiming.
        format_args!("<div id=quit>{}</div>", button("quit", CROSS, true).replacen(" id=quit", "", 1)),
    )
}

/// The start page: the lion and the address field under it.
pub fn start() -> String {
    format!(
        "{BASE}
        body {{ height: 100vh; background: var(--bar); display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 32px; padding-bottom: 14vh }}
        svg {{ height: 72px }}
        #address {{ width: min(560px, 100% - 48px) }}
        #field {{ display: block; width: 100%; height: 44px; border: 1px solid var(--line); border-radius: 14px; padding: 0 16px; background: var(--card); font: 15px system-ui; cursor: text }}
        </style><body>{}<div id=address><input id=field placeholder='Search or enter address'></div>",
        mark()
    )
}

/// The bar for finding text on the page.
pub fn find(text: &str, (at, all): (usize, usize)) -> String {
    let count = if text.is_empty() { String::new() } else if all == 0 { "No matches".into() } else { format!("{at} of {all}") };
    format!(
        "{BASE}{POPUP}
        body {{ height: 42px; display: flex; align-items: center; padding: 0 5px }}
        #query {{ flex: 1; min-width: 0; border: 0; background: none; padding: 0 8px }} #count {{ flex: none; padding: 0 8px; font-size: 12px; color: {} }}
        </style><body><input id=query placeholder='Find on this page' value='{}'><div id=count>{count}</div><div class=b id=prev>{}</div><div class=b id=next>{}</div><div class=b id=close>{}</div>",
        if all == 0 { "var(--alert)" } else { "var(--dim)" },
        escape(text),
        icon(HIGHER),
        icon(LOWER),
        icon(CROSS)
    )
}

/// Height of a short note.
pub const NOTE: f32 = 28.0;

/// A short note over the page: the address of a link, the name of a button, or a message. `more` is quieter.
pub fn bubble(text: &str, more: &str) -> String {
    let more = if more.is_empty() { String::new() } else { format!("<span class=dim>{}</span>", escape(more)) };
    format!("{BASE} html {{ border: 1px solid var(--line); border-radius: 8px }} body {{ height: 26px; line-height: 26px; padding: 0 9px; font-size: 12px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis }} .dim {{ margin-left: 8px }}</style><body>{}{more}", escape(text))
}

/// Corner radius of what floats over the page, and of small notes. The browser cuts the corners and casts the shadow.
pub const ROUND: f32 = 14.0;
pub const SMALL: f32 = 8.0;

/// What popups have in common.
const POPUP: &str = "
html { border: 1px solid var(--line); border-radius: 14px }
button { display: flex; align-items: center; gap: 6px; font: 13px system-ui; border: 0; border-radius: 8px; background: none; color: var(--ink); height: 32px; padding: 0 12px }
button:hover { background: var(--fill) } button:active { background: var(--press) } button:focus-visible { outline: 2px solid var(--ring); outline-offset: -2px }
#query, #hex, #name, #password { height: 32px; border: 1px solid transparent; border-radius: 8px; padding: 0 11px; font: 13px system-ui; background: var(--fill) } :is(#hex, #name, #password):focus { border-color: var(--ring) }
.c { flex: none; display: flex; align-items: center; padding: 2px; border-radius: 8px; background: var(--fill) } .c button { height: 28px; border-radius: 6px; justify-content: center; color: var(--dim) }
.c button:hover { background: none; color: var(--ink) } .c .on, .c .on:hover { background: var(--on); color: var(--ink) }
.plain { background: var(--fill) } .plain:hover { background: var(--press) } .sure, .sure:hover { background: var(--fill); color: var(--alert); font-weight: 500 }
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
        "{BASE}{POPUP} body {{ padding: 5px }}
        .o {{ height: 28px; line-height: 28px; padding: 0 10px; border-radius: 8px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis }}
        .o:hover, .o.on {{ background: var(--fill) }} .o.on {{ font-weight: 500 }}
        .o.d {{ color: var(--off); background: none }} .o.g {{ color: var(--dim); font-size: 12px; font-weight: 500; background: none }}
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
    /// Quieter words right after the title.
    pub after: &'a str,
    pub side: &'a str,
    /// A drawing before the title.
    pub sign: &'a str,
    pub star: bool,
    /// Progress of a download, from 0 to 1.
    pub part: Option<f32>,
    /// Whether there is a file to show in its folder.
    pub file: bool,
    /// Whether the row can be removed.
    pub close: bool,
}

/// Height of a suggestion.
pub const LINE: f32 = 36.0;

const ROWS: &str = "
.o { display: flex; align-items: center; gap: 12px; min-height: 36px; padding: 0 10px; border-radius: 8px }
.o > svg { color: var(--dim) } .o:hover, .o.on { background: var(--fill) }
.main { flex: 1; min-width: 0 }
.n, .u { overflow: hidden; white-space: nowrap; text-overflow: ellipsis }
.u { font-size: 12px; color: var(--dim); line-height: 16px } .n .dim { margin-left: 8px }
.v { flex: none; font-size: 12px; color: var(--dim) }
.x { flex: none; width: 24px; height: 24px; margin-right: -4px; border-radius: 6px; display: flex; align-items: center; justify-content: center; color: var(--dim); visibility: hidden }
.o:hover .x, .on .x { visibility: visible } .x:hover { background: var(--press); color: var(--ink) }
.p { height: 2px; margin: 5px 0 3px; border-radius: 1px; background: var(--line) } .q { height: 2px; border-radius: 1px; background: var(--red) }
.h { padding: 12px 10px 4px; font-size: 12px; font-weight: 500; color: var(--dim) }
";

fn rows(list: &[Row]) -> String {
    let row = |(i, r): (usize, &Row)| {
        let head = if r.head.is_empty() { String::new() } else { format!("<div class=h>{}</div>", escape(r.head)) };
        let under = if r.under.is_empty() { String::new() } else { format!("<div class=u>{}</div>", escape(r.under)) };
        let side = if r.side.is_empty() { String::new() } else { format!("<div class=v>{}</div>", escape(r.side)) };
        let after = if r.after.is_empty() { String::new() } else { format!("<span class=dim>{}</span>", escape(r.after)) };
        format!(
            "{head}<div class=o id=o{i}>{}<div class=main><div class=n>{}{after}</div>{under}{}</div>{side}{}{}{}</div>",
            if r.sign.is_empty() { String::new() } else { icon(r.sign) },
            escape(r.title),
            r.part.map(|p| format!("<div class=p><div class=q style='width:{:.0}%'></div></div>", p * 100.0)).unwrap_or_default(),
            if r.star { star(true).replace("=16 ", "=14 ") } else { String::new() },
            if r.file { format!("<div class=x id=f{i}>{}</div>", icon(FOLDER).replace("=16 ", "=14 ")) } else { String::new() },
            if r.close { format!("<div class=x id=x{i}>{}</div>", icon(CROSS).replace("=16 ", "=14 ")) } else { String::new() }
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
        #top {{ display: flex; align-items: center; height: 32px }} #title {{ flex: 1; text-align: center; font-weight: 500 }}
        #grid {{ display: grid; grid-template-columns: repeat({columns}, 1fr); grid-auto-rows: 1fr; height: 234px }}
        .w {{ text-align: center; font-size: 12px; color: var(--dim); line-height: 32px }}
        .d {{ display: flex; align-items: center; justify-content: center; border-radius: 8px; border: 1px solid transparent }}
        .d:hover {{ background: var(--fill) }} .out {{ color: var(--dim) }} .now {{ font-weight: 600; text-decoration: underline }} .off {{ color: var(--off); background: none }}
        .d.on {{ background: var(--press); font-weight: 600 }} .d.at {{ border-color: var(--ring) }}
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
        label {{ display: flex; align-items: center; height: 30px }} span {{ width: 76px; color: var(--dim) }}
        input[type=range] {{ appearance: none; flex: 1; min-width: 0; margin: 0; height: 16px; border-radius: 8px; accent-color: #fff; outline: 1px solid var(--line) }}
        input[type=range]:focus-visible {{ outline: 2px solid var(--ring); outline-offset: 1px }}
        #h {{ background: linear-gradient(to right, #f00, #ff0 16.7%, #0f0 33.3%, #0ff 50%, #00f 66.7%, #f0f 83.3%, #f00) }}
        #row {{ display: flex; align-items: center; gap: 8px; margin: 8px 0 }}
        #now {{ width: 68px; height: 32px; border-radius: 8px; border: 1px solid var(--line) }} #hex {{ flex: 1; min-width: 0 }}
        #all {{ display: grid; grid-template-columns: repeat(6, 1fr); gap: 5px }} .w {{ height: 22px; border-radius: 6px; border: 1px solid var(--line) }} .w:hover {{ border-color: var(--ring) }}
        </style><body>{}{}{}<div id=row><div id=now></div><input id=hex value='{now}'></div><div id=all>{swatches}</div>",
        slider("h", "Hue", 360),
        slider("s", "Saturation", 100),
        slider("v", "Brightness", 100)
    )
}

/// Suggestions under the address field.
pub fn hints(list: &[Row]) -> String {
    format!("{BASE}{POPUP}{ROWS} body {{ padding: 5px }}</style><body>{}", rows(list))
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
        "{BASE}{POPUP}{ROWS} body {{ padding: 5px }} .o {{ min-height: 32px }} .r {{ height: 1px; margin: 4px 10px; background: var(--line) }}</style><body>{}",
        items.iter().enumerate().map(row).collect::<String>()
    )
}

/// The sign of a two-finger swipe that goes back or forward once the fingers lift.
pub fn swipe(back: bool, ready: bool) -> String {
    let color = if ready { "ink" } else { "off" };
    format!("{BASE} body {{ height: 40px; display: flex; align-items: center; justify-content: center; color: var(--{color}) }}</style><body>{}", icon(if back { BACK } else { FORWARD }))
}

/// A panel with sections `names`. `foot` holds the buttons at the bottom: an identifier, a label and a question to ask first.
#[allow(clippy::too_many_arguments)]
pub fn panel(names: &[&str], at: usize, hint: &str, query: &str, list: &[Row], empty: &str, foot: &[(&str, &str, &str)], armed: Option<&str>) -> String {
    let tab = |(i, n): (usize, &&str)| format!("<button{} id=s{i}>{n}</button>", if i == at { " class=on" } else { "" });
    let button = |(id, name, ask): &(&str, &str, &str)| if armed == Some(id) { format!("<button class=sure id={id}>{ask}</button>") } else { format!("<button id={id}>{name}</button>") };
    let body = if list.is_empty() { format!("<div id=none>{empty}</div>") } else { rows(list) };
    let foot: String = foot.iter().map(button).collect();
    format!(
        "{BASE}{POPUP}{ROWS}
        body {{ height: calc(100vh - 2px); display: flex; flex-direction: column }}
        #names {{ margin: 11px 11px 0 }} #names button {{ flex: 1 }}
        #query {{ flex: none; margin: 8px 11px }}
        #rows {{ flex: 1; min-height: 0; overflow-y: auto; padding: 0 11px 11px }} .o {{ min-height: 44px }}
        #none {{ padding: 24px 10px; color: var(--dim); line-height: 20px }}
        #foot {{ flex: none; display: flex; gap: 4px; padding: 7px; border-top: 1px solid var(--line) }} #foot button {{ color: var(--dim) }} #foot .sure {{ color: var(--alert) }} #foot #ok {{ background: var(--fill); color: var(--ink) }}
        </style><body><div id=names class=c>{}</div><input id=query placeholder='{hint}' value='{}'><div id=rows>{body}</div>{}",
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

/// The sheet with settings. A choice is a groove, and the current one lies on top.
#[allow(clippy::too_many_arguments)]
pub fn settings(look: usize, engine: usize, restore: bool, zoom: f32, folder: &str, data: &[Data], armed: Option<&str>) -> String {
    let choice = |id: &str, names: &[&str], at: usize| {
        let one = |(i, n): (usize, &&str)| format!("<button id={id}{i}{}>{n}</button>", if i == at { " class=on" } else { "" });
        format!("<div class=c>{}</div>", names.iter().enumerate().map(one).collect::<String>())
    };
    let row = |title: &str, now: &str, control: &str| format!("<div class='r'><div class=l>{title}{}</div>{control}</div>", if now.is_empty() { String::new() } else { format!("<div class=u>{}</div>", escape(now)) });
    let engines: Vec<&str> = ENGINES.iter().map(|e| e.0).collect();
    let steps = format!("<div class=c><button id=less aria-label=Smaller>{}</button><div id=size>{:.0}%</div><button id=more aria-label=Bigger>{}</button></div>", icon(MINUS), zoom * 100.0, icon(PLUS));
    let clear = |d: &Data| {
        if armed == Some(d.id) {
            // The question stands where the button was, and the way out comes first.
            return format!("<div class='r ask'><div class=l>{}<div class=u>{}</div></div><div class=c2><button class=plain id=keep>Keep</button><button class=sure id={}>{}</button></div></div>", d.title, escape(&d.ask), d.id, d.act);
        }
        row(d.title, &d.now, &format!("<button class=plain id={}>Delete…</button>", d.id))
    };
    format!(
        "{BASE}{POPUP}
        body {{ height: calc(100vh - 2px); overflow-y: auto }} #all {{ padding: 15px 23px 15px }}
        #top {{ display: flex; align-items: center; margin: 0 -8px 8px 0 }} h1 {{ flex: 1; margin: 0; font-size: 15px; font-weight: 600 }} #done {{ width: 32px; padding: 0; justify-content: center; color: var(--dim) }}
        .r {{ display: flex; align-items: center; flex-wrap: wrap; gap: 4px 16px; min-height: 48px; padding: 8px 0 }} .r.cut {{ border-top: 1px solid var(--line); margin-top: 8px; padding-top: 16px }}
        .l {{ flex: 1; min-width: 130px }} .u {{ font-size: 12px; line-height: 18px; color: var(--dim); overflow-wrap: anywhere }}
        #size {{ width: 44px; text-align: center }} #less, #more {{ padding: 0; width: 28px }}
        .ask {{ align-items: flex-end }} .c2 {{ flex: none; display: flex; gap: 8px; margin-left: auto }}
        </style><body><div id=all><div id=top><h1>Settings</h1><button id=done aria-label=Close>{}</button></div>{}{}{}{}{}{}</div>",
        icon(CROSS),
        row("Appearance", "", &choice("look", &["System", "Light", "Dark"], look)),
        row("Search with", "", &choice("engine", &engines, engine)),
        row("Start with", "Last tabs also keep you signed in to sites", &choice("start", &["Start page", "Last tabs"], usize::from(restore))),
        row("Page zoom", "", &steps),
        row("Downloads", folder, "<button class=plain id=folder>Change…</button>"),
        data.iter().map(clear).collect::<String>().replacen("class='r", "class='r cut", 1)
    )
}

/// The question of a script. The site signs it, so that nobody takes it for the browser's own words.
pub fn question(host: &str, text: &str, q: &Question, again: bool) -> String {
    let field = if let Question::Text(first) = q { format!("<input id=query value='{}'>", escape(first)) } else { String::new() };
    let button = |show: bool, html: &'static str| if show { html } else { "" };
    format!(
        "{BASE}{POPUP}
        #all {{ padding: 15px 19px 15px }} #who {{ font-size: 12px; line-height: 16px; color: var(--dim); overflow: hidden; text-overflow: ellipsis; white-space: nowrap }}
        #text {{ margin: 6px 0 16px; line-height: 20px; max-height: 45vh; overflow-y: auto; white-space: pre-wrap; overflow-wrap: anywhere }} #query {{ display: block; box-sizing: border-box; width: 100%; margin-bottom: 16px }}
        #foot {{ display: flex; gap: 8px; justify-content: flex-end }} #enough {{ margin: 0 auto 0 -12px; color: var(--dim) }}
        </style><body><div id=all><div id=who>{}</div><div id=text>{}</div>{field}<div id=foot>{}{}<button class=plain id=ok>{}</button></div></div>",
        if host.is_empty() { "This page".into() } else { escape(&tail(host, 370.0)) },
        escape(text),
        button(again, "<button id=enough>Stop asking</button>"),
        match q {
            Question::Tell => "",
            Question::Leave => "<button id=no>Stay</button>",
            _ => "<button id=no>Cancel</button>",
        },
        if *q == Question::Leave { "Leave" } else { "OK" },
    )
}

/// The question for a name and a password. The whole address of the server is shown, because its end says whose it is.
pub fn login(host: &str, private: bool, refused: bool) -> String {
    let line = |show: bool, class: &str, text: &str| if show { format!("<div class={class}>{text}</div>") } else { String::new() };
    format!(
        "{BASE}{POPUP}
        #all {{ padding: 15px 19px 15px }} #who {{ line-height: 20px; overflow-wrap: anywhere }} #who b {{ font-weight: 600 }}
        .u {{ margin-top: 4px; font-size: 12px; line-height: 18px; color: var(--dim) }} .bad {{ color: var(--alert) }}
        input {{ display: block; box-sizing: border-box; width: 100%; margin-top: 8px }} .u + input, #who + input {{ margin-top: 14px }}
        #foot {{ display: flex; gap: 8px; justify-content: flex-end; margin-top: 16px }}
        </style><body><div id=all><div id=who>Sign in to <b>{}</b></div>{}{}<input id=name placeholder=Name><input id=password type=password placeholder=Password><div id=foot><button id=no>Cancel</button><button class=plain id=ok>Sign in</button></div></div>",
        escape(host),
        line(refused, "'u bad'", "The server didn't accept that name or password."),
        line(!private, "u", "The connection isn't encrypted: others on the network can read the password."),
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
        _ if has(&["end of file", "reset by peer"]) => ("The site closed the connection", "It hung up before saying anything. It may have trouble of its own, or turn some visitors away.", false),
        _ if has(&["alert", "incompatible"]) => ("No secure connection", "The site and the browser didn't agree on a way to encrypt it, so nothing was sent.", false),
        _ if has(&["certificate", "tls", "handshake"]) => ("This connection can't be trusted", "The site couldn't prove that it is what it claims to be, so nothing was sent to it.", false),
        _ => ("This page can't be opened", "The connection broke before the page arrived.", false),
    };
    let mut query = String::from(engine);
    urlencode(&url.host, &mut query);
    let search = if search { format!("<a class=second href='{query}'>Search for {}</a>", escape(&url.host)) } else { String::new() };
    trouble(title, text, url, &format!("{search}<details><summary>Details</summary><div>{}</div><div>{}</div></details>", escape(&url.to_string()), escape(why)))
}

/// Takes the place of a page that crashed.
pub fn crashed(url: &Url, alone: bool) -> String {
    trouble("This page crashed", if alone { "Rustafari hit a bug while showing it." } else { "Rustafari hit a bug while showing it. Your other tabs are fine." }, url, "")
}

fn trouble(title: &str, text: &str, url: &Url, more: &str) -> String {
    format!(
        "{BASE}
        body {{ background: var(--bar); padding: 20vh 24px 0; text-align: center; user-select: auto }} svg {{ margin: 0 auto 24px; height: 48px }}
        h1 {{ font-size: 20px; font-weight: 600; margin: 0 0 8px }} p {{ margin: 0 auto 24px; max-width: 440px; font-size: 15px; line-height: 22px; color: var(--dim) }}
        a {{ display: inline-block; margin: 0 4px; padding: 0 16px; line-height: 36px; border-radius: 8px; background: var(--press); color: var(--ink); text-decoration: none }}
        a.second {{ background: none; color: var(--dim) }} a:hover {{ background: var(--press); color: var(--ink) }} a:focus-visible {{ outline: 2px solid var(--ring); outline-offset: 2px }}
        details {{ margin: 32px auto 0; max-width: 560px; font-size: 12px; line-height: 18px; color: var(--dim); overflow-wrap: anywhere }} details * {{ user-select: text }} summary {{ cursor: pointer }}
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
    fn a_long_name_shows_its_end() {
        assert_eq!(tail("example.com", 120.0), "example.com");
        assert!(tail("accounts.known-bank.example.session.evil.example", 150.0).ends_with(".evil.example"));
        assert!(tail(&("known-bank-example-".repeat(9) + "evil.example"), 150.0).ends_with("evil.example"));
        assert!(tail(&("w".repeat(60) + ".example"), 150.0).ends_with("ww.example"));
    }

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
