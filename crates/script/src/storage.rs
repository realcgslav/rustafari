//! `localStorage` and `sessionStorage`, and the records under `IndexedDB`.

use crate::{
    locks,
    messages::{self, lock},
    iface::{self, Attr, Method},
    shelf::{self, Place},
    windows,
    world::{R, arg_text, dom_err, world},
};
use rf_js::{Args, HostClass, ObjId, PropKey, Value, Vm};
use std::rc::Rc;

/// As much as one place may take, like in other browsers.
const QUOTA: usize = 5 << 20;
/// The same for `IndexedDB`, which stays in memory while its site is open.
const DB_QUOTA: usize = 64 << 20;

/// The place and whether it lasts only as long as the tab.
struct Data(Place, bool);

struct Storage;

fn map(vm: &mut Vm, v: Value) -> R<Place> {
    match vm.host_data::<Data>(v) {
        Some(d) => Ok(d.0.clone()),
        None => Err(vm.type_error("Illegal invocation")),
    }
}

fn text(b: Option<&[u8]>) -> Option<String> {
    b.map(|b| String::from_utf8_lossy(b).into_owned())
}

/// Changes one value, or removes it, and tells the other pages.
fn change(vm: &mut Vm, o: Value, k: &str, v: Option<String>) -> R<()> {
    let m = map(vm, o)?;
    let old = {
        let mut m = lock(&m);
        let old = text(m.get(k.as_bytes()));
        m.put(k.as_bytes(), v.clone().map(String::into_bytes));
        old
    };
    if old != v {
        let session = vm.host_data::<Data>(o).is_some_and(|d| d.1);
        windows::stored(vm, session, Some(k), old, v);
    }
    Ok(())
}

fn put(vm: &mut Vm, o: Value, k: String, v: String) -> R<()> {
    let m = map(vm, o)?;
    let m = lock(&m);
    let old = m.get(k.as_bytes()).map_or(0, |v| k.len() + v.len());
    if m.used() - old + k.len() + v.len() > QUOTA {
        drop(m);
        return Err(dom_err(vm, "QuotaExceededError", &format!("Failed to execute 'setItem' on 'Storage': Setting the value of '{k}' exceeded the quota.")));
    }
    drop(m);
    change(vm, o, &k, Some(v))
}

impl HostClass for Storage {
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
        let k = vm.key_text(key);
        let v = text(lock(&*map(vm, this.into())?).get(k.as_bytes()));
        Ok(v.map(|v| vm.string(v)))
    }
    fn set(&self, vm: &mut Vm, this: ObjId, key: PropKey, value: Value) -> R<bool> {
        if vm.is_symbol(key) {
            return Ok(false);
        }
        let (k, v) = (vm.key_text(key), vm.to_text(value)?);
        put(vm, this.into(), k, v).map(|_| true)
    }
    fn delete(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<bool>> {
        if vm.is_symbol(key) {
            return Ok(None);
        }
        let k = vm.key_text(key);
        if lock(&*map(vm, this.into())?).get(k.as_bytes()).is_none() {
            return Ok(None);
        }
        change(vm, this.into(), &k, None).map(|_| Some(true))
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let names: Vec<String> = lock(&*map(vm, this.into())?).keys().filter_map(|k| text(Some(k))).collect();
        Ok(names.iter().map(|k| vm.key(k)).collect())
    }
}

fn length(vm: &mut Vm, a: Args) -> R {
    Ok(Value::int(lock(&*map(vm, a.this)?).len() as i32))
}
fn key(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    vm.need_args(&a, 1, "key' on 'Storage")?;
    let i = a.at(vm, 0);
    let i = vm.to_int32(i)? as u32 as usize;
    let k = text(lock(&m).keys().nth(i).map(Vec::as_slice));
    Ok(crate::world::opt_text(vm, k))
}
fn get_item(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    let k = arg_text(vm, &a, 0, "getItem' on 'Storage")?;
    let v = text(lock(&m).get(k.as_bytes()));
    Ok(crate::world::opt_text(vm, v))
}
fn set_item(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 2, "setItem' on 'Storage")?;
    let (k, v) = (arg_text(vm, &a, 0, "setItem")?, arg_text(vm, &a, 1, "setItem")?);
    put(vm, a.this, k, v)?;
    Ok(Value::UNDEFINED)
}
fn remove_item(vm: &mut Vm, a: Args) -> R {
    map(vm, a.this)?;
    let k = arg_text(vm, &a, 0, "removeItem' on 'Storage")?;
    change(vm, a.this, &k, None)?;
    Ok(Value::UNDEFINED)
}
fn clear(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    let all: Vec<Vec<u8>> = lock(&m).keys().cloned().collect();
    all.iter().for_each(|k| _ = lock(&m).put(k, None));
    if !all.is_empty() {
        let session = vm.host_data::<Data>(a.this).is_some_and(|d| d.1);
        windows::stored(vm, session, None, None, None);
    }
    Ok(Value::UNDEFINED)
}

pub(crate) const ATTRS: &[Attr] = &[("length", length, None)];
pub(crate) const METHODS: &[Method] = &[("key", 1, key), ("getItem", 1, get_item), ("setItem", 2, set_item), ("removeItem", 1, remove_item), ("clear", 0, clear)];

/// The `Storage` object of the page's origin. Pages without a server have nowhere to write.
pub(crate) fn open(vm: &mut Vm, session: bool) -> R {
    let w = world(vm);
    let (origin, tab) = {
        let h = w.host.borrow();
        // A foreign site in a frame has a separate place on every page that shows it.
        (h.place(), if session { h.tab() } else { 0 })
    };
    let Some(origin) = origin else {
        return Err(dom_err(vm, "SecurityError", "Access is denied for this document."));
    };
    let m = shelf::open(origin, tab);
    let proto = iface::proto(vm, "Storage");
    Ok(vm.new_host_object(Rc::new(Storage), proto, Box::new(Data(m, session))).into())
}

// --- For `idb.js` ---

/// The records of the page's databases, or an error when it may not keep any.
fn records(vm: &mut Vm) -> R<Place> {
    let place = world(vm).host.borrow().place();
    place.map(shelf::records).ok_or_else(|| dom_err(vm, "SecurityError", "Access is denied for this document."))
}

/// Keys are strings compared by their units, so on the shelf every unit takes two bytes.
fn key_bytes(vm: &mut Vm, a: &Args, i: usize) -> R<Vec<u8>> {
    let v = a.at(vm, i);
    let s = vm.to_str(v)?;
    Ok(vm.text_units(s).into_iter().flat_map(u16::to_be_bytes).collect())
}

fn key_string(vm: &mut Vm, b: &[u8]) -> Value {
    let units: Vec<u16> = b.as_chunks().0.iter().map(|&c| u16::from_be_bytes(c)).collect();
    vm.string(rf_js::JsStr::wide(&units))
}

/// `$.dbGet(key)`: a new copy of the value, or `undefined`.
fn db_get(vm: &mut Vm, a: Args) -> R {
    let k = key_bytes(vm, &a, 0)?;
    let b = lock(&*records(vm)?).get(&k).map(<[u8]>::to_vec);
    b.map_or(Ok(Value::UNDEFINED), |b| messages::thaw(vm, &b))
}

/// `$.dbPut(key, value, lock)`: without a value it removes the key. The transaction under this lock can take it back.
fn db_put(vm: &mut Vm, a: Args) -> R {
    let k = key_bytes(vm, &a, 0)?;
    let v = if a.len() > 1 && !a.at(vm, 1).is_undefined() { Some(messages::freeze(vm, a.at(vm, 1))?) } else { None };
    let place = records(vm)?;
    if lock(&place).used() + v.as_ref().map_or(0, Vec::len) > DB_QUOTA {
        return Err(dom_err(vm, "QuotaExceededError", "The database takes too much space."));
    }
    let old = lock(&place).put(&k, v);
    let id = a.at(vm, 2);
    let id = vm.to_number(id)? as u32;
    locks::note(vm, id, k, old);
    Ok(Value::UNDEFINED)
}

/// `$.dbKeys(from, to, limit, backwards)`: keys in order, without `to`.
fn db_keys(vm: &mut Vm, a: Args) -> R {
    let (from, to) = (key_bytes(vm, &a, 0)?, key_bytes(vm, &a, 1)?);
    let (limit, back) = (a.at(vm, 2), a.at(vm, 3));
    let (limit, back) = (vm.to_number(limit)? as usize, vm.truthy(back));
    let place = records(vm)?;
    let keys: Vec<Vec<u8>> = {
        let p = lock(&place);
        let all = p.range(&from, &to).map(|e| e.0.clone());
        if back { all.rev().take(limit).collect() } else { all.take(limit).collect() }
    };
    let out = keys.iter().map(|k| key_string(vm, k)).collect();
    Ok(vm.array(out).into())
}

/// `$.dbCount(from, to)`.
fn db_count(vm: &mut Vm, a: Args) -> R {
    let (from, to) = (key_bytes(vm, &a, 0)?, key_bytes(vm, &a, 1)?);
    let n = lock(&*records(vm)?).range(&from, &to).count();
    Ok(Value::num(n as f64))
}

/// `$.dbSize()`: the answer of `navigator.storage.estimate()`.
fn db_size(vm: &mut Vm, _: Args) -> R {
    let used = lock(&*records(vm)?).used();
    let o = vm.object();
    vm.define_value(o, "quota", Value::num(DB_QUOTA as f64), true);
    vm.define_value(o, "usage", Value::num(used as f64), true);
    Ok(o.into())
}

pub(crate) const PRIMITIVES: &[Method] = &[("dbSize", 0, db_size), ("dbGet", 0, db_get), ("dbPut", 0, db_put), ("dbKeys", 0, db_keys), ("dbCount", 0, db_count)];
