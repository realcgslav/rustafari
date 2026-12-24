# Dziennik eksperymentów

Format: hipoteza, pomiar, decyzja. Wyniki negatywne też zapisujemy.

## 1. Koszt samego GPU (2026-12-23)

Hipoteza: `wgpu` może być za ciężkie na priorytet „lekkość”.
Pomiar: zintegrowany układ graficzny, release, 3 próby, urządzenie i tekstura 1280x800, bez okna.

| Wariant | Czas | PSS |
|---|---|---|
| bufor CPU | 2–3 ms | 5 MB |
| Vulkan | 52–57 ms | 22 MB |
| GL | 58–110 ms | 29–31 MB |

Decyzja: `wgpu` tylko z Vulkanem na Linuksie. Inicjalizacja w tle, równolegle z pobieraniem strony.

## 2. DOM w zwartych tablicach

Hipoteza: węzły po 32 bajty i jeden bufor tekstu na dokument zużyją wyraźnie mniej RAM niż osobne alokacje.
Pomiar: release, najlepszy z 5 przebiegów. Punkt odniesienia to drzewo z osobną alokacją na węzeł, tekst
i listę atrybutów, liczone z narzutem alokatora glibc. Nasz wynik zawiera też słownik nazw.

| Strona | Węzły | Nasz DOM | Naiwny | Alokacje | Parsowanie |
|---|---|---|---|---|---|
| Hacker News | 1 190 | 67 KB | 189 KB | 53 / 3 303 | 0,5 ms |
| MDN | 9 907 | 619 KB | 1 434 KB | 179 / 20 010 | 3 ms |
| onet.pl | 1 605 | 418 KB | 589 KB | 124 / 5 358 | 1 ms |
| Wikipedia (Poland) | 32 964 | 3,2 MB | 7,2 MB | 138 / 112 124 | 15–21 ms |
| Specyfikacja HTML | 743 893 | 36 MB | 99 MB | 172 / 1 543 465 | 215 ms |

Decyzja: zostaje. Zużycie to 35–71% wariantu naiwnego.
Do sprawdzenia: wspólne przechowywanie powtarzających się wartości atrybutów, zwalnianie tekstu skryptów po wykonaniu.

## 3. Tokenizer bez maszyny stanów (2026-12-23)

Hipoteza: skoro całe wejście jest w pamięci, zwykłe funkcje skanujące zastąpią 80 stanów ze specyfikacji.
Pomiar: 3898 z 3898 uruchomień testów budowy drzewa z WPT (bez 4 plików `scripted_*`), 60–330 MB/s na prawdziwych stronach.
Decyzja: zostaje. Cena: parsowanie w trakcie pobierania będzie wymagało wstrzymania się na niepełnym znaczniku.
Uwaga z pomiaru: szukanie `--!>` do końca pliku przy każdym komentarzu spowalniało MDN 16 razy.

## 4. Leniwe ciała reguł CSS (2026-12-23)

Hipoteza: strony używają małej części swojego CSS, więc ciało reguły wystarczy parsować przy pierwszym trafieniu.
Pomiar (okno 1280x800, pełne style wszystkich elementów z `::before` i `::after`):

| Strona | CSS | Reguły | Użyte | Elementy | Różne style | Parsowanie | Style |
|---|---|---|---|---|---|---|---|
| Hacker News | 7 KB | 98 | 15% | 770 | 63 | 0,2 ms | 0,8 ms |
| MDN | 131 KB | 806 | 31% | 2 104 | 547 | 1,5 ms | 5,6 ms |
| onet.pl | 885 KB | 8 456 | 8% | 1 326 | 338 | 9 ms | 8 ms |
| Wikipedia | 238 KB | 1 263 | 35% | 16 512 | 1 412 | 3 ms | 41 ms |

Decyzja: zostaje. Tekst deklaracji zamieniamy wprost na wartość końcową, bez typów pośrednich.
Elementy o tym samym rodzicu i tych samych regułach dostają wspólny obiekt stylu.

## 5. Co naprawdę kosztuje w kaskadzie (2026-12-23)

Pomiar: na Wikipedii liczenie wartości to 5 ms, a dopasowanie selektorów 197 ms.
Decyzja: osobne indeksy pseudoelementów, indeksowanie `[atrybut]` i `:is()`, filtr Blooma przodków.
Efekt: Wikipedia 286 → 41 ms, onet 36 → 8 ms, MDN 16 → 6 ms, przy tej samej liczbie różnych stylów.
Do sprawdzenia: `Style` ma 1128 bajtów. Podział na części współdzielone osobno zmniejszyłby 2,4 MB na Wikipedii.

## 6. Fonty systemowe przy starcie

- **Hipoteza:** skanowanie fontów spowolni start i będzie potrzebny cache na dysku.
- **Pomiar (3 próby, 124 fonty):** skan 2,3–3,8 ms i +0,6 MB; pierwszy krój 0,04–0,08 ms; zapasowy krój 0,17–0,25 ms.
- **Decyzja:** hipoteza obalona, cache niepotrzebny.

## 7. Malowanie na procesorze zamiast na GPU

- **Hipoteza:** przy równoległych pasach po 64 wiersze procesor wystarczy, a odpada koszt GPU z punktu 1 (ok. 55 ms startu, ok. 17 MB).
- **Pomiar (1280×800, skala 1, do 6 wątków, 5 klatek na stronę):** pierwsza klatka 2,6–6,1 ms, kolejne 0,5–2,8 ms (HN, MDN, Wikipedia, onet).
- **Niezmierzone:** ekran 4K, zużycie baterii przy długim przewijaniu, animacje i wideo na całym ekranie.
- **Decyzja:** na razie bez `wgpu`; obraz oddaje systemowi `softbuffer`. Lista malowania nie zależy od sposobu rysowania, więc GPU można dodać, gdy pomiar pokaże potrzebę.

## 8. Interfejs przeglądarki jako strona HTML

- **Hipoteza:** pasek może rysować ten sam silnik, bez biblioteki UI.
- **Wynik:** działa. Osobnego pomiaru kosztu jeszcze nie ma.
- **Decyzja:** zostaje; interfejs to `crates/shell/src/ui.rs`.

## 9. Obrazy a przeliczanie układu

- **Problem:** każdy pobrany obraz wymuszał pełny układ strony.
- **Pomiar (pl.wikipedia.org/wiki/Polska z siecią, po jednej próbie):** 9,2 s przed zmianą, 3,0 s po niej.
- **Decyzja:** układ liczymy ponownie tylko wtedy, gdy obraz ma inne proporcje niż założone. W pozostałych przypadkach odświeża się lista malowania.

## 10. Testy referencyjne WPT jako miara jakości

- **Pomysł:** silnik rysuje test i jego wzorzec, a narzędzie porównuje obrazy. Nie potrzeba do tego Chrome ani JavaScriptu.
- **Koszt:** 7698 testów w 13 s na 5 wątkach. Pierwsza wersja nie skończyła się w 100 s, bo serwer wysyłał nagłówki i treść osobno, a TCP czekał ok. 40 ms na potwierdzenie.
- **Wynik:** 5401 → 5921 → 6062 zgodnych w trzech krokach.
- **Ograniczenie:** błąd obecny jednocześnie w teście i we wzorcu pozostaje niewidoczny. Kilka testów przechodziło przypadkiem, np. `safe center`, którego nie obsługujemy.

## 11. Z czego składa się pamięć strony

- **Pomiar (pl.wikipedia.org/wiki/Polska, bez obrazów, z głównym arkuszem stylów):** DOM 3,3 MB, arkusze 0,8 MB, układ 29,7 MB (szczyt 45,9 MB), lista malowania 4,0 MB.
- **Układ:** 41 047 pudełek po 200 B to 13,1 MB, glify 6,6 MB, 3389 stylów po 1144 B to 3,9 MB, części wierszy 2,4 MB.
- **Obrazy:** 395 sztuk, ok. 25 MB w rozmiarze wyświetlania. Teraz dekodujemy je w większym.
- **Wniosek:** najwięcej dadzą obrazy dekodowane w rozmiarze wyświetlania i mniejsze pudełka. DOM i arkusze można zostawić.

## 12. Wspólny katalog budowania psuje pomiary

- **Problem:** worktree agentów i główne repozytorium miały wspólny `build-dir` cargo, więc nadpisywały sobie skompilowane crate'y `rf-*`. Testy głównej gałęzi raz próbowały użyć `rf-css` z innej gałęzi.
- **Sprawdzenie:** wynik 6062 powtórzony na osobnym katalogu, z identyczną listą błędów.
- **Decyzja:** każdy worktree buduje z własnym `CARGO_BUILD_BUILD_DIR`.

## 13. Porównanie geometrii z Chromium

- **Pomysł:** zamiast oglądać zrzuty, zmierzyć `getBoundingClientRect` każdego elementu w Chromium i wypisać tylko te, które mają własny błąd, a nie przesunięcie odziedziczone po sąsiedzie.
- **Efekt:** Hacker News z 14,1% do 94,7% elementów na miejscu po jednej zmianie (zaokrąglanie `line_gap` fontu). Na zrzucie różnica 0,46 px na wiersz była ledwo widoczna.
- **Znalezione przy okazji:** niezawijane listy w stopce Wikipedii (3220 zamiast 483 px) i marginesy ginące w elementach siatki.
- **Uwaga:** siedem testów WPT przestało przechodzić, bo ich wzorce zakładają równą wysokość wiersza i tła elementu śródliniowego. Pomiar w Chromium daje 18 i 17 px, tak jak u nas.

## 14. Wspólne krawędzie tabel jako osobne linie

- **Było:** ujemny odstęp między komórkami, żeby ich ramki się pokryły. Nie rozstrzygał, która krawędź wygrywa, i gubił ramki wierszy, grup i kolumn.
- **Jest:** przed układem każdy odcinek siatki dostaje jednego zwycięzcę, komórki po połowie jego grubości, a linie maluje raz cała tabela. Sąsiednie jednakowe odcinki łączą się w jeden.
- **Efekt:** 6179 → 6323 testów WPT bez regresji, Wikipedia „Polska” z 84,1% do 91,8% elementów bez własnego błędu.
- **Uwaga:** dwa nasze testy jednostkowe miały błędne oczekiwania. Pomiar w Chromium dał te same liczby co nowy kod.

## 15. SVG jako scena wektorowa zamiast bitmapy

- **Hipoteza:** `<svg>`, `<img>`, tła i maski może obsłużyć jedna scena wektorowa rysowana co klatkę. Będzie ostra w każdej skali i nie potrzebuje bitmap.
- **Jak:** plik czyta parser HTML, style liczy zwykła kaskada, a ścieżki maluje własny rasteryzator z dokładnym pokryciem pikseli. Pola SVG i masek leżą w osobnej, współdzielonej części stylu, więc `Style` rośnie o jeden wskaźnik.
- **Pomiar, strony z siecią (1280×800, skala 1, po 3 próby, przed → po):**

| Strona | Klatka na górze strony | Suma układów w ładowaniu | PSS |
|---|---|---|---|
| Wikipedia (SVG) | 2,1–2,9 → 2,0–2,9 ms | 401–564 → 473–670 ms | 29–30 → 30 MB |
| MDN (SVG) | 0,7–0,9 → 0,7–1,1 ms | 11–14 → 15–21 ms | 13–14 → 14–15 MB |
| rust-lang.org | 0,4–0,6 → 0,5–0,8 ms | 10 → 49–59 ms | 13 → 13 MB |
| Hacker News | 1,1–2,0 → 1,2–2,0 ms | 10–12 → 13–14 ms | 12 → 12 MB |

- **Koszt:** program urósł z 12,2 do 12,6 MB. Ładowanie rust-lang.org liczy układ więcej razy, prawdopodobnie dlatego, że logotypy SVG bez podanych wymiarów zmieniają go po pobraniu.
- **Wygląd:** 18 plików z Wikimedia Commons porównanych wzrokowo z `rsvg-convert`. Różnią się Tux i logo Inkscape, bo nie ma filtrów (rozmycia).
- **Decyzja:** zostaje.

## 16. Pamięć złożonych rysunków SVG

- **Problem:** duży rysunek liczony od nowa zajmował 8–15 ms w każdej klatce.
- **Zmiana:** scena od 1500 punktów trafia do bitmapy w rozmiarze ekranowym i znika po pierwszej klatce, w której jej nie widać. Wszystkie bitmapy razem mają limit czterech ekranów.
- **Pomiar (rysunek jako cała strona, skala 1, mediana klatki):** tygrys Ghostscript 8,5 → 0,4 ms, układ okresowy 9,9 → 0,35 ms, logo Wikipedii 2,4 → 0,2 ms. PSS: 13 → 18, 13 → 15 i 9 → 9 MB.
- **Bez poprawy:** szkielet (862 KB) większy od limitu nadal kosztuje ok. 10 ms na klatkę, a w skali 2 ok. 15 ms.
- **Skala 2:** pierwsza klatka tygrysa trwa 28 ms, a PSS sięga 51 MB. To najsłabszy wynik pod względem pamięci.
- **Decyzja:** zostaje, zwykłe ikony nadal są rysowane wprost.

## 17. Reakcja na mysz bez układania strony od nowa

- **Hipoteza:** `:hover` da się obsłużyć bez pełnego układu, który na artykule „Polska” (41 tys. pudełek) trwa ok. 250–500 ms.
- **Sposób:** przed zmianą i po niej sprawdzamy tylko reguły zależne od stanu, na ścieżce od elementu do korzenia. Różnica daje dokładną listę dotkniętych elementów. Te liczymy od nowa w miejscu, a gdy zmienia się rozmiar, układamy najbliższe pudełko, które nie rozepchnie sąsiadów. Pełny układ jest ostatecznością.
- **Pomiar (bez okna, 1280×800, mediana z całym malowaniem):** ruch bez zmiany stylu 0,24 ms, najazd na odnośnik 15–17 ms, znak wpisany w pole 16 ms, kółko 3,6 ms. Komputer był obciążony, w gorszych próbach najazd trwał 33 ms.
- **Gdzie idzie czas:** układ i style to 1–2 ms, a większość reszty to budowa całej listy malowania od nowa.
- **Kontrola:** test porównuje wynik z układem od zera: położenia, kolory, znaki list i krawędzie tabel. Złapał dwa błędy po scaleniu z tabelami i licznikami.
- **Decyzja:** zostaje. Łatanie listy malowania w miejscu odrzucone, bo komplikowało kolejność i przycinanie.

## 18. Obraz przelicza tylko swoje otoczenie

- **Było:** każdy pobrany obraz o innych proporcjach, niż założyliśmy, uruchamiał pełny układ. Wikipedia robiła ich co najmniej 5.
- **Jest:** ten sam mechanizm co dla `:hover` układa tylko fragment z obrazem, ok. 2 ms zamiast ok. 400 ms.
- **Decyzja:** zostaje, na „Polsce” pełny układ przy ładowaniu jest teraz jeden.

## 19. Pamięć karty w tle

- **Hipoteza:** po 30 s w tle karta może oddać układ, listę malowania i piksele. Zostają dokument, stan pól i pliki obrazów w oryginalnej kompresji.
- **Pomiar (PSS bez okna):** pusta przeglądarka 14 MB, aktywna „Polska” 115 MB, ta sama karta uśpiona 54–57 MB, choć po zamknięciu strony zostawało 42 MB.
- **Przyczyna:** glibc daje każdemu wątkowi osobny obszar pamięci, a dziury w nich nie wracają do systemu.
- **Zmiana:** `mallopt(M_ARENA_MAX, 2)` na starcie. Uśpiona karta zajmuje 39 MB, dwie 48 MB, trzy 52 MB. Aktywna spada ze 114 do 108 MB. Czas układu i malowania bez zmian w granicach szumu.
- **Koszt:** powrót do uśpionej karty trwa 160–300 ms, bo trzeba ułożyć stronę.
- **Decyzja:** zostaje.

## 20. Suwak a kolejność malowania

- **Było:** przewijane pudełko malowało się jako osobna warstwa, żeby suwak leżał na wierzchu. Zakrywało przez to elementy, które według specyfikacji leżą nad nim. Wykryły to testy WPT.
- **Jest:** pudełko maluje się w zwykłej kolejności, a suwak zaraz po treści albo na końcu kontekstu, gdy w środku są elementy pozycjonowane. Ukryte pudełka nie mają suwaków.
- **Pomiar:** na tym samym zestawie WPT 6364 → 6365. Trzy testy naprawione, dwa nowe błędy: `overflow-scroll-paint-order` (suwak rysowany na treści) i `flex-child-percent-basis-resize-1` (wysokość w procentach wewnątrz elementu flex; wcześniej test przechodził, bo nie było suwaków).

## 21. Fonty stron zamawiane przez samo układanie tekstu

- **Hipoteza:** nie trzeba osobno szukać, których fontów strona używa. Układanie tekstu wie to najlepiej: zamawia font, gdy pierwszy znak z jego `unicode-range` naprawdę go potrzebuje.
- **Jak:** WOFF i WOFF2 rozpakowuje własny kod. W pamięci zostają tylko tabele potrzebne do rysowania, bez hintingu, nazw i bitmap. Fonty należą do strony, więc inne karty i pasek ich nie widzą.
- **Sprawdzenie:** 21 fontów z systemu po przejściu przez WOFF2 daje identyczne kontury i odstępy. Rozpakowanie trwa 0,3–16 ms, a w pamięci zostaje 8,4 z 11,9 MB. Na rust-lang.org i react.dev wiersze łamią się tak jak w Chromium.
- **Uboczny koszt i naprawa:** strona układa się od nowa, gdy przychodzi font albo obraz (rust-lang.org 4 razy, Wikipedia bez własnych fontów 6). Pytania o wymiary kroju, 124–224 tys. na układ, zajmowały 78–133 ms, a po zapamiętaniu 10–23 ms. Ponowne składanie tekstu Wikipedii spadło z ok. 110 do 7 ms dzięki pamięci słów, która znika po załadowaniu strony. `local()` przeszukiwało całą bazę fontów przy każdym znaku: rust-lang.org 0,33 → 0,06 s CPU.
- **Pomiar, `main` → z fontami i siecią (mediana z 5, szczyt RSS, czas z siecią):**

| Strona | RSS | CPU | Czas |
|---|---|---|---|
| rust-lang.org | 23 → 24 MB | 0,05 → 0,07 s | 0,43 → 0,46 s |
| react.dev | 56 → 58 MB | 0,35 → 0,46 s | 0,64 → 0,65 s |
| MDN | 23 → 25 MB | 0,05 → 0,08 s | 0,59 → 0,52 s |
| tailwindcss.com | 95 → 99 MB | 0,42 → 0,65 s | 0,87 → 0,83 s |
| nextjs.org | 168 → 181 MB | 0,50 → 0,55 s | 0,67 → 0,67 s |
| Wikipedia „Polska” | 108 → 117 MB | 2,06 → 2,05 s | 2,72 → 2,61 s |

- **WPT (CSS 2, flexbox, tabele, grid):** 6570 zdanych testów, tyle samo co przed zmianą. Trzy testy `line-height` z mieszanymi fontami zaczęły przechodzić, a trzy inne przestały. Dwa z nich nie mają żadnego tekstu, więc nie zamawiają fontu, choć jego wymiary wpływają na wiersz.
- **Odstępy:** pomijanie fontu dla samych spacji nie oszczędzało ani jednego pobrania na 9 stronach, a psuło szerokość twardej spacji. Usunięte.
- **Koszt:** 1–13 MB RAM i do 0,23 s CPU więcej na stronach z wieloma fontami, bo po każdej porcji fontów strona układa się od nowa. Łączny czas ładowania się nie zmienia.
- **Decyzja:** zostaje, bo tekst wygląda wreszcie tak, jak chciał autor strony. Wzrost na Wikipedii, która nie ma własnych fontów, to najpewniej pamięć podręczna HTTP.

## 22. Font ze strony jako wrogie dane

- **Problem:** próby z losowo uszkodzonymi fontami zawieszały bibliotekę `swash` na spreparowanych tabelach GSUB i GPOS.
- **Zmiana:** przed użyciem liczymy górny koszt tych tabel i odrzucamy te powyżej 4 194 304 kroków. Najdroższy z 70 zainstalowanych fontów ma 10 426.
- **Sprawdzenie:** 3084 uszkodzone fonty, które przeszły wczytanie: zero awarii, najwolniejszy 20,5 ms.
- **Zostaje:** podprogramy CFF zagnieżdżone tak, by rysowały się bardzo długo, nie mają jeszcze limitu.

## 23. Lista domen publicznych jako tekst w programie

- **Problem:** bez listy publicznych końcówek (PSL) strona `a.github.io` mogłaby ustawić ciasteczko dla wszystkich stron w `github.io`. Prosta reguła tego nie wykryje.
- **Rozwiązanie:** 9193 reguły w posortowanym pliku tekstowym (144 KB), przeszukiwane binarnie wprost w pliku programu. Bez zależności, pracy przy starcie i alokacji.
- **Decyzja:** zostaje. Listę trzeba co jakiś czas odświeżyć skryptem `crates/net/data/build.py`.

## 24. Pamięć podręczna HTTP trzyma dane skompresowane

- **Pomysł:** odpowiedzi leżą w RAM tak, jak przyszły z sieci (razem do 16 MB), a rozpakowują się przy użyciu. Klucz zawiera witrynę, na której jest użytkownik, więc strony nie podejrzą się nawzajem.
- **Pomiar, pierwsze → drugie wejście:** rust-lang.org 469 → 18 ms, tailwindcss.com 830 → 359 ms, Guardian ok. 2 → 0,4 s, Wikipedia „Polska” ok. 3 → 1 s.
- **Brotli:** potrzebny do WOFF2, więc obsługa `br` w HTTP nie wymaga drugiej biblioteki. Dokument tailwindcss.com: 186 KB w gzip, 123 KB w brotli. nextjs.org: 45 i 35 KB.
- **Koszt:** cały program (fonty, sieć, brotli i lista domen) urósł o 0,7 MB, z 14,2 do 14,9 MB.
- **Decyzja:** zostaje.

## 25. Porzucona strona oddaje pamięć systemowi

- **Problem:** po zamknięciu Guardiana proces nadal zajmował ok. 95 MB PSS. To nie wyciek: 12 wejść z rzędu nie podnosi wyniku. Biblioteka glibc zatrzymuje zwolnioną pamięć na zapas.
- **Zmiana:** `malloc_trim` działa nie tylko po zamknięciu karty, ale też po przejściu na następną stronę w tej samej karcie. Trwa do 7 ms.
- **Pomiar (PSS, Wikipedia → Guardian → Hacker News w jednej karcie):** na końcu 122 MB przed zmianą, 64 MB po niej.
- **Wspólna treść:** plik obrazu trzymany przez kartę i ten w pamięci podręcznej to teraz ten sam kawałek RAM.
- **Decyzja:** zostaje.

## 26. Czy HTTP/2 by pomogło

- **Hipoteza:** osiem równoległych połączeń HTTP/1.1 wystarcza, a HTTP/2 nie jest warte swojego kodu.
- **Pomiar:** prawdziwe listy plików ze stron pobrane przez `curl`, za każdym razem od zera, mediana z 5:

| Strona | Pliki | HTTP/1.1, 8 naraz | HTTP/1.1, 24 naraz | HTTP/2 |
|---|---|---|---|---|
| rust-lang.org | 17 | 539 ms | 954 ms | 189 ms |
| react.dev | 47 | 393 ms | 1221 ms | 246 ms |
| tailwindcss.com | 44 | 424 ms | 1578 ms | 305 ms |
| nextjs.org | 13 | 326 ms | 1275 ms | 267 ms |
| Wikipedia „Polska” | 258 | 2195 ms | 942 ms | 581 ms |
| Guardian | 140 | 1502 ms | 2421 ms | 306 ms |
| web.dev | 17 | 726 ms | 571 ms | 646 ms |
| wp.pl | 167 | 1212 ms | 2251 ms | 235 ms |

- **Wynik:** hipoteza obalona. HTTP/2 jest szybsze na każdej z ośmiu stron, a przy ponad stu plikach 4–5 razy. Otwiera po jednym połączeniu na serwer zamiast 6–8. Więcej połączeń HTTP/1.1 zwykle szkodzi.
- **Zastrzeżenie:** `curl` pobiera wszystko naraz, a strona odkrywa pliki stopniowo, więc prawdziwy zysk będzie mniejszy. Czasy samego HTTP/1.1 wahały się między próbami nawet dwukrotnie.
- **Decyzja:** warto napisać HTTP/2 jako osobne zadanie.

## 27. Pod jaką nazwą przedstawiać się stronom

- **Obserwacja:** Google Fonts nie rozpoznaje naszego User-Agenta. Na web.dev przychodził przez to font bez `ą`, `ć`, `ę`, `ł`, `ń`, `ś`, `ź`, `ż` i te litery rysował inny krój.
- **Dokładniej:** polskich liter brakuje tylko pod starszymi adresami (`css?family=`), nowe (`css2`) dają komplet. Pod oboma pliki są jednak dużo większe niż dla Chrome: Roboto 124 zamiast 37 KB, Inter 325 zamiast 59 KB, Google Sans 2 MB zamiast 36 KB.
- **Próba:** znacznik `Chrome/143.0.0.0 Safari/537.36` i własna nazwa dla wszystkich stron, jak w Edge i Operze.
- **Wynik:** fonty poprawne, ale DuckDuckGo zaczął pokazywać test na robota. Podajemy się za Chrome, a łączymy się inaczej niż on. Ze starym nagłówkiem, w tej samej minucie, wyniki przychodziły normalnie.
- **Decyzja:** wszędzie własna nazwa, a znacznik Chrome tylko dla `fonts.googleapis.com`.

## 28. Kiedy potrzebny jest font strony i co wyznacza wysokość wiersza

- **Pomysł:** font pobierać dopiero wtedy, gdy potrzebują go litery.
- **Wynik:** za rzadko. Wiersz z samym obrazkiem też bierze wysokość z fontu, więc miał złą i nigdy się nie poprawiał. Chromium pobiera krój, gdy powstaje wiersz, ale tylko jeśli krój obejmuje spację. Pusty blok niczego nie pobiera.
- **Przy okazji:** przy `line-height: normal` wysokość wyznaczają wszystkie użyte kroje, także zapasowe (emoji, chiński, hindi). Po obu zmianach WPT wzrosło z 6365 do 6369 bez regresji.
- **Koszt uboczny:** na liście języków w Wikipedii 63 elementy są o 1 px wyższe niż w Chromium, bo wybieramy inny krój zapasowy.
- **Decyzja:** zostaje. Wybór kroju zapasowego to osobne zadanie.

## 29. Jeden zły warunek przesuwał Wikipedię o 1300 px

- **Obserwacja:** tabela z `width: 50%` stawała obok elementu pływającego, choć treść rozpychała ją ponad wolne miejsce.
- **Poprawka:** miejsce sprawdzamy dla szerokości, którą pudełko naprawdę będzie miało: z treścią tabeli, `min-width` i rozmiarem obrazka. 11 przypadków zgadza się z Chromium co do piksela.
- **Wniosek o mierze:** „na miejscu” prawie się nie zmieniło (28,5%), choć koniec artykułu zbliżył się z ok. 1300 do kilkunastu pikseli. Ta miara nie odróżnia małego przesunięcia od dużego.

## 30. Własny HTTP/2

- **Hipoteza:** jedno połączenie HTTP/2 na serwer przyspieszy prawdziwe strony, choć mniej niż w próbie z `curl` (sekcja 26), bo strona odkrywa pliki stopniowo.
- **Jak:** własne ramki, HPACK i kontrola przepływu, bez nowych zależności. Każde żądanie nadal czeka w swoim wątku, a jeden dodatkowy wątek na połączenie czyta z sieci. Kody Huffmana nie są przepisane z RFC: wynikają z samych długości, bo kod jest kanoniczny.
- **Pomiar, `main` → HTTP/2, naprzemiennie, mediana z 7 (Wikipedia z 13), zrzut 1280×800 z siecią:**

| Strona | Czas | Szczyt RSS |
|---|---|---|
| rust-lang.org | 0,59 → 0,42 s | 22 → 23 MB |
| react.dev | 0,64 → 0,44 s | 55 → 57 MB |
| nextjs.org | 0,71 → 0,51 s | 184 → 179 MB |
| MDN, `display` | 0,75 → 0,42 s | 29 → 30 MB |
| Wikipedia „Polska” | 3,93 → 2,35 s | 116 → 120 MB |

- **Zastrzeżenie:** na tym samym komputerze budowały się inne programy. Wikipedia była mierzona przy dużym obciążeniu, reszta przy mniejszym. W powtórce czterech pozostałych stron przy dużym obciążeniu zysk zmalał do 0,16–0,20 s, a na nextjs.org zniknął (1,39 i 1,43 s), bo o czasie decydował procesor.
- **Zastoje:** w jednej serii Wikipedia trzykrotnie ładowała się 7–12 s: raz ze starym klientem i dwa razy z nowym. W następnych 80 przebiegach nowego klienta zastój się nie powtórzył. Przyczyna nie jest znana.
- **Obraz:** 15 z 16 innych stron wygląda identycznie co do bajtu, a szesnasta (wp.pl) losuje treść. Na Wikipedii stary klient w części przebiegów gubił napis w logo, nowy w tej samej serii nie.
- **Ile obrazów naraz (Wikipedia, mediana z 5):** 8: 3,43 s, 24: 2,42 s, 56: 1,82 s, 120: 1,89 s. Zostało 56. Wariant 120 zajmował 4 MB więcej. Naraz dekoduje się nadal najwyżej 8 obrazów, a wątki kończą się po 10 s bez pracy.
- **Pierwszeństwo:** osiem wątków jest zawsze wolnych dla stylów i fontów, a serwer dostaje nagłówek `priority` (RFC 9218). Nie mierzyliśmy, które serwery go słuchają.
- **Koszt:** program większy o 0,13 MB, szczyt RAM zwykle o 1–4 MB. Pusta strona z dysku: 8–9 ms jak wcześniej, 16 → 17 MB. Do serwera bez HTTP/2 otwieramy teraz najwyżej 6 połączeń zamiast 8, tak jak inne przeglądarki.
- **Decyzja:** zostaje.

## 31. Kroje zapasowe z fontconfig, ale dopiero gdy są potrzebne

- **Problem:** gdy font strony nie miał znaku, braliśmy pierwszy krój z bazy, który go ma. Wybór był przypadkowy: 63 pozycje na liście języków Wikipedii miały inną wysokość niż w Chromium.
- **Hipoteza:** da się odtworzyć wybór Chromium bez fontconfig. Obalona: kolejność zależy od reguł z `/etc/fonts` i od listy języków, które każdy font obsługuje. To setki tabel do przepisania.
- **Rozwiązanie:** ta sama biblioteka i to samo pytanie, które zadaje Chromium (język i „skalowalny”), ale ładowana przez `dlopen` przy pierwszym brakującym znaku. Nie jest zależnością: bez niej, np. na Windows, zostaje poprzednia droga. Język podaje atrybut `lang`.
- **Pułapka pomiaru:** Chromium z Flatpaka widzi fonty DejaVu ze swojego środowiska, których w systemie nie ma. Wzorcem jest więc Chromium z ustawieniami fontconfig i fontami systemu (zmienna `FONTCONFIG_FILE`).
- **Zgodność:** nazwy 308 języków z Wikipedii dostają te same kroje zapasowe co w Chromium. Trzydzieści zestawów symboli i emoji zgadza się w całości dla angielskiego, hebrajskiego, japońskiego i serbskiego, a dla urdu w 27 przypadkach. Na Wikipedii „Polska” z 63 różnic na liście języków zostało 5.
- **Pogrubienie i kursywa:** szukamy prawdziwej odmiany w rodzinie znalezionego kroju. Chromium 159 dorabia je sztucznie, a w jego najnowszym kodzie jest już taka sama reguła jak nasza.
- **Przy okazji:** `✓`, `★` i `☎` nie są już kolorowymi emoji, klawisz `1️⃣` jest jednym znakiem, a odstępy, których font nie ma (np. U+3000), powstają ze zwykłej spacji zamiast pustej ramki.
- **Koszt:**

| Strona | Przed | Po |
|---|---|---|
| zwykła, bez krojów zapasowych | 10,0 ms, 25,7 MB | 10,0 ms, 25,7 MB |
| z jednym symbolem `✓` | 9,2 ms, 25,7 MB | 15,1 ms, 25,7 MB |
| 4000 chińskich znaków bez fontu w systemie | 465 ms, 25,9 MB | 45 ms, 26,3 MB |
| Wikipedia „Polska”, 71 języków | 115,8 MB PSS | 122,3 MB PSS i ok. 25 ms CPU więcej |

- **Zostaje:** Chromium dla hindi, marathi, nepalskiego, sanskrytu, kaszmirskiego i urdu zmienia też krój podstawowy. My nie.
- **Decyzja:** zostaje. Płaci tylko strona, która krojów zapasowych potrzebuje.

## 32. Cechy i osie fontów z CSS

- **Problem:** `font-feature-settings`, `font-variant-*`, `font-kerning`, `font-variation-settings` i `font-stretch` były pomijane. Na tailwindcss.com litera „a” miała przez to inny kształt niż w Chromium.
- **Rozwiązanie:** styl zbiera wszystkie ustawienia w jedną gotową listę cech, a kształtowanie tekstu dostaje ją bez dalszej interpretacji. Rzadkie ustawienia siedzą w obiekcie wspólnym dla wszystkich elementów, więc strona, która ich nie używa, nie płaci. `@font-face` ma te same deskryptory, a element może je nadpisać.
- **Kapitaliki:** gdy font ich nie ma, małe litery rysujemy jako wielkie w skali 0,7, tak jak Chromium.
- **Zgodność z Chromium:** 107 akapitów z różnymi ustawieniami, trzy fonty. Krój i wysokość zgadzają się we wszystkich, szerokość w 102. Trzy różnice są zamierzone: Chromium nie zmienia osi fontów zainstalowanych w systemie, a my tak. Dwie to `→` w dorabianych kapitalikach (2 px).
- **WPT `css/css-fonts`:** 143 → 220 dobrych z 349 porównań obrazu. Siedem testów przechodziło wcześniej tylko dlatego, że cechy pomijaliśmy i w teście, i we wzorcu. Teraz nie przechodzą, bo nie mamy `font-variant-alternates`, `font-language-override`, `font-variant-emoji`, ujemnego pochylenia i tabeli `avar2`.
- **tailwindcss.com:** litery wyglądają tak samo. Elementów na miejscu 10,4 → 11,1%. Nagłówek nadal łamie się inaczej, ale powodem jest `text-wrap: balance`, a nie font.
- **Koszt:** zwykła strona bez zmian. Pamięć anonimowa tailwindcss.com 87,6 → 88,0 MB, a react.dev 41,9 → 42,6 MB, licząc razem z krojami zapasowymi z punktu 31.
- **Decyzja:** zostaje.

## 33. Jednostki `ex`, `ch`, `cap` i `ic` z prawdziwego fontu

- **Problem:** `ex` i `ch` liczyły się jako połowa wielkości pisma, a `cap` nie działało. Kolumna o szerokości `65ch` była za wąska, bo zero w typowym foncie ma ok. 0,55–0,6 em.
- **Przeszkoda:** `rf-css` nie zna fontów i nie powinien ich znać.
- **Rozwiązanie:** kaskada dostaje z zewnątrz funkcję „podaj wymiary kroju dla tego stylu” i woła ją tylko wtedy, gdy w wartości jest taka jednostka. Font strony jest przy tym zamawiany, a po jego przyjściu style i tak liczą się od nowa. Działają też `rex`, `rch`, `rcap` i `ric`.
- **Zgodność z Chromium:** 61 z 64 szerokości w siedmiu fontach. Pozostałe trzy dotyczą nazwy `monospace`, pod którą Chromium wybiera na tym komputerze inny font.
- **WPT:** zestaw z README razem z punktami 31 i 32: 6369 → 6446 z 7698. Przybyło 81 testów, a cztery odpadły. `negative-margin-inline-002` i `-003` oraz `float-nowrap-8` i `-9` przechodziły przypadkiem: przy za małym `ch` nic nie mieściło się w wierszu. Teraz widać w nich dwa starsze błędy: nie uwzględniamy z góry ujemnego marginesu za ostatnim słowem i stawiamy element pływający obok niełamliwego tekstu, który jest za szeroki.
- **Koszt:** najniższy czas procesora bez zmian w granicach szumu: zwykła strona 8 → 8 ms, tailwindcss.com 770 → 779 ms, Wikipedia „Polska” 2381 → 2392 ms (razem ze zmianami z punktów 31 i 32).
- **Zostaje:** `lh` to nadal 1,2 em. W zapytaniach `@media` i w samodzielnych obrazach SVG liczą się typowe proporcje.
- **Decyzja:** zostaje.

## 34. Kolorowe fonty ze stron

- **Hipoteza:** kolorowe fonty ze stron nie działają. Częściowo obalona: `COLR` w wersji 0 rysował się poprawnie z domyślną paletą.
- **Poprawione:** warstwa „w kolorze tekstu” wychodziła szara. Obraz glifu zależy teraz od koloru tekstu, ale tylko w krojach, które mają taką warstwę, więc zwykły tekst nadal dzieli jeden obraz na wszystkie kolory.
- **`COLR` w wersji 1:** nie umiemy go rysować. Gdy glify nie mają zwykłego konturu, pomijamy cały font, bo tekst byłby niewidoczny. Emoji rysuje wtedy font systemowy.
- **Zostaje:** `font-palette`, `@font-palette-values`, `COLR` w wersji 1 i tabela `SVG`. Font z kształtami CFF, którego podprogramy celowo wywołują się nawzajem, nadal może zatrzymać rysowanie na długo. Policzenie kosztu z góry wymaga własnego interpretera tych kształtów.

## 35. Pierwsze porównanie z Chromium

- **Pomiar:** ten sam zrzut strony w obu przeglądarkach, na przemian, nowy profil, bez JavaScriptu (`tools/porownanie.py`).
- **Wynik:** wczytujemy 1,6–2,3 raza szybciej i zużywamy 4–33 razy mniej pamięci. Pusta strona to 0,02 s zamiast 0,44 s.
- **Zastrzeżenia:** Chromium uruchamia całą przeglądarkę z osobnymi procesami i silnikiem JavaScript, my jeszcze nie. Pomiar trzeba powtórzyć, gdy skrypty zaczną działać. Najmniejszą przewagę pamięci mamy na Wikipedii (4 razy), więc tam jest najwięcej do zrobienia.
- **Brakuje:** Firefoksa, bo nie ma go na tym komputerze.

## 36. Silnik JavaScript: zgodność z test262 (2026-12-23)

Pomiar: `cargo run --release -p rf-js --example test262 -- ŚCIEŻKA`, klon z 2026-12-23, każdy plik w trybie zwykłym i ścisłym, 49 s na 6 wątkach.

| Katalog | Udane | Błędne | Pominięte | Udane z uruchomionych |
|---|---|---|---|---|
| `language` | 23 419 | 2 | 566 | 99,99% |
| `built-ins` | 18 918 | 2 | 5 088 | 99,99% |
| `annexB` | 1 012 | 0 | 62 | 100% |
| `harness` | 119 | 0 | 0 | 100% |
| `intl402` | 828 | 219 | 2 389 | 79,1% |
| razem | 44 296 | 223 | 9 592 | 99,50% |

- **Powtórzone niezależnie** po zakończeniu prac, na programie z ostatniego commita: te same liczby.
- **Pominięte bez uruchamiania:** `Temporal` 6759, katalog `staging` 1467, propozycje importów (`defer`, `source`, `text`) 511,
  brakujące części Intl 269, `Atomics.waitAsync` 101, testy z wątkami 59, reszta to inne propozycje i `ShadowRealm`.
  Licząc je jako nieudane, wynik całości to 81,9%.
- **Znane błędy poza Intl:** kolejność działań w `super[klucz]++` (2) i realm błędu z konstruktora klasy pochodnej z innej ramki (2).
- **Intl:** dane tylko dla en, en-GB, pl, de, fr, es, it. Inne języki dostają formaty angielskie.
- **Częste odśmiecanie (`--stress`):** cały zestaw bez Intl przeszedł bez błędu pamięci; jeden test przekroczył limit czasu.
  Po ostatnich zmianach w interpreterze powtórzono tylko 2 z 32 części (2 711 testów, bez błędów).
- **Błąd znaleziony testami wrogiego kodu:** po przerwaniu skryptu reszta mikrozadań zostawała w kolejce, więc łańcuch `r.then(f)` bez końca
  wracał przy następnym zadaniu. Zawieszał się losowo. Teraz przerwanie opróżnia kolejkę, tak jak w V8.
- **Znane ograniczenie:** limit czasu nie przerywa samej kompilacji. Wyrażenie z milionem dodawań (2 MB) blokuje na ok. 0,4 s.

## 37. Leniwe kompilowanie funkcji JavaScript (2026-12-23)

- **Hipoteza:** strona używa małej części swojego kodu, więc ciało funkcji wystarczy sprawdzić składniowo, a kompilować przy pierwszym wywołaniu.
- **Pomiar:** samo załadowanie biblioteki, release, jeden rdzeń, najlepszy z 10 przebiegów, z czasem startu procesu.

| Biblioteka | Leniwie | Wszystko od razu |
|---|---|---|
| typescript.js (9,1 MB) | 179 ms, 34 MB RSS | 370 ms, 77 MB RSS |
| lodash.js (546 KB) | 8,0 ms, 6,7 MB | 9,3 ms, 7,7 MB |
| acorn.js (245 KB) | 6,4 ms, 6,0 MB | 8,0 ms, 6,7 MB |

- **Decyzja:** zostaje. Pierwszy przebieg zapisuje granice funkcji i ich wolne zmienne, więc przy kompilacji nie czyta wnętrza funkcji zagnieżdżonych.
  Funkcje w nawiasie wywoływane od razu kompilujemy bez czekania.

## 38. Start i pamięć silnika JavaScript (2026-12-23)

- **Pomiar (`--example js -- --start`, release):** pierwszy realm 0,27–0,88 ms, zależnie od obciążenia komputera; kolejne 0,09–0,27 ms (mediana z 200).
- **Pamięć:** pierwszy realm +1,2 MB prywatnie, razem ze stronami programu; każda następna maszyna 185 kB, dodatkowy realm w tej samej 108–125 kB.
- **Dlaczego tyle:** funkcje wbudowane to 739 małych obiektów, a ich `name`, `length` i `prototype` powstają dopiero przy pierwszym użyciu.
- **Decyzja:** migawka sterty na dysku nie jest potrzebna.

Te same programy w Node 26 (`--jitless`, czyli sam interpreter V8). Wyniki są identyczne co do bajtu, czas obejmuje start procesu:

| Zadanie | Nasz | Node bez JIT | Node z JIT |
|---|---|---|---|
| pusty skrypt | 2,3 ms, 4,9 MB | 26 ms, 43 MB | – |
| lodash: łańcuchy, szablon, scalanie | 10 ms, 6,8 MB | 37 ms, 50 MB | 42 ms, 59 MB |
| acorn parsuje własny kod 5 razy | 44 ms, 8,3 MB | 55 ms, 48 MB | 54 ms, 54 MB |
| prettier formatuje TypeScript | 48 ms, 12 MB | 86 ms, 53 MB | 92 ms, 58 MB |
| typescript.js transpiluje klasę | 209 ms, 34 MB | 194 ms, 87 MB | 202 ms, 97 MB |

Uwaga: Node niesie też własną bibliotekę standardową, więc to nie jest czyste porównanie z V8. Nie zmierzono jeszcze przeglądarek.

## 39. Szybkość interpretera JavaScript (2026-12-23)

Pomiar: `crates/js/benches/mikro.js`, ten sam rdzeń, na zmianę, najlepszy z 15 przebiegów, w milisekundach.

| Test | Nasz | V8 bez JIT |
|---|---|---|
| pętla i liczby całkowite | 116 | 79 |
| fib(27) | 34 | 14 |
| pola i metody klasy | 78 | 36 |
| nowe obiekty | 69 | 30 |
| push, map, filter, reduce | 59 | 19 |
| sortowanie 1e5 | 102 | 54 |
| sklejanie napisów | 38 | 14 |
| split, replace, indexOf | 9,0 | 10,1 |
| RegExp | 0,6 | 0,7 |
| Map i Set | 49 | 35 |
| JSON | 35 | 12 |
| domknięcia i destrukturyzacja | 137 | 88 |
| generatory | 38 | 32 |
| Float64Array | 69 | 36 |
| razem | 834 | 462 |

- **Wniosek:** jesteśmy 1,8 razy wolniejsi od interpretera V8 pisanego w asemblerze. Do V8 z JIT w długich obliczeniach brakuje znacznie więcej; tego nie mierzyliśmy.
- **Co pomogło:** działania piszą wprost do zmiennej, a gettery pamiętają miejsce znalezienia i nie wchodzą rekurencyjnie do interpretera
  (odczyt `length` tablicy typowanej spadł z 2,3 do 1,5 czasu odczytu jej elementu).
- **Co nie pomogło:** `codegen-units = 1`: różnica w granicach szumu, program mniejszy o 10%.
- **Pułapka:** czas tego samego programu zmieniał się ponad dwukrotnie z taktowaniem procesora. Porównania mają sens tylko na jednym rdzeniu i na przemian.
- **Najsłabsze miejsca:** wywołania funkcji z kodu Rusta (`map`, `sort`) i JSON.

## 40. Shadow DOM bez kosztu dla zwykłych stron

- **Pomysł:** korzeń cienia to zwykły węzeł, a para gospodarz i korzeń leży w osobnej mapie. Węzeł DOM zostaje przy 32 bajtach. `::slotted()` i `::part()` to po prostu dodatkowe łączniki selektora, więc dopasowuje je ten sam kod co `>` i `+`.
- **Style:** każde drzewo ma własny zasięg arkuszy. Komponenty z takim samym arkuszem dzielą jeden egzemplarz i jeden indeks reguł.
- **Wynik:** WPT `css-shadow` 27 z 37 (reszta to głównie szkice `:has-slotted()` z argumentem i `exportparts`). Testy układu bez zmian: 6455, zero regresji. Na MDN na swoim miejscu jest 63,5% elementów, a było 4,3%.
- **Przy okazji:** `:has(> li > details)` sprawdzało tylko dzieci elementu, a szukany element leży tam głębiej. Psuło to cały pasek boczny MDN.
- **Błąd pomiaru:** `tools/geometria.py` podawało stronę spod lokalnego adresu, więc obie przeglądarki słusznie odrzucały fonty bez zgody CORS i rysowały zapasowe, każda inne. Teraz lokalny serwer pośredniczy w pobieraniu plików i strona widzi je pod własnym adresem.

## 50. Skrypty na tym samym wątku co układ (2026-12-24)

- **Pytanie:** czy skrypt strony ma działać na osobnym wątku i pytać silnik o układ komunikatami.
- **Pomiar:** `getAttribute`, `offsetWidth` i `getComputedStyle` kosztują w miejscu 1,7–2,1 µs razem z wywołaniem z JavaScriptu. Samo wysłanie komunikatu do drugiego wątku i odebranie odpowiedzi trwa 4,4 µs. Zapis stylu z odczytem układu to 31 µs, z odczytem stylu 15 µs.
- **Decyzja:** ten sam wątek. Zadanie ma limit 5 s i 512 MB sterty, a po trzech przerwaniach skrypty strony są wyłączane.
- **Koszt:** długie zadanie zatrzymuje okno, w najgorszym razie na 5 s. Osobny wątek dla całej karty (skrypt razem z układem) nadal jest możliwy, bo nie dzieliłby tych dwóch rzeczy.

## 51. Ile kosztują skrypty na stronie

Mediany czasu procesora i największej pamięci procesu przy `--shot`, wersje na przemian, maszyna obciążona innymi zadaniami (10–16). „Przed” nie uruchamia skryptów wcale, więc różnica na stronach z sieci to praca, której wcześniej nie było.

| Strona | CPU przed | CPU po | RAM przed | RAM po |
|---|---:|---:|---:|---:|
| pusta | 9 ms | 9 ms | 16 MB | 17 MB |
| 2500 bloków bez skryptu | 88 ms | 91 ms | 49 MB | 50 MB |
| pusta z jednym skryptem | 13 ms | 14 ms | 16 MB | 20 MB |
| 2500 bloków z jednym skryptem | 108 ms | 109 ms | 48 MB | 54 MB |
| news.ycombinator.com | 51 ms | 46 ms | 21 MB | 25 MB |
| pl.wikipedia.org | 374 ms | 1478 ms | 39 MB | 53 MB |
| developer.mozilla.org | 80 ms | 207 ms | 24 MB | 40 MB |
| react.dev | 950 ms | 1897 ms | 63 MB | 87 MB |
| duckduckgo.com | 59 ms | 1055 ms | 20 MB | 69 MB |
| github.com | 2228 ms | 11482 ms | 253 MB | 340 MB |
| bbc.com | 3042 ms | 7527 ms | 248 MB | 285 MB |

- Strona bez skryptów nie tworzy maszyny JavaScript. Dodatkowy 1 MB to większy plik programu (20,3 zamiast 15,3 MB).
- DuckDuckGo bez skryptów oddawało uproszczoną wersję strony, więc tam porównujemy dwie różne strony.
- **Pozostaje:** GitHub. Większość czasu to pełny układ strony wymuszany przez odczyty z biblioteki, a w nim kopiowanie map własnych właściwości CSS w każdym stylu.

## 52. Dokładne unieważnianie `:has()`

- **Problem:** jedno `:has()` w arkuszu kazało układać całą stronę po każdej zmianie drzewa. Na GitHubie 32 z 35 przeliczeń było pełnych.
- **Pomysł:** pamiętać wynik każdego `:has()` na przodkach zmienionych miejsc i przeliczać style tylko tam, gdzie wynik się odwrócił. Zagnieżdżone reguły CSS rozkładają się na osobne człony, więc działa to także dla nich. Nie działa tylko dla `:host(:has())`; wtedy strona układa się cała jak dawniej.
- **Test:** losowe zmiany drzewa, po których układ częściowy musi być co do piksela taki sam jak policzony od zera. Pierwsza wersja testu nie wykrywała celowo wstawionego błędu, bo pudełka bez stałego rozmiaru i tak przeliczały się aż do korzenia. Poprawiona go wykrywa.
- **Wynik:** negatywny dla całkowitego czasu GitHuba: 8,9–14,8 s przed i 5,2–14,4 s po, a wahania obciążenia są większe niż różnica. Zostaje, bo usuwa przyczynę, ale o czasie decydują tam inne wymuszenia pełnego układu.
- **Przy okazji:** `getComputedStyle` po zmianie drzewa liczy samą kaskadę od korzenia do elementu. Układ rusza tylko dla właściwości, które naprawdę od niego zależą.

## 53. Trzy ukryte koszty, które pokazał Speedometer

- `document.cokolwiek` przeglądało całe drzewo w poszukiwaniu elementu o tej nazwie. Teraz pyta wspólny indeks `id` i `name`.
- Zwalnianie usuniętych węzłów wyjmowało numery z początku listy, więc kosztowało kwadratowo.
- `focus()` wymuszał układ tylko po to, żeby sprawdzić, czy element ma pudełko. Teraz ufa ostatniemu układowi. **Kompromis:** element ukryty w tym samym zadaniu może jeszcze dostać fokus.
- Wszystkie trzy razem, pojedyncze przebiegi: Redux 1219 → 663 ms, Redux-Complex 2834 → 919 ms, jQuery 2609 → 1570 ms.

## 54. Krótkie zadania nie oddawały pamięci

- **Objaw:** Speedometer kończył się brakiem pamięci przy limicie 12 GB. Bezczynna strona odpytywana w kółko rosła o ok. 270 MB na sekundę.
- **Przyczyna:** odśmiecanie rusza w punktach bezpiecznych, czyli przy pętlach i wywołaniach. Zadanie bez nich nigdy na taki punkt nie trafiało, a limit 512 MB sprawdzany jest w tym samym miejscu.
- **Poprawka:** sprawdzenie po każdym zadaniu. Ta sama strona stoi na 72 MB. Cztery zestawy Speedometera na przemian ze zmianą i bez niej nie pokazały różnicy.

## 55. Zgodność z WPT i Speedometer 3.1

Przykład `testharness` uruchamia testy z prawdziwym `testharness.js`, rewizja 38815ba227.

| Katalog | Pliki dokończone | Podtesty | Zaliczone |
|---|---:|---:|---:|
| dom | 605 z 701 | 47126 z 49358 | 95,5% |
| html/dom | 215 z 227 | 62010 z 62684 | 98,9% |
| css/selectors | 247 z 301 | 4454 z 5011 | 88,9% |
| domparsing | 68 z 98 | 316 z 2764 | 11,4% |

- Procent dotyczy podtestów, które się zgłosiły. Plik przerwany w połowie zaniża ich liczbę, więc obok trzeba czytać liczbę dokończonych plików.
- `domparsing` to głównie nowe API: strumieniowe wstawianie HTML i Sanitizer. Tych nie mamy.
- Najwięcej brakuje przez `iframe`, XPath, samotne surogaty (DOM trzyma UTF-8) i sterowanie myszą z testdriver.
- Testy układu: 6689 zaliczonych, przed zmianami 6688 w tych samych katalogach. Żaden zaliczony test nie przestał przechodzić.

Speedometer 3.1 z lokalnej kopii, bez `iframe`: każdy zestaw jest osobną stroną, a kroki i pomiar pochodzą z niezmienionego `benchmark-runner.mjs`. **To nie jest oficjalny wynik i nie wolno go porównywać z Chrome.**

| Zestaw | Przebieg 1 | Przebieg 2 |
|---|---:|---:|
| TodoMVC-JavaScript-ES5 | 142 ms | 195 ms |
| TodoMVC-JavaScript-ES5-Complex-DOM | 503 ms | 872 ms |
| TodoMVC-JavaScript-ES6-Webpack | 147 ms | 191 ms |
| TodoMVC-JavaScript-ES6-Webpack-Complex-DOM | 475 ms | 903 ms |
| TodoMVC-WebComponents | 78 ms | 150 ms |
| TodoMVC-WebComponents-Complex-DOM | 350 ms | 732 ms |
| TodoMVC-React | 349 ms | 588 ms |
| TodoMVC-React-Complex-DOM | 544 ms | 1335 ms |
| TodoMVC-React-Redux | 405 ms | 799 ms |
| TodoMVC-React-Redux-Complex-DOM | 493 ms | 1449 ms |
| TodoMVC-Backbone | 129 ms | 260 ms |
| TodoMVC-Backbone-Complex-DOM | 565 ms | 967 ms |
| TodoMVC-Angular | 341 ms | 512 ms |
| TodoMVC-Angular-Complex-DOM | 586 ms | 1331 ms |
| TodoMVC-Vue | 113 ms | 261 ms |
| TodoMVC-Vue-Complex-DOM | 526 ms | 593 ms |
| TodoMVC-jQuery | 1162 ms | 1433 ms |
| TodoMVC-jQuery-Complex-DOM | 2107 ms | 1130 ms |
| TodoMVC-Preact | 48 ms | 38 ms |
| TodoMVC-Preact-Complex-DOM | 168 ms | 173 ms |
| TodoMVC-Svelte | 32 ms | 32 ms |
| TodoMVC-Svelte-Complex-DOM | 154 ms | 139 ms |
| TodoMVC-Lit | 51 ms | 48 ms |
| TodoMVC-Lit-Complex-DOM | 264 ms | 230 ms |
| NewsSite-Next | 628 ms | 610 ms |
| NewsSite-Nuxt | 554 ms | 1095 ms |
| Editor-CodeMirror | 101 ms | 263 ms |
| Editor-TipTap | 498 ms | 1267 ms |
| Charts-observable-plot | 206 ms | 475 ms |
| Charts-chartjs | 60 ms | 113 ms |
| **Średnia geometryczna 30 z 32** | **253 ms** | **388 ms** |

Każda liczba to średnia z trzech powtórzeń. Przebieg 1 jest sprzed poprawki z punktu 54, przebieg 2 po niej; różnica wynika z obciążenia maszyny, bo porównanie na przemian jej nie potwierdziło.

- Dwa zestawy nie działają: React-Stockcharts-SVG i Perf-Dashboard. Pierwszy zatrzymuje się na braku `canvas`. Charts-chartjs przechodzi, ale rysuje na `canvas`, którego nie ma, więc jego czas nic nie znaczy.
- Wyniki mocno zależą od obciążenia: ten sam program dał raz 498 ms, a raz 4670 ms dla Editor-TipTap.

## Do zbadania

- Lista malowania mogłaby trzymać samą kolejność, a wygląd odczytywać dopiero przy rysowaniu. Zmiana koloru pod myszą nie wymagałaby wtedy budowania jej od nowa (dziś to większość z ok. 16 ms).
- Okno z Wikipedią zajmuje 132 MB PSS. Do sprawdzenia: ile daje dekodowanie obrazów w rozmiarze wyświetlania i zwalnianie tych daleko od widoku.
