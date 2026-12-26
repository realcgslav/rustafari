//! Regular expressions: the parser, compilation to bytecode and matching with backtracking on its own stack.
//!
//! Rust recursion comes only with nested groups and has a constant limit. Matching counts its steps. When there are many,
//! it starts to remember from where it has failed, and most patterns with an exponential cost become linear or quadratic.
//! The rest end with an error, not with a hang.
//! (Davis, Servant, Lee: Using Selective Memoization to Defeat Regular Expression Denial of Service, IEEE S&P 2021.
//! Barriere, Pit-Claudel: Linear Matching of JavaScript Regexes, PLDI 2024, on what makes the empty turns of loops differ.)

use crate::string::{JsStr, View, push_code_point};
use crate::unicode::{self, Ranges};
use std::sync::OnceLock;

pub const D: u16 = 1;
pub const G: u16 = 2;
pub const I: u16 = 4;
pub const M: u16 = 8;
pub const S: u16 = 16;
pub const U: u16 = 32;
pub const V: u16 = 64;
pub const Y: u16 = 128;
/// Letters of flags in the order in which `flags` shows them.
pub const FLAGS: [(u8, u16); 8] = [(b'd', D), (b'g', G), (b'i', I), (b'm', M), (b's', S), (b'u', U), (b'v', V), (b'y', Y)];

const NONE: u32 = u32::MAX;
const MAX_CP: u32 = 0x10FFFF;
const MAX_DEPTH: u32 = 250;
const MAX_CAPS: usize = 1 << 15;

pub fn parse_flags(f: View) -> Option<u16> {
    let mut out = 0;
    for c in f.iter() {
        let bit = FLAGS.iter().find(|x| x.0 as u16 == c)?.1;
        if out & bit != 0 {
            return None;
        }
        out |= bit;
    }
    (out & (U | V) != U | V).then_some(out)
}
/// Checks the syntax; the error is a ready message.
pub fn check(pat: View, flags: View) -> Result<(), String> {
    match parse_flags(flags) {
        Some(f) => Parser::parse(pat, f).map(|_| ()).map_err(|e| message(pat, f, e)),
        None => Err("Invalid regular expression flags".into()),
    }
}
pub fn compile(pat: View, flags: u16) -> Result<Program, String> {
    let (node, p) = Parser::parse(pat, flags).map_err(|e| message(pat, flags, e))?;
    Ok(Compiler::build(node, p))
}
fn message(pat: View, flags: u16, e: &str) -> String {
    let f: String = FLAGS.iter().filter(|x| flags & x.1 != 0).map(|x| x.0 as char).collect();
    format!("Invalid regular expression: /{}/{f}: {e}", pat.to_utf8())
}

// ----- sets of characters -----

#[derive(Clone, PartialEq, Debug)]
pub struct CharSet {
    ranges: Ranges,
    /// A quick answer for Latin-1.
    low: [u64; 4],
}
impl CharSet {
    fn new(ranges: Ranges) -> CharSet {
        let mut low = [0; 4];
        for &(a, b) in &ranges {
            for c in a..=b.min(255) {
                low[c as usize >> 6] |= 1 << (c & 63);
            }
        }
        CharSet { ranges, low }
    }
    #[inline(always)]
    fn has(&self, c: u32) -> bool {
        if c < 256 { self.low[c as usize >> 6] >> (c & 63) & 1 != 0 } else { unicode::contains(&self.ranges, c) }
    }
}
fn normalize(mut r: Ranges) -> Ranges {
    r.sort_unstable();
    let mut out: Ranges = Vec::with_capacity(r.len());
    for (a, b) in r {
        match out.last_mut() {
            Some(l) if a <= l.1.saturating_add(1) => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}
fn invert(r: &Ranges) -> Ranges {
    let mut out = Vec::with_capacity(r.len() + 1);
    let mut at = 0;
    for &(a, b) in r {
        if a > at {
            out.push((at, a - 1));
        }
        at = b + 1;
    }
    if at <= MAX_CP {
        out.push((at, MAX_CP));
    }
    out
}
fn intersect(a: &Ranges, b: &Ranges) -> Ranges {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        let (lo, hi) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if lo <= hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 { i += 1 } else { j += 1 }
    }
    out
}

/// Zamiana znaku bez flag `u` i `v`: pojedyncza wielka litera, ale nigdy
/// spoza ASCII do ASCII.
fn upper_simple(c: u32) -> u32 {
    if c < 128 {
        return if (97..123).contains(&c) { c - 32 } else { c };
    }
    let Some(ch) = char::from_u32(c) else { return c };
    let mut u = ch.to_uppercase();
    match (u.next(), u.next()) {
        (Some(x), None) if x as u32 >= 128 && (x as u32) < 0x10000 => x as u32,
        _ => c,
    }
}
/// Pairs (character, canonical form) of characters that change.
fn case_pairs(unicode: bool) -> &'static [(u32, u32)] {
    if unicode {
        return unicode::folds();
    }
    static T: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    T.get_or_init(|| (0..0x10000).map(|c| (c, upper_simple(c))).filter(|p| p.0 != p.1).collect())
}
fn canon(c: u32, unicode: bool) -> u32 {
    if unicode { unicode::fold(c) } else { upper_simple(c) }
}
/// Adds all characters equal to one of the set regardless of case.
fn close_case(mut r: Ranges, unicode: bool) -> Ranges {
    if r.last().is_none_or(|l| l.1 < 128) {
        // An ASCII set needs no Unicode tables.
        for i in 0..r.len() {
            let (a, b) = r[i];
            for (lo, hi, d) in [(65, 90, 32i32), (97, 122, -32)] {
                let (x, y) = (a.max(lo), b.min(hi));
                if x <= y {
                    r.push((x.wrapping_add_signed(d), y.wrapping_add_signed(d)));
                }
            }
        }
        let mut r = normalize(r);
        if unicode {
            for (l, x) in [(b's', 0x17F), (b'k', 0x212A)] {
                if unicode::contains(&r, l as u32) {
                    r.push((x, x));
                }
            }
        }
        return r;
    }
    let pairs = case_pairs(unicode);
    let mut hit: Vec<u32> =
        pairs.iter().filter(|p| unicode::contains(&r, p.0) || unicode::contains(&r, p.1)).map(|p| p.1).collect();
    hit.sort_unstable();
    for &(c, k) in pairs {
        if hit.binary_search(&k).is_ok() {
            r.push((c, c));
            r.push((k, k));
        }
    }
    normalize(r)
}

fn digits() -> Ranges {
    vec![(48, 57)]
}
fn spaces() -> Ranges {
    vec![
        (9, 13),
        (32, 32),
        (0xA0, 0xA0),
        (0x1680, 0x1680),
        (0x2000, 0x200A),
        (0x2028, 0x2029),
        (0x202F, 0x202F),
        (0x205F, 0x205F),
        (0x3000, 0x3000),
        (0xFEFF, 0xFEFF),
    ]
}
fn words(fold: bool) -> Ranges {
    let mut r = vec![(48, 57), (65, 90), (95, 95), (97, 122)];
    if fold {
        r.extend([(0x17F, 0x17F), (0x212A, 0x212A)]);
    }
    r
}
fn is_line_end(c: u32) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}

// ----- parser -----

#[derive(Debug)]
enum Node {
    Empty,
    Char(u32),
    Set(Ranges),
    /// A dot; `true` includes ends of lines.
    Any(bool),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(Box<Node>, u16),
    Repeat { node: Box<Node>, min: u32, max: u32, greedy: bool, caps: (u16, u16) },
    Back { groups: Vec<u16>, name: Option<Vec<u16>>, fold: bool },
    Look { node: Box<Node>, ahead: bool, neg: bool },
    Start(bool),
    End(bool),
    Word { neg: bool, fold: bool },
}

struct Name {
    name: Vec<u16>,
    group: u16,
    /// The path of alternatives: the number of the fork and the chosen branch.
    path: Vec<(u32, u32)>,
}
/// The content of a class with the flag `v`: characters and longer strings.
#[derive(Default)]
struct VSet {
    chars: Ranges,
    strings: Vec<Vec<u32>>,
    may_strings: bool,
}

struct Parser<'a> {
    s: View<'a>,
    at: usize,
    flags: u16,
    /// The current `i`, `m`, `s`, which a group can change.
    mods: u16,
    ncaps: usize,
    total: usize,
    named: bool,
    names: Vec<Name>,
    path: Vec<(u32, u32)>,
    alts: u32,
    depth: u32,
}
type PRes<T> = Result<T, &'static str>;

impl<'a> Parser<'a> {
    fn parse(s: View<'a>, flags: u16) -> PRes<(Node, Parser<'a>)> {
        let mut p = Parser {
            s,
            at: 0,
            flags,
            mods: flags & (I | M | S),
            ncaps: 1,
            total: 1,
            named: false,
            names: Vec::new(),
            path: Vec::new(),
            alts: 0,
            depth: 0,
        };
        p.scan_groups();
        if p.total > MAX_CAPS {
            return Err("Too many captures");
        }
        let mut n = p.disjunction()?;
        if p.at < s.len() {
            return Err("Unmatched ')'");
        }
        p.resolve(&mut n)?;
        Ok((n, p))
    }
    fn uni(&self) -> bool {
        self.flags & (U | V) != 0
    }
    /// Counts groups in advance, because `\2` can stand before the second group.
    fn scan_groups(&mut self) {
        let (s, mut i, mut class) = (self.s, 0, 0);
        while i < s.len() {
            match u8::try_from(s.at(i)).unwrap_or(0) {
                b'\\' => i += 1,
                b'[' if class == 0 || self.flags & V != 0 => class += 1,
                b']' if class > 0 => class -= 1,
                b'(' if class == 0 => {
                    let next = |k: usize| if i + k < s.len() { s.at(i + k) } else { 0 };
                    if next(1) != b'?' as u16 {
                        self.total += 1;
                    } else if next(2) == b'<' as u16 && next(3) != b'=' as u16 && next(3) != b'!' as u16 {
                        self.total += 1;
                        self.named = true;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    fn peek(&self) -> Option<u32> {
        if self.at >= self.s.len() {
            return None;
        }
        Some(if self.uni() { self.s.code_point(self.at).0 } else { self.s.at(self.at) as u32 })
    }
    fn next(&mut self) -> Option<u32> {
        let c = self.peek()?;
        self.at += if c > 0xFFFF { 2 } else { 1 };
        Some(c)
    }
    fn is(&self, c: u8) -> bool {
        self.at < self.s.len() && self.s.at(self.at) == c as u16
    }
    fn is_at(&self, k: usize, c: u8) -> bool {
        self.at + k < self.s.len() && self.s.at(self.at + k) == c as u16
    }
    fn eat(&mut self, t: &str) -> bool {
        let ok = t.bytes().enumerate().all(|(k, c)| self.is_at(k, c));
        if ok {
            self.at += t.len();
        }
        ok
    }

    fn disjunction(&mut self) -> PRes<Node> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("Regular expression too large");
        }
        let id = self.alts;
        self.alts += 1;
        self.path.push((id, 0));
        let mut alts = vec![self.alternative()?];
        while self.eat("|") {
            if let Some(l) = self.path.last_mut() {
                l.1 += 1;
            }
            alts.push(self.alternative()?);
        }
        self.path.pop();
        self.depth -= 1;
        Ok(if alts.len() == 1 { alts.pop().unwrap_or(Node::Empty) } else { Node::Alt(alts) })
    }
    fn alternative(&mut self) -> PRes<Node> {
        let mut seq = Vec::new();
        while let Some(c) = self.peek() {
            if c == b'|' as u32 || c == b')' as u32 {
                break;
            }
            let caps = self.ncaps as u16;
            let (node, quant) = self.term(c)?;
            let n = self.quantifier(node, quant, caps)?;
            seq.push(n);
        }
        Ok(match seq.len() {
            0 => Node::Empty,
            1 => seq.pop().unwrap_or(Node::Empty),
            _ => Node::Seq(seq),
        })
    }
    fn quantifier(&mut self, node: Node, allowed: bool, caps: u16) -> PRes<Node> {
        let (min, max) = match self.peek().and_then(|c| u8::try_from(c).ok()) {
            Some(b'*') => (0, NONE),
            Some(b'+') => (1, NONE),
            Some(b'?') => (0, 1),
            Some(b'{') => match self.braces() {
                Some(r) => {
                    self.at -= 1;
                    r
                }
                None if self.uni() => return Err("Incomplete quantifier"),
                None => return Ok(node),
            },
            _ => return Ok(node),
        };
        if !allowed {
            return Err("Nothing to repeat");
        }
        self.at += 1;
        if min > max {
            return Err("numbers out of order in {} quantifier");
        }
        let greedy = !self.eat("?");
        Ok(Node::Repeat { node: Box::new(node), min, max, greedy, caps: (caps, self.ncaps as u16) })
    }
    /// `{n}`, `{n,}` or `{n,m}`; without a match it does not move the position.
    fn braces(&mut self) -> Option<(u32, u32)> {
        let start = self.at;
        let r = (|| {
            self.eat("{").then_some(())?;
            let min = self.integer()?;
            let max = if self.eat(",") {
                if self.is(b'}') { NONE } else { self.integer()? }
            } else {
                min
            };
            self.eat("}").then_some((min, max))
        })();
        if r.is_none() {
            self.at = start;
        }
        r
    }
    fn integer(&mut self) -> Option<u32> {
        let start = self.at;
        let mut n = 0u32;
        while let Some(d) = self.peek().and_then(char::from_u32).and_then(|c| c.to_digit(10)) {
            n = n.saturating_mul(10).saturating_add(d).min(NONE - 1);
            self.at += 1;
        }
        (self.at > start).then_some(n)
    }
    fn char_node(&self, c: u32) -> Node {
        if self.mods & I == 0 {
            return Node::Char(c);
        }
        let r = close_case(vec![(c, c)], self.uni());
        if let [(a, b)] = r[..]
            && a == b
        {
            return Node::Char(a);
        }
        Node::Set(r)
    }
    /// One term, and whether it may be repeated.
    fn term(&mut self, c: u32) -> PRes<(Node, bool)> {
        let multi = self.mods & M != 0;
        self.next();
        Ok(match u8::try_from(c).unwrap_or(0) {
            b'^' => (Node::Start(multi), false),
            b'$' => (Node::End(multi), false),
            b'(' => return self.group(),
            b'.' => (Node::Any(self.mods & S != 0), true),
            b'[' => (self.class()?, true),
            b'\\' => return self.escape(),
            b'*' | b'+' | b'?' => return Err("Nothing to repeat"),
            b'{' => {
                if self.uni() {
                    return Err("Nothing to repeat");
                }
                self.at -= 1;
                if self.braces().is_some() {
                    return Err("Nothing to repeat");
                }
                self.at += 1;
                (Node::Char(c), true)
            }
            b'}' | b']' if self.uni() => return Err("Lone quantifier brackets"),
            _ => (self.char_node(c), true),
        })
    }
    fn group(&mut self) -> PRes<(Node, bool)> {
        let (mut index, mut look, mut quant) = (None, None, true);
        let mods = self.mods;
        if self.eat("?") {
            if self.eat(":") {
            } else if self.eat("=") || self.eat("!") {
                look = Some((true, self.s.at(self.at - 1) == b'!' as u16));
                quant = !self.uni();
            } else if self.eat("<=") || self.eat("<!") {
                look = Some((false, self.s.at(self.at - 1) == b'!' as u16));
                quant = false;
            } else if self.eat("<") {
                let name = self.group_name()?;
                let path = self.path.clone();
                for n in self.names.iter().filter(|n| n.name == name) {
                    let apart = n.path.iter().any(|a| path.iter().any(|b| a.0 == b.0 && a.1 != b.1));
                    if !apart {
                        return Err("Duplicate capture group name");
                    }
                }
                self.names.push(Name { name, group: self.ncaps as u16, path });
                index = Some(self.ncaps);
            } else {
                self.modifiers()?;
            }
        } else {
            index = Some(self.ncaps);
        }
        if index.is_some() {
            self.ncaps += 1;
        }
        let n = self.disjunction()?;
        if !self.eat(")") {
            return Err("Unterminated group");
        }
        self.mods = mods;
        let n = Box::new(n);
        Ok(match (index, look) {
            (Some(i), _) => (Node::Group(n, i as u16), true),
            (_, Some((ahead, neg))) => (Node::Look { node: n, ahead, neg }, quant),
            _ => (*n, true),
        })
    }
    /// `(?ims-ims:`
    fn modifiers(&mut self) -> PRes<()> {
        let (mut on, mut off, mut minus) = (0, 0, false);
        loop {
            let bit = match self.next().and_then(|c| u8::try_from(c).ok()) {
                Some(b'i') => I,
                Some(b'm') => M,
                Some(b's') => S,
                Some(b'-') if !minus => {
                    minus = true;
                    continue;
                }
                Some(b':') if on | off != 0 => break,
                _ => return Err("Invalid group"),
            };
            if (on | off) & bit != 0 {
                return Err("Repeated flag in modifiers");
            }
            *(if minus { &mut off } else { &mut on }) |= bit;
        }
        self.mods = (self.mods | on) & !off;
        Ok(())
    }
    fn group_name(&mut self) -> PRes<Vec<u16>> {
        const BAD: PRes<Vec<u16>> = Err("Invalid capture group name");
        let mut out = Vec::new();
        loop {
            if self.at >= self.s.len() {
                return BAD;
            }
            // A name is always a sequence of Unicode characters, also without the flag `u`.
            let (mut c, n) = self.s.code_point(self.at);
            self.at += n;
            if c == b'>' as u32 {
                return if out.is_empty() { BAD } else { Ok(out) };
            }
            if c == b'\\' as u32 {
                if !self.eat("u") {
                    return BAD;
                }
                match self.unicode_escape(true) {
                    Some(x) => c = x,
                    None => return BAD,
                }
            }
            let ok = if out.is_empty() { unicode::is_id_start(c) } else { unicode::is_id_continue(c) };
            if !ok {
                return BAD;
            }
            push_code_point(&mut out, c);
        }
    }
    fn hex(&mut self, n: usize) -> Option<u32> {
        let mut r = 0;
        for k in 0..n {
            let c = if self.at + k < self.s.len() { self.s.at(self.at + k) } else { 0 };
            r = r * 16 + char::from_u32(c as u32)?.to_digit(16)?;
        }
        self.at += n;
        Some(r)
    }
    /// The rest after `\u`.
    fn unicode_escape(&mut self, unicode: bool) -> Option<u32> {
        let start = self.at;
        if unicode && self.eat("{") {
            let mut r = 0u32;
            let mut any = false;
            while let Some(d) = self.peek().and_then(char::from_u32).and_then(|c| c.to_digit(16)) {
                r = r.saturating_mul(16).saturating_add(d);
                any = true;
                self.at += 1;
            }
            if any && r <= MAX_CP && self.eat("}") {
                return Some(r);
            }
            self.at = start;
            return None;
        }
        let a = self.hex(4)?;
        if unicode && (0xD800..0xDC00).contains(&a) {
            let mid = self.at;
            if self.eat("\\u")
                && let Some(b) = self.hex(4)
                && (0xDC00..0xE000).contains(&b)
            {
                return Some(0x10000 + ((a - 0xD800) << 10) + (b - 0xDC00));
            }
            self.at = mid;
        }
        Some(a)
    }
    fn escape(&mut self) -> PRes<(Node, bool)> {
        let Some(c) = self.peek() else { return Err("\\ at end of pattern") };
        let fold = self.mods & I != 0;
        match u8::try_from(c).unwrap_or(0) {
            b @ (b'b' | b'B') => {
                self.at += 1;
                return Ok((Node::Word { neg: b == b'B', fold: fold && self.uni() }, false));
            }
            b'1'..=b'9' => {
                let start = self.at;
                let n = self.integer().unwrap_or(0);
                if (n as usize) < self.total {
                    return Ok((Node::Back { groups: vec![n as u16], name: None, fold }, true));
                }
                if self.uni() {
                    return Err("Invalid escape");
                }
                self.at = start;
            }
            b'k' if self.uni() || self.named => {
                self.at += 1;
                if !self.eat("<") {
                    return Err("Invalid named reference");
                }
                let name = self.group_name().map_err(|_| "Invalid named reference")?;
                return Ok((Node::Back { groups: Vec::new(), name: Some(name), fold }, true));
            }
            _ => {}
        }
        if let Some(set) = self.class_escape()? {
            return Ok((self.set_node(set)?, true));
        }
        let c = self.char_escape(false)?;
        Ok((self.char_node(c), true))
    }
    fn set_node(&self, v: VSet) -> PRes<Node> {
        if v.strings.is_empty() {
            return Ok(Node::Set(v.chars));
        }
        // The longest strings first, the empty one at the end.
        let mut strings = v.strings;
        let units = |s: &Vec<u32>| s.iter().map(|&c| if c > 0xFFFF { 2 } else { 1 }).sum::<usize>();
        strings.sort_by_key(|s| std::cmp::Reverse(units(s)));
        strings.dedup();
        let empty = strings.last().is_some_and(|s| s.is_empty());
        if empty {
            strings.pop();
        }
        let mut alts: Vec<Node> =
            strings.into_iter().map(|s| Node::Seq(s.into_iter().map(|c| self.char_node(c)).collect())).collect();
        alts.push(Node::Set(v.chars));
        if empty {
            alts.push(Node::Empty);
        }
        Ok(Node::Alt(alts))
    }
    /// `\d`, `\w`, `\s`, `\p{...}` and their opposites; the set is already closed over case.
    fn class_escape(&mut self) -> PRes<Option<VSet>> {
        let Some(c) = self.peek().and_then(|c| u8::try_from(c).ok()) else { return Ok(None) };
        let fold = self.mods & I != 0;
        let r = match c | 32 {
            b'd' => digits(),
            b's' => spaces(),
            b'w' => words(fold && self.uni()),
            b'p' if self.uni() => {
                self.at += 1;
                return self.property(c == b'P', fold).map(Some);
            }
            _ => return Ok(None),
        };
        self.at += 1;
        let chars = if c.is_ascii_uppercase() { invert(&r) } else { r };
        Ok(Some(VSet { chars, ..VSet::default() }))
    }
    fn property(&mut self, neg: bool, fold: bool) -> PRes<VSet> {
        const BAD: &str = "Invalid property name";
        if !self.eat("{") {
            return Err(BAD);
        }
        let mut text = String::new();
        loop {
            match self.next().and_then(char::from_u32) {
                Some('}') => break,
                Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '=' => text.push(c),
                _ => return Err(BAD),
            }
        }
        let (name, value) = match text.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (text.as_str(), None),
        };
        if let Some(r) = unicode::property(name, value) {
            let mut r = r.clone();
            // With the flag `v` we invert the set already closed, with `u` the other way round.
            let v = self.flags & V != 0;
            if neg && !v {
                r = invert(&r);
            }
            if fold {
                r = close_case(r, true);
            }
            if neg && v {
                r = invert(&r);
            }
            return Ok(VSet { chars: r, ..VSet::default() });
        }
        if self.flags & V != 0
            && !neg
            && value.is_none()
            && let Some(list) = unicode::string_property(name)
        {
            let mut out = VSet { may_strings: true, ..VSet::default() };
            for s in list {
                self.add_string(&mut out, s);
            }
            out.chars = normalize(std::mem::take(&mut out.chars));
            return Ok(out);
        }
        Err(BAD)
    }
    fn char_escape(&mut self, in_class: bool) -> PRes<u32> {
        let start = self.at;
        let Some(c) = self.next() else { return Err("\\ at end of pattern") };
        let uni = self.uni();
        Ok(match u8::try_from(c).unwrap_or(0) {
            b't' => 9,
            b'n' => 10,
            b'v' => 11,
            b'f' => 12,
            b'r' => 13,
            b'c' => {
                let l = self.peek().and_then(|c| u8::try_from(c).ok()).unwrap_or(0);
                if l.is_ascii_alphabetic() || in_class && !uni && (l.is_ascii_digit() || l == b'_') {
                    self.at += 1;
                    return Ok(l as u32 % 32);
                }
                if uni {
                    return Err("Invalid unicode escape");
                }
                // `\c` without a letter is an ordinary backslash; `c` stays for later.
                self.at = start;
                b'\\' as u32
            }
            b'0' if !matches!(self.peek(), Some(48..=57)) => 0,
            b'0'..=b'9' if uni => return Err(if in_class { "Invalid class escape" } else { "Invalid decimal escape" }),
            b @ b'0'..=b'7' => {
                // The old octal form, at most \377.
                let mut r = (b - b'0') as u32;
                while let Some(d @ 48..=55) = self.peek()
                    && r * 8 + d - 48 <= 255
                    && self.at - start < 3
                {
                    r = r * 8 + d - 48;
                    self.at += 1;
                }
                r
            }
            b'x' => match self.hex(2) {
                Some(x) => x,
                None if uni => return Err("Invalid escape"),
                None => c,
            },
            b'u' => match self.unicode_escape(uni) {
                Some(x) => x,
                None if uni => return Err("Invalid Unicode escape"),
                None => c,
            },
            b if uni => {
                if b"^$\\.*+?()[]{}|/".contains(&b) && b != 0 || in_class && b == b'-' {
                    c
                } else {
                    return Err("Invalid escape");
                }
            }
            b'k' if self.named => return Err("Invalid named reference"),
            _ => c,
        })
    }

    // ----- classes of characters -----

    fn class(&mut self) -> PRes<Node> {
        if self.flags & V != 0 {
            let v = self.class_v()?;
            return self.set_node(v);
        }
        let neg = self.eat("^");
        let fold = self.mods & I != 0;
        let mut plain: Ranges = Vec::new();
        let mut done: Ranges = Vec::new();
        const BAD: &str = "Unterminated character class";
        loop {
            if self.eat("]") {
                break;
            }
            let a = self.class_atom()?;
            // A range: an atom, a hyphen and another atom before the end of the class.
            if self.is(b'-') && !self.is_at(1, b']') {
                self.at += 1;
                if self.at >= self.s.len() {
                    return Err(BAD);
                }
                let b = self.class_atom()?;
                match (a, b) {
                    (Ok(x), Ok(y)) => {
                        if x > y {
                            return Err("Range out of order in character class");
                        }
                        plain.push((x, y));
                    }
                    _ if self.uni() => return Err("Invalid character class"),
                    (a, b) => {
                        plain.push((45, 45));
                        for x in [a, b] {
                            match x {
                                Ok(c) => plain.push((c, c)),
                                Err(r) => done.extend(r),
                            }
                        }
                    }
                }
                continue;
            }
            match a {
                Ok(c) => plain.push((c, c)),
                Err(r) => done.extend(r),
            }
        }
        let mut r = normalize(plain);
        if fold {
            r = close_case(r, self.uni());
        }
        r.extend(done);
        r = normalize(r);
        Ok(Node::Set(if neg { invert(&r) } else { r }))
    }
    /// A single character or a ready set.
    fn class_atom(&mut self) -> PRes<Result<u32, Ranges>> {
        let Some(c) = self.next() else { return Err("Unterminated character class") };
        if c != b'\\' as u32 {
            return Ok(Ok(c));
        }
        if self.at >= self.s.len() {
            return Err("\\ at end of pattern");
        }
        if self.eat("b") {
            return Ok(Ok(8));
        }
        if let Some(v) = self.class_escape()? {
            return Ok(Err(v.chars));
        }
        self.char_escape(true).map(Ok)
    }
    fn add_string(&self, v: &mut VSet, s: Vec<u32>) {
        let fold = self.mods & I != 0;
        if let [c] = s[..] {
            let r = vec![(c, c)];
            v.chars.extend(if fold { close_case(r, true) } else { r });
        } else {
            v.strings.push(if fold { s.into_iter().map(unicode::fold).collect() } else { s });
        }
    }
    /// A class with the flag `v`, after the opening bracket.
    fn class_v(&mut self) -> PRes<VSet> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("Regular expression too large");
        }
        let neg = self.eat("^");
        let mut acc = VSet::default();
        const BAD_OP: &str = "Invalid set operation in character class";
        // The operation is chosen by what stands after the first argument: 0 not known yet, 1 union, 2 intersection, 3
        // difference.
        let mut mode = 0;
        while !self.eat("]") {
            if self.at >= self.s.len() {
                return Err("Unterminated character class");
            }
            if mode > 1 {
                if !self.eat(if mode == 2 { "&&" } else { "--" }) || self.is(b'&') {
                    return Err(BAD_OP);
                }
                let (b, _) = self.operand_v()?;
                acc.strings.retain(|s| b.strings.contains(s) == (mode == 2));
                if mode == 2 {
                    acc.chars = intersect(&acc.chars, &b.chars);
                    acc.may_strings &= b.may_strings;
                } else {
                    acc.chars = intersect(&acc.chars, &invert(&b.chars));
                }
                continue;
            }
            let (mut b, single) = self.operand_v()?;
            let first = mode == 0;
            mode = 1;
            if let Some(x) = single
                && self.is(b'-')
                && !self.is_at(1, b'-')
            {
                self.at += 1;
                let (_, Some(y)) = self.operand_v()? else { return Err("Invalid character class") };
                if x > y {
                    return Err("Range out of order in character class");
                }
                let r = vec![(x, y)];
                b.chars = if self.mods & I != 0 { close_case(r, true) } else { r };
            } else if first && self.is(b'&') && self.is_at(1, b'&') {
                mode = 2;
            } else if first && self.is(b'-') && self.is_at(1, b'-') {
                mode = 3;
            }
            acc.chars.extend(b.chars);
            acc.chars = normalize(std::mem::take(&mut acc.chars));
            acc.strings.extend(b.strings);
            acc.may_strings |= b.may_strings;
        }
        self.depth -= 1;
        if neg {
            if acc.may_strings {
                return Err("Negated character class may contain strings");
            }
            acc.chars = invert(&acc.chars);
            acc.strings.clear();
        }
        Ok(acc)
    }
    /// An argument of an operation on sets; the second result is the character, if it was a single one.
    fn operand_v(&mut self) -> PRes<(VSet, Option<u32>)> {
        if self.eat("[") {
            return Ok((self.class_v()?, None));
        }
        let start = self.at;
        if self.eat("\\") {
            if self.eat("q{") {
                let mut v = VSet::default();
                loop {
                    let mut s = Vec::new();
                    while !self.is(b'|') && !self.is(b'}') {
                        s.push(self.set_char()?);
                    }
                    v.may_strings |= s.len() != 1;
                    self.add_string(&mut v, s);
                    if self.eat("}") {
                        v.chars = normalize(std::mem::take(&mut v.chars));
                        return Ok((v, None));
                    }
                    self.at += 1;
                }
            }
            if let Some(v) = self.class_escape()? {
                return Ok((v, None));
            }
            self.at = start;
        }
        let c = self.set_char()?;
        let mut v = VSet::default();
        self.add_string(&mut v, vec![c]);
        Ok((v, Some(c)))
    }
    fn set_char(&mut self) -> PRes<u32> {
        const BAD: &str = "Invalid character in character class";
        let Some(c) = self.next() else { return Err("Unterminated character class") };
        let b = u8::try_from(c).unwrap_or(0);
        if b == b'\\' {
            if self.eat("b") {
                return Ok(8);
            }
            if let Some(p) = self.peek().and_then(|c| u8::try_from(c).ok())
                && b"&-!#%,:;<=>@`~".contains(&p)
            {
                self.at += 1;
                return Ok(p as u32);
            }
            return self.char_escape(false);
        }
        if b != 0 && b"()[]{}/-|".contains(&b) {
            return Err(BAD);
        }
        if b != 0 && b"&!#$%*+,.:;<=>?@^`~".contains(&b) && self.is(b) {
            return Err("Invalid set operation in character class");
        }
        Ok(c)
    }

    /// Turns names in references into numbers of groups.
    fn resolve(&self, n: &mut Node) -> PRes<()> {
        match n {
            Node::Seq(v) | Node::Alt(v) => v.iter_mut().try_for_each(|n| self.resolve(n)),
            Node::Group(n, _) | Node::Repeat { node: n, .. } | Node::Look { node: n, .. } => self.resolve(n),
            Node::Back { groups, name: Some(name), .. } => {
                groups.extend(self.names.iter().filter(|n| n.name == *name).map(|n| n.group));
                if groups.is_empty() { Err("Invalid named capture referenced") } else { Ok(()) }
            }
            _ => Ok(()),
        }
    }
}

// ----- bajtkod -----

#[derive(Clone, Copy, Debug)]
enum Op {
    Char(u32),
    Set(u16),
    /// Any character; `false` leaves out ends of lines.
    Any(bool),
    /// The same tests when moving backwards (lookbehind).
    CharB(u32),
    SetB(u16),
    AnyB(bool),
    /// First `a`, and `b` after a failure.
    Split { a: u32, b: u32 },
    Jump(u32),
    Save(u16),
    /// Forgets groups from the previous turn of a loop.
    Reset { from: u16, to: u16 },
    LoopInit { r: u16 },
    LoopHead { r: u16, k: u16 },
    LoopEnter { r: u16 },
    LoopEnd { r: u16, k: u16 },
    /// A repetition of one character; the test is described by the next instruction.
    Rep { min: u32, max: u32, greedy: bool },
    Start(bool),
    End(bool),
    Word { neg: bool, fold: bool },
    Back { k: u16, fold: bool, back: bool },
    /// A subpattern that does not move the position; the rest goes from `next`.
    Look { neg: bool, next: u32 },
    Match,
}
#[derive(Clone, Copy, Debug)]
struct Loop {
    min: u32,
    max: u32,
    greedy: bool,
    head: u32,
    exit: u32,
}

pub struct Program {
    ops: Vec<Op>,
    sets: Vec<CharSet>,
    loops: Vec<Loop>,
    backs: Vec<Vec<u16>>,
    nregs: usize,
    pub ncaps: usize,
    /// Names of groups in the order of appearance; one name can have several groups.
    pub names: Vec<(JsStr, Vec<u16>)>,
    unicode: bool,
    sticky: bool,
    /// The set of possible first characters.
    first: Option<CharSet>,
    /// The pattern begins with `^` without the flag `m`.
    anchored: bool,
    literal: Option<Literal>,
}
/// Text that every match contains, so the search can go from one place where it stands to another.
struct Literal {
    text: Vec<u16>,
    /// How far from the beginning of a match it stands; `max` can be `NONE`.
    min: u32,
    max: u32,
}
impl Literal {
    fn better(self, other: Option<Literal>) -> Option<Literal> {
        let rank = |l: &Literal| (l.max != NONE, l.text.len());
        match other {
            Some(o) if rank(&o) >= rank(&self) => Some(o),
            _ => Some(self),
        }
    }
    /// Looks through a pattern that has to match whole. `run` is the text that ends at the current place.
    fn find(n: &Node, at: &mut (u32, u32), run: &mut Literal, best: &mut Option<Literal>) {
        match n {
            Node::Char(c) if *c < 0xD800 => {
                run.text.push(*c as u16);
                *at = (at.0 + 1, at.1.saturating_add(1));
                return;
            }
            Node::Seq(v) => return v.iter().for_each(|n| Literal::find(n, at, run, best)),
            Node::Group(n, _) => return Literal::find(n, at, run, best),
            // These take no characters, so the text goes on behind them.
            Node::Start(_) | Node::End(_) | Node::Word { .. } | Node::Look { .. } => return,
            _ => {}
        }
        let (min, max) = n.width();
        *at = (at.0.saturating_add(min), at.1.saturating_add(max));
        Literal::end(at, run, best);
    }
    /// Ends the current text; the next one begins at `at`.
    fn end(at: &(u32, u32), run: &mut Literal, best: &mut Option<Literal>) {
        let done = std::mem::replace(run, Literal { text: Vec::new(), min: at.0, max: at.1 });
        if done.text.len() > 1 || !done.text.is_empty() && done.max != NONE {
            *best = done.better(best.take());
        }
    }
    fn of(n: &Node) -> Option<Literal> {
        let (mut at, mut best) = ((0, 0), None);
        let mut run = Literal { text: Vec::new(), min: 0, max: 0 };
        Literal::find(n, &mut at, &mut run, &mut best);
        Literal::end(&at, &mut run, &mut best);
        best
    }
}

struct Compiler {
    p: Program,
    back: bool,
}
impl Node {
    /// The least and the greatest number of UTF-16 units it takes; `NONE` is no limit.
    fn width(&self) -> (u32, u32) {
        match self {
            Node::Char(c) => (1, if *c < 0x10000 { 1 } else { 2 }),
            // With the flag `u` a character can take two units.
            Node::Set(_) | Node::Any(_) => (1, 2),
            Node::Seq(v) => v.iter().map(Node::width).fold((0, 0), |a, b| (a.0.saturating_add(b.0), a.1.saturating_add(b.1))),
            Node::Alt(v) => v.iter().map(Node::width).fold((NONE, 0), |a, b| (a.0.min(b.0), a.1.max(b.1))),
            Node::Group(n, _) => n.width(),
            Node::Repeat { node, min, max, .. } => {
                let (a, b) = node.width();
                (a.saturating_mul(*min), if b == 0 { 0 } else { b.saturating_mul(*max) })
            }
            Node::Empty | Node::Look { .. } | Node::Start(_) | Node::End(_) | Node::Word { .. } => (0, 0),
            _ => (0, NONE),
        }
    }
    /// Whether every match takes at least one character.
    fn consumes(&self) -> bool {
        match self {
            Node::Char(_) | Node::Set(_) | Node::Any(_) => true,
            Node::Seq(v) => v.iter().any(Node::consumes),
            Node::Alt(v) => v.iter().all(Node::consumes),
            Node::Group(n, _) => n.consumes(),
            Node::Repeat { node, min, .. } => *min > 0 && node.consumes(),
            _ => false,
        }
    }
    /// Adds possible first characters; `false` when it can be anything.
    fn first(&self, out: &mut Ranges) -> bool {
        match self {
            Node::Char(c) => {
                out.push((*c, *c));
                true
            }
            Node::Set(r) => {
                out.extend(r);
                true
            }
            Node::Seq(v) => {
                for n in v {
                    if matches!(n, Node::Look { .. } | Node::Start(_) | Node::End(_) | Node::Word { .. }) {
                        continue;
                    }
                    if !n.first(out) {
                        return false;
                    }
                    if n.consumes() {
                        return true;
                    }
                }
                false
            }
            Node::Alt(v) => v.iter().all(|n| n.first(out) && n.consumes()),
            Node::Group(n, _) => n.first(out),
            Node::Repeat { node, .. } => node.first(out),
            _ => false,
        }
    }
    fn anchored(&self) -> bool {
        match self {
            Node::Start(multi) => !multi,
            Node::Seq(v) => v.first().is_some_and(Node::anchored),
            Node::Alt(v) => v.iter().all(Node::anchored),
            Node::Group(n, _) => n.anchored(),
            _ => false,
        }
    }
}
impl Compiler {
    fn build(n: Node, p: Parser) -> Program {
        let mut names: Vec<(JsStr, Vec<u16>)> = Vec::new();
        for x in &p.names {
            let s = JsStr::wide(&x.name);
            match names.iter_mut().find(|e| e.0 == s) {
                Some(e) => e.1.push(x.group),
                None => names.push((s, vec![x.group])),
            }
        }
        let mut first = Vec::new();
        let first = (n.consumes() && n.first(&mut first)).then(|| {
            let mut r = first;
            if p.uni() {
                // The search goes by units, so a pair begins with any high half.
                if r.iter().any(|x| x.1 > 0xFFFF) {
                    r.push((0xD800, 0xDBFF));
                }
            }
            CharSet::new(normalize(r))
        });
        let mut c = Compiler {
            p: Program {
                ops: Vec::new(),
                sets: Vec::new(),
                loops: Vec::new(),
                backs: Vec::new(),
                nregs: 0,
                ncaps: p.ncaps,
                names,
                unicode: p.uni(),
                sticky: p.flags & Y != 0,
                first,
                anchored: n.anchored(),
                literal: if n.anchored() || p.flags & Y != 0 { None } else { Literal::of(&n) },
            },
            back: false,
        };
        c.emit(&n);
        c.p.ops.push(Op::Match);
        c.p.ops.shrink_to_fit();
        c.p
    }
    fn at(&self) -> u32 {
        self.p.ops.len() as u32
    }
    fn set(&mut self, r: &Ranges) -> u16 {
        let s = CharSet::new(r.clone());
        let i = self.p.sets.iter().position(|x| *x == s).unwrap_or_else(|| {
            self.p.sets.push(s);
            self.p.sets.len() - 1
        });
        i.min(u16::MAX as usize) as u16
    }
    fn single(&mut self, n: &Node) -> Option<Op> {
        Some(match n {
            Node::Char(c) => Op::Char(*c),
            Node::Any(all) => Op::Any(*all),
            Node::Set(r) => Op::Set(self.set(r)),
            _ => return None,
        })
    }
    fn emit(&mut self, n: &Node) {
        if let Some(op) = self.single(n) {
            self.p.ops.push(match op {
                Op::Char(c) if self.back => Op::CharB(c),
                Op::Any(x) if self.back => Op::AnyB(x),
                Op::Set(x) if self.back => Op::SetB(x),
                op => op,
            });
            return;
        }
        match n {
            Node::Empty | Node::Char(_) | Node::Set(_) | Node::Any(_) => {}
            Node::Seq(v) if self.back => v.iter().rev().for_each(|n| self.emit(n)),
            Node::Seq(v) => v.iter().for_each(|n| self.emit(n)),
            Node::Alt(v) => {
                let mut ends = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 == v.len() {
                        self.emit(n);
                        break;
                    }
                    let split = self.at() as usize;
                    self.p.ops.push(Op::Match);
                    self.emit(n);
                    ends.push(self.at() as usize);
                    self.p.ops.push(Op::Match);
                    self.p.ops[split] = Op::Split { a: split as u32 + 1, b: self.at() };
                }
                let end = self.at();
                ends.into_iter().for_each(|e| self.p.ops[e] = Op::Jump(end));
            }
            Node::Group(n, i) => {
                let b = self.back as u16;
                self.p.ops.push(Op::Save(i * 2 + b));
                self.emit(n);
                self.p.ops.push(Op::Save(i * 2 + 1 - b));
            }
            Node::Repeat { node, min, max, greedy, caps } => self.repeat(node, *min, *max, *greedy, *caps),
            Node::Back { groups, fold, .. } => {
                self.p.backs.push(groups.clone());
                self.p.ops.push(Op::Back { k: (self.p.backs.len() - 1) as u16, fold: *fold, back: self.back });
            }
            Node::Look { node, ahead, neg } => {
                let at = self.at() as usize;
                self.p.ops.push(Op::Match);
                let old = std::mem::replace(&mut self.back, !ahead);
                self.emit(node);
                self.back = old;
                self.p.ops.push(Op::Match);
                self.p.ops[at] = Op::Look { neg: *neg, next: self.at() };
            }
            Node::Start(m) => self.p.ops.push(Op::Start(*m)),
            Node::End(m) => self.p.ops.push(Op::End(*m)),
            Node::Word { neg, fold } => self.p.ops.push(Op::Word { neg: *neg, fold: *fold }),
        }
    }
    fn repeat(&mut self, n: &Node, min: u32, max: u32, greedy: bool, caps: (u16, u16)) {
        if max == 0 {
            return;
        }
        if (min, max) == (1, 1) {
            return self.emit(n);
        }
        if !self.back
            && let Some(op) = self.single(n)
        {
            self.p.ops.extend([Op::Rep { min, max, greedy }, op]);
            return;
        }
        let reset = (caps.0 < caps.1).then_some(Op::Reset { from: caps.0 * 2, to: caps.1 * 2 });
        let split = |a: u32, b: u32| if greedy { Op::Split { a, b } } else { Op::Split { a: b, b: a } };
        // The simple case: an option or a star whose turn is never empty.
        if min == 0 && (max == 1 || max == NONE) && n.consumes() {
            let head = self.at();
            self.p.ops.push(Op::Match);
            self.p.ops.extend(reset);
            self.emit(n);
            if max == NONE {
                self.p.ops.push(Op::Jump(head));
            }
            self.p.ops[head as usize] = split(head + 1, self.at());
            return;
        }
        // The same with at least one turn needs no counting either.
        if min == 1 && max == NONE && n.consumes() {
            let head = self.at();
            self.p.ops.extend(reset);
            self.emit(n);
            let end = self.at();
            self.p.ops.push(split(head, end + 1));
            return;
        }
        let r = self.p.nregs as u16;
        self.p.nregs += 2;
        let k = self.p.loops.len() as u16;
        self.p.ops.push(Op::LoopInit { r });
        let head = self.at();
        self.p.loops.push(Loop { min, max, greedy, head, exit: 0 });
        self.p.ops.push(Op::LoopHead { r, k });
        self.p.ops.push(Op::LoopEnter { r });
        self.p.ops.extend(reset);
        self.emit(n);
        self.p.ops.push(Op::LoopEnd { r, k });
        self.p.loops[k as usize].exit = self.at();
    }
}

// ----- dopasowanie -----

trait Input: Copy {
    /// The first place from `from` where the text stands.
    fn find(self, text: &[u16], from: usize) -> Option<usize>;
    fn len(self) -> usize;
    fn at(self, i: usize) -> u32;
}
/// `same` compares with the text a piece as long as it.
fn find_text<U: Copy + PartialEq>(s: &[U], first: U, n: usize, from: usize, same: impl Fn(&[U]) -> bool) -> Option<usize> {
    let last = s.len().checked_sub(n)?;
    let mut at = from;
    while at <= last {
        at += s[at..=last].iter().position(|&c| c == first)?;
        if same(&s[at..at + n]) {
            return Some(at);
        }
        at += 1;
    }
    None
}
impl Input for &[u8] {
    fn find(self, text: &[u16], from: usize) -> Option<usize> {
        let first = u8::try_from(text[0]).ok()?;
        find_text(self, first, text.len(), from, |p| p.iter().zip(text).all(|(&a, &b)| a as u16 == b))
    }
    #[inline(always)]
    fn len(self) -> usize {
        <[u8]>::len(self)
    }
    #[inline(always)]
    fn at(self, i: usize) -> u32 {
        self[i] as u32
    }
}
impl Input for &[u16] {
    fn find(self, text: &[u16], from: usize) -> Option<usize> {
        find_text(self, text[0], text.len(), from, |p| p == text)
    }
    #[inline(always)]
    fn len(self) -> usize {
        <[u16]>::len(self)
    }
    #[inline(always)]
    fn at(self, i: usize) -> u32 {
        self[i] as u32
    }
}

/// An entry of the stack of backtracking: a place to return to or a value to restore.
#[derive(Clone, Copy)]
enum Bt {
    Branch { pc: u32, pos: u32 },
    /// A greedy repetition of a character can give characters back down to `min`.
    Range { pc: u32, min: u32, pos: u32 },
    Lazy { pc: u32, pos: u32, left: u32 },
    Cap { i: u16, old: u32 },
    Reg { i: u16, old: u32 },
}

/// The matching was interrupted: the pattern is too expensive or the time is over.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    TooComplex,
    Interrupted,
}
/// The total limit of steps of one call, around a second.
const MAX_STEPS: u64 = 300_000_000;
const POLL: u32 = 1 << 16;
/// After so many steps the matching remembers its failures. Ordinary patterns never get there and pay nothing.
const DEAR: u64 = 1 << 20;
/// The most memory for that, in bits: 32 MB.
const MAX_MEMO: usize = 1 << 28;

/// The choices already made and the places in the text where they were made. The same choice in the same place can only
/// fail again.
struct Memo {
    /// The number of the choice for each operation, or `NONE`.
    points: Vec<u32>,
    seen: Vec<u64>,
    /// How many places the text has.
    places: usize,
}
impl Memo {
    /// Counts first, with one test for every choice.
    fn is_new(&mut self, pc: usize, pos: usize) -> bool {
        let point = self.points[pc];
        if point == NONE {
            return true;
        }
        let i = point as usize * self.places + pos;
        let bit = 1 << (i % 64);
        let new = self.seen[i / 64] & bit == 0;
        self.seen[i / 64] |= bit;
        new
    }
}
/// The limit of the stack of backtracking: 64 MB.
const MAX_BT: usize = 4 << 20;

/// Working memory, kept between matches.
#[derive(Default)]
pub struct Room {
    /// Remember failures from the first step, for tests.
    eager: bool,
    regs: Vec<u32>,
    bt: Vec<Bt>,
}
/// How long a stack of choices may stay between matches: 16 kB.
const MAX_IDLE: usize = 1 << 10;

/// Positions of groups: the start and the end, or `NONE`.
pub type Caps = Vec<u32>;

impl Program {
    /// Searches for a match from `start`. `poll` tells now and then whether to stop.
    pub fn exec(
        &self,
        s: View,
        start: usize,
        room: &mut Room,
        poll: &mut dyn FnMut() -> bool,
    ) -> Result<Option<Caps>, Stop> {
        match s {
            View::L(b) => self.search(b, start, room, poll),
            View::W(u) => self.search(u, start, room, poll),
        }
    }
    /// The memory of failures for a text of this length, when it can be told that the past of a choice doesn't matter:
    /// not with references to groups, not inside of counted loops, which know where their turn began, and not inside of
    /// lookarounds, where a choice may have succeeded.
    fn memo(&self, len: usize) -> Option<Memo> {
        let mut points = vec![0; self.ops.len()];
        for (i, op) in self.ops.iter().enumerate() {
            match *op {
                Op::Back { .. } => return None,
                Op::Look { next, .. } => points[i..next as usize].fill(NONE),
                Op::LoopHead { k, .. } => {
                    let l = self.loops[k as usize];
                    points[i + usize::from(l.max == NONE)..l.exit as usize].fill(NONE);
                }
                Op::Split { .. } => {}
                _ => points[i] = NONE,
            }
        }
        let mut n = 0;
        for p in points.iter_mut().filter(|p| **p != NONE) {
            *p = n;
            n += 1;
        }
        let places = len + 1;
        let bits = places.checked_mul(n as usize).filter(|b| (1..=MAX_MEMO).contains(b))?;
        Some(Memo { points, seen: vec![0; bits.div_ceil(64)], places })
    }
    fn may_start<T: Input>(&self, s: T, at: usize) -> bool {
        self.first.as_ref().is_none_or(|f| at < s.len() && f.has(s.at(at)))
    }
    fn search<T: Input>(
        &self,
        s: T,
        start: usize,
        room: &mut Room,
        poll: &mut dyn FnMut() -> bool,
    ) -> Result<Option<Caps>, Stop> {
        // Whether the match can only begin in one place.
        let fixed = self.sticky || self.anchored;
        if self.anchored && start > 0 || fixed && !self.may_start(s, start) {
            return Ok(None);
        }
        room.bt.clear();
        if room.bt.capacity() > MAX_IDLE {
            room.bt = Vec::new();
        }
        room.regs.clear();
        room.regs.resize(self.nregs, 0);
        let mut m = Matcher {
            p: self,
            s,
            caps: vec![NONE; self.ncaps * 2],
            regs: &mut room.regs,
            bt: &mut room.bt,
            fuel: POLL,
            total: 0,
            memo: if room.eager { self.memo(s.len()) } else { None },
            poll,
        };
        let mut at = start;
        if self.unicode && at > 0 && at < s.len() && is_low(s.at(at)) && is_high(s.at(at - 1)) {
            at -= 1;
        }
        // Where the text that every match contains stands, from the last search.
        let mut found = 0;
        loop {
            if let Some(l) = &self.literal {
                let from = at + l.min as usize;
                if found < from || found == 0 {
                    match s.find(&l.text, from) {
                        Some(i) => found = i,
                        None => return Ok(None),
                    }
                }
                // With the flag `u` a jump could end inside of a pair.
                if l.max != NONE && !self.unicode {
                    at = at.max(found.saturating_sub(l.max as usize));
                }
            }
            if !fixed
                && let Some(f) = &self.first
            {
                // In the mode `u` a match can't begin inside of a surrogate pair.
                let mid = |i: usize| self.unicode && i > start && is_low(s.at(i)) && is_high(s.at(i - 1));
                while at < s.len() && (!f.has(s.at(at)) || mid(at)) {
                    at += 1;
                }
                if at >= s.len() {
                    return Ok(None);
                }
                if self.literal.as_ref().is_some_and(|l| at + l.min as usize > found) {
                    continue;
                }
            }
            if let Some(end) = m.run(0, at)? {
                m.caps[0] = at as u32;
                m.caps[1] = end as u32;
                return Ok(Some(m.caps));
            }
            if fixed || at >= s.len() {
                return Ok(None);
            }
            m.caps.fill(NONE);
            at += if self.unicode && at + 1 < s.len() && is_high(s.at(at)) && is_low(s.at(at + 1)) { 2 } else { 1 };
        }
    }
}
fn is_high(c: u32) -> bool {
    (0xD800..0xDC00).contains(&c)
}
fn is_low(c: u32) -> bool {
    (0xDC00..0xE000).contains(&c)
}

struct Matcher<'a, T> {
    p: &'a Program,
    s: T,
    caps: Caps,
    regs: &'a mut Vec<u32>,
    bt: &'a mut Vec<Bt>,
    fuel: u32,
    total: u64,
    memo: Option<Memo>,
    poll: &'a mut dyn FnMut() -> bool,
}
impl<T: Input> Matcher<'_, T> {
    #[cold]
    fn refuel(&mut self) -> Result<(), Stop> {
        self.fuel = POLL;
        self.total += POLL as u64;
        if self.total > MAX_STEPS || self.bt.len() > MAX_BT {
            return Err(Stop::TooComplex);
        }
        if self.total == DEAR {
            self.memo = self.p.memo(self.s.len());
        }
        if (self.poll)() { Err(Stop::Interrupted) } else { Ok(()) }
    }
    #[inline(always)]
    fn fwd(&self, pos: usize) -> Option<(u32, usize)> {
        if pos >= self.s.len() {
            return None;
        }
        let c = self.s.at(pos);
        if self.p.unicode && is_high(c) && pos + 1 < self.s.len() && is_low(self.s.at(pos + 1)) {
            return Some((0x10000 + ((c - 0xD800) << 10) + (self.s.at(pos + 1) - 0xDC00), pos + 2));
        }
        Some((c, pos + 1))
    }
    #[inline(always)]
    fn bwd(&self, pos: usize) -> Option<(u32, usize)> {
        if pos == 0 {
            return None;
        }
        let c = self.s.at(pos - 1);
        if self.p.unicode && is_low(c) && pos > 1 && is_high(self.s.at(pos - 2)) {
            return Some((0x10000 + ((self.s.at(pos - 2) - 0xD800) << 10) + (c - 0xDC00), pos - 2));
        }
        Some((c, pos - 1))
    }
    #[inline(always)]
    fn test(&self, op: Op, c: u32) -> bool {
        match op {
            Op::Char(x) | Op::CharB(x) => c == x,
            Op::Set(i) | Op::SetB(i) => self.p.sets[i as usize].has(c),
            Op::Any(all) | Op::AnyB(all) => all || !is_line_end(c),
            _ => false,
        }
    }
    /// Takes up to `limit` characters that pass the test. Gives their number, the position after the first `min` and
    /// after all.
    #[inline(always)]
    fn repeated(&self, mut pos: usize, min: u32, limit: u32, test: impl Fn(u32) -> bool) -> (u32, usize, usize) {
        let mut n = 0;
        let mut low = pos;
        while n < limit
            && let Some((c, q)) = self.fwd(pos)
            && test(c)
        {
            pos = q;
            n += 1;
            if n == min {
                low = pos;
            }
        }
        (n, low, pos)
    }
    /// Whether the operation can succeed when the next character is `c`.
    #[inline(always)]
    fn may_follow(&self, pc: u32, c: Option<u32>) -> bool {
        match (self.p.ops[pc as usize], c) {
            (Op::Char(x), c) => c == Some(x),
            (Op::Set(i), Some(c)) => self.p.sets[i as usize].has(c),
            (Op::Set(_) | Op::Any(_), None) => false,
            _ => true,
        }
    }
    fn is_word(&self, pos: Option<(u32, usize)>, fold: bool) -> bool {
        match pos {
            Some((c, _)) => {
                c < 128 && ((c as u8).is_ascii_alphanumeric() || c == b'_' as u32) || fold && (c == 0x17F || c == 0x212A)
            }
            None => false,
        }
    }
    fn set_cap(&mut self, i: u16, v: u32) {
        self.bt.push(Bt::Cap { i, old: self.caps[i as usize] });
        self.caps[i as usize] = v;
    }
    fn set_reg(&mut self, i: u16, v: u32) {
        self.bt.push(Bt::Reg { i, old: self.regs[i as usize] });
        self.regs[i as usize] = v;
    }
    fn back_ref(&self, k: u16, fold: bool, back: bool, pos: usize) -> Option<usize> {
        let set = |g: &&u16| self.caps[**g as usize * 2] != NONE && self.caps[**g as usize * 2 + 1] != NONE;
        let Some(&g) = self.p.backs[k as usize].iter().find(set) else { return Some(pos) };
        let (a, b) = (self.caps[g as usize * 2] as usize, self.caps[g as usize * 2 + 1] as usize);
        let n = b - a;
        let from = if back { pos.checked_sub(n)? } else { pos };
        if from + n > self.s.len() {
            return None;
        }
        let same = |i: usize| {
            let (x, y) = (self.s.at(a + i), self.s.at(from + i));
            x == y || fold && !self.p.unicode && canon(x, false) == canon(y, false)
        };
        if fold && self.p.unicode {
            // Letters outside of the basic plane have to be compared whole.
            let (mut i, mut j) = (a, from);
            while i < b {
                let ((x, ni), (y, nj)) = (self.fwd(i)?, self.fwd(j)?);
                if canon(x, true) != canon(y, true) {
                    return None;
                }
                (i, j) = (ni, nj);
            }
        } else if !(0..n).all(same) {
            return None;
        }
        Some(if back { from } else { pos + n })
    }
    /// Runs the bytecode from `pc`; the result is the position of the end of the match.
    fn run(&mut self, mut pc: usize, mut pos: usize) -> Result<Option<usize>, Stop> {
        let base = self.bt.len();
        let p = self.p;
        loop {
            self.fuel -= 1;
            if self.fuel == 0 {
                self.refuel()?;
            }
            let op = p.ops[pc];
            pc += 1;
            let ok = match op {
                Op::Char(_) | Op::Set(_) | Op::Any(_) => match self.fwd(pos) {
                    Some((c, n)) if self.test(op, c) => {
                        pos = n;
                        true
                    }
                    _ => false,
                },
                Op::CharB(_) | Op::SetB(_) | Op::AnyB(_) => match self.bwd(pos) {
                    Some((c, n)) if self.test(op, c) => {
                        pos = n;
                        true
                    }
                    _ => false,
                },
                Op::Split { .. } if self.memo.as_mut().is_some_and(|m| !m.is_new(pc - 1, pos)) => false,
                Op::Split { a, b } => {
                    // The next character often decides at once, and then there is nothing to come back to.
                    let next = self.fwd(pos).map(|x| x.0);
                    if !self.may_follow(a, next) {
                        pc = b as usize;
                    } else {
                        if self.may_follow(b, next) {
                            self.bt.push(Bt::Branch { pc: b, pos: pos as u32 });
                        }
                        pc = a as usize;
                    }
                    true
                }
                Op::Jump(t) => {
                    pc = t as usize;
                    true
                }
                Op::Save(i) => {
                    self.set_cap(i, pos as u32);
                    true
                }
                Op::Reset { from, to } => {
                    for i in from..to {
                        if self.caps[i as usize] != NONE {
                            self.set_cap(i, NONE);
                        }
                    }
                    true
                }
                Op::LoopInit { r } => {
                    self.set_reg(r, 0);
                    true
                }
                Op::LoopHead { r, k } => {
                    let l = p.loops[k as usize];
                    let n = self.regs[r as usize];
                    let known = n >= l.min && self.memo.as_mut().is_some_and(|m| !m.is_new(pc - 1, pos));
                    if n >= l.min && !known {
                        if n >= l.max {
                            pc = l.exit as usize;
                        } else {
                            let (a, b) = if l.greedy { (pc as u32, l.exit) } else { (l.exit, pc as u32) };
                            self.bt.push(Bt::Branch { pc: b, pos: pos as u32 });
                            pc = a as usize;
                        }
                    }
                    !known
                }
                Op::LoopEnter { r } => {
                    self.set_reg(r + 1, pos as u32);
                    true
                }
                Op::LoopEnd { r, k } => {
                    let l = p.loops[k as usize];
                    let n = self.regs[r as usize];
                    if n >= l.min && self.regs[r as usize + 1] == pos as u32 {
                        // An empty turn brings nothing and can't repeat.
                        false
                    } else {
                        self.set_reg(r, n.saturating_add(1));
                        pc = l.head as usize;
                        true
                    }
                }
                Op::Rep { min, max, greedy } => {
                    let t = p.ops[pc];
                    pc += 1;
                    let limit = if greedy { max } else { min };
                    let n;
                    let low;
                    (n, low, pos) = match t {
                        Op::Set(i) => {
                            let set = &p.sets[i as usize];
                            self.repeated(pos, min, limit, |c| set.has(c))
                        }
                        Op::Any(true) => self.repeated(pos, min, limit, |_| true),
                        _ => self.repeated(pos, min, limit, |c| self.test(t, c)),
                    };
                    self.fuel = self.fuel.saturating_sub(n >> 4).max(1);
                    if n < min {
                        false
                    } else {
                        if greedy && n > min {
                            self.bt.push(Bt::Range { pc: pc as u32, min: low as u32, pos: pos as u32 });
                        } else if !greedy && n < max {
                            self.bt.push(Bt::Lazy { pc: pc as u32, pos: pos as u32, left: max - n });
                        }
                        true
                    }
                }
                Op::Start(multi) => pos == 0 || multi && is_line_end(self.s.at(pos - 1)),
                Op::End(multi) => pos == self.s.len() || multi && is_line_end(self.s.at(pos)),
                Op::Word { neg, fold } => {
                    let a = self.is_word(self.bwd(pos), fold);
                    let b = self.is_word(self.fwd(pos), fold);
                    (a != b) != neg
                }
                Op::Back { k, fold, back } => match self.back_ref(k, fold, back, pos) {
                    Some(n) => {
                        pos = n;
                        true
                    }
                    None => false,
                },
                Op::Look { neg, next } => {
                    let mark = self.bt.len();
                    let found = self.run(pc, pos)?.is_some();
                    pc = next as usize;
                    if found && neg {
                        self.undo(mark);
                    } else if found {
                        // We don't go back inside any more, but groups have to be restorable.
                        let mut keep = mark;
                        for i in mark..self.bt.len() {
                            if matches!(self.bt[i], Bt::Cap { .. } | Bt::Reg { .. }) {
                                self.bt[keep] = self.bt[i];
                                keep += 1;
                            }
                        }
                        self.bt.truncate(keep);
                    }
                    found != neg
                }
                Op::Match => return Ok(Some(pos)),
            };
            if ok {
                continue;
            }
            // Back to the last choice.
            loop {
                if self.bt.len() <= base {
                    return Ok(None);
                }
                let Some(b) = self.bt.pop() else { return Ok(None) };
                match b {
                    Bt::Cap { i, old } => self.caps[i as usize] = old,
                    Bt::Reg { i, old } => self.regs[i as usize] = old,
                    Bt::Branch { pc: a, pos: b } => {
                        (pc, pos) = (a as usize, b as usize);
                        break;
                    }
                    Bt::Range { pc: a, min, pos: b } => {
                        let min = min as usize;
                        let mut q = self.bwd(b as usize).map_or(min, |x| x.1);
                        // When a certain character stands next, we look for its place at once.
                        if let Op::Char(c) = p.ops[a as usize]
                            && c < 0xD800
                        {
                            let from = q;
                            while q > min && self.s.at(q) != c {
                                q -= 1;
                            }
                            self.fuel = self.fuel.saturating_sub((from - q) as u32 >> 4).max(1);
                        }
                        if q > min {
                            self.bt.push(Bt::Range { pc: a, min: min as u32, pos: q as u32 });
                        }
                        (pc, pos) = (a as usize, q);
                        break;
                    }
                    Bt::Lazy { pc: a, pos: b, left } => {
                        if let Some((c, q)) = self.fwd(b as usize)
                            && self.test(p.ops[a as usize - 1], c)
                        {
                            if left > 1 {
                                self.bt.push(Bt::Lazy { pc: a, pos: q as u32, left: left - (left != NONE) as u32 });
                            }
                            (pc, pos) = (a as usize, q);
                            break;
                        }
                    }
                }
            }
        }
    }
    fn undo(&mut self, mark: usize) {
        while self.bt.len() > mark {
            match self.bt.pop() {
                Some(Bt::Cap { i, old }) => self.caps[i as usize] = old,
                Some(Bt::Reg { i, old }) => self.regs[i as usize] = old,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `short` gives up at the first poll.
    fn exec(pat: &str, s: &str, eager: bool, short: bool) -> Result<Option<Caps>, Stop> {
        let p = compile(View::L(pat.as_bytes()), 0).unwrap();
        p.exec(View::L(s.as_bytes()), 0, &mut Room { eager, ..Room::default() }, &mut || short)
    }

    /// Patterns known for stopping servers and browsers.
    #[test]
    fn dear_patterns_get_an_answer() {
        let a = "a".repeat(600);
        for (pat, s) in [
            ("^(a+)+$", a.clone() + "!"),
            ("(a|a)*b", a.clone()),
            ("(a|aa)+$", a.clone() + "!"),
            ("^(a*)*$", a.clone() + "!"),
            ("(?:a?)*?b", a.clone()),
            (r"^(\w+\s?)*$", "word ".repeat(120) + "!"),
            (r"^([a-z0-9]+[-.]?)+@x$", a.clone()),
            ("(.*)*x", a.clone()),
        ] {
            assert_eq!(exec(pat, &s, false, false), Ok(None), "{pat}");
        }
        assert_eq!(exec("(?:(a+)+b|(a+)c)", &(a.clone() + "c"), false, false), Ok(Some(vec![0, 601, NONE, NONE, 0, 600])));
    }

    /// Remembering failures never changes an answer.
    #[test]
    fn the_same_answers_with_and_without_memory() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut roll = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        fn pattern(roll: &mut impl FnMut(u64) -> u64, depth: u32) -> String {
            let mut out = String::new();
            for _ in 0..1 + roll(3) {
                let atom = match roll(if depth == 0 { 4 } else { 12 }) {
                    0..=2 => ["a", "b", "[ab]"][roll(3) as usize].to_owned(),
                    3 => [".", "^", "$", r"\b"][roll(4) as usize].to_owned(),
                    4..=6 => format!("({})", pattern(roll, depth - 1)),
                    7 | 8 => format!("(?:{}|{})", pattern(roll, depth - 1), pattern(roll, depth - 1)),
                    9 => format!("(?:|{})", pattern(roll, depth - 1)),
                    10 => format!("(?:{}{})", ["(?=", "(?!", "(?<=", "(?<!"][roll(4) as usize], pattern(roll, depth - 1) + ")"),
                    _ => format!("({}){}", pattern(roll, depth - 1), if roll(4) == 0 { r"\1" } else { "" }),
                };
                out += &atom;
                if !matches!(&*atom, "^" | "$" | r"\b") && !atom.ends_with(r"\1") {
                    out += ["", "", "*", "+", "?", "*?", "+?", "??", "{2}", "{1,3}", "{2,}"][roll(11) as usize];
                }
            }
            out
        }
        let mut found = 0;
        for _ in 0..60_000 {
            let pat = pattern(&mut roll, 3);
            let s: String = (0..roll(9)).map(|_| ['a', 'b', 'a', ' '][roll(4) as usize]).collect();
            // Some of these are too dear without the memory. There is nothing to compare then.
            let Ok(plain) = exec(&pat, &s, false, true) else { continue };
            found += u32::from(plain.is_some());
            assert_eq!(exec(&pat, &s, true, true), Ok(plain), "/{pat}/ on {s:?}");
        }
        assert!(found > 10_000, "{found}");
    }
}
