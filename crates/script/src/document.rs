//! `Document`, `DOMImplementation` i wspólna część dokumentu i cienia.

use crate::{
    chunks, element, events, frames,
    iface::{self, Attr, Method},
    lists::{self, Query},
    media, mutate, node, scripts,
    world::{R, World, arg_node, arg_opt, arg_taken, arg_text, as_node, dom_err, part, this_node, world, wrap, wrap_as, wrap_opt},
};
use rf_dom::{Document, NodeData, NodeId, Ns, Quirks};
use rf_html::Parser;
use rf_js::{Args, Value, Vm};

fn root(d: &Document, doc: NodeId) -> Option<NodeId> {
    d.children(doc).find(|&n| d.element_name(n).is_some())
}

/// Dziecko elementu `<html>` o podanej nazwie.
pub(crate) fn section(d: &Document, doc: NodeId, tag: &str) -> Option<NodeId> {
    let h = root(d, doc).filter(|&h| d.is_html(h, "html"))?;
    d.children(h).find(|&n| d.is_html(n, tag) || tag == "body" && d.is_html(n, "frameset"))
}

fn document_element(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let r = world(vm).doc(|d| root(d, n));
    Ok(wrap_opt(vm, r))
}
fn head(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let r = world(vm).doc(|d| section(d, n, "head"));
    Ok(wrap_opt(vm, r))
}
fn body(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let r = world(vm).doc(|d| section(d, n, "body"));
    Ok(wrap_opt(vm, r))
}
fn set_body(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let new = as_node(vm, a.at(vm, 0)).filter(|&b| w.doc(|d| d.is_html(b, "body") || d.is_html(b, "frameset")));
    let Some(new) = new else { return Err(dom_err(vm, "HierarchyRequestError", "The new body element is of the wrong type.")) };
    match w.doc(|d| (section(d, n, "body"), root(d, n))) {
        (Some(old), _) if old == new => {}
        (Some(old), Some(r)) => mutate::replace(vm, r, new, old)?,
        (None, Some(r)) => mutate::insert(vm, r, new, None)?,
        _ => return Err(dom_err(vm, "HierarchyRequestError", "No document element exists.")),
    }
    Ok(Value::UNDEFINED)
}

fn title_node(d: &Document, doc: NodeId) -> Option<NodeId> {
    match root(d, doc) {
        Some(r) if d.ns(r) == Some(Ns::Svg) => d.children(r).find(|&n| d.ns(n) == Some(Ns::Svg) && d.tag(n) == Some("title")),
        _ => d.descendants(doc).find(|&n| d.is_html(n, "title")),
    }
}
fn title(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = world(vm).doc(|d| {
        let t = title_node(d, n).map(|t| d.children(t).filter_map(|c| matches!(d.data(c), NodeData::Text(_)).then(|| d.text(c).unwrap_or_default())).collect::<String>());
        t.unwrap_or_default().split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    });
    Ok(vm.string(s))
}
fn set_title(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let v = a.at(vm, 0);
    let v = vm.to_text(v)?;
    let w = world(vm);
    let t = match w.doc(|d| (title_node(d, n), section(d, n, "head"))) {
        (Some(t), _) => t,
        (None, Some(h)) => {
            let t = w.edit(|d| d.create_element("title"));
            mutate::own(vm, t, n);
            mutate::insert(vm, h, t, None)?;
            t
        }
        _ => return Ok(Value::UNDEFINED),
    };
    node::replace_text(vm, t, &v)?;
    Ok(Value::UNDEFINED)
}

fn ready_state(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = if n == NodeId::ROOT { world(vm).ready.get() } else { "complete" };
    Ok(vm.string(s))
}
fn url(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = if n == NodeId::ROOT { world(vm).host.borrow().url().to_string() } else { "about:blank".into() };
    Ok(vm.string(s))
}
fn location(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    if n == NodeId::ROOT { chunks::export(vm, "location") } else { Ok(Value::NULL) }
}
fn set_location(vm: &mut Vm, a: Args) -> R {
    let l = location(vm, a)?;
    let k = vm.key("href");
    match l.as_obj() {
        Some(o) => vm.set(o, k, a.at(vm, 0)).map(|_| Value::UNDEFINED),
        None => Ok(Value::UNDEFINED),
    }
}
fn cookie(vm: &mut Vm, _: Args) -> R {
    let s = world(vm).host.borrow().cookies();
    Ok(vm.string(s))
}
fn set_cookie(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let v = vm.to_text(v)?;
    world(vm).host.borrow_mut().set_cookie(&v);
    Ok(Value::UNDEFINED)
}
fn domain(vm: &mut Vm, _: Args) -> R {
    let s = world(vm).host.borrow().url().host.clone();
    Ok(vm.string(s))
}
fn skip(_: &mut Vm, _: Args) -> R {
    Ok(Value::UNDEFINED)
}
fn referrer(vm: &mut Vm, _: Args) -> R {
    let s = world(vm).host.borrow().referrer();
    Ok(vm.string(s))
}
fn charset(vm: &mut Vm, _: Args) -> R {
    Ok(vm.string("UTF-8"))
}
fn content_type(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let xml = world(vm).xml.borrow().contains(&n);
    Ok(vm.string(if xml { "application/xml" } else { "text/html" }))
}
fn compat_mode(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let quirks = n == NodeId::ROOT && world(vm).doc(|d| d.quirks == Quirks::Full);
    Ok(vm.string(if quirks { "BackCompat" } else { "CSS1Compat" }))
}
fn doctype(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let r = world(vm).doc(|d| d.children(n).find(|&c| matches!(d.data(c), NodeData::Doctype(_))));
    Ok(wrap_opt(vm, r))
}
fn implementation(vm: &mut Vm, a: Args) -> R {
    this_node(vm, &a)?;
    part(vm, a.this, "implementation", |vm| {
        let p = iface::proto(vm, "DOMImplementation");
        let o = vm.object_with_proto(Some(p));
        let k = vm.key("document");
        let parts = world(vm).keys.parts;
        let own = vm.object_with_proto(None);
        vm.put_own(own, k, a.this);
        vm.set_hidden(o, parts, own.into());
        Ok(o.into())
    })
}
fn default_view(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    Ok(if n == NodeId::ROOT { vm.global().into() } else { Value::NULL })
}
fn current_script(vm: &mut Vm, _: Args) -> R {
    let n = world(vm).scripts.borrow().current;
    Ok(wrap_opt(vm, n))
}
/// Whether nobody can see the page: its tab is in the background, or its window is covered.
fn is_hidden(vm: &Vm) -> bool {
    world(vm).agent.upgrade().is_some_and(|a| a.hidden.get())
}
fn hidden(vm: &mut Vm, _: Args) -> R {
    Ok(is_hidden(vm).into())
}
fn exec_command(vm: &mut Vm, a: Args) -> R {
    let f = chunks::export(vm, "execCommand")?;
    vm.call(f, Value::UNDEFINED, &[a.at(vm, 0), a.at(vm, 1), a.at(vm, 2)])
}
fn command_supported(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "supports")
}
fn evaluate(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "xpathEvaluate")
}
fn create_expression(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "xpathExpression")
}
fn create_resolver(vm: &mut Vm, a: Args) -> R {
    Ok(a.at(vm, 0))
}
fn command_state(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "state")
}
fn caret_position(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "caretPosition")
}
fn caret_range(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "caretRange")
}
fn visibility(vm: &mut Vm, _: Args) -> R {
    Ok(vm.string(if is_hidden(vm) { "hidden" } else { "visible" }))
}
fn scrolling_element(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let r = world(vm).doc(|d| if d.quirks == Quirks::Full { section(d, n, "body") } else { root(d, n) });
    Ok(wrap_opt(vm, r))
}
fn last_modified(vm: &mut Vm, _: Args) -> R {
    let f = chunks::export(vm, "lastModified")?;
    vm.call(f, Value::UNDEFINED, &[])
}
fn design_mode(vm: &mut Vm, _: Args) -> R {
    Ok(vm.string("off"))
}
fn dir(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = world(vm).doc(|d| root(d, n).and_then(|r| d.attr(r, "dir")).unwrap_or_default().to_ascii_lowercase());
    Ok(vm.string(if matches!(&*s, "ltr" | "rtl" | "auto") { &s } else { "" }))
}
fn set_dir(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let v = arg_text(vm, &a, 0, "dir")?;
    if let Some(r) = world(vm).doc(|d| root(d, n)) {
        mutate::set_attr(vm, r, "dir", Some(&v))?;
    }
    Ok(Value::UNDEFINED)
}
fn fonts(vm: &mut Vm, _: Args) -> R {
    chunks::export(vm, "fonts")
}
fn timeline(vm: &mut Vm, _: Args) -> R {
    chunks::export(vm, "timeline")
}

/// Kolekcje dokumentu, np. `document.forms`.
macro_rules! collections {
    ($($name:ident $key:literal => |$d:ident, $n:ident| $v:expr;)*) => { $(fn $name(vm: &mut Vm, a: Args) -> R {
        let n = this_node(vm, &a)?;
        lists::kept(vm, n, $key, "HTMLCollection", || Query::Where(|$d, _, $n| $v))
    })* };
}
collections! {
    forms "forms" => |d, n| d.is_html(n, "form");
    images "images" => |d, n| d.is_html(n, "img");
    links "links" => |d, n| (d.is_html(n, "a") || d.is_html(n, "area")) && d.attr(n, "href").is_some();
    all_scripts "scripts" => |d, n| d.is_html(n, "script");
    anchors "anchors" => |d, n| d.is_html(n, "a") && d.attr(n, "name").is_some();
    embeds "embeds" => |d, n| d.is_html(n, "embed");
    every "all" => |d, n| d.element_name(n).is_some();
}
/// Libraries compare values with `document.all`, so it has to be there and different from `undefined`.
fn all(vm: &mut Vm, a: Args) -> R {
    let list = every(vm, a)?;
    Ok(list.as_obj().map_or(list, Value::ghost))
}

pub(crate) const ATTRS: &[Attr] = &[
    ("documentElement", document_element, None), ("head", head, None), ("body", body, Some(set_body)), ("title", title, Some(set_title)), ("readyState", ready_state, None), ("URL", url, None),
    ("documentURI", url, None), ("location", location, Some(set_location)), ("cookie", cookie, Some(set_cookie)), ("domain", domain, Some(skip)), ("referrer", referrer, None), ("characterSet", charset, None),
    ("charset", charset, None), ("inputEncoding", charset, None), ("contentType", content_type, None), ("compatMode", compat_mode, None), ("doctype", doctype, None), ("implementation", implementation, None),
    ("defaultView", default_view, None), ("currentScript", current_script, None), ("hidden", hidden, None), ("visibilityState", visibility, None), ("scrollingElement", scrolling_element, None),
    ("lastModified", last_modified, None), ("designMode", design_mode, Some(skip)), ("dir", dir, Some(set_dir)), ("fonts", fonts, None), ("timeline", timeline, None), ("forms", forms, None), ("images", images, None),
    ("links", links, None), ("scripts", all_scripts, None), ("anchors", anchors, None), ("embeds", embeds, None), ("all", all, None), ("plugins", embeds, None), ("fullscreenEnabled", media::full_allowed, None), ("webkitFullscreenEnabled", media::full_allowed, None), ("webkitFullscreenElement", media::full_element, None),
];

// --- Tworzenie węzłów ---

/// Tworzy element HTML. Własny element od razu uruchamia swój konstruktor.
pub(crate) fn create(vm: &mut Vm, name: &str, is: Option<&str>, owner: NodeId) -> R {
    let w = world(vm);
    mutate::full(vm)?;
    let def = {
        let r = w.reactions.borrow();
        r.by_name.get(is.unwrap_or(name)).copied().filter(|&i| r.defs[i].tag == name)
    };
    if let Some(i) = def {
        let (ctor, whole) = {
            let r = w.reactions.borrow();
            (r.defs[i].ctor, r.defs[i].tag == r.defs[i].name)
        };
        if whole {
            match vm.construct(ctor, &[], ctor) {
                Ok(o) if as_node(vm, o.into()).is_some_and(|n| w.doc(|d| d.is_html(n, name))) => return Ok(o.into()),
                Ok(_) => {
                    let e = vm.type_error("The custom element constructor did not produce the element.");
                    events::report(vm, e)?;
                }
                Err(e) => events::report(vm, e)?,
            }
            let n = w.edit(|d| d.create_element(name));
            let p = iface::proto(vm, "HTMLUnknownElement");
            return Ok(wrap_as(vm, n, p));
        }
    }
    let n = w.edit(|d| d.create_element(name));
    mutate::own(vm, n, owner);
    if let Some(is) = is {
        w.edit(|d| d.set_attr(n, "is", is));
        let o = wrap(vm, n);
        mutate::upgrade_tree(vm, n)?;
        return Ok(o);
    }
    Ok(wrap(vm, n))
}

fn is_option(vm: &mut Vm, a: &Args, i: usize) -> R<Option<String>> {
    let v = a.at(vm, i);
    if v.as_str().is_some() {
        return vm.to_text(v).map(Some);
    }
    let Some(o) = v.as_obj() else { return Ok(None) };
    let k = vm.key("is");
    let v = vm.get(o, k)?;
    if v.is_undefined() { Ok(None) } else { vm.to_text(v).map(Some) }
}

fn create_element(vm: &mut Vm, a: Args) -> R {
    let doc = this_node(vm, &a)?;
    let mut name = arg_text(vm, &a, 0, "createElement' on 'Document")?;
    if !element::valid_element_name(&name) {
        return Err(dom_err(vm, "InvalidCharacterError", &format!("Failed to execute 'createElement' on 'Document': The tag name provided ('{name}') is not a valid name.")));
    }
    let is = is_option(vm, &a, 1)?;
    if !world(vm).xml.borrow().contains(&doc) {
        name.make_ascii_lowercase();
    }
    create(vm, &name, is.as_deref(), doc)
}

fn create_element_ns(vm: &mut Vm, a: Args) -> R {
    let doc = this_node(vm, &a)?;
    vm.need_args(&a, 2, "createElementNS' on 'Document")?;
    let ns = arg_opt(vm, &a, 0)?;
    let name = arg_text(vm, &a, 1, "createElementNS")?;
    let (uri, prefix) = element::qualified(vm, ns, &name, true)?;
    let ns = match uri.as_deref() {
        Some("http://www.w3.org/1999/xhtml") => Ns::Html,
        Some("http://www.w3.org/2000/svg") => Ns::Svg,
        Some("http://www.w3.org/1998/Math/MathML") => Ns::MathMl,
        _ => Ns::Other,
    };
    if ns == Ns::Html && prefix.is_none() {
        let is = is_option(vm, &a, 2)?;
        return create(vm, &name, is.as_deref(), doc);
    }
    mutate::full(vm)?;
    let n = world(vm).edit(|d| d.create_element_full(ns, uri.as_deref(), &name, prefix));
    mutate::own(vm, n, doc);
    Ok(wrap(vm, n))
}

fn made(vm: &mut Vm, a: &Args, f: impl FnOnce(&mut Document) -> NodeId) -> R {
    let doc = this_node(vm, a)?;
    mutate::full(vm)?;
    let n = world(vm).edit(f);
    mutate::own(vm, n, doc);
    Ok(wrap(vm, n))
}
fn create_text(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "createTextNode' on 'Document")?;
    made(vm, &a, |d| d.create_text(&s))
}
fn create_comment(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "createComment' on 'Document")?;
    made(vm, &a, |d| d.create_comment(&s))
}
fn create_fragment(vm: &mut Vm, a: Args) -> R {
    made(vm, &a, Document::create_fragment)
}
fn create_cdata(vm: &mut Vm, a: Args) -> R {
    let doc = this_node(vm, &a)?;
    let s = arg_text(vm, &a, 0, "createCDATASection")?;
    let w = world(vm);
    if !w.xml.borrow().contains(&doc) {
        return Err(dom_err(vm, "NotSupportedError", "This operation is not supported for HTML documents."));
    }
    if s.contains("]]>") {
        return Err(dom_err(vm, "InvalidCharacterError", "String cannot contain ']]>' since that is the end delimiter of a CData section."));
    }
    let n = w.edit(|d| d.create_text(&s));
    mutate::own(vm, n, doc);
    w.xml.borrow_mut().insert(n);
    Ok(wrap(vm, n))
}
fn create_pi(vm: &mut Vm, a: Args) -> R {
    let target = arg_text(vm, &a, 0, "createProcessingInstruction")?;
    let data = arg_text(vm, &a, 1, "createProcessingInstruction")?;
    if !element::valid_element_name(&target) || data.contains("?>") {
        return Err(dom_err(vm, "InvalidCharacterError", "The target provided is not a valid name."));
    }
    made(vm, &a, |d| d.create_pi(&format!("{target} {data}")))
}
fn create_attribute(vm: &mut Vm, a: Args) -> R {
    let doc = this_node(vm, &a)?;
    let mut name = arg_text(vm, &a, 0, "createAttribute")?;
    if !element::valid_attr_name(&name) {
        return Err(dom_err(vm, "InvalidCharacterError", "The localName provided is not a valid name."));
    }
    if !world(vm).xml.borrow().contains(&doc) {
        name.make_ascii_lowercase();
    }
    Ok(element::create_attr(vm, &name, None, None))
}
fn create_attribute_ns(vm: &mut Vm, a: Args) -> R {
    let ns = arg_opt(vm, &a, 0)?;
    let name = arg_text(vm, &a, 1, "createAttributeNS")?;
    let (ns, prefix) = element::qualified(vm, ns, &name, false)?;
    Ok(element::create_attr(vm, &name, ns, prefix))
}
fn create_event(vm: &mut Vm, a: Args) -> R {
    let name = arg_text(vm, &a, 0, "createEvent' on 'Document")?;
    match events::create_legacy(vm, &name) {
        Some(e) => Ok(e.into()),
        None => Err(dom_err(vm, "NotSupportedError", &format!("The provided event type ('{name}') is invalid."))),
    }
}

/// Metody, które żyją w plikach JS i dostają dokument jako pierwszy argument.
fn chunk_call(vm: &mut Vm, a: Args, name: &str) -> R {
    let f = chunks::export(vm, name)?;
    let args: Vec<Value> = std::iter::once(a.this).chain(a.rest(vm, 0)).collect();
    vm.call(f, Value::UNDEFINED, &args)
}
fn create_range(vm: &mut Vm, a: Args) -> R {
    chunk_call(vm, a, "createRange")
}
fn create_walker(vm: &mut Vm, a: Args) -> R {
    chunk_call(vm, a, "createTreeWalker")
}
fn create_iterator(vm: &mut Vm, a: Args) -> R {
    chunk_call(vm, a, "createNodeIterator")
}
pub(crate) fn get_selection(vm: &mut Vm, _: Args) -> R {
    chunks::export(vm, "selection")
}

fn import_node(vm: &mut Vm, a: Args) -> R {
    let doc = this_node(vm, &a)?;
    let v = a.at(vm, 0);
    if as_node(vm, v).is_none() && frames::is_node(vm, v) {
        // Kopia powstaje na stronie węzła, a dopiero ona przechodzi tutaj.
        let c = frames::at_node(vm, v, |vm| import_node_here(vm, &a, NodeId::ROOT))?;
        return Ok(frames::take_in(vm, c)?.map_or(Value::NULL, |n| wrap(vm, n)));
    }
    import_node_here(vm, &a, doc)
}
fn import_node_here(vm: &mut Vm, a: &Args, doc: NodeId) -> R {
    let n = arg_node(vm, a, 0, "importNode' on 'Document")?;
    let w = world(vm);
    if w.doc(|d| d.data(n) == NodeData::Document || d.host(n).is_some()) {
        return Err(dom_err(vm, "NotSupportedError", "The node provided is a document or a shadow root, which may not be imported."));
    }
    let deep = a.at(vm, 1);
    let deep = vm.truthy(deep);
    let c = node::copy(vm, n, deep, doc)?;
    Ok(wrap(vm, c))
}
fn adopt_node(vm: &mut Vm, a: Args) -> R {
    let doc = this_node(vm, &a)?;
    let n = arg_taken(vm, &a, 0, "adoptNode' on 'Document")?;
    let w = world(vm);
    if w.doc(|d| d.data(n) == NodeData::Document) {
        return Err(dom_err(vm, "NotSupportedError", "The node provided is of type '#document', which may not be adopted."));
    }
    if w.doc(|d| d.host(n).is_some()) {
        return Err(dom_err(vm, "HierarchyRequestError", "The node provided is a shadow root, which may not be adopted."));
    }
    mutate::remove(vm, n)?;
    w.owners.borrow_mut().remove(&n);
    mutate::own(vm, n, doc);
    Ok(a.at(vm, 0))
}

fn by_name(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let name = arg_text(vm, &a, 0, "getElementsByName")?;
    Ok(lists::live(vm, n, "NodeList", Query::Name(name)))
}
fn has_focus(vm: &mut Vm, _: Args) -> R {
    Ok((!is_hidden(vm)).into())
}

fn write(vm: &mut Vm, a: Args) -> R {
    text_out(vm, a, "")
}
fn writeln(vm: &mut Vm, a: Args) -> R {
    text_out(vm, a, "\n")
}
fn text_out(vm: &mut Vm, a: Args, tail: &str) -> R {
    let n = this_node(vm, &a)?;
    let mut s = String::new();
    for v in a.rest(vm, 0) {
        s += &vm.to_text(v)?;
    }
    s += tail;
    if n == NodeId::ROOT {
        scripts::write(vm, &s)?;
    }
    Ok(Value::UNDEFINED)
}
fn open(vm: &mut Vm, a: Args) -> R {
    if a.len() > 2 {
        let k = vm.key("open");
        let (g, args) = (vm.global(), a.rest(vm, 0));
        let f = vm.get(g, k)?;
        return vm.call(f, g.into(), &args);
    }
    let n = this_node(vm, &a)?;
    if n == NodeId::ROOT {
        scripts::reopen(vm)?;
    }
    Ok(a.this)
}
fn close(vm: &mut Vm, _: Args) -> R {
    scripts::close(vm)?;
    Ok(Value::UNDEFINED)
}

pub(crate) const METHODS: &[Method] = &[
    ("createElement", 1, create_element), ("createElementNS", 2, create_element_ns), ("createTextNode", 1, create_text), ("createComment", 1, create_comment), ("createDocumentFragment", 0, create_fragment),
    ("createCDATASection", 1, create_cdata), ("createProcessingInstruction", 2, create_pi), ("createAttribute", 1, create_attribute), ("createAttributeNS", 2, create_attribute_ns), ("createEvent", 1, create_event),
    ("createRange", 0, create_range), ("createTreeWalker", 1, create_walker), ("createNodeIterator", 1, create_iterator), ("importNode", 1, import_node), ("adoptNode", 1, adopt_node),
    ("getElementsByTagName", 1, element::by_tag), ("getElementsByTagNameNS", 2, element::by_tag_ns), ("getElementsByClassName", 1, element::by_class), ("getElementsByName", 1, by_name), ("hasFocus", 0, has_focus),
    ("write", 0, write), ("writeln", 0, writeln), ("open", 0, open), ("close", 0, close), ("execCommand", 1, exec_command), ("queryCommandSupported", 1, command_supported), ("queryCommandEnabled", 1, command_supported), ("caretPositionFromPoint", 2, caret_position), ("caretRangeFromPoint", 2, caret_range),
    ("evaluate", 2, evaluate), ("createExpression", 1, create_expression), ("createNSResolver", 1, create_resolver), ("queryCommandState", 1, command_state), ("exitFullscreen", 0, media::exit_full), ("webkitExitFullscreen", 0, media::exit_full), ("exitPointerLock", 0, skip), ("getSelection", 0, get_selection),
];

// --- DocumentOrShadowRoot ---

fn active_element(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let focus = w.host.borrow().focus();
    let r = w.doc(|d| {
        // Element wewnątrz komponentu widać z zewnątrz jako jego gospodarza.
        let mut f = focus?;
        loop {
            let r = d.root(f);
            if r == n {
                return Some(f);
            }
            f = d.host(r)?;
        }
    });
    let r = r.or_else(|| if n == NodeId::ROOT { w.doc(|d| section(d, n, "body").or_else(|| root(d, n))) } else { None });
    Ok(wrap_opt(vm, r))
}

/// The elements of this tree under the point: parts of a drawing from the top, and then the element with a box.
fn point(vm: &mut Vm, a: &Args) -> R<Vec<NodeId>> {
    let n = this_node(vm, a)?;
    vm.need_args(a, 2, "elementFromPoint' on 'Document")?;
    let (x, y) = (a.at(vm, 0), a.at(vm, 1));
    let (x, y) = (vm.to_number(x)? as f32, vm.to_number(y)? as f32);
    let w = world(vm);
    let v = w.host.borrow().viewport();
    if !(0.0..=v.0).contains(&x) || !(0.0..=v.1).contains(&y) {
        return Ok(vec![]);
    }
    let hits = w.host.borrow_mut().nodes_at((x, y));
    let here = |d: &Document, mut f: NodeId| {
        while d.root(f) != n {
            f = d.host(d.root(f))?;
        }
        Some(f)
    };
    Ok(w.doc(|d| {
        let mut all: Vec<NodeId> = hits.into_iter().filter_map(|f| here(d, f)).collect();
        all.dedup();
        all
    }))
}
fn from_point(vm: &mut Vm, a: Args) -> R {
    let n = point(vm, &a)?.first().copied();
    Ok(wrap_opt(vm, n))
}
fn all_from_point(vm: &mut Vm, a: Args) -> R {
    let mut list = point(vm, &a)?;
    let last = list.pop();
    list.extend(world(vm).doc(|d| std::iter::successors(last, |&n| d.parent(n)).filter(|&n| d.element_name(n).is_some()).collect::<Vec<_>>()));
    Ok(lists::array(vm, list))
}
fn sheets(vm: &mut Vm, a: Args) -> R {
    chunk_call(vm, a, "styleSheets")
}
fn adopted(vm: &mut Vm, a: Args) -> R {
    chunk_call(vm, a, "adoptedSheets")
}
fn set_adopted(vm: &mut Vm, a: Args) -> R {
    chunk_call(vm, a, "setAdoptedSheets")
}
fn none(_: &mut Vm, _: Args) -> R {
    Ok(Value::NULL)
}

pub(crate) const SCOPE_ATTRS: &[Attr] =
    &[("activeElement", active_element, None), ("styleSheets", sheets, None), ("adoptedStyleSheets", adopted, Some(set_adopted)), ("fullscreenElement", media::full_element, None), ("pointerLockElement", none, None)];
pub(crate) const SCOPE_METHODS: &[Method] = &[("elementFromPoint", 2, from_point), ("elementsFromPoint", 2, all_from_point), ("getAnimations", 0, crate::motion::get_all)];

// --- Osobne dokumenty ---

/// Pusty dokument poza stroną. Dokument XML dostaje własny interfejs.
fn blank(vm: &mut Vm, xml: bool) -> NodeId {
    let w = world(vm);
    let n = w.edit(Document::create_document);
    if xml {
        w.xml.borrow_mut().insert(n);
    }
    n
}

pub(crate) fn new_document(vm: &mut Vm, a: Args) -> R {
    if !a.is_new() {
        return Err(vm.type_error("Failed to construct 'Document': Please use the 'new' operator."));
    }
    let n = blank(vm, true);
    let p = iface::proto_for(vm, &a, "Document")?;
    Ok(wrap_as(vm, n, p))
}

/// Dokument HTML z podanego źródła. Skrypty w nim nie działają.
pub(crate) fn parse(vm: &mut Vm, src: &str) -> R<NodeId> {
    mutate::full(vm)?;
    let n = blank(vm, false);
    let mut found = Vec::new();
    let w = world(vm);
    w.edit(|slot| {
        let quirks = slot.quirks;
        let mut p = Parser::inside(std::mem::take(slot), n, src, false);
        while let Some(s) = p.run() {
            found.push(s);
        }
        *slot = std::mem::take(&mut p.doc);
        slot.quirks = quirks;
    });
    w.scripts.borrow_mut().started.extend(found);
    Ok(n)
}

fn create_html_document(vm: &mut Vm, a: Args) -> R {
    let title = a.at(vm, 0);
    let title = if title.is_undefined() { None } else { Some(vm.to_text(title)?) };
    let n = blank(vm, false);
    world(vm).edit(|d| {
        let t = d.create_doctype("html");
        d.append(n, t);
        let [html, head, body] = ["html", "head", "body"].map(|t| d.create_element(t));
        d.append(n, html);
        d.append(html, head);
        d.append(html, body);
        if let Some(s) = title {
            let t = d.create_element("title");
            let s = d.create_text(&s);
            d.append(t, s);
            d.append(head, t);
        }
    });
    Ok(wrap(vm, n))
}

fn create_document(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 2, "createDocument' on 'DOMImplementation")?;
    let ns = arg_opt(vm, &a, 0)?;
    let v = a.at(vm, 1);
    let name = if v.is_null() { String::new() } else { vm.to_text(v)? };
    let doctype = as_node(vm, a.at(vm, 2));
    let n = blank(vm, true);
    let out = wrap(vm, n);
    if let Some(t) = doctype {
        mutate::insert(vm, n, t, None)?;
    }
    if !name.is_empty() {
        let k = vm.key("createElementNS");
        let f = vm.get_v(out, k)?;
        let args = [crate::world::opt_text(vm, ns), vm.string(name)];
        let e = vm.call(f, out, &args)?;
        mutate::insert(vm, n, as_node(vm, e).unwrap(), None)?;
    }
    Ok(out)
}

fn create_doctype(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 3, "createDocumentType' on 'DOMImplementation")?;
    let [name, public, system] = [0, 1, 2].map(|i| arg_text(vm, &a, i, "createDocumentType"));
    let (name, public, system) = (name?, public?, system?);
    if name.contains(['\0', '\t', '\n', '\x0C', '\r', ' ', '>']) {
        return Err(dom_err(vm, "InvalidCharacterError", &format!("The qualified name provided ('{name}') is not valid.")));
    }
    let owner = {
        let parts = world(vm).keys.parts;
        let k = vm.key("document");
        let p = vm.hidden(a.this.as_obj().unwrap(), parts);
        let v = vm.get_v(p, k)?;
        as_node(vm, v).unwrap_or(NodeId::ROOT)
    };
    let text = if public.is_empty() && system.is_empty() { name } else { format!("{name} \"{public}\" \"{system}\"") };
    let n = world(vm).edit(|d| d.create_doctype(&text));
    mutate::own(vm, n, owner);
    Ok(wrap(vm, n))
}
fn has_feature(_: &mut Vm, _: Args) -> R {
    Ok(true.into())
}
pub(crate) const IMPLEMENTATION: &[Method] =
    &[("createHTMLDocument", 0, create_html_document), ("createDocument", 2, create_document), ("createDocumentType", 3, create_doctype), ("hasFeature", 0, has_feature)];

/// `$.parseHTML(źródło)` dla `DOMParser`.
pub(crate) fn parse_html(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "parseFromString")?;
    let n = parse(vm, &s)?;
    Ok(wrap(vm, n))
}

/// Element dostępny jako właściwość okna przez `id` albo `name`.
pub(crate) fn window_named(w: &World, name: &str) -> Option<NodeId> {
    w.edit(|d| d.by_id(name)).or_else(|| named(w, name))
}

/// Element dostępny jako właściwość dokumentu przez `name`.
pub(crate) fn named(w: &World, name: &str) -> Option<NodeId> {
    w.edit(|d| d.by_name(name, |d, n| matches!(d.tag(n), Some("embed" | "form" | "iframe" | "img" | "object"))))
}
