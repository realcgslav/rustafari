//! What `mse.js` needs from [`rf_media::mse::Feed`].

use crate::{
    iface::Method,
    media,
    world::{R, world},
};
use rf_js::{Args, Value, Vm};
use rf_media::mse::{Feed, Form, Trouble};
use std::sync::Arc;

/// The source an object from [`new`] stands for.
pub(crate) fn feed_of(vm: &Vm, v: Value) -> Option<Arc<Feed>> {
    vm.host_data::<Arc<Feed>>(v).cloned()
}

fn feed(vm: &mut Vm, a: &Args) -> R<Arc<Feed>> {
    let v = a.at(vm, 0);
    feed_of(vm, v).ok_or_else(|| vm.type_error("Illegal invocation"))
}

fn num(vm: &mut Vm, a: &Args, i: usize) -> R<f64> {
    let v = a.at(vm, i);
    vm.to_number(v)
}

fn flag(vm: &mut Vm, a: &Args, i: usize) -> bool {
    let v = a.at(vm, i);
    vm.truthy(v)
}

fn new(vm: &mut Vm, _: Args) -> R {
    let class = world(vm).classes.canvas.clone();
    let proto = vm.object();
    Ok(vm.new_host_object(class, proto, Box::new(Arc::new(Feed::new()))).into())
}

/// Functions `$.name(feed, ...)`: of a whole source, or of its buffer number `id`.
macro_rules! calls {
    ($($name:ident |$vm:ident, $a:ident, $f:ident $(, $id:ident)?| $v:expr;)*) => { $(
        fn $name($vm: &mut Vm, $a: Args) -> R {
            let $f = feed($vm, &$a)?;
            $(let $id = num($vm, &$a, 1)? as u32;)?
            Ok(Value::from($v))
        }
    )* };
}

/// `mse.js` calls them 0, 1 and 2.
fn form(vm: &mut Vm, a: &Args, i: usize) -> R<Form> {
    Ok(match num(vm, a, i)? as u32 {
        0 => Form::Mp4,
        1 => Form::Webm,
        _ => Form::Bare,
    })
}

const DONE: Value = Value::UNDEFINED;
calls! {
    add |vm, a, f| Value::int(f.add(form(vm, &a, 1)?) as i32);
    drop_buffer |vm, a, f, id| { f.drop_buffer(id); DONE };
    append |vm, a, f, id| {
        let data = a.at(vm, 2);
        data.as_obj().and_then(|o| vm.bytes(o)).is_none_or(|b| f.append(id, b))
    };
    // `null` after an error, `true` when the first description has come.
    parse |vm, a, f, id| match f.parse(id) {
        Ok(found) => found.is_some().into(),
        Err(why) => {
            world(vm).print("warn", &format!("SourceBuffer: {why}"));
            Value::NULL
        }
    };
    reset |vm, a, f, id| { f.reset(id); DONE };
    retype |vm, a, f, id| { f.retype(id, form(vm, &a, 2)?); DONE };
    remove |vm, a, f, id| { f.remove(id, num(vm, &a, 2)?, num(vm, &a, 3)?); DONE };
    buffered |vm, a, f, id| media::pairs(vm, &f.buffered(id));
    inside |vm, a, f, id| f.inside(id);
    offset |vm, a, f, id| {
        if a.len() > 2 {
            f.set_offset(id, num(vm, &a, 2)?);
        }
        Value::num(f.offset(id))
    };
    sequence |vm, a, f, id| { f.set_sequence(id, flag(vm, &a, 2)); DONE };
    window |vm, a, f, id| { f.set_window(id, num(vm, &a, 2)?, num(vm, &a, 3)?); DONE };
    duration |vm, a, f| {
        if a.len() > 1 {
            f.set_duration(num(vm, &a, 1)?);
        }
        Value::num(f.duration())
    };
    highest |vm, a, f| {
        let (start, end) = f.highest();
        vm.array(vec![Value::num(start), Value::num(end)])
    };
    end |vm, a, f| { f.set_ended(flag(vm, &a, 1)); DONE };
    fail |vm, a, f| { f.fail(if flag(vm, &a, 1) { Trouble::Network } else { Trouble::Decode }); DONE };
    live |vm, a, f| { f.set_live(if a.len() > 2 { Some((num(vm, &a, 1)?, num(vm, &a, 2)?)) } else { None }); DONE };
    close |vm, a, f| { f.close(); DONE };
}

fn can_play(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let kind = vm.to_text(v)?;
    let answer = world(vm).host.borrow().can_play(&kind);
    Ok(vm.string(answer))
}

pub(crate) const PRIMITIVES: &[Method] = &[
    ("feedNew", 0, new), ("feedAdd", 0, add), ("feedDrop", 0, drop_buffer), ("feedAppend", 0, append), ("feedParse", 0, parse), ("feedReset", 0, reset), ("feedRetype", 0, retype), ("feedRemove", 0, remove),
    ("feedBuffered", 0, buffered), ("feedInside", 0, inside), ("feedOffset", 0, offset), ("feedSequence", 0, sequence), ("feedWindow", 0, window), ("feedDuration", 0, duration), ("feedHighest", 0, highest),
    ("feedEnd", 0, end), ("feedFail", 0, fail), ("feedLive", 0, live), ("feedClose", 0, close), ("canPlay", 0, can_play),
];
