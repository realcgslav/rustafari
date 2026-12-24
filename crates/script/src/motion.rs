//! Web Animations od strony silnika. Czas, klatki i kolejność nakładania zna `rf_css::motion`, a resztę interfejsu
//! opisuje `animations.js`.

use crate::{
    chunks,
    iface::Method,
    style,
    world::{R, arg_text, as_node, world, wrap},
};
use rf_css::{
    Pseudo,
    motion::{Clock, Handle, Key, Kind, Place, Wait},
    style::{Direction, FillMode, Stacking},
    timing::{Easing, Phase, Timing},
};
use rf_dom::NodeId;
use rf_js::{Args, Value, Vm};
use std::collections::HashMap;

fn motion(vm: &Vm) -> Handle {
    world(vm).host.borrow().motion()
}

fn flush(vm: &mut Vm) -> R<()> {
    crate::save_sheets(vm)?;
    world(vm).host.borrow_mut().flush();
    Ok(())
}

fn num(vm: &mut Vm, a: &Args, i: usize) -> R<f64> {
    let v = a.at(vm, i);
    vm.to_number(v)
}

fn opt_num(vm: &mut Vm, a: &Args, i: usize) -> R<Option<f64>> {
    let v = a.at(vm, i);
    if v.is_nullish() { Ok(None) } else { vm.to_number(v).map(Some) }
}

fn word<T: Copy>(vm: &mut Vm, a: &Args, i: usize, table: &[(&str, T)], or: T) -> R<T> {
    let s = arg_text(vm, a, i, "animate")?;
    Ok(table.iter().find(|t| t.0 == s).map_or(or, |t| t.1))
}

/// Pięć liczb zegara od argumentu `i`: start, zatrzymany czas, tempo, oczekiwanie i następne tempo. Szósty jest znak, czy skrypt przejął zegar.
fn clock(vm: &mut Vm, a: &Args, i: usize) -> R<Clock> {
    let wait = [Wait::No, Wait::Play, Wait::Pause][num(vm, a, i + 3)? as usize % 3];
    Ok(Clock { start: opt_num(vm, a, i)?, hold: opt_num(vm, a, i + 1)?, rate: num(vm, a, i + 2)?, next: opt_num(vm, a, i + 4)?, wait })
}

fn show_clock(vm: &mut Vm, c: Clock) -> Value {
    let n = |v: Option<f64>| v.map_or(Value::NULL, Value::num);
    let list = vec![n(c.start), n(c.hold), Value::num(c.rate), Value::int(c.wait as i32), n(c.next)];
    vm.array(list).into()
}

/// Ustawienia czasu od argumentu `i`, w kolejności pól `EffectTiming` z `animations.js`.
fn timing(vm: &mut Vm, a: &Args, i: usize) -> R<Timing> {
    let easing = arg_text(vm, a, i + 7, "animate")?;
    Ok(Timing {
        delay: num(vm, a, i)?,
        end_delay: num(vm, a, i + 1)?,
        duration: num(vm, a, i + 2)?,
        iterations: num(vm, a, i + 3)?,
        start: num(vm, a, i + 4)?,
        direction: word(vm, a, i + 5, Direction::TABLE, Direction::Normal)?,
        fill: word(vm, a, i + 6, FillMode::TABLE, FillMode::None)?,
        easing: Easing::read(&easing).unwrap_or(Easing::Linear),
    })
}

/// Nazwa wartości z tabeli.
fn name<T: PartialEq>(table: &[(&'static str, T)], v: T) -> &'static str {
    table.iter().find(|t| t.1 == v).map_or("", |t| t.0)
}

/// Klatki do końca argumentów: położenie, funkcja czasu, sposób nakładania i deklaracje.
fn keys(vm: &mut Vm, a: &Args, mut i: usize) -> R<Vec<Key>> {
    let mut out = Vec::new();
    while i + 3 < a.len() {
        let easing = arg_text(vm, a, i + 1, "animate")?;
        out.push(Key {
            offset: num(vm, a, i)?,
            easing: Easing::read(&easing).unwrap_or(Easing::Linear),
            stacking: word(vm, a, i + 2, &Stacking::TABLE.iter().map(|t| (t.0, Some(t.1))).collect::<Vec<_>>(), None)?,
            css: arg_text(vm, a, i + 3, "animate")?.into(),
        });
        i += 4;
    }
    Ok(out)
}

/// Pseudoelement, którego silnik nie zna, nie może wskazać samego elementu.
fn pseudo(name: &str) -> Option<Pseudo> {
    (!name.is_empty()).then(|| Pseudo::named(name).unwrap_or(Pseudo::Other))
}

fn id(vm: &mut Vm, a: &Args) -> R<u32> {
    Ok(num(vm, a, 0)? as u32)
}

fn fresh(vm: &mut Vm, _: Args) -> R {
    Ok(Value::int(motion(vm).borrow_mut().fresh_id() as i32))
}

fn time(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(motion(vm).borrow().now))
}

/// `$.motionPut(id, element, pseudoelement, ...zegar, ...czas, nakładanie, ...klatki)`.
fn put(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    let node = as_node(vm, a.at(vm, 1)).unwrap_or(NodeId::ROOT);
    let pseudo = pseudo(&arg_text(vm, &a, 2, "animate")?);
    let (clock, timing) = (clock(vm, &a, 3)?, timing(vm, &a, 9)?);
    let stacking = word(vm, &a, 17, Stacking::TABLE, Stacking::Replace)?;
    let keys = keys(vm, &a, 18)?;
    motion(vm).borrow_mut().put(id, (node, pseudo), clock, timing, keys.into(), stacking);
    Ok(Value::UNDEFINED)
}

/// `$.motionClock(id)` podaje zegar, a z dalszymi argumentami go ustawia. Ostatni mówi, czy skrypt sam zatrzymał albo puścił animację. `null` oznacza, że silnik nie zna już tej animacji.
fn clock_of(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    if a.len() > 1 {
        let (c, taken) = (clock(vm, &a, 1)?, a.at(vm, 6));
        let taken = vm.truthy(taken);
        motion(vm).borrow_mut().change(id, false, |f| {
            f.taken.clock |= taken;
            f.clock = c;
        });
        return Ok(Value::UNDEFINED);
    }
    let c = motion(vm).borrow().effect(id).map(|e| e.1.clock);
    Ok(c.map_or(Value::NULL, |c| show_clock(vm, c)))
}

/// `$.motionEnded(id)`: zegar przejścia, które właśnie się skończyło.
fn ended(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    let c = motion(vm).borrow_mut().ended(id);
    Ok(c.map_or(Value::NULL, |c| show_clock(vm, c)))
}

/// `$.motionTiming(id, ...czas)`.
fn set_timing(vm: &mut Vm, a: Args) -> R {
    let (id, timing) = (id(vm, &a)?, timing(vm, &a, 1)?);
    motion(vm).borrow_mut().change(id, false, |f| {
        f.taken.timing = true;
        f.timing = timing;
    });
    Ok(Value::UNDEFINED)
}

/// `$.motionKeys(id, nakładanie, ...klatki)`.
fn set_keys(vm: &mut Vm, a: Args) -> R {
    let (id, stacking, keys) = (id(vm, &a)?, word(vm, &a, 1, Stacking::TABLE, Stacking::Replace)?, keys(vm, &a, 2)?);
    motion(vm).borrow_mut().change(id, true, |f| {
        f.taken.keys = true;
        (f.keys, f.stacking) = (keys.into(), stacking);
    });
    Ok(Value::UNDEFINED)
}

fn drop_effect(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    motion(vm).borrow_mut().drop_effect(id);
    Ok(Value::UNDEFINED)
}

/// `$.motionAt(czas, wstecz, ...czas trwania)`: faza, postęp i numer powtórzenia.
fn moment(vm: &mut Vm, a: Args) -> R {
    let (at, back) = (opt_num(vm, &a, 0)?, a.at(vm, 1));
    let back = vm.truthy(back);
    let m = timing(vm, &a, 2)?.at(at, back);
    let phase = match m.phase {
        Phase::Idle => "idle",
        Phase::Before => "before",
        Phase::Active => "active",
        Phase::After => "after",
    };
    let list = vec![vm.string(phase), m.progress.map_or(Value::NULL, Value::num), if m.progress.is_some() { Value::num(m.iteration) } else { Value::NULL }];
    Ok(vm.array(list).into())
}

/// `$.motionList(węzeł, zPotomkami, pseudoelement)`: numery animacji od spodniej do wierzchniej.
fn list(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let deep = a.at(vm, 1);
    let deep = vm.truthy(deep);
    let wanted = pseudo(&arg_text(vm, &a, 2, "animate")?);
    let Some(n) = as_node(vm, a.at(vm, 0)) else { return Ok(vm.array(vec![]).into()) };
    flush(vm)?;
    let found = {
        let host = w.host.borrow();
        let (doc, m) = (host.doc(), host.motion());
        let order: HashMap<NodeId, usize> = if deep { doc.all_descendants(NodeId::ROOT).enumerate().map(|(i, n)| (n, i)).collect() } else { HashMap::new() };
        let pick = |p: &Place| {
            // Animacje cienia należą do cienia, a nie do dokumentu wokół niego.
            let below = || deep && p.0 != NodeId::ROOT && std::iter::successors(doc.parent(p.0), |&q| doc.parent(q)).any(|q| q == n);
            match wanted {
                Some(_) => p.1 == wanted && (p.0 == n || below()),
                None => p.0 == n && n != NodeId::ROOT && (deep || p.1.is_none()) || below(),
            }
        };
        let out = m.borrow().list(pick, |n| order.get(&n).copied().unwrap_or(0));
        out
    };
    let ids = found.into_iter().map(|f| Value::int(f.1 as i32)).collect();
    Ok(vm.array(ids).into())
}

/// `$.motionInfo(id)`: rodzaj, nazwa, element, pseudoelement, nakładanie i osiem ustawień czasu. Od tej chwili skrypt trzyma obiekt animacji.
fn info(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    let m = motion(vm);
    m.borrow_mut().change(id, false, |f| f.held = true);
    let Some((place, kind, t, stacking)) = m.borrow().effect(id).map(|(p, f)| {
        let kind = match &f.kind {
            Kind::Transition { name, .. } => ("CSSTransition", name.clone()),
            Kind::Css { name, .. } => ("CSSAnimation", name.clone()),
            Kind::Script => ("Animation", "".into()),
        };
        (p, kind, f.timing.clone(), f.stacking)
    }) else {
        return Ok(Value::NULL);
    };
    let text = |vm: &mut Vm, s: &str| vm.string(s);
    let list = vec![
        text(vm, kind.0),
        text(vm, &kind.1),
        wrap(vm, place.0),
        text(vm, place.1.map_or("", Pseudo::css)),
        text(vm, name(Stacking::TABLE, stacking)),
        Value::num(t.delay),
        Value::num(t.end_delay),
        Value::num(t.duration),
        Value::num(t.iterations),
        Value::num(t.start),
        text(vm, name(Direction::TABLE, t.direction)),
        text(vm, name(FillMode::TABLE, t.fill)),
        text(vm, &t.easing.css()),
    ];
    Ok(vm.array(list).into())
}

/// Nazwa właściwości w klatkach kluczowych. `offset` znaczy tam co innego.
fn script_name(css: &str) -> String {
    match css {
        "float" => "cssFloat".into(),
        "offset" => "cssOffset".into(),
        s if s.starts_with("--") => s.into(),
        s => style::camel(s),
    }
}

/// `$.motionFrames(id)`: klatki kluczowe, każda jako `[położenie, funkcja czasu, nakładanie, [nazwa, wartość], ...]`.
fn frames(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    flush(vm)?;
    let all = motion(vm).borrow().frames(id);
    let mut out = Vec::new();
    for f in all {
        let mut list = vec![Value::num(f.offset), vm.string(&*f.easing), vm.string(f.stacking.map_or("auto", |s| name(Stacking::TABLE, s)))];
        for (n, v) in f.values {
            let pair = vec![vm.string(&*script_name(&n)), vm.string(&*v)];
            list.push(vm.array(pair).into());
        }
        out.push(vm.array(list).into());
    }
    Ok(vm.array(out).into())
}

/// `$.motionCommit(id)`: pary nazwa i wartość, jakie daje animacja razem z tym, co leży pod nią.
fn commit(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    let m = motion(vm);
    let over = m.borrow_mut().lift(id);
    // Ostatnia chwila animacji też się liczy, chociaż bez wypełnienia już jej nie widać.
    let fill = |to: FillMode| {
        let mut was = to;
        let now = m.borrow().now;
        m.borrow_mut().change(id, true, |f| {
            let t = f.clock.time(now).unwrap_or(-1.0) - f.timing.delay;
            if (0.0..=f.timing.active()).contains(&t) {
                was = std::mem::replace(&mut f.timing.fill, to);
            }
        });
        was
    };
    let was = fill(FillMode::Both);
    flush(vm)?;
    let values = m.borrow().values(id);
    fill(was);
    if let Some((place, over)) = over {
        m.borrow_mut().lower(place, over);
    }
    let mut out = Vec::new();
    for (n, v) in values {
        let pair = vec![vm.string(&*n), vm.string(&*v)];
        out.push(vm.array(pair).into());
    }
    Ok(vm.array(out).into())
}

/// `$.motionNames(id)`: właściwości, które zmienia animacja, bez skrótów.
fn names(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    let names = motion(vm).borrow().names(id);
    let list = names.into_iter().map(|n| vm.string(&*n)).collect();
    Ok(vm.array(list).into())
}

/// `$.easing(tekst)`: zapis kanoniczny albo `null`.
fn easing(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "animate")?;
    Ok(Easing::read(&s).map_or(Value::NULL, |e| vm.string(&*e.css())))
}

/// Właściwości, których nie da się animować.
const FIXED: [&str; 7] = ["contain", "direction", "text-combine-upright", "text-orientation", "unicode-bidi", "will-change", "writing-mode"];

/// `$.motionProperty(nazwa z JS)`: nazwa CSS właściwości, którą można animować, i liczba jej składowych. Inaczej `null`.
fn property(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "animate")?;
    let name = match &*s {
        s if s.starts_with("--") => Some(s.to_owned()),
        "cssOffset" => Some("offset".to_owned()),
        "float" | "offset" => None,
        s => style::css_name(s).filter(|n| style::camel(n) == s && !FIXED.contains(&n.as_str()) && !["animation", "transition"].iter().any(|p| n.starts_with(p))),
    };
    let Some(name) = name else { return Ok(Value::NULL) };
    let parts = rf_css::style::parts(&name).len();
    let list = vec![vm.string(&*name), Value::int(parts as i32)];
    Ok(vm.array(list).into())
}

/// `$.motionValue(nazwa CSS, wartość)`: wartość po uporządkowaniu albo `null`, gdy jest błędna.
fn value(vm: &mut Vm, a: Args) -> R {
    let (name, value) = (arg_text(vm, &a, 0, "animate")?, arg_text(vm, &a, 1, "animate")?);
    Ok(style::check(&name, &value).map_or(Value::NULL, |s| vm.string(&*s)))
}

/// `$.motionAsk()`: zdarzenia animacji czekają na najbliższą klatkę.
fn ask(vm: &mut Vm, _: Args) -> R {
    world(vm).moving.set(true);
    Ok(Value::UNDEFINED)
}

pub(crate) const PRIMITIVES: &[Method] = &[
    ("motionId", 0, fresh), ("motionTime", 0, time), ("motionPut", 0, put), ("motionClock", 0, clock_of), ("motionEnded", 0, ended), ("motionTiming", 0, set_timing), ("motionKeys", 0, set_keys),
    ("motionDrop", 0, drop_effect), ("motionAt", 0, moment), ("motionList", 0, list), ("motionInfo", 0, info), ("motionFrames", 0, frames), ("motionProperty", 0, property), ("motionValue", 0, value),
    ("motionAsk", 0, ask), ("motionCommit", 0, commit), ("motionNames", 0, names), ("easing", 0, easing),
];

pub(crate) fn animate(vm: &mut Vm, a: Args) -> R {
    chunks::forward(vm, a, "animate")
}

/// `getAnimations` elementu, dokumentu i cienia.
pub(crate) fn get_all(vm: &mut Vm, a: Args) -> R {
    // Bez ruchu nie ma po co wczytywać całego interfejsu.
    flush(vm)?;
    if motion(vm).borrow().is_still() {
        return Ok(vm.array(vec![]).into());
    }
    chunks::forward(vm, a, "getAnimations")
}
