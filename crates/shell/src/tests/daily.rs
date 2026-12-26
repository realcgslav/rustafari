//! What people do with a browser every day: menus, dropped files, downloads.

use super::*;
use crate::popup::Kind;

/// Answers `GET path` with what `page` gives: the headers and the body.
pub(super) fn serve(page: impl Fn(&str, &str) -> (String, Vec<u8>) + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let page = Arc::new(page);
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let page = page.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(s);
                loop {
                    let mut head = String::new();
                    while !head.ends_with("\r\n\r\n") {
                        if r.read_line(&mut head).unwrap_or(0) == 0 {
                            return;
                        }
                    }
                    let (more, body) = page(head.split(' ').nth(1).unwrap(), &head);
                    let status = if more.contains("Content-Range") { "206 Partial Content" } else { "200 OK" };
                    let out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n{more}\r\n", body.len());
                    if r.get_mut().write_all(&[out.as_bytes(), &body].concat()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    base
}

pub(super) fn html(text: &str) -> (String, Vec<u8>) {
    ("Content-Type: text/html; charset=utf-8\r\n".into(), text.into())
}

/// The rows of the open menu.
fn rows(d: &Driver) -> Vec<String> {
    match d.browser.popup.as_ref().map(|p| &p.kind) {
        Some(Kind::Menu(all)) => all.iter().filter(|i| !i.0.is_empty()).map(|i| i.0.clone()).collect(),
        _ => vec![],
    }
}

/// Clicks a row of the open menu.
fn pick(d: &mut Driver, label: &str) {
    let at = match d.browser.popup.as_ref().map(|p| &p.kind) {
        Some(Kind::Menu(all)) => all.iter().position(|i| i.0 == label).unwrap_or_else(|| panic!("{label} is not in {all:?}")),
        _ => panic!("no menu for {label}"),
    };
    run(d, &format!("click #o{at}"));
}

const RIGHT: &str = "<!doctype html><title>Right</title><style>body { margin: 0; font: 20px/30px monospace } iframe { border: 0; width: 300px; height: 60px; display: block } p { margin: 0 }</style>
<p id=words>some words</p><a id=go href=/two><img id=pic src=/obraz/7 width=50 height=50></a> <a id=mail href='mailto:me%2Byou@site.example?subject=x'>mail</a> <img id=made width=50 height=50>
<p><input id=name value='abc def'> <input id=secret type=password value=hidden></p><div id=own style='height: 40px'>own</div><div id=write contenteditable>write here</div>
<iframe id=f></iframe><script>const log = [];
f.src = location.origin.replace('127.0.0.1', 'localhost') + '/inside';
for (const k of ['pointerdown', 'mousedown', 'contextmenu', 'mouseup', 'auxclick', 'click']) addEventListener(k, (e) => log.push([k, e.button, e.buttons, e.target.id, e.constructor.name].join()));
own.oncontextmenu = () => false; own.onmousemove = (e) => log.push('move ' + e.buttons);
fetch('/obraz/9').then((r) => r.blob()).then((b) => { made.src = URL.createObjectURL(b); });
const said = () => log.splice(0).join(' ');</script>";

fn right(name: &str) -> (Place, Driver, String) {
    let base = serve(|path, _| match path {
        "/right" => html(RIGHT),
        "/inside" => html("<!doctype html><style>body { margin: 0; font: 20px/30px monospace }</style><a id=in href=/three>inside</a><div id=own style='height: 30px'>x</div><script>own.oncontextmenu = (e) => { e.preventDefault(); parent.postMessage('own', '*'); }</script>"),
        p if p.starts_with("/obraz/") => ("Content-Type: image/png\r\n".into(), picture(&p[7..])),
        p => html(&format!("<title>{p}</title>")),
    });
    let place = Place::new(name);
    let mut d = place.driver();
    run(&mut d, &format!("open {base}/right\nwait"));
    (place, d, base)
}

#[test]
fn the_right_button_belongs_to_the_page_first() {
    let (_place, mut d, _) = right("right-page");
    run(&mut d, "right #words");
    assert_eq!(js(&mut d, "said()"), "pointerdown,2,2,words,PointerEvent mousedown,2,2,words,MouseEvent contextmenu,2,2,words,PointerEvent");
    assert!(rows(&d).contains(&"Reload".into()));
    // A page with a menu of its own gets the whole gesture, and ours stays away.
    run(&mut d, "key Escape\nright #own");
    assert!(rows(&d).is_empty());
    assert_eq!(js(&mut d, "said()"), "move 0 pointerdown,2,2,own,PointerEvent mousedown,2,2,own,MouseEvent contextmenu,2,2,own,PointerEvent mouseup,2,0,own,MouseEvent auxclick,2,0,own,PointerEvent");
    // Shift is the reader's way around it.
    d.browser.mods.shift = true;
    run(&mut d, "right #own");
    assert!(!rows(&d).is_empty());
    d.browser.mods.shift = false;
    // While the button is down, the page sees it, as a map that is turned with it needs.
    run(&mut d, "key Escape\nmove #own\njs said()");
    d.browser.press_right();
    let at = d.browser.mouse;
    d.browser.moved((at.0 + 5.0, at.1));
    d.browser.release_right();
    d.browser.moved(at);
    let heard = js(&mut d, "said()");
    assert!(heard.contains("move 2") && heard.ends_with("move 0"), "{heard}");
}

#[test]
fn a_menu_knows_links_and_pictures() {
    let (place, mut d, base) = right("right-links");
    run(&mut d, "right #pic");
    assert_eq!(rows(&d), ["Open link in new tab", "Save link", "Copy link address", "Open picture in new tab", "Save picture", "Copy picture address"]);
    pick(&mut d, "Save picture");
    run(&mut d, "wait\nright #pic");
    pick(&mut d, "Copy picture address");
    assert_eq!(d.clipboard, format!("{base}/obraz/7"));
    assert_eq!(std::fs::read(place.0.join("pobrane/7.png")).unwrap(), picture("7"));
    // A picture that only the page has can be saved too.
    run(&mut d, "right #made");
    assert_eq!(rows(&d)[0], "Save picture");
    pick(&mut d, "Save picture");
    run(&mut d, "wait");
    assert_eq!(std::fs::read(place.0.join("pobrane/download.png")).unwrap(), picture("9"));
    run(&mut d, "right #mail");
    pick(&mut d, "Copy e-mail address");
    assert_eq!(d.clipboard, "me+you@site.example");
    run(&mut d, "right #f");
    assert!(rows(&d).is_empty(), "the page in the frame has its own menu");
    let (x, y) = d.browser.locate("f").unwrap();
    run(&mut d, &format!("right {} {}", x - 130.0, y - 15.0));
    pick(&mut d, "Copy link address");
    assert_eq!(d.clipboard, format!("{}/three", base.replace("127.0.0.1", "localhost")));
}

#[test]
fn a_menu_keeps_what_is_selected_under_it() {
    let (_place, mut d, _) = right("right-text");
    run(&mut d, "dblclick #words\nright #words");
    assert!(rows(&d).iter().any(|r| r.starts_with("Search for")), "{:?}", rows(&d));
    run(&mut d, "key Escape\nright #go");
    assert!(!rows(&d).contains(&"Copy".into()), "the selection was elsewhere");
    let field = d.browser.locate("name").unwrap();
    run(&mut d, "tripleclick #name");
    run(&mut d, &format!("right {} {}", field.0 - 60.0, field.1));
    assert_eq!(rows(&d), ["Cut", "Copy", "Paste", "Select all"]);
    pick(&mut d, "Cut");
    assert_eq!((js(&mut d, "document.getElementById('name').value"), &*d.clipboard), (String::new(), "abc def"));
    run(&mut d, "tripleclick #secret\nright #secret");
    assert_eq!(rows(&d), ["Paste", "Select all"], "a password never gets to the clipboard");
    d.clipboard = "Now ".into();
    let y = d.browser.locate("write").unwrap().1;
    run(&mut d, &format!("key Escape\nright 2 {y}"));
    pick(&mut d, "Paste");
    assert_eq!(js(&mut d, "write.textContent.replace(/\\s+/g, ' ')"), "Now write here");
}

#[test]
fn the_keyboard_opens_menus() {
    let (_place, mut d, base) = right("right-keys");
    run(&mut d, "js go.focus()\nkey Menu");
    assert_eq!(js(&mut d, "said()"), "contextmenu,0,0,go,PointerEvent");
    assert_eq!((&*rows(&d)[0], d.browser.popup.as_ref().unwrap().at), ("Open link in new tab", Some(0)));
    run(&mut d, "key Down\nkey Down\nkey Enter");
    assert_eq!(d.clipboard, format!("{base}/two"));
    // From the first row up is the last one.
    run(&mut d, "js go.blur()\nkey Shift+F10\nkey Up\nkey Enter");
    assert_eq!(d.clipboard, format!("{base}/right"));
    run(&mut d, "js const n = document.getElementById('name'); n.focus(); n.select()\nkey Menu\nkey Down\nkey Enter");
    assert_eq!(d.clipboard, "abc def");
    run(&mut d, "key Ctrl+l\nkey Menu");
    assert!(rows(&d).contains(&"Paste and go".into()));
}

#[test]
fn a_page_names_its_colours_in_the_head() {
    let page = |name: &str, head: &str| std::fs::write(name, format!("<!doctype html><title>x</title>{head}<p id=t>text</p><p id=own style='color-scheme: light; color: light-dark(red, blue)'>x</p><input id=f><script>const c = () => getComputedStyle(t).color;</script>")).unwrap();
    let place = Place::new("scheme");
    let file = place.0.join("a.html").to_string_lossy().into_owned();
    let mut d = place.driver();
    let (white, black) = ("rgb(255, 255, 255)", "rgb(0, 0, 0)");
    for (head, colour) in [
        ("<meta name=Color-Scheme content='only dark'>", white),
        ("<meta name=color-scheme content='1'><meta name=color-scheme content=dark><meta name=color-scheme content=light>", white),
        ("<meta name=color-scheme content=normal><meta name=color-scheme content=dark>", black),
        ("<meta name=color-scheme content=dark><style>html { color-scheme: light }</style>", black),
        ("<meta name=color-scheme content=dark><style>html { color-scheme: normal }</style>", white),
        ("<style>html { color-scheme: dark }</style>", white),
    ] {
        page(&file, head);
        run(&mut d, &format!("open file://{file}\nwait"));
        assert_eq!(js(&mut d, "c()"), colour, "{head}");
        assert_eq!(js(&mut d, "getComputedStyle(own).color"), "rgb(255, 0, 0)");
    }
    // A script may say it later, and take it back.
    page(&file, "");
    run(&mut d, &format!("open file://{file}\nwait\njs const m = document.createElement('meta'); m.name = 'color-scheme'; m.content = 'dark'; document.head.append(m)"));
    assert_eq!(js(&mut d, "c()"), white);
    assert_eq!(js(&mut d, "m.content = 'light'; c()"), black);
    assert_eq!(js(&mut d, "m.content = 'dark'; c()"), white);
    // Fields and the names of the system's colours follow.
    assert_eq!(js(&mut d, "f.style.borderColor = 'LinkText'; ((s) => s.color + s.backgroundColor + s.borderTopColor)(getComputedStyle(f))"), "rgb(255, 255, 255)rgb(59, 59, 59)rgb(158, 158, 255)");
    assert_eq!(js(&mut d, "m.remove(); c()"), black);
}

#[test]
fn a_page_from_the_disk_opens_its_neighbour_in_a_new_tab() {
    let place = Place::new("neighbour");
    let at = place.0.to_string_lossy().into_owned();
    std::fs::write(place.0.join("a.html"), "<a id=go href=b.html>b</a>").unwrap();
    std::fs::write(place.0.join("b.html"), "<title>b</title>").unwrap();
    let mut d = place.driver();
    run(&mut d, &format!("open file://{at}/a.html\nwait\nright #go"));
    pick(&mut d, "Open link in new tab");
    run(&mut d, "wait\nkey Ctrl+Tab\nwait");
    assert_eq!((d.browser.tabs.len(), url(&d)), (2, format!("file://{at}/b.html")));
}
