use rf_css::{Cascade, Color, Len, Sheet, State, Style, motion::Handle, style::{ClipPath, Figure, Radius, Size}};
use rf_dom::{Document, NodeId};
use std::rc::Rc;

/// Strona, której czas przesuwa test.
struct Scene {
    doc: Document,
    cascade: Cascade,
    motion: Handle,
    t: NodeId,
}

impl Scene {
    fn new(css: &str) -> Scene {
        let doc = rf_html::parse("<!doctype html><body><div><p id=t>x");
        let mut cascade = Cascade::new(vec![Rc::new(Sheet::parse(css.to_owned()))], (1000.0, 800.0), doc.quirks);
        let motion = Handle::default();
        motion.borrow_mut().listen = true;
        cascade.motion = Some(motion.clone());
        let t = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("t")).unwrap();
        Scene { doc, cascade, motion, t }
    }

    /// Przelicza style z podanym `style` w elemencie.
    fn set(&mut self, inline: &str) -> Rc<Style> {
        self.doc.set_attr(self.t, "style", inline);
        self.motion.borrow_mut().begin(false);
        let mut chain: Vec<NodeId> = std::iter::successors(Some(self.t), |&n| self.doc.parent(n)).filter(|&n| n != NodeId::ROOT).collect();
        chain.reverse();
        let style = chain.into_iter().fold(None, |p: Option<Rc<Style>>, n| Some(self.cascade.style(&self.doc, n, p.as_ref(), &State::default()))).unwrap();
        self.motion.borrow_mut().finish(|_| true);
        self.cascade.forget();
        style
    }

    /// Styl po przesunięciu czasu. `None`, gdy obraz się nie zmienił.
    fn tick(&mut self, now: f64) -> Option<Rc<Style>> {
        let list = self.motion.borrow_mut().tick(now);
        let change = list.into_iter().next()?;
        Some(change.new.unwrap_or_else(|| {
            let inline = self.doc.attr(self.t, "style").unwrap_or_default().to_owned();
            self.set(&inline)
        }))
    }

    fn events(&self) -> Vec<String> {
        self.motion.borrow_mut().take_events().iter().map(|e| format!("{} {} {}", e.kind, e.name, e.elapsed)).collect()
    }
}

fn left(s: &Style) -> f32 {
    if let Size::Len(Len::Linear { px, .. }) = s.left { px } else { f32::NAN }
}

/// Time passes in an animation that changes nothing, or changes in steps, but there is something to draw only when the look changes.
#[test]
fn an_animation_that_changes_nothing_draws_nothing() {
    let mut s = Scene::new("@keyframes same { from, to { left: 5px } } @keyframes steps { from { left: 0px } to { left: 100px } } .x { left: 5px }");
    s.set("left: 5px; animation: same 1s infinite");
    s.tick(1000.0);
    assert!((1..90).all(|i| s.tick(1000.0 + i as f64 * 16.0).is_none()));
    s.set("animation: steps 1s steps(4, end) infinite");
    s.tick(3000.0);
    let seen: Vec<f32> = (1..=100).filter_map(|i| s.tick(3000.0 + i as f64 * 10.0)).map(|s| left(&s)).collect();
    assert_eq!(seen, [25.0, 50.0, 75.0, 0.0]);
}

#[test]
fn przejscie() {
    let mut s = Scene::new("#t { left: 0px; transition: left 1s linear, color 2s 1s step-end }");
    assert_eq!(left(&s.set("")), 0.0);
    // Zanim minie pierwsza klatka, widać jeszcze stan wyjściowy.
    assert_eq!(left(&s.set("left: 100px; color: red")), 0.0);
    s.tick(1000.0);
    assert_eq!(left(&s.tick(1250.0).unwrap()), 25.0);
    assert_eq!(s.motion.borrow().next(), Some(1250.0));
    let end = s.tick(2000.0).unwrap();
    assert_eq!((left(&end), end.color), (100.0, Color::BLACK));
    // Kolor zmieni się dopiero w czwartej sekundzie, więc do tego czasu nie ma po co się budzić.
    assert!(s.tick(2500.0).is_none() && s.motion.borrow().next().is_some_and(|t| t >= 3999.0));
    assert_eq!(s.tick(4000.0).unwrap().color, Color::rgb(255, 0, 0));
    assert!(s.motion.borrow().next().is_none() && s.tick(5000.0).is_none());
    let mut events = s.events();
    events.sort();
    assert_eq!(events, ["transitionend color 2", "transitionend left 1", "transitionrun color 0", "transitionrun left 0", "transitionstart color 0", "transitionstart left 0"]);
}

#[test]
fn zawrocenie_w_polowie() {
    let mut s = Scene::new("#t { left: 0px; transition: left 1s linear }");
    s.set("");
    s.set("left: 100px");
    s.tick(0.0);
    s.tick(250.0);
    // Powrót zaczyna się tam, gdzie jest element, i trwa tyle, ile trwała droga.
    assert_eq!(left(&s.set("")), 25.0);
    s.tick(250.0);
    assert_eq!(left(&s.tick(375.0).unwrap()), 12.5);
    assert_eq!(left(&s.tick(500.0).unwrap()), 0.0);
    assert!(s.events().contains(&"transitioncancel left 0.25".to_owned()));
}

#[test]
fn styl_poczatkowy() {
    let mut s = Scene::new("#t { opacity: 1; transition: opacity 1s linear, display 1s allow-discrete; @starting-style { opacity: 0 } } #t.x { color: red }");
    assert_eq!(s.set("").opacity, 0.0);
    s.tick(0.0);
    assert_eq!(s.tick(500.0).unwrap().opacity, 0.5);
    s.tick(1000.0);
    // Znikający element widać do końca przejścia.
    let gone = s.set("display: none; opacity: 0");
    assert!(gone.display != rf_css::style::Display::None && gone.opacity == 1.0);
    s.tick(1000.0);
    assert_eq!(s.tick(2000.0).unwrap().display, rf_css::style::Display::None);
}

#[test]
fn animacja() {
    let css = "@keyframes a { from { left: 0px; color: red } 50% { left: 100px; animation-timing-function: step-end } to { left: 0px; color: red } } #t { left: 7px }";
    let mut s = Scene::new(css);
    assert_eq!(left(&s.set("animation: a 1s linear 1s 2 alternate both")), 0.0);
    s.tick(0.0);
    assert_eq!(s.motion.borrow().next(), Some(1000.0));
    s.tick(1000.0);
    assert_eq!(left(&s.tick(1250.0).unwrap()), 50.0);
    assert_eq!(left(&s.tick(1600.0).unwrap()), 100.0);
    assert_eq!(left(&s.tick(9000.0).unwrap()), 0.0);
    assert_eq!(s.events(), ["animationstart a 0", "animationend a 2"]);
    // Bez wypełnienia po końcu wraca zwykły styl, a `!important` wygrywa z animacją.
    assert_eq!(left(&s.set("animation: a 1s")), 7.0);
    assert_eq!(left(&s.set("animation: a 1s infinite; left: 3px !important")), 3.0);
    assert_eq!(left(&s.set("animation: none")), 7.0);
    // Zatrzymana animacja stoi i nie budzi procesora.
    assert_eq!(left(&s.set("animation: a 1s -250ms linear infinite paused")), 50.0);
    s.tick(9000.0);
    assert!(s.motion.borrow().next().is_none() && s.tick(9100.0).is_none());
}

#[test]
fn zmienne() {
    let css = "@property --a { syntax: '<length>'; inherits: true; initial-value: 0px } @keyframes a { to { --a: 40px; --b: x; font-size: 40px } } #t { left: var(--a); font-size: 20px; width: 1em; --b: y }";
    let mut s = Scene::new(css);
    s.set("animation: a 1s linear");
    s.tick(0.0);
    let half = s.tick(500.0).unwrap();
    assert_eq!((left(&half), half.font_size, half.var("--b").map(|v| &**v)), (20.0, 30.0, Some("x")));
    assert_eq!(half.width, Size::Len(Len::px(30.0)));
}

#[test]
fn dodawanie_i_wlasne_funkcje() {
    let css = "@keyframes a { from { left: 10px } to { left: 30px } } #t { left: 100px; animation: a 1s linear }";
    let mut s = Scene::new(css);
    s.set("animation-composition: add");
    s.tick(0.0);
    assert_eq!(left(&s.tick(500.0).unwrap()), 120.0);
    // Skoki budzą procesor tylko wtedy, gdy coś się zmienia.
    s.set("animation: a 1s steps(4) infinite");
    s.tick(1000.0);
    let next = s.motion.borrow().next().unwrap();
    assert!((1250.0..1251.0).contains(&next), "{next}");
}

/// Between two equal keyframes nothing moves, so nothing wakes up either.
#[test]
fn a_still_part_of_an_animation() {
    let css = "@keyframes b { 0% { opacity: 1 } 13% { opacity: 0 } 50% { opacity: 0 } 63% { opacity: 1 } to { opacity: 1 } } #t { animation: b 1s infinite }";
    let mut s = Scene::new(css);
    s.set("");
    s.tick(0.0);
    let mut next = |t: f64| {
        s.tick(t);
        s.motion.borrow().next().unwrap().round()
    };
    assert_eq!([50.0, 131.0, 300.0, 501.0, 629.0, 700.0, 1001.0].map(&mut next), [50.0, 500.0, 500.0, 501.0, 629.0, 1000.0, 1001.0]);
    // Backwards every second time, so a part is still only when its mirror image is too.
    s.set("animation-direction: alternate");
    s.tick(2000.0);
    let mut next = |t: f64| {
        s.tick(t);
        s.motion.borrow().next().unwrap().round()
    };
    assert_eq!([2200.0, 2400.0, 2700.0].map(&mut next), [2370.0, 2400.0, 2870.0]);
}

/// Radii stop at zero, positions don't, and an added figure sums with the one underneath.
#[test]
fn figures() {
    let shape = |s: &Style| s.rare.clip_path.as_deref().cloned();
    let expect = |css: &str| shape(&Scene::new(&format!("#t {{ clip-path: {css} }}")).set(""));
    let mut s = Scene::new("#t { clip-path: circle(20px at 10px 0px); transition: clip-path 1s cubic-bezier(0, -9, 1, -9) }");
    s.set("");
    s.set("clip-path: circle(40px at 20px 0px)");
    s.tick(0.0);
    let Some(ClipPath::Shape(Some(Figure::Ellipse { rx: Radius::Len(r), at, .. }), _)) = shape(&s.tick(500.0).unwrap()) else { panic!() };
    assert_eq!(r, Len::ZERO);
    assert!(at.0.resolve(0.0) < 0.0);

    let mut s = Scene::new("@keyframes a { from, to { clip-path: circle(10px at 5px 5px) } } #t { clip-path: circle(20px at 1px 2px); animation: a 1s linear infinite; animation-composition: add }");
    s.set("");
    s.tick(0.0);
    assert_eq!(shape(&s.set("")), expect("circle(30px at 6px 7px)"));
}
