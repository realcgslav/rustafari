//! Zestaw dla gospodarza, który wystawia skryptom dużo interfejsów: funkcje bez alokacji domknięć,
//! wspólne dane gospodarza i obiekty będące samym numerem.

use crate::builtins::I;
use crate::heap::{ACC, C, E, W, WC, WEC};
use crate::object::{Embedder, Kind, NativeFn, Obj};
use crate::{Args, JsResult, ObjId, PropKey, Value, Vm, atoms};
use std::rc::Rc;

/// Przedrostek nazw skryptów, które są częścią gospodarza. Ich funkcje wyglądają jak wbudowane.
pub const INTERNAL: &str = "rustafari:";

impl Vm {
    /// Dane gospodarza dostępne w funkcjach natywnych bieżącego realmu i jego udział w odśmiecaniu.
    pub fn set_host<T: Embedder + 'static>(&mut self, host: Rc<T>) {
        let r = &mut self.realms[self.realm];
        r.data = Some(host.clone());
        r.host = Some(host);
        let g = r.global;
        self.heap.objs[g.0].flags |= Obj::GLOBAL;
    }
    /// Czy obiekt jest zwykłym `ArrayBuffer`, który można przenieść.
    pub fn is_buffer(&self, o: ObjId) -> bool {
        matches!(&self.heap.objs[o.0].kind, Kind::Buffer(b) if !b.shared && !b.detached && !b.fixed)
    }
    /// Whether the buffer belongs to a memory of WebAssembly, so that nobody else can take its bytes.
    pub fn is_wasm_buffer(&self, o: ObjId) -> bool {
        matches!(&self.heap.objs[o.0].kind, Kind::Buffer(b) if b.fixed)
    }
    pub fn is_wasm_module(&self, o: ObjId) -> bool {
        matches!(self.heap.objs[o.0].kind, Kind::WasmModule(_))
    }
    /// Dane z [`Vm::set_host`]. Zły typ to błąd gospodarza, a nie strony.
    pub fn host<T: 'static>(&self) -> Rc<T> {
        self.realms[self.realm].data.clone().and_then(|d| d.downcast().ok()).expect("brak danych gospodarza")
    }

    /// Obiekt opisany tylko rodzajem (najwyżej 255) i numerem, np. węzeł DOM. Numer ma sens tylko w swoim realmie.
    pub fn new_foreign(&mut self, proto: ObjId, tag: u32, id: u32) -> ObjId {
        self.heap.new_obj(proto, Kind::Foreign(tag | (self.realm as u32) << 8, id))
    }
    #[inline]
    pub fn foreign(&self, v: Value) -> Option<(u32, u32)> {
        match self.heap.objs[v.as_obj()?.0].kind {
            Kind::Foreign(tag, id) if (tag >> 8) as usize == self.realm => Some((tag & 0xFF, id)),
            _ => None,
        }
    }
    /// Przenosi obiekt do bieżącego realmu pod nowym numerem.
    pub fn move_foreign(&mut self, o: ObjId, id: u32) {
        let realm = self.realm;
        match &mut self.heap.objs[o.0].kind {
            Kind::Foreign(tag, old) => (*tag, *old) = (*tag & 0xFF | (realm as u32) << 8, id),
            Kind::Host(h) => h.realm = realm as u16,
            _ => {}
        }
    }
    fn hosted(&mut self, f: ObjId) -> ObjId {
        match &mut self.heap.objs[f.0].kind {
            Kind::Native(n) => n.host = true,
            _ => {}
        }
        f
    }

    /// Klucz symbolu wbudowanego, np. `iterator`.
    pub fn well_known(&self, name: &str) -> PropKey {
        let i = atoms::SYMBOLS.iter().position(|d| d["Symbol.".len()..] == *name).expect("nieznany symbol");
        PropKey((atoms::NAMES.len() + i) as u32)
    }
    pub fn native_fn(&mut self, name: &str, len: u8, f: NativeFn) -> ObjId {
        let key = self.heap.key(name);
        let f = self.native(key, len, f, 0, false);
        self.hosted(f)
    }
    /// Funkcja z wartościami, które odczytuje [`Vm::captured`].
    pub fn native_fn_with(&mut self, name: &str, len: u8, f: NativeFn, data: Vec<Value>) -> ObjId {
        let key = self.heap.key(name);
        let f = self.native_with(f, key, len, data);
        self.hosted(f)
    }
    /// Dodaje właściwość `key` do świeżego obiektu, np. prototypu interfejsu.
    pub fn add_value(&mut self, o: ObjId, key: PropKey, v: Value, enumerable: bool) {
        self.materialize(o);
        self.heap.add_prop(o, key, v, if enumerable { WEC } else { WC });
    }
    pub fn add_method(&mut self, o: ObjId, name: &str, len: u8, f: NativeFn) {
        let key = self.heap.key(name);
        let f = self.native(key, len, f, 0, false);
        self.hosted(f);
        self.add_value(o, key, f.into(), true);
    }
    pub fn add_accessor(&mut self, o: ObjId, name: &str, get: NativeFn, set: Option<NativeFn>) {
        let key = self.heap.key(name);
        let g = self.native(key, 0, get, 1, false);
        let s = set.map_or(Value::UNDEFINED, |s| Value::obj(self.native(key, 1, s, 2, false)));
        self.put_accessor(o, key, g.into(), s);
    }
    /// Jak [`Vm::add_accessor`], ale obie funkcje dostają wartości z `data` przez [`Vm::captured`].
    pub fn add_accessor_with(&mut self, o: ObjId, name: &str, get: NativeFn, set: Option<NativeFn>, data: &[Value]) {
        let key = self.heap.key(name);
        let g = self.native_with(get, key, 0, data.to_vec());
        let s = set.map_or(Value::UNDEFINED, |s| Value::obj(self.native_with(s, key, 1, data.to_vec())));
        for (f, prefix) in [(Value::obj(g), 1), (s, 2)] {
            if let Some(o) = f.as_obj()
                && let Kind::Native(n) = &mut self.heap.objs[o.0].kind
            {
                n.prefix = prefix;
            }
        }
        self.put_accessor(o, key, g.into(), s);
    }
    fn put_accessor(&mut self, o: ObjId, key: PropKey, get: Value, set: Value) {
        for f in [get, set] {
            f.as_obj().map(|f| self.hosted(f));
        }
        let a = self.heap.new_obj(ObjId::NONE, Kind::Accessor(get, set));
        self.materialize(o);
        self.heap.add_prop(o, key, Value::accessor(a), ACC | E | C);
    }
    /// Interfejs: konstruktor i prototyp z nazwą. Nie trafia do obiektu globalnego.
    pub fn interface(&mut self, name: &str, len: u8, f: NativeFn, parent: Option<(ObjId, ObjId)>) -> (ObjId, ObjId) {
        let base = self.intr(I::ObjectProto);
        let proto = self.heap.new_obj(parent.map_or(base, |p| p.1), Kind::Ordinary);
        let ctor = self.ctor_hidden(name, len, f, proto, WC);
        if let Some((c, _)) = parent {
            self.heap.set_proto(ctor, c);
        }
        self.tag(proto, name);
        (ctor, proto)
    }
    /// Sprawia, że metody i akcesory klasy napisanej w JS wyglądają jak z WebIDL: są wyliczalne.
    pub fn make_enumerable(&mut self, o: ObjId) -> JsResult<()> {
        for key in self.own_keys(o)? {
            if key.as_index().is_none() && key != atoms::constructor && key != atoms::prototype && !self.heap.is_symbol_key(key) && key != atoms::name && key != atoms::length {
                self.define(o, key, &crate::props::Desc { flags: E, mask: E, ..Default::default() })?;
            }
        }
        Ok(())
    }
    /// Zapis, który omija settery i prototypy.
    pub fn put_own(&mut self, o: ObjId, key: PropKey, v: Value) {
        self.materialize(o);
        match self.heap.find(self.heap.objs[o.0].shape, key) {
            Some((slot, flags)) if flags & ACC == 0 => self.heap.objs[o.0].slots[slot as usize] = v,
            Some(_) => {}
            None => self.heap.add_prop(o, key, v, W | E | C),
        }
    }
    /// Czy obiekt ma własną właściwość o tym kluczu. Nie uruchamia kodu strony.
    pub fn owns(&self, o: ObjId, key: PropKey) -> bool {
        self.heap.objs[o.0].flags & Obj::LAZY == 0 && self.heap.find(self.heap.objs[o.0].shape, key).is_some()
    }
    pub fn is_symbol(&self, key: PropKey) -> bool {
        self.heap.is_symbol_key(key)
    }
    /// Napis z klucza bez kopiowania treści; indeks zamienia się w liczbę zapisaną tekstem.
    pub fn key_value(&mut self, key: PropKey) -> Value {
        match key.as_index() {
            Some(i) => self.string(i.to_string()),
            None => Value::str(key.str()),
        }
    }
    /// Zwraca `true` dla funkcji, której można użyć z `new`.
    pub fn is_ctor(&self, v: Value) -> bool {
        self.is_constructor(v)
    }
    /// Argument `i`, a gdy go brak, błąd jak w WebIDL.
    pub fn need_args(&mut self, a: &Args, n: usize, what: &str) -> JsResult<()> {
        if a.len() >= n {
            return Ok(());
        }
        let have = a.len();
        Err(self.type_error(&format!("Failed to execute '{what}': {n} argument{} required, but only {have} present.", if n == 1 { "" } else { "s" })))
    }
}
