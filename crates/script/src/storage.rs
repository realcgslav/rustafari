//! `localStorage` and `sessionStorage`, and the records under `IndexedDB`.

use crate::{
    messages,
    iface::{self, Attr, Method},
    shelf::{self, Place},
    world::{R, arg_text, dom_err, world},
};
use rf_js::{Args, HostClass, ObjId, PropKey, Value, Vm};
use std::rc::Rc;

/// As much as one place may take, like in other browsers.
const QUOTA: usize = 5 << 20;
/// The same for `IndexedDB`, which stays in memory while its site is open.
const DB_QUOTA: usize = 64 << 20;

struct Data(Place);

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

fn put(vm: &mut Vm, o: Value, k: String, v: String) -> R<()> {
    let m = map(vm, o)?;
    let mut m = m.borrow_mut();
    let old = m.get(k.as_bytes()).map_or(0, |v| k.len() + v.len());
    if m.used() - old + k.len() + v.len() > QUOTA {
        drop(m);
        return Err(dom_err(vm, "QuotaExceededError", &format!("Failed to execute 'setItem' on 'Storage': Setting the value of '{k}' exceeded the quota.")));
    }
    m.put(k.as_bytes(), Some(v.into_bytes()));
    Ok(())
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
        let v = text(map(vm, this.into())?.borrow().get(k.as_bytes()));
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
        Ok(map(vm, this.into())?.borrow_mut().put(k.as_bytes(), None).map(|_| true))
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let names: Vec<String> = map(vm, this.into())?.borrow().keys().filter_map(|k| text(Some(k))).collect();
        Ok(names.iter().map(|k| vm.key(k)).collect())
    }
}

fn length(vm: &mut Vm, a: Args) -> R {
    Ok(Value::int(map(vm, a.this)?.borrow().len() as i32))
}
fn key(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    vm.need_args(&a, 1, "key' on 'Storage")?;
    let i = a.at(vm, 0);
    let i = vm.to_int32(i)? as u32 as usize;
    let k = text(m.borrow().keys().nth(i).map(Vec::as_slice));
    Ok(crate::world::opt_text(vm, k))
}
fn get_item(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    let k = arg_text(vm, &a, 0, "getItem' on 'Storage")?;
    let v = text(m.borrow().get(k.as_bytes()));
    Ok(crate::world::opt_text(vm, v))
}
fn set_item(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 2, "setItem' on 'Storage")?;
    let (k, v) = (arg_text(vm, &a, 0, "setItem")?, arg_text(vm, &a, 1, "setItem")?);
    put(vm, a.this, k, v)?;
    Ok(Value::UNDEFINED)
}
fn remove_item(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    let k = arg_text(vm, &a, 0, "removeItem' on 'Storage")?;
    m.borrow_mut().put(k.as_bytes(), None);
    Ok(Value::UNDEFINED)
}
fn clear(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    let mut m = m.borrow_mut();
    let all: Vec<Vec<u8>> = m.keys().cloned().collect();
    all.iter().for_each(|k| _ = m.put(k, None));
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
    Ok(vm.new_host_object(Rc::new(Storage), proto, Box::new(Data(m))).into())
}

// --- For `idb.js` ---

/// The records of the page's databases, or an error when it may not keep any.
fn records(vm: &mut Vm) -> R<Place> {
    let place = world(vm).host.borrow().place();
    place.map(|p| shelf::open(p + " db", 0)).ok_or_else(|| dom_err(vm, "SecurityError", "Access is denied for this document."))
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
    let b = records(vm)?.borrow().get(&k).map(<[u8]>::to_vec);
    b.map_or(Ok(Value::UNDEFINED), |b| messages::thaw(vm, &b))
}

/// `$.dbPut(key, value, undo)`: without a value it removes the key. The old state goes to the end of the list `undo`.
fn db_put(vm: &mut Vm, a: Args) -> R {
    let k = key_bytes(vm, &a, 0)?;
    let v = if a.len() > 1 && !a.at(vm, 1).is_undefined() { Some(messages::freeze(vm, a.at(vm, 1))?) } else { None };
    let place = records(vm)?;
    if place.borrow().used() + v.as_ref().map_or(0, Vec::len) > DB_QUOTA {
        return Err(dom_err(vm, "QuotaExceededError", "The database takes too much space."));
    }
    let old = place.borrow_mut().put(&k, v);
    if let Some(undo) = a.at(vm, 2).as_obj() {
        let old = old.map_or(Value::UNDEFINED, |b| vm.uint8_array(b).into());
        let entry = vm.array(vec![a.at(vm, 0), old]);
        let end = vm.key("length");
        let end = vm.get(undo, end)?;
        let end = vm.to_key(end)?;
        vm.set(undo, end, entry.into())?;
    }
    Ok(Value::UNDEFINED)
}

/// `$.dbUndo(key, bytes)` puts back what [`db_put`] had found.
fn db_undo(vm: &mut Vm, a: Args) -> R {
    let k = key_bytes(vm, &a, 0)?;
    let old = a.at(vm, 1).as_obj().and_then(|o| vm.bytes(o)).map(<[u8]>::to_vec);
    records(vm)?.borrow_mut().put(&k, old);
    Ok(Value::UNDEFINED)
}

/// `$.dbKeys(from, to, limit, backwards)`: keys in order, without `to`.
fn db_keys(vm: &mut Vm, a: Args) -> R {
    let (from, to) = (key_bytes(vm, &a, 0)?, key_bytes(vm, &a, 1)?);
    let (limit, back) = (a.at(vm, 2), a.at(vm, 3));
    let (limit, back) = (vm.to_number(limit)? as usize, vm.truthy(back));
    let place = records(vm)?;
    let keys: Vec<Vec<u8>> = {
        let p = place.borrow();
        let all = p.range(&from, &to).map(|e| e.0.clone());
        if back { all.rev().take(limit).collect() } else { all.take(limit).collect() }
    };
    let out = keys.iter().map(|k| key_string(vm, k)).collect();
    Ok(vm.array(out).into())
}

/// `$.dbCount(from, to)`.
fn db_count(vm: &mut Vm, a: Args) -> R {
    let (from, to) = (key_bytes(vm, &a, 0)?, key_bytes(vm, &a, 1)?);
    let n = records(vm)?.borrow().range(&from, &to).count();
    Ok(Value::num(n as f64))
}

/// `$.dbSize()`: the answer of `navigator.storage.estimate()`.
fn db_size(vm: &mut Vm, _: Args) -> R {
    let used = records(vm)?.borrow().used();
    let o = vm.object();
    vm.define_value(o, "quota", Value::num(DB_QUOTA as f64), true);
    vm.define_value(o, "usage", Value::num(used as f64), true);
    Ok(o.into())
}

pub(crate) const PRIMITIVES: &[Method] = &[("dbSize", 0, db_size), ("dbGet", 0, db_get), ("dbPut", 0, db_put), ("dbUndo", 0, db_undo), ("dbKeys", 0, db_keys), ("dbCount", 0, db_count)];
