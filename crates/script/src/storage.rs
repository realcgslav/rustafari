//! `localStorage` i `sessionStorage`. Na razie żyją w pamięci procesu.

use crate::{
    iface::{self, Attr, Method},
    world::{R, arg_text, dom_err, world},
};
use rf_js::{Args, HostClass, ObjId, PropKey, Value, Vm};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

type Map = Rc<RefCell<BTreeMap<String, String>>>;

/// Tyle znaków może zająć jedno miejsce, jak w innych przeglądarkach.
const QUOTA: usize = 5 << 20;

thread_local! {
    /// Miejsca według pochodzenia i karty. `localStorage` ma kartę 0.
    static PLACES: RefCell<HashMap<(String, u64), Map>> = RefCell::default();
}

/// Zapomina dane sesji zamkniętej karty.
pub fn forget_tab(tab: u64) {
    PLACES.with_borrow_mut(|p| p.retain(|k, _| k.1 != tab || tab == 0));
}

/// Empties the storage of every site, in open pages too.
pub fn forget_sites() {
    PLACES.with_borrow(|p| p.values().for_each(|m| m.borrow_mut().clear()));
}

struct Data(Map);

struct Storage;

fn map(vm: &mut Vm, v: Value) -> R<Map> {
    match vm.host_data::<Data>(v) {
        Some(d) => Ok(d.0.clone()),
        None => Err(vm.type_error("Illegal invocation")),
    }
}

fn put(vm: &mut Vm, o: Value, k: String, v: String) -> R<()> {
    let m = map(vm, o)?;
    let mut m = m.borrow_mut();
    let used: usize = m.iter().filter(|e| *e.0 != k).map(|(k, v)| k.len() + v.len()).sum();
    if used + k.len() + v.len() > QUOTA {
        drop(m);
        return Err(dom_err(vm, "QuotaExceededError", &format!("Failed to execute 'setItem' on 'Storage': Setting the value of '{k}' exceeded the quota.")));
    }
    m.insert(k, v);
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
        let v = map(vm, this.into())?.borrow().get(&k).cloned();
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
        Ok(map(vm, this.into())?.borrow_mut().remove(&k).map(|_| true))
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let names: Vec<String> = map(vm, this.into())?.borrow().keys().cloned().collect();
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
    let k = m.borrow().keys().nth(i).cloned();
    Ok(crate::world::opt_text(vm, k))
}
fn get_item(vm: &mut Vm, a: Args) -> R {
    let m = map(vm, a.this)?;
    let k = arg_text(vm, &a, 0, "getItem' on 'Storage")?;
    let v = m.borrow().get(&k).cloned();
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
    m.borrow_mut().remove(&k);
    Ok(Value::UNDEFINED)
}
fn clear(vm: &mut Vm, a: Args) -> R {
    map(vm, a.this)?.borrow_mut().clear();
    Ok(Value::UNDEFINED)
}

pub(crate) const ATTRS: &[Attr] = &[("length", length, None)];
pub(crate) const METHODS: &[Method] = &[("key", 1, key), ("getItem", 1, get_item), ("setItem", 2, set_item), ("removeItem", 1, remove_item), ("clear", 0, clear)];

/// Obiekt `Storage` dla pochodzenia strony. Strony bez serwera nie mają gdzie zapisywać.
pub(crate) fn open(vm: &mut Vm, session: bool) -> R {
    let w = world(vm);
    let (origin, tab) = {
        let h = w.host.borrow();
        // Obca witryna w ramce ma osobne miejsce na każdej stronie, która ją pokazuje.
        (h.place(), if session { h.tab() } else { 0 })
    };
    let Some(origin) = origin else {
        return Err(dom_err(vm, "SecurityError", "Access is denied for this document."));
    };
    let m = PLACES.with_borrow_mut(|p| p.entry((origin, tab)).or_default().clone());
    let proto = iface::proto(vm, "Storage");
    Ok(vm.new_host_object(Rc::new(Storage), proto, Box::new(Data(m))).into())
}
