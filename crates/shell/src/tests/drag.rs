//! Dragging inside the browser and from other programs, without a window.

use super::{
    daily::{html, serve},
    *,
};

const PAGE: &str = "<!doctype html><title>Drag</title><style>body { margin: 0; font: 20px/30px monospace } p { margin: 0 } iframe { border: 0; width: 300px; height: 60px; display: block } .box { height: 40px; background: #eee }</style>
<p id=words>some words</p><a id=go href=/two>second page</a> <img id=pic src=/pic.png alt='A picture' width=50 height=50> <a id=fixed draggable=false href=/three>fixed</a>
<p><input id=name value='abc def'> <input id=to> <input id=many type=file multiple></p>
<div id=card class=box draggable=true>card</div><div id=zone class=box>zone</div><div id=write contenteditable>write here</div>
<iframe id=f></iframe><script>const log = [];
f.src = location.origin.replace('127.0.0.1', 'localhost') + '/inside';
const said = () => log.splice(0).join(' ');
const what = (e) => { log.push([e.type, e.target.id, [...e.dataTransfer.types].join('+'), e.dataTransfer.effectAllowed, e.dataTransfer.dropEffect].join()); };
let kept;
card.ondragstart = (e) => { what(e); e.dataTransfer.setData('text/plain', 'the card'); e.dataTransfer.setData('application/x-card', '7'); e.dataTransfer.effectAllowed = 'copyMove'; kept = e.dataTransfer; };
card.ondragend = what;
for (const k of ['dragenter', 'dragover', 'dragleave']) zone.addEventListener(k, (e) => { if (k !== 'dragleave') e.preventDefault(); e.dataTransfer.dropEffect = 'move'; what(e); log.push('peek:' + e.dataTransfer.getData('text') + e.dataTransfer.files.length + e.dataTransfer.items.length); });
zone.ondrop = (e) => { e.preventDefault(); what(e); log.push('got:' + e.dataTransfer.getData('text') + e.dataTransfer.getData('application/x-card')); for (const x of e.dataTransfer.files) x.text().then((t) => log.push(`${x.name}:${x.type}:${t}`)); };
for (const k of ['click', 'pointercancel', 'mouseup']) addEventListener(k, (e) => log.push(k));
onmessage = (e) => log.push(e.data);</script>";

const INSIDE: &str = "<!doctype html><style>body { margin: 0; font: 20px/30px monospace }</style><a id=in href=/four>inside</a><div id=zone style='height: 30px'>x</div>
<script>zone.ondragover = (e) => e.preventDefault(); zone.ondrop = (e) => { e.preventDefault(); parent.postMessage('frame:' + e.dataTransfer.getData('text'), '*'); }</script>";

fn drag(name: &str) -> (Place, Driver, String) {
    let base = serve(|path, _| match path {
        "/drag" => html(PAGE),
        "/inside" => html(INSIDE),
        "/pic.png" => ("Content-Type: image/png\r\n".into(), picture("7")),
        p => html(&format!("<title>{p}</title>")),
    });
    let place = Place::new(name);
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/drag\nwait"));
    (place, d, base)
}

/// A file from the reader's disk.
fn note(place: &Place, name: &str, text: &str) -> String {
    let path = place.0.join(name);
    std::fs::write(&path, text).unwrap();
    path.display().to_string()
}

#[test]
fn a_page_drags_its_own_things() {
    let (_place, mut d, _) = drag("drag-own");
    run(&mut d, "drag #card #zone\nwait");
    let said = js(&mut d, "said()");
    let kinds = "text/plain+application/x-card";
    for part in [
        "dragstart,card,,uninitialized,none pointercancel ",
        &format!("dragenter,zone,{kinds},copyMove,move peek:02 "),
        &format!("dragover,zone,{kinds},copyMove,move peek:02 "),
        &format!("drop,zone,{kinds},copyMove,move got:the card7 dragend,card,,"),
    ] {
        assert!(said.contains(part), "{part} is not in {said}");
    }
    assert!(said.ends_with(",move") && !said.contains("click") && !said.contains("mouseup"), "{said}");
    // The transfer is empty after its event.
    assert_eq!(js(&mut d, "kept.types.length + kept.getData('text')"), "0");
    // Escape gives it up, and the end says that nothing happened.
    run(&mut d, "pull #card #zone\nkey Escape\nrelease");
    let said = js(&mut d, "said()");
    assert!(said.contains("dragleave,zone") && said.ends_with(",none") && !said.contains("drop,"), "{said}");
    // A page may forbid it, and then the mouse is an ordinary one.
    js(&mut d, "card.addEventListener('dragstart', (e) => e.preventDefault())");
    run(&mut d, "drag #card #zone");
    let said = js(&mut d, "said()");
    assert!(said.contains("mouseup") && !said.contains("zone"), "{said}");
}

#[test]
fn selected_text_moves_and_copies() {
    let (_place, mut d, _) = drag("drag-text");
    // From the page into a field: a copy.
    run(&mut d, "dblclick 20 59\ndrag 20 59 #to\nwait");
    assert_eq!(js(&mut d, "to.value + '|' + words.textContent + '|' + document.activeElement.id"), "some|some words|to");
    // From a field into another one: it moves.
    let (x, y) = d.browser.locate("name").unwrap();
    let left = x - 65.0;
    run(&mut d, &format!("dblclick {left} {y}\ndrag {left} {y} #to\nwait"));
    let both = js(&mut d, "to.value + '|' + document.getElementById('name').value");
    assert_eq!(both, "somedef|abc ");
    // A click on the selected text only takes the selection away.
    run(&mut d, "dblclick 20 59\nclick 20 59");
    assert_eq!(js(&mut d, "`${getSelection()}`"), "");
    // Into an element where one writes, and within it.
    run(&mut d, "dblclick 80 59\ndrag 80 59 #write\nwait");
    let now = js(&mut d, "write.textContent");
    assert!(now.contains("words") && now.len() == "write herewords".len(), "{now}");
}

#[test]
fn files_land_in_fields_and_zones() {
    let (place, mut d, base) = drag("drag-files");
    let (a, b) = (note(&place, "zażółć.txt", "one"), note(&place, "b.txt", "two"));
    js(&mut d, "many.onchange = () => log.push('changed:' + [...many.files].map((f) => f.name))");
    assert_eq!(run(&mut d, &format!("bring #many {a} {b}")).trim(), "1");
    run(&mut d, "drop\nwait");
    assert!(js(&mut d, "said()").contains("changed:zażółć.txt,b.txt"));
    // While they are held, a page learns that these are files, but not which ones.
    run(&mut d, &format!("bring #zone {a}"));
    let held = js(&mut d, "said()");
    assert!(held.contains("dragover,zone,Files,") && held.contains("peek:01") && !held.contains("zażółć"), "{held}");
    run(&mut d, "drop\nwait");
    assert!(js(&mut d, "said()").contains("zażółć.txt:text/plain:one"));
    // Nobody wants them there, so they open in a new tab and the page with its form stays.
    run(&mut d, &format!("bring #words {b}\ndrop\nwait"));
    assert_eq!((d.browser.tabs.len(), d.browser.at), (2, 1));
    assert!(url(&d).ends_with("/b.txt"));
    // A page can't make the browser open a file, also not with a link that says so.
    run(&mut d, "key Ctrl+w\njs card.ondragstart = (e) => { e.dataTransfer.setData('text/uri-list', 'file:///etc/passwd'); e.dataTransfer.setData('text/plain', 'file:///etc/passwd'); }\ndrag #card #new\nwait");
    assert_eq!((d.browser.tabs.len(), url(&d)), (1, format!("{base}/drag")));
}

#[test]
fn links_go_to_the_bar_and_tabs_open_under_them() {
    let (_place, mut d, base) = drag("drag-links");
    run(&mut d, "drag #go #new\nwait");
    assert_eq!((d.browser.tabs.len(), d.browser.at, d.browser.tabs[1].url()), (2, 0, format!("{base}/two")));
    // Dropping a link where it was changes nothing, and it isn't a click either.
    run(&mut d, "drag #go #words\nwait");
    assert!(!js(&mut d, "said()").contains("click"));
    run(&mut d, "drag #fixed #zone\nwait");
    assert!(!js(&mut d, "said()").contains("drag"));
    assert_eq!((d.browser.tabs.len(), url(&d)), (2, format!("{base}/drag")));
    // A picture gives its address.
    run(&mut d, "drag #pic #to");
    assert_eq!(js(&mut d, "to.value"), format!("{base}/pic.png"));
    // Held over a tab, a link brings it to the front.
    let id = d.browser.tabs[1].id;
    run(&mut d, &format!("pull #go #t{id}"));
    assert_eq!(d.browser.at, 0);
    std::thread::sleep(Duration::from_millis(650));
    d.browser.tick(Instant::now());
    assert_eq!(d.browser.at, 1);
    run(&mut d, "release");
    // On the address it opens in the same tab.
    d.browser.switch(0);
    run(&mut d, &format!("wait\nbring #field {base}/six\ndrop\nwait"));
    assert_eq!((d.browser.tabs.len(), url(&d)), (3, format!("{base}/six")));
}

#[test]
fn frames_take_part() {
    let (_place, mut d, _) = drag("drag-frames");
    let (x, y) = d.browser.locate("f").unwrap();
    run(&mut d, &format!("drag #card {x} {}\nwait", y + 15.0));
    let said = js(&mut d, "said()");
    assert!(said.contains("frame:the card") && said.contains("dragend"), "{said}");
    // Out of a frame, into its page.
    run(&mut d, &format!("drag {} {} #to", x - 120.0, y - 15.0));
    assert!(js(&mut d, "to.value").ends_with("/four"));
}

#[test]
fn the_middle_button_pastes_what_was_marked() {
    let (_place, mut d, _) = drag("drag-marked");
    run(&mut d, "dblclick 20 59\nmiddle #to\nwait");
    assert_eq!(js(&mut d, "to.value"), "some");
    assert_eq!(d.clipboard, "");
}
