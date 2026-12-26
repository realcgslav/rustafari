//! Custom properties with a type, from `@property` and `CSS.registerProperty`: what they accept and what they compute to.

use crate::{
    cascade,
    color::{self, Paint},
    computed::{len, matrix, number, px},
    lexer::{Lexer, Token},
    sheet::{self, Kind, Sheet, UNITS},
    space,
    style::{self, Transform},
    values::{Cur, Len, Units},
};
use std::{borrow::Cow, rc::Rc};

/// One alternative of a syntax: a type in angle brackets or a word, and whether a list of them may stand there.
struct Form {
    kind: Box<str>,
    list: Option<&'static str>,
}

/// What a property accepts. No forms at all mean `*`, that is anything.
pub(crate) struct Syntax(Vec<Form>);

/// The value of a property when it is known without the element.
pub(crate) enum Fit {
    Yes(String),
    /// It is measured in something of the element, and `true` means its own font.
    Later(bool),
    /// It doesn't fit the syntax.
    No,
}

const KINDS: &[&str] = &[
    "<angle>", "<color>", "<custom-ident>", "<image>", "<integer>", "<length>", "<length-percentage>", "<number>", "<percentage>", "<resolution>", "<string>", "<time>", "<transform-function>",
    "<transform-list>", "<url>",
];

fn reserved(word: &str) -> bool {
    ["initial", "inherit", "unset", "revert", "revert-layer", "default"].iter().any(|w| word.eq_ignore_ascii_case(w))
}

impl Syntax {
    pub fn parse(src: &str) -> Option<Syntax> {
        let form = |s: &str| {
            let s = s.trim();
            let (kind, list) = match s.strip_suffix(['#', '+']) {
                Some(k) => (k, Some(if s.ends_with('#') { ", " } else { " " })),
                None => (s, None),
            };
            if kind.starts_with('<') {
                return (KINDS.contains(&kind) && (kind != "<transform-list>" || list.is_none())).then(|| Form { kind: kind.into(), list });
            }
            let mut l = Lexer::new(kind);
            let Some(Token::Ident(word)) = l.next() else { return None };
            (l.pos == kind.len() && !reserved(&word)).then(|| Form { kind: (&*word).into(), list })
        };
        if src.trim() == "*" { Some(Syntax(vec![])) } else { src.split('|').map(form).collect::<Option<_>>().map(Syntax) }
    }

    pub fn any(&self) -> bool {
        self.0.is_empty()
    }

    /// The computed value, or `None` when the text doesn't fit.
    pub fn compute(&self, value: &str, units: Units) -> Option<String> {
        if self.any() {
            return Some(value.to_owned());
        }
        self.0.iter().find_map(|f| {
            let all: Option<Vec<String>> = f.read(value, units)?.into_iter().map(|(t, src)| t.css(src, units)).collect();
            Some(all?.join(f.list.unwrap_or(" ")))
        })
    }

    /// The same without the element, of which only the window is known.
    pub fn known(&self, value: &str, viewport: (f32, f32)) -> Fit {
        let units = Units { viewport, ..UNITS };
        let own = if self.any() { None } else { relative(value) };
        match self.compute(value, units) {
            None => Fit::No,
            Some(_) if own.is_some() => Fit::Later(own == Some(true)),
            Some(v) => Fit::Yes(v),
        }
    }

    /// The state between two values.
    pub fn mix(&self, a: &str, b: &str, t: f32) -> Option<String> {
        self.0.iter().find_map(|f| {
            let (a, b) = (f.read(a, UNITS)?, f.read(b, UNITS)?);
            let all = || a.iter().zip(&b).map(|(a, b)| a.0.mix(&b.0, t)).collect::<Option<Vec<_>>>();
            (a.len() == b.len()).then(all).flatten().map(|v| v.join(f.list.unwrap_or(" ")))
        })
    }
}

impl Form {
    /// Values of this form, each with its text.
    fn read<'a>(&self, value: &'a str, units: Units) -> Option<Vec<(Typed, &'a str)>> {
        let mut c = Cur::new(value, units);
        let mut out = Vec::new();
        loop {
            let from = c.rest();
            let one = typed(&self.kind, &mut c)?;
            out.push((one, from[..from.len() - c.rest().len()].trim()));
            if c.done() {
                return Some(out);
            }
            if self.list? == ", " && !c.comma() {
                return None;
            }
        }
    }
}

/// Whether a value depends on the element: `Some(true)` on its own font, `Some(false)` on something else.
fn relative(value: &str) -> Option<bool> {
    let mut l = Lexer::new(value);
    let mut found = None;
    while let Some(t) = l.next() {
        match t {
            Token::Dim(_, u) => match &*u.to_ascii_lowercase() {
                "em" | "ex" | "ch" | "cap" | "ic" | "lh" => return Some(true),
                "rem" | "rex" | "rch" | "rcap" | "ric" | "rlh" => found = Some(false),
                u if u.starts_with("cq") || u.ends_with("vi") || u.ends_with("vb") => found = Some(false),
                _ => {}
            },
            Token::Function(f) if f.eq_ignore_ascii_case("light-dark") => found = Some(false),
            _ => {}
        }
    }
    found
}

/// The text with all lengths in pixels.
fn pixels(src: &str, units: Units) -> String {
    let mut out = String::with_capacity(src.len());
    let mut l = Lexer::new(src);
    loop {
        let at = l.pos;
        let Some(t) = l.next() else { return out };
        let part = &src[at..l.pos];
        let long = matches!(&t, Token::Dim(_, u) if !u.eq_ignore_ascii_case("px")).then(|| Cur::new(part, units).px()).flatten();
        match long {
            Some(v) => out += &px(v),
            None => out += part,
        }
    }
}

enum Typed {
    Number(f32),
    Integer(f32),
    Len(Len),
    Percent(f32),
    Angle(f32),
    Time(f32),
    Resolution(f32),
    Color(Paint),
    Steps(Vec<Transform>),
    /// Lengths in it are counted, and the rest stays as it is.
    Image,
    /// A word, a string or an address.
    Text,
}

fn typed(kind: &str, c: &mut Cur) -> Option<Typed> {
    Some(match kind {
        "<number>" => Typed::Number(c.number()?),
        "<integer>" => Typed::Integer(c.integer()? as f32),
        "<length>" => Typed::Len(Len::px(c.px()?)),
        "<length-percentage>" => Typed::Len(c.len()?),
        "<percentage>" => Typed::Percent(c.percent()?),
        "<angle>" => Typed::Angle(c.angle()?),
        "<time>" => Typed::Time(c.seconds()?),
        "<resolution>" => Typed::Resolution(c.resolution()?),
        "<color>" => Typed::Color(color::parse(c)?),
        "<transform-list>" => Typed::Steps(style::transforms(c)??.to_vec()),
        "<transform-function>" => {
            let from = c.rest();
            c.function()?;
            let one = &from[..from.len() - c.rest().len()];
            Typed::Steps(style::transforms(&mut Cur::new(one, c.units))??.to_vec())
        }
        "<image>" => {
            (!c.clone().keyword("none")).then(|| style::image(c)).flatten()?;
            Typed::Image
        }
        "<url>" => c.url().map(|_| Typed::Text)?,
        "<string>" => c.string().map(|_| Typed::Text)?,
        "<custom-ident>" => c.try_ident(|w| (!reserved(w)).then_some(Typed::Text))?,
        word => c.try_ident(|w| (w == word).then_some(Typed::Text))?,
    })
}

impl Typed {
    fn css(&self, src: &str, units: Units) -> Option<String> {
        Some(match self {
            Typed::Number(v) | Typed::Integer(v) => number(*v),
            Typed::Len(l) => len(l),
            Typed::Percent(v) => number(v * 100.0) + "%",
            Typed::Angle(v) => number(*v) + "deg",
            Typed::Time(v) => number(*v) + "s",
            Typed::Resolution(v) => number(*v) + "dppx",
            // The other notations say more than fits in bytes, and a colour made from this one may need it.
            Typed::Color(Paint::Color(c)) if !src.contains('(') || src.get(..3).is_some_and(|f| ["rgb", "hsl", "hwb", "lig"].iter().any(|n| f.eq_ignore_ascii_case(n))) && !src.contains("from") => c.css(),
            Typed::Color(_) | Typed::Text => src.to_owned(),
            Typed::Steps(_) | Typed::Image => pixels(src, units),
        })
    }

    fn mix(&self, to: &Typed, t: f32) -> Option<String> {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Some(match (self, to) {
            (Typed::Number(a), Typed::Number(b)) => number(f(*a, *b)),
            (Typed::Integer(a), Typed::Integer(b)) => number((f(*a, *b) + 0.5).floor()),
            (Typed::Len(a), Typed::Len(b)) => len(&a.toward(b, t)),
            (Typed::Percent(a), Typed::Percent(b)) => number(f(*a, *b) * 100.0) + "%",
            (Typed::Angle(a), Typed::Angle(b)) => number(f(*a, *b)) + "deg",
            (Typed::Time(a), Typed::Time(b)) => number(f(*a, *b)) + "s",
            (Typed::Resolution(a), Typed::Resolution(b)) => number(f(*a, *b)) + "dppx",
            (Typed::Color(Paint::Color(a)), Typed::Color(Paint::Color(b))) => {
                let k = crate::mix::Mixer { from: *a, to: *b, name: "", gather: false };
                crate::mix::Mix::mix(a, b, t, &k)?.css()
            }
            (Typed::Steps(a), Typed::Steps(b)) => matrix(&space::lists(a, b, t)),
            _ => return None,
        })
    }
}

/// Whether the value fits the syntax of `attr(name type(…))`.
pub(crate) fn suits(syntax: &str, value: &str) -> bool {
    Syntax::parse(syntax).is_some_and(|s| s.compute(value, UNITS).is_some())
}

pub(crate) struct Property {
    pub inherits: bool,
    pub syntax: Rc<Syntax>,
    pub initial: Option<Rc<str>>,
}

impl Property {
    /// The error says whether it is the syntax (`true`) or the initial value.
    fn new(syntax: &str, inherits: bool, initial: Option<&str>, viewport: (f32, f32)) -> Result<Property, bool> {
        let syntax = Syntax::parse(syntax).ok_or(true)?;
        let initial = match initial.map(|v| syntax.known(v, viewport)) {
            None => None,
            Some(Fit::Yes(v)) => Some(v.into()),
            Some(_) => return Err(false),
        };
        Ok(Property { inherits, syntax: syntax.into(), initial })
    }
}

/// What `CSS.registerProperty` checks. The error is as above.
pub fn check(syntax: &str, initial: Option<&str>) -> Result<(), bool> {
    let whole = |v: &str| {
        let mut l = Lexer::new(v);
        let mut open = Vec::new();
        while let Some(t) = l.next() {
            match t {
                Token::Function(_) => open.push(b')'),
                Token::Open(b) => open.push(if b == b'(' { b')' } else { b + 2 }),
                Token::Close(b) if open.pop() != Some(b) => return false,
                Token::Semi | Token::Delim('!') if open.is_empty() => return false,
                _ => {}
            }
        }
        open.is_empty() && !sheet::has_var(v)
    };
    Property::new(syntax, false, initial, (0.0, 0.0))?;
    if initial.is_none_or(|v| whole(v) && !reserved(v.trim())) { Ok(()) } else { Err(false) }
}

/// What the body of `@property` says: the syntax, whether children inherit the value, and the initial one.
/// A mistake in one of the first two counts as nothing written.
pub fn described(body: &str) -> (Cow<'_, str>, bool, Option<&str>) {
    let all = sheet::declarations(body, 0);
    let get = |n: &str| all.iter().rev().filter(|d| d.name.of(body).eq_ignore_ascii_case(n)).map(|d| d.value.of(body)).collect::<Vec<_>>();
    let syntax = get("syntax").into_iter().find_map(|v| {
        let mut c = Cur::new(v, UNITS);
        c.string().filter(|s| c.done() && Syntax::parse(s).is_some())
    });
    let inherits = get("inherits").into_iter().find_map(|v| ["false", "true"].iter().position(|w| v.eq_ignore_ascii_case(w)));
    (syntax.unwrap_or("*".into()), inherits != Some(0), get("initial-value").first().copied())
}

/// All registered properties. The last rule for a name counts, and one with a mistake in it doesn't.
pub(crate) fn all(sheets: &[Rc<Sheet>], viewport: (f32, f32)) -> impl Iterator<Item = (&str, Property)> {
    cascade::defined(sheets, Kind::Property, viewport).into_iter().filter(|d| d.0.starts_with("--")).filter_map(move |(name, body)| {
        let (syntax, inherits, initial) = described(body);
        Some((name, Property::new(&syntax, inherits, initial, viewport).ok()?))
    })
}
