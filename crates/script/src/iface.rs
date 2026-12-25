//! Interfejsy WebIDL jako tabele. Konstruktor i prototyp powstają przy pierwszym użyciu, a nie na starcie strony.

use crate::{
    document, element, events, html,
    node, reflect, storage,
    world::{R, world},
};
use rf_dom::Ns;
use rf_js::{Args, NativeFn, ObjId, Value, Vm};
use std::{collections::HashMap, sync::OnceLock};

pub(crate) type Attr = (&'static str, NativeFn, Option<NativeFn>);
pub(crate) type Method = (&'static str, u8, NativeFn);

/// Opis interfejsu. `parent` wskazuje na inny wpis tabeli.
pub(crate) struct Iface {
    pub name: &'static str,
    pub parent: &'static str,
    pub ctor: (u8, NativeFn),
    pub attrs: &'static [&'static [Attr]],
    pub methods: &'static [&'static [Method]],
    /// Atrybuty HTML widoczne jako właściwości, zapisane językiem z `reflect`.
    pub reflect: &'static str,
    /// Pola zdarzenia z wartościami domyślnymi, zob. `events::KINDS`.
    pub fields: &'static str,
    /// Stałe `NAZWA=liczba`, na konstruktorze i prototypie.
    pub consts: &'static str,
    /// Znaczniki, których elementy mają ten interfejs.
    pub tags: &'static str,
    pub setup: Option<fn(&mut Vm, ObjId, ObjId)>,
}

pub(crate) const BASE: Iface = Iface { name: "", parent: "", ctor: (0, illegal), attrs: &[], methods: &[], reflect: "", fields: "", consts: "", tags: "", setup: None };

fn illegal(vm: &mut Vm, _: Args) -> R {
    Err(vm.type_error("Illegal constructor"))
}

/// Obiekty z dostępem przez indeks są iterowalne jak tablice.
fn iterable(vm: &mut Vm, _: ObjId, proto: ObjId) {
    let values = vm.array_values_fn();
    let key = world(vm).keys.iterator;
    vm.add_value(proto, key, values, false);
}

fn list_like(vm: &mut Vm, c: ObjId, proto: ObjId) {
    iterable(vm, c, proto);
    let global = vm.global();
    let array = vm.key("Array");
    let proto_key = world(vm).keys.prototype;
    let source = vm.get(global, array).ok().and_then(Value::as_obj).and_then(|a| vm.get(a, proto_key).ok()).and_then(Value::as_obj);
    for name in ["entries", "keys", "forEach"] {
        let key = vm.key(name);
        if let Some(f) = source.and_then(|s| vm.get(s, key).ok()) {
            vm.add_value(proto, key, f, true);
        }
    }
    let (key, values) = (vm.key("values"), vm.array_values_fn());
    vm.add_value(proto, key, values, true);
}

fn element_setup(vm: &mut Vm, _: ObjId, proto: ObjId) {
    let key = vm.well_known("unscopables");
    let o = vm.object_with_proto(None);
    for name in ["after", "append", "before", "prepend", "remove", "replaceChildren", "replaceWith", "slot"] {
        let k = vm.key(name);
        vm.add_value(o, k, Value::TRUE, true);
    }
    vm.add_value(proto, key, o.into(), false);
}

const NODE_CONSTS: &str = "ELEMENT_NODE=1 ATTRIBUTE_NODE=2 TEXT_NODE=3 CDATA_SECTION_NODE=4 ENTITY_REFERENCE_NODE=5 ENTITY_NODE=6 PROCESSING_INSTRUCTION_NODE=7 \
COMMENT_NODE=8 DOCUMENT_NODE=9 DOCUMENT_TYPE_NODE=10 DOCUMENT_FRAGMENT_NODE=11 NOTATION_NODE=12 DOCUMENT_POSITION_DISCONNECTED=1 DOCUMENT_POSITION_PRECEDING=2 \
DOCUMENT_POSITION_FOLLOWING=4 DOCUMENT_POSITION_CONTAINS=8 DOCUMENT_POSITION_CONTAINED_BY=16 DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC=32";

static CORE: &[Iface] = &[
    Iface { name: "EventTarget", ctor: (0, events::new_target), methods: &[events::TARGET], ..BASE },
    Iface { name: "Node", parent: "EventTarget", attrs: &[node::ATTRS], methods: &[node::METHODS], consts: NODE_CONSTS, ..BASE },
    Iface { name: "Attr", parent: "Node", attrs: &[element::ATTR_ATTRS], ..BASE },
    Iface { name: "CharacterData", parent: "Node", attrs: &[node::DATA_ATTRS, node::SIBLINGS], methods: &[node::DATA_METHODS, node::CHILD], ..BASE },
    Iface { name: "Text", parent: "CharacterData", ctor: (0, node::new_text), attrs: &[node::TEXT_ATTRS], methods: &[node::TEXT_METHODS], ..BASE },
    Iface { name: "CDATASection", parent: "Text", ..BASE },
    Iface { name: "Comment", parent: "CharacterData", ctor: (0, node::new_comment), ..BASE },
    Iface { name: "ProcessingInstruction", parent: "CharacterData", attrs: &[node::PI_ATTRS], ..BASE },
    Iface { name: "DocumentType", parent: "Node", attrs: &[node::DOCTYPE_ATTRS], methods: &[node::CHILD], ..BASE },
    Iface { name: "DocumentFragment", parent: "Node", ctor: (0, node::new_fragment), attrs: &[node::PARENT_ATTRS], methods: &[node::PARENT, node::BY_ID], ..BASE },
    Iface { name: "ShadowRoot", parent: "DocumentFragment", attrs: &[element::SHADOW_ATTRS, element::INNER, document::SCOPE_ATTRS], methods: &[document::SCOPE_METHODS], reflect: "", ..BASE },
    Iface {
        name: "Document",
        parent: "Node",
        ctor: (0, document::new_document),
        attrs: &[document::ATTRS, node::PARENT_ATTRS, document::SCOPE_ATTRS],
        methods: &[document::METHODS, node::PARENT, node::BY_ID, document::SCOPE_METHODS],
        setup: Some(events::document_handlers),
        ..BASE
    },
    Iface { name: "HTMLDocument", parent: "Document", ..BASE },
    Iface { name: "XMLDocument", parent: "Document", ..BASE },
    Iface { name: "DOMImplementation", methods: &[document::IMPLEMENTATION], ..BASE },
    Iface {
        name: "Element",
        parent: "Node",
        attrs: &[element::ATTRS, element::INNER, node::PARENT_ATTRS, node::SIBLINGS, element::BOX],
        methods: &[element::METHODS, node::PARENT, node::CHILD, element::BOX_METHODS],
        reflect: "id className:class slot role=o ariaAtomic ariaAutoComplete ariaBrailleLabel ariaBrailleRoleDescription ariaBusy ariaChecked ariaColCount ariaColIndex ariaColIndexText ariaColSpan ariaCurrent \
ariaDescription ariaDisabled ariaExpanded ariaHasPopup ariaHidden ariaInvalid ariaKeyShortcuts ariaLabel ariaLevel ariaLive ariaModal ariaMultiLine ariaMultiSelectable \
ariaOrientation ariaPlaceholder ariaPosInSet ariaPressed ariaReadOnly ariaRelevant ariaRequired ariaRoleDescription ariaRowCount ariaRowIndex ariaRowIndexText \
ariaRowSpan ariaSelected ariaSetSize ariaSort ariaValueMax ariaValueMin ariaValueNow ariaValueText",
        setup: Some(element_setup),
        ..BASE
    },
    Iface {
        name: "HTMLElement",
        parent: "Element",
        ctor: (0, html::new_element),
        attrs: &[html::ATTRS],
        methods: &[html::METHODS],
        reflect: "title lang dir=e:ltr,rtl,auto accessKey:accesskey nonce autofocus=b inert=b popover=o enterKeyHint=e:enter,done,go,next,previous,search,send inputMode:inputmode=e:none,text,tel,url,email,numeric,decimal,search autocapitalize",
        setup: Some(events::handlers),
        tags: "abbr acronym address article aside b basefont bdi bdo big center cite code dd dfn dt em figcaption figure footer header hgroup i kbd main mark nav nobr noembed noframes noscript \
plaintext rb rp rt rtc ruby s samp search section small strike strong sub summary sup tt u var wbr",
        ..BASE
    },
    Iface { name: "SVGElement", parent: "Element", attrs: &[html::FOREIGN], methods: &[html::FOCUS], setup: Some(events::handlers), ..BASE },
    Iface { name: "SVGGraphicsElement", parent: "SVGElement", methods: &[element::SVG_BOX], ..BASE },
    Iface { name: "SVGSVGElement", parent: "SVGGraphicsElement", ..BASE },
    Iface { name: "MathMLElement", parent: "Element", attrs: &[html::FOREIGN], methods: &[html::FOCUS], setup: Some(events::handlers), ..BASE },
    Iface { name: "NodeList", attrs: &[crate::lists::LENGTH], methods: &[&[("item", 1, crate::lists::item)]], setup: Some(list_like), ..BASE },
    Iface { name: "RadioNodeList", parent: "NodeList", attrs: &[html::RADIO_LIST], ..BASE },
    Iface { name: "HTMLCollection", methods: &[&[("item", 1, crate::lists::item), ("namedItem", 1, crate::lists::named_item)]], attrs: &[crate::lists::LENGTH], setup: Some(iterable), ..BASE },
    Iface { name: "HTMLFormControlsCollection", parent: "HTMLCollection", ..BASE },
    Iface { name: "HTMLOptionsCollection", parent: "HTMLCollection", attrs: &[html::OPTIONS_ATTRS], methods: &[html::OPTIONS_METHODS], ..BASE },
    Iface { name: "NamedNodeMap", attrs: &[element::MAP_ATTRS], methods: &[element::MAP_METHODS], setup: Some(iterable), ..BASE },
    Iface { name: "DOMTokenList", attrs: &[crate::lists::TOKEN_ATTRS], methods: &[crate::lists::TOKENS], setup: Some(list_like), ..BASE },
    Iface { name: "DOMStringMap", ..BASE },
    Iface { name: "CSSStyleDeclaration", attrs: &[crate::style::ATTRS], methods: &[crate::style::METHODS], setup: Some(crate::style::setup), ..BASE },
    Iface { name: "Event", ctor: (1, events::new_event), attrs: &[events::ATTRS], methods: &[events::METHODS], consts: "NONE=0 CAPTURING_PHASE=1 AT_TARGET=2 BUBBLING_PHASE=3", ..BASE },
    Iface { name: "Window", parent: "EventTarget", ..BASE },
    Iface { name: "WorkerGlobalScope", parent: "EventTarget", ..BASE },
    Iface { name: "DedicatedWorkerGlobalScope", parent: "WorkerGlobalScope", ..BASE },
    Iface { name: "Storage", attrs: &[storage::ATTRS], methods: &[storage::METHODS], ..BASE },
];

/// Cała tabela razem ze zdarzeniami i elementami HTML opisanymi krócej.
fn table() -> &'static (Vec<Iface>, HashMap<&'static str, usize>, HashMap<&'static str, usize>) {
    static ALL: OnceLock<(Vec<Iface>, HashMap<&'static str, usize>, HashMap<&'static str, usize>)> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all: Vec<Iface> = CORE.iter().map(|i| Iface { ..*i }).collect();
        all.extend(html::ELEMENTS.iter().map(|i| Iface { ..*i }));
        all.extend(crate::canvas::INTERFACES.iter().map(|i| Iface { ..*i }));
        all.extend(events::KINDS.iter().map(|i| Iface { ..*i }));
        let names = all.iter().enumerate().map(|(i, f)| (f.name, i)).collect();
        let tags = all.iter().enumerate().flat_map(|(i, f)| f.tags.split_ascii_whitespace().map(move |t| (t, i))).collect();
        (all, names, tags)
    })
}

pub(crate) fn entry(i: usize) -> &'static Iface {
    &table().0[i]
}

pub(crate) fn find(name: &str) -> Option<usize> {
    table().1.get(name).copied()
}

pub(crate) fn index(name: &str) -> usize {
    find(name).expect("nieznany interfejs")
}

/// Interfejs elementu o podanej nazwie.
pub(crate) fn for_tag(ns: Ns, tag: &str) -> usize {
    match ns {
        Ns::Html => table().2.get(tag).copied().unwrap_or_else(|| index(if tag.contains('-') { "HTMLElement" } else { "HTMLUnknownElement" })),
        Ns::Svg => index(match tag {
            "svg" => "SVGSVGElement",
            "g" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "text" | "tspan" | "use" | "image" | "a" | "foreignObject" => "SVGGraphicsElement",
            _ => "SVGElement",
        }),
        Ns::MathMl => index("MathMLElement"),
        Ns::Other => index("Element"),
    }
}

/// Konstruktor i prototyp interfejsu.
pub(crate) fn get(vm: &mut Vm, i: usize) -> (ObjId, ObjId) {
    let w = world(vm);
    let all = &table().0;
    if let Some(pair) = w.ifaces.borrow().get(i).copied().flatten() {
        return pair;
    }
    let f = &all[i];
    let parent = (!f.parent.is_empty()).then(|| get(vm, index(f.parent)));
    let pair = vm.interface(f.name, f.ctor.0, f.ctor.1, parent);
    let mut list = w.ifaces.borrow_mut();
    list.resize(all.len(), None);
    list[i] = Some(pair);
    drop(list);
    let (ctor, proto) = pair;
    for &(name, get, set) in f.attrs.iter().copied().flatten() {
        vm.add_accessor(proto, name, get, set);
    }
    for &(name, len, m) in f.methods.iter().copied().flatten() {
        vm.add_method(proto, name, len, m);
    }
    events::define_fields(vm, proto, f.fields);
    reflect::define(vm, proto, f.reflect);
    for (name, v) in f.consts.split_ascii_whitespace().filter_map(|c| c.split_once('=')) {
        let v = Value::int(v.parse().unwrap_or(0));
        vm.define_const(ctor, name, v);
        vm.define_const(proto, name, v);
    }
    if let Some(setup) = f.setup {
        setup(vm, ctor, proto);
    }
    pair
}

pub(crate) fn proto(vm: &mut Vm, name: &str) -> ObjId {
    get(vm, index(name)).1
}

/// Prototyp obiektu tworzonego przez `new`, także dla klasy pochodnej.
pub(crate) fn proto_for(vm: &mut Vm, a: &Args, name: &str) -> R<ObjId> {
    let p = proto(vm, name);
    vm.proto_for(a, p)
}
