# Rustafari

Przeglądarka internetowa pisana od zera w Rust, z własnym silnikiem.

> **🔨 Public build.** Przeglądarka powstaje na oczach ludzi, od pierwszego dnia (23 grudnia 2026). Kod trafia tu na bieżąco, razem z błędami, pomiarami i nieudanymi pomysłami. Zobacz [postęp](#postęp).

## Skąd ten pomysł

W rozmowie na X padła propozycja: skoro vibecoding jest taki prosty, to zrób nową przeglądarkę na poziomie Chrome albo Firefoksa, i to od podstaw, bez Chromium i Gecko. [Odpowiedź](https://x.com/l_dudzic/status/2135708048668688810?s=20):

> Ok. Challenge accepted. W Rust oczywiście, żeby była piekielnie szybka.

To projekt dla zabawy, który ma sprawdzić, **jak daleko da się dojść vibecodingiem**: człowiek wyznacza kierunek i priorytety, a kod pisze AI ([Claude Code](https://claude.com/claude-code)).

**Zasady wyzwania:**

- bez Chromium, Gecko, WebKita i żadnego innego gotowego silnika przeglądarki
- własny silnik renderujący HTML i CSS
- własny silnik JavaScript
- poprzeczka: poziom Chrome i Firefoksa

Gotowe biblioteki są tylko w fundamencie, np. szyfrowanie i okno systemowe. Pełny podział jest w sekcji [Zakres](#zakres).

*In English: a from-scratch web browser and engine in Rust, built for fun as a Twitter challenge to see how far vibe coding can go. Docs and code comments are in Polish.*

![Polska Wikipedia wyrenderowana przez Rustafari](docs/wikipedia.png)

*Strona „Polska” z [Wikipedii](https://pl.wikipedia.org/wiki/Polska) (treść: CC BY-SA 4.0), narysowana przez Rustafari.*

> [!WARNING]
> To wczesny eksperyment. Nie ma piaskownicy ani audytu bezpieczeństwa, więc nie używaj go do banku, poczty ani niczego ważnego.

## Cele

Otwartość Firefoksa i jakość wyświetlania Chrome. Gdy cele się kłócą, wygrywa ten wyżej:

1. **Jakość wyświetlania stron.** Wzorcem jest specyfikacja i zachowanie Chrome.
2. **Lekkość**, szczególnie zużycie RAM i czas startu.
3. **Design.**

Zasady: DRY, KISS i nieszablonowe pomysły, o których decyduje pomiar. Wyniki, także nieudane, trafiają do [dziennika eksperymentów](docs/EKSPERYMENTY.md).

## Zakres

| Piszemy sami | Bierzemy gotowe |
|---|---|
| HTML, DOM, CSS, układ strony | TLS (`rustls`) |
| malowanie i interfejs | okno (`winit`, `softbuffer`) |
| HTTP/1.1, HTTP/2 i adresy URL | odczyt fontów i shaping (`swash`, `fontdb`) |
| silnik JavaScript | dekodery obrazów (`image`), gzip, kodowania znaków |

Najpierw Linux, później Windows.

## Postęp

Postęp widać w [commitach](https://github.com/realcgslav/rustafari/commits/main), a pomiary i nieudane pomysły w [dzienniku eksperymentów](docs/EKSPERYMENTY.md).

Jakość układu mierzymy testami referencyjnymi WPT: silnik rysuje test i jego wzorzec, a obrazy muszą być zgodne.

| Data | Testy układu WPT | Co doszło |
|---|---|---|
| 23.12.2026 | 5401 z 7698 (70%) | pierwszy pomiar |
| 23.12.2026 | 5921 z 7698 (77%) | liczniki CSS, `::first-letter`, `quotes`, `clip`, `revert` |
| 23.12.2026 | 6062 z 7698 (79%) | przebudowa siatki: linie ujemne, `dense`, `auto-fit`, elementy pozycjonowane |
| 23.12.2026 | 6163 z 7698 (80%) | `<col>` i anonimowe tabele |
| 23.12.2026 | 6179 z 7698 (80%) | marginesy w siatce i flexie, linie bazowe, wysokość wiersza jak w Chromium |
| 23.12.2026 | 6323 z 7698 (82%) | wspólne krawędzie tabel (`border-collapse`) od nowa |
| 23.12.2026 | 6355 z 7698 (83%) | SVG i maski CSS |
| 23.12.2026 | 6364 z 7698 (83%) | `em` w wysokości wiersza, kerning między elementami, `round()`, wysokość komórek |
| 23.12.2026 | 6365 z 7698 (83%) | formularze, karty, zaznaczanie, przewijane obszary |
| 23.12.2026 | 6365 z 7698 (83%) | fonty ze stron, ciasteczka, brotli, formularze POST |
| 23.12.2026 | 6369 z 7698 (83%) | wysokość wiersza liczona ze wszystkich użytych krojów |
| 23.12.2026 | 6446 z 7698 (84%) | jednostki `ex` i `ch` z prawdziwego fontu, kroje zapasowe, cechy OpenType |
| 23.12.2026 | 6455 z 7696 (84%) | ujemne marginesy i elementy pływające obok niełamliwego tekstu |
| 23.12.2026 | 6462 z 7696 (84%) | spacje na końcu wiersza |
| 24.12.2026 | 6465 z 7696 (84%) | kontrolki formularzy, cieniowane ramki, tryb zgodności, `<picture>` |
| 24.12.2026 | 6475 z 7696 (84%) | przesuwanie elementów w wierszu, proporcje, szerokość elementów pływających |
| 24.12.2026 | 6432 z 7696 (84%) | ten sam kod, ale oficjalna reguła porównywania obrazów: zgodność co do piksela |
| 24.12.2026 | 6516 z 7696 (85%) | siatka od nowa: podsiatki, `grid-lanes`, kolejność malowania według `order` |
| 24.12.2026 | 6686 z 7696 (87%) | pismo od prawej, przekształcenia 3D, tło, kolory, znaczniki list, dekoracje tekstu |
| 24.12.2026 | 6826 z 7696 (89%) | pismo pionowe połączone z pismem od prawej |

*Zestaw: CSS 2, flexbox, tabele i część grid. Od 24.12 obowiązuje zgodność co do piksela, wcześniej 40 pikseli mogło się różnić. Nie liczą się testy wymagające JavaScriptu (509) i puste obrazy (15–17). Wzorzec rysuje ten sam silnik, więc wynik nie jest porównaniem z Chrome.*

Tu porównujemy się wprost z publicznymi wynikami Chrome i Firefoksa z [wpt.fyi](https://wpt.fyi). To wszystkie testy obrazowe CSS, także te, których jeszcze nie obsługujemy. Celem jest wynik wyższy niż u obu. Na razie udało się to w trzech dużych działach: `css-grid`, `css-counter-styles` i `css-text-decor`. W `css-break` i `css-multicol` wygrywamy z Firefoksem, ale jeszcze nie z Chrome, a w `css-writing-modes` odwrotnie. W `css-counter-styles` całą przewagę dają rzadkie style numeracji z dokumentu W3C, których Chrome i Firefox nie mają wbudowanych.

| Dział | Testy | Rustafari | Chrome 159 | Firefox 162 |
|---|---|---|---|---|
| **Całość CSS** | 24 466 | **76,4%** | 86,9% | 81,2% |
| `CSS2` | 6308 | 93,1% | 97,9% | 97,7% |
| `css-grid` | 1856 | **83,7%** | 52,7% | 51,1% |
| `css-text` | 1585 | 66,2% | 80,4% | 75,6% |
| `css-break` | 1236 | 83,9% | 85,4% | 50,2% |
| `css-writing-modes` | 1173 | 97,2% | 96,6% | 97,8% |
| `css-flexbox` | 1030 | 76,4% | 98,9% | 92,0% |
| `css-ui` | 965 | 91,3% | 98,2% | 95,9% |
| `css-transforms` | 798 | 86,6% | 99,0% | 98,7% |
| `css-overflow` | 773 | 27,7% | 56,3% | 41,1% |
| `css-sizing` | 618 | 49,2% | 89,6% | 79,0% |
| `css-backgrounds` | 584 | 82,2% | 82,4% | 94,3% |
| `css-images` | 497 | 75,1% | 79,5% | 86,1% |
| `css-counter-styles` | 423 | **90,8%** | 64,3% | 61,9% |
| `css-color` | 321 | 88,5% | 92,5% | 91,9% |
| `css-multicol` | 474 | 96,2% | 97,9% | 81,9% |
| `css-gaps` | 583 | 8,2% | 61,6% | 8,1% |

*Stan z 24.12.2026, największe działy oraz `css-images` i `css-color`. Liczy [`tools/wptfyi.py`](tools/wptfyi.py). Chrome i Firefoksa testuje oficjalna infrastruktura WPT, nas własne narzędzie z tą samą regułą: zgodność co do piksela, chyba że test sam deklaruje tolerancję. Od podpięcia skryptów uruchamiamy też 3,5 tys. testów, które ich wymagają. Wcześniej liczyły się nam jako porażki, więc 7 z 15,7 punktu wzrostu tego dnia pochodzi głównie z nich, a reszta z kolumn i kontrolek. **Sprostowanie:** wcześniej podawaliśmy tu 45,3%, ale nasze narzędzie dopuszczało 40 różnych pikseli. Według oficjalnej reguły tamta wersja miała 44,7%.*

Trzecia miara to prawdziwe strony. [`tools/geometria.py`](tools/geometria.py) daje ten sam HTML bez skryptów nam i Chromium, a potem porównuje położenie każdego elementu z dokładnością do 1 px.

| Strona | Elementy | Na swoim miejscu | Bez własnego błędu |
|---|---|---|---|
| Hacker News | 731 | 99,3% | 99,3% |
| Wikipedia, „Polska” | 17 174 | 28,7% | 98,9% |
| MDN, `display` | 1 848 | 99,6% | 99,6% |

*Na długiej stronie jeden błąd u góry przesuwa wszystko poniżej, stąd niskie wyniki w trzeciej kolumnie. „Bez własnego błędu” znaczy: dobry rozmiar i dobre położenie względem sąsiadów. Wynik MDN wzrósł z 4,3% i 48,4% dzięki Shadow DOM, poprawce `:has()` i szerokości liczonej z `aspect-ratio`, a częściowo dlatego, że w starym pomiarze żadna z przeglądarek nie dostawała fontów tej strony. Celem jest wynik lepszy niż w Chrome, a nie tylko taki sam, ale najpierw trzeba dorównać.*

**W toku:** luki w układzie CSS (`shape-outside`, `anchor`, `css-sizing`, `css-gaps`) oraz przyspieszanie stron z dużą ilością skryptów.

## Co już jest

- **HTML:** parser według algorytmu WHATWG. Przechodzi wszystkie 3898 uruchomionych testów budowy drzewa z [web-platform-tests](https://github.com/web-platform-tests/wpt). Pominięte są pliki `scripted_*`.
- **CSS:** kaskada, warstwy, `@scope`, zmienne z `@property`, zagnieżdżanie, media queries, `@supports` i `@container`.
- **Kolory:** `oklch`, `lab`, `color()`, `color-mix()`, kolory względne i `light-dark()`, także w gradientach.
- **Efekty:** `filter`, `backdrop-filter`, `mix-blend-mode`, `clip-path`, `border-image`, tło nieruchome przy przewijaniu i przekształcenia 3D.
- **Ruch:** przejścia i animacje CSS, Web Animations i ich zdarzenia. Kółko ładowania zajmuje 1,4% jednego rdzenia (mierzone bez okna), a spokojna strona nie rysuje żadnych klatek. Program szanuje systemowe ograniczenie ruchu.
- **Tekst:** pismo od prawej do lewej i mieszane, `text-wrap: balance` i `pretty`, podkreślenia omijające litery, obrys liter, miękkie łączniki i własne znaczniki list.
- **Shadow DOM** zapisany w HTML: sloty, `:host`, `::slotted()`, `::part()` i style zamknięte w komponencie.
- **Układ:** bloki, tekst, elementy pływające, flexbox, grid (z podsiatkami i `grid-lanes`), tabele, kolumny z podziałem treści (`columns`, `break-*`), pozycjonowanie, pismo pionowe (`writing-mode`, `text-orientation`, `text-combine-upright`).
- **Malowanie na procesorze:** gradienty, cienie, zaokrąglenia, przekształcenia.
- **SVG i maski CSS:** w treści strony, w `<img>` i w tłach, z gradientami, wzorami, przycinaniem i tekstem. Rysuje je własny rasteryzator, ostro w każdej skali.
- **Fonty ze stron:** TTF, OTF, WOFF i WOFF2, też zmienne. Pobierają się tylko te, których tekst używa, i znikają razem ze stroną.
- **Typografia:** cechy OpenType i osie fontów z CSS, kapitaliki, jednostki `ch`, `ex`, `cap` i `ic` z wymiarów fontu. Brakujące znaki rysuje ten sam font systemowy co w Chromium, dobrany według języka.
- **Sieć:** własny klient HTTP/2 i HTTP/1.1 z TLS, przekierowania, gzip i brotli, pamięć podręczna w RAM. Po odejściu ze strony jej pobrania się przerywają, a jeden powolny serwer nie zatrzymuje obrazów z innych. Ciasteczka żyją do zamknięcia programu, a te od obcych witryn są blokowane. Stronom przedstawiamy się jako `Rustafari`, bez udawania Chrome. Wyjątkiem jest Google Fonts, które inaczej wysyła dużo większe pliki.
- **Formularze:** wszystkie kontrolki HTML z wymiarami i wyglądem jak w Chromium, wysyłanie metodą GET i POST.
- **Obrazy:** PNG, JPEG, GIF, WebP, BMP, ICO i SVG, z wyborem pliku przez `<picture>`, `srcset` i `sizes`. Piksele powstają dopiero blisko okna i tylko w potrzebnym rozmiarze.
- **Interakcja:** `:hover`, `:focus` i `:active`, zaznaczanie tekstu, schowek, przewijane obszary, `position: sticky`.
- **Silnik JavaScript:** współczesny język z modułami, klasami, `async` i generatorami, własne wyrażenia regularne, bez zależności i bez `unsafe`. Przechodzi 99,5% uruchomionych testów test262. Uruchamia m.in. lodash, prettier i kompilator TypeScriptu.
- **Skrypty na stronach:** DOM, zdarzenia, moduły, `fetch`, historia, obserwatory, własne elementy i Shadow DOM ze skryptu. Strona bez skryptów nie uruchamia silnika JavaScript i nie płaci za niego pamięcią. Komunikaty konsoli wypisuje zmienna środowiskowa `RUSTAFARI_KONSOLA=1`.
- **Osadzone strony:** `<iframe>`, `<object>` i `<embed>` ze skryptami, `postMessage`, `sandbox` i historią. Obca witryna nie zajrzy do środka drugiej, ale pilnuje tego nasz kod, a nie osobny proces. Strona z jedną ramką zajmuje 28 MB, a z dziesięcioma 69 MB.
- **Płótno:** `canvas` 2D i `OffscreenCanvas` na tym samym rasteryzatorze co reszta strony.
- **Okno:** karty, historia, pasek adresu z wyszukiwaniem, szukanie na stronie, powiększenie. Interfejs to strona HTML rysowana tym samym silnikiem.

## Czego jeszcze nie ma

- szybkości na stronach z dużą ilością skryptów: strona główna GitHuba zajmuje procesorowi 2,7 s, a BBC 3,9 s
- YouTube: pokazuje tylko szkielet strony
- izolacji witryn w osobnych procesach. Błąd pamięci w silniku nie zatrzyma się na granicy ramki, więc zabezpieczenie jest słabsze niż w Chrome
- w skryptach: WebGL, `window.open` z uchwytem okna, XPath, synchronicznego `XMLHttpRequest` i menu kontekstowego
- w silniku JavaScript: kompilacji do kodu maszynowego (JIT), `Temporal` i pełnego `Intl`
- `::first-line`, `zoom`, `offset-path`, `object-view-box` i kolejności `@font-face` według warstw
- animacji sterowanych przewijaniem; płynna zmiana koloru jest droga, bo buduje całą listę malowania od nowa
- filtrów, animacji i `foreignObject` w SVG
- HTTP/3
- `font-palette` i kolorowych fontów w formacie COLR 1 (starszy COLR 0 działa)
- `exportparts`
- stron, które przed wejściem sprawdzają przeglądarkę skryptem, na przykład nytimes.com
- przesyłania plików w formularzach, kalendarza w polach daty oraz przesuwania suwaków i wyboru koloru myszą
- obrazów AVIF

## Porównanie z Chromium

Cel: wygrać z Chrome i Firefoksem w publicznych testach przeglądarek. Porażki też tu wpisujemy.

| Zrzut strony 1280×800 | Rustafari | Chromium 159 |
|---|---|---|
| Pusta strona | **0,03 s** | 0,76 s |
| Hacker News | **1,14 s, 11 MB** | 2,58 s, 366 MB |
| MDN, `display` | **0,76 s, 20 MB** | 1,80 s, 399 MB |
| Wikipedia, „Polska” | **2,28 s, 81 MB** | 4,08 s, 476 MB |

*Mediany z 5 prób na przemian, [`tools/porownanie.py`](tools/porownanie.py): bez okna, nowy profil, JavaScript w Chromium wyłączony. Czas sandboxa Flatpaka odjęty, pamięć to szczyt PSS wszystkich procesów. Komputer był w tym czasie obciążony, więc czasy obu są dłuższe niż na wolnym. Pomiar jest sprzed podpięcia skryptów, więc dotyczy stron bez JavaScriptu w obu przeglądarkach. Część przewagi bierze się stąd, że nie mamy osobnych procesów, które w Chromium izolują strony od siebie.*

| Publiczny test | Stan |
|---|---|
| [WPT](https://wpt.fyi), układ i CSS | przegrywamy: 87% naszego zestawu, 76,4% całości CSS |
| [WPT](https://wpt.fyi), skrypty | podtesty: `dom` 95,5%, `html/dom` 99,0%, `css/selectors` 90,8%. Liczą się tylko podtesty, które się zgłosiły: 1066 z 1229 plików dobiegło do końca |
| [test262](https://test262.fyi), język JavaScript | 44 296 z 54 111 (81,9%), a bez pominiętych 99,5%. Pominięte to głównie `Temporal`, którego nie mamy |
| [Speedometer 3.1](https://browserbench.org/Speedometer3.1/) | działa bez zmian w kodzie, wszystkie 32 zestawy. Wynik 4,45 ± 0,36, mierzony bez okna. Z Chrome i Firefoksem jeszcze nieporównany |
| [JetStream 3](https://browserbench.org/JetStream/), [MotionMark](https://browserbench.org/MotionMark/) | jeszcze nieuruchamiane |
| Mikrotesty JavaScript, sam interpreter | przegrywamy: 834 ms, a V8 bez JIT 462 ms. Z JIT różnica będzie większa |

## Pierwsze pomiary

Jeden komputer, okno 1280×800:

| Co | Wynik |
|---|---|
| Kolejna klatka (Hacker News, MDN, Wikipedia, onet) | 0,5–3 ms |
| Artykuł „Polska” z Wikipedii, z siecią i obrazkami | ok. 2 s |
| Pamięć (PSS) z tym artykułem, bez okna | 69 MB, a było 125 MB |
| Strona główna Guardiana, bez okna | 35 MB, a było 72 MB |
| Strona z 40 zdjęciami po 12 Mpx | 81 MB, a było 1985 MB |
| Skok na koniec tej strony ze zdjęciami | ok. 120 ms, a było ok. 40 ms |
| Ta sama karta po 30 s w tle | 39 MB razem z przeglądarką |
| Zmiana wyglądu odnośnika pod myszą na tej stronie | 15–17 ms |

Prawdziwe okno zajmuje więcej, ale od tych zmian nie było mierzone. Wynik karty w tle jest starszy.

## Uruchomienie

Potrzebny jest Linux i aktualny stabilny Rust.

```sh
cargo run --release -p rustafari -- wikipedia.org
```

Zrzut strony do pliku, bez okna:

```sh
cargo run --release -p rustafari -- --shot wikipedia.org strona.png 1280 800
```

Testy: `cargo test --workspace`

Testy referencyjne wymagają kopii [WPT](https://github.com/web-platform-tests/wpt):

```sh
cargo run --release -p rf-engine --example reftest -- ../wpt bledy.txt css/CSS2/floats css/css-flexbox
```

WPT porównuje silnik z nim samym. Żeby zobaczyć te same strony obok Chromium z Flatpaka, razem z różnicą:

```sh
cargo run --release -p rf-engine --example obok -- target/obok tools/wyglad/*.html
```

## Budowa

| Katalog | Rola |
|---|---|
| `crates/dom`, `crates/html` | drzewo dokumentu i parser |
| `crates/css` | arkusze, selektory, kaskada |
| `crates/text` | fonty i shaping |
| `crates/layout` | układ strony |
| `crates/render` | lista malowania i rysowanie |
| `crates/net` | adresy URL i HTTP |
| `crates/engine` | ładowanie i składanie strony |
| `crates/js` | silnik JavaScript |
| `crates/script` | DOM i inne API przeglądarki dla skryptów |
| `crates/shell` | okno i interfejs |

Zasady dla agentów AI są w [AGENTS.md](AGENTS.md).

## Licencja

MIT ([LICENSE-MIT](LICENSE-MIT)) albo Apache 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), do wyboru. Dane testowe w `crates/html/tests/data` pochodzą z web-platform-tests i mają [własną licencję](crates/html/tests/data/LICENSE.md). Tablice znaków w `crates/js/src/unicode.bin` powstały z danych Unicode (© Unicode, Inc., [Unicode License v3](https://www.unicode.org/license.txt)). Tabela rzadszych stylów numeracji w `crates/css/src/counters-more.css` pochodzi z dokumentu W3C i ma [jego licencję](docs/licencje/W3C.txt).
