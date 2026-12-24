//! Budowa drzewa: tryby wstawiania ze specyfikacji WHATWG.

use crate::{
    foreign,
    tokenizer::{Content, Doctype, Tag, Token, Tokenizer},
};
use rf_dom::{Document, NodeId, Ns, Quirks};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    InHeadNoscript,
    AfterHead,
    InBody,
    Text,
    InTable,
    InTableText,
    InCaption,
    InColumnGroup,
    InTableBody,
    InRow,
    InCell,
    InTemplate,
    AfterBody,
    InFrameset,
    AfterFrameset,
    AfterAfterBody,
    AfterAfterFrameset,
}

/// Zasięg, w którym szukamy otwartego elementu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Default,
    ListItem,
    Button,
    Table,
}

/// Limit głębokości jak w Chrome. Chroni przed kosztem kwadratowym i przepełnieniem stosu w layoucie.
const MAX_DEPTH: usize = 512;
/// Białe znaki w rozumieniu HTML.
const WS: [char; 5] = ['\t', '\n', '\x0C', '\r', ' '];
const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];
const IMPLIED: &[&str] = &["dd", "dt", "li", "optgroup", "option", "p", "rb", "rp", "rt", "rtc"];
const IMPLIED_TABLE: &[&str] = &["caption", "colgroup", "tbody", "td", "tfoot", "th", "thead", "tr"];
const SPECIAL: &[&str] = &[
    "address", "applet", "area", "article", "aside", "base", "basefont", "bgsound", "blockquote", "body", "br", "button",
    "caption", "center", "col", "colgroup", "dd", "details", "dir", "div", "dl", "dt", "embed", "fieldset", "figcaption",
    "figure", "footer", "form", "frame", "frameset", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hgroup", "hr",
    "html", "iframe", "img", "input", "keygen", "li", "link", "listing", "main", "marquee", "menu", "meta", "nav",
    "noembed", "noframes", "noscript", "object", "ol", "p", "param", "plaintext", "pre", "script", "search", "section",
    "select", "source", "style", "summary", "table", "tbody", "td", "template", "textarea", "tfoot", "th", "thead",
    "title", "tr", "track", "ul", "wbr", "xmp",
];
const MATH_TEXT: &[&str] = &["mi", "mo", "mn", "ms", "mtext"];
const SVG_HTML: &[&str] = &["foreignObject", "desc", "title"];

/// What the parser has done to the document since someone last asked.
#[derive(Default)]
pub struct Growth {
    /// Nodes that usually can't be seen: comments, white space and elements such as `<script>`.
    pub hidden: Vec<NodeId>,
    /// Whether there is anything else.
    pub content: bool,
    /// Parents of whatever was added, some of them many times.
    pub places: Vec<NodeId>,
    /// Whether what had already been there was moved or got new attributes.
    pub disturbed: bool,
}

/// Elements that no browser shows unless a sheet insists.
pub const HIDDEN: &[&str] = &["script", "style", "link", "meta", "template", "title", "base"];

pub struct Parser {
    pub doc: Document,
    /// Rodzic wszystkiego, co powstaje: dokument, a dla fragmentu element `<html>`.
    pub root: NodeId,
    tokens: Tokenizer,
    /// Dokument XHTML.
    pub(crate) xml: bool,
    scripting: bool,
    mode: Mode,
    return_mode: Mode,
    template_modes: Vec<Mode>,
    pub(crate) open: Vec<NodeId>,
    /// Aktywne formatowanie. `None` to znacznik granicy, np. komórki tabeli.
    formatting: Vec<Option<NodeId>>,
    head: Option<NodeId>,
    form: Option<NodeId>,
    frameset_ok: bool,
    foster: bool,
    skip_newline: bool,
    table_text: String,
    /// Elementy `<select>` z `<selectedcontent>`, do uzupełnienia na końcu.
    selects: Vec<NodeId>,
    context: Option<NodeId>,
    done: bool,
    pub growth: Growth,
}

fn all_ws(s: &str) -> bool {
    s.chars().all(|c| WS.contains(&c))
}

impl Parser {
    pub fn new(input: &str, scripting: bool) -> Self {
        Parser::inside(Document::new(), NodeId::ROOT, input, scripting)
    }

    /// Parsuje do węzła `root` istniejącego dokumentu, np. założonego przez `DOMParser`.
    pub fn inside(doc: Document, root: NodeId, input: &str, scripting: bool) -> Self {
        Parser {
            doc,
            root,
            tokens: Tokenizer::new(input),
            xml: false,
            scripting,
            mode: Mode::Initial,
            return_mode: Mode::Initial,
            template_modes: Vec::new(),
            open: Vec::new(),
            formatting: Vec::new(),
            head: None,
            form: None,
            frameset_ok: true,
            foster: false,
            skip_newline: false,
            table_text: String::new(),
            selects: Vec::new(),
            context: None,
            done: false,
            growth: Growth::default(),
        }
    }

    /// Parser fragmentu (`innerHTML`). Wynikiem są dzieci węzła `root`, który nie należy do drzewa dokumentu.
    pub fn fragment(doc: Document, input: &str, ns: Ns, context: &str, scripting: bool) -> Self {
        let mut p = Parser::inside(doc, NodeId::ROOT, input, scripting);
        let ctx = p.doc.create_element_ns(ns, context);
        p.context = Some(ctx);
        if ns == Ns::Html {
            let content = match context {
                "title" | "textarea" => Content::Rcdata,
                "style" | "xmp" | "iframe" | "noembed" | "noframes" => Content::Raw,
                "noscript" if scripting => Content::Raw,
                "script" => Content::Script,
                "plaintext" => Content::Plaintext,
                _ => Content::Data,
            };
            p.tokens.set_content(content, "");
        }
        let html = p.doc.create_element("html");
        p.root = html;
        p.open.push(html);
        if p.doc.is_html(ctx, "template") {
            p.template_modes.push(Mode::InTemplate);
        }
        if p.doc.is_html(ctx, "form") {
            p.form = Some(ctx);
        }
        p.reset_mode();
        p
    }

    /// `document.write`: wstawia tekst tuż za bieżącym miejscem parsowania. Wynik to granica dla `run_to`.
    pub fn write(&mut self, s: &str) -> usize {
        let mark = self.tokens.left();
        self.tokens.insert(s);
        mark
    }

    /// Parsuje tylko to, co wstawił `write`, i zatrzymuje się na granicy albo na skrypcie.
    pub fn run_to(&mut self, mark: usize) -> Option<NodeId> {
        while !self.done {
            let cdata = self.reads_cdata();
            let token = self.tokens.next_before(cdata, mark)?;
            if let Some(script) = self.feed_one(token) {
                return Some(script);
            }
        }
        None
    }

    /// Parsuje do końca albo do zamknięcia skryptu. Skrypt należy wykonać i wywołać `run` ponownie.
    pub fn run(&mut self) -> Option<NodeId> {
        while !self.done {
            let cdata = self.reads_cdata();
            let token = self.tokens.next(cdata);
            if let Some(script) = self.feed_one(token) {
                return Some(script);
            }
        }
        None
    }

    fn reads_cdata(&self) -> bool {
        self.xml || self.adjusted_current().is_some_and(|n| self.doc.ns(n) != Some(Ns::Html))
    }

    /// Przetwarza token i zwraca skrypt, który się na nim skończył.
    fn feed_one(&mut self, token: Token) -> Option<NodeId> {
        let script = match (&token, self.open.last()) {
            (Token::End(t), Some(&n)) if t.name == "script" && self.doc.tag(n) == Some("script") => Some(n),
            _ => None,
        };
        // W XML `<div/>` to od razu cały element.
        let end = match &token {
            Token::Start(t) if self.xml && t.self_closing => Some(Token::End(Tag { name: t.name.clone(), ..Tag::default() })),
            _ => None,
        };
        self.feed(token);
        end.map_or(script, |t| self.feed_one(t))
    }

    /// Czy cały dokument jest już w drzewie.
    pub fn is_done(&self) -> bool {
        self.done
    }

    fn feed(&mut self, token: Token) {
        if self.xml {
            return self.feed_xml(token);
        }
        let skip = std::mem::take(&mut self.skip_newline);
        let mut next = match token {
            Token::Text(mut s) => {
                if skip && s.starts_with('\n') {
                    s.remove(0);
                }
                if s.is_empty() {
                    return;
                }
                // Tryby poza treścią inaczej traktują białe znaki na początku, więc je wydzielamy.
                let ws = s.len() - s.trim_start_matches(WS).len();
                if ws > 0 && ws < s.len() && !matches!(self.mode, Mode::InBody | Mode::Text | Mode::InTableText) {
                    let rest = s.split_off(ws);
                    self.feed(Token::Text(s));
                    s = rest;
                }
                Some(Token::Text(s))
            }
            t => Some(t),
        };
        while let Some(token) = next {
            next = if self.is_foreign(&token) { self.in_foreign(token) } else { self.step(self.mode, token) };
        }
    }

    // --- Pomocnicze: stos otwartych elementów ---

    fn current(&self) -> NodeId {
        self.open.last().copied().unwrap_or(self.root)
    }

    fn adjusted_current(&self) -> Option<NodeId> {
        if self.open.len() == 1 && self.context.is_some() { self.context } else { self.open.last().copied() }
    }

    fn html_in(&self, n: NodeId, tags: &[&str]) -> bool {
        self.doc.ns(n) == Some(Ns::Html) && self.doc.tag(n).is_some_and(|t| tags.contains(&t))
    }

    fn current_in(&self, tags: &[&str]) -> bool {
        self.open.last().is_some_and(|&n| self.html_in(n, tags))
    }

    fn has_open(&self, tag: &str) -> bool {
        self.open.iter().any(|&n| self.doc.is_html(n, tag))
    }

    /// Czy parsujemy zawartość `<template>`, także jako kontekst fragmentu.
    fn in_template_contents(&self) -> bool {
        self.has_open("template") || self.context.is_some_and(|c| self.doc.is_html(c, "template"))
    }

    fn pop_until(&mut self, tags: &[&str]) {
        while let Some(n) = self.open.pop() {
            if self.html_in(n, tags) {
                break;
            }
        }
    }

    /// Zdejmuje elementy, aż bieżącym będzie jeden z `tags`, `html` lub `template`.
    fn clear_to(&mut self, tags: &[&str]) {
        while !self.current_in(tags) && !self.current_in(&["html", "template"]) {
            self.open.pop();
        }
    }

    fn scope_boundary(&self, n: NodeId, scope: Scope) -> bool {
        let Some(tag) = self.doc.tag(n) else { return false };
        match self.doc.ns(n) {
            Some(Ns::Html) if scope == Scope::Table => matches!(tag, "html" | "table" | "template"),
            Some(Ns::Html) => {
                matches!(
                    tag,
                    "applet" | "caption" | "html" | "table" | "td" | "th" | "marquee" | "object" | "select" | "template"
                ) || scope == Scope::ListItem && matches!(tag, "ol" | "ul")
                    || scope == Scope::Button && tag == "button"
            }
            _ if scope == Scope::Table => false,
            Some(Ns::MathMl) => MATH_TEXT.contains(&tag) || tag == "annotation-xml",
            _ => SVG_HTML.contains(&tag),
        }
    }

    fn find_in_scope(&self, scope: Scope, found: impl Fn(NodeId) -> bool) -> bool {
        for &n in self.open.iter().rev() {
            if found(n) {
                return true;
            }
            if self.scope_boundary(n, scope) {
                return false;
            }
        }
        false
    }

    fn in_scope(&self, tags: &[&str], scope: Scope) -> bool {
        self.find_in_scope(scope, |n| self.html_in(n, tags))
    }

    fn implied_end_tags(&mut self, except: &str) {
        while self.current_in(IMPLIED) && !self.current_in(&[except]) {
            self.open.pop();
        }
    }

    fn close_p(&mut self) {
        if self.in_scope(&["p"], Scope::Button) {
            self.implied_end_tags("p");
            self.pop_until(&["p"]);
        }
    }

    fn is_special(&self, n: NodeId) -> bool {
        let Some(tag) = self.doc.tag(n) else { return false };
        match self.doc.ns(n) {
            Some(Ns::Html) => SPECIAL.contains(&tag),
            Some(Ns::MathMl) => MATH_TEXT.contains(&tag) || tag == "annotation-xml",
            _ => SVG_HTML.contains(&tag),
        }
    }

    // --- Pomocnicze: wstawianie ---

    /// Miejsce na nowy węzeł. Dzieci szablonu trafiają do jego treści, a treść zabłąkana w tabeli trafia przed nią („foster parenting”).
    fn place(&mut self, target: NodeId) -> (NodeId, Option<NodeId>) {
        let (parent, before) = self.place_in(target);
        (self.doc.inside(parent), before)
    }

    fn place_in(&self, target: NodeId) -> (NodeId, Option<NodeId>) {
        if !self.foster || !self.html_in(target, &["table", "tbody", "tfoot", "thead", "tr"]) {
            return (target, None);
        }
        let last = |tag| self.open.iter().rposition(|&n| self.doc.is_html(n, tag));
        match (last("template"), last("table")) {
            (Some(t), table) if table.is_none_or(|i| t > i) => (self.open[t], None),
            (_, None) => (self.open[0], None),
            (_, Some(i)) => match self.doc.parent(self.open[i]) {
                Some(parent) => (parent, Some(self.open[i])),
                None => (self.open[i - 1], None),
            },
        }
    }

    fn insert_node(&mut self, n: NodeId) {
        let (parent, before) = self.place(self.current());
        self.doc.insert_before(parent, n, before);
        self.grew(parent, n, self.doc.element_name(n).is_none() || HIDDEN.iter().any(|t| self.doc.is_html(n, t)));
    }

    fn grew(&mut self, parent: NodeId, n: NodeId, hidden: bool) {
        self.filled(parent);
        // Everything will be laid out anyway once there is content.
        if hidden && !self.growth.content { self.growth.hidden.push(n) } else { self.growth.content |= !hidden }
    }

    fn filled(&mut self, parent: NodeId) {
        if self.growth.places.last() != Some(&parent) {
            self.growth.places.push(parent);
        }
    }

    /// Wstawia element i otwiera go. Po przekroczeniu limitu nowy element zastępuje bieżący na stosie.
    pub(crate) fn insert_open(&mut self, n: NodeId) {
        if self.open.len() >= MAX_DEPTH {
            self.open.pop();
        }
        self.insert_node(n);
        self.open.push(n);
    }

    pub(crate) fn insert_text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let (parent, before) = self.place(self.current());
        let prev = before.map_or(self.doc.last_child(parent), |b| self.doc.prev(b));
        match prev {
            Some(p) if matches!(self.doc.data(p), rf_dom::NodeData::Text(_)) => {
                self.doc.append_text(p, s);
                self.filled(parent);
                self.growth.content |= !self.growth.hidden.contains(&p) || !all_ws(s);
            }
            _ => {
                let n = self.doc.create_text(s);
                self.doc.insert_before(parent, n, before);
                self.grew(parent, n, all_ws(s));
            }
        }
    }

    pub(crate) fn create(&mut self, ns: Ns, tag: &Tag) -> NodeId {
        let n = self.doc.create_element_ns(ns, &tag.name);
        for (name, value) in &tag.attrs {
            self.doc.set_attr(n, name, value);
        }
        n
    }

    fn insert(&mut self, tag: &Tag) -> NodeId {
        let n = self.create(Ns::Html, tag);
        self.insert_open(n);
        n
    }

    fn insert_named(&mut self, name: &str) -> NodeId {
        self.insert(&Tag { name: name.to_owned(), ..Tag::default() })
    }

    fn insert_void(&mut self, tag: &Tag) {
        self.insert(tag);
        self.open.pop();
    }

    /// Komentarz lub instrukcja przetwarzania. `parent` nadpisuje zwykłe miejsce.
    pub(crate) fn insert_comment(&mut self, token: Token, parent: Option<NodeId>) -> Option<Token> {
        let n = match &token {
            Token::Comment(s) => self.doc.create_comment(s),
            Token::Pi(s) => self.doc.create_pi(s),
            _ => unreachable!(),
        };
        match parent {
            Some(p) => self.doc.append(p, n),
            None => self.insert_node(n),
        }
        None
    }

    fn insert_raw(&mut self, tag: &Tag, content: Content) {
        self.insert(tag);
        self.tokens.set_content(content, &tag.name);
        self.return_mode = self.mode;
        self.mode = Mode::Text;
    }

    fn merge_attrs(&mut self, n: NodeId, tag: &Tag) {
        for (name, value) in &tag.attrs {
            if self.doc.attr(n, name).is_none() {
                self.doc.set_attr(n, name, value);
                self.growth.disturbed = true;
            }
        }
    }

    // --- Pomocnicze: aktywne formatowanie ---

    fn clear_formatting(&mut self) {
        while let Some(Some(_)) = self.formatting.pop() {}
    }

    fn remove_formatting(&mut self, n: NodeId) {
        self.formatting.retain(|&e| e != Some(n));
    }

    fn since_marker(&self) -> usize {
        self.formatting.iter().rposition(Option::is_none).map_or(0, |i| i + 1)
    }

    fn find_formatting(&self, tag: &str) -> Option<usize> {
        (self.since_marker()..self.formatting.len())
            .rev()
            .find(|&i| self.formatting[i].is_some_and(|n| self.doc.is_html(n, tag)))
    }

    fn push_formatting(&mut self, n: NodeId) {
        // Najwyżej trzy identyczne wpisy, inaczej zepsuta strona rosłaby wykładniczo.
        let sorted = |n| {
            let mut a: Vec<_> = self.doc.attrs(n).collect();
            a.sort_by_key(|a| self.doc.names.str(a.0));
            (self.doc.element_name(n), a)
        };
        let key = sorted(n);
        let same: Vec<usize> = (self.since_marker()..self.formatting.len())
            .filter(|&i| self.formatting[i].is_some_and(|e| sorted(e) == key))
            .collect();
        if same.len() >= 3 {
            self.formatting.remove(same[0]);
        }
        self.formatting.push(Some(n));
    }

    fn reconstruct_formatting(&mut self) {
        let is_open = |e: &Option<NodeId>| e.is_none_or(|n| self.open.contains(&n));
        let start = self.formatting.iter().rposition(is_open).map_or(0, |i| i + 1);
        for i in start..self.formatting.len() {
            let n = self.doc.clone_shallow(self.formatting[i].unwrap());
            self.insert_open(n);
            self.formatting[i] = Some(n);
        }
    }

    /// „Adoption agency”: naprawia przeplatane znaczniki, np. `<b><p></b></p>`.
    fn adoption(&mut self, tag: &str) {
        let cur = self.current();
        if self.doc.is_html(cur, tag) && !self.formatting.contains(&Some(cur)) {
            self.open.pop();
            return;
        }
        for _ in 0..8 {
            let Some(entry) = self.find_formatting(tag) else { return self.any_other_end_tag(tag) };
            let fmt = self.formatting[entry].unwrap();
            let Some(pos) = self.open.iter().position(|&n| n == fmt) else {
                self.formatting.remove(entry);
                return;
            };
            if !self.find_in_scope(Scope::Default, |n| n == fmt) {
                return;
            }
            let Some(block_pos) = (pos + 1..self.open.len()).find(|&i| self.is_special(self.open[i])) else {
                self.open.truncate(pos);
                self.formatting.remove(entry);
                return;
            };
            self.growth.disturbed = true;
            let block = self.open[block_pos];
            let ancestor = self.open[pos - 1];
            let mut bookmark = entry;
            let mut last = block;
            let mut i = block_pos;
            for inner in 1.. {
                i -= 1;
                let node = self.open[i];
                if node == fmt {
                    break;
                }
                let mut listed = self.formatting.iter().position(|&e| e == Some(node));
                if let Some(at) = listed.filter(|_| inner > 3) {
                    self.formatting.remove(at);
                    bookmark -= (at < bookmark) as usize;
                    listed = None;
                }
                let Some(at) = listed else {
                    self.open.remove(i);
                    continue;
                };
                let copy = self.doc.clone_shallow(node);
                self.formatting[at] = Some(copy);
                self.open[i] = copy;
                if last == block {
                    bookmark = at + 1;
                }
                self.doc.append(copy, last);
                last = copy;
            }
            let (parent, before) = self.place(ancestor);
            self.doc.insert_before(parent, last, before);
            let copy = self.doc.clone_shallow(fmt);
            while let Some(c) = self.doc.first_child(block) {
                self.doc.append(copy, c);
            }
            self.doc.append(block, copy);
            let entry = self.formatting.iter().position(|&e| e == Some(fmt)).unwrap();
            self.formatting.remove(entry);
            self.formatting.insert(bookmark - (entry < bookmark) as usize, Some(copy));
            self.open.retain(|&n| n != fmt);
            let at = self.open.iter().position(|&n| n == block).unwrap();
            self.open.insert(at + 1, copy);
        }
    }

    fn any_other_end_tag(&mut self, tag: &str) {
        for i in (0..self.open.len()).rev() {
            if self.doc.is_html(self.open[i], tag) {
                self.implied_end_tags(tag);
                self.open.truncate(i);
                return;
            }
            if self.is_special(self.open[i]) {
                return;
            }
        }
    }

    fn reset_mode(&mut self) {
        for i in (0..self.open.len()).rev() {
            let last = i == 0;
            let n = if last { self.context.unwrap_or(self.open[0]) } else { self.open[i] };
            let tag = if self.doc.ns(n) == Some(Ns::Html) { self.doc.tag(n).unwrap() } else { "" };
            self.mode = match tag {
                "td" | "th" if !last => Mode::InCell,
                "tr" => Mode::InRow,
                "tbody" | "thead" | "tfoot" => Mode::InTableBody,
                "caption" => Mode::InCaption,
                "colgroup" => Mode::InColumnGroup,
                "table" => Mode::InTable,
                "template" => *self.template_modes.last().unwrap(),
                "head" if !last => Mode::InHead,
                "body" => Mode::InBody,
                "frameset" => Mode::InFrameset,
                "html" if self.head.is_none() => Mode::BeforeHead,
                "html" => Mode::AfterHead,
                _ if last => Mode::InBody,
                _ => continue,
            };
            return;
        }
    }

    fn close_template(&mut self) {
        if self.has_open("template") {
            self.implied_end_tags("");
            while self.current_in(IMPLIED_TABLE) || self.current_in(IMPLIED) {
                self.open.pop();
            }
            self.pop_template();
        }
    }

    fn pop_template(&mut self) {
        let template = self.open.iter().rev().copied().find(|&n| self.html_in(n, &["template"]));
        self.pop_until(&["template"]);
        self.clear_formatting();
        self.template_modes.pop();
        self.reset_mode();
        template.into_iter().for_each(|t| self.declare_shadow(t));
    }

    /// Zamienia `<template shadowrootmode>` w korzeń cienia rodzica. Nie działa we fragmentach, np. w `innerHTML`.
    fn declare_shadow(&mut self, template: NodeId) {
        const HOSTS: &[&str] = &[
            "article", "aside", "blockquote", "body", "div", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "main", "nav", "p",
            "section", "span",
        ];
        let d = &mut self.doc;
        let declared = d.attr(template, "shadowrootmode").is_some_and(|m| ["open", "closed"].iter().any(|w| m.eq_ignore_ascii_case(w)));
        if !declared || self.context.is_some() {
            return;
        }
        let fits = |&h: &NodeId| d.ns(h) == Some(Ns::Html) && d.shadow(h).is_none() && d.tag(h).is_some_and(|t| HOSTS.contains(&t) || t.contains('-'));
        let Some(host) = d.parent(template).filter(fits) else { return };
        let root = d.attach_shadow(host);
        let contents = d.inside(template);
        while let Some(c) = d.first_child(contents) {
            d.append(root, c);
        }
        d.detach(template);
    }

    // --- Tryby wstawiania. Zwrócony token wymaga ponownego przetworzenia. ---

    fn step(&mut self, mode: Mode, token: Token) -> Option<Token> {
        match mode {
            Mode::Initial => self.initial(token),
            Mode::BeforeHtml => self.before_html(token),
            Mode::BeforeHead => self.before_head(token),
            Mode::InHead => self.in_head(token),
            Mode::InHeadNoscript => self.in_head_noscript(token),
            Mode::AfterHead => self.after_head(token),
            Mode::InBody => self.in_body(token),
            Mode::Text => self.text(token),
            Mode::InTable => self.in_table(token),
            Mode::InTableText => self.in_table_text(token),
            Mode::InCaption => self.in_caption(token),
            Mode::InColumnGroup => self.in_column_group(token),
            Mode::InTableBody => self.in_table_body(token),
            Mode::InRow => self.in_row(token),
            Mode::InCell => self.in_cell(token),
            Mode::InTemplate => self.in_template(token),
            Mode::AfterBody => self.after_body(token),
            Mode::InFrameset => self.in_frameset(token),
            Mode::AfterFrameset => self.after_frameset(token),
            Mode::AfterAfterBody => self.after_after_body(token),
            Mode::AfterAfterFrameset => self.after_after_frameset(token),
        }
    }

    fn switch(&mut self, mode: Mode, token: Token) -> Option<Token> {
        self.mode = mode;
        Some(token)
    }

    fn initial(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(s) if all_ws(&s) => None,
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, Some(self.root)),
            Token::Doctype(d) => {
                self.doc.quirks = quirks(&d);
                let mut s = d.name;
                let (public, system) = (d.public.unwrap_or_default(), d.system.unwrap_or_default());
                if !public.is_empty() || !system.is_empty() {
                    s += &format!(" \"{public}\" \"{system}\"");
                }
                let n = self.doc.create_doctype(&s);
                self.doc.append(self.root, n);
                self.mode = Mode::BeforeHtml;
                None
            }
            t => {
                self.doc.quirks = Quirks::Full;
                self.switch(Mode::BeforeHtml, t)
            }
        }
    }

    fn before_html(&mut self, token: Token) -> Option<Token> {
        let tag = match token {
            Token::Doctype(_) => return None,
            Token::Text(ref s) if all_ws(s) => return None,
            Token::End(ref t) if !matches!(t.name.as_str(), "head" | "body" | "html" | "br") => return None,
            t @ (Token::Comment(_) | Token::Pi(_)) => return self.insert_comment(t, Some(self.root)),
            Token::Start(ref t) if t.name == "html" => Some(t.clone()),
            _ => None,
        };
        let html = self.create(Ns::Html, &tag.clone().unwrap_or(Tag { name: "html".into(), ..Tag::default() }));
        self.doc.append(self.root, html);
        self.growth.content = true;
        self.filled(self.root);
        self.open.push(html);
        self.mode = Mode::BeforeHead;
        if tag.is_some() { None } else { Some(token) }
    }

    fn before_head(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Doctype(_) => None,
            Token::Text(s) if all_ws(&s) => None,
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, None),
            Token::Start(ref t) if t.name == "html" => self.in_body(token),
            Token::Start(ref t) if t.name == "head" => {
                self.head = Some(self.insert(t));
                self.mode = Mode::InHead;
                None
            }
            Token::End(ref t) if !matches!(t.name.as_str(), "head" | "body" | "html" | "br") => None,
            t => {
                self.head = Some(self.insert_named("head"));
                self.switch(Mode::InHead, t)
            }
        }
    }

    fn in_head(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Doctype(_) => return None,
            Token::Text(ref s) if all_ws(s) => {
                self.insert_text(s);
                return None;
            }
            t @ (Token::Comment(_) | Token::Pi(_)) => return self.insert_comment(t, None),
            Token::Start(ref t) => match t.name.as_str() {
                "html" => return self.in_body(token),
                "base" | "basefont" | "bgsound" | "link" | "meta" => {
                    self.insert_void(t);
                    return None;
                }
                "title" => {
                    self.insert_raw(t, Content::Rcdata);
                    return None;
                }
                "noscript" if !self.scripting => {
                    self.insert(t);
                    self.mode = Mode::InHeadNoscript;
                    return None;
                }
                "noscript" | "noframes" | "style" => {
                    self.insert_raw(t, Content::Raw);
                    return None;
                }
                "script" => {
                    self.insert_raw(t, Content::Script);
                    return None;
                }
                "template" => {
                    self.insert(t);
                    self.formatting.push(None);
                    self.frameset_ok = false;
                    self.mode = Mode::InTemplate;
                    self.template_modes.push(Mode::InTemplate);
                    return None;
                }
                "head" => return None,
                _ => {}
            },
            Token::End(ref t) => match t.name.as_str() {
                "head" => {
                    self.open.pop();
                    self.mode = Mode::AfterHead;
                    return None;
                }
                "template" => {
                    self.close_template();
                    return None;
                }
                "body" | "html" | "br" => {}
                _ => return None,
            },
            _ => {}
        }
        self.open.pop();
        self.switch(Mode::AfterHead, token)
    }

    fn in_head_noscript(&mut self, token: Token) -> Option<Token> {
        match &token {
            Token::Doctype(_) => return None,
            Token::Text(s) if all_ws(s) => return self.in_head(token),
            Token::Comment(_) | Token::Pi(_) => return self.in_head(token),
            Token::Start(t) => match t.name.as_str() {
                "html" => return self.in_body(token),
                "basefont" | "bgsound" | "link" | "meta" | "noframes" | "style" => return self.in_head(token),
                "head" | "noscript" => return None,
                _ => {}
            },
            Token::End(t) if t.name == "noscript" => {
                self.open.pop();
                self.mode = Mode::InHead;
                return None;
            }
            Token::End(t) if t.name != "br" => return None,
            _ => {}
        }
        self.open.pop();
        self.switch(Mode::InHead, token)
    }

    fn after_head(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Doctype(_) => return None,
            Token::Text(ref s) if all_ws(s) => {
                self.insert_text(s);
                return None;
            }
            t @ (Token::Comment(_) | Token::Pi(_)) => return self.insert_comment(t, None),
            Token::Start(ref t) => match t.name.as_str() {
                "html" => return self.in_body(token),
                "body" => {
                    self.insert(t);
                    self.frameset_ok = false;
                    self.mode = Mode::InBody;
                    return None;
                }
                "frameset" => {
                    self.insert(t);
                    self.mode = Mode::InFrameset;
                    return None;
                }
                "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style" | "template"
                | "title" => {
                    let head = self.head.expect("w tym trybie <head> już istnieje");
                    self.open.push(head);
                    let again = self.in_head(token);
                    self.open.retain(|&n| n != head);
                    return again;
                }
                "head" => return None,
                _ => {}
            },
            Token::End(ref t) => match t.name.as_str() {
                "template" => return self.in_head(token),
                "body" | "html" | "br" => {}
                _ => return None,
            },
            _ => {}
        }
        self.insert_named("body");
        self.frameset_ok = true;
        self.switch(Mode::InBody, token)
    }

    pub(crate) fn stop(&mut self) -> Option<Token> {
        self.done = true;
        for select in std::mem::take(&mut self.selects) {
            update_selected_content(&mut self.doc, select);
        }
        None
    }

    fn in_body(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(s) => {
                let s = if s.contains('\0') { s.replace('\0', "") } else { s };
                if !s.is_empty() {
                    self.reconstruct_formatting();
                    self.insert_text(&s);
                    self.frameset_ok &= all_ws(&s);
                }
                None
            }
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, None),
            Token::Doctype(_) => None,
            Token::Eof if !self.template_modes.is_empty() => self.in_template(token),
            Token::Eof => self.stop(),
            Token::Start(t) => self.body_start(t),
            Token::End(t) => self.body_end(t),
        }
    }

    fn body_start(&mut self, mut t: Tag) -> Option<Token> {
        match t.name.as_str() {
            "html" => {
                if !self.has_open("template") {
                    self.merge_attrs(self.open[0], &t);
                }
            }
            "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style" | "template" | "title" => {
                return self.in_head(Token::Start(t));
            }
            "body" => {
                if let Some(&body) = self.open.get(1)
                    && self.doc.is_html(body, "body")
                    && !self.has_open("template")
                {
                    self.frameset_ok = false;
                    self.merge_attrs(body, &t);
                }
            }
            "frameset" => {
                if let Some(&body) = self.open.get(1)
                    && self.doc.is_html(body, "body")
                    && self.frameset_ok
                {
                    self.doc.detach(body);
                    self.open.truncate(1);
                    self.insert(&t);
                    self.mode = Mode::InFrameset;
                }
            }
            "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dialog" | "dir" | "div" | "dl"
            | "fieldset" | "figcaption" | "figure" | "footer" | "header" | "hgroup" | "main" | "menu" | "nav" | "ol"
            | "p" | "search" | "section" | "summary" | "ul" => {
                self.close_p();
                self.insert(&t);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.close_p();
                if self.current_in(HEADINGS) {
                    self.open.pop();
                }
                self.insert(&t);
            }
            "pre" | "listing" => {
                self.close_p();
                self.insert(&t);
                self.skip_newline = true;
                self.frameset_ok = false;
            }
            "form" => {
                let in_template = self.in_template_contents();
                if self.form.is_none() || in_template {
                    self.close_p();
                    let n = self.insert(&t);
                    if !in_template {
                        self.form = Some(n);
                    }
                }
            }
            "li" | "dd" | "dt" => {
                self.frameset_ok = false;
                let same: &[&str] = if t.name == "li" { &["li"] } else { &["dd", "dt"] };
                for i in (0..self.open.len()).rev() {
                    let n = self.open[i];
                    if self.html_in(n, same) {
                        let tag = self.doc.tag(n).unwrap().to_owned();
                        self.implied_end_tags(&tag);
                        self.pop_until(&[&tag]);
                        break;
                    }
                    if self.is_special(n) && !self.html_in(n, &["address", "div", "p"]) {
                        break;
                    }
                }
                self.close_p();
                self.insert(&t);
            }
            "plaintext" => {
                self.close_p();
                self.insert(&t);
                self.tokens.set_content(Content::Plaintext, "");
            }
            "button" => {
                if self.in_scope(&["button"], Scope::Default) {
                    self.implied_end_tags("");
                    self.pop_until(&["button"]);
                }
                self.reconstruct_formatting();
                self.insert(&t);
                self.frameset_ok = false;
            }
            "a" => {
                if let Some(n) = self.find_formatting("a").and_then(|i| self.formatting[i]) {
                    self.adoption("a");
                    self.remove_formatting(n);
                    self.open.retain(|&o| o != n);
                }
                self.reconstruct_formatting();
                let n = self.insert(&t);
                self.push_formatting(n);
            }
            "b" | "big" | "code" | "em" | "font" | "i" | "s" | "small" | "strike" | "strong" | "tt" | "u" | "nobr" => {
                self.reconstruct_formatting();
                if t.name == "nobr" && self.in_scope(&["nobr"], Scope::Default) {
                    self.adoption("nobr");
                    self.reconstruct_formatting();
                }
                let n = self.insert(&t);
                self.push_formatting(n);
            }
            "applet" | "marquee" | "object" => {
                self.reconstruct_formatting();
                self.insert(&t);
                self.formatting.push(None);
                self.frameset_ok = false;
            }
            "table" => {
                if self.doc.quirks != Quirks::Full {
                    self.close_p();
                }
                self.insert(&t);
                self.frameset_ok = false;
                self.mode = Mode::InTable;
            }
            "area" | "br" | "embed" | "img" | "keygen" | "wbr" => {
                self.reconstruct_formatting();
                self.insert_void(&t);
                self.frameset_ok = false;
            }
            "input" => {
                if self.context.is_some_and(|c| self.doc.is_html(c, "select")) {
                    return None;
                }
                if self.in_scope(&["select"], Scope::Default) {
                    self.pop_until(&["select"]);
                }
                self.reconstruct_formatting();
                self.insert_void(&t);
                self.frameset_ok &= t.attr("type").is_some_and(|v| v.eq_ignore_ascii_case("hidden"));
            }
            "param" | "source" | "track" => self.insert_void(&t),
            "hr" => {
                self.close_p();
                if self.in_scope(&["select"], Scope::Default) {
                    self.implied_end_tags("");
                }
                self.insert_void(&t);
                self.frameset_ok = false;
            }
            "image" => {
                t.name = "img".into();
                return Some(Token::Start(t));
            }
            "textarea" => {
                self.insert_raw(&t, Content::Rcdata);
                self.skip_newline = true;
                self.frameset_ok = false;
            }
            "xmp" => {
                self.close_p();
                self.reconstruct_formatting();
                self.frameset_ok = false;
                self.insert_raw(&t, Content::Raw);
            }
            "iframe" => {
                self.frameset_ok = false;
                self.insert_raw(&t, Content::Raw);
            }
            "noembed" => self.insert_raw(&t, Content::Raw),
            "noscript" if self.scripting => self.insert_raw(&t, Content::Raw),
            "select" => {
                if self.context.is_some_and(|c| self.doc.is_html(c, "select")) {
                    return None;
                }
                if self.in_scope(&["select"], Scope::Default) {
                    self.pop_until(&["select"]);
                    return None;
                }
                self.reconstruct_formatting();
                self.insert(&t);
                self.frameset_ok = false;
            }
            "option" | "optgroup" => {
                if self.in_scope(&["select"], Scope::Default) {
                    self.implied_end_tags(if t.name == "option" { "optgroup" } else { "" });
                } else if self.current_in(&["option"]) {
                    self.open.pop();
                }
                self.reconstruct_formatting();
                self.insert(&t);
            }
            "rb" | "rtc" | "rp" | "rt" => {
                if self.in_scope(&["ruby"], Scope::Default) {
                    self.implied_end_tags(if matches!(t.name.as_str(), "rp" | "rt") { "rtc" } else { "" });
                }
                self.insert(&t);
            }
            "math" | "svg" => {
                self.reconstruct_formatting();
                let ns = if t.name == "svg" { Ns::Svg } else { Ns::MathMl };
                self.insert_foreign(t, ns);
            }
            "caption" | "col" | "colgroup" | "frame" | "head" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" => {}
            _ => {
                if t.name == "selectedcontent" {
                    self.selects.extend(self.open.iter().rev().find(|&&n| self.doc.is_html(n, "select")));
                }
                self.reconstruct_formatting();
                self.insert(&t);
            }
        }
        None
    }

    fn body_end(&mut self, t: Tag) -> Option<Token> {
        match t.name.as_str() {
            "template" => self.close_template(),
            "body" | "html" => {
                if self.in_scope(&["body"], Scope::Default) {
                    self.mode = Mode::AfterBody;
                    return (t.name == "html").then_some(Token::End(t));
                }
            }
            "address" | "article" | "aside" | "blockquote" | "button" | "center" | "details" | "dialog" | "dir" | "div"
            | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "header" | "hgroup" | "listing" | "main" | "menu"
            | "nav" | "ol" | "pre" | "search" | "section" | "select" | "summary" | "ul" => {
                if self.in_scope(&[&t.name], Scope::Default) {
                    self.implied_end_tags("");
                    self.pop_until(&[&t.name]);
                }
            }
            "form" => {
                if self.in_template_contents() {
                    if self.in_scope(&["form"], Scope::Default) {
                        self.implied_end_tags("");
                        self.pop_until(&["form"]);
                    }
                } else if let Some(form) = self.form.take()
                    && self.find_in_scope(Scope::Default, |n| n == form)
                {
                    self.implied_end_tags("");
                    self.open.retain(|&n| n != form);
                }
            }
            "p" => {
                if !self.in_scope(&["p"], Scope::Button) {
                    self.insert_named("p");
                }
                self.close_p();
            }
            "li" | "dd" | "dt" => {
                let scope = if t.name == "li" { Scope::ListItem } else { Scope::Default };
                if self.in_scope(&[&t.name], scope) {
                    self.implied_end_tags(&t.name);
                    self.pop_until(&[&t.name]);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if self.in_scope(HEADINGS, Scope::Default) {
                    self.implied_end_tags("");
                    self.pop_until(HEADINGS);
                }
            }
            "a" | "b" | "big" | "code" | "em" | "font" | "i" | "nobr" | "s" | "small" | "strike" | "strong" | "tt" | "u" => {
                self.adoption(&t.name);
            }
            "applet" | "marquee" | "object" => {
                if self.in_scope(&[&t.name], Scope::Default) {
                    self.implied_end_tags("");
                    self.pop_until(&[&t.name]);
                    self.clear_formatting();
                }
            }
            "br" => return self.body_start(Tag { name: "br".into(), ..Tag::default() }),
            _ => self.any_other_end_tag(&t.name),
        }
        None
    }

    fn text(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(s) => {
                self.insert_text(&s);
                None
            }
            Token::Eof => {
                self.open.pop();
                self.switch(self.return_mode, token)
            }
            _ => {
                self.open.pop();
                self.mode = self.return_mode;
                None
            }
        }
    }

    /// Reguły treści, ale z przenoszeniem zabłąkanych węzłów przed tabelę.
    fn fostered(&mut self, token: Token) -> Option<Token> {
        self.foster = true;
        let again = self.in_body(token);
        // Jedyny token zwracany do ponowienia to `<image>`, zamieniony na `<img>`.
        let again = match again {
            Some(t @ Token::Start(_)) => self.in_body(t),
            t => t,
        };
        self.foster = false;
        again
    }

    fn in_table(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(_) if self.current_in(&["table", "tbody", "template", "tfoot", "thead", "tr"]) => {
                self.table_text.clear();
                self.return_mode = self.mode;
                self.switch(Mode::InTableText, token)
            }
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, None),
            Token::Doctype(_) => None,
            Token::Eof => self.in_body(token),
            Token::Start(ref t) => {
                match t.name.as_str() {
                    "caption" => {
                        self.clear_to(&["table"]);
                        self.formatting.push(None);
                        self.insert(t);
                        self.mode = Mode::InCaption;
                    }
                    "colgroup" => {
                        self.clear_to(&["table"]);
                        self.insert(t);
                        self.mode = Mode::InColumnGroup;
                    }
                    "col" => {
                        self.clear_to(&["table"]);
                        self.insert_named("colgroup");
                        return self.switch(Mode::InColumnGroup, token);
                    }
                    "tbody" | "tfoot" | "thead" => {
                        self.clear_to(&["table"]);
                        self.insert(t);
                        self.mode = Mode::InTableBody;
                    }
                    "td" | "th" | "tr" => {
                        self.clear_to(&["table"]);
                        self.insert_named("tbody");
                        return self.switch(Mode::InTableBody, token);
                    }
                    "table" => {
                        if self.in_scope(&["table"], Scope::Table) {
                            self.pop_until(&["table"]);
                            self.reset_mode();
                            return Some(token);
                        }
                    }
                    "style" | "script" | "template" => return self.in_head(token),
                    "input" if t.attr("type").is_some_and(|v| v.eq_ignore_ascii_case("hidden")) => self.insert_void(t),
                    "form" => {
                        let in_template = self.in_template_contents();
                        if self.form.is_none() || in_template {
                            let n = self.insert(t);
                            self.open.pop();
                            if !in_template {
                                self.form = Some(n);
                            }
                        }
                    }
                    _ => return self.fostered(token),
                }
                None
            }
            Token::End(ref t) => match t.name.as_str() {
                "table" => {
                    if self.in_scope(&["table"], Scope::Table) {
                        self.pop_until(&["table"]);
                        self.reset_mode();
                    }
                    None
                }
                "body" | "caption" | "col" | "colgroup" | "html" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" => None,
                "template" => self.in_head(token),
                _ => self.fostered(token),
            },
            _ => self.fostered(token),
        }
    }

    fn in_table_text(&mut self, token: Token) -> Option<Token> {
        if let Token::Text(s) = token {
            self.table_text.extend(s.chars().filter(|&c| c != '\0'));
            return None;
        }
        let text = std::mem::take(&mut self.table_text);
        if all_ws(&text) {
            self.insert_text(&text);
        } else {
            self.fostered(Token::Text(text));
        }
        self.switch(self.return_mode, token)
    }

    fn in_caption(&mut self, token: Token) -> Option<Token> {
        let (closes, again) = match &token {
            Token::End(t) if t.name == "caption" => (true, false),
            Token::Start(t) => (is_table_part(&t.name), true),
            Token::End(t) if t.name == "table" => (true, true),
            Token::End(t) if t.name == "body" || t.name == "html" || is_table_part(&t.name) => return None,
            _ => (false, false),
        };
        if !closes {
            return self.in_body(token);
        }
        if !self.in_scope(&["caption"], Scope::Table) {
            return None;
        }
        self.implied_end_tags("");
        self.pop_until(&["caption"]);
        self.clear_formatting();
        self.mode = Mode::InTable;
        again.then_some(token)
    }

    fn in_column_group(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(ref s) if all_ws(s) => {
                self.insert_text(s);
                return None;
            }
            t @ (Token::Comment(_) | Token::Pi(_)) => return self.insert_comment(t, None),
            Token::Doctype(_) => return None,
            Token::Eof => return self.in_body(token),
            Token::Start(ref t) => match t.name.as_str() {
                "html" => return self.in_body(token),
                "col" => {
                    self.insert_void(t);
                    return None;
                }
                "template" => return self.in_head(token),
                _ => {}
            },
            Token::End(ref t) => match t.name.as_str() {
                "colgroup" => {
                    if self.current_in(&["colgroup"]) {
                        self.open.pop();
                        self.mode = Mode::InTable;
                    }
                    return None;
                }
                "col" => return None,
                "template" => return self.in_head(token),
                _ => {}
            },
            _ => {}
        }
        if !self.current_in(&["colgroup"]) {
            return None;
        }
        self.open.pop();
        self.switch(Mode::InTable, token)
    }

    fn in_table_body(&mut self, token: Token) -> Option<Token> {
        const GROUPS: &[&str] = &["tbody", "tfoot", "thead"];
        match &token {
            Token::Start(t) if t.name == "tr" => {
                self.clear_to(GROUPS);
                self.insert(t);
                self.mode = Mode::InRow;
                None
            }
            Token::Start(t) if matches!(t.name.as_str(), "td" | "th") => {
                self.clear_to(GROUPS);
                self.insert_named("tr");
                self.switch(Mode::InRow, token)
            }
            Token::End(t) if GROUPS.contains(&t.name.as_str()) => {
                if self.in_scope(&[&t.name], Scope::Table) {
                    self.clear_to(GROUPS);
                    self.open.pop();
                    self.mode = Mode::InTable;
                }
                None
            }
            Token::Start(Tag { name, .. }) if is_table_part(name) => self.leave_table_body(token),
            Token::End(t) if t.name == "table" => self.leave_table_body(token),
            Token::End(t) if t.name == "body" || t.name == "html" || is_table_part(&t.name) => None,
            _ => self.in_table(token),
        }
    }

    fn leave_table_body(&mut self, token: Token) -> Option<Token> {
        if !self.in_scope(&["tbody", "thead", "tfoot"], Scope::Table) {
            return None;
        }
        self.clear_to(&["tbody", "tfoot", "thead"]);
        self.open.pop();
        self.switch(Mode::InTable, token)
    }

    fn in_row(&mut self, token: Token) -> Option<Token> {
        let again = match &token {
            Token::Start(t) if matches!(t.name.as_str(), "td" | "th") => {
                self.clear_to(&["tr"]);
                self.insert(t);
                self.mode = Mode::InCell;
                self.formatting.push(None);
                return None;
            }
            Token::End(t) if t.name == "tr" => false,
            Token::Start(t) if is_table_part(&t.name) => true,
            Token::End(t) if t.name == "table" => true,
            Token::End(t) if matches!(t.name.as_str(), "tbody" | "tfoot" | "thead") => {
                if !self.in_scope(&[&t.name], Scope::Table) {
                    return None;
                }
                true
            }
            Token::End(t) if t.name == "body" || t.name == "html" || is_table_part(&t.name) => return None,
            _ => return self.in_table(token),
        };
        if !self.in_scope(&["tr"], Scope::Table) {
            return None;
        }
        self.clear_to(&["tr"]);
        self.open.pop();
        self.mode = Mode::InTableBody;
        again.then_some(token)
    }

    fn in_cell(&mut self, token: Token) -> Option<Token> {
        const CELLS: &[&str] = &["td", "th"];
        let again = match &token {
            Token::End(t) if CELLS.contains(&t.name.as_str()) => {
                if self.in_scope(&[&t.name], Scope::Table) {
                    self.implied_end_tags("");
                    self.pop_until(&[&t.name]);
                    self.clear_formatting();
                    self.mode = Mode::InRow;
                }
                return None;
            }
            Token::Start(t) => is_table_part(&t.name) && self.in_scope(CELLS, Scope::Table),
            Token::End(t) if matches!(t.name.as_str(), "table" | "tbody" | "tfoot" | "thead" | "tr") => {
                if !self.in_scope(&[&t.name], Scope::Table) {
                    return None;
                }
                true
            }
            Token::End(t) if t.name == "body" || t.name == "html" || is_table_part(&t.name) => return None,
            _ => false,
        };
        if !again {
            return self.in_body(token);
        }
        self.implied_end_tags("");
        self.pop_until(CELLS);
        self.clear_formatting();
        self.switch(Mode::InRow, token)
    }

    fn in_template(&mut self, token: Token) -> Option<Token> {
        let mode = match &token {
            Token::Text(_) | Token::Comment(_) | Token::Pi(_) | Token::Doctype(_) => return self.in_body(token),
            Token::Start(t) => match t.name.as_str() {
                "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style" | "template"
                | "title" => return self.in_head(token),
                "caption" | "colgroup" | "tbody" | "tfoot" | "thead" => Mode::InTable,
                "col" => Mode::InColumnGroup,
                "tr" => Mode::InTableBody,
                "td" | "th" => Mode::InRow,
                _ => Mode::InBody,
            },
            Token::End(t) if t.name == "template" => return self.in_head(token),
            Token::End(_) => return None,
            Token::Eof => {
                if !self.has_open("template") {
                    return self.stop();
                }
                self.pop_template();
                return Some(token);
            }
        };
        self.template_modes.pop();
        self.template_modes.push(mode);
        self.switch(mode, token)
    }

    fn after_body(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(ref s) if all_ws(s) => self.in_body(token),
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, Some(self.open[0])),
            Token::Doctype(_) => None,
            Token::Start(ref t) if t.name == "html" => self.in_body(token),
            Token::End(ref t) if t.name == "html" => {
                if self.context.is_none() {
                    self.mode = Mode::AfterAfterBody;
                }
                None
            }
            Token::Eof => self.stop(),
            t => self.switch(Mode::InBody, t),
        }
    }

    /// W `<frameset>` z tekstu zostają tylko białe znaki.
    fn insert_ws_only(&mut self, s: &str) -> Option<Token> {
        let ws: String = s.chars().filter(|c| WS.contains(c)).collect();
        self.insert_text(&ws);
        None
    }

    fn in_frameset(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(s) => return self.insert_ws_only(&s),
            t @ (Token::Comment(_) | Token::Pi(_)) => return self.insert_comment(t, None),
            Token::Doctype(_) => {}
            Token::Start(ref t) => match t.name.as_str() {
                "html" => return self.in_body(token),
                "frameset" => {
                    self.insert(t);
                }
                "frame" => self.insert_void(t),
                "noframes" => return self.in_head(token),
                _ => {}
            },
            Token::End(t) => {
                if t.name == "frameset" && self.open.len() > 1 {
                    self.open.pop();
                    if self.context.is_none() && !self.current_in(&["frameset"]) {
                        self.mode = Mode::AfterFrameset;
                    }
                }
            }
            Token::Eof => return self.stop(),
        }
        None
    }

    fn after_frameset(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(s) => self.insert_ws_only(&s),
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, None),
            Token::Start(ref t) if t.name == "html" => self.in_body(token),
            Token::Start(ref t) if t.name == "noframes" => self.in_head(token),
            Token::End(t) if t.name == "html" => {
                self.mode = Mode::AfterAfterFrameset;
                None
            }
            Token::Eof => self.stop(),
            _ => None,
        }
    }

    fn after_after_body(&mut self, token: Token) -> Option<Token> {
        match token {
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, Some(self.root)),
            Token::Doctype(_) => self.in_body(token),
            Token::Text(ref s) if all_ws(s) => self.in_body(token),
            Token::Start(ref t) if t.name == "html" => self.in_body(token),
            Token::Eof => self.stop(),
            t => self.switch(Mode::InBody, t),
        }
    }

    fn after_after_frameset(&mut self, token: Token) -> Option<Token> {
        match token {
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, Some(self.root)),
            Token::Text(s) => self.insert_ws_only(&s),
            Token::Start(ref t) if t.name == "html" => self.in_body(token),
            Token::Start(ref t) if t.name == "noframes" => self.in_head(token),
            Token::Eof => self.stop(),
            _ => None,
        }
    }

    // --- SVG i MathML ---

    fn is_math_text_point(&self, n: NodeId) -> bool {
        self.doc.ns(n) == Some(Ns::MathMl) && self.doc.tag(n).is_some_and(|t| MATH_TEXT.contains(&t))
    }

    fn is_html_point(&self, n: NodeId) -> bool {
        match self.doc.ns(n) {
            Some(Ns::Svg) => self.doc.tag(n).is_some_and(|t| SVG_HTML.contains(&t)),
            Some(Ns::MathMl) => {
                self.doc.tag(n) == Some("annotation-xml")
                    && self.doc.attr(n, "encoding").is_some_and(|e| {
                        e.eq_ignore_ascii_case("text/html") || e.eq_ignore_ascii_case("application/xhtml+xml")
                    })
            }
            _ => false,
        }
    }

    fn is_foreign(&self, token: &Token) -> bool {
        let Some(n) = self.adjusted_current() else { return false };
        if self.doc.ns(n) == Some(Ns::Html) || matches!(token, Token::Eof) {
            return false;
        }
        match token {
            Token::Text(_) => !self.is_math_text_point(n) && !self.is_html_point(n),
            Token::Start(t) => {
                !(self.is_html_point(n)
                    || self.is_math_text_point(n) && !matches!(t.name.as_str(), "mglyph" | "malignmark")
                    || t.name == "svg" && self.doc.ns(n) == Some(Ns::MathMl) && self.doc.tag(n) == Some("annotation-xml"))
            }
            _ => true,
        }
    }

    fn insert_foreign(&mut self, mut t: Tag, ns: Ns) {
        foreign::adjust(&mut t, ns);
        let n = self.create(ns, &t);
        if t.self_closing {
            self.insert_node(n);
        } else {
            self.insert_open(n);
        }
    }

    fn in_foreign(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(s) => {
                self.frameset_ok &= s.chars().all(|c| c == '\0' || WS.contains(&c));
                self.insert_text(&s.replace('\0', "\u{FFFD}"));
                None
            }
            t @ (Token::Comment(_) | Token::Pi(_)) => self.insert_comment(t, None),
            Token::Start(t) if !foreign::breaks_out(&t) => {
                let ns = self.adjusted_current().and_then(|n| self.doc.ns(n)).unwrap();
                self.insert_foreign(t, ns);
                None
            }
            Token::End(t) if !matches!(t.name.as_str(), "br" | "p") => {
                for i in (0..self.open.len()).rev() {
                    let n = self.open[i];
                    if i < self.open.len() - 1 && self.doc.ns(n) == Some(Ns::Html) {
                        return self.step(self.mode, Token::End(t));
                    }
                    if i == 0 {
                        break;
                    }
                    if self.doc.tag(n).is_some_and(|tag| tag.eq_ignore_ascii_case(&t.name)) {
                        self.open.truncate(i);
                        break;
                    }
                }
                None
            }
            Token::Doctype(_) => None,
            token => {
                while let Some(&n) = self.open.last()
                    && self.doc.ns(n) != Some(Ns::Html)
                    && !self.is_math_text_point(n)
                    && !self.is_html_point(n)
                {
                    self.open.pop();
                }
                self.step(self.mode, token)
            }
        }
    }
}

/// Kopiuje treść wybranej opcji do `<selectedcontent>`. Wywołać też po zmianie wyboru.
pub fn update_selected_content(doc: &mut Document, select: NodeId) {
    let Some(target) = doc.descendants(select).find(|&n| doc.is_html(n, "selectedcontent")) else { return };
    let options: Vec<NodeId> = doc.descendants(select).filter(|&n| doc.is_html(n, "option")).collect();
    let has = |n: &NodeId, attr| doc.attr(*n, attr).is_some();
    let chosen = options.iter().rfind(|n| has(n, "selected")).or(options.iter().find(|n| !has(n, "disabled")));
    let content: Vec<NodeId> = chosen.map(|&o| doc.children(o).collect()).unwrap_or_default();
    while let Some(old) = doc.first_child(target) {
        doc.detach(old);
    }
    for n in content {
        let copy = doc.clone_deep(n);
        doc.append(target, copy);
    }
}

fn is_table_part(name: &str) -> bool {
    matches!(name, "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr")
}

fn quirks(d: &Doctype) -> Quirks {
    const FULL: &[&str] = &[
        "+//silmaril//dtd html pro v0r11 19970101//", "-//as//dtd html 3.0 aswedit + extensions//",
        "-//advasoft ltd//dtd html 3.0 aswedit + extensions//", "-//ietf//dtd html", "-//metrius//dtd metrius presentational//",
        "-//microsoft//dtd internet explorer ", "-//netscape comm. corp.//dtd html//",
        "-//netscape comm. corp.//dtd strict html//", "-//o'reilly and associates//dtd html ",
        "-//sq//dtd html 2.0 hotmetal + extensions//", "-//softquad software//dtd hotmetal pro ",
        "-//softquad//dtd hotmetal pro ", "-//spyglass//dtd html 2.0 extended//", "-//sun microsystems corp.//dtd hotjava ",
        "-//w3c//dtd html 3 1995-03-24//", "-//w3c//dtd html 3.2", "-//w3c//dtd html 4.0 frameset//",
        "-//w3c//dtd html 4.0 transitional//", "-//w3c//dtd html experimental ", "-//w3c//dtd w3 html ",
        "-//w3o//dtd w3 html 3.0//", "-//webtechs//dtd mozilla html ",
    ];
    let public = d.public.as_deref().unwrap_or_default().to_ascii_lowercase();
    let system = d.system.as_deref().map(str::to_ascii_lowercase);
    let starts = |list: &[&str]| list.iter().any(|p| public.starts_with(p));
    let html4 = starts(&["-//w3c//dtd html 4.01 frameset//", "-//w3c//dtd html 4.01 transitional//"]);
    if d.force_quirks
        || d.name != "html"
        || matches!(public.as_str(), "-//w3o//dtd w3 html strict 3.0//en//" | "-/w3c/dtd html 4.0 transitional/en" | "html")
        || system.as_deref() == Some("http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd")
        || starts(FULL)
        || html4 && system.is_none()
    {
        Quirks::Full
    } else if html4 || starts(&["-//w3c//dtd xhtml 1.0 frameset//", "-//w3c//dtd xhtml 1.0 transitional//"]) {
        Quirks::Limited
    } else {
        Quirks::No
    }
}
