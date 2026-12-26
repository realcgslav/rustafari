//! `CSSStyleDeclaration`: atrybut `style`, wartości obliczone i deklaracje reguł.

use crate::{
    frames,
    iface::{self, Attr, Method},
    mutate,
    world::{R, arg_text, as_node, dom_err, part, this_element, world, wrap},
};
use rf_css::{
    lexer::{Lexer, Token},
    sheet,
};
use rf_dom::NodeId;
use rf_js::{Args, HostClass, Marker, ObjId, PropKey, Value, Vm};
use std::{any::Any, borrow::Cow, collections::HashSet, rc::Rc, sync::OnceLock};

/// Właściwości, które przeglądarki znają, także te, których silnik jeszcze nie rysuje.
/// Skrypty sprawdzają ich obecność i liczą na to, że zapisana wartość wróci.
const KNOWN: &str = "accent-color align-content align-items align-self alignment-baseline all animation animation-composition animation-delay animation-direction animation-duration animation-fill-mode \
animation-iteration-count animation-name animation-play-state animation-range animation-range-end animation-range-start animation-timeline animation-timing-function appearance aspect-ratio backdrop-filter backface-visibility background \
background-attachment background-blend-mode background-clip background-color background-image background-origin background-position background-position-x background-position-y background-repeat \
background-size baseline-shift block-size border border-block border-block-color border-block-end border-block-end-color border-block-end-style border-block-end-width border-block-start \
border-block-start-color border-block-start-style border-block-start-width border-block-style border-block-width border-bottom border-bottom-color border-bottom-left-radius border-bottom-right-radius \
border-bottom-style border-bottom-width border-collapse border-color border-end-end-radius border-end-start-radius border-image border-image-outset border-image-repeat border-image-slice \
border-image-source border-image-width border-inline border-inline-color border-inline-end border-inline-end-color border-inline-end-style border-inline-end-width border-inline-start \
border-inline-start-color border-inline-start-style border-inline-start-width border-inline-style border-inline-width border-left border-left-color border-left-style border-left-width border-radius \
border-right border-right-color border-right-style border-right-width border-spacing border-start-end-radius border-start-start-radius border-style border-top border-top-color border-top-left-radius \
border-top-right-radius border-top-style border-top-width border-width bottom box-decoration-break box-shadow box-sizing break-after break-before break-inside caption-side caret-color clear clip clip-path \
clip-rule color color-interpolation color-interpolation-filters color-scheme column-count column-fill column-gap column-rule column-rule-color column-rule-style column-rule-width column-span column-width \
columns contain contain-intrinsic-block-size contain-intrinsic-height contain-intrinsic-inline-size contain-intrinsic-size contain-intrinsic-width container container-name container-type content \
content-visibility counter-increment counter-reset counter-set cursor cx cy d direction display dominant-baseline empty-cells fill fill-opacity fill-rule filter flex flex-basis flex-direction flex-flow \
flex-grow flex-shrink flex-wrap float flood-color flood-opacity font font-family font-feature-settings font-kerning font-optical-sizing font-palette font-size font-size-adjust font-stretch font-style \
font-synthesis font-variant font-variant-alternates font-variant-caps font-variant-east-asian font-variant-ligatures font-variant-numeric font-variant-position font-variation-settings font-weight \
forced-color-adjust gap grid grid-area grid-auto-columns grid-auto-flow grid-auto-rows grid-column grid-column-end grid-column-gap grid-column-start grid-gap grid-row grid-row-end grid-row-gap \
grid-row-start grid-template grid-template-areas grid-template-columns grid-template-rows height hyphenate-character hyphenate-limit-chars hyphens image-orientation image-rendering inline-size inset inset-block inset-block-end \
inset-block-start inset-inline inset-inline-end inset-inline-start isolation justify-content justify-items justify-self left letter-spacing lighting-color line-break line-clamp line-height list-style \
list-style-image list-style-position list-style-type margin margin-block margin-block-end margin-block-start margin-bottom margin-inline margin-inline-end margin-inline-start margin-left margin-right \
margin-top marker marker-end marker-mid marker-start mask mask-border mask-border-mode mask-border-outset mask-border-repeat mask-border-slice mask-border-source mask-border-width mask-clip mask-composite mask-image mask-mode mask-origin mask-position mask-repeat mask-size mask-type max-block-size max-height max-inline-size \
max-width min-block-size min-height min-inline-size min-width mix-blend-mode object-fit object-position object-view-box offset offset-anchor offset-distance offset-path offset-position offset-rotate opacity order orphans \
outline outline-color outline-offset outline-style outline-width overflow overflow-anchor overflow-clip-margin overflow-wrap overflow-x overflow-y overscroll-behavior overscroll-behavior-x \
overscroll-behavior-y padding padding-block padding-block-end padding-block-start padding-bottom padding-inline padding-inline-end padding-inline-start padding-left padding-right padding-top page \
paint-order perspective perspective-origin place-content place-items place-self pointer-events position print-color-adjust quotes r resize right rotate row-gap ruby-position rx ry scale scroll-behavior \
scroll-margin scroll-margin-block scroll-margin-bottom scroll-margin-inline scroll-margin-left scroll-margin-right scroll-margin-top scroll-padding scroll-padding-block scroll-padding-bottom \
scroll-padding-inline scroll-padding-left scroll-padding-right scroll-padding-top scroll-snap-align scroll-snap-stop scroll-snap-type scroll-timeline scroll-timeline-axis scroll-timeline-name scrollbar-color scrollbar-gutter scrollbar-width shape-image-threshold \
shape-margin shape-outside shape-rendering speak src stop-color stop-opacity stroke stroke-dasharray stroke-dashoffset stroke-linecap stroke-linejoin stroke-miterlimit stroke-opacity stroke-width tab-size \
table-layout text-align text-align-last text-anchor text-autospace text-combine-upright text-decoration text-decoration-color text-decoration-inset text-decoration-line text-decoration-skip-ink text-decoration-skip-spaces text-decoration-style \
text-decoration-thickness text-emphasis text-emphasis-color text-emphasis-position text-emphasis-style text-indent text-justify text-orientation text-overflow text-rendering text-shadow text-size-adjust text-transform \
text-underline-offset text-underline-position text-wrap text-wrap-mode text-wrap-style timeline-scope top touch-action transform transform-box transform-origin transform-style transition transition-behavior \
transition-delay transition-duration transition-property transition-timing-function translate unicode-bidi unicode-range user-select vector-effect vertical-align view-timeline view-timeline-axis view-timeline-inset view-timeline-name view-transition-name visibility white-space \
white-space-collapse white-space-trim widows width will-change word-break word-spacing word-wrap writing-mode x y z-index zoom \
-webkit-appearance -webkit-background-clip -webkit-box-align -webkit-box-direction -webkit-box-flex -webkit-box-orient -webkit-box-pack -webkit-box-shadow -webkit-font-smoothing -webkit-line-clamp \
-webkit-mask -webkit-mask-box-image -webkit-mask-image -webkit-mask-position -webkit-mask-repeat -webkit-mask-size -webkit-tap-highlight-color -webkit-text-fill-color -webkit-text-size-adjust -webkit-text-stroke \
-webkit-text-stroke-color -webkit-text-stroke-width -webkit-transform -webkit-transform-origin -webkit-transition -webkit-animation -webkit-animation-name -webkit-user-select -webkit-user-drag \
-webkit-overflow-scrolling -webkit-filter -webkit-backdrop-filter -webkit-perspective -webkit-transform-style -webkit-backface-visibility -webkit-flex -webkit-border-radius -webkit-box-sizing \
text-box text-box-trim text-box-edge line-clamp max-lines continue block-ellipsis \
anchor-name anchor-scope position-anchor position-area position-try position-try-order position-try-fallbacks position-visibility \
column-rule-break column-rule-visibility-items column-rule-inset column-rule-inset-start column-rule-inset-end column-rule-inset-cap column-rule-inset-junction column-rule-inset-cap-start \
column-rule-inset-cap-end column-rule-inset-junction-start column-rule-inset-junction-end row-rule row-rule-width row-rule-style row-rule-color row-rule-break row-rule-visibility-items \
row-rule-inset row-rule-inset-start row-rule-inset-end row-rule-inset-cap row-rule-inset-junction row-rule-inset-cap-start row-rule-inset-cap-end row-rule-inset-junction-start \
row-rule-inset-junction-end rule rule-width rule-style rule-color rule-break rule-visibility-items rule-inset rule-inset-start rule-inset-end rule-inset-cap rule-inset-junction rule-overlap";

fn known(name: &str) -> bool {
    static SET: OnceLock<HashSet<&str>> = OnceLock::new();
    name.starts_with("--") && name.len() > 2 || SET.get_or_init(|| KNOWN.split_ascii_whitespace().collect()).contains(name)
}

// --- Lista deklaracji ---

#[derive(Clone, PartialEq, Debug)]
struct Decl {
    name: String,
    value: String,
    important: bool,
}

/// Skróty, które rozkładamy na części: cztery boki albo dwie osie.
const SIDES: &[(&str, &[&str])] = &[
    ("margin", &["margin-top", "margin-right", "margin-bottom", "margin-left"]),
    ("padding", &["padding-top", "padding-right", "padding-bottom", "padding-left"]),
    ("inset", &["top", "right", "bottom", "left"]),
    ("border-width", &["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"]),
    ("border-style", &["border-top-style", "border-right-style", "border-bottom-style", "border-left-style"]),
    ("border-color", &["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"]),
    ("border-radius", &["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"]),
    ("overflow", &["overflow-x", "overflow-y"]),
    ("gap", &["row-gap", "column-gap"]),
    ("overscroll-behavior", &["overscroll-behavior-x", "overscroll-behavior-y"]),
];
/// Skróty z grubością, stylem i kolorem.
const LINES: &[&str] = &["border-top", "border-right", "border-bottom", "border-left", "outline"];
/// What the omitted parts of such a shorthand mean. Written as values, because a keyword such as `initial` can't stand
/// inside a shorthand, and pages copy rules by putting `cssText` into another sheet.
const PLAIN: [&str; 3] = ["medium", "none", "currentcolor"];

/// Keywords which may only be the whole value of a declaration.
fn wide(value: &str) -> bool {
    matches!(value, "inherit" | "initial" | "unset" | "revert" | "revert-layer")
}

fn tokens(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0, None);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c.is_ascii_whitespace() && depth <= 0 => {
                if let Some(f) = from.take() {
                    out.push(&s[f..i]);
                }
                continue;
            }
            _ => {}
        }
        from.get_or_insert(i);
    }
    if let Some(f) = from {
        out.push(&s[f..]);
    }
    out
}

/// Width, style and colour in a fixed order.
fn line(value: &str) -> [String; 3] {
    const STYLES: &[&str] = &["none", "hidden", "dotted", "dashed", "solid", "double", "groove", "ridge", "inset", "outset", "auto"];
    let mut out = PLAIN.map(str::to_owned);
    for t in tokens(value) {
        let i = if STYLES.contains(&t) {
            1
        } else if t.starts_with(|c: char| c.is_ascii_digit() || c == '.') || matches!(t, "thin" | "medium" | "thick") || t.starts_with("calc(") {
            0
        } else {
            2
        };
        out[i] = t.to_owned();
    }
    out
}

fn split(name: &str, value: &str) -> Option<Vec<(String, String)>> {
    if value.contains("var(") {
        return None;
    }
    if let Some((_, parts)) = SIDES.iter().find(|s| s.0 == name) {
        let t = tokens(value);
        if t.is_empty() || t.len() > parts.len() || t.contains(&"/") {
            return None;
        }
        let at = |i: usize| if parts.len() == 2 { t.get(i).unwrap_or(&t[0]) } else { t.get(i).or(t.get(i.wrapping_sub(2))).unwrap_or(&t[0]) };
        return Some(parts.iter().enumerate().map(|(i, p)| (p.to_string(), at(i).to_string())).collect());
    }
    let sides: Vec<&str> = if name == "border" { LINES[..4].to_vec() } else { LINES.iter().copied().filter(|l| *l == name).collect() };
    if sides.is_empty() {
        return None;
    }
    let l = if wide(value) { [value, value, value].map(str::to_owned) } else { line(value) };
    Some(sides.iter().flat_map(|s| ["width", "style", "color"].iter().zip(&l).map(move |(p, v)| (format!("{s}-{p}"), v.clone()))).collect())
}

fn find<'a>(list: &'a [Decl], name: &str) -> Option<&'a Decl> {
    list.iter().rfind(|d| d.name == name)
}

/// Puts a shorthand together from its parts, when all of them are on the list, equally important and fit into one value.
fn join(list: &[Decl], name: &str) -> Option<(String, bool)> {
    let get = |names: &[String]| -> Option<(Vec<String>, bool)> {
        let found: Vec<&Decl> = names.iter().map(|n| find(list, n)).collect::<Option<_>>()?;
        let important = found[0].important;
        let fits = !found.iter().any(|d| wide(&d.value)) || found.iter().all(|d| d.value == found[0].value);
        (fits && found.iter().all(|d| d.important == important)).then(|| (found.iter().map(|d| d.value.clone()).collect(), important))
    };
    if let Some((_, parts)) = SIDES.iter().find(|s| s.0 == name) {
        let (v, i) = get(&parts.iter().map(|p| p.to_string()).collect::<Vec<_>>())?;
        let n = if v.len() == 2 {
            if v[0] == v[1] { 1 } else { 2 }
        } else if v[1] != v[3] {
            4
        } else if v[0] != v[2] {
            3
        } else if v[0] != v[1] {
            2
        } else {
            1
        };
        return Some((v[..n].join(" "), i));
    }
    let of = |side: &str| get(&["width", "style", "color"].map(|p| format!("{side}-{p}")));
    let show = |v: Vec<String>| {
        if wide(&v[0]) {
            return v[0].clone();
        }
        let kept: Vec<&str> = v.iter().zip(PLAIN).filter(|(v, plain)| v != plain).map(|(v, _)| &**v).collect();
        if kept.is_empty() { "none".into() } else { kept.join(" ") }
    };
    if name == "border" {
        let all: Vec<_> = LINES[..4].iter().map(|s| of(s)).collect::<Option<_>>()?;
        return all.windows(2).all(|w| w[0] == w[1]).then(|| (show(all[0].0.clone()), all[0].1));
    }
    if LINES.contains(&name) {
        return of(name).map(|(v, i)| (show(v), i));
    }
    None
}

/// Closes the brackets and quotes which the value left open. CSS allows that at its end, and pages do write
/// `width = "calc(100% - 8px"`, but among other declarations such a value would swallow those behind it.
fn closed(value: &str) -> Cow<'_, str> {
    let (mut open, mut quote, mut skip) = (Vec::new(), None, false);
    for c in value.chars() {
        match c {
            _ if skip => skip = false,
            '\\' => skip = true,
            c if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '"' | '\'' => quote = Some(c),
            '(' => open.push(')'),
            '[' => open.push(']'),
            '{' => open.push('}'),
            c if open.last() == Some(&c) => _ = open.pop(),
            _ => {}
        }
    }
    if quote.is_none() && open.is_empty() { value.into() } else { value.chars().chain(quote).chain(open.into_iter().rev()).collect::<String>().into() }
}

/// Colours and numbers written like in Chrome.
fn tidy(name: &str, value: &str) -> String {
    let v = &*closed(value.trim());
    if name.starts_with("--") {
        return v.to_owned();
    }
    if name.ends_with("color")
        && let Some(c) = v.strip_prefix('#').and_then(rf_css::Color::from_hex)
    {
        return c.css();
    }
    // Kolor zapisujemy tak jak przeglądarki, ze spacjami po przecinkach.
    if name.ends_with("color") && v.starts_with("rgb") && v.contains(',') && !v[4..].contains('(') {
        return v.split(',').map(str::trim).collect::<Vec<_>>().join(", ");
    }
    if let Some(v) = rf_css::timeline::canonical(name, v) {
        return v;
    }
    let word = !v.contains(['(', '"', '\'', ' ', ',', '/']);
    if v == "0" && (name == "top" || name == "left" || name == "right" || name == "bottom" || name.contains("width") || name.contains("height") || name.starts_with("margin") || name.starts_with("padding") || name.contains("gap") || name.contains("radius") || name == "font-size") && name != "line-height" {
        return "0px".into();
    }
    let v = if word && !v.starts_with("--") && name != "animation" && !name.contains("name") && !name.contains("family") && !name.contains("area") && !name.starts_with("grid") { v.to_ascii_lowercase() } else { v.split_ascii_whitespace().collect::<Vec<_>>().join(" ") };
    if v.starts_with('.') { format!("0{v}") } else if v.starts_with("-.") { format!("-0{}", &v[1..]) } else { v }
}

/// Dopisuje deklarację. Zwraca, czy lista się zmieniła.
fn put(list: &mut Vec<Decl>, name: &str, value: &str, important: bool) -> bool {
    let value = tidy(name, value);
    let parts = split(name, &value).unwrap_or_else(|| {
        // Skrót zapisany w całości zastępuje swoje części.
        let own = rf_css::style::parts(name);
        list.retain(|d| d.name == name || !own.contains(&&*d.name));
        vec![(name.to_owned(), value.clone())]
    });
    let mut changed = false;
    for (name, value) in parts {
        let value = tidy(&name, &value);
        match list.iter_mut().rfind(|d| d.name == name) {
            Some(d) if d.value == value && d.important == important => {}
            Some(d) => {
                (d.value, d.important) = (value, important);
                changed = true;
            }
            None => {
                list.push(Decl { name, value, important });
                changed = true;
            }
        }
    }
    changed
}

fn valid(name: &str, value: &str) -> bool {
    // O właściwościach, których silnik nie zna, nie potrafimy orzec, więc wierzymy stronie.
    known(name) && !value.trim().is_empty() && (rf_css::style::parts(name).is_empty() || sheet::accepts(name, value))
}

/// Wartość po uporządkowaniu albo `None`, gdy jest błędna.
pub(crate) fn check(name: &str, value: &str) -> Option<String> {
    valid(name, value).then(|| tidy(name, value))
}

fn parse(src: &str) -> Vec<Decl> {
    let mut out = Vec::new();
    for d in sheet::declarations(src, 0) {
        let (name, value) = (d.name.of(src), d.value.of(src));
        let name = if name.starts_with("--") { name.to_owned() } else { name.to_ascii_lowercase() };
        if valid(&name, value) || name.starts_with("--") {
            put(&mut out, &name, value, d.important);
        }
    }
    out
}

/// The shorthands that can be put together, from the widest one, and their parts.
fn shorts() -> &'static [(&'static str, Vec<String>)] {
    static ALL: OnceLock<Vec<(&str, Vec<String>)>> = OnceLock::new();
    ALL.get_or_init(|| {
        let names = std::iter::once("border").chain(SIDES.iter().map(|s| s.0)).chain(LINES.iter().copied());
        names.map(|s| (s, split(s, "x").unwrap().into_iter().map(|p| p.0).collect())).collect()
    })
}

fn show(list: &[Decl]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut done: HashSet<&str> = HashSet::new();
    let one = |n: &str, v: &str, i: bool| if v.is_empty() { format!("{n}:;") } else { format!("{n}: {v}{};", if i { " !important" } else { "" }) };
    for d in list {
        if done.contains(&*d.name) {
            continue;
        }
        let whole = shorts().iter().find_map(|(s, parts)| {
            (parts.contains(&d.name) && !parts.iter().any(|p| done.contains(&**p))).then(|| join(list, s)).flatten().map(|j| (*s, j, parts))
        });
        match whole {
            Some((s, (v, i), parts)) => {
                out.push(one(s, &v, i));
                done.extend(parts.iter().map(|p| &**p));
            }
            None => out.push(one(&d.name, &d.value, d.important)),
        }
    }
    out.join(" ")
}

fn value_of(list: &[Decl], name: &str) -> (String, bool) {
    if let Some(d) = find(list, name) {
        return (d.value.clone(), d.important);
    }
    if let Some(j) = join(list, name) {
        return j;
    }
    // Część skrótu zapisanego w całości, np. `backgroundColor` po `background = "red"`.
    let whole = list.iter().rfind(|d| d.name != name && !d.value.contains("var(") && rf_css::style::parts(&d.name).contains(&name));
    whole.and_then(|d| Some((sheet::part(&d.name, &d.value, name)?, d.important))).unwrap_or_default()
}

// --- Obiekt ---

enum Source {
    /// Atrybut `style` elementu.
    Inline(Value),
    Computed(Value, String),
    /// Funkcje JS, które czytają i zapisują tekst deklaracji, np. reguły arkusza.
    Rule(Value, Value),
}

struct Block {
    source: Source,
    /// The text taken apart last time.
    text: String,
    list: Rc<Vec<Decl>>,
}

pub(crate) struct Decls;

/// Nazwa właściwości CSS z nazwy w JS, np. `backgroundColor` albo `webkitTransform`.
pub(crate) fn css_name(s: &str) -> Option<String> {
    if s == "cssFloat" {
        return Some("float".into());
    }
    let mut out = String::with_capacity(s.len() + 4);
    if s.starts_with("webkit") && s.as_bytes().get(6).is_some_and(u8::is_ascii_uppercase) {
        out.push('-');
    }
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    (!s.starts_with("--") && known(&out)).then_some(out)
}

fn block(vm: &mut Vm, v: Value) -> R<()> {
    if vm.host_data::<Block>(v).is_none() {
        return Err(vm.type_error("Illegal invocation"));
    }
    Ok(())
}

/// The declarations in the present text of the source. Scripts walk them one by one, so the same text isn't taken apart again.
fn load(vm: &mut Vm, v: Value) -> R<Rc<Vec<Decl>>> {
    block(vm, v)?;
    let b = vm.host_data::<Block>(v).unwrap();
    let text = match b.source {
        Source::Inline(el) => {
            let n = as_node(vm, el).unwrap();
            let w = world(vm);
            let same = w.doc(|d| d.attr_named(n, rf_dom::Name::STYLE).unwrap_or_default() == b.text);
            if same {
                return Ok(b.list.clone());
            }
            w.doc(|d| d.attr_named(n, rf_dom::Name::STYLE).unwrap_or_default().to_owned())
        }
        Source::Rule(get, _) => {
            let t = vm.call(get, Value::UNDEFINED, &[])?;
            let text = vm.to_text(t)?;
            let b = vm.host_data::<Block>(v).unwrap();
            if text == b.text {
                return Ok(b.list.clone());
            }
            text
        }
        Source::Computed(..) => return Ok(Rc::default()),
    };
    let list = Rc::new(parse(&text));
    let b = vm.host_data_mut::<Block>(v).unwrap();
    (b.text, b.list) = (text, list.clone());
    Ok(list)
}

fn save(vm: &mut Vm, v: Value, list: Vec<Decl>) -> R<()> {
    let text = show(&list);
    let b = vm.host_data_mut::<Block>(v).unwrap();
    (b.text, b.list) = (text.clone(), Rc::new(list));
    match b.source {
        Source::Inline(el) => {
            let n = as_node(vm, el).unwrap();
            mutate::set_attr(vm, n, "style", Some(&text))
        }
        Source::Rule(_, set) => {
            let t = vm.string(text);
            vm.call(set, Value::UNDEFINED, &[t]).map(drop)
        }
        Source::Computed(..) => Ok(()),
    }
}

fn computed(vm: &Vm, v: Value) -> Option<(NodeId, String)> {
    match &vm.host_data::<Block>(v)?.source {
        Source::Computed(el, pseudo) => Some((as_node(vm, *el)?, pseudo.clone())),
        _ => None,
    }
}

fn read(vm: &mut Vm, v: Value, name: &str) -> R<(String, bool)> {
    if let Some((n, pseudo)) = computed(vm, v) {
        let w = world(vm);
        if !w.doc(|d| d.is_connected(n)) {
            return Ok(Default::default());
        }
        crate::save_sheets(vm)?;
        let s = w.host.borrow_mut().css(n, &pseudo, name);
        return Ok((s.unwrap_or_default(), false));
    }
    let list = load(vm, v)?;
    Ok(value_of(&list, name))
}

fn write(vm: &mut Vm, v: Value, name: &str, value: &str, important: bool) -> R<()> {
    if computed(vm, v).is_some() {
        return Err(dom_err(vm, "NoModificationAllowedError", "These styles are computed, and therefore the property is read-only."));
    }
    if value.trim().is_empty() {
        return erase(vm, v, name);
    }
    if !valid(name, value) || value.contains(';') && !name.starts_with("--") && !value.contains(['"', '\'', '(']) || value.trim_end().ends_with("!important") {
        return Ok(());
    }
    let mut list = load(vm, v)?.to_vec();
    if put(&mut list, name, value, important) { save(vm, v, list) } else { Ok(()) }
}

fn erase(vm: &mut Vm, v: Value, name: &str) -> R<()> {
    let mut list = load(vm, v)?.to_vec();
    let parts: Vec<String> = split(name, "x").map_or_else(|| rf_css::style::parts(name).into_iter().map(str::to_owned).collect(), |p| p.into_iter().map(|p| p.0).collect());
    let before = list.len();
    list.retain(|d| d.name != name && !parts.contains(&d.name));
    if list.len() != before { save(vm, v, list) } else { Ok(()) }
}

impl HostClass for Decls {
    fn exotic(&self) -> bool {
        true
    }
    fn writable(&self) -> bool {
        true
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        if vm.is_symbol(key) {
            return Ok(None);
        }
        if let Some(i) = key.as_index() {
            let name = name_at(vm, this.into(), i as usize)?;
            return Ok(name.map(|n| vm.string(n)));
        }
        let Some(name) = css_name(&vm.key_text(key)) else { return Ok(None) };
        let v = read(vm, this.into(), &name)?.0;
        Ok(Some(vm.string(v)))
    }
    fn set(&self, vm: &mut Vm, this: ObjId, key: PropKey, value: Value) -> R<bool> {
        if vm.is_symbol(key) || key.as_index().is_some() {
            return Ok(false);
        }
        let Some(name) = css_name(&vm.key_text(key)) else { return Ok(false) };
        let v = if value.is_null() { String::new() } else { vm.to_text(value)? };
        write(vm, this.into(), &name, &v, false)?;
        Ok(true)
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let n = count(vm, this.into())?;
        let mut out: Vec<PropKey> = (0..n as u32).map(PropKey::index).collect();
        for name in KNOWN.split_ascii_whitespace() {
            out.push(vm.key(&camel(name)));
        }
        Ok(out)
    }
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        match data.downcast_ref::<Block>().map(|b| &b.source) {
            Some(Source::Inline(v) | Source::Computed(v, _)) => m.value(*v),
            Some(Source::Rule(a, b)) => {
                m.value(*a);
                m.value(*b);
            }
            None => {}
        }
    }
}

pub(crate) fn camel(name: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in name.trim_start_matches('-').chars() {
        if c == '-' {
            up = true;
        } else {
            out.push(if std::mem::take(&mut up) { c.to_ascii_uppercase() } else { c });
        }
    }
    out
}

/// The properties a computed style lists. Scripts walk them by number, so the list is made only once.
fn longhands() -> &'static [&'static str] {
    static ALL: OnceLock<Vec<&str>> = OnceLock::new();
    ALL.get_or_init(|| KNOWN.split_ascii_whitespace().filter(|n| rf_css::style::parts(n) == [*n]).collect())
}

fn count(vm: &mut Vm, v: Value) -> R<usize> {
    if computed(vm, v).is_some() { Ok(longhands().len()) } else { Ok(load(vm, v)?.len()) }
}

fn name_at(vm: &mut Vm, v: Value, i: usize) -> R<Option<String>> {
    if computed(vm, v).is_some() {
        return Ok(longhands().get(i).map(|n| n.to_string()));
    }
    Ok(load(vm, v)?.get(i).map(|d| d.name.clone()))
}

fn make(vm: &mut Vm, source: Source) -> Value {
    let proto = iface::proto(vm, "CSSStyleDeclaration");
    let class = world(vm).classes.style.clone();
    vm.new_host_object(class, proto, Box::new(Block { source, text: String::new(), list: Rc::default() })).into()
}

/// `element.style`.
pub(crate) fn inline(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    let (o, key) = (a.this.as_obj().unwrap(), world(vm).keys.style);
    let old = vm.hidden(o, key);
    if !old.is_undefined() {
        return Ok(old);
    }
    let s = make(vm, Source::Inline(a.this));
    vm.set_hidden(o, key, s);
    Ok(s)
}

/// `element.style = tekst` zmienia cały atrybut.
pub(crate) fn set_inline(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let v = vm.to_text(v)?;
    mutate::set_attr(vm, n, "style", Some(&show(&parse(&v))))?;
    Ok(Value::UNDEFINED)
}

/// `getComputedStyle(element, pseudo)`.
pub(crate) fn get_computed(vm: &mut Vm, a: Args) -> R {
    let el = a.at(vm, 0);
    if as_node(vm, el).is_none() && frames::is_node(vm, el) {
        return frames::at_node(vm, el, |vm| get_computed(vm, a));
    }
    let Some(n) = as_node(vm, el).filter(|&n| world(vm).doc(|d| d.element_name(n).is_some())) else {
        return Err(vm.type_error("Failed to execute 'getComputedStyle' on 'Window': parameter 1 is not of type 'Element'."));
    };
    let pseudo = crate::world::arg_opt(vm, &a, 1)?.filter(|p| p.starts_with(':')).unwrap_or_default();
    let el = wrap(vm, n);
    // Obiekt i tak zawsze czyta stan bieżący, więc wystarczy jeden na element.
    part(vm, el, &format!("computed{pseudo}"), |vm| Ok(make(vm, Source::Computed(el, pseudo))))
}

/// Deklaracje, które żyją w regule arkusza: `$.rule(czytaj, zapisz)`.
pub(crate) fn of_rule(vm: &mut Vm, a: Args) -> R {
    let (get, set) = (a.at(vm, 0), a.at(vm, 1));
    Ok(make(vm, Source::Rule(get, set)))
}

// --- Metody ---

fn css_text(vm: &mut Vm, a: Args) -> R {
    let list = load(vm, a.this)?;
    Ok(vm.string(show(&list)))
}
fn set_css_text(vm: &mut Vm, a: Args) -> R {
    block(vm, a.this)?;
    let v = a.at(vm, 0);
    let v = if v.is_null() { String::new() } else { vm.to_text(v)? };
    if computed(vm, a.this).is_some() {
        return Err(dom_err(vm, "NoModificationAllowedError", "These styles are computed, and therefore read-only."));
    }
    save(vm, a.this, parse(&v))?;
    Ok(Value::UNDEFINED)
}
fn length(vm: &mut Vm, a: Args) -> R {
    block(vm, a.this)?;
    Ok(Value::int(count(vm, a.this)? as i32))
}
fn parent_rule(_: &mut Vm, _: Args) -> R {
    Ok(Value::NULL)
}

fn arg_name(vm: &mut Vm, a: &Args, what: &str) -> R<String> {
    block(vm, a.this)?;
    let s = arg_text(vm, a, 0, what)?;
    Ok(if s.starts_with("--") { s } else { s.to_ascii_lowercase() })
}
fn get_value(vm: &mut Vm, a: Args) -> R {
    let name = arg_name(vm, &a, "getPropertyValue")?;
    let v = read(vm, a.this, &name)?.0;
    Ok(vm.string(v))
}
fn get_priority(vm: &mut Vm, a: Args) -> R {
    let name = arg_name(vm, &a, "getPropertyPriority")?;
    let i = read(vm, a.this, &name)?.1;
    Ok(vm.string(if i { "important" } else { "" }))
}
fn set_property(vm: &mut Vm, a: Args) -> R {
    let name = arg_name(vm, &a, "setProperty")?;
    let v = a.at(vm, 1);
    let v = if v.is_null() { String::new() } else { vm.to_text(v)? };
    let p = a.at(vm, 2);
    let p = if p.is_null() || p.is_undefined() { String::new() } else { vm.to_text(p)? };
    if p.is_empty() || p.eq_ignore_ascii_case("important") {
        write(vm, a.this, &name, &v, !p.is_empty())?;
    }
    Ok(Value::UNDEFINED)
}
fn remove_property(vm: &mut Vm, a: Args) -> R {
    let name = arg_name(vm, &a, "removeProperty")?;
    if computed(vm, a.this).is_some() {
        return Err(dom_err(vm, "NoModificationAllowedError", "These styles are computed, and therefore the property is read-only."));
    }
    let old = read(vm, a.this, &name)?.0;
    erase(vm, a.this, &name)?;
    Ok(vm.string(old))
}
fn item(vm: &mut Vm, a: Args) -> R {
    block(vm, a.this)?;
    let i = a.at(vm, 0);
    let i = vm.to_int32(i)? as u32 as usize;
    let s = name_at(vm, a.this, i)?.unwrap_or_default();
    Ok(vm.string(s))
}

pub(crate) const ATTRS: &[Attr] = &[("cssText", css_text, Some(set_css_text)), ("length", length, None), ("parentRule", parent_rule, None)];
pub(crate) const METHODS: &[Method] =
    &[("getPropertyValue", 1, get_value), ("getPropertyPriority", 1, get_priority), ("setProperty", 2, set_property), ("removeProperty", 1, remove_property), ("item", 1, item)];

pub(crate) fn setup(vm: &mut Vm, _: ObjId, proto: ObjId) {
    let (values, key) = (vm.array_values_fn(), world(vm).keys.iterator);
    vm.add_value(proto, key, values, false);
}

/// Selektor w postaci z CSSOM albo null, gdy jest błędny.
pub(crate) fn selector(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "selectorText")?;
    let ok = rf_css::selector::parse_list(&s, None).is_some();
    Ok(if ok { vm.string(rf_css::canon::selector(&s)) } else { Value::NULL })
}

/// `$.registered(body)`: the syntax, inheritance and initial value that the body of `@property` gives.
pub(crate) fn registered(vm: &mut Vm, a: Args) -> R {
    let body = arg_text(vm, &a, 0, "registered")?;
    let (syntax, inherits, initial) = rf_css::registered::described(&body);
    let all = [vm.string(&*syntax), inherits.into(), initial.map_or(Value::NULL, |v| vm.string(v))];
    Ok(vm.array(all.to_vec()).into())
}

/// `$.word(text)`: a name without its escapes.
pub(crate) fn word(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "word")?;
    let word = match Lexer::new(&s).next() {
        Some(Token::Ident(w)) => w.into_owned(),
        _ => s.clone(),
    };
    Ok(vm.string(word))
}

/// `$.registrable(syntax, value)` of `CSS.registerProperty`: 1 for a wrong syntax, 2 for a wrong initial value.
pub(crate) fn registrable(vm: &mut Vm, a: Args) -> R {
    let syntax = arg_text(vm, &a, 0, "registrable")?;
    let value = if a.at(vm, 1).is_undefined() { None } else { Some(arg_text(vm, &a, 1, "registrable")?) };
    Ok(match rf_css::registered::check(&syntax, value.as_deref()) {
        Ok(()) => 0,
        Err(true) => 1,
        Err(false) => 2,
    }
    .into())
}

/// `CSS.supports(nazwa, wartość)` albo z całym warunkiem.
pub(crate) fn supports(vm: &mut Vm, a: Args) -> R {
    let first = arg_text(vm, &a, 0, "supports")?;
    if a.at(vm, 1).is_undefined() {
        return Ok((sheet::supports(&first) || sheet::supports(&format!("({first})"))).into());
    }
    let v = arg_text(vm, &a, 1, "supports")?;
    Ok(sheet::accepts(&first, &v).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deklaracje_i_skroty() {
        for (src, want) in [
            ("margin: 1px", "margin: 1px;"),
            ("margin: 1px; margin-top: 2px", "margin: 2px 1px 1px;"),
            ("color: RED; width: bzdura; height: 0", "color: red; height: 0px;"),
            ("border: 1px solid #f00", "border: 1px solid rgb(255, 0, 0);"),
            ("border: 1px solid; border-left-width: 2px", "border-width: 1px 1px 1px 2px; border-style: solid; border-color: currentcolor;"),
            ("border: 1px solid; border-top: transparent", "border-width: medium 1px 1px; border-style: none solid solid; border-color: transparent currentcolor currentcolor;"),
            ("--b: url(a", "--b: url(a);"),
            ("border: none; padding: inherit", "border: none; padding: inherit;"),
            ("margin: 1px; margin-top: initial", "margin-top: initial; margin-right: 1px; margin-bottom: 1px; margin-left: 1px;"),
            ("--a: B c ; transition: all .2s", "--a: B c; transition: all .2s;"),
            ("opacity: .5 !important", "opacity: 0.5 !important;"),
        ] {
            assert_eq!(show(&parse(src)), want, "{src}");
        }
        let l = parse("background: red; padding: 1px 2px");
        assert_eq!(check("width", "calc(100% - (1px + 2px").as_deref(), Some("calc(100% - (1px + 2px))"));
        assert_eq!(value_of(&l, "background-color").0, "rgb(255, 0, 0)");
        assert_eq!((value_of(&l, "padding-left").0, value_of(&l, "padding").0), ("2px".into(), "1px 2px".into()));
        assert_eq!((css_name("webkitTransform"), css_name("backgroundColor"), css_name("nieznane")), (Some("-webkit-transform".into()), Some("background-color".into()), None));
    }
}
