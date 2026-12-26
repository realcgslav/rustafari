//! Interfaces of SVG elements. What they do is in `svg.js`, loaded with the first question about it.

use crate::{
    chunks, element, events, html,
    iface::{Attr, BASE, Iface, Method},
    node::BY_ID,
    world::{R, this_element},
};
use rf_js::{Args, Value, Vm};
use rf_render::path_data;

fn value(vm: &mut Vm, a: &Args, name: &str) -> R {
    this_element(vm, a)?;
    let (make, name) = (chunks::export(vm, "svgValue")?, vm.string(name));
    vm.call(make, Value::UNDEFINED, &[a.this, name])
}
fn call(vm: &mut Vm, a: Args, name: &str) -> R {
    this_element(vm, &a)?;
    let (make, name) = (chunks::export(vm, "svgCall")?, vm.string(name));
    let args: Vec<Value> = [a.this, name].into_iter().chain(a.rest(vm, 0)).collect();
    vm.call(make, Value::UNDEFINED, &args)
}

macro_rules! value {
    ($($f:ident $name:literal)*) => { $(pub(crate) const $f: Attr = ($name, |vm, a| value(vm, &a, $name), None);)* };
}
macro_rules! call {
    ($($f:ident $name:literal)*) => { $(const $f: Method = ($name, 0, |vm, a| call(vm, a, $name));)* };
}
value! { CLASS "className" HREF "href" VIEW "viewBox" TRANSFORM "transform" X "x" Y "y" WIDTH "width" HEIGHT "height" X1 "x1" X2 "x2" Y1 "y1" Y2 "y2" CX "cx" CY "cy" RX "rx" RY "ry" RADIUS "r" }
call! {
    BBOX "getBBox" CTM "getCTM" SCREEN "getScreenCTM" LENGTH "getTotalLength" POINT "getPointAtLength" NEW_POINT "createSVGPoint" NEW_MATRIX "createSVGMatrix" NEW_RECT "createSVGRect"
    NEW_NUMBER "createSVGNumber" NEW_LENGTH "createSVGLength" NEW_TRANSFORM "createSVGTransform" FROM_MATRIX "createSVGTransformFromMatrix"
}
fn nothing(_: &mut Vm, _: Args) -> R {
    Ok(Value::UNDEFINED)
}

/// `$.trace(d, at)`: the length of a path, and the point `at` that distance from its start.
pub(crate) fn trace(vm: &mut Vm, a: Args) -> R {
    let (d, at) = (a.at(vm, 0), a.at(vm, 1));
    let (d, at) = (vm.to_text(d)?, vm.to_number(at)?);
    let (length, (x, y)) = path_data(&d).walk(at as f32);
    let all = [length, x, y].map(|v| Value::num(v as f64)).to_vec();
    Ok(vm.array(all).into())
}

/// Old ways to ask for fewer paintings. The specification keeps them for old pages and says that they do nothing.
const REDRAW: &[Method] = &[("suspendRedraw", 1, |_, _| Ok(Value::int(1))), ("unsuspendRedraw", 1, nothing), ("unsuspendRedrawAll", 0, nothing), ("forceRedraw", 0, nothing)];
const BOX: &[Attr] = &[X, Y, WIDTH, HEIGHT];
const SHAPE: Iface = Iface { parent: "SVGGeometryElement", ..BASE };

/// Which tag has which of them says `tag`, because the table of tags belongs to HTML.
pub(crate) const INTERFACES: &[Iface] = &[
    Iface { name: "SVGElement", parent: "Element", attrs: &[html::FOREIGN, &[CLASS]], methods: &[html::FOCUS], setup: Some(events::handlers), ..BASE },
    Iface { name: "SVGGraphicsElement", parent: "SVGElement", attrs: &[&[TRANSFORM]], methods: &[&[BBOX, CTM, SCREEN]], ..BASE },
    Iface {
        name: "SVGSVGElement",
        parent: "SVGGraphicsElement",
        attrs: &[BOX, &[VIEW]],
        methods: &[BY_ID, &[NEW_POINT, NEW_MATRIX, NEW_RECT, NEW_NUMBER, NEW_LENGTH, NEW_TRANSFORM, FROM_MATRIX, ("pauseAnimations", 0, nothing), ("unpauseAnimations", 0, nothing)], REDRAW],
        ..BASE
    },
    Iface { name: "SVGGeometryElement", parent: "SVGGraphicsElement", methods: &[&[LENGTH, POINT]], ..BASE },
    Iface { name: "SVGPathElement", ..SHAPE },
    Iface { name: "SVGRectElement", attrs: &[BOX, &[RX, RY]], ..SHAPE },
    Iface { name: "SVGCircleElement", attrs: &[&[CX, CY, RADIUS]], ..SHAPE },
    Iface { name: "SVGEllipseElement", attrs: &[&[CX, CY, RX, RY]], ..SHAPE },
    Iface { name: "SVGLineElement", attrs: &[&[X1, Y1, X2, Y2]], ..SHAPE },
    Iface { name: "SVGPolylineElement", ..SHAPE },
    Iface { name: "SVGPolygonElement", ..SHAPE },
    Iface { name: "SVGGElement", parent: "SVGGraphicsElement", ..BASE },
    Iface { name: "SVGDefsElement", parent: "SVGGraphicsElement", ..BASE },
    Iface { name: "SVGAElement", parent: "SVGGraphicsElement", attrs: &[&[HREF]], ..BASE },
    Iface { name: "SVGUseElement", parent: "SVGGraphicsElement", attrs: &[BOX, &[HREF]], ..BASE },
    Iface { name: "SVGImageElement", parent: "SVGGraphicsElement", attrs: &[BOX, &[HREF]], ..BASE },
    Iface { name: "SVGForeignObjectElement", parent: "SVGGraphicsElement", attrs: &[BOX], ..BASE },
    Iface { name: "SVGTextContentElement", parent: "SVGGraphicsElement", methods: &[element::TEXT_LENGTH], ..BASE },
    Iface { name: "SVGTextElement", parent: "SVGTextContentElement", ..BASE },
    Iface { name: "SVGTSpanElement", parent: "SVGTextContentElement", ..BASE },
    Iface { name: "SVGSymbolElement", parent: "SVGGraphicsElement", attrs: &[&[VIEW]], ..BASE },
    Iface { name: "SVGScriptElement", parent: "SVGElement", attrs: &[&[HREF]], ..BASE },
    Iface { name: "SVGStyleElement", parent: "SVGElement", ..BASE },
    Iface { name: "SVGTitleElement", parent: "SVGElement", ..BASE },
];

/// The interface of an element with this tag.
pub(crate) fn tag(tag: &str) -> &'static str {
    const NAMES: &[(&str, &str)] = &[
        ("svg", "SVGSVGElement"), ("path", "SVGPathElement"), ("rect", "SVGRectElement"), ("circle", "SVGCircleElement"), ("ellipse", "SVGEllipseElement"), ("line", "SVGLineElement"),
        ("polyline", "SVGPolylineElement"), ("polygon", "SVGPolygonElement"), ("g", "SVGGElement"), ("defs", "SVGDefsElement"), ("a", "SVGAElement"), ("use", "SVGUseElement"), ("image", "SVGImageElement"),
        ("foreignObject", "SVGForeignObjectElement"), ("text", "SVGTextElement"), ("tspan", "SVGTSpanElement"), ("symbol", "SVGSymbolElement"), ("script", "SVGScriptElement"), ("style", "SVGStyleElement"),
        ("title", "SVGTitleElement"), ("switch", "SVGGraphicsElement"),
    ];
    NAMES.iter().find(|n| n.0 == tag).map_or("SVGElement", |n| n.1)
}
