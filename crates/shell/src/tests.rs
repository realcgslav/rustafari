//! Tests of the whole browser without a window: input events, state and picture. The server runs on 127.0.0.1.

use crate::{
    browser::{Browser, Focus, Want},
    drive::Driver,
    system::Dirs,
    ui,
};
use rf_engine::Key;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

mod daily;
mod drag;

const PAGE: &str = include_str!("../testy/formularz.html");
const SCRIPTS: &str = include_str!("../testy/skrypty.html");

/// The height of every element depends on `:has()`. The script changes the tree at random, but always the same way.
const HAS: &str = "<!doctype html><style>
body { margin: 0 } div { height: 60px; width: 90%; box-sizing: border-box; overflow: hidden }
div:has(> .x) { padding-top: 2px } .k:has(.x .y) { padding-top: 5px } div:has(+ .y) { margin-top: 3px }
.y:not(:has(.x)) > div { padding-bottom: 4px } div:has(:empty) ~ div { width: 50% } .k { &:has(~ .x) .y { margin-left: 7px } } .k .x { &:has(.y) { padding-left: 6px } }
body:has(.k > .k > .x) div { border-top: 1px solid } div:has(input:checked) { padding-right: 9px }
</style><body><div id=r style='width: 600px; height: 400px; overflow: hidden; position: absolute'></div><script>
let seed = 7; const rnd = (n) => (seed = seed * 48271 % 2147483647) % n;
const all = () => [r, ...r.querySelectorAll('div')];
const shape = () => all().map((e) => { const b = e.getBoundingClientRect(); return [b.x, b.y, b.width, b.height].join(); }).join('|');
function step() {
  const l = all(), e = l[rnd(l.length)], o = l[rnd(l.length)], names = ['', 'x', 'y', 'k', 'x k'];
  const d = document.createElement(rnd(6) ? 'div' : 'input'); d.type = 'checkbox'; d.className = names[rnd(5)];
  switch (rnd(7)) {
    case 0: case 1: case 2: e.append(d); break;
    case 3: if (e !== r && l.length > 9) e.remove(); break;
    case 4: if (e !== r && !e.contains(o)) o.prepend(e); break;
    case 5: e.className = names[rnd(5)]; break;
    case 6: { const c = r.querySelector('input'); if (c) c.checked = !c.checked; }
  }
}
function test() {
  let a;
  // After every change the layout is computed in part, and at the end it is compared with one computed from scratch.
  for (let i = 0; i < 25; i++) { for (let k = rnd(3); k >= 0; k--) step(); a = shape(); }
  document.head.append(document.createElement('style'));
  const b = shape();
  if (a !== b) return r.outerHTML + '\\n' + a + '\\n' + b;
  return 'same';
}
</script>";

/// A page held by a dialog, whose other sheets were loaded as if for print and then switched on.
const LOCKED: &str = "<!doctype html><html style='overflow:hidden'>
<link rel=stylesheet href='data:text/css,@media all{p{width:50px}}' media=print onload='this.media=`all`'>
<link rel=stylesheet href='data:text/css,p{height:50px}' media=print>
<body style='margin:0;height:30000px'><p id=p style='margin:0'>
<script>const shape = () => [p.offsetWidth, p.offsetHeight === 50, document.styleSheets.length].join()</script>";

/// Text to select, with the page's own colours for it.
const PICK: &str = "<!doctype html><style>body { margin: 0; font: 20px monospace } p { margin: 0; padding: 10px } .own::selection { background: lime; color: blue }</style>
<p id=a class=own>  one   <b id=b>two</b>
   three</p><p id=c>four</p><script>let told = 0; document.addEventListener('selectionchange', () => told++);
const ends = () => { const s = getSelection(); return [s.anchorNode?.data.trim(), s.anchorOffset, s.focusNode?.data.trim(), s.focusOffset, `${s}`.replace(/\\s+/g, ' ')].join('|') }</script>";

/// A page whose goodbye never ends can still be left.
#[test]
fn an_endless_goodbye_keeps_nobody() {
    let (mut d, base, _) = open("/busy");
    js(&mut d, "byes = 0; onbeforeunload = () => { byes++; for (;;); }; 0");
    run(&mut d, "click 5 600");
    d.browser.meanwhile.desk = Some(Rc::new(|_, _| {}));
    let start = Instant::now();
    run(&mut d, "key Ctrl+r");
    assert!(start.elapsed() > Duration::from_millis(50), "the page was asked");
    run(&mut d, &format!("open {base}/dalej"));
    assert!(d.browser.tab().url().ends_with("/dalej"));
    assert!(start.elapsed() < Duration::from_secs(15), "{:?}", start.elapsed());
    d.browser.meanwhile.desk = None;
}

/// Everything that a page can make by itself and use through an address.
const BLOBS: &str = "<!doctype html><style>body { margin: 0 } div { width: 100px; height: 100px }</style><div id=a></div><img id=b style='display:block'><canvas id=c width=100 height=100 hidden></canvas><script>
const out = [], url = (s, type) => URL.createObjectURL(new Blob([s], { type })), load = (e) => new Promise((ok) => { e.onload = () => ok('loaded'); e.onerror = () => ok('failed'); });
const x = c.getContext('2d'); x.fillStyle = '#0f0'; x.fillRect(0, 0, 100, 100);
c.toBlob(async (png) => {
  const u = URL.createObjectURL(png), l = document.createElement('link'), i = new Image, w = new Worker(url(`import('${url('export default 3', 'text/javascript')}').then((m) => postMessage(m.default), () => postMessage('failed'))`)), told = new Promise((ok) => { w.onmessage = (e) => ok(e.data); });
  a.style.background = `url(${u})`; b.src = u; out.push(await load(b));
  Object.assign(l, { rel: 'stylesheet', href: url('body { background: blue }', 'text/css') }); document.head.append(l); out.push(await load(l) + l.sheet.cssRules.length);
  i.src = u; await i.decode(); x.clearRect(0, 0, 100, 100); x.drawImage(i, 0, 0); out.push(x.getImageData(5, 5, 1, 1).data.join());
  const none = new Image; none.src = 'blob:null/none'; out.push(await load(none));
  const f = document.createElement('iframe'); f.src = url('<p>framed', 'text/html'); document.body.append(f); out.push(await load(f), f.contentDocument.body.textContent);
  out.push(await told); out.push((await import(url('export default 4', 'text/javascript'))).default);
});</script>";

/// A sticky header, a list with its own scrolling and places to go to.
const PLACES: &str = "<!doctype html><style>html { scroll-padding-top: 60px } body { margin: 0; height: 9000px }
#list { height: 200px; width: 300px; overflow: auto; margin-top: 1000px } #in { height: 40px; margin: 900px 0; width: 900px } #far { position: absolute; top: 5000px; scroll-margin-top: 15px }</style>
<a id=go href='%23far'>far</a> <a id=go2 href='#far'>far</a> <a id=go3 href='#in'>in</a><div id=list><div id=in></div></div><p id=far style='margin:0'>far</p>
<script>const at = () => [scrollY, list.scrollTop].map(Math.round).join()</script>";

/// A page with frames: the same site, another one (`localhost` instead of 127.0.0.1), an empty one, `srcdoc` and a sandbox.
const FRAMES: &str = "<!doctype html><title>Ramki</title><body style='margin:0'>
<iframe id=a name=ra src=/w-ramce style='border:0;position:absolute;left:0;top:0;width:300px;height:200px'></iframe>
<iframe id=b style='position:absolute;left:300px;top:0;width:300px;height:200px'></iframe>
<iframe id=c></iframe>
<iframe id=d srcdoc='<!doctype html><p id=p>srcdoc<script>parent.postMessage([location.href, document.baseURI, origin, parent.document.title], `*`)</script>'></iframe>
<iframe id=e sandbox=allow-scripts srcdoc='<script>let s; try { s = parent.document.title } catch (e) { s = e.name } parent.postMessage([origin, s], `*`)</script>'></iframe>
<iframe id=f sandbox srcdoc='<script>parent.postMessage(`zakazane`, `*`)</script>'></iframe>
<script>
const log = [], loads = [];
addEventListener('message', (e) => log.push([Array.from(frames).indexOf(e.source), e.origin, e.data]));
document.querySelectorAll('iframe').forEach((f) => f.addEventListener('load', () => loads.push(f.id)));
const pusta = c.contentDocument.readyState + c.contentDocument.URL + (c.contentDocument.body !== null);
b.src = location.href.replace('127.0.0.1', 'localhost').replace('ramki', 'w-ramce');
</script>";
const INNER: &str = "<!doctype html><title>Wewnątrz</title><body style='margin:0;background:#0000ff'><p id=p style='margin:0;height:900px'><input id=pole style='position:absolute;left:10px;top:10px;width:100px'>
<script>var stan = 7, klik = 0; onclick = (e) => { klik = [e.clientX, e.clientY].join(); };
parent.postMessage([top === parent, self !== top, frameElement && frameElement.id, document.referrer.length > 0, document.cookie], '*');
onmessage = (e) => e.source.postMessage('echo ' + e.data.a, '*');</script>";

/// Things to write in, and a log of what the page hears.
const EDITOR: &str = "<!doctype html><title>Editor</title><style>body { margin: 0; font: 20px/30px monospace } div[contenteditable] { width: 400px; outline: 0 } p { margin: 0 }</style>
<div id=plain contenteditable></div><div id=rich contenteditable><p>one two</p><p>three <b>four</b></p></div><div id=list contenteditable><ul><li>a</li></ul></div>
<script>const log = [];
for (const kind of ['beforeinput', 'input', 'paste', 'copy']) addEventListener(kind, (e) => log.push(kind[0] + ':' + (e.inputType ?? e.clipboardData.getData('text')) + (e.getTargetRanges ? e.getTargetRanges().length : '')));
const caret = () => { const s = getSelection(); return s.focusNode.nodeName + s.focusOffset; };
</script>";
/// Frames which try to write to the clipboard when clicked: from the same origin, from another one, and from another one with a permission.
const GUARD: &str = "<!doctype html><title>Guard</title><style>body { margin: 0 } iframe { position: absolute; top: 0; width: 100px; height: 100px; border: 0 }</style>
<iframe src='/writes?same' style='left:0'></iframe><iframe id=no style='left:100px'></iframe><iframe id=yes allow='clipboard-write' style='left:200px'></iframe>
<button id=free style='position:absolute;top:200px'>open</button>
<script>const log = []; let win;
addEventListener('message', (e) => log.push(e.data));
for (const f of [no, yes]) f.src = location.origin.replace('127.0.0.1', 'localhost') + '/writes?' + f.id;
free.onclick = () => { win = [open('/dalej'), open('/dalej')]; };
</script>";
const WRITES: &str = "<!doctype html><body style='margin:0;height:100px'><script>
const name = location.search.slice(1), tell = (what) => (v) => parent.postMessage(name + ' ' + what + ' ' + (v?.name ?? v ?? 'ok'), '*');
oncopy = (e) => { e.clipboardData.setData('text', name + '!'); e.preventDefault(); };
onclick = async () => {
  await navigator.clipboard.writeText(name).then(tell('write'), tell('write'));
  await navigator.clipboard.readText().then(tell('read'), tell('read'));
  tell('command')(document.execCommand('copy'));
  tell('state')((await navigator.permissions.query({ name: 'clipboard-write' })).state);
};</script>";

/// A page that signs in through other windows, and those windows.
const WINDOWS: &str = "<!doctype html><title>Windows</title><button id=near>near</button> <button id=far>far</button> <button id=two>two</button> <button id=lone>lone</button> <button id=apart>apart</button>
<form action=/pay method=post target=pay><input type=hidden name=sum value=5><button id=pay>pay</button></form>
<script>const log = [], other = location.origin.replace('127.0.0.1', 'localhost'); let w; sessionStorage.kept = 'yes';
const read = () => { try { return w.location.href.replace(location.origin, '') + ' ' + w.document.URL.length } catch (e) { return e.name } };
addEventListener('message', (e) => log.push([e.origin === other ? 'other' : e.origin === origin ? 'own' : e.origin, e.source === w, e.data].join(' ')));
addEventListener('storage', (e) => log.push(['storage', e.key, e.oldValue, e.newValue].join(' ')));
new BroadcastChannel('all').onmessage = (e) => log.push('channel ' + e.data);
near.onclick = () => { w = open('/window?near', 'near', 'popup'); };
far.onclick = () => { w = open('', 'far'); log.push(read()); setTimeout(() => { w.location = other + '/window?far'; }); };
two.onclick = () => { log.push([!!open('/window?1', 'a'), !!open('/window?2', 'b')].join()); };
lone.onclick = () => { w = open(other + '/window-alone', 'alone'); };
apart.onclick = () => { log.push('apart ' + open('/window?apart', '_blank', 'noopener')); };
pay.onclick = () => { w = open('about:blank', 'pay'); };
</script>";
const WINDOW: &str = "<!doctype html><title>Window</title><input id=first><input id=field autofocus value=abc><script>
const seen = () => { try { return opener.location.pathname } catch (e) { return e.name } }, state = [!!opener, name, sessionStorage.kept, opener && seen()].join();
onmessage = (e) => { document.title = 'heard ' + e.data + ' ' + (e.source === opener); };
const lead = () => { try { opener.location = '/zielona' } catch (e) { return e.name } };
opener?.postMessage('for nobody', 'https://example.com'); opener?.postMessage('ready', '*');
</script>";

/// A page with a sign-in window of its own and a foreign frame, which gets the clicks at the top left.
const HOSTESS: &str = "<!doctype html><title>Hostess</title><style>body { margin: 0 } iframe { position: absolute; left: 0; top: 0; width: 300px; height: 200px; border: 0 } #real { position: absolute; top: 300px }</style>
<iframe id=f></iframe><button id=real>real</button><script>const log = []; let w;
f.src = location.origin.replace('127.0.0.1', 'localhost') + location.search.slice(1);
addEventListener('message', (e) => log.push(e.data + (e.source === f.contentWindow ? '' : ' from a window')));
real.onclick = () => { w = open('/window?real', 'login'); };
</script>";
/// An advertisement that wants the sign-in window: the left half by a script, the right half by a form.
const THIEF: &str = "<!doctype html><style>body { margin: 0 } button { position: absolute; top: 0; width: 100px; height: 100px }</style>
<button id=a>a</button><form action=/false-form target=login><button style='left:150px'>b</button></form><script>a.onclick = () => { open('/false-script', 'login'); }</script>";
/// A sign-in button that sites put in a frame, and the window it opens.
const WIDGET: &str = "<!doctype html><style>body { margin: 0 } button { width: 200px; height: 100px }</style><button id=b>sign in</button><script>let w;
const tell = (s) => parent.postMessage(s, '*');
onmessage = (e) => { if (e.source === parent) tell('state ' + (w ? w.closed : 'none')); else tell('widget heard ' + e.data + ' ' + (e.source === w) + ' ' + (e.origin === origin)); };
b.onclick = () => { w = open('/answers', 'answers'); };
tell('at ' + location.search);
</script>";
const ANSWERS: &str = "<!doctype html><title>Answers</title><script>const seen = opener.location.pathname + opener.location.search; opener.postMessage('code', origin); opener.postMessage('not for you', origin.replace('localhost', '127.0.0.1'));</script>";
/// The same foreign frame twice, and what a channel brings to it.
const CHANNELS: &str = "<!doctype html><title>Channels</title><iframe id=one></iframe><iframe id=two></iframe><script>const log = [];
for (const f of [one, two]) f.src = 'http://' + location.search.slice(1) + '/channel';
addEventListener('message', (e) => log.push(e.data));
const say = (s) => one.contentWindow.postMessage(s, '*');
</script>";
const CHANNEL: &str = "<!doctype html><script>const c = new BroadcastChannel('id'); c.onmessage = (e) => parent.postMessage('heard ' + e.data, '*'); onmessage = (e) => c.postMessage(e.data); parent.postMessage('ready', '*');</script>";

/// A canvas with pictures from the same and from another site.
const CANVAS: &str = "<!doctype html><title>Płótno</title><body style='margin:0'>
<canvas id=c width=200 height=100 style='position:absolute;left:0;top:0;width:400px'></canvas><canvas id=e></canvas>
<script>
const x = c.getContext('2d'), wynik = [];
x.fillStyle = '#ff0000'; x.fillRect(0, 0, 200, 100);
const load = (src, name, cors) => { const i = new Image; i.src = src; if (cors) i.crossOrigin = ''; i.onload = () => {
  const t = document.createElement('canvas').getContext('2d'); t.drawImage(i, 0, 0, 10, 10);
  let r; try { r = [...t.getImageData(5, 5, 1, 1).data].join(); } catch (e) { r = e.name; }
  try { t.canvas.toDataURL(); } catch (e) { r += '+' + e.name; }
  wynik.push(name + ':' + r);
}; i.onerror = () => wynik.push(name + ':błąd'); };
load('/obraz/3', 'swój');
load(location.origin.replace('127.0.0.1', 'localhost') + '/obraz/4', 'obcy');
load(location.origin.replace('127.0.0.1', 'localhost') + '/obraz/5', 'obcy z cors', true);
c.onclick = (e) => { x.fillStyle = '#0000ff'; x.fillRect(e.offsetX / 2 - 10, e.offsetY / 2 - 10, 20, 20); };
</script>";

/// All the ways to download a file.
const FILES: &str = "<!doctype html><title>Pliki</title><body style='margin:0'>
<a id=serwer href=/raport>raport</a> <a id=typ href=/typ>typ</a> <a id=wlasny href=/dalej download='za\u{17c}\u{f3}\u{142}\u{107}.exe\u{202e}txt'>w\u{142}asny</a>
<a id=karta href=/raport target=_blank>karta</a> <a id=blob>blob</a> <a id=powolny href=/powolny>powolny</a> <a id=brak href=/brak download=brak.txt>brak</a>
<iframe id=ramka style='width:100px;height:50px'></iframe>
<script>blob.onclick = () => { blob.href = URL.createObjectURL(new Blob(['a,b\\n'], { type: 'text/csv' })); blob.download = 'dane'; setTimeout(() => URL.revokeObjectURL(blob.href)); };
const wiele = (n) => { for (let i = 0; i < n; i++) { const a = document.createElement('a'); a.href = '/typ'; a.download = 'x'; a.click(); } };</script>";

/// Fields filled in through popups. The second form is on a page that shows them itself and notes the events.
const PICKERS: &str = "<body style='margin:20px'><form action=/wynik method=post enctype=multipart/form-data><input type=file id=plik name=plik> <input type=file id=wiele name=wiele multiple accept='.txt'>
<input type=date id=dzien name=dzien min=2024-02-05><input type=week id=tydzien><input type=month id=miesiac><input type=datetime-local id=chwila value=2024-05-06T07:08><br>
<input type=range id=suwak name=suwak max=10 step=2 value=4 style='width:216px'><input type=color id=kolor name=kolor value=#ff0000><button id=wyslij>w</button></form>";
const PICKERS_LOG: &str = "<div id=ukryty style='display:none'><input type=file id=tajny></div><button id=przycisk>dodaj</button><script>
const log = []; for (const t of ['input', 'change']) addEventListener(t, (e) => log.push(t[0] + ':' + e.target.id + '=' + e.target.value));
przycisk.onclick = () => tajny.click();</script>";

/// The test server: its address and the list of requests it got, with their bodies.
fn server() -> (String, Arc<Mutex<Vec<String>>>) {
    server_at("127.0.0.1:0")
}

fn server_at(address: &str) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(address).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(s);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let (mut length, mut cookie, mut key) = (0, String::new(), String::new());
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = v.trim().parse().unwrap();
                        }
                        if let Some(v) = h.strip_prefix("Cookie:") {
                            cookie = v.trim().to_owned();
                        }
                        if let Some(v) = h.strip_prefix("Sec-WebSocket-Key:") {
                            key = v.trim().to_owned();
                        }
                    }
                    let mut body = vec![0; length];
                    r.read_exact(&mut body).unwrap();
                    let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
                    seen.lock().unwrap().push(format!("{} {}", line.trim().trim_end_matches(" HTTP/1.1"), String::from_utf8_lossy(&body)).trim().to_owned());
                    if path == "/line" {
                        return echo(r, &key, "");
                    }
                    if path == "/wolna" || path.starts_with("/slow/") {
                        std::thread::sleep(Duration::from_millis(400));
                    }
                    if let Some(ms) = path.strip_prefix("/nap/") {
                        std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
                    }
                    let html: Vec<u8> = match path.as_str() {
                        p if p.starts_with("/nap/") => "slept".into(),
                        "/modules" => "<!doctype html><title>modules</title><p>text<script>const x = new XMLHttpRequest, got = []; for (let i = 0; i < 3; i++) { x.open('GET', '/nap/600', false); try { x.send(); got.push(x.responseText) } catch (e) { got.push(e.name) } }</script>".into(),
                        p if p.starts_with("/obraz/") => picture(&p[7..]),
                        p if p.starts_with("/slow/") => picture(&p[6..]),
                        "/late" => late_picture("/slow/1", "/obraz/2").into(),
                        "/late-drawing" => late_picture("/icons.svg", "/slow/2").into(),
                        "/galeria" => {
                            let list: String = (0..40).map(|i| format!("<img src=/obraz/{i} style='display:block;width:300px;height:300px;margin-bottom:200px'>")).collect();
                            format!("<!doctype html><title>Galeria</title><style>body{{margin:0}}</style>{list}<img src=/obraz/zly width=9 height=9>").into()
                        }
                        "/" => PAGE.into(),
                        "/skrypty" => SCRIPTS.into(),
                        "/has" => HAS.into(),
                        "/ramki" => FRAMES.into(),
                        "/guard" | "/guard-closed" => GUARD.into(),
                        p if p.starts_with("/writes") => WRITES.into(),
                        "/icons" => format!("<!doctype html><style>body {{ margin: 0; color: #0f0 }} svg {{ position: absolute; top: 0; width: 50px; height: 50px }}</style><svg><use href='/icons.svg#a' /></svg><svg style='left:50px;color:#00f'><use href='/icons.svg#a' /></svg>\
                            <svg style='left:100px'><use href='//localhost:{port}/icons.svg#a' /></svg><img src=/icons.svg style='position:absolute;left:150px;top:0;width:50px;height:50px'>").into(),
                        "/icons.svg" => "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'><symbol id='a' viewBox='0 0 10 10'><path fill='currentColor' d='M0 0h10v10H0z'/></symbol><path fill='#f00' d='M0 0h10v10H0z'/></svg>".into(),
                        "/carousel" => {
                            let list: String = (0..6).map(|i| format!("<img loading=lazy src=/obraz/{i} style='flex:none;width:900px;height:300px'>")).collect();
                            format!("<!doctype html><body style='margin:0;overflow:hidden'><div style='overflow:hidden'><div id=belt style='display:flex'>{list}</div></div><script></script>").into()
                        }
                        "/deep/base" => "<!doctype html><head><base href=/><script type=module src=named></script></head><body><script></script>".into(),
                        "/sheet.css" => "body { color: rgb(1, 2, 3) } p { margin: 0 }".into(),
                        "/sheets" => format!("<!doctype html><link rel=stylesheet href=/sheet.css><link rel=stylesheet href=//localhost:{port}/sheet.css><link rel=stylesheet crossorigin href=//localhost:{port}/sheet.css?2><script>1</script>").into(),
                        "/named" => "window.got = 'yes'".into(),
                        "/editor" => EDITOR.into(),
                        "/plotno" => CANVAS.into(),
                        "/windows" => WINDOWS.into(),
                        p if p.starts_with("/hostess") => HOSTESS.into(),
                        "/thief" => THIEF.into(),
                        p if p.starts_with("/widget") => WIDGET.into(),
                        "/answers" => ANSWERS.into(),
                        "/plain" => "<!doctype html><p>No scripts here".into(),
                        p if p.starts_with("/channels") => CHANNELS.into(),
                        "/channel" => CHANNEL.into(),
                        p if p.starts_with("/window") => WINDOW.into(),
                        "/w-ramce" => INNER.into(),
                        "/statyczna" => "<!doctype html><title>Statyczna</title><body style='margin:0'><iframe src=/dluga style='border:0;position:absolute;left:50px;top:60px;width:200px;height:100px'></iframe>".into(),
                        "/dluga" => "<!doctype html><body style='margin:0;height:900px;background:linear-gradient(#f00 0 300px,#00f 300px)'><a href=/zielona style='position:absolute;top:310px;left:0;width:80px;height:40px'>dalej</a>".into(),
                        "/tall" => "<!doctype html><body style='margin:0;height:30000px'>".into(),
                        "/locked" => LOCKED.into(),
                        "/busy" => BUSY.into(),
                        "/layers" => LAYERS.into(),
                        "/places" => PLACES.into(),
                        "/pinned" => PINNED.into(),
                        "/target" => "<!doctype html><style>body { margin: 0; height: 3000px } #part { display: none; height: 5000px; position: absolute; top: 3000px } #part:target { display: block }</style><a id=go href='#part'>go</a><div id=part></div>".into(),
                        "/pick" => PICK.into(),
                        "/dusk" => "<!doctype html><style>body { margin: 0; background: #0f0 } @media (prefers-color-scheme: dark) { body { background: #00f } }</style>".into(),
                        "/blobs" => BLOBS.into(),
                        "/zielona" => "<!doctype html><body style='margin:0;background:#0f0'>".into(),
                        "/odeslij" => "<!doctype html><title>Pośrednia</title><script>location.href = '/dalej'</script>".into(),
                        "/pliki" => FILES.into(),
                        "/pola" => PICKERS.into(),
                        "/pola-js" => format!("{PICKERS}{PICKERS_LOG}").into(),
                        "/osadza" => format!("<iframe src=//localhost:{port}/kto?1></iframe><iframe id=druga></iframe><script>1</script>").into(),
                        p if p.starts_with("/kto") => {
                            seen.lock().unwrap().push(format!("{p} ma [{cookie}]"));
                            vec![]
                        }
                        "/raport" => vec![b'x'; 300_000],
                        "/dalej" => "<!doctype html><title>Dalej</title><p id=tu>Następna<p><a id=w href=/wolna>wolna</a> <a id=nowa href=/ target=_blank>nowa</a>".into(),
                        p => format!("<!doctype html><title>Wynik</title><p>{p}").into(),
                    };
                    if path == "/powolny" {
                        // Promises a lot, sends a little and waits until someone interrupts.
                        let w = r.get_mut();
                        let _ = w.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: 9000000\r\n\r\n");
                        while w.write_all(&[7; 1000]).is_ok() {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        return;
                    }
                    let kind = match path.as_str() {
                        "/typ" => "application/octet-stream",
                        p if p.starts_with("/sheet.css") => "text/css",
                        _ => "text/html; charset=utf-8",
                    };
                    let extra = match path.as_str() {
                        "/raport" => "Content-Disposition: attachment; filename=\"../../raport roczny.csv\"\r\n",
                        "/guard-closed" => "Permissions-Policy: camera=(), clipboard-write=()\r\n",
                        "/window-alone" => "Cross-Origin-Opener-Policy: same-origin\r\n",
                        "/ciastka" => "Set-Cookie: trwale=1; Max-Age=1000\r\nSet-Cookie: sesja=1\r\n",
                        _ => "",
                    };
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{extra}Content-Length: {}\r\n\r\n", html.len());
                    if r.get_mut().write_all(&[head.as_bytes(), &html].concat()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (base, log)
}

/// Agrees to a WebSocket, with `more` headers, and sends every message back, the goodbye too. All are short.
fn echo(mut r: BufReader<std::net::TcpStream>, key: &str, more: &str) {
    let accept = rf_net::encode64(&rf_net::crypto::sha("SHA-1", format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()).unwrap());
    let _ = r.get_mut().write_all(format!("HTTP/1.1 101 OK\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n{more}\r\n").as_bytes());
    let mut head = [0; 6];
    while r.read_exact(&mut head).is_ok() {
        let mut data = vec![0; (head[1] & 127) as usize];
        r.read_exact(&mut data).unwrap();
        data.iter_mut().zip(head[2..].iter().cycle()).for_each(|(b, m)| *b ^= m);
        let _ = r.get_mut().write_all(&[&[head[0], data.len() as u8], &data[..]].concat());
    }
}

/// A page that writes down the order in which a lazy picture, an ordinary one and the page itself have loaded.
fn late_picture(lazy: &str, plain: &str) -> String {
    format!("<!doctype html><script>const log = []; onload = () => log.push('page')</script>\
        <img loading=lazy src={lazy} width=50 height=50 onload=\"log.push('lazy')\"><img src={plain} width=50 height=50 onload=\"log.push('plain')\">")
}

/// A PNG picture of 600 by 600 whose colour comes from its number. Any other name gives a file cut in half.
fn picture(name: &str) -> Vec<u8> {
    let i: u8 = name.parse().unwrap_or(0);
    let mut out = Vec::new();
    image::RgbImage::from_pixel(600, 600, image::Rgb([i * 5, 100, 200])).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out.truncate(if name.parse::<u8>().is_ok() { out.len() } else { out.len() / 2 });
    out
}

fn open(path: &str) -> (Driver, String, Arc<Mutex<Vec<String>>>) {
    let (base, log) = server();
    let mut d = Driver::new((900.0, 700.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {base}{path}"));
    (d, base, log)
}

/// A separate folder for data and downloads. It goes away with the test.
struct Place(std::path::PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let p = Place(std::env::temp_dir().join(format!("rustafari-test-{name}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&p.0);
        for d in ["pobrane", "dom"] {
            std::fs::create_dir_all(p.0.join(d)).unwrap();
        }
        p
    }

    fn driver(&self) -> Driver {
        let dirs = Dirs { data: Some(self.0.join("dane")), downloads: Some(self.0.join("pobrane")), home: self.0.join("dom") };
        Driver::new((900.0, 700.0), 1.0, dirs)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(d: &mut Driver, lines: &str) -> String {
    lines.lines().map(|l| d.run(l).unwrap_or_else(|e| panic!("{l}: {e}"))).last().unwrap_or_default()
}

fn url(d: &Driver) -> String {
    d.browser.page().unwrap().url.to_string()
}

#[test]
fn a_get_form_and_back() {
    let (mut d, base, _) = open("/");
    run(&mut d, "click #imie\ntype Łukasz ż\nkey Tab\ntype a&b\nclick #lz\nclick #r2\nclick #lista\nkey Down\nkey Enter\nclick #opis\ntype x\nkey Enter\ntype y\nclick #wyslij\nwait");
    assert_eq!(url(&d), format!("{base}/wynik?imie=%C5%81ukasz+%C5%BC&haslo=a%26b&zgoda=on&kolor=zielony&miasto=waw&opis=x%0D%0Ay&przycisk=ok"));
    run(&mut d, "key Alt+Left\nwait");
    assert_eq!(url(&d), format!("{base}/"));
    run(&mut d, "key Alt+Right\nwait");
    assert!(url(&d).starts_with(&format!("{base}/wynik?")));
}

/// Fast fingers don't wait for the picture of a new tab.
#[test]
fn typing_before_the_first_frame_of_a_tab() {
    let (mut d, _, _) = open("/zielona");
    d.browser.mods.ctrl = true;
    d.browser.key(rf_engine::Key::Text("t".into()));
    d.browser.mods.ctrl = false;
    d.browser.key(rf_engine::Key::Text("r".into()));
    d.browser.key(rf_engine::Key::Text("s".into()));
    d.draw();
    assert_eq!(d.browser.field().unwrap().page.text_in("field"), "rs");
    d.browser.new_tab(None, true);
    d.browser.paste(rf_engine::Load::plain("clip"));
    d.draw();
    assert_eq!(d.browser.field().unwrap().page.text_in("field"), "clip");
}

/// A page without a title goes by its address, and typing that address offers it once.
#[test]
fn a_page_without_a_title() {
    let (mut d, base, _) = open("/kto");
    let address = base.split_once("://").unwrap().1.to_owned() + "/kto";
    assert_eq!(d.browser.tabs[0].title(), address);
    run(&mut d, &format!("key Ctrl+t\ntype {address}"));
    let Some(crate::popup::Kind::Hints(list)) = d.browser.popup.as_ref().map(|p| &p.kind) else { panic!("no suggestions") };
    assert_eq!(list.iter().filter(|h| h.tab.is_none()).count(), 1);
}

/// Links opened in the background stand in the order they were opened, and the address of a link goes when the link does.
#[test]
fn links_opened_one_by_one() {
    let (mut d, base, _) = open("/zielona");
    run(&mut d, &format!("open data:text/html,<a id=a href='{base}/dalej'>one</a><br><a id=b href='{base}/tall'>two</a><br><a id=c href='{base}/typ2'>three</a><p style='height: 3000px'>end\nmiddle #a\nmiddle #b\nmiddle #c\nwait"));
    let order: Vec<String> = d.browser.tabs[1..].iter().map(|t| t.title() + &t.url()).collect();
    assert!(order[0].contains("/dalej") && order[1].contains("/tall") && order[2].contains("/typ2"), "{order:?}");
    run(&mut d, "move #b");
    assert!(d.browser.shows_link());
    run(&mut d, "wheel 400");
    assert!(!d.browser.shows_link());
}

#[test]
fn enter_sends_and_reset_clears() {
    let (mut d, base, _) = open("/");
    run(&mut d, "click #imie\ntype A\nclick #lz\nclick #czysc");
    assert_eq!(d.browser.page().unwrap().text_in("imie"), "");
    run(&mut d, "click #imie\ntype B\nkey Enter\nwait");
    assert_eq!(url(&d), format!("{base}/wynik?imie=B&haslo=&kolor=czerwony&miasto=krk&opis=&przycisk=ok"));
}

#[test]
fn a_required_field_and_forbidden_targets() {
    let (mut d, base, log) = open("/");
    run(&mut d, "click #pwyslij");
    assert!(run(&mut d, "state").contains("tresc=\"\""), "fokus przechodzi do pustego pola");
    run(&mut d, "click #zly\nclick #plik\nwait");
    assert_eq!(url(&d), format!("{base}/"));
    assert!(log.lock().unwrap().iter().all(|l| l == "GET /" || l == "GET /favicon.ico"));
}

#[test]
fn a_post_form_is_sent_once() {
    let (mut d, _, log) = open("/");
    run(&mut d, "click #tresc\ntype a b\nclick #pwyslij\nwait\nkey F5\nwait\nkey Alt+Left\nwait\nkey Alt+Right\nwait");
    let log = log.lock().unwrap();
    let sent: Vec<_> = log.iter().filter(|l| l.starts_with("POST")).collect();
    assert!(sent.len() == 1 && sent[0].contains("tresc=a+b"), "{log:?}");
}

#[test]
fn state_shows_in_the_picture() {
    let (mut d, _, _) = open("/");
    let at = d.browser.locate("zgoda").unwrap();
    let radio = d.browser.locate("r2").unwrap();
    let button = d.browser.locate("guzik").map(|(x, y)| (x - 40.0, y)).unwrap();
    let before = (d.pixel(at), d.pixel(radio), d.pixel(button));
    run(&mut d, "click #zgoda\nclick #r2\nmove #guzik");
    assert_ne!(d.pixel(at), before.0, "the ticked checkbox");
    assert_ne!(d.pixel(radio), before.1, "zaznaczona opcja");
    assert_eq!((before.2, d.pixel(button)), (0xDDDDEE, 0x333355), ":hover");
    // An SVG drawing takes its colour from the link it is in.
    let icon = d.browser.locate("rys").unwrap();
    assert_eq!(d.pixel(icon), 0x0000FF);
    run(&mut d, "move #rys");
    assert_eq!(d.pixel(icon), 0x00AA00);
    // `:hover` can change the layout too: a menu opens under the mouse and closes when it leaves.
    let box_y = d.browser.locate("pudlo").unwrap().1;
    run(&mut d, "move #menu");
    assert!(d.browser.locate("pudlo").unwrap().1 > box_y + 20.0);
    run(&mut d, "move #tekst");
    assert_eq!(d.browser.locate("pudlo").unwrap().1, box_y);
}

#[test]
fn selection_and_the_clipboard() {
    let (mut d, _, _) = open("/");
    run(&mut d, "dblclick #gruby\nkey Ctrl+c");
    assert_eq!(d.clipboard, "gęślą");
    run(&mut d, "tripleclick #gruby\nkey Ctrl+c");
    assert_eq!(d.clipboard, "Zażółć gęślą jaźń, a potem idź na następną stronę albo na dół.");
    run(&mut d, "click #imie\nkey Ctrl+v\nkey Shift+Home\nkey Ctrl+x");
    assert_eq!(d.browser.page().unwrap().text_in("imie"), "");
    assert!(d.clipboard.starts_with("Zażółć"));
    // A password can't be copied.
    run(&mut d, "click #haslo\ntype sekret\nkey Ctrl+a\nkey Ctrl+c");
    assert!(d.clipboard.starts_with("Zażółć"));
}

#[test]
fn tabs() {
    let (mut d, base, _) = open("/");
    run(&mut d, "middle #dalej\nwait");
    assert_eq!((d.browser.tabs.len(), d.browser.at), (2, 0), "the tab opens in the background");
    run(&mut d, "sleep\nkey Ctrl+Tab\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"));
    run(&mut d, "click #nowa\nwait");
    assert_eq!((d.browser.tabs.len(), d.browser.at), (3, 2), "target=_blank opens in front");
    run(&mut d, "key Ctrl+w\nkey Ctrl+w");
    assert_eq!((d.browser.tabs.len(), url(&d)), (1, format!("{base}/")));
    run(&mut d, "key Ctrl+t");
    assert_eq!(d.browser.focus, Focus::Field);
    run(&mut d, "key Ctrl+w\nkey Ctrl+w");
    assert!(d.browser.quit);
}

#[test]
fn a_sleeping_tab_returns_the_same() {
    let (mut d, _, _) = open("/");
    run(&mut d, "click #imie\ntype abc\nclick #zgoda\nmove 5 300\nwheel 100 5 300");
    let before = d.px.clone();
    run(&mut d, "key Ctrl+t\nsleep\nkey Ctrl+w\nmove 5 300");
    assert!(before == d.px, "the picture is different after waking");
}

#[test]
fn the_address_does_not_run_ahead_of_the_page() {
    let (mut d, base, _) = open("/dalej");
    d.run("click #w").unwrap();
    assert!(d.run("state").unwrap().contains("/dalej |"), "the old page must not show under the new address");
    run(&mut d, "wait");
    assert_eq!(url(&d), format!("{base}/wolna"));
}

#[test]
fn scrolling_and_sticking() {
    let (mut d, _, _) = open("/");
    let y = d.browser.locate("gora").unwrap().1;
    run(&mut d, "wheel 200 450 300");
    assert_eq!(d.browser.page().unwrap().scroll_y(), 200.0);
    assert!(d.browser.locate("gora").unwrap().1 < y, "the bar reaches the edge");
    let stuck = d.browser.locate("gora");
    run(&mut d, "wheel 100");
    assert_eq!(d.browser.locate("gora"), stuck, "and stays there");
    run(&mut d, "key Home");
    let (x, y) = d.browser.locate("pudlo").unwrap();
    assert!(d.browser.locate("ostatni").unwrap().1 > y + 50.0);
    run(&mut d, &format!("wheel 1000 {x} {y}"));
    assert_eq!(d.browser.page().unwrap().scroll_y(), 0.0, "the box scrolls first");
    assert!(d.browser.locate("ostatni").unwrap().1 < y + 45.0);
    // The window's scrollbar dragged to the very bottom.
    run(&mut d, "drag 894 60 894 699");
    assert!(d.browser.locate("dol").is_some());
}

#[test]
fn find_and_zoom() {
    let (mut d, _, _) = open("/");
    run(&mut d, "key Ctrl+f\ntype GĘŚLĄ jaźń");
    assert!(run(&mut d, "state").contains("found (1, 1)"), "dopasowanie przechodzi przez <b>");
    run(&mut d, "key Ctrl+a\ntype gęślą\nkey Enter");
    assert!(run(&mut d, "state").contains("found (2, 2)"));
    assert!(d.browser.locate("dol").is_some(), "the page scrolled to the result");
    run(&mut d, "key Escape\nkey Home\nkey Ctrl++\nkey Ctrl++\nkey Ctrl++");
    assert!(run(&mut d, "state").contains("zoom 1.5"));
    run(&mut d, "click #zgoda");
    assert!(run(&mut d, "state").contains("focus Page zgoda"), "the mouse hits after zooming too");
}

#[test]
fn the_address_bar() {
    let (mut d, base, _) = open("/");
    run(&mut d, &format!("click #field\ntype {base}/dalej\nkey Enter\nwait"));
    assert_eq!(url(&d), format!("{base}/dalej"));
    run(&mut d, "key Ctrl+l\ntype zapomniane\nkey Escape\nkey Ctrl+l\nkey Ctrl+c");
    assert_eq!(d.clipboard, format!("{base}/dalej"));
}

#[test]
fn pictures_have_pixels_only_near_the_window() {
    /// A picture of 300 by 300 pixels.
    const ONE: usize = 300 * 300 * 4;
    let (mut d, _, _) = open("/galeria");
    let color = |i: u32| i * 5 << 16 | 100 << 8 | 200;
    let near = |d: &Driver| d.browser.page().unwrap().decoded();
    assert_eq!(d.pixel((150.0, 200.0)), color(0));
    // The window and one window further down, and at most one more on the way: five pictures at most, shrunk to their size on the screen.
    assert!((ONE..=5 * ONE).contains(&near(&d)), "{}", near(&d));
    // After a jump to any place already the first frame is complete.
    let top = d.browser.top();
    for i in [39, 20, 0, 31] {
        d.browser.page_mut().unwrap().scroll_to((0.0, i as f32 * 500.0));
        run(&mut d, "move 600 300");
        assert_eq!(d.pixel((150.0, top + 150.0)), color(i), "picture {i}");
        assert!(near(&d) <= 7 * ONE, "{}", near(&d));
    }
    // A zoomed page gets more detail from the file.
    let before = near(&d);
    run(&mut d, "key Ctrl++\nkey Ctrl++\nkey Ctrl++\nkey Ctrl++\nkey Ctrl++\nkey Ctrl++");
    assert!(near(&d) >= 4 * ONE && near(&d) > before / 2, "{}", near(&d));
}

/// Elements that stand still in the window, one that only looks like it, and a layer in a box with its own scrolling.
const LAYERS: &str = "<!doctype html><body style='height:5000px;margin:0'><style>i { display: block; width: 9px; height: 9px }</style>
<div style='position:fixed;top:5px'><i id=a></i></div><i id=b style='position:fixed;top:6px;visibility:hidden'></i>
<div style='transform:translate(0,10px)'><i id=c style='position:fixed;top:7px'></i></div>
<div id=port style='position:absolute;top:800px;overflow:auto;width:99px;height:99px'><div style='height:900px'><i id=e style='opacity:.5'></i></div></div><script></script>";

/// A page whose script takes long and watches what happens around it.
const BUSY: &str = "<!doctype html><title>busy</title><body style='margin:0;height:9000px'><button id=b style='width:200px;height:100px'>b</button><script>
let clicks = 0, wheels = 0, places = new Set, during; b.onclick = () => clicks++;
const long = (ms) => { const end = performance.now() + ms; places.clear(); while (performance.now() < end) places.add(scrollY + b.getBoundingClientRect().y); during = clicks; return [...places].join() }</script>";

/// Runs `code`, and `reader` once while it is running.
fn during(d: &mut Driver, code: &str, reader: impl Fn(&mut Browser) + 'static) -> String {
    let (done, waiting) = (Rc::new(Cell::new(false)), d.browser.meanwhile.waiting.clone());
    let (seen, more) = (done.clone(), waiting.clone());
    waiting.store(true, Ordering::Relaxed);
    d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
        // The scripts here lay the page out too, and what the reader does in the tests is more than scrolling.
        if b.glancing() {
            return;
        }
        more.store(false, Ordering::Relaxed);
        assert!(b.in_script());
        reader(b);
        seen.set(true);
    }));
    let out = d.browser.eval(code).unwrap_or_else(|e| e);
    d.browser.meanwhile.desk = None;
    assert!(done.get(), "nobody asked");
    out
}

#[test]
fn the_reader_scrolls_while_a_script_runs() {
    let (mut d, _, _) = open("/busy");
    run(&mut d, "move 400 400");
    let before = d.pixel((100.0, d.browser.top() + 50.0));
    let shown = Rc::new(Cell::new((0.0, 0)));
    let out = shown.clone();
    let places = during(&mut d, "long(60)", move |b| {
        b.wheel(0.0, 500.0, true);
        let (w, h) = b.pixels();
        let mut px = vec![0; w * h];
        b.draw(&mut px, 0);
        out.set((b.page().unwrap().scroll_y(), px[(b.top() as usize + 50) * w + 100] & 0x00FF_FFFF));
    });
    assert_eq!(places, "0", "the script sees a page that stands still");
    assert_eq!(shown.get().0, 500.0);
    assert_ne!(shown.get().1, before, "and the reader one that moves");
    assert_eq!(js(&mut d, "[scrollY, b.getBoundingClientRect().y].join()"), "500,-500", "afterwards both see the same");
    // What the reader has scrolled is added to the place the script chose.
    during(&mut d, "long(30); scrollTo(0, 70)", |b| b.wheel(0.0, 300.0, true));
    assert_eq!(js(&mut d, "scrollY"), "370");
    // A page that listens for the wheel and takes long holds up nothing but itself.
    js(&mut d, "addEventListener('wheel', () => { wheels++; long(60) }, { passive: true }); wheels = 0");
    let (shown, waiting) = (Rc::new(Cell::new(0.0)), d.browser.meanwhile.waiting.clone());
    let out = shown.clone();
    waiting.store(true, Ordering::Relaxed);
    d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
        if !b.glancing() && waiting.swap(false, Ordering::Relaxed) {
            b.wheel(0.0, 200.0, true);
            out.set(b.page().unwrap().scroll_y());
        }
    }));
    d.browser.wheel(0.0, 100.0, true);
    assert_eq!((d.browser.page().unwrap().scroll_y(), shown.get()), (470.0, 0.0), "the page moves before anybody asks it");
    d.browser.tick(Instant::now());
    d.browser.meanwhile.desk = None;
    assert_eq!(shown.get(), 670.0, "the second movement is on the screen while the page thinks about the first");
    assert_eq!(js(&mut d, "[scrollY, wheels].join()"), "670,2", "and it hears about the second one too");
}

/// A script that stops for its server: nothing of the page runs meanwhile, and the reader goes on.
#[test]
fn a_script_waits_for_its_server() {
    let (mut d, base, _) = open("/busy");
    run(&mut d, "move 400 400");
    js(&mut d, "log = []; ask = (u, prepare = () => 0) => { const x = new XMLHttpRequest; x.open('GET', u, false); prepare(x); x.send(); return x }; name_of = (f) => { try { return f() } catch (e) { return e.name } }; 0");
    let told = during(
        &mut d,
        "setTimeout(() => log.push('timer')); Promise.resolve().then(() => log.push('promise')); fetch('/nap/1').then(() => log.push('fetch'));
        const x = ask('/nap/300', (x) => { for (const k of ['readystatechange', 'loadstart', 'progress', 'load', 'loadend']) x.addEventListener(k, () => log.push(k + x.readyState)); });
        log.push('end'); [x.status, x.responseText, scrollY, ...log].join()",
        |b| b.wheel(0.0, 500.0, true),
    );
    assert_eq!(told, "200,slept,0,readystatechange4,load4,loadend4,end");
    run(&mut d, "wait");
    assert_eq!(js(&mut d, "[scrollY, log.slice(4).sort()].join()"), "500,fetch,promise,timer");
    // What Chrome refuses is refused here too.
    assert_eq!(js(&mut d, "[() => ask('/nap/1', (x) => { x.timeout = 5 }), () => ask('/nap/1', (x) => { x.responseType = 'json' }), () => ask('http://127.0.0.1:1/').status, () => ask('ftp://a/').status, () => ask('data:,abc').responseText].map(name_of).join()"), "InvalidAccessError,InvalidAccessError,NetworkError,NetworkError,abc");
    // One request may begin in the events of another.
    assert_eq!(js(&mut d, "let inner; const y = ask('/nap/1', (x) => { x.onload = () => { inner = ask('/nap/2').responseText } }); [y.responseText, inner].join()"), "slept,slept");
    // Closing the page, or going elsewhere, doesn't wait for the server.
    let start = Instant::now();
    let left = during(&mut d, "name_of(() => ask('/nap/9000').status)", |b| b.reload());
    assert_eq!(left, "NetworkError");
    run(&mut d, "wait");
    assert_eq!(js(&mut d, "typeof ask"), "undefined", "the page has been loaded again");
    // Nor does a goodbye.
    js(&mut d, "onpagehide = () => { const x = new XMLHttpRequest; x.open('GET', '/nap/9000', false); x.send() }; 0");
    run(&mut d, &format!("open {base}/dalej\nwait"));
    assert!(d.browser.tab().url().ends_with("/dalej"));
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
}

/// A server that never answers holds a script for half a minute altogether.
#[test]
fn waiting_for_a_server_has_an_end() {
    let (mut d, _, _) = open("/busy");
    let start = Instant::now();
    let told = js(&mut d, "[1, 2, 3].map(() => { try { const x = new XMLHttpRequest; x.open('GET', '/nap/60000', false); x.send(); return x.status } catch (e) { return e.name } }).join()");
    assert_eq!(told, "NetworkError,NetworkError,NetworkError");
    assert!((29..45).contains(&start.elapsed().as_secs()), "{:?}", start.elapsed());
    assert_eq!(js(&mut d, "1 + 1"), "2", "the page lives on");
}

/// All tabs share a thread, so a page that nobody looks at must not hold up the one being read. The server here never answers.
/// Both hidden tabs ask for as long as they can, and then one of them asks politely.
#[test]
fn a_hidden_page_waits_for_a_second() {
    let (mut d, base, _) = open("/busy");
    d.browser.meanwhile.desk = Some(Rc::new(|_, _| {}));
    let greedy = "ask = (u) => { const x = new XMLHttpRequest, t = performance.now(); x.open('GET', u, false); let r; try { x.send(); r = x.responseText } catch (e) { r = e.name } asked.push([r, performance.now() - t]); return r }; asked = []; again = setInterval(() => { for (let i = 0; i < 20; i++) ask('/nap/60000') }, 10); 0";
    let watched = "last = performance.now(); gaps = []; setInterval(() => { const t = performance.now(); gaps.push(t - last); last = t }, 10); 0";
    for _ in 0..2 {
        run(&mut d, &format!("open {base}/busy"));
        // The timer begins after the tab is hidden.
        js(&mut d, &format!("setTimeout(() => {{ {greedy} }}, 300); 0"));
        d.browser.new_tab(None, true);
    }
    run(&mut d, &format!("open {base}/busy"));
    js(&mut d, watched);
    run(&mut d, "watch 8");
    let still: f32 = js(&mut d, "gaps.filter((g) => g > 60).reduce((a, b) => a + b, 0)").parse().unwrap();
    let longest: f32 = js(&mut d, "Math.max(...gaps)").parse().unwrap();
    println!("the timer in front stood still for {still} ms, at most {longest} ms at once");
    assert!(longest > 500.0, "nobody waited: {longest}");
    assert!(longest < 1500.0 && still < 2600.0, "{longest} {still}");
    // A page in front has all its patience at once, and a polite one gets an answer in the background later.
    d.browser.switch(0);
    assert_eq!(js(&mut d, "clearInterval(again); ask('/nap/1500')"), "slept");
    js(&mut d, "asked = []; setTimeout(() => ask('/nap/20'), 11500); 0");
    d.browser.switch(2);
    run(&mut d, "watch 13");
    d.browser.switch(0);
    assert_eq!(js(&mut d, "asked[0][0]"), "slept");
}

/// A page opened in the background needs more synchronous requests than it gets there. The reader finds it whole all the same,
/// and one that the reader has seen is never loaded again behind their back.
#[test]
fn a_page_starved_in_the_background_loads_again() {
    let (mut d, base, log) = open("/busy");
    d.browser.meanwhile.desk = Some(Rc::new(|_, _| {}));
    d.browser.new_tab(Some(rf_engine::Request::from(rf_net::Url::parse(&format!("{base}/modules")).unwrap())), false);
    run(&mut d, "watch 3");
    let loads = || log.lock().unwrap().iter().filter(|l| *l == "GET /modules").count();
    assert_eq!(loads(), 1);
    d.browser.switch(1);
    run(&mut d, "wait");
    assert_eq!((js(&mut d, "got.join()"), loads()), ("slept,slept,slept".into(), 2));
    js(&mut d, "setTimeout(() => { for (let i = 0; i < 3; i++) { x.open('GET', '/nap/600', false); try { x.send() } catch (e) { got.push(e.name) } } }, 300); 0");
    d.browser.switch(0);
    run(&mut d, "watch 3");
    d.browser.switch(1);
    run(&mut d, "watch 0.3");
    assert_eq!(js(&mut d, "got.includes('NetworkError')"), "true");
    assert_eq!(loads(), 2);
    // The answer to a form can't be asked for again: the same address without the form is another page.
    let form = rf_engine::Request { method: "POST".into(), ..rf_net::Url::parse(&format!("{base}/modules")).unwrap().into() };
    d.browser.new_tab(Some(form), false);
    run(&mut d, "watch 3");
    d.browser.switch(2);
    run(&mut d, "wait");
    assert_eq!(js(&mut d, "got.includes('NetworkError')"), "true");
    assert_eq!(loads(), 2);
}

/// Answers that came during a long task are heard before a timer set at its end, even if hearing each of them takes long.
#[test]
fn what_came_first_is_heard_first() {
    let (mut d, _, _) = open("/busy");
    js(&mut d, "out = []; hold = (ms) => { const t = performance.now(); while (performance.now() - t < ms); }; \
        ask = (i) => { const x = new XMLHttpRequest; x.open('GET', '/nap/' + i); x.onload = () => { hold(60); out.push(i) }; x.send() }; \
        setTimeout(() => { for (let i = 1; i < 7; i++) ask(i); hold(700); setTimeout(() => out.push('timer'), 100) }, 0); 0");
    until(&mut d, "out.length == 7");
    assert_eq!(js(&mut d, "out.at(-1)"), "timer");
}

/// The reader goes elsewhere while a page waits: to another tab, to a new one, or behind another window. A frame of another
/// origin follows the page around it.
#[test]
fn a_wait_ends_soon_after_the_reader_goes_away() {
    let ways: [fn(&mut Browser); 3] = [|b| b.switch(1), |b| b.new_tab(None, true), |b| b.cover(true)];
    for (i, away) in ways.into_iter().enumerate() {
        for framed in [false, true] {
            // Every thread has patience of its own, and here one test would use up that of the next.
            std::thread::spawn(move || {
                let (mut d, base, _) = open("/busy");
                d.browser.new_tab(None, false);
                let ask = format!("const x = new XMLHttpRequest; x.open('GET', '{base}/nap/60000', false); try {{ x.send() }} catch (e) {{ told = e.name }}");
                js(&mut d, "out = []; told = ''; onmessage = (e) => { if (e.data == 'ready') ready = 1; else told = e.data }; ready = 0; 0");
                if framed {
                    js(&mut d, &format!("const f = document.createElement('iframe'); f.sandbox = 'allow-scripts'; f.srcdoc = `<script>let told; onmessage = () => {{ {ask}; parent.postMessage(told + origin, '*') }}; parent.postMessage('ready', '*')</script>`; document.body.prepend(f); 0"));
                    until(&mut d, "ready");
                    js(&mut d, "setTimeout(() => document.querySelector('iframe').contentWindow.postMessage(1, '*'), 50); 0");
                } else {
                    js(&mut d, &format!("setTimeout(() => {{ {ask} }}, 50); 0"));
                }
                let (left, waiting) = (Rc::new(Cell::new(None)), d.browser.meanwhile.waiting.clone());
                let (at, start) = (left.clone(), Instant::now());
                waiting.store(true, Ordering::Relaxed);
                d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
                    if !b.glancing() && b.in_script() && start.elapsed() > Duration::from_millis(1500) && at.get().is_none() {
                        at.set(Some(Instant::now()));
                        away(b);
                    }
                }));
                while left.get().is_none() {
                    assert!(start.elapsed() < Duration::from_secs(20), "nobody waited");
                    d.browser.tick(Instant::now());
                }
                let after = left.get().unwrap().elapsed();
                println!("way {i}, frame {framed}: the wait went on for {after:?}");
                assert!((900..1500).contains(&after.as_millis()), "{after:?}");
                d.browser.cover(false);
                d.browser.switch(0);
                d.browser.meanwhile.desk = None;
                until(&mut d, "told");
                assert_eq!(js(&mut d, "told"), if framed { "NetworkErrornull" } else { "NetworkError" });
            })
            .join()
            .unwrap();
        }
    }
}

/// A layout asked for by a script is one long piece of work, and the page still moves under the reader's fingers.
#[test]
fn the_reader_scrolls_during_a_layout() {
    let (mut d, base, _) = open("/busy");
    let fill = format!("b.insertAdjacentHTML('afterend', '<div id=box style=\"position:absolute;left:0;top:200px;width:300px;height:300px;overflow:auto\"><p style=\"height:900px\">in</div><iframe src={base}/zielona style=\"position:absolute;left:400px;top:100px;border:0\"></iframe>' + '<p>word <b>bold</b>'.repeat(3000)); const again = () => {{ document.body.style.fontSize = 10 + again.n++ % 5 + 'px'; return b.offsetHeight }}; again.n = 0; 1");
    js(&mut d, &fill);
    run(&mut d, "wait");
    let green = |px: &[u32], w: usize, x: usize| px.iter().skip(x).step_by(w).filter(|&&c| c & 0x00FF_FFFF == 0x0000_FF00).count();
    // The mouse is over the page, then over an area that scrolls by itself, then over the frame, which has nowhere to scroll.
    for (at, inside, key) in [((700.0, 400.0), false, false), ((100.0, 300.0), true, false), ((450.0, 200.0), false, false), ((700.0, 400.0), false, true)] {
        run(&mut d, &format!("js scrollTo(0, 0)\nmove {} {}", at.0, at.1));
        let seen = Rc::new(RefCell::new((0, 0, vec![])));
        let (out, waiting) = (seen.clone(), d.browser.meanwhile.waiting.clone());
        waiting.store(true, Ordering::Relaxed);
        d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
            if !b.glancing() {
                return;
            }
            let (layouts, frames, rows) = &mut *out.borrow_mut();
            *layouts += 1;
            assert!(b.can_glance());
            if *layouts % 8 != 0 {
                return;
            }
            if key {
                assert!(b.can_glance_key(&rf_engine::Key::Down) && !b.can_glance_key(&rf_engine::Key::Text("F5".into())));
                // Once, so that the frame stays in the window.
                if *layouts == 8 {
                    b.key(rf_engine::Key::Down);
                }
            } else if *frames < 20 {
                // A slow build stops here so often that the frame would leave the window.
                b.wheel(0.0, 2.0, *layouts % 16 != 0);
            }
            let (w, h) = b.pixels();
            let mut px = vec![0; w * h];
            b.draw(&mut px, 0);
            *frames += 1;
            rows.push((b.page().unwrap().scroll_y(), green(&px, w, 450)));
        }));
        let told = js(&mut d, "again(); again(); scrollY");
        d.browser.meanwhile.desk = None;
        let (stops, frames, rows) = &*seen.borrow();
        assert_eq!(told, "0", "the script sees a page that stands still");
        assert!(*stops > 100, "{stops}");
        assert!(*frames > 0);
        if inside {
            assert!(rows.iter().all(|r| r.0 == 0.0), "only the area moves: {rows:?}");
            let y = js(&mut d, "box.scrollTop").parse::<f32>().unwrap();
            assert!(y > 20.0, "{y}");
            js(&mut d, "box.scrollTop = 0");
        } else {
            assert!(rows.is_sorted_by(|a, b| a.0 <= b.0) && rows.last().unwrap().0 > 20.0, "{rows:?}");
            // The frame leaves the window with the page and never goes missing.
            assert!(rows.iter().all(|r| r.1 >= 100 && r.1 <= 150), "{rows:?}");
            let y = js(&mut d, "scrollY").parse::<f32>().unwrap();
            assert!(y >= rows.last().unwrap().0 - 1.0, "a glide goes on after the layout: {y} {rows:?}");
        }
        run(&mut d, "wait");
        let after = d.px.clone();
        js(&mut d, "again.n--; again(); document.body.style.zoom = 2; b.offsetHeight; document.body.style.zoom = ''; 1");
        assert!(d.px == after, "the picture is the same as after a layout that nobody interrupted");
    }
}

/// The reader doesn't wait for the second of two layouts either, nor for a chain of short ones.
#[test]
fn layouts_in_a_row_let_the_reader_in() {
    let (mut d, ..) = open("/busy");
    js(&mut d, "b.insertAdjacentHTML('afterend', '<p>word <b>bold</b>'.repeat(3000)); let n = 0; const small = () => { b.style.height = 100 + ++n % 7 + 'px'; return b.offsetHeight }; 1");
    run(&mut d, "wait");
    // How many times somebody asked during a layout and between two layouts.
    let count = |d: &mut Driver, code: &str| {
        let seen = Rc::new(Cell::new((0, 0)));
        let (out, waiting) = (seen.clone(), d.browser.meanwhile.waiting.clone());
        waiting.store(true, Ordering::Relaxed);
        d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
            let (within, between) = out.get();
            out.set(if b.glancing() { (within + 1, between) } else { (within, between + 1) });
        }));
        js(d, code);
        d.browser.meanwhile.desk = None;
        seen.get()
    };
    // The first layout makes no commands, because nobody paints it, and the second one computes all styles.
    let (within, _) = count(&mut d, "small(); document.head.insertAdjacentHTML('beforeend', '<style>p { color: red }</style>'); b.offsetHeight");
    assert!(within > 50, "{within}");
    let (_, between) = count(&mut d, "for (let i = 0; i < 30; i++) small(); 1");
    assert!(between >= 25, "{between}");
}

/// A frame or an area that comes under the mouse doesn't take the wheel away from a page that is already scrolling.
#[test]
fn the_wheel_stays_with_the_page() {
    for smooth in [true, false] {
        let (mut d, base, _) = open("/busy");
        let area = "<div id=box style='position:absolute;left:600px;top:200px;width:200px;height:400px;overflow:auto'><p style='height:3000px'>in</div>";
        js(&mut d, &format!("b.insertAdjacentHTML('afterend', `{area}<iframe id=f src={base}/dluga style='position:absolute;left:300px;top:200px;width:200px;height:400px;border:0'></iframe>`); 1"));
        run(&mut d, "wait");
        for (x, inside) in [(400.0, "f.contentWindow.scrollY"), (700.0, "box.scrollTop")] {
            js(&mut d, "scrollTo(0, 0)");
            let wheel = |d: &mut Driver, dy: f32| {
                d.browser.wheel(0.0, dy, smooth);
                run(d, "watch 0.02");
            };
            run(&mut d, &format!("move {x} 100"));
            for _ in 0..5 {
                wheel(&mut d, 60.0);
            }
            run(&mut d, "watch 0.3");
            assert_eq!((js(&mut d, "scrollY"), js(&mut d, inside)), ("300".into(), "0".into()), "{smooth} {inside}");
            // The mouse has moved, so what is under it now gets the next one.
            run(&mut d, &format!("move {x} 101"));
            wheel(&mut d, 60.0);
            run(&mut d, "watch 0.3");
            assert_eq!((js(&mut d, "scrollY"), js(&mut d, inside)), ("300".into(), "60".into()), "{smooth} {inside}");
        }
    }
}

/// Whoever draws holds the window, so a script that runs then must not lead back to it.
#[test]
fn drawing_never_serves_the_window() {
    let (mut d, ..) = open("/busy");
    js(&mut d, "let heard = 0; b.style.cssText = 'position:absolute;top:600px;height:300px;width:400px'; addEventListener('mousemove', () => { heard++; long(20) }); addEventListener('mouseover', () => { heard++; long(20) }); document.body.insertAdjacentHTML('beforeend', '<p style=\"margin:0\">' + 'text '.repeat(150) + '<p style=\"margin:0\">more'.repeat(300)); 1");
    run(&mut d, "move 300 300");
    let drawing = Rc::new(Cell::new(false));
    let (held, waiting) = (drawing.clone(), d.browser.meanwhile.waiting.clone());
    let served = Rc::new(Cell::new(0));
    let count = served.clone();
    d.browser.meanwhile.desk = Some(Rc::new(move |_, _| {
        assert!(!held.get(), "a script runs while the window is being drawn");
        count.set(count.get() + 1);
    }));
    waiting.store(true, Ordering::Relaxed);
    let js_heard = |d: &mut Driver| d.browser.page_mut().unwrap().eval("heard").unwrap();
    let frames = |d: &mut Driver, n: usize| {
        for _ in 0..n {
            d.browser.tick(Instant::now());
            d.browser.animate();
            let (w, h) = d.browser.pixels();
            let mut px = vec![0; w * h];
            drawing.set(true);
            let before = js_heard(d);
            d.browser.draw(&mut px, 0);
            assert_eq!(js_heard(d), before, "a script runs in the middle of drawing");
            drawing.set(false);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // The button comes under the still mouse when the glide of the key ends.
    let before = js(&mut d, "heard");
    for _ in 0..8 {
        d.browser.key(rf_engine::Key::Down);
    }
    frames(&mut d, 90);
    assert_ne!(js(&mut d, "heard"), before, "the page hears what lies under the mouse now");
    // A selection pulled below the window scrolls the page in every frame.
    d.browser.moved((600.0, 400.0));
    d.browser.press(false);
    d.browser.moved((600.0, 720.0));
    let from = d.browser.page().unwrap().scroll_y();
    frames(&mut d, 20);
    d.browser.release(false);
    d.browser.meanwhile.desk = None;
    assert!(d.browser.page().unwrap().scroll_y() > from, "the selection pulls the page");
    assert!(served.get() > 0);
}

/// A page that nests anything thousands of times gets an error or nothing at all. It must not run out of stack, because that
/// ends the program with all its tabs.
#[test]
fn nothing_a_page_nests_ends_the_program() {
    let (mut d, ..) = open("/busy");
    js(&mut d, "const style = (s) => { const e = document.createElement('style'); e.textContent = s; document.head.append(e); return b.offsetWidth }; 1");
    for code in [
        "style('a{'.repeat(20000))",
        "style('@media all{'.repeat(20000) + '#b{width:9px}')",
        "style('#b{height:' + 'calc('.repeat(20000) + '1px')",
        "style('#b{height:calc(' + '('.repeat(20000) + '1px')",
        "style('#b{height:' + 'min(1px,'.repeat(20000) + '1px')",
        "style('#b{height:' + 'var(--a,'.repeat(3000) + '1px')",
        "style('#b{color:' + 'color-mix(in srgb,red,'.repeat(20000))",
        "style(':is('.repeat(20000) + 'a' + ')'.repeat(20000) + '{color:red}')",
        "try { b.matches(':not('.repeat(20000) + 'a') } catch (e) { e.name }",
        "CSS.supports('('.repeat(20000) + 'color:red')",
        "CSS.supports('not ('.repeat(20000) + 'color:red')",
        "matchMedia('('.repeat(20000) + 'width>0').matches",
    ] {
        js(&mut d, &format!("{code}; 1"));
    }
    assert_eq!(js(&mut d, "style('#b{height:' + 'calc('.repeat(50) + '77px' + ')'.repeat(50) + ' !important}'); b.offsetHeight"), "77", "what is only deep still works");
    // Frames in frames, from a function that calls itself, and side by side.
    js(&mut d, "let made = 0; const deeper = (w) => { const f = w.document.createElement('iframe'); w.document.body.append(f); if (f.contentWindow) { made++; deeper(f.contentWindow) } }; deeper(window)");
    assert_eq!(js(&mut d, "made"), "64");
    js(&mut d, "const beside = () => { document.body.append(document.createElement('iframe')); beside() }; try { beside() } catch {} 1");
    run(&mut d, "wait");
    assert_eq!(js(&mut d, "1 + 1"), "2");
}

/// The page answers slower than the reader acts. Its answers must follow one another and not nest, or the stack runs out.
#[test]
fn answers_to_the_reader_do_not_nest() {
    type Act = fn(&mut Browser);
    const COUNT: usize = 120;
    let acts: [(&str, Act); 7] = [
        ("wheel", |b| b.wheel(0.0, 3.0, true)),
        ("smooth wheel", |b| b.wheel(0.0, 3.0, false)),
        ("scrolling key", |b| b.key(rf_engine::Key::Down)),
        ("letter", |b| b.key(rf_engine::Key::Text("a".into()))),
        ("released key", |b| b.key_up(&rf_engine::Key::Down)),
        ("mouse", |b| b.moved((300.0 + b.mouse.0 % 7.0 + 1.0, 300.0))),
        ("click", |b| {
            b.press(false);
            b.release(false);
        }),
    ];
    for (name, act) in acts {
        let (mut d, ..) = open("/busy");
        run(&mut d, "move 300 300");
        js(&mut d, "for (const k of ['wheel', 'scroll', 'keydown', 'keyup', 'mousemove', 'mousedown', 'mouseup', 'click']) addEventListener(k, () => long(3), { passive: true }); 1");
        let waiting = d.browser.meanwhile.waiting.clone();
        waiting.store(true, Ordering::Relaxed);
        // How deep the stack is at each action, from the first one.
        let seen = Rc::new(RefCell::new(Vec::<usize>::new()));
        let out = seen.clone();
        d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
            let mark = 0u8;
            if out.borrow().len() < COUNT && !b.glancing() {
                out.borrow_mut().push(&raw const mark as usize);
                act(b);
            }
        }));
        act(&mut d.browser);
        for _ in 0..4 * COUNT {
            if seen.borrow().len() >= COUNT {
                break;
            }
            d.browser.tick(Instant::now());
            d.draw();
        }
        d.browser.meanwhile.desk = None;
        let seen = seen.borrow();
        assert_eq!(seen.len(), COUNT, "{name}");
        let deep = seen.iter().max().unwrap() - seen.iter().min().unwrap();
        assert!(deep < 200_000, "{name}: the stack grew by {deep} bytes in {COUNT} actions");
    }
}

/// A key that scrolls does it at once, unless the page has kept it for itself before.
#[test]
fn keys_scroll_while_a_script_runs() {
    let down = |b: &mut Browser| {
        b.key(rf_engine::Key::Down);
        b.key_up(&rf_engine::Key::Down);
        b.settle();
    };
    let place = |b: &Browser| b.page().unwrap().scroll_y();
    let (mut d, _, _) = open("/busy");
    // What `long` sees, where the reader is meanwhile, and where the page is afterwards.
    let press = |d: &mut Driver| {
        let shown = Rc::new(Cell::new(0.0));
        let out = shown.clone();
        js(d, "scrollTo(0, 0); log = []");
        let places = during(d, "long(40)", move |b| {
            down(b);
            out.set(place(b));
        });
        assert_eq!(places.split(',').count(), 1, "the script sees a page that stands still");
        d.browser.settle();
        (shown.get(), js(d, "[scrollY, log].join()"))
    };
    js(&mut d, "log = []; 1");
    assert_eq!(press(&mut d), (60.0, "60,".into()), "nobody listens for keys");
    js(&mut d, "addEventListener('keydown', hear = (e) => { log.push(e.key); if (keep) e.preventDefault() }); keep = false");
    assert_eq!(press(&mut d), (0.0, "60,ArrowDown".into()), "it isn't known yet what the page does with the key");
    assert_eq!(press(&mut d), (60.0, "60,ArrowDown".into()), "the page let it scroll before");
    js(&mut d, "keep = true");
    assert_eq!(press(&mut d), (60.0, "60,ArrowDown".into()), "the page has changed its mind, which is known only now");
    assert_eq!(press(&mut d), (0.0, "0,ArrowDown".into()));
    js(&mut d, "keep = false; removeEventListener('keydown', hear); b.insertAdjacentHTML('afterend', '<textarea id=t>a\\nb</textarea>'); t.focus()");
    assert_eq!(press(&mut d), (0.0, "0,".into()), "the key belongs to the field");
}

/// The page hears about the wheel after its script, once for all the movements, and the wheel it keeps for itself scrolls nothing.
#[test]
fn the_page_hears_about_the_wheel_afterwards() {
    let (mut d, _, _) = open("/busy");
    run(&mut d, "move 400 400");
    js(&mut d, "log = []; keep = false; addEventListener('wheel', (e) => { log.push(e.deltaY); if (keep) e.preventDefault() }, { passive: false })");
    let turn = |d: &mut Driver| {
        js(d, "scrollTo(0, 0); log = []");
        during(d, "long(40)", |b| (0..3).for_each(|_| b.wheel(0.0, 50.0, true)));
        js(d, "[scrollY, log].join()")
    };
    assert_eq!(turn(&mut d), "150,150");
    js(&mut d, "keep = true");
    d.browser.wheel(0.0, 10.0, true);
    assert_eq!(js(&mut d, "scrollY"), "160", "as in Chrome, a page can't stop a movement that it let begin");
    run(&mut d, "move 401 400");
    d.browser.wheel(0.0, 10.0, true);
    assert_eq!(turn(&mut d), "0,150");
}

/// A page may answer the wheel and the keys slower than they come. That must not nest, or the stack runs out.
#[test]
fn a_slow_page_does_not_pile_up_the_wheel() {
    let (mut d, _, _) = open("/busy");
    run(&mut d, "move 400 400");
    js(&mut d, "heard = 0; addEventListener('wheel', (e) => { heard += e.deltaY; long(4) }); addEventListener('keydown', () => long(4))");
    let (left, deepest) = (Rc::new(Cell::new(200)), Rc::new(Cell::new(usize::MAX)));
    let (n, deep, waiting) = (left.clone(), deepest.clone(), d.browser.meanwhile.waiting.clone());
    waiting.store(true, Ordering::Relaxed);
    d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
        let here = 0u8;
        deep.set(deep.get().min(&raw const here as usize));
        // One movement for each answer of the page: that is what nests.
        if !b.glancing() && b.meanwhile.wheeled.is_none() && n.get() > 0 {
            n.set(n.get() - 1);
            b.wheel(0.0, 1.0, true);
            b.key(Key::Text("x".into()));
        }
    }));
    let top = 0u8;
    d.browser.wheel(0.0, 1.0, true);
    let start = Instant::now();
    while left.get() > 0 || d.browser.is_behind() {
        assert!(start.elapsed() < Duration::from_secs(30), "{} left", left.get());
        d.browser.tick(Instant::now());
    }
    d.browser.meanwhile.desk = None;
    assert_eq!(js(&mut d, "heard"), "201");
    let used = (&raw const top as usize).saturating_sub(deepest.get());
    assert!(used < 1 << 20, "{used} bytes of the stack");
}

/// A letter is on the screen before the page begins to think about it.
#[test]
fn letters_show_before_the_page_answers() {
    let (mut d, _, _) = open("/busy");
    js(&mut d, "b.insertAdjacentHTML('afterend', '<input id=t>'); t.focus(); heard = 0; t.oninput = () => { heard++; t.style.background = 'red'; long(30) }");
    d.draw();
    let shown = Rc::new(RefCell::new(vec![]));
    let (out, was) = (shown.clone(), d.px.clone());
    d.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
        let (w, h) = b.pixels();
        let mut px = vec![0; w * h];
        b.draw(&mut px, 0);
        out.borrow_mut().push((b.page().unwrap().text_in("t"), px != was, px.contains(&0xFFFF0000) || px.contains(&0x00FF0000)));
    }));
    d.browser.key(rf_engine::Key::Text("w".into()));
    d.browser.meanwhile.desk = None;
    assert_eq!(*shown.borrow(), [("w".into(), true, false)]);
    assert_eq!(js(&mut d, "[t.value, heard].join()"), "w,1");
}

#[test]
fn clicks_wait_for_the_script_and_the_bar_does_not() {
    let (mut d, _, _) = open("/busy");
    let button = d.browser.locate("b").unwrap();
    during(&mut d, "long(60)", move |b| {
        b.moved(button);
        b.press(false);
        b.release(false);
        b.mods.ctrl = true;
        b.key(Key::Text("l".into()));
        b.mods.ctrl = false;
        assert_eq!(b.focus, Focus::Field);
        b.key(Key::Text("q".into()));
    });
    assert_eq!(d.browser.focus, Focus::Field, "the late click doesn't take the keyboard back");
    run(&mut d, "type w\nkey Ctrl+a\nkey Ctrl+c");
    assert_eq!(d.clipboard, "qw");
    assert_eq!(js(&mut d, "[during, clicks].join()"), "0,1");
    // Another tab opens and its page is alive at once.
    during(&mut d, "long(60)", |b| {
        b.new_tab(None, true);
        assert_eq!((b.tabs.len(), b.at), (2, 1));
    });
    assert_eq!((d.browser.tabs.len(), d.browser.at), (2, 1));
    run(&mut d, "key Ctrl+1\nwait");
    assert_eq!(js(&mut d, "clicks"), "1");
}

#[test]
fn a_busy_tab_can_be_closed_and_crash() {
    let (mut d, base, _) = open("/dalej");
    run(&mut d, &format!("key Ctrl+t\nopen {base}/busy"));
    during(&mut d, "long(60)", |b| {
        b.mods.ctrl = true;
        b.key(Key::Text("w".into()));
        b.mods.ctrl = false;
    });
    assert_eq!((d.browser.tabs.len(), url(&d)), (1, format!("{base}/dalej")));
    // Its script doesn't keep the reader for long, even when it never ends by itself.
    run(&mut d, &format!("key Ctrl+t\nopen {base}/busy"));
    let start = Instant::now();
    during(&mut d, "for (;;);", |b| {
        b.mods.ctrl = true;
        b.key(Key::Text("w".into()));
        b.mods.ctrl = false;
    });
    assert_eq!((d.browser.tabs.len(), url(&d)), (1, format!("{base}/dalej")));
    assert!(start.elapsed() < Duration::from_secs(15), "{:?}", start.elapsed());
    // A fault while the browser is parked leaves it whole.
    run(&mut d, &format!("key Ctrl+t\nopen {base}/busy"));
    let fault = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| during(&mut d, "long(60)", |_| panic!("on purpose"))));
    assert!(fault.is_err());
    d.browser.meanwhile.desk = None;
    assert_eq!((d.browser.tabs.len(), d.browser.at, d.browser.in_script()), (2, 1, false));
    run(&mut d, "key Ctrl+1\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"));
}

/// The result of code run on the page. The `log` list is empty after it is read.
fn js(d: &mut Driver, code: &str) -> String {
    run(d, &format!("js {code}"))
}

#[test]
fn scripts_order_and_layout() {
    let (mut d, _, _) = open("/skrypty");
    assert_eq!(js(&mut d, "order.join()"), "głowa:loading:true,ciało:114:true,dcl,load");
    assert_eq!(js(&mut d, "el('nowe').textContent"), format!("{} znaków", "<!doctype html><title>Wynik</title><p>/dane".len()));
    assert_eq!(js(&mut d, "klatki"), "3");
    let at = d.browser.locate("kolor").unwrap();
    assert_eq!(d.pixel(at), 0xFF0000);
    run(&mut d, "click #guzik");
    assert_eq!(d.pixel(at), 0x008000);
    assert_eq!(js(&mut d, "log.splice(0).join()"), "rozmiar 100,klik true 1,rozmiar 200");
    assert_eq!(js(&mut d, "el('nowe').innerHTML = 'a <i style=\"visibility: hidden\">b</i> <span style=\"text-transform: uppercase\">c</span>'; el('nowe').innerText"), "a C");
    // A layout computed in the middle of a script sees the change at once.
    assert_eq!(js(&mut d, "el('kolor').style.width = '30px'; el('kolor').getBoundingClientRect().width + getComputedStyle(el('kolor')).width + el('potem').offsetTop"), "44" .to_owned() + "30px64");
    // Scripts walk computed styles by number, thousands of times.
    let walk = "(s => { let n = 0; for (let i = 0; i < s.length; i++) n += s[i] == s.item(i) && s[s[i]] !== undefined; return [n == s.length, n > 300, s.includes, s[n]].join() })(getComputedStyle(el('kolor')))";
    assert_eq!(js(&mut d, walk), "true,true,,");
    assert_eq!(js(&mut d, "el('potem').className = 'ukryty'; [el('potem').offsetWidth, el('potem').offsetParent, getComputedStyle(el('potem')).display, el('f').offsetTop].join()"), "0,,none,64");
}

/// The layout after changes of the tree is the same as one computed from scratch, also when styles depend on `:has()`.
#[test]
fn scripts_has() {
    let (mut d, _, _) = open("/has");
    for i in 0..12 {
        assert_eq!(js(&mut d, "test()"), "same", "round {i}");
    }
}

#[test]
fn scripts_input() {
    let (mut d, base, seen) = open("/skrypty");
    js(&mut d, "log.length = 0");
    run(&mut d, "click #pole\ntype ab\nkey Backspace\nclick #ptak");
    assert_eq!(js(&mut d, "log.splice(0).join('|')"), "focus |keydown a|input a|keydown b|input b|keydown Backspace|input a|change a|blur a");
    run(&mut d, "click #stop\nclick #wyslij\nwait");
    assert_eq!(js(&mut d, "log.splice(0).join('|')"), "stop|submit q=a&p=on");
    assert_eq!(url(&d), format!("{base}/skrypty"));
    // The page hears about it right after the frame that shows it.
    run(&mut d, "wheel 50 #lista\nwatch 0.05");
    assert_eq!(js(&mut d, "log.splice(0).join('|') + el('lista').scrollTop"), "scroll 5050");
    // When nobody stops it, the form is sent as usual.
    run(&mut d, "click #ptak\nclick #pole\nkey Enter\nwait");
    assert_eq!(url(&d), format!("{base}/wynik?q=a"));
    assert!(seen.lock().unwrap().iter().all(|l| !l.contains("/dalej")));
}

#[test]
fn scripts_history() {
    let (mut d, base, _) = open("/skrypty");
    js(&mut d, "log.length = 0");
    run(&mut d, "click #dalej");
    assert_eq!(url(&d), format!("{base}/stan?1"));
    assert_eq!(js(&mut d, "history.length + JSON.stringify(history.state)"), "2{\"n\":1}");
    run(&mut d, "key Alt+Left");
    assert_eq!(url(&d), format!("{base}/skrypty"));
    run(&mut d, "key Alt+Right");
    assert_eq!(js(&mut d, "log.splice(0).join('|')"), "popstate null /skrypty|popstate {\"n\":1} /stan");
    js(&mut d, "history.back()");
    run(&mut d, "wait\nclick #wewnatrz\nwait");
    assert_eq!(js(&mut d, "log.splice(0).join('|')"), "popstate null /skrypty|popstate null /skrypty|hash #cel");
    assert!(d.browser.page().unwrap().scroll_y() > 1000.0);
    assert_eq!(url(&d), format!("{base}/skrypty#cel"));
    // A navigation during loading replaces the entry, so Back doesn't fall into a loop.
    run(&mut d, &format!("open {base}/odeslij\nwait"));
    assert_eq!(url(&d), format!("{base}/dalej"));
    run(&mut d, "key Alt+Left\nwait");
    assert_eq!(url(&d), format!("{base}/skrypty#cel"));
}

#[test]
fn frames_and_scripts() {
    let (mut d, _, _) = open("/ramki");
    let mut js = |code: &str| d.run(&format!("js {code}")).unwrap();
    assert_eq!(js("pusta"), "completeabout:blanktrue");
    assert_eq!(js("[...loads].sort().join('')"), "abdef", "an empty frame fires `load` before the page can listen");
    assert_eq!(js("document.readyState + frames.length + (frames.ra === a.contentWindow) + (window[0] === ra)"), "complete6truetrue");
    assert_eq!(js("a.contentWindow.stan + a.contentDocument.title + a.contentWindow.innerWidth"), "7Wewnątrz300");
    assert_eq!(js("a.contentWindow.frameElement === a && a.contentWindow.parent === window && a.contentDocument.defaultView === a.contentWindow"), "true");
    // Another site: only what the specification allows.
    assert_eq!(js("b.contentDocument"), "null");
    assert_eq!(js("try { b.contentWindow.stan } catch (e) { e.name + (e instanceof DOMException) }"), "SecurityErrortrue");
    assert_eq!(js("try { b.contentWindow.location.href } catch (e) { e.name }"), "SecurityError");
    assert_eq!(js("b.contentWindow.length + '' + (b.contentWindow.parent === window) + (b.contentWindow.top === top)"), "0truetrue");
    let mail = |d: &mut Driver, i: usize| d.run(&format!("js JSON.stringify(log.find((l) => l[0] === {i})?.slice(1))")).unwrap();
    assert!(mail(&mut d, 0).ends_with(",[true,true,\"a\",true,\"\"]]"), "{}", mail(&mut d, 0));
    let foreign = mail(&mut d, 1);
    assert!(foreign.starts_with("[\"http://localhost:") && foreign.ends_with("[true,true,null,true,\"\"]]"), "{foreign}");
    let doc = mail(&mut d, 3);
    assert!(doc.contains("about:srcdoc\",\"http://127.0.0.1:") && doc.contains("/ramki\",\"http://127.0.0.1:") && doc.ends_with("\"Ramki\"]]"), "{doc}");
    assert_eq!(mail(&mut d, 4), "[\"null\",[\"null\",\"SecurityError\"]]");
    assert_eq!(mail(&mut d, 5), "undefined", "a sandbox without allow-scripts runs no scripts");
    run(&mut d, "js log.length = 0; b.contentWindow.postMessage({ a: 1 }, '*'); a.contentWindow.postMessage({ a: 2 }, 'http://zly.pl')\nwait\nwait");
    assert_eq!(run(&mut d, "js log.map((l) => l[2]).join()"), "echo 1");
    // A removed frame goes away with its window.
    assert_eq!(run(&mut d, "js const el = a, w = a.contentWindow; el.remove(); [frames.length, w.closed, w.parent, el.contentWindow].join()"), "5,true,,");
}

#[test]
fn a_frame_gets_the_mouse_and_keys() {
    let (mut d, base, _) = open("/ramki");
    let top = d.browser.top();
    run(&mut d, &format!("click 60 {}\ntype abc", top + 20.0));
    assert_eq!(run(&mut d, "js a.contentDocument.getElementById('pole').value + a.contentWindow.klik + document.activeElement.id"), "abc60,20a");
    assert_eq!(d.pixel((200.0, top + 150.0)), 0x0000FF);
    // The wheel scrolls the frame, not the page.
    run(&mut d, &format!("wheel 200 200 {}", top + 100.0));
    assert_eq!(run(&mut d, "js a.contentWindow.scrollY + ',' + scrollY"), "200,0");
    // A link changes only the frame, and Back takes back only that.
    let (mut d, _, _) = { let mut d = d; run(&mut d, &format!("open {base}/statyczna")); (d, (), ()) };
    assert_eq!(d.pixel((100.0, top + 100.0)), 0xFF0000);
    run(&mut d, &format!("wheel 300 100 {}", top + 100.0));
    assert_eq!(d.pixel((200.0, top + 100.0)), 0x0000FF);
    run(&mut d, &format!("click 70 {}\nwait", top + 60.0 + 25.0));
    assert_eq!(d.pixel((100.0, top + 100.0)), 0x00FF00);
    assert_eq!(url(&d), format!("{base}/statyczna"));
    run(&mut d, "key Alt+Left\nwait");
    assert_eq!(url(&d), format!("{base}/statyczna"));
    assert_eq!(d.pixel((100.0, top + 100.0)), 0xFF0000);
    run(&mut d, "key Alt+Right\nwait");
    assert_eq!(d.pixel((100.0, top + 100.0)), 0x00FF00);
}

/// The clipboard takes text only after a click in a page that may write, and never gives any. One click opens one tab.
#[test]
fn what_a_page_may_do_after_a_click() {
    let (mut d, base, _) = open("/guard");
    let top = d.browser.top();
    d.clipboard = "secret".into();
    // A page can't open a tab by itself, and Escape doesn't count as doing something.
    assert_eq!(run(&mut d, "js String(open('/dalej'))"), "null");
    run(&mut d, "js addEventListener('keydown', () => { win = [open('/dalej')] })\nkey Escape\nwait");
    assert_eq!((run(&mut d, "js String(win[0])"), d.browser.tabs.len()), ("null".into(), 1));
    let click = |d: &mut Driver, x: f32| run(d, &format!("js log.length = 0\nclick {x} {}\nwait\nwait\njs log.join()", top + 50.0));
    assert_eq!(click(&mut d, 150.0), "no write NotAllowedError,no read NotAllowedError,no command false,no state denied");
    assert_eq!(d.clipboard, "secret");
    assert_eq!(click(&mut d, 250.0), "yes write ok,yes read NotAllowedError,yes command true,yes state granted");
    assert_eq!(d.clipboard, "yes!");
    assert_eq!(click(&mut d, 50.0), "same write ok,same read NotAllowedError,same command true,same state granted");
    assert_eq!(d.clipboard, "same!");
    run(&mut d, "click #free\nwait");
    assert_eq!(d.browser.tabs.len(), 2);
    // The header of the page takes the permission from the page and from all its frames.
    run(&mut d, &format!("open {base}/guard-closed\nwait"));
    d.clipboard = "secret".into();
    for x in [50.0, 150.0, 250.0] {
        assert!(click(&mut d, x).contains(" write NotAllowedError"));
    }
    assert_eq!(d.clipboard, "secret");
}

/// Whether a page may open a line that others can listen to depends on its server, also in frames and workers without an address
/// of their own. This server is on the same computer, so its pages may. A worker from `data:` has no server at all, so it may not.
#[test]
fn plain_lines_depend_on_the_server() {
    let (mut d, _, _) = open("/skrypty");
    let ask = "try { new WebSocket('ws://far.example/').onerror = () => {}; to('opened') } catch (e) { to(e.name) }";
    run(&mut d, &format!("js window.out = []; window.log = {{}}; onmessage = (e) => log[e.data[0]] = e.data[1]; const code = (name) => `const to = (x) => (self.parent ?? self).postMessage(['${{name}}', x], '*'); {ask}`; \
        eval(`{{ ${{code('page')}} }}`); const f = document.createElement('iframe'); document.body.append(f); f.contentWindow.eval(`{{ ${{code('blank')}} }}`); \
        const add = (o) => document.body.append(Object.assign(document.createElement('iframe'), o)); \
        add({{ srcdoc: `<script>${{code('srcdoc')}}</script>` }}); add({{ srcdoc: `<script>${{code('alone')}}</script>`, sandbox: 'allow-scripts' }}); add({{ src: URL.createObjectURL(new Blob([`<script>${{code('blob')}}</script>`], {{ type: 'text/html' }})) }}); \
        const inner = {ask:?}; for (const [name, type] of [['worker', 'blob'], ['data', 'data']]) {{ const s = `const to = (x) => postMessage(['${{name}}', x]); ${{inner}}`; new Worker(type === 'blob' ? URL.createObjectURL(new Blob([s])) : 'data:text/javascript,' + encodeURIComponent(s)).onmessage = onmessage; }} 0"));
    until(&mut d, "Object.keys(log).length > 6");
    assert_eq!(run(&mut d, "js Object.entries(log).map((x) => x.join(' ')).sort().join()"), "alone opened,blank opened,blob opened,data SecurityError,page opened,srcdoc opened,worker opened");
}

/// Messages go to the server and back, and the line closes with a goodbye.
#[test]
fn a_page_talks_over_a_web_socket() {
    let (mut d, _, _) = open("/skrypty");
    run(&mut d, "js window.log = []; const s = new WebSocket(`ws://${location.host}/line`); s.binaryType = 'arraybuffer'; s.onopen = () => { log.push('open'); s.send('zażółć'); s.send(new Uint8Array([1, 2])); }; \
        s.onmessage = (e) => { log.push(typeof e.data === 'string' ? e.data : new Uint8Array(e.data).join('+'), e.origin === `ws://${location.host}`); if (typeof e.data !== 'string') s.close(3001, 'enough'); }; s.onclose = (e) => log.push(e.code, e.reason, e.wasClean); s.onerror = () => log.push('error'); 0");
    for _ in 0..200 {
        if run(&mut d, "wait\njs log.length").parse::<u32>().unwrap() >= 8 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(run(&mut d, "js log.join()"), "open,zażółć,true,1+2,true,3001,enough,true");
}

#[test]
fn writing_in_an_editable_element() {
    let (mut d, _, _) = open("/editor");
    let top = d.browser.top();
    let html = |d: &mut Driver, id: &str| run(d, &format!("wait\njs {id}.innerHTML + ' ' + caret()"));
    // An empty element: the first text, its spaces, a new paragraph and an empty line.
    run(&mut d, "js plain.focus()\ntype ab \ntype c");
    assert_eq!(html(&mut d, "plain"), "ab c #text4");
    assert_eq!(run(&mut d, "js log.join()"), "b:insertText1,i:insertText0,b:insertText1,i:insertText0,b:insertText1,i:insertText0,b:insertText1,i:insertText0");
    run(&mut d, "key Left\nkey Enter");
    assert_eq!(html(&mut d, "plain"), "ab&nbsp;<div>c</div> #text0");
    run(&mut d, "key Enter\nkey Up\ntype x\nkey Shift+Enter\ntype y");
    assert_eq!(html(&mut d, "plain"), "ab&nbsp;<div>x<br>y</div><div>c</div> #text1");
    // Deleting joins the lines back, one by one.
    run(&mut d, "key Down\nkey Home\nkey Backspace\nkey Backspace\nkey Backspace\nkey Backspace\nkey Backspace");
    assert_eq!(html(&mut d, "plain"), "ab&nbsp;c #text3");
    // A click puts the caret between letters of 12 pixels, and the caret is drawn there.
    let y = |line: f32| top + 45.0 + 30.0 * line;
    run(&mut d, &format!("click 38 {}\ntype X\nkey End\ntype Y\nkey Home\ntype Z\nwait", y(0.0)));
    assert_eq!(html(&mut d, "rich"), "<p>ZoneX twoY</p><p>three <b>four</b></p> #text1");
    // By words, with a selection over two paragraphs which is then replaced.
    run(&mut d, "key Ctrl+Right\nkey Shift+Down\nkey Shift+Ctrl+Right\ntype -");
    assert_eq!(html(&mut d, "rich"), "<p>ZoneX -</p> #text7");
    run(&mut d, "key Ctrl+a\nkey Delete");
    assert_eq!(html(&mut d, "rich"), "<p><br></p> P0");
    // The clipboard.
    run(&mut d, "js log.length = 0\npaste Zażółć\nkey Ctrl+a\nkey Ctrl+x");
    assert_eq!((html(&mut d, "rich"), d.clipboard.clone()), ("<p><br></p> P0".into(), "Zażółć".into()));
    assert!(run(&mut d, "js log.join()").starts_with("p:Zażółć,b:insertFromPaste1,i:insertFromPaste0"));
    run(&mut d, "js rich.addEventListener('paste', (e) => { e.preventDefault(); rich.textContent = e.clipboardData.getData('text') + '!'; })\npaste own");
    assert_eq!(run(&mut d, "js rich.innerHTML"), "own!");
    // A page that stops the change makes its own. Signs of many parts stay together.
    run(&mut d, "js plain.focus(); addEventListener('beforeinput', (e) => { if (e.data === 'q') { e.preventDefault(); document.execCommand('insertText', false, '👩‍🚀ą'); } })\nkey Ctrl+a\ntype q\nkey Backspace\nkey Left\nkey Delete");
    assert_eq!(html(&mut d, "plain"), "<br> DIV0");
    // Enter in an empty item leaves the list.
    run(&mut d, "js list.focus()\nkey End\nkey Enter\ntype b\nkey Enter\nkey Enter\ntype c");
    assert_eq!(html(&mut d, "list"), "<ul><li>a</li><li>b</li></ul><div>c</div> #text1");
}

/// Back and forth, and bold with its relatives, from keys and from `execCommand`.
#[test]
fn taking_changes_back_and_looks_of_text() {
    let (mut d, _, _) = open("/editor");
    let text = |d: &mut Driver, id: &str| run(d, &format!("js {id}.innerHTML"));
    run(&mut d, "js plain.focus()\nkey Ctrl+z\ntype one \ntype two\nkey Enter\ntype x");
    assert_eq!(text(&mut d, "plain"), "one two<div>x</div>");
    run(&mut d, "key Ctrl+z\nkey Ctrl+z");
    assert_eq!(text(&mut d, "plain"), "one two");
    run(&mut d, "key Ctrl+z\nkey Ctrl+z\nkey Ctrl+z\nkey Ctrl+z");
    assert_eq!(text(&mut d, "plain"), "");
    run(&mut d, "key Ctrl+y\nkey Ctrl+Shift+z\nkey Ctrl+y\nkey Ctrl+y\nkey Ctrl+y");
    assert_eq!(text(&mut d, "plain"), "one two<div>x</div>");
    // Something new after going back closes the way forth. What the page changed itself stays.
    run(&mut d, "key Ctrl+z\ntype y\nkey Ctrl+y\njs plain.append(document.createElement('hr'))\nkey Ctrl+z");
    assert_eq!(text(&mut d, "plain"), "one two<div><br></div><hr>");

    // Bold over two paragraphs, a part of it back, and everything taken back.
    let whole = "<p>one two</p><p>three <b>four</b></p>";
    run(&mut d, "js rich.focus(); getSelection().setBaseAndExtent(rich.firstChild.firstChild, 4, rich.lastChild.firstChild, 5)\nkey Ctrl+b");
    assert_eq!(text(&mut d, "rich"), "<p>one <b>two</b></p><p><b>three</b> <b>four</b></p>");
    assert_eq!(run(&mut d, "js [getSelection() + '', document.queryCommandState('bold'), document.queryCommandState('italic')].join()"), "two\n\nthree,true,false");
    run(&mut d, "js getSelection().setBaseAndExtent(rich.lastChild.lastChild.firstChild, 1, rich.lastChild.lastChild.firstChild, 3)\nkey Ctrl+b\nkey Ctrl+i\nkey Ctrl+u");
    assert_eq!(text(&mut d, "rich"), "<p>one <b>two</b></p><p><b>three</b> <b>f</b><i><u>ou</u></i><b>r</b></p>");
    run(&mut d, "key Ctrl+z\nkey Ctrl+z\nkey Ctrl+z\nkey Ctrl+z");
    assert_eq!(text(&mut d, "rich"), whole);
    // With nothing marked the next letters get the look. A button of the page works on the marked text too.
    run(&mut d, "js rich.focus(); getSelection().collapse(rich.firstChild.firstChild, 7)\nkey Ctrl+b\ntype ab\nkey Ctrl+b\ntype c");
    assert_eq!(text(&mut d, "rich"), "<p>one two<b>ab</b>c</p><p>three <b>four</b></p>");
    assert_eq!(run(&mut d, "js getSelection().selectAllChildren(rich); rich.blur(); [document.execCommand('bold'), document.execCommand('bold'), rich.innerHTML, document.execCommand('undo'), document.execCommand('undo'), document.execCommand('undo'), rich.textContent].join()"),
        "true,true,<p>one twoabc</p><p>three four</p>,true,true,true,one twothree four");
}

/// Pictures, sheets and modules from `blob:` addresses.
#[test]
fn what_a_page_made_itself_can_be_shown() {
    let (mut d, _, _) = open("/blobs");
    for _ in 0..100 {
        run(&mut d, "wait 20");
        if js(&mut d, "out.length") == "8" {
            break;
        }
    }
    assert_eq!(js(&mut d, "out.join(' ')"), "loaded loaded1 0,255,0,255 failed loaded framed 3 4");
    let top = d.browser.top();
    assert_eq!([50.0, 150.0, 250.0].map(|y| d.pixel((50.0, top + y))), [0x00FF00, 0x00FF00, 0x0000FF]);
}

/// Scripts read margins and padding as lengths, whatever the style says.
#[test]
fn computed_margins_are_lengths() {
    let (mut d, _, _) = open("/zielona");
    run(&mut d, "open data:text/html,<body style='margin:0'><script>const at = (e, k) => getComputedStyle(e)[k]</script><p id=a style='width:300px;margin:0 auto;padding:0 calc(5%25 + 5px)'>x</p><p id=b style='width:100px;margin:5px 0 0 auto'>y</p>");
    assert_eq!(run(&mut d, "js [at(a, 'marginLeft'), at(a, 'margin'), at(a, 'padding'), at(b, 'margin')].join()"), "250px,0px 250px,0px 50px,5px 0px 0px 800px");
}

/// Icons kept in one file: the same file serves many `<use>` and an `<img>`, but not a page from another origin.
#[test]
fn icons_from_a_file() {
    let (mut d, _, log) = open("/icons");
    run(&mut d, "wait");
    let top = d.browser.top();
    assert_eq!([25.0, 75.0, 125.0, 175.0].map(|x| d.pixel((x, top + 25.0))), [0x00FF00, 0x0000FF, 0xFFFFFF, 0xFF0000]);
    assert!(log.lock().unwrap().iter().filter(|l| l.contains("/icons.svg")).count() <= 2);
}

#[test]
fn a_canvas_draws_and_guards_the_origin() {
    let (mut d, _, _) = open("/plotno");
    let top = d.browser.top();
    assert_eq!(d.pixel((390.0, top + 190.0)), 0xFF0000, "a size from CSS makes the pixels bigger");
    assert_ne!(d.pixel((390.0, top + 210.0)), 0xFF0000);
    // Drawing after a click shows without a change of the layout.
    run(&mut d, &format!("click 100 {}", top + 100.0));
    assert_eq!(d.pixel((100.0, top + 100.0)), 0x0000FF);
    assert_eq!(d.pixel((150.0, top + 100.0)), 0xFF0000);
    assert_eq!(run(&mut d, "wait\njs wynik.sort().join(' ')"), "obcy z cors:błąd obcy:SecurityError+SecurityError swój:15,100,200,255");
    // A new size clears the canvas and changes its place on the page.
    assert_eq!(run(&mut d, "js c.width = 100; [c.getBoundingClientRect().height, x.fillStyle, x.getImageData(0, 0, 1, 1).data[3], e.offsetWidth].join()"), "400,#000000,0,300");
    assert_eq!(run(&mut d, "js e.toDataURL().slice(0, 22) + new OffscreenCanvas(3, 4).getContext('2d').canvas.width"), "data:image/png;base64,3");
    run(&mut d, "js e.toBlob(async (b) => { const m = await createImageBitmap(b); x.drawImage(m, 0, 0, 1, 1); t = b.type + [m.width, m.height] }); 1\nwait");
    assert_eq!(run(&mut d, "js t"), "image/png300,150");
}

/// Pages take untouched functions from an empty frame, and those work on objects of the page's own window. The change of the
/// address belongs to the window of the history it was called on, not to the one the function came from.
#[test]
fn functions_borrowed_from_a_frame() {
    let (mut d, _, _) = open("/skrypty");
    let code = "const f = document.createElement('iframe'); document.body.append(f); const w = f.contentWindow, bad = []; \
        const get = (c, k, o) => Object.getOwnPropertyDescriptor(w[c].prototype, k).get.call(o), call = (c, k, o, ...a) => w[c].prototype[k].apply(o, a); \
        const is = (n, f) => { let v; try { v = f(); } catch (e) { v = e; } if (v !== true) bad.push(n + ' ' + v); }; \
        is('push', () => { call('History', 'pushState', history, { a: 1 }, '', '?p'); return location.search === '?p' && history.state.a === 1 && w.history.state === null && w.location.href === 'about:blank'; }); \
        is('replace', () => { call('History', 'replaceState', history, 2, '', '?r'); return location.search === '?r' && get('History', 'state', history) === 2; }); \
        is('Headers', () => call('Headers', 'get', new Headers({ a: 'b' }), 'a') === 'b'); \
        is('URL', () => get('URL', 'href', new URL('https://a.pl/')) === 'https://a.pl/'); \
        is('URLSearchParams', () => call('URLSearchParams', 'get', new URLSearchParams('a=1'), 'a') === '1'); \
        is('AbortController', () => { const c = new AbortController; call('AbortController', 'abort', c); return c.signal.aborted; }); \
        is('XMLHttpRequest', () => { const x = new XMLHttpRequest; call('XMLHttpRequest', 'open', x, 'GET', '/'); return x.readyState === 1; }); \
        is('MutationObserver', () => call('MutationObserver', 'observe', new MutationObserver(() => {}), document, { childList: true }) === undefined); \
        is('FormData', () => { const d = new FormData; call('FormData', 'append', d, 'a', 'b'); return d.get('a') === 'b'; }); \
        is('Blob', () => get('Blob', 'size', new Blob(['abc'])) === 3); \
        is('MediaQueryList', () => get('MediaQueryList', 'matches', matchMedia('all'))); \
        is('Range', () => { const r = document.createRange(); call('Range', 'selectNode', r, document.body); return !r.collapsed; }); \
        is('stranger', () => { try { call('History', 'pushState', {}, 1, ''); } catch (e) { return e instanceof w.TypeError; } }); \
        class A { #x = 1; static x(o) { return o.#x; } } w.eval('class A { #x = 1; static x(o) { return o.#x; } } window.A = A'); \
        is('own', () => { try { w.A.x(new A); } catch (e) { return true; } }); bad.join()";
    assert_eq!(run(&mut d, &format!("js {code}")), "");
}

#[test]
fn frame_content_from_a_script() {
    let (mut d, _, _) = open("/skrypty");
    let code = "window.r = []; const f = (n, src) => { const i = document.createElement('iframe'); i.onload = () => r.push(n + ':' + i.contentDocument.body.textContent + ':' + i.contentDocument.URL.slice(0, 5) + ':' + i.contentWindow.origin.slice(0, 5)); i.src = src; document.body.append(i); return i; }; \
        f('a', 'javascript:\"<b>x\" + parent.r.length'); f('b', 'javascript:void(parent.r.push(name + 1))'); f('c', URL.createObjectURL(new Blob(['<p>y'], { type: 'text/html' }))); \
        const s = document.createElement('iframe'); s.sandbox = ''; s.src = 'javascript:parent.r.push(9)'; document.body.append(s); 1";
    run(&mut d, &format!("js {code}\nwait"));
    assert_eq!(run(&mut d, "js r.sort().join(' ')"), "1 a:x0:about:http: b::about:http: c:y:blob::http:");
}

/// Movement in a frame wakes the window, and frames put together from pieces lose no change on a canvas or in a frame.
#[test]
fn movement_in_a_frame_and_on_a_canvas() {
    let (mut d, _, _) = open("/skrypty");
    let top = d.browser.top();
    let code = "document.body.innerHTML = `<style>@keyframes z { to { opacity: .5 } } * { margin: 0; border: 0 } p { position: fixed; left: 500px; top: 0; width: 20px; height: 20px; background: #000; animation: z 1s infinite }</style>\
        <p></p><canvas id=c width=100 height=100 style='display: block'></canvas><iframe id=f width=400 height=100 srcdoc='<style>* { margin: 0 } @keyframes a { to { transform: translateX(300px) } } div { width: 50px; height: 50px; background: red; animation: a .3s forwards }</style><div></div>'></iframe>`; \
        x = c.getContext('2d'); x.fillStyle = '#0f0'; x.fillRect(0, 0, 100, 100); scrollTo(0, 0); 1";
    run(&mut d, &format!("js {code}"));
    run(&mut d, "wait");
    run(&mut d, "watch 0.6");
    assert_eq!(d.pixel((50.0, top + 50.0)), 0x00FF00);
    assert_eq!([d.pixel((325.0, top + 125.0)), d.pixel((25.0, top + 125.0))], [0xFF0000, 0xFFFFFF], "the frame has reached its place");
    run(&mut d, "js x.fillStyle = '#00f'; x.fillRect(0, 0, 100, 100); f.contentDocument.body.style.background = '#ff0'; 1");
    run(&mut d, "watch 0.2");
    assert_eq!([d.pixel((50.0, top + 50.0)), d.pixel((25.0, top + 125.0))], [0x0000FF, 0xFFFF00]);
}

#[test]
fn a_page_and_the_window_it_opened_talk() {
    let ((base, seen), place) = (server(), Place::new("windows"));
    let mut d = place.driver();
    let log = |d: &mut Driver| d.browser.eval("log.splice(0).join('; ')").unwrap();
    run(&mut d, &format!("open {base}/windows\nwait\njs near.onclick(); String(w)"));
    assert_eq!((d.browser.tabs.len(), d.browser.eval("String(w)").unwrap().as_str()), (1, "null"), "only the reader's click opens a window");
    // The same origin: its address can be read, and nothing else of it.
    run(&mut d, "click #near\nwait");
    assert_eq!(d.browser.tabs.len(), 2);
    assert_eq!(d.browser.eval("state").unwrap(), "true,near,yes,/windows");
    assert_eq!(d.browser.eval("document.activeElement.id + field.selectionStart").unwrap(), "field0");
    run(&mut d, "js localStorage.x = 1; localStorage.x = 1; localStorage.x = 2; delete localStorage.x; sessionStorage.x = 1; new BroadcastChannel('all').postMessage('hi'); 1");
    run(&mut d, "key Ctrl+1\nwait\nwatch 0.3");
    assert_eq!(log(&mut d), "own true ready; storage x  1; storage x 1 2; storage x 2 ; channel hi");
    assert!(d.browser.eval("read()").unwrap().starts_with("/window?near "));
    run(&mut d, "js w.postMessage('you', origin); w.postMessage('nobody', other); 1\nkey Ctrl+2\nwatch 0.3");
    assert_eq!(d.browser.eval("document.title").unwrap(), "heard you true");
    run(&mut d, "js window.close(); 1\nwatch 0.3");
    assert_eq!((d.browser.tabs.len(), d.browser.eval("w.closed").unwrap().as_str()), (1, "true"));
    // Another origin tells only that it is there, and can't lead its opener anywhere.
    run(&mut d, "click #far\nwatch 0.5\nwait");
    assert_eq!(d.browser.eval("state + lead()").unwrap(), "true,far,,SecurityErrorSecurityError");
    run(&mut d, "key Ctrl+1\nwatch 0.3");
    assert_eq!(log(&mut d), "about:blank 11; other true ready");
    assert_eq!(d.browser.eval("read() + w.closed").unwrap(), "SecurityErrorfalse");
    run(&mut d, "js w.close(); 1\nwatch 0.3");
    assert_eq!(d.browser.tabs.len(), 1);
    // A click opens one window, and a form can go to it.
    run(&mut d, "click #two\nwait\njs window.close(); 1\nwatch 0.3");
    assert_eq!(log(&mut d), "true,false; own false ready");
    run(&mut d, "click #pay\nwait\nwatch 0.3");
    assert_eq!(d.browser.tabs.len(), 2);
    assert!(seen.lock().unwrap().iter().any(|r| r == "POST /pay sum=5"));
    run(&mut d, "key Ctrl+w\nwait");
    // Nobody can be reached who doesn't want it.
    run(&mut d, "click #apart\nwait");
    assert_eq!(d.browser.eval("state").unwrap(), "false,,,");
    run(&mut d, "js window.close(); 1\nwatch 0.2");
    assert_eq!(d.browser.tabs.len(), 2, "a script closes only what a script has opened to talk to");
    run(&mut d, "key Ctrl+w\nwait\nclick #lone\nwait");
    assert_eq!(d.browser.eval("state").unwrap(), "false,alone,,");
    run(&mut d, "key Ctrl+1\nwait");
    assert_eq!((log(&mut d).as_str(), d.browser.eval("w.closed").unwrap().as_str()), ("apart null", "true"));
}

#[test]
fn a_foreign_frame_does_not_get_the_window_of_its_page() {
    let ((base, seen), place) = (server(), Place::new("thief"));
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/hostess?/thief\nwait\nclick #real\nwait\nkey Ctrl+1\nwait"));
    let top = d.browser.top();
    for (x, false_page) in [(50.0, "/false-script"), (200.0, "/false-form?")] {
        run(&mut d, &format!("click {x} {}\nwait\nwatch 0.3", top + 50.0));
        assert!(seen.lock().unwrap().iter().any(|r| r == &format!("GET {false_page}")), "the click has reached the frame");
        let real = d.browser.tabs.iter().filter(|t| t.url() == format!("{base}/window?real")).count();
        assert_eq!((real, d.browser.tabs.len()), (1, 3), "{false_page} comes in a window of its own");
        run(&mut d, "key Ctrl+w\nwait\nkey Ctrl+1\nwait");
    }
    // The page itself still leads its window.
    run(&mut d, "js w.location = '/window?next'; 1\nwait\nwatch 0.3");
    assert!(d.browser.tabs.iter().any(|t| t.url() == format!("{base}/window?next")));
}

#[test]
fn a_window_opened_by_a_frame_answers_the_frame() {
    let ((base, _), place) = (server(), Place::new("widget"));
    let mut d = place.driver();
    let log = |d: &mut Driver| d.browser.eval("log.splice(0).join('; ')").unwrap();
    run(&mut d, &format!("open {base}/hostess?/widget?1\nwait"));
    let top = d.browser.top();
    run(&mut d, &format!("click 50 {}\nwait", top + 50.0));
    assert_eq!(d.browser.eval("seen").unwrap(), "/widget?1", "the opener is the frame, not the page around it");
    run(&mut d, "key Ctrl+1\nwait\nwatch 0.3");
    assert_eq!(log(&mut d), "at ?1; widget heard code true true");
    run(&mut d, "js f.contentWindow.postMessage('', '*'); 1\nwatch 0.3");
    assert_eq!(log(&mut d), "state false");
    // The window may lead the frame, which is of its origin, and the page around it stays.
    run(&mut d, "key Ctrl+2\njs opener.location = '/widget?2'; 1\nkey Ctrl+1\nwatch 0.5\nwait");
    assert_eq!((log(&mut d), url(&d)), ("at ?2".into(), format!("{base}/hostess?/widget?1")));
    // It is still the same frame, until it goes away.
    run(&mut d, "key Ctrl+2\nwait\njs opener.postMessage('again', origin); 1\nkey Ctrl+1\nwatch 0.3");
    assert_eq!(log(&mut d), "widget heard again false true");
    // So does one that leads a page without scripts of its own. The page around the frame never moves instead of it.
    run(&mut d, "js f.src = new URL('/plain', f.src); 1\nwatch 0.3\nkey Ctrl+2\nwait");
    assert_eq!(d.browser.eval("opener.location.pathname").unwrap(), "/plain");
    run(&mut d, "js opener.location = '/widget?3'; 1\nkey Ctrl+1\nwatch 0.5\nwait");
    assert_eq!((log(&mut d), url(&d)), ("at ?3".into(), format!("{base}/hostess?/widget?1")));
    run(&mut d, "js f.remove(); 1\nkey Ctrl+2\nwait");
    assert_eq!(d.browser.eval("String(opener)").unwrap(), "null");
}

/// Otherwise a frame that many sites embed could tell that the same reader visits them all.
#[test]
fn channels_of_a_foreign_frame_stay_on_one_site() {
    let ((base, _), (far, _), place) = (server(), server_at("127.0.0.2:0"), Place::new("channels"));
    let far = far.strip_prefix("http://").unwrap();
    let mut d = place.driver();
    let log = |d: &mut Driver| d.browser.eval("log.splice(0).join('; ')").unwrap();
    run(&mut d, &format!("open {base}/channels?{far}\nwait\nkey Ctrl+t\nopen {}/channels?{far}\nwait\nwatch 0.3", base.replace("127.0.0.1", "localhost")));
    assert_eq!(log(&mut d), "ready; ready");
    run(&mut d, "js say('second'); 1\nwatch 0.3");
    assert_eq!(log(&mut d), "heard second", "on its own site the other frame hears it");
    run(&mut d, "key Ctrl+1\nwait\nwatch 0.3");
    assert_eq!(log(&mut d), "ready; ready");
    run(&mut d, "js say('first'); 1\nwatch 0.3");
    assert_eq!(log(&mut d), "heard first");
    run(&mut d, "key Ctrl+2\nwatch 0.3");
    assert_eq!(log(&mut d), "");
}

#[test]
fn a_field_keeps_its_caret() {
    let place = Place::new("caret");
    let mut d = place.driver();
    run(&mut d, "open data:text/html,<!doctype html><input id=a value=abcdef><button id=b>b</button><script>b.onclick = () => { a.type = 'text'; a.focus(); }</script>");
    run(&mut d, "click #a\nkey Home\nkey Right\nkey Right\nkey Shift+Right\nclick #b");
    assert_eq!(d.browser.eval("[document.activeElement.id, a.selectionStart, a.selectionEnd].join()").unwrap(), "a,2,3");
    run(&mut d, "type X\njs b.focus(); a.setSelectionRange(1, 1); a.focus(); 1\ntype Y");
    assert_eq!(d.browser.eval("a.value").unwrap(), "aYbXdef");
}

#[test]
fn data_survives_closing() {
    let ((base, _), place) = (server(), Place::new("dane"));
    let cookie = |d: &Driver| d.browser.loader.client().cookies(&rf_net::Url::parse(&base).unwrap());
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/ciastka\nopen {base}/dalej\nkey Ctrl+d\nopen {base}/brak"));
    assert_eq!(cookie(&d), "trwale=1; sesja=1");
    d.browser.finish();
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/dalej"));
    assert_eq!(cookie(&d), "trwale=1", "a session cookie goes away with the program");
    assert!(d.browser.locate("star").is_some());
    // A suggestion from the history: Down and Enter open it, while Enter alone opens the typed text.
    run(&mut d, "key Ctrl+l\ntype ciastka\nkey Down\nkey Enter\nwait");
    assert_eq!(url(&d), format!("{base}/ciastka"));
    run(&mut d, "key Ctrl+l\ntype następna\nkey Escape");
    assert_eq!(d.browser.focus, Focus::Page, "one Escape closes the suggestions and the field");
    // A bookmark from the panel, picked with the keyboard after a search.
    run(&mut d, "key Ctrl+Shift+o\ntype dal\nkey Down\nkey Enter\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"));
    run(&mut d, "key Ctrl+d\nkey Ctrl+Shift+o");
    assert!(d.browser.locate("o0").is_none(), "a second star removes the bookmark");
    // One page removed from the history, and then all of it with the cookies.
    run(&mut d, "click #s1\ntype ciastka\nclick #x0");
    assert!(d.browser.locate("o0").is_none());
    run(&mut d, "key Ctrl+a\nkey Backspace");
    assert!(d.browser.locate("o0").is_some());
    run(&mut d, "click #wipe");
    assert!(d.browser.locate("o0").is_some(), "the first click only asks");
    run(&mut d, "click #wipe\nclick #cookies\nclick #cookies");
    assert!(d.browser.locate("o0").is_none());
    run(&mut d, "key Escape");
    assert_eq!(cookie(&d), "");
    // Deleting reaches the disk at once, and files are private. A damaged file costs only its damaged lines.
    let data = place.0.join("dane");
    let start = std::time::Instant::now();
    while std::fs::metadata(data.join("history")).unwrap().len() + std::fs::metadata(data.join("cookies")).unwrap().len() > 0 {
        assert!(start.elapsed() < Duration::from_secs(3));
        d.browser.tick(std::time::Instant::now());
        std::thread::sleep(Duration::from_millis(5));
    }
    run(&mut d, &format!("open {base}/ciastka"));
    d.browser.finish();
    #[cfg(unix)]
    for (name, mode) in [("", 0o700), ("history", 0o600), ("cookies", 0o600), ("bookmarks", 0o600)] {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(data.join(name)).unwrap().permissions().mode() & 0o777, mode, "{name}");
    }
    for name in ["history", "cookies", "bookmarks"] {
        let old = std::fs::read(data.join(name)).unwrap();
        std::fs::write(data.join(name), [b"\xff\x00garbage\t\t\n", &old[..], b"\xfe\ttorn"].concat()).unwrap();
    }
    let mut d = place.driver();
    assert_eq!(cookie(&d), "trwale=1");
    run(&mut d, "key Ctrl+h");
    assert!(d.browser.locate("o0").is_some() && d.browser.locate("o1").is_none());
}

#[test]
fn settings_work_at_once_and_next_time() {
    let place = Place::new("settings");
    let (base, _) = server();
    let mut d = place.driver();
    d.browser.restore();
    run(&mut d, &format!("open {base}/\nwait\nkey Ctrl+,\nclick #start1\nclick #engine1\nclick #more\nclick #look1"));
    assert_eq!(d.browser.tab().zoom, 1.1, "an open page follows the usual zoom");
    // The system's colours no longer matter.
    d.browser.recolor(true);
    assert!(!rf_css::sheet::dark());
    // A folder chosen from the list.
    std::fs::create_dir_all(place.0.join("dom/files")).unwrap();
    run(&mut d, &format!("click #folder\npaste {}\nkey Enter\nclick #ok", place.0.join("dom/files").display()));
    assert_eq!(d.browser.settings.downloads, Some(place.0.join("dom/files")));
    // Deleting asks first, and backing out deletes nothing.
    run(&mut d, "click #wipe\nclick #keep");
    assert!(!d.browser.store.past().is_empty());
    run(&mut d, "click #wipe\nclick #wipe\nkey Escape");
    assert!(d.browser.store.past().is_empty());

    run(&mut d, &format!("key Ctrl+t\nopen {base}/wynik?a=1\nwait\nkey Ctrl+1"));
    let mut second = place.driver();
    second.browser.restore();
    assert_eq!((second.browser.tabs.len(), second.browser.page().is_none()), (1, true), "the tabs belong to the first window");
    second.browser.finish();
    d.browser.finish();
    drop(d);

    let mut d = place.driver();
    d.browser.restore();
    run(&mut d, "wait");
    assert_eq!(d.browser.settings.engine, 1);
    assert_eq!((d.browser.tabs.len(), url(&d), d.browser.tab().zoom), (2, format!("{base}/"), 1.1));
    assert!(d.browser.tabs[1].page.is_none(), "a tab nobody has looked at is not fetched");
    run(&mut d, "key Ctrl+2\nwait");
    assert_eq!(url(&d), format!("{base}/wynik?a=1"));
    // Whoever turns it off leaves no trace of the tabs.
    run(&mut d, "key Ctrl+,\nclick #start0");
    d.browser.finish();
    assert_eq!(std::fs::read_to_string(place.0.join("dane/tabs")).unwrap(), "");
}

/// Session cookies last as long as the tabs do.
#[test]
fn a_session_comes_back_with_its_tabs() {
    let ((base, _), place) = (server(), Place::new("session"));
    let file = place.0.join("dane/cookies-session");
    let cookie = |d: &Driver| d.browser.loader.client().cookies(&rf_net::Url::parse(&base).unwrap());
    let set = |d: &mut Driver, on: bool| run(d, &format!("key Ctrl+,\nclick #start{}\nkey Escape", u8::from(on)));
    let start = || {
        let mut d = place.driver();
        d.browser.restore();
        d
    };
    // Waits for the save in the background, as nothing here may depend on a tidy end.
    let until = |d: &mut Driver, there: bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while file.exists() != there && Instant::now() < end {
            run(d, "watch 0.05");
        }
        assert_eq!(file.exists(), there);
    };
    let mut d = start();
    run(&mut d, &format!("open {base}/ciastka"));
    set(&mut d, true);
    until(&mut d, true);
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
    d.browser.finish();
    let mut d = start();
    assert_eq!(cookie(&d), "trwale=1; sesja=1");
    // Another window that turns it off speaks for this one too, whatever this one saves later.
    let mut other = start();
    set(&mut other, false);
    until(&mut other, false);
    other.browser.finish();
    d.browser.loader.client().set_cookie(&rf_net::Url::parse(&base).unwrap(), "more=1");
    d.browser.finish();
    assert!(!file.exists());
    assert_eq!(cookie(&start()), "trwale=1");
    // Deleting takes them as well.
    let mut d = start();
    set(&mut d, true);
    run(&mut d, &format!("open {base}/ciastka"));
    d.browser.finish();
    assert!(std::fs::read_to_string(&file).unwrap().contains("sesja"));
    let mut d = start();
    d.browser.clear("cookies");
    d.browser.finish();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    assert_eq!(cookie(&start()), "");
    // What was left by a run that ended badly goes away at the next start, before any page.
    std::fs::write(&file, "secret").unwrap();
    std::fs::write(file.with_extension("new"), "secret").unwrap();
    std::fs::write(place.0.join("dane/settings"), "").unwrap();
    drop(place.driver());
    assert!(!file.exists() && !file.with_extension("new").exists());
}

#[test]
fn downloading_files() {
    let ((base, _), place) = (server(), Place::new("pliki"));
    let files = || {
        let mut l: Vec<String> = std::fs::read_dir(place.0.join("pobrane")).unwrap().flatten().map(|f| f.file_name().into_string().unwrap()).collect();
        l.sort();
        l
    };
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/dalej\nopen {base}/pliki\nclick #serwer\nwait"));
    // A click on the row opens the file, and the folder is one more click away.
    let file = place.0.join("pobrane/raport roczny.csv");
    run(&mut d, "key Ctrl+j\nclick #o0\nclick #f0\nkey Escape");
    assert_eq!(std::mem::take(&mut d.window), [Want::Launch(file.clone()), Want::Reveal(file)]);
    // The name can't lead out of the folder, and the tab stays on its page and in its history.
    assert_eq!((files(), url(&d)), (vec!["raport roczny.csv".to_owned()], format!("{base}/pliki")));
    assert_eq!(std::fs::metadata(place.0.join("pobrane/raport roczny.csv")).unwrap().len(), 300_000);
    assert_eq!(js(&mut d, "history.length"), "2");
    run(&mut d, "click #typ\nwait\nclick #karta\nwait\nclick #blob\nwait\nclick #wlasny\nwait");
    assert_eq!(files(), ["dane.csv", "raport roczny (1).csv", "raport roczny.csv", "typ", "zażółć.exetxt"]);
    assert_eq!((d.browser.tabs.len(), std::fs::read_to_string(place.0.join("pobrane/dane.csv")).unwrap()), (1, "a,b\n".into()));
    #[cfg(unix)]
    for f in std::fs::read_dir(place.0.join("pobrane")).unwrap().flatten() {
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&f.metadata().unwrap().permissions()) & 0o111, 0, "the file must not be executable");
    }
    run(&mut d, "key Alt+Left\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"));
    run(&mut d, "key Alt+Right\nwait");
    // A frame downloads only what the server tells to save, and nothing in a sandbox.
    run(&mut d, "js ramka.src = '/raport'; 1\nwait");
    assert_eq!(files().len(), 6);
    run(&mut d, "js ramka.src = '/typ'; 1\nwait\njs ramka.sandbox = ''; ramka.src = '/raport?2'; 1\nwait");
    assert_eq!(files().len(), 6);
    // An empty tab stays empty after a download.
    run(&mut d, &format!("key Ctrl+t\nkey Ctrl+t\nkey Ctrl+l\ntype {base}/raport\nkey Enter\nwait"));
    assert_eq!((files().len(), d.browser.tabs.len()), (7, 2));
}

#[test]
fn cancelled_downloads_and_abuse() {
    let ((base, _), place) = (server(), Place::new("przerwane"));
    let count = || std::fs::read_dir(place.0.join("pobrane")).unwrap().count();
    let until = |d: &mut Driver, done: &dyn Fn(&Driver) -> bool| {
        let start = std::time::Instant::now();
        while !done(d) {
            assert!(start.elapsed() < Duration::from_secs(10));
            d.run("move 5 600").unwrap();
            d.browser.tick(std::time::Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/pliki\nclick #powolny"));
    until(&mut d, &|d| d.browser.files.first().is_some_and(|f| f.progress().0 > 5000));
    assert_eq!((count(), d.browser.files[0].progress().1), (1, Some(9_000_000)));
    // The page keeps working, and closing the program warns first.
    assert_eq!(js(&mut d, "document.title"), "Pliki");
    run(&mut d, "key Ctrl+w");
    assert!(!d.browser.quit);
    run(&mut d, "key Ctrl+j");
    assert!(d.browser.locate("o0").is_some());
    run(&mut d, "click #x0");
    until(&mut d, &|d| !d.browser.files[0].is_running());
    assert_eq!((count(), d.browser.files[0].state()), (0, rf_engine::State::Cancelled));
    run(&mut d, "click #x0");
    assert!(d.browser.files.is_empty());
    // An error doesn't pretend to be a file, and a page can't flood the disk.
    run(&mut d, "key Escape\njs wiele(50)\nwait");
    // Threads that were already writing the surplus need a moment to clean up.
    until(&mut d, &|_| count() == 10);
    run(&mut d, "click #powolny");
    // The window doesn't know of this download yet when the program ends.
    while count() == 10 {
        std::thread::sleep(Duration::from_millis(2));
    }
    d.browser.finish();
    assert_eq!(count(), 10, "the end of the program cleans up after an interrupted download");
    // Without a downloads folder nothing reaches the disk.
    let mut d = Driver::new((900.0, 700.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {base}/pliki\nclick #wlasny\nwait"));
    assert!(d.browser.files.is_empty());
}

#[test]
fn third_party_frame_gets_no_cookies() {
    let ((base, log), place) = (server(), Place::new("ramka"));
    let other = base.replace("127.0.0.1", "localhost");
    let mut d = place.driver();
    run(&mut d, &format!("open {other}/ciastka\nopen {other}/kto?0\nopen {base}/osadza\njs druga.src = '{other}/kto?2'; 1\nwait"));
    let seen: Vec<String> = log.lock().unwrap().iter().filter(|l| l.contains(" ma ")).cloned().collect();
    assert_eq!(seen, ["/kto?0 ma [trwale=1; sesja=1]", "/kto?1 ma []", "/kto?2 ma []"]);
}

#[test]
fn sending_files() {
    let ((base, log), place) = (server(), Place::new("wysylanie"));
    let home = place.0.join("dom");
    std::fs::create_dir_all(home.join("teksty")).unwrap();
    std::fs::write(home.join("teksty/ż \"1\".txt"), "raz").unwrap();
    std::fs::write(home.join("teksty/b.txt"), "dwa").unwrap();
    std::fs::write(home.join("teksty/c.png"), "trzy").unwrap();
    std::fs::write(home.join(".ukryty"), "x").unwrap();
    let mut d = place.driver();
    for path in ["pola", "pola-js"] {
        let from = log.lock().unwrap().len();
        run(&mut d, &format!("open {base}/{path}\nclick #plik"));
        // The parent folder and one folder. A hidden file can't be seen until someone types a dot.
        let shown = |d: &Driver| (0..9).filter(|i| d.browser.locate(&format!("o{i}")).is_some()).count();
        assert_eq!(shown(&d), if path == "pola" { 2 } else { 4 });
        if path == "pola" {
            run(&mut d, "click #o1");
        }
        // The parent folder, two texts and a picture. The keyboard picks a file.
        assert_eq!(shown(&d), 4);
        run(&mut d, "type b.t\nkey Down\nkey Enter");
        assert!(d.browser.popup.is_none());
        // The second field takes only texts, but several at once.
        run(&mut d, "click #wiele");
        assert_eq!(shown(&d), 3);
        run(&mut d, "click #o1\nclick #o2\nclick #ok\nclick #wyslij\nwait");
        let body = log.lock().unwrap()[from..].iter().find(|l| l.starts_with("POST /wynik")).cloned().unwrap();
        let part = |name: &str, file: &str, data: &str| format!("name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: text/plain\r\n\r\n{data}\r\n");
        for p in [part("plik", "b.txt", "dwa"), part("wiele", "b.txt", "dwa"), part("wiele", "ż %221%22.txt", "raz")] {
            assert!(body.contains(&p), "{body}");
        }
        assert!(!body.contains("teksty") && !body.contains("dom"), "the page doesn't learn the path: {body}");
    }
    // The script knows the name and the content, and a field in a hidden element opens only after the user's click.
    run(&mut d, &format!("open {base}/pola-js\njs tajny.click(); 1\nwait"));
    assert!(d.browser.popup.is_none(), "without the user's action the popup doesn't open");
    run(&mut d, "click #przycisk\nwait\nclick #o1");
    assert_eq!(js(&mut d, "tajny.value + '|' + tajny.files.length + '|' + tajny.files[0].name + '|' + tajny.files[0].size + '|' + tajny.files[0].type + '|' + (tajny.files === tajny.files)"), "C:\\fakepath\\b.txt|1|b.txt|3|text/plain|true");
    assert_eq!(js(&mut d, "log.join()"), "i:tajny=C:\\fakepath\\b.txt,c:tajny=C:\\fakepath\\b.txt");
    run(&mut d, "js tajny.files[0].slice(1).text().then((t) => window.czesc = t); 1\nwait");
    assert_eq!(js(&mut d, "czesc"), "wa");
    // A file changed after it was chosen doesn't leak its new content.
    std::fs::write(home.join("teksty/b.txt"), "zmieniony").unwrap();
    run(&mut d, "js tajny.files[0].text().catch((e) => window.blad = e.name); 1\nwait");
    assert_eq!(js(&mut d, "blad"), "NotReadableError");
    run(&mut d, "js tajny.value = ''; 1");
    assert_eq!(js(&mut d, "tajny.files.length"), "0");
    // A typed path, and giving up.
    run(&mut d, &format!("click #plik\ntype {}\nkey Enter", home.join("teksty/c.png").display()));
    assert_eq!(js(&mut d, "plik.files.length"), "0", "a typed path only points at the file");
    run(&mut d, "key Enter\nclick #plik\nkey Escape");
    assert_eq!(js(&mut d, "plik.files[0].type"), "image/png");
}

#[test]
fn calendar_slider_and_colour() {
    let ((base, _), place) = (server(), Place::new("pola"));
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/pola-js"));
    // A page without scripts opens it too.
    run(&mut d, &format!("open {base}/pola\nclick #dzien"));
    assert!(d.browser.popup.is_some());
    run(&mut d, &format!("key Escape\nopen {base}/pola-js"));
    // The calendar opens on an allowed day, and the arrows move it.
    let day = |s: &str| format!("d{}", rf_net::date::parse(&format!("{s} 00:00:00 GMT")).unwrap() / 86_400);
    run(&mut d, "js dzien.value = '2024-02-28'; 1\nclick #dzien\nkey Right\nkey Right\nkey Enter");
    assert_eq!(js(&mut d, "dzien.value"), "2024-03-01");
    run(&mut d, &format!("click #dzien\nclick #prev\nclick #{}", day("Thu, 01 Feb 2024")));
    assert!(d.browser.popup.is_some(), "a day before `min` can't be picked");
    run(&mut d, &format!("click #{}", day("Tue, 06 Feb 2024")));
    assert_eq!((js(&mut d, "dzien.value"), d.browser.popup.is_none()), ("2024-02-06".into(), true));
    assert_eq!(js(&mut d, "log.join(' ')"), "i:dzien=2024-03-01 c:dzien=2024-03-01 i:dzien=2024-02-06 c:dzien=2024-02-06");
    // Typing closes the calendar and goes to the field.
    run(&mut d, "click #dzien\nkey Ctrl+a\ntype 2024-07-01");
    assert_eq!((js(&mut d, "dzien.value"), d.browser.popup.is_none()), ("2024-07-01".into(), true));
    run(&mut d, "js tydzien.value = '2024-W10'; miesiac.value = '2024-11'; 1\nclick #tydzien\nkey Down\nkey Enter\nclick #miesiac\nkey Down\nkey Enter\nclick #chwila\nkey Left\nkey Enter");
    assert_eq!(js(&mut d, "[tydzien.value, miesiac.value, chwila.value].join()"), "2024-W11,2025-02,2024-05-05T07:08");
    run(&mut d, "click #dzien\nclick #clear");
    assert_eq!(js(&mut d, "dzien.value"), "");
    // The slider: its track is 200 pixels between the middles of the handle, so 40 a step.
    run(&mut d, "js log.length = 0; 1");
    let (x, y) = d.browser.locate("suwak").unwrap();
    run(&mut d, &format!("drag {} {y} {} {y}", x - 20.0, x + 65.0));
    assert_eq!((js(&mut d, "suwak.value"), js(&mut d, "log.at(-1)")), ("8".into(), "c:suwak=8".into()));
    run(&mut d, "key Right\nkey Right\nkey Home\nkey PageUp");
    assert_eq!(js(&mut d, "suwak.value"), "2");
    // The colour changes on the page at once, and `change` comes once, after closing.
    run(&mut d, "js log.length = 0; 1\nclick #kolor\nkey Tab\nkey PageDown\nkey PageDown\nkey Enter");
    assert_eq!(js(&mut d, "log.join(' ')"), "i:kolor=#ff1a1a i:kolor=#ff3333 c:kolor=#ff3333");
    run(&mut d, "click #kolor\nclick #w7\nkey Escape");
    assert_eq!(js(&mut d, "kolor.value"), "#ff3333", "Escape przywraca poprzedni kolor");
    run(&mut d, "click #kolor\nclick #hex\nkey Ctrl+a\ntype #0a0b0c\nkey Enter");
    assert_eq!(js(&mut d, "kolor.value"), "#0a0b0c");
}

#[test]
fn the_bar_carries_the_window() {
    let (mut d, _, _) = open("/");
    // The only tab moves the window too, and only a click without movement starts typing.
    run(&mut d, "drag 300 24 360 40");
    assert_eq!(std::mem::take(&mut d.window), [Want::MoveWindow]);
    assert!(d.browser.focus != Focus::Field);
    run(&mut d, "click 200 24");
    assert!(d.browser.focus == Focus::Field);
    // Dragging over an address being typed selects its text.
    run(&mut d, "drag 300 24 200 24\nkey Escape");
    assert_eq!(d.window, []);
    run(&mut d, "dblclick 600 3");
    assert_eq!(std::mem::take(&mut d.window), [Want::Maximize]);
    run(&mut d, "click #quit");
    assert!(d.browser.quit);
}

/// Sites leave out parts of a page for a browser which doesn't say how fast it was.
#[test]
fn the_page_knows_when_it_was_drawn() {
    let (mut d, _, _) = open("/locked");
    run(&mut d, "watch 0.1");
    let code = "const [n] = performance.getEntriesByType('navigation'), p = performance.getEntriesByName('first-contentful-paint'); \
        [n instanceof PerformanceNavigationTiming, n.domInteractive > 0 && n.domInteractive <= n.loadEventEnd, n.duration === n.toJSON().loadEventEnd, p.length, p[0]?.startTime > 0, performance.timing.loadEventEnd >= performance.timing.navigationStart].join()";
    assert_eq!(js(&mut d, code), "true,true,true,1,true,true");
}

/// What the user selects is what scripts read, and the other way round.
#[test]
fn scripts_and_the_user_share_the_selection() {
    let (mut d, _, _) = open("/pick");
    assert_eq!(js(&mut d, "ends()"), "|0||0|");
    run(&mut d, "fill");
    let at = js(&mut d, "const r = b.getBoundingClientRect(); [r.left + 15, r.top + 10].join(' ')");
    run(&mut d, &format!("click {at}"));
    assert_eq!(js(&mut d, "getSelection().type"), "Caret");
    run(&mut d, "key Ctrl+a");
    assert_eq!(js(&mut d, "ends()"), "one|0|four|4|one two three four");
    assert!(js(&mut d, "told").parse::<u32>().unwrap() >= 2);
    js(&mut d, "getSelection().setBaseAndExtent(b.firstChild, 3, a.firstChild, 3)");
    run(&mut d, "wait 100");
    let marks = |d: &mut Driver| d.browser.page().unwrap().selected_text();
    assert_eq!(marks(&mut d), "ne two");
    js(&mut d, "getSelection().selectAllChildren(document.body)");
    run(&mut d, "wait 100");
    assert_eq!(marks(&mut d), "one two three\n\nfour");
    js(&mut d, "getSelection().removeAllRanges()");
    run(&mut d, "wait 100");
    assert_eq!(marks(&mut d), "");
}

/// The page's own colours of selected text work without scripts too.
#[test]
fn selected_text_has_its_colours_without_scripts() {
    let (mut d, _, _) = open("/dalej");
    run(&mut d, "open data:text/html,<!doctype html><style>::selection { background: lime }</style><input id=f value=abc style='font: 40px monospace'><p id=p style='font: 40px monospace'>word\nclick #f\nkey Ctrl+a");
    let count = |d: &Driver| d.px.iter().filter(|p| **p & 0xFF_FFFF == 0x00FF00).count();
    assert!(count(&d) > 500);
    run(&mut d, "dblclick #p\ndblclick 30 110");
    assert!(count(&d) > 500);
}

/// `:target` shows a hidden part of the page, and the page goes there, whether a script takes part or not.
#[test]
fn the_target_of_a_link_is_styled() {
    let (mut d, _, _) = open("/target");
    let state = |d: &mut Driver| {
        run(d, "wait 100");
        let p = d.browser.page().unwrap();
        (p.scroll_y(), p.height())
    };
    let (_, before) = state(&mut d);
    run(&mut d, "click #go");
    assert_eq!(state(&mut d), (3000.0, before + 5000.0));
    let (mut d, _, _) = open("/target#part");
    assert_eq!(state(&mut d).0, 3000.0);
}

/// Links from search results name the words to show. The page doesn't see that part of the address.
#[test]
fn an_address_can_point_to_words() {
    let (mut d, base, _) = open("/places#:~:text=nothing%20like%20it");
    assert_eq!(js(&mut d, "at() + location.hash"), "0,0");
    run(&mut d, &format!("open {base}/places#:~:text=in-,FAR"));
    let y: f32 = js(&mut d, "scrollY").parse().unwrap();
    assert!((4500.0..5000.0).contains(&y), "{y}");
    js(&mut d, "scrollTo(0, 0); location.hash = '#:~:text=far'");
    assert_eq!(js(&mut d, "at() + location.hash"), "0,0");
}

/// Links and scripts bring an element to its place in every area around it, below what covers their edges.
#[test]
fn rectangles_of_fixed_and_layered_elements() {
    let (mut d, _, _) = open("/layers");
    let at = "[a, b, c, e].map((e) => e.getBoundingClientRect().y).join()";
    assert_eq!(js(&mut d, at), "5,6,17,800");
    assert_eq!(js(&mut d, &format!("scrollTo(0, 300); port.scrollTop = 40; {at}")), "5,6,-283,460");
}

#[test]
fn elements_are_brought_to_their_place() {
    let (mut d, _, _) = open("/places");
    run(&mut d, "click #go2");
    assert_eq!(js(&mut d, "at()"), "4925,0");
    js(&mut d, "scrollTo(0, 0)");
    let top: f32 = js(&mut d, "list.getBoundingClientRect().top").parse().unwrap();
    run(&mut d, "click #go3");
    assert_eq!(js(&mut d, "at()"), format!("{},900", (top - 60.0).round()));
    assert_eq!(js(&mut d, "scrollTo(0, 0); list.scrollTop = 0; document.getElementById('in').scrollIntoView({ block: 'center' }); list.scrollTop"), "820");
    assert_eq!(js(&mut d, "document.getElementById('in').scrollIntoView({ block: 'nearest', inline: 'end' }); [list.scrollTop, list.scrollLeft].join()"), "820,600");
    assert_eq!(js(&mut d, "list.scrollTop = 830; document.getElementById('in').scrollIntoViewIfNeeded(); list.scrollTop"), "830");
    assert_eq!(js(&mut d, "try { far.scrollIntoView({ block: 'middle' }) } catch (e) { e.name }"), "TypeError");
}

/// `overflow: hidden` on the page stops the reader but not the scripts.
#[test]
fn a_locked_page_scrolls_only_by_script() {
    let (mut d, _, _) = open("/locked");
    assert_eq!(js(&mut d, "document.documentElement.scrollHeight"), "30000");
    assert_eq!(js(&mut d, "scrollTo(0, 500); scrollY"), "500");
    run(&mut d, "wheel 90 400 300\nflick 60 400 300\nkey End");
    assert_eq!(js(&mut d, "scrollY"), "500");
}

#[test]
fn a_sheet_for_print_can_be_switched_on() {
    let (mut d, _, _) = open("/locked");
    assert_eq!(js(&mut d, "shape()"), "50,false,2");
    // Old polyfills give every list the iterator of an array.
    assert_eq!(js(&mut d, "StyleSheetList.prototype[Symbol.iterator] = function () { return [].values.call(this) }; [...document.styleSheets].map(s => s.cssRules.length).join()"), "1,1");
    assert_eq!(js(&mut d, "document.querySelectorAll('link')[1].media = ''; shape()"), "50,true,2");
}

#[test]
fn a_flick_keeps_the_page_rolling() {
    let (mut d, _, _) = open("/tall");
    let y = |d: &Driver| d.browser.page().unwrap().scroll_y();
    run(&mut d, "flick 60 400 300");
    let rolled = y(&d);
    assert!(rolled > 500.0, "{rolled}");
    run(&mut d, "flick -20 400 300");
    assert!(y(&d) < rolled - 100.0);
    // The end of the page stops the roll.
    run(&mut d, "flick -600 400 300");
    assert_eq!(y(&d), 0.0);
}

#[test]
fn a_crash_costs_only_its_own_page() {
    let (mut d, base, _) = open("/dalej");
    run(&mut d, &format!("key Ctrl+t\nopen {base}/"));
    assert!(d.browser.crashed());
    run(&mut d, "wait");
    assert_eq!((d.browser.page().unwrap().title.as_str(), url(&d)), ("This page crashed", format!("{base}/")));
    run(&mut d, "click #again\nwait");
    assert_ne!(d.browser.page().unwrap().title, "This page crashed");
    run(&mut d, "key Ctrl+1\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"));
    assert!(d.browser.crashed() && d.browser.crashed() && !d.browser.crashed(), "a fault that keeps coming back ends the program");
}

#[test]
fn an_empty_tab_is_ready_to_type() {
    let ((base, _), place) = (server(), Place::new("start"));
    let mut d = place.driver();
    // The first frame already has the lion and the field with the keyboard.
    let (x, y) = d.browser.locate("field").unwrap();
    assert!(y > 300.0 && d.pixel((x + 100.0, y)) == 0xFFFFFF && d.pixel((x, y - 200.0)) == 0xF1F1EF);
    run(&mut d, &format!("type {base}/dalej\nkey Enter\nwait"));
    assert_eq!(url(&d), format!("{base}/dalej"));
    assert!(d.browser.locate("field").unwrap().1 < 48.0, "with a page open the field is back in the bar");
    // Clicking beside the field, zooming and Escape leave a new tab ready to type, and every new tab starts clean.
    run(&mut d, "key Ctrl+t\nkey Ctrl++\ntype x\nclick 100 300\ntype y\nkey Ctrl+a\nkey Ctrl+c");
    assert_eq!(d.clipboard, "xy");
    run(&mut d, "key Escape\ntype z\nkey Ctrl+t\ntype dale\nkey Down\nkey Enter\nwait");
    assert_eq!((d.browser.tabs.len(), url(&d)), (3, format!("{base}/dalej")), "suggestions work there too");
    run(&mut d, "key Ctrl+l\ntype about:blank\nkey Enter\nwait");
    assert_eq!(url(&d), "about:blank");
}

#[test]
fn tabs_follow_the_mouse() {
    let (mut d, base, _) = open("/dalej");
    for path in ["/zielona", "/tall", "/typ2", "/statyczna"] {
        run(&mut d, &format!("key Ctrl+t\nopen {base}{path}"));
    }
    let order = |d: &Driver| d.browser.tabs.iter().map(|t| t.page.as_ref().unwrap().url.path.clone()).collect::<Vec<_>>().join(" ");
    let id = |d: &Driver, i: usize| d.browser.tabs[i].id;
    // Dragging puts the first tab in the third place. The window stays where it is.
    run(&mut d, "key Ctrl+1\nmove 300 400");
    let (first, third) = (d.browser.locate(&format!("t{}", id(&d, 0))).unwrap(), d.browser.locate(&format!("t{}", id(&d, 2))).unwrap());
    run(&mut d, &format!("drag {} {} {} {}", first.0, first.1, third.0, third.1));
    assert_eq!((order(&d).as_str(), d.browser.at), ("/zielona /tall /dalej /typ2 /statyczna", 2));
    assert_eq!(d.window, []);
    // A tab opened again returns to its place.
    run(&mut d, "key Ctrl+2\nkey Ctrl+w\nkey Ctrl+4\nkey Ctrl+Shift+t\nwait");
    assert_eq!((order(&d).as_str(), d.browser.at), ("/zielona /tall /dalej /typ2 /statyczna", 1));
    run(&mut d, "key Ctrl+3");
    // Closing with the mouse leaves the next cross under the pointer, however many tabs are left.
    let next = format!("move #t{}", id(&d, 1));
    run(&mut d, &next);
    let cross = d.browser.locate(&format!("x{}", id(&d, 1))).unwrap();
    for left in [4, 3, 2] {
        run(&mut d, &format!("click {} {}", cross.0, cross.1));
        assert_eq!(d.browser.tabs.len(), left);
    }
    assert_eq!(order(&d), "/zielona /statyczna");
    run(&mut d, "move 300 400\nkey Ctrl+Shift+T\nwait");
    assert_eq!(d.browser.tabs.len(), 3);
    // The first click on a tab shows it, the next one opens its address, and dragging it does neither.
    let first = d.browser.locate(&format!("t{}", id(&d, 0))).unwrap();
    run(&mut d, &format!("click {} {}", first.0, first.1));
    assert_eq!((d.browser.at, d.browser.focus), (0, Focus::Page));
    run(&mut d, &format!("drag {} {} {} {}", first.0, first.1, first.0 + 20.0, first.1));
    assert_eq!((d.browser.at, d.browser.focus), (0, Focus::Page));
    run(&mut d, "click #field");
    assert_eq!(d.browser.focus, Focus::Field);
    run(&mut d, "key Escape\nmiddle #field");
    assert_eq!(d.browser.tabs.len(), 2);
}

/// Whatever the number of tabs, nothing runs out of the window and switching moves nothing.
#[test]
fn tabs_fit_in_the_window() {
    for window in [360.0, 800.0, 1280.0, 1920.0] {
        for n in 1..=60 {
            let s = ui::Strip::new(n, window, 0.0);
            let end = s.start + s.step() * s.fit as f32 + 32.0;
            assert!(s.width >= 24.0 && s.fit >= 1 && s.apart.is_none_or(|a| a >= 64.0), "{n} in {window}: {s:?}");
            assert!(end <= window - 70.0, "{n} in {window} end at {end}");
        }
    }
    let (mut d, base, _) = open("/dalej");
    for _ in 0..39 {
        d.browser.new_tab(None, true);
    }
    run(&mut d, "size 1000 600");
    // Every tab can be brought into view, and the active one comes by itself.
    let place = |d: &Driver, i: usize| d.browser.locate(&format!("t{}", d.browser.tabs[i].id));
    assert!(place(&d, 39).is_some() && place(&d, 0).is_none());
    for _ in 0..40 {
        run(&mut d, "wheel -100 500 20");
    }
    let spot = place(&d, 3).unwrap();
    // The same place is the same tab, however often it is clicked.
    for _ in 0..2 {
        run(&mut d, &format!("click {} {}", spot.0, spot.1));
        assert_eq!((d.browser.at, place(&d, 3)), (3, Some(spot)));
    }
    let first = place(&d, 0).unwrap();
    run(&mut d, &format!("click {} {}", first.0, first.1));
    assert_eq!((url(&d), place(&d, 3)), (format!("{base}/dalej"), Some(spot)));
}

/// A tab comes back with everything it went through, also after a restart.
#[test]
fn a_tab_comes_back_as_it_was() {
    let ((base, _), place) = (server(), Place::new("history"));
    let mut d = place.driver();
    d.browser.settings.restore = true;
    run(&mut d, &format!("open {base}/dalej\nopen {base}/tall\nwheel 700 300 300\nopen {base}/zielona\nkey Alt+Left\nwait\nkey Ctrl+t\nopen {base}/typ2"));
    let whole = |d: &mut Driver| {
        assert_eq!((url(d), d.browser.page().unwrap().scroll_y()), (format!("{base}/tall"), 700.0));
        run(d, "key Alt+Right\nwait");
        assert_eq!(url(d), format!("{base}/zielona"));
        run(d, "key Alt+Left\nwait\nkey Alt+Left\nwait");
        assert_eq!(url(d), format!("{base}/dalej"));
        run(d, "key Alt+Right\nwait");
    };
    run(&mut d, "key Ctrl+1\nkey Ctrl+w\nkey Ctrl+Shift+t\nwait");
    assert_eq!((d.browser.tabs.len(), d.browser.at), (2, 0));
    whole(&mut d);
    d.browser.finish();
    drop(d);
    let mut d = place.driver();
    d.browser.settings.restore = true;
    d.browser.restore();
    run(&mut d, "wait");
    assert_eq!((d.browser.tabs.len(), d.browser.at), (2, 0));
    whole(&mut d);
}

/// The keyboard reaches every button of the bar.
#[test]
fn the_bar_without_a_mouse() {
    let (mut d, base, _) = open("/dalej");
    run(&mut d, &format!("open {base}/statyczna\nkey Ctrl+l\nkey Escape\nkey Ctrl+l\nkey Shift+Tab"));
    assert_eq!((d.browser.focus, d.browser.ring.as_str()), (Focus::Bar, "reload"));
    run(&mut d, "key Left\nkey Enter\nwait");
    assert_eq!((url(&d), d.browser.focus), (format!("{base}/dalej"), Focus::Page));
    run(&mut d, "key Ctrl+l\nkey Tab");
    assert_eq!((d.browser.focus, d.browser.ring.as_str()), (Focus::Bar, "star"));
    run(&mut d, "key Enter");
    assert!(d.browser.store.starred(&format!("{base}/dalej")));
    run(&mut d, "key Right\nkey Right\nkey Right");
    assert_eq!(d.browser.ring, "books");
    run(&mut d, "key Enter");
    assert!(d.browser.popup.is_some());
    run(&mut d, "key Escape");
    assert_eq!((d.browser.popup.is_none(), d.browser.focus), (true, Focus::Bar));
    run(&mut d, "key Shift+Tab");
    assert_eq!(d.browser.focus, Focus::Field);
    run(&mut d, "key Tab\nkey Tab");
    assert_eq!(d.browser.focus, Focus::Page);
}

/// Dragging is smooth: the tab stays under the hand, the passed ones glide, and then everything stands still.
#[test]
fn a_dragged_tab_follows_the_hand() {
    let (mut d, base, _) = open("/dalej");
    run(&mut d, &format!("key Ctrl+t\nopen {base}/tall\nkey Ctrl+t\nopen {base}/typ2\nkey Ctrl+1"));
    let x = |d: &Driver, i: usize| d.browser.locate(&format!("t{}", d.browser.tabs[i].id)).unwrap().0;
    let (a, b) = (x(&d, 0), x(&d, 1));
    d.browser.moved((a, 20.0));
    d.browser.press(false);
    d.browser.moved((a + 100.0, 20.0));
    d.draw();
    assert_eq!((x(&d, 0), x(&d, 1)), (a + 100.0, b));
    d.browser.moved((a + 150.0, 20.0));
    assert!(d.browser.tabs[0].slide == b - a && d.browser.needs_draw(), "the passed tab starts from where it was");
    d.draw();
    assert_eq!((x(&d, 1), d.browser.at), (a + 150.0, 1), "the places are swapped");
    assert_eq!(x(&d, 0), a);
    d.browser.release(false);
    d.browser.settle();
    d.draw();
    assert_eq!((x(&d, 0), x(&d, 1), d.browser.needs_draw()), (a, b, false));
}

/// A black drawing is swapped on a dark bar only, and one with its own background never.
#[test]
fn icons_can_be_seen_on_the_bar() {
    let svg = |body: &str| format!("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>{body}</svg>").replace('#', "%23");
    let fonts = rf_text::Fonts::system();
    let black = svg("<circle cx='8' cy='8' r='7'/>");
    assert!(!ui::lost(&black, &fonts));
    assert!(ui::lost(&svg("<circle cx='8' cy='8' r='7' fill='#fff'/>"), &fonts));
    assert!(!ui::lost(&svg("<rect width='16' height='16' fill='#fff'/><circle cx='8' cy='8' r='5' fill='#f60'/>"), &fonts));
}

#[test]
fn scripts_cant_read_sheets_from_another_server() {
    let (mut d, ..) = open("/sheets");
    let read = "js [...document.styleSheets].map(s => { try { return s.cssRules.length } catch (e) { return e.name } }).join()";
    assert_eq!(run(&mut d, read), "2,SecurityError,0");
    let color = "js getComputedStyle(document.body).color";
    run(&mut d, "js document.styleSheets[0].disabled = true");
    assert_eq!(run(&mut d, color), "rgb(1, 2, 3)", "it still works on the page");
    run(&mut d, "js document.styleSheets[1].disabled = true");
    assert_eq!(run(&mut d, color), "rgb(0, 0, 0)");
    run(&mut d, "js document.styleSheets[1].disabled = false\nwait");
    assert_eq!(run(&mut d, color), "rgb(1, 2, 3)");
}

#[test]
fn a_frame_at_rest_wakes_for_whatever_touches_it() {
    let (mut d, ..) = open("/layers");
    run(&mut d, "js window.got = []; onmessage = e => got.push(e.data); const f = document.createElement('iframe'); f.id = 'rest'; f.srcdoc = '<p>a<script>onmessage = e => parent.postMessage(`heard ` + e.data, `*`); onresize = () => parent.postMessage(`resized`, `*`); setTimeout(() => parent.postMessage(`late`, `*`), 600)</scr' + 'ipt>'; document.body.append(f)\nwatch 0.3");
    assert_eq!(run(&mut d, "js [f.contentDocument.readyState, got].join()"), "complete,");
    run(&mut d, "watch 0.6");
    assert_eq!(run(&mut d, "js got.splice(0).join()"), "late");
    run(&mut d, "js f.contentWindow.postMessage('one', '*')\nwatch 0.1");
    assert_eq!(run(&mut d, "js got.splice(0).join()"), "heard one");
    run(&mut d, "js f.style.width = '123px'\nwatch 0.2");
    assert_eq!(run(&mut d, "js got.splice(0).join()"), "resized");
    run(&mut d, "js { const s = f.contentDocument.createElement('script'); s.type = 'module'; s.textContent = 'parent.postMessage(`module`, `*`)'; f.contentDocument.body.append(s) }\nwatch 0.2");
    assert_eq!(run(&mut d, "js got.splice(0).join()"), "module");
    run(&mut d, "js f.contentWindow.setTimeout(() => got.push('ours'), 50)\nwatch 0.2");
    assert_eq!(run(&mut d, "js got.splice(0).join()"), "ours");
    run(&mut d, "js f.srcdoc = '<script>parent.postMessage(`anew`, `*`)</scr' + 'ipt>'\nwatch 0.2");
    assert_eq!(run(&mut d, "js got.splice(0).join()"), "anew");
}

#[test]
fn a_scrolled_page_is_shown_before_it_hears_about_it() {
    let (mut d, ..) = open("/layers");
    run(&mut d, "js window.n = 0; addEventListener('scroll', () => n++); requestAnimationFrame(function f() { requestAnimationFrame(f) })\nwheel 50 100 100");
    assert_eq!(run(&mut d, "js [scrollY > 0, n].join()"), "true,0");
    run(&mut d, "watch 0.05");
    assert_eq!(run(&mut d, "js n > 0"), "true");
}

#[test]
fn scrolling_ends_once() {
    let (mut d, ..) = open("/layers");
    run(&mut d, "js window.ends = 0; window.moves = 0; addEventListener('scrollend', () => ends++); addEventListener('scroll', () => moves++)\nmove 100 100\nride 2 0.3");
    assert_eq!(run(&mut d, "js [moves > 5, ends].join()"), "true,0");
    run(&mut d, "watch 0.3");
    assert_eq!(run(&mut d, "js ends"), "1");
}

#[test]
fn load_waits_for_ordinary_pictures_only() {
    for (path, order) in [("/late", "plain,page,lazy"), ("/late-drawing", "lazy,plain,page")] {
        let (mut d, ..) = open(path);
        run(&mut d, "watch 1");
        assert_eq!(run(&mut d, "js log.join()"), order, "{path}");
    }
}

#[test]
fn a_known_site_is_completed() {
    let ((base, _), place) = (server(), Place::new("complete"));
    let mut d = place.driver();
    let site = base.trim_start_matches("http://");
    run(&mut d, &format!("open {base}/dalej\nkey Ctrl+t\ntype 12"));
    assert_eq!(d.browser.field().unwrap().page.text_in("field"), site);
    // Deleting takes the offer away and doesn't bring it back, and the next letter goes on where the user was.
    run(&mut d, "key Backspace");
    assert_eq!(d.browser.field().unwrap().page.text_in("field"), "12");
    run(&mut d, "type 7");
    assert_eq!(d.browser.field().unwrap().page.text_in("field"), site);
    run(&mut d, "key Enter\nwait");
    assert_eq!(url(&d), format!("{base}/"), "the same scheme as before");
    // Tab goes round the suggestions: the site, a search for what was typed, and pages.
    run(&mut d, "key Ctrl+t\ntype 12\nkey Tab");
    assert_eq!(d.browser.popup.as_ref().unwrap().at, Some(1));
    run(&mut d, "key Shift+Tab");
    assert_eq!(d.browser.popup.as_ref().unwrap().at, Some(0));
    d.clipboard = format!(" {base}/zielona\n");
    run(&mut d, "key Ctrl+l\nright #field");
    let at = match &d.browser.popup.as_ref().unwrap().kind {
        crate::popup::Kind::Menu(all) => all.iter().position(|i| i.0 == "Paste and go").unwrap(),
        _ => panic!("no menu"),
    };
    run(&mut d, &format!("click #o{at}\nwait"));
    assert_eq!(url(&d), format!("{base}/zielona"));
}

/// A click counts even when the bar is built anew between the press and the release, as it is while a page loads.
#[test]
fn a_click_survives_a_change_of_the_bar() {
    let (mut d, base, _) = open("/dalej");
    run(&mut d, &format!("open {base}/skrypty\nmove #back"));
    d.browser.press(false);
    run(&mut d, "js document.title = 'other'; 1");
    d.browser.release(false);
    run(&mut d, "wait");
    assert_eq!(url(&d), format!("{base}/dalej"));
}

#[test]
fn menus_do_what_they_say() {
    let (mut d, base, _) = open("/dalej");
    let item = |d: &Driver, label: &str| match &d.browser.popup.as_ref().unwrap().kind {
        crate::popup::Kind::Menu(all) => format!("click #o{}", all.iter().position(|i| i.0 == label).unwrap_or_else(|| panic!("{label} is not in {all:?}"))),
        _ => panic!("no menu"),
    };
    run(&mut d, "right #nowa");
    let click = item(&d, "Open link in new tab");
    run(&mut d, &format!("{click}\nwait"));
    assert_eq!((d.browser.tabs.len(), d.browser.at), (2, 0), "a new tab from the menu waits in the background");
    run(&mut d, "right #nowa");
    let click = item(&d, "Copy link address");
    run(&mut d, &click);
    assert_eq!(d.clipboard, format!("{base}/"));
    // The keyboard works too, and Escape closes the menu.
    run(&mut d, "dblclick #tu\nright #tu\nkey Down\nkey Enter");
    assert_eq!(d.clipboard, "Następna");
    run(&mut d, "right #tu\nkey Escape");
    assert!(d.browser.popup.is_none());
    let tab = d.browser.tabs[1].id;
    run(&mut d, &format!("right #t{tab}"));
    let click = item(&d, "Close other tabs");
    // It may still have been loading in the background.
    run(&mut d, &format!("{click}\nwait"));
    assert_eq!((d.browser.tabs.len(), url(&d)), (1, format!("{base}/")));
    // A field gets text from the clipboard.
    run(&mut d, "right #imie");
    let click = item(&d, "Paste");
    run(&mut d, &click);
    assert_eq!(d.browser.page().unwrap().text_in("imie"), "Następna");
    run(&mut d, "click #books");
    let click = item(&d, "New tab");
    run(&mut d, &format!("{click}\ntype x"));
    assert_eq!((d.browser.tabs.len(), d.browser.focus), (2, Focus::Field));
}

#[test]
fn fingers_go_back_and_zoom() {
    let (mut d, base, _) = open("/dalej");
    run(&mut d, &format!("open {base}/tall\nswipe -60 400 300"));
    assert_eq!(url(&d), format!("{base}/tall"), "a short swipe changes nothing");
    run(&mut d, "swipe -200\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"));
    run(&mut d, "swipe -200\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"), "there is nothing before the first page");
    run(&mut d, "swipe 200\nwait\npinch -30");
    assert_eq!(url(&d), format!("{base}/tall"));
    let zoom = d.browser.tab().zoom;
    assert!((1.05..1.2).contains(&zoom), "{zoom}");
}

/// The screen asks for the frames of a page that moves. An alarm set for "now" would spin between them, a whole core for one small box.
/// What only makes the next frame faster is kept for two seconds.
#[test]
fn moving_and_blurred_pages_let_the_processor_sleep() {
    let (mut d, _, _) = open("/dalej");
    run(&mut d, "open data:text/html,<style>@keyframes a { to { translate: 90px } } div { width: 9px; height: 9px; background: red; animation: a 1s infinite }</style><div>\nwatch 0.2");
    assert!(d.browser.needs_draw());
    assert!(d.browser.wake_at().is_none_or(|t| t > Instant::now() + Duration::from_millis(1)));
    run(&mut d, "open data:text/html,<style>div { filter: blur(5px); background: red; height: 600px }</style><div>\nwait\nwatch 0.2");
    assert!(d.browser.keeps_pixels());
    run(&mut d, "watch 3");
    assert!(!d.browser.keeps_pixels());
}

#[test]
fn zooming_holds_what_is_under_the_fingers() {
    let (mut d, _, _) = open("/dalej");
    let rows: String = (0..60).map(|i| format!("<p id=r{i}>Row {i} {}", "with words that wrap in a narrow window ".repeat(5))).collect();
    run(&mut d, &format!("open data:text/html,<!doctype html><body>{rows}\nwheel 700 400 300\nwait"));
    let row = (0..60).map(|i| format!("r{i}")).find(|r| d.browser.locate(r).is_some_and(|at| (at.1 - 300.0).abs() < 30.0)).unwrap();
    let at = d.browser.locate(&row).unwrap();
    let height = d.browser.page().unwrap().height();
    run(&mut d, &format!("move {} {}\npinch -60 6", at.0, at.1));
    assert_eq!((d.browser.tab().zoom, d.browser.page().unwrap().height()), (1.0, height), "the layout waits for the fingers");
    assert!(d.browser.wake_at().is_some());
    for dy in ["0", "150", "-70"] {
        run(&mut d, &format!("pinch {dy}"));
        let now = d.browser.locate(&row).unwrap();
        // The middle of a paragraph with another number of lines is not exactly the middle of the line that is held.
        assert!((now.1 - at.1).abs() < 25.0, "pinch {dy}: {at:?} is now at {now:?}, zoom {}", d.browser.tab().zoom);
    }
    run(&mut d, "pinch 500");
    assert_eq!(d.browser.tab().zoom, 0.3);
    run(&mut d, "key Ctrl+0\npinch -8");
    assert!(d.browser.tab().zoom == 1.03 && d.browser.locate("zoom").is_some(), "the bar tells about every size but the usual one");
}

#[test]
fn details_open_and_close() {
    let (mut d, _, _) = open("/dalej");
    for script in ["", "<script>said = ''; a.ontoggle = () => said += a.open</script>"] {
        run(&mut d, &format!("open data:text/html,<!doctype html><style>body {{ margin: 0 }}</style><details id=a>first line</details><details id=b><summary>S</summary>x</details><p id=p>end</p>{script}\nwait"));
        let place = |d: &Driver| d.browser.locate("p").unwrap().1;
        let shut = place(&d);
        // Closed, the first one is only its label.
        let (x, label) = d.browser.locate("a").unwrap();
        // The label, the content, and the label again.
        for (y, open) in [(label, true), (label + 18.0, true), (label, false)] {
            run(&mut d, &format!("click {x} {y}\nwait"));
            assert_eq!(place(&d) > shut + 10.0, open, "{script} {y}");
        }
        run(&mut d, "click #b\nwait");
        assert!(place(&d) > shut + 10.0, "{script} a summary");
        if !script.is_empty() {
            assert_eq!(js(&mut d, "said"), "truefalse");
        }
    }
}

#[test]
fn a_page_that_fails_offers_a_way_out() {
    let (mut d, base, _) = open("/dalej");
    let dead = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    run(&mut d, &format!("open http://{dead}/"));
    assert_eq!((d.browser.page().unwrap().title.as_str(), url(&d)), ("The site refused the connection", format!("http://{dead}/")));
    assert!(d.browser.locate("again").is_some());
    run(&mut d, "key Alt+Left\nwait");
    assert_eq!(url(&d), format!("{base}/dalej"));
    // A server that hangs up hasn't lied about who it is.
    let rude = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = rude.local_addr().unwrap();
    std::thread::spawn(move || rude.incoming().for_each(|s| _ = s.map(|mut s| s.read(&mut [0; 4096]))));
    run(&mut d, &format!("open https://{at}/"));
    assert_eq!(d.browser.page().unwrap().title, "The site closed the connection");
}

#[test]
fn waiting_for_a_sheet_draws_nothing() {
    let (mut d, _, _) = open("/dalej");
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let page = format!("data:text/html,<!doctype html><link rel=stylesheet href=http://{}/a.css><p>text<script>1</script>", silent.local_addr().unwrap());
    d.browser.open(ui::address(&page, ui::ENGINES[0].1).unwrap().into());
    let mut drawn = 0;
    for _ in 0..200 {
        d.browser.tick(Instant::now());
        if d.browser.needs_draw() {
            d.draw();
            drawn += 1;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!d.browser.page().unwrap().ready(), "the sheet never comes");
    assert!(drawn < 40, "{drawn} frames with nothing new");
}

#[test]
fn a_full_screen_belongs_to_the_page() {
    let (mut d, base, _) = open("/zielona");
    let green = |d: &Driver, y: f32| d.pixel((450.0, y)) == 0x00FF00;
    run(&mut d, "move 400 300\nfill");
    assert!(green(&d, 1.0));
    run(&mut d, "move 400 1");
    assert!(!green(&d, 1.0) && green(&d, 60.0), "the mouse at the edge calls the bar");
    run(&mut d, "move 400 300");
    assert!(green(&d, 1.0));
    run(&mut d, "key Ctrl+l");
    assert!(!green(&d, 1.0));
    run(&mut d, "key Escape\nfill off");
    assert!(!green(&d, 1.0));
    // Dark colours reach the interface and a page that asks about them, without loading it again.
    run(&mut d, &format!("open {base}/dusk\ndark"));
    assert_eq!((d.pixel((450.0, 300.0)), d.pixel((3.0, 3.0))), (0x0000FF, 0x1B1B1A));
    run(&mut d, "light");
    assert_eq!((d.pixel((450.0, 300.0)), d.pixel((3.0, 3.0))), (0x00FF00, 0xF1F1EF));
}

/// Runs `code`, whose question the reader answers with `reader`.
fn asked(d: &mut Driver, code: &str, reader: impl Fn(&mut Browser) + 'static) -> String {
    d.browser.meanwhile.desk = Some(Rc::new(move |b, _| if b.asks() { reader(b) }));
    let out = d.browser.eval(code).unwrap_or_else(|e| e);
    d.browser.meanwhile.desk = None;
    assert!(!d.browser.asks());
    out
}

#[test]
fn a_script_waits_for_the_readers_answer() {
    let (mut d, _, _) = open("/busy");
    let click = |id: &'static str| move |b: &mut Browser| {
        // A click beside the question does nothing.
        b.moved((5.0, 400.0));
        b.press(false);
        b.release(false);
        assert!(b.asks());
        b.moved(b.locate(id).unwrap());
        b.press(false);
        b.release(false);
    };
    let key = |k: Key| move |b: &mut Browser| b.key(k.clone());
    assert_eq!(asked(&mut d, "confirm('Delete?')", click("ok")), "true");
    assert_eq!(asked(&mut d, "confirm('Delete?')", click("no")), "false");
    assert_eq!(asked(&mut d, "confirm('Delete?')", key(Key::Enter)), "true");
    assert_eq!(asked(&mut d, "confirm('Delete?')", key(Key::Escape)), "false");
    assert_eq!(asked(&mut d, "String(alert('a\\nb'))", key(Key::Enter)), "undefined");
    assert_eq!(asked(&mut d, "String(prompt('Name', 'old'))", key(Key::Escape)), "null");
    assert_eq!(asked(&mut d, "prompt('Name', 'old')", key(Key::Enter)), "old");
    let typed = |b: &mut Browser| {
        b.mods.ctrl = true;
        b.key(Key::Text("a".into()));
        b.mods.ctrl = false;
        b.insert("Żó");
        b.key(Key::Text(" ".into()));
        b.key(Key::Text("w".into()));
        b.key(Key::Enter);
    };
    assert_eq!(asked(&mut d, "prompt('Name', 'old')", typed), "Żó w");
    assert_eq!(js(&mut d, "clicks"), "0", "the page got none of the clicks");
    // Another tab is a refusal, and so is a page that has asked enough.
    assert_eq!(asked(&mut d, "confirm(1)", |b| b.new_tab(None, true)), "false");
    run(&mut d, "key Ctrl+w");
    let times = Rc::new(Cell::new(0));
    let seen = times.clone();
    let out = asked(&mut d, "[confirm(1), confirm(2), confirm(3)].join()", move |b| {
        seen.set(seen.get() + 1);
        b.answer_question("enough");
    });
    assert_eq!((out.as_str(), times.get()), ("false,false,false", 1));
}

/// A page with something unsaved may keep the reader, but only when the reader has done something there.
#[test]
fn leaving_a_page_with_something_unsaved() {
    let (mut d, base, _) = open("/busy");
    let times = Rc::new(Cell::new(0));
    // The driver takes its own desk away after every wait, so ours is set before each step.
    let answer = |d: &mut Driver, id: &'static str| {
        let seen = times.clone();
        d.browser.meanwhile.desk = Some(Rc::new(move |b, _| if b.asks() { seen.set(seen.get() + 1); b.answer_question(id) }));
    };
    answer(&mut d, "no");
    js(&mut d, "onbeforeunload = () => 'wait'; 0");
    run(&mut d, &format!("open {base}/dalej\nopen {base}/busy"));
    assert_eq!(times.get(), 0, "the reader did nothing there");
    js(&mut d, "addEventListener('beforeunload', (e) => { e.returnValue = 'wait'; }); 0");
    run(&mut d, "click 5 600");
    for step in [&*format!("open {base}/dalej"), "key Ctrl+r", "key Alt+Left", "key Ctrl+q", "key Ctrl+w"] {
        let before = times.get();
        answer(&mut d, "no");
        run(&mut d, step);
        assert_eq!((times.get(), d.browser.quit), (before + 1, false), "{step}");
        assert!(d.browser.tab().url().ends_with("/busy"), "{step}");
    }
    // Another tab can be closed, and this one asks also from the background.
    answer(&mut d, "no");
    run(&mut d, "key Ctrl+t\nkey Ctrl+w");
    assert_eq!(times.get(), 5);
    answer(&mut d, "no");
    d.browser.new_tab(None, true);
    d.browser.close_others(d.browser.tabs[1].id);
    assert_eq!((d.browser.tabs.len(), d.browser.at, times.get()), (2, 0, 6), "the page that asks comes to the front");
    answer(&mut d, "ok");
    run(&mut d, &format!("open {base}/dalej"));
    assert_eq!(times.get(), 7);
    assert!(d.browser.tab().url().ends_with("/dalej"));
    d.browser.meanwhile.desk = None;
}

#[test]
fn a_carousel_moved_by_a_transform_gets_its_lazy_pictures() {
    let (mut d, _, _) = open("/carousel");
    run(&mut d, "wait");
    let here = |d: &mut Driver| js(d, "[...document.images].map((i) => i.naturalWidth > 0 ? 1 : 0).join('')");
    assert_eq!(here(&mut d), "111000");
    js(&mut d, "belt.style.transform = 'translateX(-1800px)'; 0");
    run(&mut d, "wait");
    assert_eq!(here(&mut d), "111110");
}

#[test]
fn a_module_is_fetched_from_the_base_address() {
    let (mut d, _, log) = open("/deep/base");
    run(&mut d, "wait");
    let asked = log.lock().unwrap().join("\n");
    assert!(asked.contains("/named") && !asked.contains("/deep/named"), "{asked}");
}

#[test]
fn a_map_takes_the_wheel_with_ctrl_before_the_page_is_zoomed() {
    let (mut d, _, _) = open("/busy");
    run(&mut d, "move 400 400");
    js(&mut d, "seen = []; addEventListener('wheel', take = (e) => { seen.push(e.ctrlKey, e.deltaY); e.preventDefault(); }, { passive: false })");
    d.browser.mods.ctrl = true;
    d.browser.wheel(0.0, -100.0, false);
    d.browser.wheel(0.0, -20.0, true);
    assert_eq!(js(&mut d, "seen.join()"), "true,-100,true,-20");
    assert_eq!(js(&mut d, "devicePixelRatio"), "1", "the page has zoomed itself");
    js(&mut d, "removeEventListener('wheel', take, { passive: false })");
    d.browser.wheel(0.0, -100.0, false);
    run(&mut d, "wait");
    assert_ne!(js(&mut d, "devicePixelRatio"), "1", "nobody took it, so the browser zooms");
}

const PINNED: &str = "<!doctype html><body style='margin:0;height:5000px'><div style='position:fixed;top:900px;left:0;width:300px;height:300px;overflow:auto' id=box><button id=b>x</button><p style='height:900px'></p><button id=c>y</button></div>
<div style='position:fixed;bottom:0;transform:translateY(100%)'><button id=t>z</button></div><script>
const at = (n, how) => { scrollTo(0, 50); box.scrollTop = 0; document.activeElement.blur(); n[how](); return [scrollY, box.scrollTop > 0].join() }</script>";

/// Dialogs that take the focus slide in from under the window. The page must not run away then.
#[test]
fn the_page_does_not_scroll_to_what_is_fixed_in_the_window() {
    let (mut d, _, _) = open("/pinned");
    for how in ["focus", "scrollIntoView"] {
        assert_eq!(js(&mut d, &format!("[at(b, '{how}'), at(c, '{how}'), at(t, '{how}')].join(' ')")), "50,false 50,true 50,false", "{how}");
    }
    assert_eq!(js(&mut d, "const f = document.body.appendChild(document.createElement('iframe')), look = () => getComputedStyle(f).borderTopWidth; const was = look(); f.setAttribute('frameborder', 0); [was, look()].join()"), "2px,0px");
    // Everything else comes into view at once, in the middle of the window when it was outside.
    assert_eq!(js(&mut d, "const far = document.body.appendChild(document.createElement('input')); far.style = 'position:absolute;top:3000px;height:20px;box-sizing:border-box'; scrollTo(0, 0); far.focus({ preventScroll: true }); const still = scrollY; far.blur(); far.focus(); [still, Math.round(scrollY + innerHeight / 2)].join()"), "0,3010");
    assert_eq!(js(&mut d, "scrollTo(0, 7); far.focus(); scrollY"), "7", "it has the focus already");
}

/// Reads the head of a request and gives its path.
fn path_of(s: &std::net::TcpStream) -> String {
    let mut lines = BufReader::new(s).lines().map_while(Result::ok);
    let first = lines.next().unwrap_or_default();
    lines.take_while(|l| !l.is_empty()).for_each(drop);
    first.split(' ').nth(1).unwrap_or_default().to_owned()
}

/// A script reads an answer while the server is still sending it, and the server waits for a script that doesn't read.
#[test]
fn answers_come_in_parts() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (count, go) = (sent.clone(), Arc::new((Mutex::new(false), std::sync::Condvar::new())));
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let (count, go) = (count.clone(), go.clone());
            std::thread::spawn(move || {
                let path = path_of(&s);
                let open = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/plain\r\n";
                _ = match &*path {
                    "/drip" => {
                        _ = write!(s, "{open}Transfer-Encoding: chunked\r\n\r\n3\r\none\r\n");
                        // The rest comes only when the page has asked for something after reading the beginning.
                        let (l, bell) = &*go;
                        drop(bell.wait_timeout_while(l.lock().unwrap(), Duration::from_secs(10), |g| !*g).unwrap());
                        write!(s, "3\r\ntwo\r\n0\r\n\r\n")
                    }
                    "/go" => {
                        *go.0.lock().unwrap() = true;
                        go.1.notify_all();
                        write!(s, "{open}Content-Length: 0\r\n\r\n")
                    }
                    "/cut" => write!(s, "{open}Content-Length: 100000\r\n\r\n{}", "x".repeat(70000)),
                    "/endless" => {
                        _ = write!(s, "{open}\r\n");
                        let part = [b'x'; 64 << 10];
                        while s.write_all(&part).is_ok() {
                            count.fetch_add(part.len(), Ordering::SeqCst);
                        }
                        count.store(usize::MAX, Ordering::SeqCst);
                        Ok(())
                    }
                    _ => write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/html\r\nContent-Length: 32\r\n\r\n<!doctype html><script></script>"),
                };
            });
        }
    });
    let mut d = Driver::new((900.0, 600.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {base}/"));
    let mut js = |code: &str, over: &str| {
        run(&mut d, &format!("js {}", code.replace('\n', " ")));
        for _ in 0..400 {
            std::thread::sleep(Duration::from_millis(5));
            d.browser.tick(Instant::now());
            if run(&mut d, &format!("js String(!!({over}))")) == "true" {
                break;
            }
        }
        run(&mut d, "js out.join()")
    };
    let read = "var out = [], text = (x) => new TextDecoder().decode(x.value), r";
    let drip = format!("{read}; (async () => {{ r = (await fetch('/drip')).body.getReader(); out.push(text(await r.read())); await fetch('/go'); out.push(text(await r.read()), (await r.read()).done); }})(); 0");
    assert_eq!(js(&drip, "out.length > 2"), "one,two,true");
    let cut = "var out = []; (async () => { const a = await fetch('/cut'), b = a.clone(); for (const x of [a, b]) await x.text().catch((e) => out.push(a.status, e.name)); })(); 0";
    assert_eq!(js(cut, "out.length > 3"), "200,TypeError,200,TypeError");
    let far = format!("var out = []; fetch('{}/drip').catch((e) => out.push(e.name)); 0", base.replace("127.0.0.1", "localhost"));
    assert_eq!(js(&far, "out.length"), "TypeError");
    let stop = "var out = [], c = new AbortController(); (async () => { const a = await fetch('/endless', { signal: c.signal }); r = a.body.getReader(); await r.read(); out.push(1); })(); 0";
    assert_eq!(js(stop, "out.length"), "1");
    let now = || sent.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(1500));
    let much = now();
    std::thread::sleep(Duration::from_millis(300));
    assert!(now() == much && much < 48 << 20, "{much} B sent to a page that doesn't read, then {}", now());
    assert_eq!(js("var out = []; (async () => { try { for (;;) { await r.read(); c.abort(); } } catch (e) { out.push(e.name); } })(); 0", "out.length"), "AbortError");
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(now(), usize::MAX, "the connection is closed");
}

/// Gives the browser time until `over` is true, and then what `out` holds.
fn until(d: &mut Driver, over: &str) -> String {
    for _ in 0..1000 {
        std::thread::sleep(Duration::from_millis(5));
        d.browser.tick(Instant::now());
        if run(d, &format!("js String(!!({over}))")) == "true" {
            break;
        }
    }
    run(d, "js out.join()")
}

/// Connections that are silent most of the time: they stay, they come back, they end when nobody wants them, and there
/// may be more of them than threads for everything else.
#[test]
fn connections_that_stay_open() {
    let ended = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let heads = Arc::<Mutex<Vec<String>>>::default();
    let doors: Vec<TcpListener> = (0..14).map(|_| TcpListener::bind("127.0.0.1:0").unwrap()).collect();
    let ports: Vec<u16> = doors.iter().map(|l| l.local_addr().unwrap().port()).collect();
    for l in doors {
        let (ended, heads) = (ended.clone(), heads.clone());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let (ended, heads) = (ended.clone(), heads.clone());
                std::thread::spawn(move || {
                    let head: Vec<String> = BufReader::new(&s).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
                    let path = head[0].split(' ').nth(1).unwrap().to_owned();
                    let events = "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: text/event-stream; charset=utf-8\r\n";
                    // How long the other side keeps a silent connection.
                    let wait = |mut s: &std::net::TcpStream| {
                        _ = s.read(&mut [0; 9]);
                        ended.fetch_add(1, Ordering::SeqCst);
                    };
                    _ = match &*path {
                        "/events" => {
                            let first = !heads.lock().unwrap().iter().any(|h| h.starts_with("GET /events "));
                            heads.lock().unwrap().push(head.join("\n"));
                            if first {
                                // Pieces that end in the middle of a line, of a character and of a pair of line ends.
                                for part in [&b"\xEF\xBB\xBFretry: 20\r"[..], b"\n: a comment\r\nid: 7\nda", b"ta: za\xC5", b"\xBC\ndata:two\n\n", b"event: other\ndata\n\ndata: half"] {
                                    let part = [format!("{:x}\r\n", part.len()).as_bytes(), part, b"\r\n"].concat();
                                    _ = if part.starts_with(b"d\r\n") { write!(s, "{events}Transfer-Encoding: chunked\r\n\r\n").and_then(|_| s.write_all(&part)) } else { s.write_all(&part) };
                                    std::thread::sleep(Duration::from_millis(20));
                                }
                                write!(s, "0\r\n\r\n")
                            } else {
                                _ = write!(s, "{events}\r\ndata: again\n\n");
                                wait(&s);
                                Ok(())
                            }
                        }
                        "/silent" => {
                            _ = write!(s, "{events}\r\n");
                            wait(&s);
                            Ok(())
                        }
                        "/never" => {
                            wait(&s);
                            Ok(())
                        }
                        "/no" => write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/plain\r\nContent-Length: 0\r\n\r\n"),
                        "/chat" => {
                            let key = head.iter().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap();
                            echo(BufReader::new(s), key, "Sec-WebSocket-Protocol: echo\r\n");
                            Ok(())
                        }
                        _ => write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/html\r\nContent-Length: 32\r\n\r\n<!doctype html><script></script>"),
                    };
                });
            }
        });
    }
    let mut d = Driver::new((900.0, 600.0), 1.0, Dirs::default());
    run(&mut d, &format!("open http://127.0.0.1:{}/", ports[0]));
    let mut js = |code: &str, over: &str| {
        run(&mut d, &format!("js {}", code.replace('\n', " ")));
        until(&mut d, over)
    };
    let gone = |n: usize| (0..400).any(|_| {
        std::thread::sleep(Duration::from_millis(5));
        ended.load(Ordering::SeqCst) == n
    });
    let events = "var out = [], es = new EventSource('/events'), say = (e) => out.push(e.type + (e.data === undefined ? es.readyState : '=' + e.data.replace('\\n', '|') + '#' + e.lastEventId));
        es.onopen = es.onmessage = es.onerror = say; es.addEventListener('other', say); 0";
    assert_eq!(js(events, "out.length > 5"), "open1,message=zaż|two#7,other=#7,error0,open1,message=again#7");
    assert!(heads.lock().unwrap()[1].contains("Last-Event-ID: 7") && heads.lock().unwrap()[1].contains("Accept: text/event-stream"));
    js("es.close(); 0", "true");
    assert!(gone(1), "a closed source leaves a silent server");
    assert_eq!(js("var out = [], es = new EventSource('/no'); es.onerror = () => out.push(es.readyState); 0", "out.length"), "2");
    // Given up before the head and after it.
    let stop = "var out = [], c = new AbortController(); for (const p of ['/never', '/silent']) fetch(p, { signal: c.signal }).then(() => out.push('head')).catch((e) => out.push(e.name)); 0";
    assert_eq!(js(stop, "out.length"), "head");
    assert_eq!(js("c.abort(); 0", "out.length > 1"), "head,AbortError");
    assert!(gone(3), "requests given up leave a silent server");

    let chat = "var out = [], ws = new WebSocket('/chat', ['x', 'echo']); ws.binaryType = 'arraybuffer';
        try { ws.send('') } catch (e) { out.push(e.name) }
        ws.onopen = () => { out.push(ws.url.replace(/[0-9]+/g, ''), ws.protocol, ws.readyState); ws.send('zażółć'); ws.send(new Uint8Array([1, 2, 3]).subarray(1)); ws.close(3456, 'end'); ws.send('late'); out.push(ws.readyState); };
        ws.onmessage = (e) => out.push(typeof e.data === 'string' ? e.data : new Uint8Array(e.data).join('+')); ws.onerror = () => out.push('error');
        ws.onclose = (e) => out.push(e.code, e.reason, e.wasClean, ws.readyState, ws.bufferedAmount); 0";
    // What comes after `close()` is not for the page any more.
    assert_eq!(js(chat, "ws.readyState > 2"), "InvalidStateError,ws://...:/chat,echo,1,2,3456,end,true,3,4");
    let wrong = "var out = []; for (const a of [['ftp://a/'], ['ws://a/#b'], ['/chat', ['a', 'a']], ['/chat', 'a b'], ['http://[']]) try { new WebSocket(...a) } catch (e) { out.push(e.name) }
        ws = new WebSocket('/no'); ws.onerror = () => out.push('error'); ws.onclose = (e) => out.push(e.code, e.wasClean); 0";
    assert_eq!(js(wrong, "ws.readyState > 2"), "SyntaxError,SyntaxError,SyntaxError,SyntaxError,SyntaxError,error,1006,false");

    // More silent answers than threads that load pages.
    let many = format!("var out = [], n = 0; for (const p of {ports:?}) for (let i = 0; i < 6; i++) fetch(`http://127.0.0.1:${{p}}/silent`).then(() => n++); 0");
    js(&many, "n === 84");
    assert_eq!(js("fetch('http://127.0.0.1:1/').catch(() => out.push('still answers')); out.push(n); 0", "out.length > 1"), "84,still answers");
    run(&mut d, &format!("open http://127.0.0.1:{}/", ports[0]));
    assert!(gone(87), "{} connections of a page that was left are gone", ended.load(Ordering::SeqCst));
}

/// Which ways of asking send cookies: to the server of the page and to another one of the same site.
#[test]
fn cookies_by_way_of_asking() {
    let seen = Arc::<Mutex<std::collections::BTreeMap<String, bool>>>::default();
    let doors = [(); 2].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    let [own, far] = [0, 1].map(|i: usize| format!("http://127.0.0.1:{}", doors[i].local_addr().unwrap().port()));
    for l in doors {
        let seen = seen.clone();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let seen = seen.clone();
                std::thread::spawn(move || {
                    let head: Vec<String> = BufReader::new(&s).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
                    let get = |name: &str| head.iter().find_map(|l| l.strip_prefix(name)).unwrap_or_default();
                    let path = head[0].split(' ').nth(1).unwrap().to_owned();
                    let kind = match &*path {
                        "/" => "text/html\r\nSet-Cookie: id=7",
                        p if p.contains("events") => "text/event-stream",
                        _ => "text/javascript",
                    };
                    seen.lock().unwrap().insert(path, get("Cookie: ").contains("id=7"));
                    let body = if kind.starts_with("text/html") { "<!doctype html><script></script>" } else { "" };
                    let who = get("Origin: ");
                    _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: {who}\r\nAccess-Control-Allow-Credentials: true\r\nAccess-Control-Allow-Headers: content-type\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                });
            }
        });
    }
    let mut d = Driver::new((900.0, 600.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {own}/"));
    let ask = |base: &str, side: &str| {
        format!("(() => {{ const at = (x) => '{base}/{side}-' + x, tag = (n, x, how, module) => {{ const e = document.createElement(n); if (how !== undefined) e.crossOrigin = how; if (module) e.type = 'module'; e.src = at(x); document.head.append(e); }};
            for (const c of ['omit', 'same-origin', 'include']) fetch(at(c), {{ credentials: c }});
            fetch(at('default')); fetch(at('blind'), {{ mode: 'no-cors', credentials: 'include' }});
            navigator.sendBeacon(at('beacon'), 'a'); navigator.sendBeacon(at('beacon-json'), new Blob(['1'], {{ type: 'application/json' }}));
            for (const w of [false, true]) {{ const x = new XMLHttpRequest(); x.open('GET', at('xhr-' + w)); x.withCredentials = w; x.send(); const e = new EventSource(at('events-' + w), {{ withCredentials: w }}); e.onerror = () => e.close(); }}
            tag('script', 'script'); tag('script', 'script-anonymous', 'anonymous'); tag('script', 'script-use', 'use-credentials');
            tag('script', 'module', undefined, true); tag('script', 'module-use', 'use-credentials', true);
            tag('img', 'img'); tag('img', 'img-anonymous', ''); tag('img', 'img-use', 'use-credentials');
            new Worker(URL.createObjectURL(new Blob([`for (const c of ['omit', 'same-origin', 'include']) fetch('${{at('worker-')}}' + c, {{ credentials: c }})`])));
        }})(); 0").replace('\n', " ")
    };
    run(&mut d, &format!("js {}", ask(&own, "own")));
    run(&mut d, &format!("js {}", ask(&far, "far")));
    for _ in 0..400 {
        // The page, its icon and 22 on each side. The JSON is asked about first, without a cookie.
        let seen = seen.lock().unwrap().clone();
        if seen.len() > 45 && seen["/far-beacon-json"] {
            break;
        }
        run(&mut d, "js 0");
        std::thread::sleep(Duration::from_millis(5));
    }
    let seen = seen.lock().unwrap();
    let with = |side: &str, sent: bool| seen.iter().filter(|(p, s)| **s == sent && p.starts_with(side)).map(|(p, _)| &p[side.len()..]).collect::<Vec<_>>().join(" ");
    assert_eq!(with("/own-", false), "omit worker-omit");
    assert_eq!(with("/far-", true), "beacon beacon-json blind events-true img img-use include module-use script script-use worker-include xhr-true");
    assert_eq!(with("/far-", false), "default events-false img-anonymous module omit same-origin script-anonymous worker-omit worker-same-origin xhr-false");
}

#[test]
fn hidden_pages_know_it_and_rest() {
    let (mut d, _, _) = open("/dalej");
    let page = "<!doctype html><title>a</title><iframe id=f srcdoc='<script>top.log = []; document.addEventListener(`visibilitychange`, () => top.log.push(`frame ` + document.visibilityState))</script>'></iframe><script>
        var chain = 0, frames = 0, beats = [];
        document.onvisibilitychange = () => log.push(document.visibilityState + document.hidden + document.hasFocus());
        (function step() { chain++; setTimeout(step, 5); })();
        (function draw() { frames++; requestAnimationFrame(draw); })();
        setInterval(() => beats.push(performance.now()), 300);
    </script>";
    run(&mut d, &format!("open data:text/html,{}\nwait\nwatch 0.5", page.replace('\n', " ")));
    assert_eq!(js(&mut d, "[document.hidden, document.visibilityState, log.length, chain > 9, frames > 9].join()"), "false,visible,0,true,true");
    js(&mut d, "chain = frames = 0, beats = []");
    run(&mut d, "cover on\nwatch 2.5");
    let after = js(&mut d, "[log.join(), chain, frames < 2, beats.length].join('|')");
    let parts: Vec<&str> = after.split('|').collect();
    // Each timer runs once in every beat, and the next one of a chain waits for the beat after it.
    assert_eq!((parts[0], parts[2]), ("hiddentruefalse,frame hidden", "true"), "{after}");
    assert!((1..=5).contains(&parts[1].parse::<u32>().unwrap()) && (2..=3).contains(&parts[3].parse::<u32>().unwrap()), "{after}");
    run(&mut d, "cover off\nwatch 0.3");
    assert_eq!(js(&mut d, "log.slice(2).join() + (frames > 3)"), "visiblefalsetrue,frame visibletrue");
    // The same for a tab in the background.
    js(&mut d, "log.length = 0");
    run(&mut d, "key Ctrl+t\nwatch 0.2\nkey Ctrl+Tab\nwatch 0.2");
    assert_eq!(js(&mut d, "log.join()"), "hiddentruefalse,frame hidden,visiblefalsetrue,frame visible");
}

#[test]
fn tabs_in_the_background_let_the_processor_sleep() {
    let (mut d, base, _) = open("/dalej");
    let wakes = |d: &mut Driver| {
        let out = run(d, "watch 0.2\nwatch 2");
        out.split(" frames/s, ").nth(1).and_then(|r| r.split(' ').next()).unwrap().parse::<u32>().unwrap()
    };
    // A blank one, one with busy scripts, and a quiet one in front.
    run(&mut d, "key Ctrl+t\nwatch 0.1");
    let busy = "data:text/html,<script>for (let i = 1; i < 9; i++) setInterval(() => {}, i * 9)</script>";
    run(&mut d, &format!("key Ctrl+t\nopen {busy}\nwatch 0.1\nkey Ctrl+t\nopen {base}/dalej\nwatch 0.1"));
    let n = wakes(&mut d);
    assert!(n <= 4, "{n} times a second");
    run(&mut d, "cover on");
    let n = wakes(&mut d);
    assert!(n <= 4, "{n} times a second under a cover");
}

/// Wants a name and a password for everything but `/open` and pages of a stranger, and notes what it got.
fn router() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut lines = BufReader::new(&s).lines().map_while(Result::ok).take_while(|l| !l.is_empty());
            let path = lines.next().unwrap_or_default().split(' ').nth(1).unwrap_or("/").to_owned();
            let login = lines.filter_map(|l| l.strip_prefix("Authorization: ").map(str::to_owned)).last().unwrap_or("-".into());
            seen.lock().unwrap().push(format!("{path} {login}"));
            // "admin:tajne".
            let (status, more, body) = match path.as_str() {
                "/digest" => ("401 x", "WWW-Authenticate: Digest realm=\"x\"\r\n", "<title>no way</title>".to_owned()),
                p if p.starts_with("/stranger?") => ("200 OK", "", format!("<title>stranger</title><img src='{0}/img'><iframe src='{0}/frame'></iframe><a id=l href='{0}/link'>link</a><script>fetch('{0}/fetch', {{ credentials: 'include', mode: 'no-cors' }})</script>", &p[10..])),
                p if p.starts_with("/off?") => ("302 x", &*format!("Location: {}/landed\r\n", &p[5..]), String::new()),
                _ if login == "Basic YWRtaW46dGFqbmU=" => ("200 OK", "", "<title>inside</title><img src=/own.png><script>1</script>".into()),
                _ => ("401 x", "WWW-Authenticate: Basic realm=\"Type your bank password\"\r\n", "<title>refused</title>".into()),
            };
            let _ = write!(&s, "HTTP/1.1 {status}\r\nContent-Type: text/html\r\n{more}Connection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        }
    });
    (base, log)
}

#[test]
fn signing_in_to_a_router() {
    let ((a, seen), (b, other), place) = (router(), router(), Place::new("login"));
    let mut d = place.driver();
    let title = |d: &Driver| d.browser.page().unwrap().title.clone();
    let asked = |d: &Driver| {
        let l = d.browser.tabs[d.browser.at].login.as_ref().filter(|_| d.browser.locate("password").is_some())?;
        Some((l.url.origin(), l.refused))
    };
    let got = |log: &Arc<Mutex<Vec<String>>>, path: &str| log.lock().unwrap().iter().filter_map(|l| l.strip_prefix(path)?.strip_prefix(' ').map(str::to_owned)).last();
    // The answer of the server is on the screen, and above it a question about its address.
    run(&mut d, &format!("open {a}/x\nwait"));
    assert_eq!((asked(&d), title(&d)), (Some((a.clone(), false)), "refused".into()));
    // A wrong password brings it back, and says so.
    run(&mut d, "type admin\nkey Enter\ntype zle\nkey Enter\nwait");
    assert_eq!(asked(&d), Some((a.clone(), true)));
    // It waits for the reader who looks into another tab.
    run(&mut d, "key Ctrl+t");
    assert!(asked(&d).is_none());
    run(&mut d, "key Ctrl+w\nwait");
    run(&mut d, "type admin\nkey Tab\ntype tajne\nkey Enter\nwait");
    assert_eq!((title(&d), asked(&d)), ("inside".into(), None));
    assert_eq!(got(&seen, "/own.png").as_deref(), Some("Basic YWRtaW46dGFqbmU="));
    // It goes nowhere else, not even after a redirect. The question of the other server is about the other server.
    run(&mut d, &format!("open {a}/off?{b}\nwait"));
    assert_eq!(got(&other, "/landed").as_deref(), Some("-"));
    assert_eq!(asked(&d), Some((b.clone(), false)));
    run(&mut d, "key Escape\nwait");
    assert!(asked(&d).is_none() && title(&d) == "refused");
    // Nothing on a page of a stranger gets it or asks for it.
    run(&mut d, &format!("open {b}/stranger?{a}\nwait\nwatch 0.3"));
    for path in ["/img", "/frame", "/fetch"] {
        assert_eq!(got(&seen, path).as_deref(), Some("-"), "{path}");
    }
    assert!(asked(&d).is_none());
    // The other way of signing in isn't ours to answer.
    run(&mut d, &format!("open {b}/digest\nwait"));
    assert!(asked(&d).is_none() && title(&d) == "no way");
    // Nothing of it stays on the disk or after the program.
    d.browser.finish();
    let files = |dir: &std::path::Path| std::fs::read_dir(dir).unwrap().flatten().map(|f| f.path()).collect::<Vec<_>>();
    let mut list = files(&place.0);
    while let Some(f) = list.pop() {
        if f.is_dir() {
            list.extend(files(&f));
        } else {
            let data = std::fs::read(&f).unwrap();
            assert!(["tajne", "YWRtaW46"].iter().all(|w| !data.windows(w.len()).any(|x| x == w.as_bytes())), "{f:?}");
        }
    }
    let mut d = place.driver();
    run(&mut d, &format!("open {a}/again\nwait"));
    assert_eq!(got(&seen, "/again").as_deref(), Some("-"));
}

/// A server that notes what `Sec-Fetch-*` say about every request, and empties what a site keeps when asked for `/clear`.
fn curious() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let lines: Vec<String> = BufReader::new(&s).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
                let Some(path) = lines.first().and_then(|l| l.split(' ').nth(1)) else { return };
                let told = |n: &str| lines.iter().find_map(|l| l.strip_prefix(&format!("Sec-Fetch-{n}: "))).unwrap_or("-");
                log.lock().unwrap().push(format!("{path} {} {} {} {}", told("Site"), told("Mode"), told("Dest"), told("User")));
                let (name, rest) = path.split_once('?').unwrap_or((path, ""));
                let (head, body) = match name {
                    "/parts" => ("", format!("<!doctype html><title>parts</title><link rel=stylesheet href=/css><style>@font-face {{ font-family: f; src: url(/font) }} p {{ font-family: f }}</style><p>x<img src=/img><img src='{rest}/far'>\
                        <svg><use href='/svg#a' /></svg><iframe src=/frame></iframe><iframe sandbox srcdoc='<img src=/alone>'></iframe><iframe sandbox src=/box></iframe><script src=/js></script><script type=module src=/mod></script>\
                        <script>fetch('/fetch'); new Worker('/worker'); setTimeout(() => location.href = '/moved', 300)</script>")),
                    "/worker" => ("Content-Type: text/javascript\r\n", "importScripts('/imported'); fetch('/from-worker'); import('/late-mod')".into()),
                    "/js" | "/mod" | "/imported" | "/late-mod" => ("Content-Type: text/javascript\r\n", String::new()),
                    "/hop" => {
                        _ = write!(s, "HTTP/1.1 302 x\r\nConnection: close\r\nContent-Length: 0\r\nLocation: {rest}\r\n\r\n");
                        return;
                    }
                    "/links" => ("", format!("<!doctype html><title>links</title><a id=own href=/own>own</a> <a id=round href='{rest}'>round</a> <a id=file href=/file download>file</a> <button id=again onclick='location.reload()'>again</button>")),
                    // The picture is found ahead, while the rest of the page is still coming.
                    "/box" => ("", format!("<!doctype html><img src=/boxed>{}", " ".repeat(100_000))),
                    "/still" => ("", "<!doctype html><title>still</title><a id=on href=/on>on</a>".into()),
                    "/clear" => ("Clear-Site-Data: \"storage\"\r\n", "<!doctype html><title>clear</title><script>1</script>".into()),
                    _ => ("", "<!doctype html><title>page</title><script>1</script>".into()),
                };
                _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nCache-Control: no-store\r\n{head}Content-Length: {}\r\n\r\n{body}", body.len());
            });
        }
    });
    (base, seen)
}

#[test]
fn servers_learn_who_asks_and_what_for() {
    let place = Place::new("asks");
    let ((a, seen), (b, other)) = (curious(), curious());
    let b = b.replace("127.0.0.1", "localhost");
    let mut d = place.driver();
    // The last request for the path, which has to come.
    let got = |log: &Arc<Mutex<Vec<String>>>, path: &str| {
        let find = || log.lock().unwrap().iter().rev().find_map(|l| l.strip_prefix(&format!("{path} ")).map(str::to_owned));
        let end = Instant::now() + Duration::from_secs(10);
        while find().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        find().unwrap_or_else(|| panic!("{path} was not asked for"))
    };
    let near = |log: &Arc<Mutex<Vec<String>>>, path: &str, want: &str| assert_eq!(got(log, path), want, "{path}");
    run(&mut d, &format!("open {a}/parts?{b}\nwait\nwatch 1.5"));
    near(&seen, &format!("/parts?{b}"), "none navigate document ?1");
    for (path, want) in [
        ("/css", "same-origin no-cors style -"),
        ("/font", "same-origin cors font -"),
        ("/img", "same-origin no-cors image -"),
        ("/svg", "same-origin same-origin image -"),
        ("/frame", "same-origin navigate iframe -"),
        ("/alone", "cross-site no-cors image -"),
        ("/js", "same-origin no-cors script -"),
        ("/mod", "same-origin cors script -"),
        ("/fetch", "same-origin cors empty -"),
        ("/worker", "same-origin same-origin worker -"),
        ("/imported", "same-origin no-cors script -"),
        ("/from-worker", "same-origin cors empty -"),
        ("/late-mod", "same-origin cors script -"),
        // The page went there by itself.
        ("/moved", "same-origin navigate document -"),
    ] {
        near(&seen, path, want);
    }
    let boxed: Vec<String> = seen.lock().unwrap().iter().filter(|l| l.starts_with("/boxed ")).cloned().collect();
    assert!(!boxed.is_empty() && boxed.iter().all(|l| l == "/boxed cross-site no-cors image -"), "{boxed:?}");
    near(&other, "/far", "cross-site no-cors image -");
    // A link the reader follows, and one that leads back through a foreign server.
    let links = format!("{a}/links?{b}/hop?{a}/back");
    run(&mut d, &format!("open {links}\nwait\nclick #own\nwait"));
    near(&seen, "/own", "same-origin navigate document ?1");
    run(&mut d, &format!("open {links}\nwait\nclick #round\nwait"));
    near(&seen, "/back", "cross-site navigate document ?1");
    run(&mut d, &format!("open {a}/still\nwait\nclick #on\nwait"));
    near(&seen, "/on", "same-origin navigate document ?1");
    run(&mut d, &format!("open {links}\nwait\nclick #round\nwait"));
    // Loading again keeps the page the step came from, but doesn't go round once more.
    seen.lock().unwrap().clear();
    run(&mut d, "key F5\nwait");
    near(&seen, "/back", "same-origin navigate document ?1");
    run(&mut d, &format!("open {links}\nwait\nclick #file\nwatch 0.3"));
    near(&seen, "/file", "same-origin navigate empty -");
    seen.lock().unwrap().clear();
    run(&mut d, "click #again\nwait\nwatch 0.3");
    near(&seen, links.strip_prefix(&a).unwrap(), "same-origin navigate document ?1");
    // So does a link opened with the middle button.
    seen.lock().unwrap().clear();
    run(&mut d, "middle #own\nwatch 0.5");
    near(&seen, "/own", "same-origin navigate document ?1");
}

#[test]
fn a_server_empties_what_its_site_keeps() {
    let place = Place::new("clear");
    let (a, _) = curious();
    let b = a.replace("127.0.0.1", "localhost");
    let mut d = place.driver();
    let count = |d: &mut Driver| js(d, "[localStorage.length, sessionStorage.length].join()");
    for base in [&a, &b] {
        run(&mut d, &format!("open {base}/x\nwait"));
        js(&mut d, "localStorage.a = 1; sessionStorage.a = 1");
        assert_eq!(count(&mut d), "1,1");
    }
    run(&mut d, &format!("open {a}/clear\nwait"));
    assert_eq!(count(&mut d), "0,0");
    // It stays empty after the program, and nobody else lost anything. A new thread has only what is on the disk.
    d.browser.finish();
    let mut later = |base: &str| {
        std::thread::scope(|s| {
            let run_again = || {
                let mut d = place.driver();
                run(&mut d, &format!("open {base}/x\nwait"));
                count(&mut d)
            };
            s.spawn(run_again).join().unwrap()
        })
    };
    assert_eq!((later(&a), later(&b)), ("0,0".into(), "1,0".into()));
}

/// Opens a page made of this HTML from a file, with the server's address in place of `BASE`.
fn from_file(d: &mut Driver, place: &Place, base: &str, html: &str) {
    let file = place.0.join("page.html");
    std::fs::write(&file, html.replace("BASE", base)).unwrap();
    run(d, &format!("open file://{}\nwait", file.display()));
}

/// Attributes only hold a place of the right shape. Where the content decides about the width, the width of the file counts.
#[test]
fn a_picture_that_comes_late_brings_its_own_width() {
    let place = Place::new("own-width");
    let (base, _) = server();
    let mut d = place.driver();
    let img = |n: u8| format!("<img src=BASE/slow/{n} width=800 height=800 style='width:100%;height:auto'>");
    let of = |id: &str, style: &str, n: u8| format!("<div id={id} style='{style}'>{}</div>", img(n));
    let html = format!("<!doctype html><script>1</script>{}{}<div style='display:grid;grid-template-columns:auto 1fr;width:850px'>{}<i>x</i></div>", of("a", "float:left;clear:left", 1), of("b", "width:200px;clear:left", 2), of("c", "", 3));
    from_file(&mut d, &place, &base, &html);
    run(&mut d, "wait");
    assert_eq!(js(&mut d, "[a, b, c].map((e) => e.offsetWidth + ' ' + e.firstChild.offsetWidth + ' ' + e.firstChild.offsetHeight).join()"), "600 600 600,200 200 200,600 600 600");
}

#[test]
fn a_lazy_picture_takes_the_smallest_file_for_its_place() {
    let place = Place::new("auto-sizes");
    let (base, log) = server();
    let mut d = place.driver();
    from_file(&mut d, &place, &base, "<!doctype html><script>const log = []</script><div style='width:200px'>
        <img id=a loading=lazy onload='log.push(1)' style='width:100%;height:50px;padding:0 20px;box-sizing:border-box' sizes='auto, 100vw' srcset='BASE/obraz/1 100w, BASE/obraz/2 160w, BASE/obraz/3 1200w'>
        <img id=b style='width:100%;height:50px' sizes='auto, 100vw' srcset='BASE/obraz/4 100w, BASE/obraz/5 1200w'>
        <picture><source sizes=auto srcset='BASE/obraz/6 200w, BASE/obraz/7 1200w'><img id=c loading=LAZY style='width:200px;height:50px'></picture></div>");
    let asked = || {
        let mut l: Vec<String> = log.lock().unwrap().iter().filter(|p| p.contains("/obraz/")).map(|p| p.rsplit('/').next().unwrap().into()).collect();
        l.sort();
        l.join(",")
    };
    // The one that isn't lazy has to load before the layout, so it can't have `auto`.
    assert_eq!(asked(), "2,5,6");
    assert_eq!(js(&mut d, "[a, b, c].map((i) => i.currentSrc.split('/').pop()).join()"), "2,5,6");
    assert_eq!(js(&mut d, "log.length"), "1");
    // A file of 600 pixels described as `160w` for a place 160 pixels wide.
    assert_eq!(js(&mut d, "[a.naturalWidth, c.naturalWidth, a.complete].join()"), "600,600,true");
}

#[test]
fn a_picture_with_choices_tells_which_one_it_shows() {
    let place = Place::new("current-src");
    let (base, _) = server();
    let mut d = place.driver();
    from_file(&mut d, &place, &base, "<!doctype html><script>1</script>
        <picture><source media='(min-width: 5000px)' srcset=BASE/obraz/1><source srcset='BASE/obraz/2 2x'><img id=a src=BASE/obraz/3></picture>
        <img id=b src=BASE/obraz/4 sizes=100px srcset='BASE/obraz/5 100w, BASE/obraz/6 300w'><img id=c>");
    let shown = |d: &mut Driver| js(d, "[a, b, c].map((i) => i.currentSrc.split('/').pop() + ' ' + i.naturalWidth).join()");
    assert_eq!(shown(&mut d), "2 300,5 600, 0");
    js(&mut d, "b.sizes = '300px'");
    run(&mut d, "wait");
    assert_eq!(shown(&mut d), "2 300,6 600, 0");
}

#[test]
fn a_question_about_a_hidden_element_starts_no_animation() {
    let place = Place::new("hidden-animation");
    let mut d = place.driver();
    from_file(&mut d, &place, "", "<!doctype html><style>@keyframes s { to { transform: rotate(1turn) } } #q { animation: s 1s linear infinite }</style>
        <script>1</script><div id=p style='display:none'><div id=q>x</div></div>");
    let asked = |d: &mut Driver| js(d, "getComputedStyle(q).animationName + document.getAnimations().length");
    assert_eq!(asked(&mut d), "s0");
    js(&mut d, "p.style.display = ''");
    assert_eq!(asked(&mut d), "s1");
}
