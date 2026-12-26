<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo/logo-dark.svg">
  <img src="assets/logo/logo.svg" alt="Rustafari" width="420">
</picture>

# Rustafari

A web browser written from scratch in Rust, with its own engine. **Proudly made in Poland 🇵🇱**

> **🔨 Public build.** The browser is being built in the open, from day one (23 December 2026). Code lands here as it is written, along with the bugs, the measurements and the ideas that failed. See [progress](#progress).

## Where the idea came from

Someone in a thread on X suggested: if vibe coding is that easy, build a new browser on the level of Chrome or Firefox, from the ground up, without Chromium or Gecko. The [answer](https://x.com/l_dudzic/status/2135708048668688810?s=20), translated from Polish:

> Ok. Challenge accepted. In Rust, of course, so that it's insanely fast.

This is a project for fun. It is meant to find out **how far vibe coding can go**: a human sets the direction and the priorities, and AI ([Claude Code](https://claude.com/claude-code)) writes the code.

**Rules of the challenge:**

- no Chromium, Gecko, WebKit or any other existing browser engine
- our own HTML and CSS rendering engine
- our own JavaScript engine
- the bar: the level of Chrome and Firefox

Existing libraries are used only in the foundation, for things like encryption and the system window. The full split is under [Scope](#scope).

![Polish Wikipedia rendered by Rustafari](docs/wikipedia.png)

*The article about Poland on [Polish Wikipedia](https://pl.wikipedia.org/wiki/Polska) (content: CC BY-SA 4.0), drawn by Rustafari. We had to start somewhere, so we started at home.*

> [!WARNING]
> This is an early experiment. It has no sandbox and no security audit, so don't use it for banking, email or anything else that matters.

## Goals

The openness of Firefox and the rendering quality of Chrome. When goals conflict, the higher one wins:

1. **Rendering quality.** The reference is the specification and what Chrome does.
2. **Lightness**, especially RAM use and startup time.
3. **Design.**

The principles are DRY, KISS and unconventional ideas, with measurements deciding which ones stay. Results, including failures, go into the [experiment log](docs/EKSPERYMENTY.md). It is still in Polish; the translation is on its way, together with the code comments.

## Scope

| We write | We reuse |
|---|---|
| HTML, DOM, CSS, page layout | TLS (`rustls`) |
| painting and the interface | the window (`winit`, `softbuffer`) |
| HTTP/1.1, HTTP/2 and URLs | font reading and shaping (`swash`, `fontdb`) |
| the JavaScript engine | image decoders (`image`), gzip, character encodings |

Linux first, Windows later.

## Progress

Follow it in the [commits](https://github.com/realcgslav/rustafari/commits/main). Measurements and failed ideas are in the [experiment log](docs/EKSPERYMENTY.md).

We measure layout quality with WPT reference tests: the engine draws a test and its reference, and the two images have to match.

| Date | WPT layout tests | What was added |
|---|---|---|
| 23 Dec 2026 | 5401 of 7698 (70%) | first measurement |
| 23 Dec 2026 | 5921 of 7698 (77%) | CSS counters, `::first-letter`, `quotes`, `clip`, `revert` |
| 23 Dec 2026 | 6062 of 7698 (79%) | grid rework: negative lines, `dense`, `auto-fit`, positioned items |
| 23 Dec 2026 | 6163 of 7698 (80%) | `<col>` and anonymous tables |
| 23 Dec 2026 | 6179 of 7698 (80%) | margins in grid and flex, baselines, line height as in Chromium |
| 23 Dec 2026 | 6323 of 7698 (82%) | collapsed table borders (`border-collapse`) rewritten |
| 23 Dec 2026 | 6355 of 7698 (83%) | SVG and CSS masks |
| 23 Dec 2026 | 6364 of 7698 (83%) | `em` in line height, kerning across elements, `round()`, cell heights |
| 23 Dec 2026 | 6365 of 7698 (83%) | forms, tabs, selection, scrollable areas |
| 23 Dec 2026 | 6365 of 7698 (83%) | web fonts, cookies, brotli, POST forms |
| 23 Dec 2026 | 6369 of 7698 (83%) | line height computed from every font used |
| 23 Dec 2026 | 6446 of 7698 (84%) | `ex` and `ch` units from the real font, fallback fonts, OpenType features |
| 23 Dec 2026 | 6455 of 7696 (84%) | negative margins, and floats next to unbreakable text |
| 23 Dec 2026 | 6462 of 7696 (84%) | spaces at the end of a line |
| 24 Dec 2026 | 6465 of 7696 (84%) | form controls, shaded borders, quirks mode, `<picture>` |
| 24 Dec 2026 | 6475 of 7696 (84%) | shifting elements within a line, aspect ratios, float widths |
| 24 Dec 2026 | 6432 of 7696 (84%) | same code, but the official image comparison rule: every pixel has to match |
| 24 Dec 2026 | 6516 of 7696 (85%) | grid rewritten: subgrids, `grid-lanes`, painting in `order` |
| 24 Dec 2026 | 6686 of 7696 (87%) | right-to-left text, 3D transforms, backgrounds, colours, list markers, text decorations |
| 24 Dec 2026 | 6826 of 7696 (89%) | vertical writing combined with right-to-left text |

*The set: CSS 2, flexbox, tables and part of grid. Since 24 December every pixel has to match; before that 40 pixels could differ. Tests that need JavaScript (509) and blank images (15–17) don't count. The same engine draws the reference, so this is not a comparison with Chrome.*

Here we compare ourselves directly with the public Chrome and Firefox results from [wpt.fyi](https://wpt.fyi). These are all the CSS image tests, including features we don't support yet. The goal is to beat both. **As of 25 December we pass 90.1%, against 86.9% for Chrome and 81.2% for Firefox.** Part of that depends on how you count. A page painted in a single colour used to count against us even when it matched, as proof of nothing. Now only an all-white page does, unless the reference is meant to be blank. By our old, stricter rule we last scored 87.7% (before the latest painting and text work), still ahead. The browsers' own results have no such rule at all.

An average also hides a lot. We are far ahead in `css-grid`, `css-gaps`, `css-overflow` and `css-counter-styles`, where the whole lead in the last one comes from rare numbering styles that Chrome and Firefox don't build in. We are far behind Chrome in `css-pseudo` and `css-inline`, though ahead of Firefox in both. 3579 tests that we pass fail in Chrome or Firefox, and 651 that both of them pass fail here. **It doesn't mean pages look better here than in Chrome:** real pages use the features where Chrome is strong more often than the ones where we are.

| Area | Tests | Rustafari | Chrome 159 | Firefox 162 |
|---|---|---|---|---|
| **All of CSS** | 24,466 | **90.1%** | 86.9% | 81.2% |
| `CSS2` | 6,308 | 97.5% | 97.9% | 97.7% |
| `css-grid` | 1,856 | **89.4%** | 52.7% | 51.1% |
| `css-text` | 1,585 | **80.7%** | 80.4% | 75.6% |
| `css-break` | 1,236 | 85.2% | 85.4% | 50.2% |
| `css-writing-modes` | 1,173 | 97.8% | 96.6% | 97.8% |
| `css-flexbox` | 1,030 | 92.4% | 98.9% | 92.0% |
| `css-ui` | 965 | 90.8% | 98.2% | 95.9% |
| `css-transforms` | 798 | 96.7% | 99.0% | 98.7% |
| `css-overflow` | 773 | **77.2%** | 56.3% | 41.1% |
| `css-sizing` | 618 | 84.6% | 89.6% | 79.0% |
| `css-backgrounds` | 584 | 94.2% | 82.4% | 94.3% |
| `css-gaps` | 583 | **91.1%** | 61.6% | 8.1% |
| `css-images` | 497 | **88.3%** | 79.5% | 86.1% |
| `css-multicol` | 474 | 96.8% | 97.9% | 81.9% |
| `css-counter-styles` | 423 | **93.1%** | 64.3% | 61.9% |
| `css-masking` | 419 | 88.8% | 88.8% | 89.7% |
| `css-fonts` | 390 | 76.2% | 84.4% | 86.9% |
| `filter-effects` | 409 | 90.2% | 91.0% | 82.4% |
| `css-text-decor` | 339 | **92.3%** | 76.1% | 85.8% |
| `css-color` | 321 | **94.4%** | 92.5% | 91.9% |
| `css-pseudo` | 281 | 72.6% | 90.0% | 70.1% |
| `css-position` | 268 | 93.7% | 98.9% | 78.0% |
| `css-shapes` | 245 | **98.0%** | 97.6% | 90.6% |
| `css-inline` | 196 | 66.8% | 85.2% | 58.2% |

*As of 24 December 2026: the largest areas and the ones where we are weakest. Computed by [`tools/wptfyi.py`](tools/wptfyi.py). Chrome and Firefox are tested by the official WPT infrastructure, we use our own tool with the same rule: every pixel has to match unless the test itself declares a tolerance. Since scripts were connected we also run 3.5 thousand tests that need them. They used to count as failures, so 7 of that day's 15.7 points of growth come mostly from them, and the rest from columns and form controls. **Correction:** we used to report 45.3% here, but our tool allowed 40 differing pixels. Under the official rule that version scored 44.7%.*

The third measure is real pages. [`tools/geometria.py`](tools/geometria.py) gives the same HTML, without scripts, to us and to Chromium, then compares the position of every element to within 1 px.

| Page | Elements | In the right place | No error of their own |
|---|---|---|---|
| Hacker News | 731 | 99.3% | 99.3% |
| Polish Wikipedia, "Polska" | 17,174 | 28.7% | 98.9% |
| MDN, `display` | 1,848 | 99.6% | 99.6% |

*On a long page a single error near the top shifts everything below it, hence the low number in the third column. "No error of their own" means the right size and the right position relative to the neighbours. MDN went up from 4.3% and 48.4% thanks to Shadow DOM, a `:has()` fix and widths computed from `aspect-ratio`, and partly because in the old measurement neither browser received that page's fonts. The goal is to do better than Chrome, not just the same, but first we have to catch up.*

**In progress:** speed on pages with a lot of script.

## What works

- **HTML:** a parser that follows the WHATWG algorithm. It passes all 3898 tree construction tests we run from [web-platform-tests](https://github.com/web-platform-tests/wpt). The `scripted_*` files are skipped.
- **CSS:** the cascade, layers, `@scope`, variables with `@property`, nesting, media queries, `@supports` and `@container`.
- **Colours:** `oklch`, `lab`, `color()`, `color-mix()`, relative colours and `light-dark()`, in gradients too.
- **Effects:** `filter` (also with SVG filters through `url(#id)`), `backdrop-filter`, `mix-blend-mode`, `clip-path` and masks (also from SVG), `border-image`, `mask-border`, `zoom`, motion paths (`offset-path`), `object-view-box`, fixed backgrounds and 3D transforms. One filter has a bounded cost: `blur(5000px)` takes 46 MB instead of the 7.4 GB it took before.
- **Motion:** CSS transitions and animations, Web Animations and their events. Animations can run with scrolling (`scroll()`, `view()`, `ScrollTimeline`), without a new layout when only transforms and opacity move. A loading spinner takes 1.4% of one core (measured without a window), and a page at rest draws no frames at all. The system's reduced motion setting is respected.
- **Text:** right-to-left and mixed text, `text-wrap: balance` and `pretty`, underlines that skip letters, text stroke, soft hyphens and custom list markers.
- **Shadow DOM** declared in HTML: slots, `:host`, `::slotted()`, `::part()` and styles scoped to a component.
- **Layout:** blocks, text, floats, flexbox, grid (with subgrids and `grid-lanes`), tables, columns with fragmentation (`columns`, `break-*`), positioning (with `anchor()` and `position: sticky`), text flowing around shapes (`shape-outside`), `line-clamp`, `text-box-trim`, decorated gaps (`css-gaps`), vertical writing (`writing-mode`, `text-orientation`, `text-combine-upright`).
- **Painting on the CPU:** gradients, shadows with a true Gaussian blur, rounded corners, transforms.
- **SVG and CSS masks:** inline, in `<img>` and in backgrounds, with gradients, patterns, clipping and text. Drawn by our own rasterizer, sharp at any scale.
- **Web fonts:** TTF, OTF, WOFF and WOFF2, including variable ones. Only the fonts the text uses are downloaded, and they go away with the page.
- **Typography:** OpenType features and font axes from CSS, small caps, and `ch`, `ex`, `cap` and `ic` units taken from the font's own metrics. Missing characters come from the same system font as in Chromium, chosen by language. Colour fonts work in both COLR formats, with `font-palette`. Text can be hyphenated (`hyphens: auto`) in eight languages, Thai, Lao, Khmer and Burmese break between words, and `initial-letter` makes drop caps.
- **Networking:** our own HTTP/2 and HTTP/1.1 client with TLS, redirects, gzip and brotli, and an in-memory cache. Leaving a page cancels its downloads, and one slow server doesn't hold up images from others. Persistent cookies are kept on disk, readable only by their owner; session cookies go away when the program closes, unless you have chosen to start with the last tabs: then they are kept with them, in a file of their own that is deleted when you turn that off. Third-party cookies are blocked. All parts of a secure page come over HTTPS, also those it asks for without it, servers that want only secure connections (HSTS) are remembered, and `Referrer-Policy` is respected. We introduce ourselves to sites as `Rustafari` and don't pretend to be Chrome. The one exception is Google Fonts, which otherwise sends much larger files.
- **Forms:** every HTML control, with the sizes and looks of Chromium, submitted with GET and POST, including files. Dates have a calendar, colours have a picker and sliders can be dragged.
- **Images:** PNG, JPEG, GIF, WebP, BMP, ICO and SVG, with file selection through `<picture>`, `srcset` and `sizes`. Pixels are decoded only near the window and only at the size needed.
- **Interaction:** `:hover`, `:focus` and `:active`, text selection in the page's own colours (`::selection`), highlights from scripts (`CSS.highlights`), links to words on a page (`#:~:text=`), the clipboard with text and pictures, pasting marked text with the middle button, dragging, scrollable areas, `position: sticky`. On a touchpad the page speeds up with the fingers and keeps rolling after they lift.
- **JavaScript engine:** the modern language with modules, classes, `async` and generators, its own regular expressions, no dependencies and no `unsafe`. It passes 99.9% of the test262 tests we run. The garbage collector works in small steps: scrolling through wp.pl and gazeta.pl, its longest stop is about 4 ms of CPU time, where it was 57 and 45. It runs lodash, prettier and the TypeScript compiler, among others.
- **Scripts on pages:** the DOM, events, modules, `fetch`, history, observers, custom elements and Shadow DOM from script. A page without scripts doesn't start the JavaScript engine and pays no memory for it. On the next visit, functions that nobody called are skipped without being read: YouTube then takes 8% fewer instructions, the BBC 1%. Set `RUSTAFARI_KONSOLA=1` in the environment to print console messages.
- **WebAssembly:** our own interpreter, without `unsafe` and without machine code made at run time. SIMD and exceptions are in. Doom runs at about its full 35 frames a second, and SQLite, OpenCV, Graphviz and ffmpeg work. A page that doesn't use it pays nothing for it.
- **What pages keep and share:** `localStorage` and IndexedDB stay after the program closes, apart for each site and in your own folder. Tabs and workers of one site share them, with locks between them. Editors in pages have undo, bold and italic, and a page with unsaved changes asks before it is left. WebSocket and `EventSource` lines that may be silent for hours, requests with cookies to other servers of the same site when they agree (cookies of other sites are blocked), `crypto.subtle`, dialogs of scripts, and writing in `contenteditable` (undo and bold there are still missing). A page may write to the clipboard only right after you do something, and may never read it unless you paste. Position, camera, microphone and notifications are always refused.
- **Embedded pages:** `<iframe>`, `<object>` and `<embed>` with scripts, `postMessage`, `sandbox` and history. One site can't look inside another, but our code enforces that, not a separate process. A page with one frame takes 28 MB, with ten 69 MB.
- **Canvas:** 2D `canvas` and `OffscreenCanvas`, on the same rasterizer as the rest of the page.
- **Video and sound:** MP4, WebM, MP3, Ogg, FLAC and WAV files play, with quiet controls of our own. Players that put a film together by scripts (Media Source Extensions) work too, checked on arte.tv and Dailymotion. Decoding uses the system's FFmpeg in a separate process that can't open files or reach the network; without that sandbox films don't play. A silent film out of sight, in a hidden tab or in a covered window plays on without a decoder. Pages in hidden tabs and covered windows know it, draw nothing and wake the processor once a second; those that play sound keep going. Sound goes through PipeWire or PulseAudio. Scripts can draw films on a canvas. A 720p film takes as much of a core as in Chromium without a graphics card (24% and 23%) and about a quarter of the memory (106 MB against 390); 1080p at 60 frames a second takes a fifth more than Chromium (105% against 88%, loaded computer, no windows, 25 December 2026).
- **PDF files** open in a tab: text can be selected, searched and copied, links work, and the file can be saved. The first page of a long file shows before the rest has loaded, when the server gives out parts of files. Text copied from Arabic, Hebrew, Indian and vertical Japanese files comes out as it was written. A closed process without files or network reads them. The [hayro](https://github.com/LaurenzV/hayro) library takes a file apart, painting is ours. Forms can't be filled in yet
- **Window:** one 44 px line in which the active tab is also the address: it shows the site, and a click opens the full address. The field searches, suggests, completes known sites and has "Paste and go". There are bookmarks (Ctrl+D, Ctrl+Shift+O), history (Ctrl+H), downloads straight to disk (Ctrl+J) that open with a click if their type is harmless, find in page, zoom, full screen (F11). A new tab is the logo with the address field under it. Tabs have site icons and follow the hand when dragged. Among many tabs, switching doesn't move the others, and a closed tab comes back with its history and place on the page. The whole bar works from the keyboard. Right-click menus show the shortcuts and know links, pictures, e-mail addresses, selected text and fields; a page may put its own menu there, and Shift brings ours back. The menu key and Shift+F10 open them from the keyboard. On a touchpad, two fingers sideways go back and forward, and Ctrl with two fingers zooms, sharp at every step. Settings (Ctrl+,) hold the search engine, what opens at the start (the last tabs too), colours, default zoom, the downloads folder and deleting history or site data. The interface and pages that support it follow the system's dark mode. There is no separate title bar: the browser's own bar moves the window and a double click maximizes it. The interface is an HTML page drawn by the same engine.
- **Dragging:** files from other programs go into a page's fields and drop zones, or open in a new tab when the page doesn't want them, so nothing written in a form is lost. Links, pictures and selected text can be carried into other programs, into fields, onto the bar, and to another tab: held over it for a moment, they bring it to the front. A page never learns where a dropped file lies on the disk.
- **Your data** stays in `~/.local/share/rustafari`, unencrypted but readable only by you. The environment variables `RUSTAFARI_DATA` and `RUSTAFARI_DOWNLOADS` change the folders.
- **Signing in:** forms, tokens, sign-in through another site by redirect or in a small window, compared with Chrome step by step on a local server. With a real Google account Gmail, Drive and Calendar work, though Google shows a notice that it doesn't support this browser. Routers and other servers with HTTP Basic get a question of our own; the login stays in memory and no page of another site can use it.
- **A busy page still moves:** the wheel, arrow keys and areas inside the page scroll while its scripts run and while it is laid out.
- **Crashes:** a bug in the engine closes only the page that caused it. Running out of stack is the exception and still ends the whole program. Scripts, styles, elements and drawings nested tens of thousands deep don't cause it any more.

![The start page: a small lion built from dreadlocks above a light address field](docs/start.png)

## What is still missing

- rounded window corners
- calm news portals: wp.pl, gazeta.pl and onet.pl, their consent windows included, scroll at a median of about 17 ms between frames while their scripts run, but some frames take over 20 ms: 4% on wp.pl, 9% on gazeta.pl and 7% on onet.pl (five rides each on a computer busy with other work, 25 December 2026). A scrolled page is shown before its scripts hear about it, so what they change on scroll comes one frame later. The longest stop in 15 rides over five portals was 94 ms, where it had been 388. Onet.pl sometimes loads for over 15 s, and its pictures come late then. At rest wp.pl uses about a quarter of a core for its snow (Chrome without a GPU: two thirds)
- short script tasks: the consent window of gazeta.pl runs two of them of 0.4 to 1 s each (1.7 to 2.6 s for the longest before 25 December 2026), and clicks on the page wait until they are done
- speed on pages with a lot of script: the GitHub home page takes 2.7 s of CPU time and the BBC 3.9 s
- YouTube plays only the first minute of a film: then its server asks for a proof that we are a browser it knows, and we don't work around that. Films under DRM don't play at all. Films aren't decoded on the graphics card. On Wayland the compositor paints them from their planes: a 720p film at 60 frames a second with controls takes about half of a processor core, compositor included (in Chrome about three quarters), and a 1080p one a little over one core, as in Chrome (measured on a page of our own on a busy computer, 26 December 2026)
- saved passwords, passkeys, `Digest` sign-in, and calling functions of the window that opened this one
- typing into the search field of a very long Wikipedia article: a letter takes about 6 ms of layout, in Chromium 0.5 ms
- scrolling a long Wikipedia article in a real window: 95% of the gaps between pictures are under 59 ms, in Chrome under about 20 ms (medians of 6 rounds on a fully loaded computer, 25 December 2026)
- portals left open for ten minutes take 120 MB (wp.pl), 330 MB (onet.pl) and 410 MB (gazeta.pl), part of it garbage of their scripts. Chrome takes 540 MB on wp.pl and 840 MB on gazeta.pl, Firefox 750 and 1160 (one run each)
- Google Docs opens a document and saves what is typed, under a notice that the browser isn't supported. Google Sheets opens too. In Google Slides words overlapped, because positions inside `<svg>` couldn't be asked for; now they can, but Slides hasn't been looked at since
- isolating sites in separate processes. A memory bug in the engine wouldn't stop at a frame's boundary, so the protection is weaker than in Chrome
- `Content-Security-Policy`, of which only `frame-ancestors` works, and `integrity` on scripts and styles. Being worked on
- in scripts: `OffscreenCanvas` in workers (Web Workers and `SharedWorker` work, at about 0.24 MB for an idle one), and WebGL
- in WebAssembly: threads with shared memory, types with a garbage collector, and calls that wait for a promise. It is interpreted, so heavy work is slow: Squoosh needs 18 to 29 s for a photo
- in the JavaScript engine: compiling to machine code (JIT), `Temporal` and full `Intl`
- shadows and underlines in `::selection` and `::highlight()`, and `caret-shape`
- `corner-shape`, `border-shape` and `offset-path: url()`
- correct spelling of every word in Hindi, Bengali, Gujarati, Telugu, Sinhala and Burmese: the library that shapes the letters picks wrong glyphs in some words, from about 4% in Gujarati to two thirds in Burmese
- dates and numbers of scripts in Korean, Japanese, Chinese, Hindi, Arabic, Hebrew, Thai and Portuguese come out in English form
- filters, animations and `foreignObject` in SVG
- HTTP/3
- `palette-mix()` for colour fonts
- `exportparts`
- sites that check the browser with a script before letting it in, such as nytimes.com
- resuming downloads, and private windows
- dropping whole folders onto a page, and a page's own picture for what it drags (`setDragImage`). On X11 and Windows things can be dragged only inside the browser, and files into it
- a shadow and rounded corners around the window, because the browser draws its own frame
- AVIF images

## Compared with Chromium

The goal is to beat Chrome and Firefox in public browser tests. Defeats are listed here too.

| Screenshot of a page, 1280×800 | Rustafari | Chromium 159 |
|---|---|---|
| Blank page | **0.02 s** | 0.38 s, 375 MB |
| Hacker News | **1.45 s, 19 MB** | 1.61 s, 391 MB |
| MDN, `display` | 1.27 s, **70 MB** | **0.92 s**, 452 MB |
| Polish Wikipedia, "Polska" | 4.76 s, **118 MB** | **2.95 s**, 538 MB |
| GitHub's home page | 4.43 s, **120 MB** | **1.69 s**, 551 MB |

**We use 4 to 20 times less memory, but with scripts on Chromium loads bigger pages up to 2.6 times faster.** Before we ran scripts, and with them turned off in Chromium, we were ahead on time too.

*As of 24 December 2026, medians of 3 alternating runs (5 for the blank page), [`tools/porownanie.py`](tools/porownanie.py): no window, a fresh profile, scripts on in both. Flatpak's sandbox time is subtracted, and memory is the peak PSS of all processes. The two may not agree on when a page is finished. Part of our lead in memory comes from not having the separate processes that isolate pages from each other in Chromium.*

What a person waits for is a different question from a finished screenshot, so there is a second measurement, on another computer, in browsers that already run, with an empty cache:

| Milliseconds from the start | First picture: Rustafari | Chromium 159 | `load`: Rustafari | Chromium 159 |
|---|---|---|---|---|
| GitHub's home page | 783 | **760** | 1788 | **1349** |
| Polish Wikipedia, "Polska" | 684 | **604** | 3146 | **1223** |
| MDN, `display` | **243** | 460 | 1306 | **536** |
| Hacker News | **833** | 1004 | **1016** | 1129 |
| BBC | 285 | **280** | 1059 | **800** |

**The first picture comes about as soon as in Chromium, sometimes sooner. Finishing the page takes us up to 2.6 times longer.** Later the same day a long page began to show its start before the rest of it is laid out: on Wikipedia the first content came after 518 ms, where Chromium took 724 (medians of 5 on the second, busy computer). On Wikipedia most of that was laying out the whole article again seven or eight times. Since then, parts of a page that did not change keep their finished layout: on a second, busy computer the article went from 5.6 s to 4.3 s, with 38% fewer instructions for the whole visit. A sheet or an element added by a script now restyles only what its rules concern, which took the article down to about 3.2 s and halved the layout time of wp.pl and gazeta.pl. Chromium takes 1.3 to 1.7 s there, so it still finishes first.

*24 December 2026, medians of 5 alternating runs on live sites, [`tools/milestones.py`](tools/milestones.py). Other work was running on the computer, so differences under about 15% mean nothing.*

| Public test | Status |
|---|---|
| [WPT](https://wpt.fyi), layout and CSS | ahead of Chrome: 90.1% of all of CSS against 86.9%. Our older, stricter count gave 87.7% before the latest painting and text work and has not been repeated since |
| [WPT](https://wpt.fyi), scripts | subtests: `dom` 95.5%, `html/dom` 99.0%, `css/selectors` 90.8%. Only subtests that reported in are counted: 1066 of 1229 files ran to the end |
| [test262](https://test262.fyi), the JavaScript language | 44,555 of 54,111 (82.3%), or 99.9% without the skipped ones. Most of those are `Temporal`, which we don't have |
| [Speedometer 3.1](https://browserbench.org/Speedometer3.1/) | runs unmodified, all 32 suites. The score is 4.45 ± 0.36, measured without a window, before the latest work on the engine. Not yet compared with Chrome and Firefox |
| [JetStream 3](https://browserbench.org/JetStream/), JavaScript tests only | losing: 21.2, against 31.7 for V8 without its JIT and 117.3 with it. All 62 tests run, in a third of the memory V8 takes. The tests with WebAssembly aren't measured yet. Our own shell comparison with 5 iterations, not an official score |
| [MotionMark](https://browserbench.org/MotionMark/) | not run yet |
| JavaScript microbenchmarks, interpreter only | losing: 721 ms against 589 ms for V8 without its JIT and 138 ms with it, on the same computer |

## Early measurements

One computer, a 1280×800 window, unless noted:

| What | Result |
|---|---|
| Blank start, release build (measured on a second computer) | 19.3 million instructions, 25 MB peak memory; the program is 38.7 MB, of which 6.3 MB came with PDF files and about 1.4 MB came with hyphenation patterns and word dictionaries |
| Next frame (Hacker News, MDN, Wikipedia, onet) | 0.5–3 ms |
| gazeta.pl left alone in a window for 2 minutes, consent question open | 5.1% of a core on average, Chrome 13.2% (2 rounds; in one of them Chrome ended lower than we did) |
| The "Polska" article on Wikipedia, with network and images | about 2 s |
| Memory (PSS) with that article, no window | 69 MB, down from 125 MB |
| The Guardian's home page, no window | 35 MB, down from 72 MB |
| A page with 40 photos of 12 Mpx each | 81 MB, down from 1985 MB |
| Jumping to the end of that photo page | about 120 ms, up from about 40 ms |
| The same tab after 30 s in the background | 39 MB including the browser |
| Restyling a link under the mouse on that page | 15–17 ms |

A real window takes more, but hasn't been measured since these changes. The background tab result is older.

## Running it

You need Linux and a current stable Rust.

```sh
cargo run --release -p rustafari -- wikipedia.org
```

A screenshot of a page to a file, without a window:

```sh
cargo run --release -p rustafari -- --shot wikipedia.org page.png 1280 800
```

Tests: `cargo test --workspace`

The reference tests need a copy of [WPT](https://github.com/web-platform-tests/wpt):

```sh
cargo run --release -p rf-engine --example reftest -- ../wpt failures.txt css/CSS2/floats css/css-flexbox
```

WPT compares the engine with itself. To see the same pages next to Chromium from Flatpak, along with the difference:

```sh
cargo run --release -p rf-engine --example obok -- target/obok tools/wyglad/*.html
```

## Structure

| Directory | Role |
|---|---|
| `crates/dom`, `crates/html` | the document tree and the parser |
| `crates/css` | style sheets, selectors, the cascade |
| `crates/text` | fonts and shaping |
| `crates/layout` | page layout |
| `crates/render` | the display list and drawing |
| `crates/net` | URLs and HTTP |
| `crates/engine` | loading and putting a page together |
| `crates/js` | the JavaScript engine |
| `crates/wasm` | the WebAssembly engine |
| `crates/script` | the DOM and other browser APIs for scripts |
| `crates/shell` | the window and the interface |

The rules for AI agents are in [AGENTS.md](AGENTS.md). If you come across Polish words in the code, that's the local accent: the project started in Polish and switched to English on its second day.

## License

MIT ([LICENSE-MIT](LICENSE-MIT)) or Apache 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), at your option. The test data in `crates/html/tests/data` comes from web-platform-tests and has [its own license](crates/html/tests/data/LICENSE.md). The [hyphenation patterns](crates/text/hyphens/LICENSES) and [word lists](crates/text/words/LICENSES) have their own licenses too. The character tables in `crates/js/src/unicode.bin` were built from Unicode data (© Unicode, Inc., [Unicode License v3](https://www.unicode.org/license.txt)). The table of rarer numbering styles in `crates/css/src/counters-more.css` comes from a W3C document and has [its license](docs/licencje/W3C.txt).

---

*Made in Poland 🇵🇱, with stubbornness and a profiler.*
