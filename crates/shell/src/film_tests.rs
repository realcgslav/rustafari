//! Films and sounds on a page, with a real decoder and no sound: `rf_media::sound::allow` is called only by the window.
//! Without FFmpeg in the system there is nothing to test.

use crate::{browser::Want, drive::Driver, system::Dirs};
use rf_media::{decoder, demux::Codec};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    time::{Duration, Instant},
};

/// The other side: this program started once more by the tests below.
#[test]
fn decoder_process() {
    if std::env::var_os("RUSTAFARI_DECODER").is_some() {
        decoder::serve();
    }
}

fn able() -> bool {
    decoder::PROGRAM.get_or_init(|| {
        // Only the child may see the variable, so another program sets it.
        let me = std::env::current_exe().unwrap().to_str().unwrap().to_string();
        ("/usr/bin/env".into(), ["RUSTAFARI_DECODER=1", &me, "--exact", "film_tests::decoder_process", "--nocapture"].map(String::from).to_vec())
    });
    decoder::supported(Codec::H264)
}

/// Serves `page` at `/`, a red picture at `/red.png`, and the small films of `rf-media`, in ranges. `/free/` in
/// front of a film lets every page read it, and `/away?` sends the browser to another address.
fn server(page: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut r = BufReader::new(s);
                loop {
                    let (mut line, mut from) = (String::new(), None);
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = h.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            from = v.split('-').next().and_then(|v| v.parse::<usize>().ok());
                        }
                    }
                    let path = line.split(' ').nth(1).unwrap_or("/");
                    if let Some((_, to)) = path.split_once("/away?") {
                        _ = r.get_mut().write_all(format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n").as_bytes());
                        continue;
                    }
                    let (path, free) = path.strip_prefix("/free").map_or((path, ""), |p| (p, "Access-Control-Allow-Origin: *\r\n"));
                    let (kind, data) = match path {
                        "/" => ("text/html", page.as_bytes().to_vec()),
                        "/red.png" => {
                            let mut out = Vec::new();
                            image::RgbImage::from_pixel(16, 9, image::Rgb([255, 0, 0])).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
                            ("image/png", out)
                        }
                        "/lie.mp4" => ("video/mp4", b"<!doctype html><p>not a film".repeat(999)),
                        p => match std::fs::read(format!("{}/../media/tests/data{p}", env!("CARGO_MANIFEST_DIR"))) {
                            Ok(d) => ("video/mp4", d),
                            Err(_) => {
                                _ = r.get_mut().write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                                continue;
                            }
                        },
                    };
                    let all = data.len();
                    let (status, extra, data) = match from {
                        Some(a) if a < all => ("206 Partial Content", format!("Content-Range: bytes {a}-{}/{all}\r\n", all - 1), &data[a..]),
                        _ => ("200 OK", String::new(), &data[..]),
                    };
                    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\n{free}{extra}Content-Length: {}\r\n\r\n", data.len());
                    if r.get_mut().write_all(&[head.as_bytes(), data].concat()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    base
}

fn open(page: &'static str) -> Driver {
    let mut d = Driver::new((800.0, 600.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {}", server(page)));
    d
}

fn run(d: &mut Driver, lines: &str) -> String {
    lines.lines().map(|l| d.run(l).unwrap_or_else(|e| panic!("{l}: {e}"))).last().unwrap_or_default()
}

/// Lets the page live until `code` is true.
fn until(d: &mut Driver, code: &str) {
    let start = Instant::now();
    while run(d, &format!("js !!({code})")) != "true" {
        run(d, "watch 0.03");
        let log = if start.elapsed() > Duration::from_secs(15) { run(d, "js log.join()") } else { continue };
        panic!("never {code}: {log}");
    }
}

/// Waits until the film in tab `at` has sent its decoder away. That takes a few seconds, more on a busy computer, and until then
/// pictures still come. After that not a single one may, and the number of all of them is given back.
fn rested(d: &mut Driver, at: usize) -> u64 {
    let look = |d: &Driver| d.browser.tabs[at].page.as_ref().unwrap().film_rests().unwrap();
    let start = Instant::now();
    while !look(d).0 {
        assert!(start.elapsed() < Duration::from_secs(20), "the film never rests");
        run(d, "watch 0.1");
    }
    let shown = look(d).1;
    // Longer than the film, so that it also starts over meanwhile.
    run(d, "watch 2.5");
    assert_eq!(look(d), (true, shown));
    shown
}

const LOG: &str = "<!doctype html><style>body{margin:0}video{display:block}</style><script>
const log = [], say = (e) => log.push(e.type ?? e);
const names = 'loadstart durationchange loadedmetadata loadeddata canplay canplaythrough play playing pause seeking seeked waiting ended error emptied volumechange'.split(' ');
const hear = (el) => names.forEach((n) => el.addEventListener(n, say));
const tell = (p) => p.then(() => say('ok'), (e) => say(e.name));
</script>";

macro_rules! page {
    ($s:expr) => {{
        static PAGE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{LOG}{}", $s));
        &PAGE
    }};
}

#[test]
fn a_film_plays_from_start_to_end() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v muted src=a.mp4 width=320></video><script>hear(v); onload = () => window.had = v.readyState</script>"));
    until(&mut d, "v.readyState == 4");
    assert_eq!(run(&mut d, "js had >= 2"), "true", "the page is loaded when its films have a picture");
    assert_eq!(run(&mut d, "js log.splice(0).join()"), "loadstart,durationchange,loadedmetadata,loadeddata,canplay,canplaythrough");
    assert_eq!(run(&mut d, "js [v.duration, v.videoWidth, v.videoHeight, v.paused, v.currentTime, v.networkState, v.buffered.length, v.seekable.end(0), v.offsetHeight, v.error].join()"), "2,160,90,true,0,1,1,2,180,");
    run(&mut d, "js tell(v.play()), v.paused");
    until(&mut d, "v.currentTime > 0.3");
    assert_eq!(run(&mut d, "js log.splice(0).join()"), "play,playing,ok");
    run(&mut d, "js v.currentTime = 1.5");
    assert_eq!(run(&mut d, "js v.seeking + ' ' + v.currentTime"), "true 1.5");
    until(&mut d, "v.ended");
    let log = run(&mut d, "js log.splice(0).join()");
    assert!(log.starts_with("seeking,seeked") && log.ends_with("pause,ended"), "{log}");
    assert_eq!(run(&mut d, "js [v.currentTime, v.paused, v.played.length > 0, v.getVideoPlaybackQuality().totalVideoFrames > 10].join()"), "2,true,true,true");
    // Once more from the start, and round and round.
    run(&mut d, "js v.loop = true, v.playbackRate = 4, tell(v.play()), 0");
    until(&mut d, "log.filter((e) => e == 'seeking').length > 2");
    assert_eq!(run(&mut d, "js log.includes('ended') + ' ' + v.paused"), "false false");
    // Taken off the page it stops.
    run(&mut d, "js v.loop = false, log.length = 0, window.film = v, v.remove()");
    until(&mut d, "film.paused");
}

#[test]
fn sound_waits_for_the_reader() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=quiet muted autoplay loop src=a.mp4 width=320></video><video id=loud autoplay src=a.mp4 width=320></video><script>hear(loud)</script>"));
    until(&mut d, "quiet.currentTime > 0.1 && loud.readyState == 4");
    run(&mut d, "watch 0.2");
    assert_eq!(run(&mut d, "js loud.paused + ' ' + loud.currentTime"), "true 0");
    run(&mut d, "js log.length = 0, tell(loud.play()), 0\nwatch 0.1");
    assert_eq!(run(&mut d, "js log.join()"), "NotAllowedError");
    // Switching the sound on without anybody asking stops the film.
    run(&mut d, "js quiet.muted = false\nwatch 0.1");
    assert_eq!(run(&mut d, "js quiet.paused"), "true");
    run(&mut d, "click 600 500");
    run(&mut d, "js tell(loud.play()), 0");
    until(&mut d, "log.includes('ok') && loud.currentTime > 0.1");
    // A pause breaks the promise of a film that hasn't started.
    run(&mut d, "js loud.pause(), log.length = 0, loud.src = 'vp9.webm', tell(loud.play()), loud.pause()\nwatch 0.1");
    assert!(run(&mut d, "js log.join()").contains("AbortError"));
    // Nobody holds this one, and it plays to its end.
    run(&mut d, "js (() => { const a = new Audio('a.mp3'); a.onended = () => say('heard'); a.play(); })()");
    until(&mut d, "log.includes('heard')");
}

#[test]
fn files_come_from_many_places() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=a><source src=x.ogv type='video/ogg; codecs=theora'><source src=none.mp4><source src=vp9.webm></video><video id=b src=lie.mp4 controls></video><video id=c src=none.mp4></video><video id=e></video>
        <script>hear(b); fetch('av1.webm').then((r) => r.blob()).then((b) => { e.src = URL.createObjectURL(b); })</script>"));
    until(&mut d, "a.readyState == 4 && b.error && c.error && e.readyState == 4");
    assert_eq!(run(&mut d, "js [a.currentSrc.split('/').pop(), b.error.code, c.error.code, c.networkState, e.videoWidth, e.currentSrc.slice(0, 5)].join()"), "vp9.webm,4,4,3,160,blob:");
    assert_eq!(run(&mut d, "js tell(b.play()), 0\nwatch 0.1\njs log.join()"), "loadstart,error,NotSupportedError");
    let can = "js ['video/mp4', 'video/mp4; codecs=\"avc1.42E01E, mp4a.40.2\"', 'video/webm; codecs=\"vp9, opus\"', 'audio/mpeg', 'audio/ogg; codecs=vorbis', 'video/x-nothing', 'video/webm; codecs=\"theora\"', ''].map((t) => a.canPlayType(t)).join()";
    assert_eq!(run(&mut d, can), "maybe,probably,probably,probably,probably,,,");
    let tracks = "js a.append(Object.assign(document.createElement('track'), { kind: 'captions', label: 'Polish', srclang: 'pl' })), a.addTextTrack('metadata'), [a.textTracks.length, a.textTracks[0].label, a.textTracks[0].mode, a.textTracks[1].kind].join()";
    assert_eq!(run(&mut d, tracks), "2,Polish,disabled,metadata");
    assert_eq!(run(&mut d, "js try { a.volume = 2 } catch (e) { e.name }"), "IndexSizeError");
    assert_eq!(run(&mut d, "js try { a.buffered.start(9) } catch (e) { e.name }"), "IndexSizeError");
}

#[test]
fn the_picture_is_where_it_should_be() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v muted src=a.mp4 poster=red.png style='width:320px;height:320px;background:#0f0'></video>"));
    until(&mut d, "v.readyState == 4");
    let top = 600.0 - run(&mut d, "js innerHeight").parse::<f32>().unwrap();
    let at = |d: &Driver, x: f32, y: f32| d.pixel((x, top + y));
    // The poster covers the first picture until somebody plays, and it keeps its shape like the film.
    assert_eq!((at(&d, 160.0, 160.0), at(&d, 160.0, 20.0)), (0xFF0000, 0x00FF00));
    run(&mut d, "js v.play(), 0");
    until(&mut d, "v.currentTime > 0.3");
    run(&mut d, "js v.pause()\nwatch 0.1");
    assert_ne!(at(&d, 160.0, 160.0), 0xFF0000);
    assert_eq!(at(&d, 160.0, 20.0), 0x00FF00);
    run(&mut d, "js v.style.objectFit = 'cover'\nwatch 0.1");
    assert_ne!(at(&d, 160.0, 20.0), 0x00FF00);
}

/// The clock of a film says nothing about what is on the screen.
#[test]
fn the_picture_on_the_screen_moves() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v muted loop src=a.mp4 style='display:block;width:640px;height:360px'></video><div style='height:3000px'></div>"));
    let moves = |d: &mut Driver| {
        let mut looks = std::collections::HashSet::new();
        for _ in 0..8 {
            run(d, "watch 0.1");
            // Without the browser's bar, which has a life of its own.
            looks.insert(d.px[100 * 800..].to_vec());
        }
        looks.len()
    };
    until(&mut d, "v.readyState == 4");
    // Started long after its first picture, then out of sight, then seen again.
    run(&mut d, "watch 1.5\njs v.play(), 0");
    assert!(moves(&mut d) > 5);
    run(&mut d, "js scrollTo(0, 2000)\nwatch 1.5");
    assert_eq!(moves(&mut d), 1);
    let still = run(&mut d, "watch 0.5");
    assert!(still.starts_with("0 frames"), "{still}");
    run(&mut d, "js scrollTo(0, 0)\nwatch 0.3");
    assert!(moves(&mut d) > 5);
}

#[test]
fn controls_work_and_then_rest() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v controls src=a.mp4 width=640 height=360></video><script>hear(v)</script>"));
    until(&mut d, "v.readyState == 4");
    let top = 600.0 - run(&mut d, "js innerHeight").parse::<f32>().unwrap();
    let y = top + 340.0;
    run(&mut d, &format!("click 21 {y}"));
    until(&mut d, "v.currentTime > 0.1");
    // The line under the mouse moves ten times a second at most, and the film has 30 pictures.
    let frames = run(&mut d, "watch 0.5");
    let frames: f32 = frames.split(' ').next().unwrap().parse().unwrap();
    assert!(frames < 46.0, "{frames} frames/s");
    run(&mut d, "key Space");
    assert_eq!(run(&mut d, "js v.paused"), "true");
    // Somewhere in the middle of the line, once.
    run(&mut d, &format!("js log.length = 0\nclick 330 {y}"));
    until(&mut d, "log.includes('seeked')");
    let (time, count) = (run(&mut d, "js v.currentTime").parse::<f32>().unwrap(), run(&mut d, "js log.filter((e) => e == 'seeking').length"));
    assert!((0.7..1.3).contains(&time) && count == "1", "{time} {count}");
    run(&mut d, "key m");
    assert_eq!(run(&mut d, "js v.muted"), "true");
    run(&mut d, "key Left");
    assert_eq!(run(&mut d, "js v.currentTime"), "0");
    // A paused film costs nothing once the controls have faded.
    run(&mut d, "move 700 590\nwatch 4");
    let (start, mut drawn) = (Instant::now(), 0);
    while start.elapsed() < Duration::from_millis(1500) {
        d.browser.tick(Instant::now());
        if d.browser.needs_draw() {
            d.draw();
            drawn += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(drawn, 0);
}

#[test]
fn a_film_fills_the_screen() {
    if !able() {
        return;
    }
    let mut d = open(page!("<div style='transform:translate(9px,9px);overflow:hidden;width:320px'><video id=v controls muted src=a.mp4 width=320 height=180></video></div>
        <script>document.onfullscreenchange = (e) => say(e.target.id + !!document.fullscreenElement + innerHeight)</script>"));
    until(&mut d, "v.readyState == 4");
    // Not without the reader.
    run(&mut d, "js tell(v.requestFullscreen()), 0\nwatch 0.05");
    assert_eq!(run(&mut d, "js log.splice(0).join()"), "TypeError");
    d.window.clear();
    run(&mut d, "click 600 500\njs tell(v.requestFullscreen()), 0\nwatch 0.05");
    assert_eq!(d.window, [Want::Fullscreen]);
    run(&mut d, "fill\nwatch 0.05");
    assert_eq!(run(&mut d, "js log.splice(0).join() + ' ' + JSON.stringify(v.getBoundingClientRect())"), "vtrue600,ok {\"x\":0,\"y\":0,\"width\":800,\"height\":600,\"top\":0,\"right\":800,\"bottom\":600,\"left\":0}");
    // Black around the film.
    assert_eq!(d.pixel((400.0, 10.0)), 0);
    d.window.clear();
    run(&mut d, "key Escape");
    assert_eq!(d.window, [Want::Fullscreen]);
    run(&mut d, "fill off\nwatch 0.05");
    assert!(run(&mut d, "js log.join() + v.offsetWidth + document.fullscreenElement").starts_with("vfalse"));
    assert_eq!(run(&mut d, "js v.offsetWidth"), "320");
}

#[test]
fn a_script_feeds_a_film() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v muted width=320></video><script>
        hear(v);
        const source = new MediaSource(), type = 'video/webm; codecs=\"vp9,opus\"';
        v.src = URL.createObjectURL(source);
        URL.revokeObjectURL(v.src);
        window.frames_ = 0;
        const count = (now, about) => { frames_++; window.about = about; v.requestVideoFrameCallback(count); };
        v.requestVideoFrameCallback(count);
        source.onsourceopen = async () => {
            say(source.readyState);
            window.buffer = source.addSourceBuffer(type);
            const data = new Uint8Array(await (await fetch('vp9.webm')).arrayBuffer());
            for (let i = 0; i < data.length; i += 5000) {
                const done = new Promise((ok) => buffer.addEventListener('updateend', ok, { once: true }));
                buffer.appendBuffer(data.subarray(i, i + 5000));
                await done;
            }
            source.endOfStream();
            say(source.readyState);
        };
    </script>"));
    until(&mut d, "log.includes('ended') && v.readyState == 4");
    assert_eq!(run(&mut d, "js [MediaSource.isTypeSupported(type), MediaSource.isTypeSupported('video/mp4; codecs=\"ac-3\"'), v.videoWidth, v.buffered.length, v.duration === source.duration].join()"), "true,false,160,1,true");
    run(&mut d, "js log.length = 0, tell(v.play()), 0");
    until(&mut d, "v.ended");
    assert_eq!(run(&mut d, "js [frames_ > 10, about.width, about.mediaTime > 0.5, v.error].join()"), "true,160,true,");
    // The source goes away with its film.
    run(&mut d, "js v.src = 'a.mp4', 0");
    until(&mut d, "source.readyState == 'closed'");
    assert_eq!(run(&mut d, "js try { buffer.appendBuffer(new Uint8Array(9)) } catch (e) { e.name }"), "InvalidStateError");
    // Nothing here opens a lock, and the page is told so.
    run(&mut d, "js log.length = 0, tell(navigator.requestMediaKeySystemAccess('com.widevine.alpha', [{}])), 0");
    until(&mut d, "log.includes('NotSupportedError')");
    run(&mut d, "js navigator.mediaCapabilities.decodingInfo({ type: 'media-source', video: { contentType: 'video/webm; codecs=vp9', width: 640, height: 360, bitrate: 1, framerate: 30 } }).then((i) => say([i.supported, i.smooth, i.powerEfficient].join('+'))), 0");
    until(&mut d, "log.includes('true+true+true')");
}

/// Players of adverts build their frames like this and wait for the end of loading.
#[test]
fn a_written_frame_loads() {
    let mut d = open(page!("<iframe id=f></iframe><iframe id=g></iframe><script>
        onload = () => {
            f.contentWindow.done = () => say('body');
            f.onload = () => say('frame');
            const d = f.contentDocument;
            d.open();
            d.write('<body onload=\"done()\">x');
            f.contentWindow.addEventListener('load', () => say('window'));
            d.close();
            // Writing in one's own `load` happens once, and a frame that is never closed keeps nobody waiting.
            const w = g.contentWindow;
            window.times = 0;
            w.addEventListener('load', () => { times++; w.document.write('y'); w.document.close(); });
            w.document.open();
            w.addEventListener('load', () => { times++; w.document.open(); w.document.write('y'); });
            w.document.close();
        };
    </script>"));
    until(&mut d, "log.includes('frame')");
    run(&mut d, "watch 0.3");
    assert_eq!(run(&mut d, "js log.join() + times + g.contentDocument.readyState"), "body,window,frame1loading");
}

/// `document.open()` ends the way to another page. Applications made with GWT open a frame of `javascript:""` at once and keep
/// all their code in it. An address given later counts again.
#[test]
fn an_opened_frame_goes_nowhere() {
    let mut d = open(page!("<script>
        const made = (src) => {
            const f = document.createElement('iframe');
            f.src = src;
            document.body.append(f);
            const d = f.contentDocument;
            d.open();
            d.write('<p>own');
            d.close();
            f.contentWindow.code = 1;
            return f;
        };
        onload = () => {
            window.list = ['javascript:\"\"', 'javascript:\"other\"', URL.createObjectURL(new Blob(['blob'], { type: 'text/html' })), 'data.html'].map(made);
        };
        window.state = () => list.map((f) => f.contentWindow.code + f.contentDocument.body.textContent).join();
    </script>"));
    run(&mut d, "watch 0.5");
    assert_eq!(run(&mut d, "js state()"), "1own,1own,1own,1own");
    run(&mut d, "js list[0].src = 'javascript:\"later\"', 0");
    until(&mut d, "state().startsWith('undefinedlater,1own')");
}

/// A frame sent to a `blob:` address by its own script says that it has loaded when the new page has. One written in its own
/// `load` says so once. A blob belongs to its origin: a frame of another one can't open it.
#[test]
fn a_frame_goes_to_a_blob() {
    let mut d = open(page!("<iframe id=f></iframe><iframe id=g></iframe><iframe id=s sandbox=allow-scripts></iframe><script>
        const page = (text) => URL.createObjectURL(new Blob([text], { type: 'text/html' }));
        window.onmessage = (e) => say('sandbox ' + e.data);
        onload = () => {
            f.onload = () => say('frame ' + f.contentDocument.body.textContent + ' ' + f.contentWindow.location.protocol);
            const d = f.contentDocument;
            d.open();
            d.write(`old<script>location = '${page('new')}'</` + 'script>');
            d.close();
            g.onload = () => {
                say('written');
                g.contentDocument.open();
                g.contentDocument.write('<p>again');
                g.contentDocument.close();
            };
            g.src = 'about:blank';
            s.srcdoc = `<script>setTimeout(() => parent.postMessage('stays', '*'), 300); location = '${page('<script>parent.postMessage(`got in`, `*`)</' + 'script>')}'</` + 'script>';
        };
    </script>"));
    until(&mut d, "log.some((l) => l.startsWith('sandbox'))");
    run(&mut d, "watch 0.3");
    assert_eq!(run(&mut d, "js log.sort().join()"), "frame new blob:,sandbox stays,written");
}

/// A covered window draws nothing, and its silent film goes on without pictures. Later both come back.
#[test]
fn nobody_looks_at_a_covered_window() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v src=a.mp4 muted loop autoplay width=160></video><div id=box>text</div>"));
    until(&mut d, "v.currentTime > 0.2");
    run(&mut d, "cover on");
    assert!(run(&mut d, "watch 0.5").starts_with("0 frames/s"));
    let at = d.browser.at;
    rested(&mut d, at);
    let count = "js frames = v.getVideoPlaybackQuality().totalVideoFrames, time = v.currentTime, frames";
    let before = run(&mut d, count);
    run(&mut d, "js box.textContent = 'other', 0\nwatch 0.5");
    assert_eq!(run(&mut d, "js [frames, v.currentTime != time, v.paused, v.readyState].join()"), format!("{before},true,false,4"));
    assert_eq!(run(&mut d, count), before);
    d.browser.cover(false);
    assert!(d.browser.needs_draw());
    until(&mut d, "v.getVideoPlaybackQuality().totalVideoFrames > frames + 3");
}

/// Next to a film only the parts with it are prepared again, and what a script changes elsewhere still shows.
#[test]
fn the_rest_of_the_page_changes_next_to_a_film() {
    if !able() {
        return;
    }
    let mut d = open(page!("<style>body { margin: 0 } div { height: 20px; background: blue }</style><video id=v src=a.mp4 muted loop autoplay width=160 height=120 style='display: block'></video><div id=box></div><div style='opacity: .5; background: black'></div>"));
    until(&mut d, "v.currentTime > 0.2");
    let place = |d: &mut Driver, x: f32, y: f32| {
        let top = run(d, "js innerHeight").parse::<f32>().unwrap();
        d.pixel((x, d.browser.pixels().1 as f32 - top + y))
    };
    assert_eq!(place(&mut d, 80.0, 130.0), 0x0000FF);
    run(&mut d, "js box.style.background = 'lime', 0\nwatch 0.3");
    assert_eq!((place(&mut d, 80.0, 130.0), place(&mut d, 300.0, 60.0)), (0x00FF00, 0xFFFFFF));
    let grey = place(&mut d, 80.0, 150.0) & 255;
    assert!((126..=129).contains(&grey), "{grey}");
}

/// A film that was scrolled away while it was paused, and that a script plays in the background, needs no pictures.
#[test]
fn a_film_played_in_the_background_rests() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v src=a.mp4 muted loop width=160></video><div style='height: 3000px'></div>"));
    until(&mut d, "v.readyState == 4");
    run(&mut d, "watch 0.2\njs scrollTo(0, 2000)\nwatch 0.2");
    let film = d.browser.at;
    run(&mut d, "js setTimeout(() => v.play(), 100), 0\nkey Ctrl+t");
    // While it is paused its decoder may be away too, so first it has to play.
    let start = Instant::now();
    while d.browser.tabs[film].page.as_ref().unwrap().film_rests().unwrap().1 < 5 {
        assert!(start.elapsed() < Duration::from_secs(15), "the film never plays");
        run(&mut d, "watch 0.05");
    }
    assert_ne!(d.browser.at, film);
    rested(&mut d, film);
}

/// A script that waits for each picture of a film gets none in a covered window, and doesn't keep the decoder at work there.
#[test]
fn callbacks_for_pictures_stop_in_a_covered_window() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v src=a.mp4 muted loop autoplay width=160></video><script>
        var calls = 0;
        (function next() { calls++; v.requestVideoFrameCallback(next); })();
    </script>"));
    until(&mut d, "calls > 5");
    run(&mut d, "cover on\nwatch 0.1\njs calls = 0");
    let at = d.browser.at;
    rested(&mut d, at);
    assert_eq!(run(&mut d, "js calls"), "0");
    run(&mut d, "cover off");
    until(&mut d, "calls > 5");
}

/// A film goes to the window without being painted in the page first. Whatever happens around it, the picture is the same as
/// one painted from the start.
#[test]
fn a_film_that_skips_the_page_looks_the_same() {
    if !able() {
        return;
    }
    let mut d = open(page!("<style>body { margin: 0; background: #446 } p { margin: 0 } #o { position: absolute; left: 60px; top: 40px; width: 50px; height: 200px; background: rgb(200 0 0 / .5) }</style>
        <p>above</p><video id=v src=a.mp4 muted width=320 height=240 style='display: block'></video><div id=o hidden></div><p id=t>below</p><div style='height: 2000px'></div>"));
    until(&mut d, "v.readyState == 4");
    run(&mut d, "js v.currentTime = 0.5");
    until(&mut d, "!v.seeking");
    // The toolbar shows that a page is still loading.
    run(&mut d, "wait\nwatch 1");
    let steps = [
        "0", "o.hidden = false, 0", "t.textContent = 'other', 0", "o.hidden = true, 0", "scrollTo(0, 30), 0", "scrollTo(0, 45), 0", "o.hidden = false, 0", "scrollTo(0, 0), 0", "o.hidden = true, 0",
        "v.style.borderRadius = '20px', 0", "v.style.borderRadius = '', 0", "v.style.marginLeft = '13px', 0", "scrollTo(0, 5), 0", "v.style.opacity = .5, 0", "v.style.opacity = '', 0", "v.style.visibility = 'hidden', 0",
        "v.style.visibility = '', 0", "scrollTo(0, 900), 0", "scrollTo(0, 5), 0", "v.currentTime = 0.8, 0",
    ];
    let same = |a: &[u32], b: &[u32], step: &str| {
        let off = a.iter().zip(b).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| (i % 800, i / 800));
        assert_eq!(off.clone().next(), None, "{} pixels after {step}, the last one is {:?}", off.clone().count(), off.last());
    };
    let mut looks = std::collections::HashSet::new();
    for step in steps {
        run(&mut d, &format!("js {step}\nwatch 0.4"));
        let quick = d.px.clone();
        // A window that has lost its last frame gets all of it, also what hasn't changed.
        d.browser.draw(&mut d.px, 0);
        same(&quick, &d.px, step);
        // Another size of the window makes everything start anew.
        run(&mut d, "size 800 601\nsize 800 600");
        same(&quick, &d.px, step);
        looks.insert(quick);
    }
    assert!(looks.len() > 9, "{}", looks.len());
}

/// What lies behind a film isn't painted where the film hides it. Around it and in its round corners it has to be there.
#[test]
fn what_lies_behind_a_film_shows_only_around_it() {
    if !able() {
        return;
    }
    let mut d = open(page!("<style>body { margin: 0 } #b { position: absolute; left: 50px; top: 50px; width: 400px; height: 300px; background: linear-gradient(lime, lime) } video { position: absolute; left: 90px; top: 90px; border-radius: 40px }</style>
        <div id=b></div><video id=v src=a.mp4 muted loop autoplay width=320 height=180></video>"));
    until(&mut d, "v.currentTime > 0.2");
    run(&mut d, "wait\nwatch 0.2");
    let top = d.browser.pixels().1 as f32 - run(&mut d, "js innerHeight").parse::<f32>().unwrap();
    let green = |d: &Driver, x: f32, y: f32| d.pixel((x, top + y)) == 0x00FF00;
    for (x, y) in [(92.0, 92.0), (407.0, 92.0), (92.0, 267.0), (407.0, 267.0), (89.0, 180.0), (410.0, 180.0), (250.0, 89.0), (250.0, 270.0)] {
        assert!(green(&d, x, y), "{x} {y}");
    }
    let inside = (0..32).flat_map(|i| (0..18).map(move |j| (95.0 + i as f32 * 10.0, 95.0 + j as f32 * 10.0)));
    assert!(inside.filter(|p| green(&d, p.0, p.1)).count() < 150);
    assert_eq!(d.pixel((30.0, top + 180.0)), 0xFFFFFF);
}

#[test]
fn a_script_draws_a_film() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v muted src=a.mp4 width=160 height=90></video><canvas id=c width=160 height=90 style='display:block'></canvas><script>
        const g = c.getContext('2d', { willReadFrequently: true }), film = (src, cors) => Object.assign(document.createElement('video'), { muted: true, crossOrigin: cors ?? null, src });
        const read = (f, ...at) => { g.clearRect(0, 0, 160, 90); g.drawImage(f, ...at); return g.getImageData(0, 0, 160, 90).data; };
        const safe = (f) => { try { read(f, 0, 0); return 'read'; } catch (e) { return e.name; } finally { c.width = 160; } };
        const lone = film('a.mp4'), early = read(lone, 0, 0).some((x) => x);
    </script>"));
    assert_eq!(run(&mut d, "js early"), "false", "nothing to draw yet");
    until(&mut d, "v.readyState == 4 && lone.readyState == 4");
    run(&mut d, "js v.currentTime = lone.currentTime = 1, 0");
    until(&mut d, "!v.seeking && !lone.seeking");
    run(&mut d, "watch 0.3");
    // Nobody has ever seen this film, and yet its picture is the one that the other film shows on the screen.
    run(&mut d, "js read(lone, 0, 0), 0\nwatch 0.1");
    let top = 600.0 - run(&mut d, "js innerHeight").parse::<f32>().unwrap();
    let mut colors = std::collections::HashSet::new();
    for (x, y) in (0..90).step_by(6).flat_map(|y| (0..160).step_by(8).map(move |x| (x as f32 + 0.5, y as f32 + 0.5))) {
        let (film, drawn) = (d.pixel((x, top + y)), d.pixel((x, top + 90.0 + y)));
        let far = (0..3).map(|i| (film >> (8 * i) & 255).abs_diff(drawn >> (8 * i) & 255)).max().unwrap();
        assert!(far <= 2, "{x} {y}: {film:06x} {drawn:06x}");
        colors.insert(film);
    }
    assert!(colors.len() > 5, "the film shows something");
    // Any size, a part of it, another moment, a bitmap.
    assert_eq!(run(&mut d, "js (() => { const p = read(lone, 0, 0, 16, 9); return [p[3], p[15 * 4 + 3], p[17 * 4 + 3]].join(); })()"), "255,255,0");
    assert_eq!(run(&mut d, "js read(lone, 80, 0, 80, 90, 0, 0, 160, 90).every((x, i) => i % 4 < 3 || x == 255)"), "true");
    run(&mut d, "js window.old = read(lone, 0, 0), lone.currentTime = 0.2, 0");
    until(&mut d, "!lone.seeking");
    assert_eq!(run(&mut d, "js read(lone, 0, 0).some((x, i) => Math.abs(x - old[i]) > 40)"), "true");
    run(&mut d, "js createImageBitmap(lone).then((b) => window.bitmap = b), 0");
    until(&mut d, "window.bitmap");
    assert_eq!(run(&mut d, "js [bitmap.width, bitmap.height, read(bitmap, 0, 0).join() == read(lone, 0, 0).join()].join()"), "160,90,true");
    // It moves for the script alone, too.
    run(&mut d, "js window.seen = new Set(), lone.loop = true, lone.play(), setInterval(() => seen.add(read(lone, 0, 0).join()), 30), 0");
    until(&mut d, "seen.size > 8");
    // What another server sent stays secret, whichever way it came, unless that server agrees.
    let other = server("");
    run(&mut d, &format!("js window.far = [film('{other}/a.mp4'), film('/away?{other}/a.mp4'), film('{other}/away?' + location.origin + '/a.mp4'), film('{other}/free/a.mp4', ''), film('/away?/a.mp4')], 0"));
    until(&mut d, "far.every((f) => f.readyState == 4)");
    // A film that hasn't been drawn in time has given nothing away yet.
    let drawn = "js far.every((f) => { try { return read(f, 0, 0)[3] == 255; } catch { return true; } finally { c.width = 160; } })";
    while run(&mut d, drawn) != "true" {
        run(&mut d, "watch 0.05");
    }
    assert_eq!(run(&mut d, "js far.map(safe).join()"), "SecurityError,SecurityError,SecurityError,read,read");
    // It is the same with pictures.
    run(&mut d, &format!("js window.photos = ['{other}/red.png', '{other}/away?' + location.origin + '/red.png', '/away?/red.png'].map((src) => Object.assign(new Image(), {{ src }})), 0"));
    until(&mut d, "photos.every((p) => p.complete && p.naturalWidth)");
    assert_eq!(run(&mut d, "js photos.map(safe).join()"), "SecurityError,SecurityError,read");
}

#[test]
fn a_script_feeds_bare_sound() {
    if !able() {
        return;
    }
    let mut d = open(page!("<audio id=a muted></audio><script>
        const media = new MediaSource(); a.src = URL.createObjectURL(media);
        media.onsourceopen = async () => {
            const b = media.addSourceBuffer('audio/mpeg');
            say(b.mode);
            try { b.mode = 'segments'; } catch (e) { say(e.name); }
            const data = await (await fetch('a.mp3')).arrayBuffer();
            for (let i = 0; i < 2; i++) await new Promise((ok) => { b.onupdateend = ok; b.appendBuffer(data); });
            media.endOfStream();
            say('done');
        };
    </script>"));
    until(&mut d, "log.includes('done') && a.readyState == 4");
    assert_eq!(run(&mut d, "js log.join()"), "sequence,TypeError,done");
    assert_eq!(run(&mut d, "js [a.buffered.length, a.duration > 3.9 && a.duration < 4.3, MediaSource.isTypeSupported('audio/aac'), MediaSource.isTypeSupported('audio/mpegurl')].join()"), "1,true,true,false");
    run(&mut d, "click 600 500\njs a.currentTime = 3.5, a.play(), 0");
    until(&mut d, "a.ended");
}

/// The first picture of a film may be the last thing a page waits for.
#[test]
fn the_bar_learns_that_a_film_has_come() {
    if !able() {
        return;
    }
    let mut d = open("<!doctype html><title>film</title><video src=a.mp4 muted width=320></video>");
    run(&mut d, "wait\nwatch 1");
    let before = d.px.clone();
    // Now everything is painted anew.
    run(&mut d, "size 800 601\nsize 800 600");
    assert!(before == d.px);
}

/// Pictures that came while the page was too busy to paint are dropped ones, and players choose a worse film when there are many.
/// Those of a film that nobody sees are not.
#[test]
fn a_busy_page_admits_what_it_dropped() {
    if !able() {
        return;
    }
    let mut d = open(page!("<video id=v src=a.mp4 muted loop autoplay width=160></video>"));
    // Only the page can start it over, so its end must not come while the page is busy.
    until(&mut d, "v.currentTime > 0.2 && v.currentTime < 0.8");
    let dropped = |d: &mut Driver| run(d, "js v.getVideoPlaybackQuality().droppedVideoFrames").parse::<u32>().unwrap();
    let before = dropped(&mut d);
    run(&mut d, "js { const t = performance.now(); while (performance.now() - t < 600); }\nwatch 0.1");
    let busy = dropped(&mut d);
    assert!(busy > before + 4, "{before} and {busy}");
    run(&mut d, "cover on\nwatch 0.6\ncover off");
    let hidden = dropped(&mut d);
    assert!(hidden < busy + 4, "{busy} and {hidden}");
}

/// What the screen shows when the system lays the film and its lids over the window. `None` when the window paints the film itself.
fn composed(d: &Driver) -> Option<Vec<u32>> {
    let (still, place, shown, top) = d.browser.film()?;
    let picture = still.source()?.downcast::<rf_media::picture::Picture>().ok()?;
    let (mut px, w) = (d.px.clone(), d.browser.pixels().0);
    let (x, y, n) = (place.x0 as usize, place.y0 as usize, place.w() as usize);
    let from = ((shown.part.x0 * still.w as f32).round() as usize, (shown.part.y0 * still.h as f32).round() as usize);
    for i in 0..place.h() as usize {
        picture.row(from.0, from.1 + i, &mut px[(y + i) * w + x..][..n]);
    }
    for l in &shown.lids {
        let [x, y, n, _] = l.place;
        for (i, row) in l.px.chunks(n).enumerate() {
            for (under, over) in px[(top + y + i) * w + x..].iter_mut().zip(row) {
                let left = 255 - (over >> 24);
                let part = |c: u32| ((over >> c & 255) + ((*under >> c & 255) * left + 127) / 255).min(255) << c;
                *under = 0xFF00_0000 | part(16) | part(8) | part(0);
            }
        }
    }
    Some(px)
}

/// The most that any colour of any pixel differs by.
fn differs(a: &[u32], b: &[u32]) -> u32 {
    let one = |(a, b): (&u32, &u32)| [0, 8, 16].map(|c| (a >> c & 255).abs_diff(b >> c & 255)).into_iter().max().unwrap();
    a.iter().zip(b).map(one).max().unwrap()
}

/// A film that the system shows by itself looks the same as a painted one, also with round corners, controls and half of it scrolled
/// away. Popups of the browser lie on it.
#[test]
fn a_film_that_the_system_shows_looks_the_same() {
    if !able() {
        return;
    }
    let mut d = open(page!("<style>body{background:linear-gradient(90deg,#f80,#08f);height:2000px}div{position:relative;width:320px;height:180px;margin:20px;border-radius:14px;overflow:hidden}
        p{position:absolute;left:0;right:0;bottom:0;margin:0;padding:8px;color:#fff;background:linear-gradient(#0000,#000c)}</style><div><video id=v src=a.mp4 muted loop autoplay width=320></video><p id=p>0:01 / 0:02</p></div>"));
    d.browser.films = Some(0);
    let left = |d: &mut Driver| {
        let start = Instant::now();
        while composed(d).is_none() {
            assert!(start.elapsed() < Duration::from_secs(15), "the film is never left to the system");
            run(d, "watch 0.05");
        }
    };
    left(&mut d);
    run(&mut d, "watch 0.3");
    let count = |d: &Driver| d.browser.film().unwrap().2.lids.len();
    assert!((3..=5).contains(&count(&d)), "{}", count(&d));
    // Only what lies on the film is painted again, and only when it changes.
    let lid = |d: &Driver| d.browser.film().unwrap().2.lids.iter().map(|l| l.px.clone()).collect::<Vec<_>>();
    let before = lid(&d);
    run(&mut d, "watch 0.2");
    assert!(before.iter().zip(&lid(&d)).all(|(a, b)| std::sync::Arc::ptr_eq(a, b)));
    run(&mut d, "js p.textContent = '0:02 / 0:02'\nwatch 0.1");
    assert!(before.iter().zip(&lid(&d)).any(|(a, b)| a != b));
    run(&mut d, "js v.pause()\nwatch 0.1");
    for scroll in ["js 0", "js scrollTo(0, 90)", "js scrollTo(0, 0)"] {
        run(&mut d, scroll);
        run(&mut d, "watch 0.1");
        let direct = composed(&d).expect(scroll);
        d.browser.films = None;
        d.draw();
        assert!(d.browser.film().is_none());
        let far = differs(&direct, &d.px);
        assert!(far <= 3, "{scroll}: {far}");
        d.browser.films = Some(0);
        d.draw();
        assert!(d.browser.film().is_some());
    }
    // A menu and the box for searching lie on the film, and the page paints it until they are gone.
    run(&mut d, "size 400 500");
    for over in ["right 100 120", "key Ctrl+f"] {
        run(&mut d, over);
        run(&mut d, "watch 0.1");
        assert!(d.browser.film().is_none(), "{over}");
        run(&mut d, "key Escape\njs v.play(), 0");
        left(&mut d);
    }
    // Pictures that the decoder made while something lay on the film may still come.
    let start = Instant::now();
    let direct = loop {
        run(&mut d, "js v.pause()\nwatch 0.1");
        if let Some(px) = composed(&d) {
            break px;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "the film is never left to the system again");
        run(&mut d, "js v.play(), 0\nwatch 0.2");
    };
    // At rest the decoder and its memory go away, and the window takes the film back. The mouse lies on the film and changes nothing.
    assert!(d.browser.mouse.1 > 100.0);
    rested(&mut d, 0);
    assert!(d.browser.film().is_none());
    let far = differs(&direct, &d.px);
    assert!(far <= 3, "at rest: {far}");
}
