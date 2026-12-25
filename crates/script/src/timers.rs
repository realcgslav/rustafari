//! Zegary, klatki i kolejka zadań.

use crate::{
    host::Reply,
    locks::{self, News},
    messages::{self, Letter, Load},
    windows::{self, Stored},
    events,
    world::{R, World, world, wrap},
};
use rf_dom::NodeId;
use rf_js::{Args, Value, Vm};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

struct Timer {
    f: Value,
    args: Vec<Value>,
    /// Odstęp dla `setInterval`.
    every: Option<f64>,
    /// Jak głęboko zegary ustawiały kolejne zegary.
    depth: u32,
}

/// Klucz porządkujący: czas w mikrosekundach, a przy równym kolejność ustawienia.
type Due = (u64, u32);

#[derive(Default)]
pub(crate) struct Timers {
    list: BTreeMap<Due, Timer>,
    due: HashMap<u32, Due>,
    last: u32,
    depth: u32,
    frames: Vec<(u32, Value)>,
    /// Klatki zamawiane w trakcie obsługi bieżącej.
    running: Vec<(u32, Value)>,
    tasks: VecDeque<Task>,
}

enum Task {
    Call(Value, Vec<Value>),
    /// A message to the window.
    Mail(Letter),
    /// Another page changed a storage.
    Stored(Stored),
    /// Something waits for the port with this number.
    Parcel(u32),
    /// A message to a channel, with the origin of the sender.
    Cast(u32, Load, Arc<str>),
    /// News about a lock, and what they say.
    Lock(u32, News, Box<str>),
    /// An answer to a request that needed no network.
    Reply(u64, Reply),
    /// More of an answer came.
    Flow(u64),
    /// The page went out of sight, or came back.
    Shown,
}

/// The first beat not before `at`. The timers of all hidden pages run at these moments, one second apart, so that they wake the
/// processor together.
pub fn beat(at: Instant) -> Instant {
    static FIRST: LazyLock<Instant> = LazyLock::new(Instant::now);
    let past = at.saturating_duration_since(*FIRST);
    *FIRST + Duration::from_secs(past.as_secs() + (past.subsec_nanos() > 0) as u64)
}

/// How long until the timer set for `due`.
fn left(w: &World, due: Due) -> Duration {
    if w.agent.upgrade().is_some_and(|a| a.slow.get()) {
        return beat(w.start + Duration::from_micros(due.0)).saturating_duration_since(Instant::now());
    }
    Duration::from_micros(due.0.saturating_sub((w.now() * 1000.0) as u64))
}

/// Więcej zegarów naraz nie potrzebuje żadna strona.
const MOST: usize = 100_000;

impl Timers {
    pub fn values(&self) -> Vec<Value> {
        let timers = self.list.values().flat_map(|t| std::iter::once(t.f).chain(t.args.iter().copied()));
        let tasks = self.tasks.iter().filter_map(|t| if let Task::Call(f, args) = t { Some((f, args)) } else { None });
        timers.chain(tasks.flat_map(|t| std::iter::once(*t.0).chain(t.1.iter().copied()))).chain(self.frames.iter().chain(&self.running).map(|f| f.1)).collect()
    }
    fn id(&mut self) -> u32 {
        self.last = self.last % (i32::MAX as u32 - 1) + 1;
        self.last
    }
    fn put(&mut self, id: u32, now: f64, delay: f64, t: Timer) {
        let due = ((((now + delay) * 1000.0).max(0.0)) as u64, id);
        self.due.insert(id, due);
        self.list.insert(due, t);
    }
    /// Calls `f` with `arg` after `delay`, for the browser itself.
    pub fn later(&mut self, now: f64, delay: f64, f: Value, arg: Value) -> u32 {
        let id = self.id();
        self.put(id, now, delay, Timer { f, args: vec![arg], every: None, depth: 0 });
        id
    }
    pub fn stop(&mut self, id: u32) {
        if let Some(due) = self.due.remove(&id) {
            self.list.remove(&due);
        }
    }
    pub fn wants_frame(&self) -> bool {
        !self.frames.is_empty()
    }
    pub fn queue(&mut self, f: Value, args: Vec<Value>) {
        self.tasks.push_back(Task::Call(f, args));
    }
    pub fn mail(&mut self, l: Letter) {
        self.tasks.push_back(Task::Mail(l));
    }
    pub fn stored(&mut self, s: Stored) {
        self.tasks.push_back(Task::Stored(s));
    }
    pub fn parcel(&mut self, port: u32) {
        self.tasks.push_back(Task::Parcel(port));
    }
    /// Parcels that waited for a port go ahead of the rest.
    pub fn parcels_first(&mut self, port: u32, n: usize) {
        (0..n).for_each(|_| self.tasks.push_front(Task::Parcel(port)));
    }
    pub fn reply(&mut self, id: u64, r: Reply) {
        self.tasks.push_back(Task::Reply(id, r));
    }
    pub fn shown(&mut self) {
        self.tasks.push_back(Task::Shown);
    }
    pub fn flow(&mut self, id: u64) {
        self.tasks.push_back(Task::Flow(id));
    }
    pub fn lock(&mut self, id: u32, news: News, note: Box<str>) {
        self.tasks.push_back(Task::Lock(id, news, note));
    }
    pub fn cast(&mut self, channel: u32, load: Load, origin: Arc<str>) {
        self.tasks.push_back(Task::Cast(channel, load, origin));
    }
    /// After how long something will have to be done here.
    pub fn wait(&self, w: &World) -> Option<Duration> {
        if !self.tasks.is_empty() {
            return Some(Duration::ZERO);
        }
        self.list.keys().next().map(|d| left(w, *d))
    }
}

fn start(vm: &mut Vm, a: &Args, repeat: bool) -> R {
    vm.need_args(a, 1, if repeat { "setInterval' on 'Window" } else { "setTimeout' on 'Window" })?;
    let (mut f, delay) = (a.at(vm, 0), a.at(vm, 1));
    if !vm.is_function(f) {
        f = Value::str(vm.to_str(f)?);
    }
    let delay = vm.to_int32(delay)?.max(0) as f64;
    let args = a.rest(vm, 2);
    let w = world(vm);
    let mut t = w.timers.borrow_mut();
    if t.list.len() >= MOST {
        drop(t);
        return Err(vm.range_error("Too many timers"));
    }
    let depth = t.depth + 1;
    let delay = if depth > 5 { delay.max(4.0) } else { delay };
    let id = t.id();
    t.put(id, w.now(), delay, Timer { f, args, every: repeat.then_some(delay), depth });
    Ok(Value::int(id as i32))
}
pub(crate) fn set_timeout(vm: &mut Vm, a: Args) -> R {
    start(vm, &a, false)
}
pub(crate) fn set_interval(vm: &mut Vm, a: Args) -> R {
    start(vm, &a, true)
}
pub(crate) fn clear(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let id = vm.to_int32(v)? as u32;
    let w = world(vm);
    w.timers.borrow_mut().stop(id);
    Ok(Value::UNDEFINED)
}

pub(crate) fn request_frame(vm: &mut Vm, a: Args) -> R {
    let f = a.at(vm, 0);
    if !vm.is_function(f) {
        return Err(vm.type_error("Failed to execute 'requestAnimationFrame' on 'Window': parameter 1 is not of type 'Function'."));
    }
    let w = world(vm);
    let mut t = w.timers.borrow_mut();
    let id = t.id();
    t.frames.push((id, f));
    Ok(Value::int(id as i32))
}
pub(crate) fn cancel_frame(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let id = vm.to_int32(v)? as u32;
    let w = world(vm);
    let mut t = w.timers.borrow_mut();
    t.frames.retain(|f| f.0 != id);
    t.running.iter_mut().filter(|f| f.0 == id).for_each(|f| f.1 = Value::UNDEFINED);
    Ok(Value::UNDEFINED)
}
/// `$.task(funkcja, ...argumenty)`: zadanie na następny obrót pętli.
pub(crate) fn task(vm: &mut Vm, a: Args) -> R {
    let (f, args) = (a.at(vm, 0), a.rest(vm, 1));
    world(vm).timers.borrow_mut().queue(f, args);
    Ok(Value::UNDEFINED)
}

/// Uruchamia jedno zadanie, na które przyszedł czas. Zwraca, czy jakieś było.
/// `queued`: when something else came that hasn't had its turn yet.
pub(crate) fn run_one(vm: &mut Vm, queued: Option<Instant>) -> R<bool> {
    let w = world(vm);
    let next = w.timers.borrow_mut().tasks.pop_front();
    match next {
        Some(Task::Call(f, args)) => return crate::enter(vm, |vm| vm.call(f, Value::UNDEFINED, &args).map(drop)).map(|_| true),
        Some(Task::Mail(l)) => return messages::deliver(vm, l).map(|_| true),
        Some(Task::Stored(s)) => return windows::heard(vm, s).map(|_| true),
        Some(Task::Parcel(port)) => return messages::receive(vm, port).map(|_| true),
        Some(Task::Cast(channel, load, origin)) => return messages::heard(vm, channel, load, &origin).map(|_| true),
        Some(Task::Lock(id, news, note)) => return locks::heard(vm, id, news, &note).map(|_| true),
        Some(Task::Reply(id, r)) => return crate::net::deliver(vm, id, r).map(|_| true),
        Some(Task::Flow(id)) => return crate::net::flowed(vm, id).map(|_| true),
        Some(Task::Shown) => {
            let doc = wrap(vm, NodeId::ROOT);
            return events::fire_simple(vm, doc, "visibilitychange", true).map(|_| true);
        }
        None => {}
    }
    let now = w.now();
    let (f, args) = {
        let mut t = w.timers.borrow_mut();
        let Some((&due, _)) = t.list.first_key_value().filter(|e| left(&w, *e.0).is_zero() && queued.is_none_or(|q| w.start + Duration::from_micros(e.0.0) <= q)) else { return Ok(false) };
        let timer = t.list.remove(&due).unwrap();
        t.due.remove(&due.1);
        let out = (timer.f, timer.args.clone());
        t.depth = timer.depth;
        if let Some(every) = timer.every {
            let depth = timer.depth + 1;
            let every = if depth > 5 { every.max(4.0) } else { every };
            t.put(due.1, now, every, Timer { every: Some(every), depth, ..timer });
        }
        out
    };
    let out = crate::enter(vm, |vm| {
        if vm.is_function(f) {
            let g = vm.global();
            return vm.call(f, g.into(), &args).map(drop);
        }
        let src = vm.to_text(f)?;
        let name = world(vm).host.borrow().url().to_string();
        vm.eval(&src, &name).map(drop)
    });
    w.timers.borrow_mut().depth = 0;
    out.map(|_| true)
}

/// Wywołuje funkcje zamówione przez `requestAnimationFrame`.
pub(crate) fn run_frames(vm: &mut Vm, now: f64) -> R<()> {
    let w = world(vm);
    let n = {
        let mut t = w.timers.borrow_mut();
        t.running = std::mem::take(&mut t.frames);
        t.running.len()
    };
    let now = Value::num(now);
    for i in 0..n {
        let f = w.timers.borrow().running.get(i).map_or(Value::UNDEFINED, |f| f.1);
        if f.is_undefined() {
            continue;
        }
        crate::enter(vm, |vm| vm.call(f, Value::UNDEFINED, &[now]).map(drop))?;
    }
    w.timers.borrow_mut().running.clear();
    Ok(())
}
