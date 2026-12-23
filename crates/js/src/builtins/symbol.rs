//! `Symbol`.

use super::*;
use crate::heap::StrData;

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::SymbolProto, I::ObjectProto);
    let c = vm.ctor(
        "Symbol",
        0,
        |vm, a| {
            if a.is_new() {
                return Err(vm.type_error("Symbol is not a constructor"));
            }
            let d = a.at(vm, 0);
            let desc = if d.is_undefined() { None } else { Some(vm.to_str(d)?) };
            Ok(vm.heap.new_symbol(desc, false, false))
        },
        p,
    );
    vm.methods(
        c,
        &[
            ("for", 1, |vm, a| {
                let s = vm.to_str(a.at(vm, 0))?;
                Ok(vm.symbol_for(s))
            }),
            ("keyFor", 1, |vm, a| {
                let v = a.at(vm, 0);
                let Some(s) = v.as_sym() else {
                    let t = vm.brief(v);
                    return Err(vm.type_error(&format!("{t} is not a symbol")));
                };
                Ok(match &vm.heap.strs[s].data {
                    StrData::Symbol { desc: Some(d), registered: true, .. } => Value::str(*d),
                    _ => Value::UNDEFINED,
                })
            }),
        ],
    );
    for (i, name) in atoms::SYMBOLS.iter().enumerate() {
        let k = PropKey((atoms::NAMES.len() + i) as u32);
        vm.constant_prop(c, &name["Symbol.".len()..], k.sym());
    }
    vm.methods(
        p,
        &[
            ("toString", 0, |vm, a| {
                let s = this_symbol(vm, a.this)?;
                let t = match &vm.heap.strs[s].data {
                    StrData::Symbol { desc: Some(d), .. } => *d,
                    _ => atoms::empty.str(),
                };
                let mut b = crate::string::StrBuf::new();
                b.push_str("Symbol(");
                b.push_view(vm.heap.flat(t));
                b.push(b')' as u16);
                vm.string_buf(b)
            }),
            ("valueOf", 0, |vm, a| Ok(Value::sym(this_symbol(vm, a.this)?))),
        ],
    );
    vm.getter(
        p,
        "description",
        |vm, a| {
            let s = this_symbol(vm, a.this)?;
            Ok(match &vm.heap.strs[s].data {
                StrData::Symbol { desc: Some(d), .. } => Value::str(*d),
                _ => Value::UNDEFINED,
            })
        },
        None,
    );
    vm.tag(p, "Symbol");
    let f = vm.native(atoms::sym_to_primitive, 1, |vm, a| Ok(Value::sym(this_symbol(vm, a.this)?)), 0, false);
    vm.heap.add_prop(p, atoms::sym_to_primitive, f.into(), C);
}

fn this_symbol(vm: &mut Vm, v: Value) -> JsResult<u32> {
    if let Some(s) = v.as_sym() {
        return Ok(s);
    }
    if let Some(Kind::Primitive(p)) = v.as_obj().map(|o| &vm.heap.objs[o.0].kind)
        && let Some(s) = p.as_sym()
    {
        return Ok(s);
    }
    Err(vm.incompatible("Symbol.prototype.valueOf", v))
}
