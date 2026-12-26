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

## 41. Dwa drobiazgi, które psuły co trzeci element MDN

- **Co mierzyliśmy:** położenie każdego elementu strony u nas i w Chromium 159, z podziałem na własny błąd elementu i błąd odziedziczony po przodkach.
- **Przyczyny:** MDN wybiera inne kształty liter przez `font-variant-alternates` i `@font-feature-values`, a my tego nie znaliśmy. Do tego spacja kończąca wiersz poszerzała element, w którym leżała.
- **Wynik:** bez własnego błędu jest 98,9% elementów MDN, a było 93,2%. WPT: 6462 zamiast 6455, zero regresji.

## 42. Pożegnanie w HTTP/2 ginęło pod obciążeniem

- **Objaw:** test `zle_ramki` padał czasem na zajętym komputerze. Pierwsza diagnoza (RST po nieodczytanych danych) była błędna, a poprawka zmieniła tylko test.
- **Pomiar:** ten sam test 120 razy, po jednym rdzeniu na proces: 28 porażek. W każdej z nich pisał akurat inny wątek, a nieodczytanych danych nie było ani razu.
- **Przyczyna:** wątek odczytu dopisywał GOAWAY do kolejki i oznaczał połączenie jako martwe, a wątek piszący na ten widok porzucał resztę kolejki.
- **Rozwiązanie:** gniazdo zamyka ten wątek, który pisze ostatni. Po zmianie: 0 porażek na 120.
- **Wniosek:** losowo padający test trzeba najpierw odtworzyć i policzyć, a dopiero potem tłumaczyć.

## 43. Kontrolki formularzy z pomiaru zamiast z pamięci

- **Pomysł:** zamiast zgadywać wymiary, zmierzyć w Chromium 159 wszystkie 35 odmian kontrolek w czterech fontach i odczytać kolory z pikseli zrzutu.
- **Szerokość pola tekstowego:** `liczba znaków × średnia szerokość + (szerokość największego znaku − średnia)`, gdzie średnia jest podciągana do najbliższej liczby całkowitej, a największy znak to zaokrąglony obrys całego fontu. Wzór trafia we wszystkie 64 próbki z czterech krojów.
- **Wygląd natywny bez osobnego malowania:** kontrolka ma w układzie ramkę 2 px. Dopóki strona nie zmieni tła ani ramki, kaskada zamienia ją na 1 px i 1 px dopełnienia. Rozmiar się nie zmienia, a rysuje to zwykły kod ramek. Arkusz przeglądarki podaje oba wyglądy przez `-rf-native-*` i `-rf-styled-*`.
- **Ramki `inset`, `outset`, `groove`, `ridge`:** Chrome przesuwa najjaśniejszą składową koloru o 84 i zachowuje proporcje. U nas jaśniejszy bok zostawał bez zmian, więc ramki wyglądały płasko.
- **Wynik:** bez własnego błędu jest 92,2% elementów strony z kontrolkami, a było 25,3%. Reszta to pola daty, które u nas wpisuje się z klawiatury.

## 44. Wysokość wiersza na stronach bez `<!doctype>`

- **Objaw:** na Hacker News pasek był 3 px za nisko, a dół strony 5 px.
- **Przyczyna:** w trybie zgodności kontener bez własnego tekstu nie narzuca wierszowi swojej `line-height`. Nie znaliśmy tej reguły.
- **Pomiar przed regułą:** specyfikacja nie mówi wszystkiego. W Chromium `<br>` liczy się tylko w pustym wierszu, spacja między elementami jest tekstem kontenera, a punktor listy przywraca zwykłą wysokość.
- **Wynik:** na swoim miejscu jest 99,3% elementów Hacker News, a było 95,3%.

## 45. Trzy reguły, które wyszły z różnic na prawdziwych stronach

- **`aspect-ratio` w szerokości z treści:** ikona ze znaną wysokością i proporcjami liczyła się jako pusta, więc link obok niej łamał się na dwa wiersze i przesuwał cały pasek boczny MDN o 48 px.
- **`position: relative` na elemencie śródliniowym:** przesunięcie w ogóle nie działało. Teraz rusza też wszystko w środku.
- **Elementy pływające z `clear`:** stoją pod sobą, a my sumowaliśmy ich szerokości, więc szablon Wikipedii był o 62 px za wąski.
- **Wynik:** na swoim miejscu jest 99,1% elementów MDN, a było 69,9%. Wikipedia bez własnego błędu: 98,9% zamiast 98,4%. WPT: 6475 zamiast 6465, zero regresji.
- **Pułapka:** uproszczona strona z obrazkiem we flexie pokazywała 1 px różnicy i prowadziła w złą stronę. Pomogło dopiero przejście po przodkach elementu na prawdziwej stronie.

## 46. Wspólna tablica wyników z Chrome i Firefoksem

- **Pomysł:** wpt.fyi publikuje wynik każdego testu dla każdej przeglądarki. Wystarczy uruchomić te same testy u siebie i połączyć listy.
- **Wynik:** 24 466 testów obrazowych CSS: Rustafari 45,3%, Chrome 159 86,9%, Firefox 162 81,2%. Nasz przebieg trwa 45 s.
- **Czego brakuje najbardziej:** skrypty (2871 testów, które oba silniki przechodzą, a my nie), pismo pionowe (1067), kolumny i dzielenie na strony (721).
- **Gdzie można wygrać:** Chrome 159 nie przechodzi 870 testów `grid-lanes`, 304 `line-clamp` i 158 dzielenia siatki. Tam nie trzeba gonić, tylko zrobić to pierwszym.
- **Zastrzeżenie:** tolerancja naszego narzędzia nie jest identyczna z oficjalną, więc różnice rzędu 1% nic nie znaczą.

## 47. Porównywanie obrazów według oficjalnej reguły

- **Błąd w naszej mierze:** `reftest` uznawał obrazy za zgodne, gdy mocno różniło się najwyżej 40 pikseli. Oficjalne narzędzie wymaga zgodności co do piksela, chyba że test sam deklaruje tolerancję (`<meta name=fuzzy>`). Porównanie z Chrome i Firefoksem było więc dla nas zbyt łagodne.
- **Skutek:** ta sama wersja ma 44,7% zamiast ogłoszonych 45,3%. Tracą głównie `css-overflow`, `css-transforms` i testy z fontem Ahem.
- **Zysk:** surowsza reguła od razu pokazała błędy, których wcześniej nie było widać: suwak rysowany inaczej niż w teście i rozmyte krawędzie znaków, które powinny trafiać w piksele.

## 48. Siatka od nowa: podsiatki i `grid-lanes`

- **Pomysł:** Chrome 159 nie obsługuje `grid-lanes`, a testy już są. Zamiast dopisywać podsiatki do starego kodu, napisaliśmy siatkę od nowa tak, żeby zwykła siatka, podsiatka i `grid-lanes` korzystały z tych samych ścieżek, nazw linii i algorytmu rozmiarów.
- **Wynik:** `css/css-grid` 31,4% → 71,0%. Chrome 159 ma 52,7%, a Firefox 162 51,1%. To pierwszy dział, w którym wygrywamy z oboma. Cały CSS: 44,7% → 47,8%.
- **Prawdziwe strony:** MDN 99,1% → 99,6% elementów na miejscu, Hacker News i Wikipedia bez zmian.
- **Koszt:** siatka z 8000 elementów układa się tak samo szybko. Przy siedmiu poziomach zagnieżdżenia cała strona trwa ok. 19 ms zamiast 16 ms.
- **Obalone założenie:** elementy `grid-lanes` z `normal` rozciągaliśmy na wolne miejsce tak jak w zwykłej siatce. Testy pokazały, że w osi układania rozciąga dopiero jawne `stretch`: wynik spadł z 59,5% do 56,7%, a po poprawce wzrósł do 60,8%.
- **Przy okazji:** elementy flex i siatki malują się teraz w całości jeden po drugim, w kolejności `order`. Linie siatki działają też dla dalszych potomków z `position: absolute`.
- **Czego brakuje:** kierunku od prawej do lewej i pisma pionowego w siatce, `contain-intrinsic-size` oraz podsiatek w automatycznie rozmieszczanych wierszach `grid-lanes`.

## 49. Piksele obrazów tylko blisko okna

- **Pomiar:** Wikipedia „Polska” miała 78 MB żywej sterty, z czego 31 MB to piksele obrazów. Kolejne pozycje to pudełka układu (13 MB), glify, style i pliki obrazów.
- **Rozwiązanie:** po pobraniu czytamy sam nagłówek, żeby znać rozmiar. Piksele powstają w tle w oknie i o jedno okno dalej, od razu zmniejszone o potęgę dwójki. Dwa okna dalej nie zamawiamy nowych, ale nie zwalniamy starych, a jeszcze dalej je porzucamy. Zostaje skompresowany plik.
- **Jakość:** zmniejszenia są tymi samymi, których malowanie używało wcześniej. 18 zrzutów trzech stron (różne przewinięcia i skale) jest identycznych co do bajtu. Powiększenie dekoduje plik ponownie.
- **Bez pustych miejsc:** po wczytaniu strony obraz, który nie zdążył się rozkodować, dekoduje się w klatce, w której jest potrzebny.
- **Wynik:** szczyt pamięci Wikipedii 119 → 86 MB, Guardiana 98 → 70 MB, react.dev 54 → 37 MB. Strona z 40 zdjęciami po 12 Mpx: 1985 → 81 MB. Klatka przy przewijaniu kółkiem bez zmian, 1–2 ms.
- **Koszt:** nagły skok daleko trwa dłużej. Najgorsze naciśnięcie Page Down na Wikipedii to 13–17 ms zamiast 8–11 ms, a na stronie z wielkimi zdjęciami ok. 120 ms zamiast ok. 40 ms po skoku na koniec.
- **Pułapka:** jeśli zwalnianie usuwa też najmniejszą wersję, gdy potrzebny jest większy obraz, to przy zmianie skali na chwilę znika cały obraz. Test pokazał białą klatkę.

## 50. Reszta pamięci: glify, zmienne CSS i zapas list

- **Zmienne CSS:** element, który ustawiał choć jedną zmienną, kopiował wszystkie odziedziczone. Na stronie Guardiana było to 26 z 45 MB sterty. Teraz trzyma tylko swoje i wskazuje na zestaw rodzica, a co osiem poziomów powstaje pełny zestaw, żeby szukanie było krótkie. Guardian: 69 → 38 MB. Tego nie było widać na Wikipedii, więc pamięć trzeba mierzyć na kilku stronach.
- **Glify:** każde słowo miało własną kopię kształtów z całego akapitu. Teraz słowa to zakresy jednej wspólnej listy. Razem z oddaniem zapasu z gotowych list: Wikipedia 83 → 75 MB.
- **Po wczytaniu** oddajemy systemowi wolną pamięć raz, gdy strona jest już na ekranie. W działającej przeglądarce dało to 73 zamiast 82 MB (jeden pomiar), a szczyt się nie zmienia.
- **Co nie pomogło:** progi `mmap` i zwalniania w glibc (64 KB, 256 KB, 1 MB). Wyniki 83,5–85,9 MB mieszczą się w szumie.
- **Razem, bez okna, po wczytaniu:** Wikipedia 125 → 69 MB, Guardian 72 → 35 MB, react.dev 60 → 30 MB. Listy porażek 11 387 testów WPT są identyczne.

## 51. Przerywanie porzuconych pobrań

- **Problem:** po odejściu ze strony trwające pobrania biegły do końca, zajmując łącze i wątki.
- **HTTP/2:** wątek czekający na odpowiedź sam wysyła `RST_STREAM`, a połączenie służy dalej innym kartom. Dane, które były już w drodze, nadal liczą się do okna połączenia.
- **HTTP/1.1:** jedynym sposobem jest zamknięcie gniazda. Pułapka: przy odpowiedzi bez podanej długości wygląda to jak zwykły koniec, więc ucięty plik trafiłby do pamięci podręcznej. Po zamknięciu sprawdzamy więc, czy to nie my przerwaliśmy.
- **Ponawianie:** przerwanego żądania nie powtarza żadna ścieżka, także POST. Pilnuje tego test z serwerem, który liczy żądania.
- **Czego nie przerywamy:** samego łączenia z serwerem i szukania adresu, bo połączenie jest wspólne dla wielu żądań.

## 52. Jeden limit i uczciwe miejsca

- **Limit:** 128 MB na niedokończone odpowiedzi obowiązywało osobno w każdym połączeniu HTTP/2, a HTTP/1.1 i rozpakowywanie nie miały wspólnego limitu wcale. Teraz jest jeden dla całego programu.
- **Czekanie bez zakleszczenia:** gdy brakuje miejsca, odczyt oddaje wszystko, czeka na całą potrzebną pamięć naraz i zaczyna od nowa. Nikt nie trzyma więc części, czekając na resztę. Koszt to ponowne pobranie, ale tylko powyżej limitu.
- **Wyjątki:** pierwsze 256 KB każdej odpowiedzi się nie liczy, żeby style nie czekały na zdjęcia. Odpowiedź na POST może limit przekroczyć, bo nie wolno jej powtórzyć.
- **Miejsca na obrazy:** wolne miejsce dostaje serwer, który ma ich teraz najmniej, najwyżej 6 dla HTTP/1.1 i 48 dla HTTP/2. Wcześniej jeden powolny serwer mógł zająć wszystkie 56.
- **Luka:** dziesięć powolnych serwerów naraz nadal zajmie wszystkie miejsca.

## 53. Font CFF, którego podprogramy wołają się nawzajem

- **Obawa:** mały plik, w którym każdy podprogram woła następny wiele razy, mógłby liczyć jeden znak bez końca.
- **Pomiar:** w większości nieuzasadniona. `read-fonts` przerywa znak po milionie operacji, czyli po 20–30 ms. Font tuż pod tym limitem kosztuje jednak ok. 30 ms na znak, a w wielkim rozmiarze 0,4 s, więc tysiąc różnych znaków zatrzymałby okno na długo.
- **Rozwiązanie:** czas znaków rysowanych dłużej niż 5 ms się sumuje. Po pół sekundzie font ze strony zostaje wyłączony, tak samo jak font uszkodzony.
- **Koszt:** tekst takiego fontu znika do następnego przeliczenia układu.

## 54. Szybsze budowanie na jednym komputerze

- **Pomiar:** zmiana w funkcji układu przebudowuje silnik w 6 s, a nowe pole w `Style` w 19–23 s. Przy pięciu budowaniach naraz ta sama zmiana trwa 26 s.
- **Przyjęte:** profil `dev` tylko z numerami wierszy (praca procesora 36,6 → 20,8 s). Nowy worktree dostaje zależności przez twarde dowiązania (`tools/zasiew.sh`) i kompiluje tylko nasze crate'y. Katalog budowania ustawia `.cargo/config.toml`, więc nie trzeba już zmiennej środowiskowej.
- **Odrzucone:** `opt-level = 1` w profilu `pomiar`. Budowanie zostaje takie samo, a testy zwalniają o ok. 10%.
- **Niespodzianka:** najwięcej kosztuje limit mocy. Przy pełnym obciążeniu komputer zwalnia zegar rdzeni kilkukrotnie.
- **Bezpiecznik:** `reftest` kończy pracę przy 4 GB. Wcześniej zapętlony układ zajął 10,4 GB i jądro musiało go zabić.

## 55. Pismo pionowe jako obrót gotowego układu

- **Pomysł:** układ nadal liczy tylko wiersze poziome. Kawałek strony o innym kierunku pisma dostaje style z zamienionymi osiami, układa się jak zwykle, a współrzędne wracają na ekran w jednym miejscu na końcu. Bloki, wiersze, flex, siatka i tabele nie mają więc osobnych wersji pionowych.
- **Element pisany w poprzek otoczenia** to dwa pudełka: zewnętrzne ma ramki, marginesy i rozmiar w osiach otoczenia, a wewnętrzne układa treść w swoich.
- **Wynik:** `css/css-writing-modes` 18,6% → 70,2% (Chrome 159: 96,6%, Firefox 162: 97,8%), `css/css-grid` 71,0% → 74,6% (52,7% i 51,1%), cały CSS 47,8% → 51,2%.
- **Dlaczego nie więcej:** 277 z 350 brakujących testów działu wymaga `direction: rtl`, w teście albo w stronie wzorcowej. Tekstu od prawej jeszcze tu nie ma.
- **Koszt dla stron poziomych:** pamięć bez zmian (różnice do 0,3 MB, w obie strony). Instrukcji procesora jest o 0,7–1,1% więcej, a w tekście złożonym z samych krótkich elementów śródliniowych o 1,9%. Część początkowego narzutu w tekście (1,0% → 0,7%) brała się ze sprawdzania przy każdym znaku, czy należy do złożonych cyfr.
- **Obalone założenie:** `inline-block` miał brać linię bazową z tabeli w środku. W Chrome tabela się nie liczy i pudełko stoi dolną krawędzią. Nasza wersja psuła 18 testów tabel z `position: relative`.
- **Pomiar czasu:** procesor ma dwa rodzaje rdzeni, więc ten sam program raz trwa 290 ms, a raz 580 ms. Przy różnicach rzędu procenta rozstrzyga dopiero liczba instrukcji (`perf_event_open`), powtarzalna co do 0,1%.
- **Pułapka:** układ częściowy porównywał style po zamianie osi, więc każda zmiana w pudełku pionowym po cichu układała całą stronę od nowa. Obraz był poprawny. Wykrył to dopiero test, który pyta, czy obyło się bez pełnego układu.
- **Linie bazowe siatki** wyrównują się teraz w obu osiach. Element, którego bloki biegną przeciwnie, trafia do grupy przeciwnej krawędzi.
- **Czego brakuje:** kierunku od prawej do lewej, `text-emphasis`, `text-underline-position` i ponownego liczenia kolumn siatki, gdy wysokość wierszy zmieni szerokość elementu w poprzek.

## 56. CSS poza układem: kolory, tło, filtry, przekształcenia i tekst

- **Pomiar przed i po:** te same testy WPT, ta sama reguła (zgodność co do piksela), main bez tej gałęzi i z nią. Bez testów, które wymagają skryptów.

| Dział | Przed | Po | Z ilu |
|---|---|---|---|
| `compositing` | 2 | 38 | 52 |
| `css-backgrounds` | 360 | 407 | 492 |
| `css-cascade` | 18 | 28 | 41 |
| `css-color` | 177 | 274 | 309 |
| `css-images` | 176 | 354 | 443 |
| `css-nesting` | 6 | 10 | 12 |
| `css-pseudo` | 42 | 64 | 117 |
| `css-text` | 789 | 870 | 1487 |
| `css-text-decor` | 99 | 115 | 311 |
| `css-transforms` | 433 | 617 | 717 |
| `css-ui` | 75 | 76 | 117 |
| `css-variables` | 142 | 175 | 181 |
| `css-writing-modes` | 218 | 319 | 1132 |
| `filter-effects` | 155 | 167 | 353 |
| `selectors` | 52 | 105 | 120 |
| **Razem** | **2744** | **3619** | **5884** |

- **Zestaw z README:** 6516 → 6686 z 7696. Z całym gridem i fontami: 7634 → 7812. Trzy testy odpadły. W `block-in-inline-001` Chromium rysuje ten sam czerwony pasek, `content-counter-004` porównuje literę z kształtem, a `replaced-intrinsic-002` jest prawdziwą stratą.
- **Całość CSS** (24 466 testów wspólnych z wpt.fyi): 47,8% → 52,8%. Chrome ma 86,9%, a Firefox 81,2%.
- **Straty poza tymi działami:** 23 testy, które przechodziły na main, teraz nie przechodzą. Większość przechodziła przypadkiem, bo test i wzorzec były tak samo źle narysowane: na przykład `clip-path: path()` już działa, a wzorzec używa `clip-path: url()`, którego nie mamy. Prawdziwe braki to położenie wyjściowe elementów `absolute` w piśmie od prawej (2 testy) i procentowe przesunięcie bloku w elemencie wiersza (1 test).
- **Czego nie zmierzyliśmy:** `css-conditional` nie ma w naszej kopii WPT.
- **Porównanie z Chromium:** WPT sprawdza silnik sam ze sobą, więc nie widzi błędu wspólnego dla testu i wzorca. Nowe narzędzie `obok` rysuje strony z `tools/wyglad` w obu silnikach i liczy różne piksele. Gradienty: 67 819 → 0, filtry: 174 842 → 3423, mieszanie: 86 650 → 1855, tło: 54 396 → 5667, przycinanie: 101 686 → 10 016, dekoracje: 14 130 → 5130. Najgorzej jest z `::first-line` (32 960, nie mamy go wcale) i przekształceniami (66 694 → 24 653, reszta to `zoom` i `offset-path`).
- **Przekształcenia 3D na procesorze:** płaski element obrócony w przestrzeni to rzut opisany macierzą 3×3, więc wystarczy podzielić współrzędne przez głębokość przy próbkowaniu. Pełnych macierzy 4×4 używają tylko strony, które mają trzeci wymiar. **Pułapka:** płaszczyzna widziana prawie z boku sięga nieskończenie daleko i zamówiła gigabajty pamięci, dlatego jej źródło jest przycięte.
- **Omijanie liter przez podkreślenie:** zamiast liczyć przecięcia konturów, patrzymy na gotowe obrazki glifów w wysokości linii.
- **Tekst dwukierunkowy:** własny algorytm Unicode zamiast kolejnej zależności. Na 400 000 losowych tekstów wynik jest identyczny z `unicode-bidi`. Strona bez takich znaków w ogóle go nie uruchamia.
- **Kontenery (`@container`):** ich rozmiar znamy dopiero po ułożeniu, więc strona z nimi układa się co najmniej dwa razy. Strona bez nich nie płaci nic. Stary układ zwalniamy przed budową nowego, żeby w pamięci nie było dwóch.
- **Animacje bez ruchu:** element z `animation-fill-mode: forwards` od razu dostaje ostatnią klatkę. Bez tego treść wjeżdżająca z `opacity: 0` była niewidoczna.
- **Próbkowanie obróconych grup:** waga pikseli była ucinana, a nie zaokrąglana, więc brzeg obróconego prostokąta różnił się o jeden odcień.
- **Koło barw w gradiencie:** przejście przez odcienie dzielimy co 5°, żeby trafić w załamania. Sztywne 20 odcinków dawało błąd do 58 na 255.

**Koszt zwykłej strony** (mediana z 7 prób na przemian, profil `pomiar`, szczyt RSS): Wikipedia „Polska” 83,8 → 85,3 MB, MDN 28,0 → 29,2 MB, Hacker News 21,1 → 22,2 MB, pusta strona 16,8 → 17,8 MB. Stały 1 MB to głównie większy program. Najkrótszy czas procesora: 829 → 866 ms, 306 → 351 ms, 84 → 84 ms i 16 → 18 ms. Komputer był w tym czasie obciążony, a mediany różnią się między seriami bardziej niż obie wersje.

- **Co pomiar wykrył:** pierwsza wersja miała na Wikipedii o 5 MB więcej, choć style zajmowały mniej niż przedtem. Powód: osiem ikon menu przyszło naraz i to samo menu przeliczało się osiem razy, za każdym razem zostawiając stare pudełka. Teraz robi to pierwsza z nich.
- **Rzadkie właściwości** leżą we wspólnym obiekcie. Na Wikipedii ma on 81 egzemplarzy na 42 000 pudełek, a sam `Style` zmalał z 1328 do 1240 bajtów.

**Czego brakuje najbardziej:** `text-emphasis` (ok. 100), `::first-line`, filtrów SVG przez `url()`, `zoom`, `offset-path`, `@counter-style` i prawdziwego ruchu w animacjach.

### Po scaleniu z pismem pionowym

- **Wynik wobec main:** całość CSS 51,2% → 56,9%, `css-writing-modes` 70,2% → 91,4% (Chrome 96,6%, Firefox 97,8%). Naprawione testy: 1497, zepsute: 103.
- **Kierunek od prawej nie potrzebuje osobnej ścieżki dla pionu.** Układ liczy wiersze poziome, więc wystarczy odbić je w osi wiersza, zanim `turn.rs` obróci całość. Poprawki wymagały tylko miejsca, w których stykają się dwa kierunki: podsiatki, linie bazowe siatki i `align-self` elementu pisanego w poprzek.
- **Siatka od prawej** liczy się do końca od lewej, a odbija ją jeden krok na końcu. O tym, czy podsiatka biegnie przeciwnie niż rodzic, decyduje więc porównanie obu kierunków i obrotu (`opposed`).
- **Zepsute testy** najczęściej przechodziły dlatego, że main nie rysował badanej właściwości ani w teście, ani we wzorcu. Teraz widać, czego jej brakuje. Najwięcej jest filtrów (32), w tym 20 testów animacji zatrzymanej w pół drogi: my rysujemy klatkę skrajną, a nie pośrednią. Dalej są `image-orientation: none`, `text-decoration-inset`, `clip-path` na elemencie śródliniowym oraz tło `fixed` w przekształconym pudełku.
- **Usterki do poprawienia w następnej kolejności:** `text-justify: none`, `hyphenate-character`, miękki łącznik na końcu `<span>`, `calc()` w rozdzielczości `image-set()`, `var(1px)` w `@supports` i procentowe przesunięcie bloku w elemencie śródliniowym.
- **Reszta działu:** 28 z ok. 60 brakujących testów osadza inną stronę w `<object>` albo `<iframe>`, czego nie obsługujemy.
- **Różnica względem Chrome:** przy `text-orientation: upright` z `direction: rtl` wiersz zaczyna się u nas na górze, tak jak każe specyfikacja. Chrome zaczyna go na dole.
- **Koszt względem main:** pamięć bez zmian (różnice do 0,6 MB, w obie strony). Czas procesora różni się mniej niż sam pomiar między próbami, więc przewagi żadnej wersji nie da się wykazać.

- **Pułapka przy scalaniu:** w akapicie z choćby jednym `<bdi>` litery przestały się zbliżać przez granicę elementu, np. w `<a>Prusy</a>,`. Testy WPT tego nie wykryły. Pokazało to dopiero porównanie położeń z Chromium: Wikipedia spadła z 98,9% do 98,3%, a po poprawce wróciła do 98,9%.

## 57. Style numeracji zapisane jako CSS

- **Pomysł:** gotowe style (`lower-roman`, `hebrew`, `hiragana`) to zwykłe reguły `@counter-style` w pliku CSS. Czyta je ten sam kod, który czyta reguły ze stron. W programie zostały tylko zapisy chińskie, japońskie, koreańskie i etiopski, bo ich reguła nie opisze.
- **Lekkość:** 55 podstawowych stylów wczytujemy dopiero przy pierwszym użyciu. Kolejne 154, z dokumentu W3C „Ready-made Counter Styles”, dopiero gdy strona poda nieznaną nazwę. Zwykła lista numerowana nie czyta żadnego. Program rośnie o ok. 40 kB samych tabel.
- **Wynik:** `css/css-counter-styles` 11,1% → 87,0% (Chrome 159: 64,3%, Firefox 162: 61,9%). To drugi dział, w którym wygrywamy z oboma. Cały CSS 56,9% → 58,2%.
- **Zastrzeżenie:** całą przewagę daje jeden katalog, 134 testy stylów z dokumentu W3C: my 133, Chrome 7, Firefox 0. W pozostałych 289 testach przegrywamy: my 235, Chrome 265, Firefox 262. Brakuje nam tam głównie testów ze skryptami.
- **Czego brakuje:** obrazów jako znaków, stylów z arkuszy Shadow DOM i kolejności warstw `@layer` dla `@counter-style`.

## 58. Skrypty na tym samym wątku co układ (2026-12-24)

- **Pytanie:** czy skrypt strony ma działać na osobnym wątku i pytać silnik o układ komunikatami.
- **Pomiar:** `getAttribute`, `offsetWidth` i `getComputedStyle` kosztują w miejscu 1,7–2,1 µs razem z wywołaniem z JavaScriptu. Samo wysłanie komunikatu do drugiego wątku i odebranie odpowiedzi trwa 4,4 µs. Zapis stylu z odczytem układu to 31 µs, z odczytem stylu 15 µs.
- **Decyzja:** ten sam wątek. Zadanie ma limit 5 s i 512 MB sterty, a po trzech przerwaniach skrypty strony są wyłączane.
- **Koszt:** długie zadanie zatrzymuje okno, w najgorszym razie na 5 s. Osobny wątek dla całej karty (skrypt razem z układem) nadal jest możliwy, bo nie dzieliłby tych dwóch rzeczy.

## 59. Ile kosztują skrypty na stronie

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
- **Po scaleniu z `main` (profil `pomiar`, jedna próba):** GitHub 2,7 s i 120 MB, BBC 3,9 s i 125 MB, react.dev 0,5 s i 58 MB. `main` miał już zmienne CSS wspólne z rodzicem, więc zniknęło kopiowanie, które agent wskazał jako główny koszt. Wikipedia i MDN zdrożały względem jego tabeli: 3,6 s i 1,4 s. Tego jeszcze nie wyjaśniliśmy.

## 60. Dokładne unieważnianie `:has()`

- **Problem:** jedno `:has()` w arkuszu kazało układać całą stronę po każdej zmianie drzewa. Na GitHubie 32 z 35 przeliczeń było pełnych.
- **Pomysł:** pamiętać wynik każdego `:has()` na przodkach zmienionych miejsc i przeliczać style tylko tam, gdzie wynik się odwrócił. Zagnieżdżone reguły CSS rozkładają się na osobne człony, więc działa to także dla nich. Nie działa tylko dla `:host(:has())`; wtedy strona układa się cała jak dawniej.
- **Test:** losowe zmiany drzewa, po których układ częściowy musi być co do piksela taki sam jak policzony od zera. Pierwsza wersja testu nie wykrywała celowo wstawionego błędu, bo pudełka bez stałego rozmiaru i tak przeliczały się aż do korzenia. Poprawiona go wykrywa.
- **Wynik:** negatywny dla całkowitego czasu GitHuba: 8,9–14,8 s przed i 5,2–14,4 s po, a wahania obciążenia są większe niż różnica. Zostaje, bo usuwa przyczynę, ale o czasie decydują tam inne wymuszenia pełnego układu.
- **Przy okazji:** `getComputedStyle` po zmianie drzewa liczy samą kaskadę od korzenia do elementu. Układ rusza tylko dla właściwości, które naprawdę od niego zależą.

## 61. Trzy ukryte koszty, które pokazał Speedometer

- `document.cokolwiek` przeglądało całe drzewo w poszukiwaniu elementu o tej nazwie. Teraz pyta wspólny indeks `id` i `name`.
- Zwalnianie usuniętych węzłów wyjmowało numery z początku listy, więc kosztowało kwadratowo.
- `focus()` wymuszał układ tylko po to, żeby sprawdzić, czy element ma pudełko. Teraz ufa ostatniemu układowi. **Kompromis:** element ukryty w tym samym zadaniu może jeszcze dostać fokus.
- Wszystkie trzy razem, pojedyncze przebiegi: Redux 1219 → 663 ms, Redux-Complex 2834 → 919 ms, jQuery 2609 → 1570 ms.

## 62. Krótkie zadania nie oddawały pamięci

- **Objaw:** Speedometer kończył się brakiem pamięci przy limicie 12 GB. Bezczynna strona odpytywana w kółko rosła o ok. 270 MB na sekundę.
- **Przyczyna:** odśmiecanie rusza w punktach bezpiecznych, czyli przy pętlach i wywołaniach. Zadanie bez nich nigdy na taki punkt nie trafiało, a limit 512 MB sprawdzany jest w tym samym miejscu.
- **Poprawka:** sprawdzenie po każdym zadaniu. Ta sama strona stoi na 72 MB. Cztery zestawy Speedometera na przemian ze zmianą i bez niej nie pokazały różnicy.

## 63. Zgodność z WPT i Speedometer 3.1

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

Każda liczba to średnia z trzech powtórzeń. Przebieg 1 jest sprzed poprawki z punktu 62, przebieg 2 po niej; różnica wynika z obciążenia maszyny, bo porównanie na przemian jej nie potwierdziło.

- Dwa zestawy nie działają: React-Stockcharts-SVG i Perf-Dashboard. Pierwszy zatrzymuje się na braku `canvas`. Charts-chartjs przechodzi, ale rysuje na `canvas`, którego nie ma, więc jego czas nic nie znaczy.
- Wyniki mocno zależą od obciążenia: ten sam program dał raz 498 ms, a raz 4670 ms dla Editor-TipTap.

## 64. Testy obrazowe ze skryptami

Narzędzie `reftest` pomijało testy z `<script>` i liczyło je jako porażki. Teraz uruchamia wszystkie 3532 i przestrzega umowy `reftest-wait`: zrzut powstaje, gdy test zdejmie klasę, a po 10 s bez tego jest porażka.

- Całość CSS: 58,2% → **65,3%**, 1767 testów naprawionych, 5 zepsutych. Trzy z zepsutych przechodziły wcześniej przypadkiem, bo ich wzorzec też rysuje skrypt. Czwarty był prawdziwy (blok kończył dowolny nawias zamykający, a nie ten do pary) i jest naprawiony. Piąty jest niestabilny także bez tych zmian.
- Skrypty odsłoniły starą usterkę układu częściowego: po nieudanej próbie zostawały zapamiętane dane o pudełkach, których numery dostawały nowe. Strona gubiła elementy, a DuckDuckGo przerywało program. Każda próba zaczyna teraz z czystym stanem.
- Najwięcej spóźnionych testów czeka na `getAnimations()`, którego nie mamy.
- Strona, która ucichła i nie ma ustawionego zegara, już nigdy nie zgłosi gotowości. Kończymy ją od razu zamiast po 10 s, więc pełny przebieg 24 466 testów trwa **33 s** zamiast 7 minut, z tym samym wynikiem.

## 65. Kolumny jako cięcie gotowego paska

- **Pomysł:** treść układa się raz, w jednym wysokim pasku o szerokości kolumny. Potem osobny krok (`fragment.rs`) przechodzi po gotowych pudełkach i rozdziela je między kolumny. Bloki, wiersze, flex, siatka i tabele nie wiedzą, że ktoś je potnie, więc reguły podziału (`break-*`, `orphans`, `widows`, `box-decoration-break`) są w jednym miejscu.
- **Wyrównywanie wysokości** powtarza samo cięcie, bez ponownego układania tekstu. Kolumny zagnieżdżone i pionowe korzystają z tego samego kroku.
- **Wynik wobec main** (Chrome 159, Firefox 162):

| Dział | main | teraz | Chrome | Firefox |
|---|---|---|---|---|
| `css-multicol` | 15,0% | 83,3% | 97,9% | 81,9% |
| `css-break` | 11,9% | 81,6% | 85,4% | 50,2% |
| cały CSS | 58,2% | 64,3% | 86,9% | 81,2% |

  Naprawione testy: 1498, zepsute: 5.
- **Po scaleniu ze skryptami:** cały CSS 65,3% → **71,8%**, `css-multicol` 96,2%, `css-break` 83,9%. Naprawione 1607, zepsute 14. Poza pięcioma opisanymi niżej są to `content-visibility` z oknami dialogowymi i przejściami (brak prawdziwej najwyższej warstwy), `overflow-clip-margin`, którego nie obsługujemy, i tekst dopisany skryptem do przepełnionego bloku z `align-content`. `filter` na `<html>` zatrzymywał elementy `fixed`; to jest już naprawione.
- **Zepsute testy:** `multicol-fill-balance-031` i `with-custom-layout-on-same-element` przechodziły bez działających kolumn. `repeated-section/background-001` wymaga powtarzania nagłówka tabeli w każdej kolumnie, `align-content-block-overflow-000` słowa `unsafe`, a w `out-of-flow-in-multicolumn-095` element pozycjonowany ma u nas złą wysokość (150 px zamiast 200).
- **Lekkość:** pudełko pamięta swoje części tylko wtedy, gdy cięcie naprawdę je rozdzieliło. Strona bez kolumn niczego nie zapisuje.
- **Koszt na stronach bez kolumn:** 0,6–1,4% więcej instrukcji procesora, pamięć bez zmian. Około połowy narzutu w tekście to poprawka zbliżenia ostatniej litery do odstępu. Pozostałych źródeł nie rozdzieliliśmy.
- **Koszt samych kolumn:** 3000 akapitów w trzech kolumnach to 6,7% więcej instrukcji i 3,8 MB więcej niż w main, który kolumny pomijał. Strona „Polska” z Wikipedii ma przypisy w kolumnach i kosztuje o 6,5% więcej. Po wyłączeniu jej kolumn zostaje 0,6%.
- **Pułapka w pomiarze:** pierwsza wersja tej poprawki zbliżenia układała litery od nowa w każdym fragmencie tekstu i kosztowała 5% instrukcji układu. Czas w milisekundach tego nie rozstrzygał, a liczba instrukcji tak. Teraz szerokość litery pamiętamy dla kroju, rozmiaru i glifu.
- **Pełne klocki** (`█`, litery fontu Ahem) mają teraz górę i dół na całych pikselach, tak jak w Chrome. Bez tego między wierszami prześwitywały szwy. Dało to 85 testów, także poza kolumnami.
- **Przekształcona grupa** ma róg elementu na całych pikselach i rysuje się w skali celu, więc powiększony tekst jest ostry. Próba skalowania grup tylko pochylonych psuła testy, dlatego pochylenie nie liczy się jako powiększenie.
- **Wspólne krawędzie tabeli** idą za wierszami do ich kolumn. Gdy cięcie wypada między wierszami, każdy zachowuje połowę krawędzi.
- **Czego brakuje:** powtarzania nagłówków tabel, tła wierszy i sekcji tabeli liczonego osobno dla każdej kolumny, podziału `<fieldset>`, `box-decoration-break` w elementach śródliniowych i dokładnego podziału zagnieżdżonych rzędów flex. Przy zaznaczaniu myszą pustego miejsca pod krótszą kolumną wygrywa wiersz na tej samej wysokości z kolumny obok.

## 66. Kontrolki bez natywnego wyglądu

`css-ui` było najsłabszym dużym działem: 39,1%. Prawie wszystkie porażki to 802 wygenerowane testy, które odczytują wartość przez `getComputedStyle`, ustawiają ją z powrotem i sprawdzają, że kontrolka straciła natywny wygląd.

- `appearance: none` idzie teraz tą samą drogą co własne tło lub ramka. Wcześniej były to dwa różne wyglądy.
- `getComputedStyle` podawał kolory natywnego wyglądu zamiast wartości z arkusza. Przy pytaniu o tło lub ramkę kontrolki kaskada liczy styl jeszcze raz bez natywnego wyglądu. Strona, która o to nie pyta, nic nie płaci.
- Nazwy logiczne (`border-block-end-color`) i `border-image-*` da się odczytać. Zapis i odczyt korzystają z jednej funkcji.
- Tło elementu `<svg>` w obrazie wypełnia cały obraz.
- `outline-offset: inset`, a zbyt duży ujemny odstęp ściska obrys do środka pudełka.
- Pole wyboru z `height: auto` albo w procentach kurczyło się do kreski. Takie style są w wielu resetach CSS.

**Wynik:** cały CSS 71,8% → **73,9%**. Naprawione 513, zepsute 0.

## 67. Strony ze skryptami: gdzie znika czas

Próbkowanie stosu (`gdb` i zegar `SIGPROF`, bo na komputerze nie ma `perf`) pokazało, że na MDN 59% czasu zajmuje układ liczony w trakcie wczytywania.

- **Warstwa kursora w edytorze MDN** ma `position: absolute` w kontenerze flex. Układ częściowy odmawiał takim elementom i za każdym razem liczył prawie całą stronę. Element z podanymi krawędziami nie zależy od kontenera, a bez nich wystarczy, że nie zmienił rozmiaru. Jedno przeliczenie: 50 ms → 0,4 ms.
- **Nieudane próby na Wikipedii** wspinały się po coraz większych fragmentach i kosztowały do 396 ms, więcej niż cały układ (215 ms). Teraz razem nie mogą przekroczyć połowy pełnego układu.
- **Zmienne CSS** co osiem poziomów zagnieżdżenia kopiowały się w całości. Teraz łączą się tylko drobne warstwy, a duży zestaw z korzenia strony zostaje wspólny. Strona próbna (1000 zmiennych, 4000 elementów z własnymi): 731 → 274 mln instrukcji, 67 → 29 MB.

| Czas procesora, profil `pomiar` | przed | po |
|---|---|---|
| MDN, `flex` | 1,97 s | 0,58 s |
| Wikipedia, „Rust” | 1,27 s | 0,95 s |

Pomiary sprzed zmiennych, na mało obciążonym komputerze. Wcześniejsze 3,9 s dla Wikipedii zawyżyła równoległa praca. Dlatego powstał `tools/licznik.py`, który liczy instrukcje procesora: ich liczba prawie nie zależy od obciążenia. Żywe strony i tak różnią się między próbami o kilka procent, bo pliki przychodzą w innej kolejności.

BBC (2,0 s) i GitHub (1,3 s) to głównie skrypty samych stron: na BBC 81% czasu spędza silnik JavaScript.

## 68. Kursywa po poprzedniej stronie

Jeden test fontów przechodził raz na kilka prób. Powód okazał się prawdziwym błędem: `swash` pamięta osie fontu zmiennego po poprzednim użyciu, a `variations()` ustawia tylko te podane. Po stronie z pochylonym fontem następna strona z fontem zmiennym mogła narysować się kursywą. Osie są teraz zerowane przed każdym użyciem: 25 prób z rzędu bez błędu, wcześniej zawodziło 5 z 12.

Uboczny skutek: `font-slant-2c` przechodził dotąd tylko dzięki temu błędowi i teraz zawodzi za każdym razem. Jawne `font-style: normal` w `@font-face` powinno zabraniać użycia osi pochylenia, a my kątów pochylenia jeszcze nie rozróżniamy.

**Wniosek:** niestabilny test traktujemy jak błąd, a nie jak szum.

## 69. Gdzie Chrome naprawdę łamie wiersze

Miejsca łamania wyznaczał dotąd wprost algorytm Unicode z crate'a `swash`. Na oficjalnym zestawie Unicode 16 ma on 988 błędów na 16 672 przypadki, ale nie to było najważniejsze: Chrome dla zwykłych znaków w ogóle się tego algorytmu nie trzyma. Zmierzyliśmy w nim wszystkie 8836 par znaków ASCII. Wynik zmieścił się w kilku regułach zamiast w tabeli: łamać wolno po `-` i `?`, przed nawiasem otwierającym po innym znaku przestankowym i nigdy wewnątrz `C++`, `a/b` ani `x=y`.

Doszły przy tym:

- `line-break` (`loose`, `normal`, `strict`), `word-break: keep-all` i `break-all` jedną sztuczką: znak, który wolno oddzielić, udaje przy szukaniu miejsc łamania ideogram, a ten, którego nie wolno, literę,
- tabulatory liczone od początku wiersza, a nie od początku elementu,
- odstępy na końcu wiersza: zwykły znika, a zachowany przez `pre-wrap` i ideograficzny zwisa za krawędzią i nadal go widać.

**Wynik:** `css-text` 58,9% → **65,6%**, cały CSS 73,9% → **74,3%**. Naprawione 113, zepsute 5. Cztery z tych pięciu nie przechodzą też w Chrome ani w Firefoksie, a u nas przechodziły przypadkiem. Piąty wymaga słownika japońskiego (`auto-phrase`). Artykuł „Polska”: elementy bez własnego błędu 99,1% → 99,5%.

**Koszt:** +1,9% instrukcji na stronie z samym tekstem (681 → 694 mln), pamięć bez zmian.

**Wniosek o pomiarze:** ten sam program na tej samej dużej stronie dawał od 4933 do 5663 mln instrukcji. Przywiązany do jednego rdzenia (`taskset -c 2`) powtarza wynik co do miliona, więc małe różnice mierzymy tylko tak.

**Fałszywy alarm:** w trakcie prac artykuł „Rust” z angielskiej Wikipedii spadł z 99,0% do 81,9% elementów bez własnego błędu. Starsze wersje silnika dawały to samo, więc winny był pomiar: dla `monospace` i `Times` Chromium z Flatpaka brało inne fonty niż my. `tools/geometria.py` podaje mu teraz te, które wybiera nasz silnik. Po poprawce: „Rust” 99,1% (wysokość strony 35 726 px wobec 35 725 px), „Polska” 99,5%, MDN 100%, Hacker News 99,3%.

## 70. Ruby i znaki wyróżnienia

Ruby (czytanie nad znakami, `<ruby>` i `<rt>`) wypisywaliśmy dotąd zwykłym tekstem w wierszu, a `text-emphasis` nie było wcale. Oba potrzebne są stronom japońskim i chińskim. Zamiast nowego trybu układu wierszy każda para „podstawa i dopisek” jest pudełkiem w wierszu.

Pierwszy model, w którym dopisek po prostu powiększa wiersz, był zły. Pomiar 16 przypadków w Chromium pokazał inną regułę:

- podstawa i dopisek stykają się ramkami em (z metryk `typo` fontu), a nie górą i dołem liter,
- wiersz odsuwa się tylko o tyle, ile brakuje po zużyciu wolnego miejsca pod poprzednim wierszem, także w marginesie i w poprzednim akapicie,
- dopisek szerszy od podstawy zachodzi na tekst obok, najwyżej na pół swojej litery,
- znaki z `text-emphasis` podlegają dokładnie tej samej regule, więc obsługuje je ten sam kod.

**Wynik:** 109 ze 109 elementów na stronach próbnych w tym samym miejscu co w Chromium. `css-text-decor` 41,9% → **73,7%**, cały CSS 74,3% → **74,8%**.

**Koszt:** strona bez ruby wykonuje tyle samo instrukcji co przed zmianą (694 mln). Wolne miejsce między wierszami liczymy dopiero, gdy na stronie jest jakiś dopisek.

**Zepsute przy okazji:** dwa testy, które wcześniej przechodziły tylko dlatego, że znaków wyróżnienia nie było: `clip-text-text-emphasis` (tło przycięte do tekstu nie obejmuje znaków) i `marker-content-024` (znaki w kolumnach z numerem listy).

**Czego brakuje:** rozkładania liter dopisku na szerokość podstawy (`ruby-align`), łamania wiersza wewnątrz pary i sprawdzenia na prawdziwej japońskiej stronie. Na tym komputerze nie ma fontów z tymi znakami.

Przy okazji porównanie z Chromium znalazło trzy błędy na Wikipedii: nadmiar szerokości komórki przez kilka kolumn trafiał do złej kolumny, `word-spacing` pomijał twardą spację, a linia bazowa wiersza z obrazkiem wyrównanym do środka była zgadywana. Artykuł „Rust”: 99,1% → 99,5%.

## 71. Linie pod tekstem: jeden zasięg na wiersz

Każdy kawałek tekstu rysował dotąd linię tylko pod sobą. Dlatego kropki i fale zaczynały się od nowa na granicy każdego `<b>`, a skrócenie całej linii nie było możliwe. Teraz linia elementu ma w wierszu jeden zasięg „od–do”, a kawałki dzielą go między siebie. Z tego jednego pojęcia wynikają:

- `text-decoration-inset`, także z procentami i osobno dla każdego wiersza,
- `text-decoration-skip-spaces`, którego testów nie przechodzi dziś ani Chrome, ani Firefox,
- wzór kropek, kresek i fali ciągły przez cały wiersz.

Doszły też cień z `text-shadow` pod podkreśleniem, `text-underline-position` i rozmiar linii brany z wiersza, a nie z dekorowanego przodka.

**Wynik:** `css-text-decor` 73,7% → **91,7%** (Chrome 76,1%, Firefox 85,8%), cały CSS 74,8% → **75,1%** (Chrome 86,9%, Firefox 81,2%). 67 testów naprawionych.

**Koszt:** pierwsza wersja wykonywała 5,8% więcej instrukcji na stronie z 3600 odnośnikami, przy identycznym obrazie. Zwykłe podkreślenie nie zależy od reszty wiersza, więc dostało krótką ścieżkę i zostało +0,6%.

**Błędy znalezione po drodze:**

- `unicode-bidi` przestawało działać za `<br>`. Znaki sterujące z CSS otwieramy teraz na nowo w każdym akapicie. Tych wpisanych w treść strony celowo nie, bo jeden cudzy znak odwróciłby cały dalszy tekst.
- `swash` 0.2.11 czyta indeksy w tabeli MVAR w odwrotnej kolejności, więc część fontów zmiennych miała złe wymiary. Różnicę odmiany bierzemy z `skrifa`, którą `swash` i tak wciąga.

**Zepsute:** `text-decoration-inset-orthogonal-block-001` (blok o innym kierunku pisma w środku `<u>`), wcześniej zaliczany przypadkiem.

**Świadoma różnica:** ułamkową grubość zaokrąglamy jak Chrome, a test `length-rounding-002` i Firefox obcinają ją w dół.

## 72. Ruch: przejścia, animacje i Web Animations

Do tej pory strona z animacją stała w miejscu. Teraz działają `transition`, `@keyframes`, `@starting-style`, `element.animate()` i zdarzenia ruchu, a wszystko idzie przez jeden stan (`crates/css/src/motion.rs`). Styl obliczony ma dwie postaci: bez ruchu i z ruchem. Kaskada liczy pierwszą, a ruch nakłada na nią drugą, więc zwykła klatka animacji nie dotyka kaskady.

- **Interpolacja** jest wyprowadzona z tabeli właściwości (`properties!`). Nowa właściwość dostaje ją sama, a jeśli jej typ nie umie się mieszać, program się nie skompiluje.
- **Strona bez ruchu** nie trzyma żadnego wpisu i nie prosi o klatki.
- **Zrzut bez okna** dogrywa do końca krótkie, skończone animacje, a w nieskończonych pokazuje bieżącą chwilę.

**Wynik (testharness, 357 plików z `css-transitions`, `css-animations` i `web-animations`):** 12,5% → **81,7%** podtestów (`css-transitions` 91,1%, `web-animations` 78,2%, `css-animations` 65,9%). Na `main` testy zdążyły zgłosić 5846 podtestów, teraz 8169.

**Wynik obrazowy** wobec `main` z tego samego dnia: 170 naprawionych, 0 zepsutych, cały CSS **75,8%**. Najwięcej dały `css-masking` (43,7% → 65,2%), `filter-effects` (46,9% → 52,3%), `css-backgrounds` (75,9% → 79,3%) i `css-transforms` (84,2% → 86,3%).

**Fałszywe zaliczenia:** po dodaniu `clip-path: url(#id)` zepsuło się siedem testów `shape()`. Wcześniej przechodziły, bo nie przycinało się ani badane pudełko, ani wzorzec. Doszły więc `shape()` i mieszanie ścieżek: `path()` i `shape()` mają teraz tę samą postać listy poleceń.

**Błąd znaleziony na żywej stronie:** Reddit wywracał program mniej więcej raz na kilka prób. Zwalnianie pamięci po usuniętych węzłach skraca tablicę węzłów, a sprawdzanie „czy węzeł żyje” patrzyło tylko na listę wolnych miejsc. Numery z obciętego końca uchodziły więc za żywe. Błąd był w kodzie wcześniej, a ujawniły go zdarzenia o przerwaniu animacji usuniętych elementów. Po poprawce 15 prób z rzędu bez błędu, jest też test.

**Czego brakuje:** animacji sterowanych przewijaniem, mieszania kolorów w `oklab` (kolor trzymamy w 8 bitach sRGB), `iteration-composite` i przejść właściwości, których jeszcze nie znamy.

## 73. Klatka animacji za ułamek ceny strony

Pierwsza działająca wersja przy każdej klatce kręcącego się kółka budowała od nowa listę malowania i malowała całe okno. Na stronie z 300 akapitami dawało to ok. 9 ms pracy na klatkę. Pomogły cztery rzeczy:

1. **Poprawka na gotowej liście.** Zmiana samego przekształcenia, przezroczystości albo filtra wpisuje się w istniejącą grupę, bez układu i bez budowania listy.
2. **Malowanie kawałków.** Porównujemy polecenia starej i nowej klatki i malujemy tylko prostokąty, w których się różnią (najwyżej 8). Do okna też kopiują się tylko one.
3. **Treść ruszającej się grupy maluje się raz**, a potem jest tylko próbkowana.
4. **Animacja poza ekranem** nic nie maluje.

Instrukcje na klatkę po zmianach (1280×800, profil `pomiar`, `examples/ruch`):

| Strona | Na klatkę |
|---|---|
| samo kółko | 1,2 mln |
| kółko i 300 akapitów | 3,7 mln |
| 10 pulsujących pudełek | 9,2 mln |
| kółko poza ekranem | 0,07 mln |
| zmiana koloru tła i 300 akapitów | 45 mln |

**Procesor** całej przeglądarki (`--drive`, polecenie `watch 6`, wydanie `--release`, 60 klatek/s, procent jednego rdzenia). To tryb bez okna, więc bez kosztu przekazania klatki systemowi:

| Strona | Procesor |
|---|---|
| spokojna, bez ruchu | 0,01%, 0 klatek/s |
| kółko | 1,4% |
| kółko i 300 akapitów | 3,0% |
| 10 pulsujących pudełek | 5,5% |
| zmiana koloru tła i 300 akapitów | 25% |

Obraz złożony z kawałków jest co do piksela taki sam jak malowany w całości: pilnuje tego test.

**Nie udało się:** zmiana koloru nadal buduje listę od nowa, bo kolor trafia do wielu poleceń naraz. To ten sam brak co przy zmianie koloru pod myszą (niżej).

**Koszt dla stron bez ruchu:** plik programu urósł o 0,9 MB (22,2 → 23,1 MB). Pusta strona: tyle samo instrukcji (29 mln), pamięć 19,0 → 19,7 MB. Artykuł „Rust” z Wikipedii: instrukcje o ok. 1% więcej, pamięć 70,6 → 71,5 MB.

## 74. GitHub: styl policzony raz zostaje

Strona główna GitHuba ma tylko 2654 elementy, a zajmowała procesor przez ponad 10 s. Skrypty na przemian zmieniają styl i pytają o wymiary, a jedno pełne przeliczenie trwało ok. 500 ms, czyli 200 µs na element.

`tools/profil.py` pokazał dwie przyczyny:

1. **Porównywanie zmiennych CSS samych ze sobą, 22% czasu.** `Rc` pomija porównanie przy tym samym wskaźniku tylko wtedy, gdy typ ma `Eq`. Zestaw zmiennych miał samo `PartialEq`. Jedno słowo w `derive` skróciło pierwszy układ z 2,6 do 0,8 s.
2. **Wyrzucanie gotowych stylów.** Pamięć wspólnych stylów znikała po każdym przeliczeniu. Teraz zostaje, więc nietknięty element dostaje ten sam obiekt: bez liczenia, kopiowania i porównań. Martwe style znikają, gdy lista urośnie dwukrotnie, a wszystkie, gdy strona dostanie nowy font.

**Wynik:** pełne przeliczenie 500 → 125 ms. Cała strona (mln instrukcji, dwie serie po 3 próby):

| Wersja | Instrukcje |
|---|---|
| przed scaleniem animacji | 24 600–24 900 |
| po scaleniu animacji | 31 100–37 600 |
| teraz | 20 500–23 300 |

Samo scalenie animacji pogorszyło więc GitHuba o co najmniej jedną czwartą. Kontrola przed scaleniem tego nie wyłapała, bo mierzyła koszt tylko na stronach bez skryptów.

**Koszt:** pamięć na GitHubie bez wyraźnej zmiany (121–124 MB przed, 121–123 MB po). Strony bez skryptów wykonują tyle samo instrukcji.

**Co dalej:** 125 ms na przeliczenie to nadal dużo, a część drobnych zmian wciąż kończy się pełnym układem.

## 75. Pełny układ nie liczy stylów od nowa

Gdy zmiana nie mieści się w układzie częściowym, strona układa się cała, a dotąd razem z nią liczyły się wszystkie style. Tymczasem wiadomo dokładnie, których elementów zmiana dotknęła, bo układ częściowy i tak na tym polega.

**Pomiar.** Żywy GitHub się nie nadaje: zrzut kończy się po ustalonym czasie, więc szybszy silnik wykonuje w nim więcej klatek i suma stoi w miejscu. `tools/zapisz.py` zapisuje stronę ze stylami, bez jej skryptów, i dokłada 40 zmian nagłówków z pytaniem o wymiary.

| Krok | Instrukcje (mln) |
|---|---|
| przed (wpis 74) | 23 800 |
| font czyści tylko style zależne od kroju, a ruch bez zmian oddaje ten sam obiekt | 23 400 |
| pamięć stylu na element, sceny SVG zostają | 17 200 |
| elementy z `transition`, na których nic nie trwa | 16 700 |
| `::before` i `::after` bez treści | 15 800 |
| `@container` zapomina tylko wnętrza zmienionych kontenerów | 14 500 |

Razem **−39%** przy identycznym obrazie. Pełne przeliczenie skróciło się mniej więcej o połowę.

**Koszt:** szczyt pamięci na tej stronie wzrósł o ok. 3–4 MB (z 72–73 do ok. 76 MB). Pamięć działa tylko na stronach ze skryptami, inne nic nie płacą.

**Chybione hipotezy:**

- Winne miały być fonty, których nadejście czyściło wszystkie style. Zdarza się to raz na stronę.
- Potem kopie stylu z zakończonego ruchu. Było ich 2448, ale mediana przeliczenia nie drgnęła. Poprawka została, bo jest słuszna i mała.
- Dodatkowa pamięć miała pochodzić ze scen SVG, a potem z ich wnętrz. Nie pochodzi. Dokładnej przyczyny nie ustaliłem.

**Sprawdzian.** W tymczasowym trybie każde trafienie było liczone też od nowa, a różnica przerywała program. Całe testy CSS i 9 żywych stron: cztery różnice, wszystkie z jednego starego błędu. `:lang()` i `:dir()` nie zgłaszały, że zależą od atrybutów `lang` i `dir`, więc zmiana języka ze skryptu działała tylko przy okazji pełnego układu. Po poprawce różnic nie ma.

**Sprostowanie.** Ta pamięć jednak coś zepsuła, a przebieg testów obrazowych tego nie pokazał. `:empty + div` i `:nth-child(… of X)` też nie zgłaszały swojego zasięgu, więc po zmianie ze skryptu sąsiad zachowywał stary styl. Zauważył to agent w teście skryptowym. Po poprawce cztery pliki, które wcześniej w ogóle nie przechodziły, przechodzą w całości. Wniosek: zmiany w przeliczaniu stylów trzeba sprawdzać także przykładem `testharness`, na `css/selectors` i `css/css-cascade`.

## 76. Ramki: jedna maszyna skryptów na kartę, osobny świat na dokument

Ramka mogła dostać własny proces (jak w Chrome), własną maszynę skryptów albo miejsce we wspólnej. Wybraliśmy trzecie: cała karta ma jedną maszynę JavaScript, a każdy dokument osobny `realm` i osobny „świat” (DOM, zegary, zdarzenia). Strony z tej samej witryny sięgają do siebie wprost, bez przekazywania wiadomości. Strona z innego pochodzenia widzi tylko obiekt `Remote` z tym, na co pozwala specyfikacja, a reszta rzuca `SecurityError`.

**Koszt jest uczciwy: to nie jest izolacja procesów.** Granicę między witrynami pilnuje nasz kod, a nie system operacyjny. Błąd pamięci w silniku nie zatrzyma się na ramce, tak jak zatrzymałby się w Chrome.

Pamięć (PSS, `--release`, 1280×800, najmniejsza z trzech prób, ta sama strona w każdej ramce):

| Strona | Pamięć |
|---|---|
| pusta, bez ramek | 19,7 MB (`main`: 19,2 MB) |
| sama treść ramki, ze skryptem | 27,9 MB (`main`: 27,5 MB) |
| 1 ramka ze skryptem | 28,3 MB |
| 10 ramek ze skryptem, wszystkie w oknie | 69,0 MB |
| 1 / 10 ramek bez skryptów | 25,2 / 53,8 MB |
| 10 ramek daleko od okna, bez `loading=lazy` | 51,3 MB, a było 79,1 MB |
| 10 ramek daleko od okna, z `loading=lazy` | 20,5 MB |

Ramka daleko od okna oddaje układ i listę malowania zaraz po wczytaniu, a z `loading=lazy` w ogóle się nie zaczyna. Pomiar pokazał też, że strona ze skryptami po wczytaniu trzymała pamięć złożonych słów (1,7 MB na ramkę), chociaż przydaje się ona tylko w trakcie. Teraz ją oddaje, także zwykła strona bez ramek.

**Nadal za drogo:** daleka ramka bez `lazy` kosztuje ok. 3 MB. Sam dokument to 0,2 MB. Przed oddaniem słów alokator trzymał dla dziesięciu takich ramek 59 MB, a w użyciu były 34 MB, więc podejrzewamy głównie dziury po układach liczonych na przemian. Po poprawce tego podziału nie mierzyliśmy.

**Wynik (WPT, testharness, `main` sprzed zmian → teraz):** `the-iframe-element` 19 → **135** z 202, `browsers/windows` 4 z 104 → **37** ze 107, `webmessaging` 126 z 223 → **190** z 237. Liczba podtestów rośnie, bo więcej plików dochodzi do końca. Testy obrazowe liczymy razem z płótnem, w następnym punkcie.

**Błąd bezpieczeństwa znaleziony po drodze:** przypisanie `iframe.sandbox = "…"` ze skryptu było po cichu ignorowane, więc strona myślała, że ramkę ograniczyła. Teraz działa, a `sandbox.supports()` mówi prawdę o tym, co znamy.

**Czego brakuje:** `window.open` z uchwytem okna, Navigation API, `sandbox` z nagłówka CSP, `allow` i `allowfullscreen`, obrazów w ramce z `display: none`.

## 77. Płótno na rasteryzatorze strony

`<canvas>` nie ma osobnego rasteryzatora. Każde wywołanie zamienia się w te same polecenia, z których składa się strona (`crates/render/src/raster/surface.rs`), więc wygładzanie krawędzi, gradienty, tekst i cienie są w jednym miejscu. Doszły tylko tryby mieszania warstw z `globalCompositeOperation` i wzory.

**Wynik (WPT):** `html/canvas` 52 z 4097 → **3067 z 4434** podtestów (`element` 64,0%, `offscreen` 81,2%). W całości przechodzi 2041 plików z 2240. Prawie wszystkie braki to rzeczy świadomie pominięte: WebGL, kolory 16-bitowe i P3, `filter`, `beginLayer`, wideo i `Worker`.

**Wynik obrazowy** wobec `main` z tego samego dnia: 142 naprawione, 2 zepsute, cały CSS 75,8% → **76,3%** (Chrome 86,9%, Firefox 81,2%). Zepsute to `object-view-box-fit-contain-canvas` i `-none-canvas`: przechodziły, bo puste było i płótno, i wzorzec, a `object-view-box` nadal nie znamy.

**Koszt:** plik programu urósł z 23,2 do 24,3 MB, razem z ramkami. Strona bez płótna nie wczytuje jego kodu JavaScript.

**Pomiar, który się przydał:** pełny przebieg testów po scaleniu pokazał, że `createImageBitmap` i `toBlob` oddają `null` zamiast wyniku. Błąd wszedł przy drobnej poprawce kolejności zadań i zepsuł 433 podtesty, a test w repozytorium go nie widział. Teraz widzi.

## 78. Speedometer 3.1 bez zmian w jego kodzie

Dotąd uruchamialiśmy zestawy pojedynczo, własnym kodem w miejsce ramki. Teraz `examples/speedometer.rs` otwiera niezmienione `index.html` z lokalnej kopii repozytorium, a wynik czyta z jego strony.

**Wynik: działają 32 z 32 zestawów.** Pełny przebieg domyślny (20 zestawów, 10 powtórzeń, `--release`) daje **4,45 ± 0,36** punktu na prawie spokojnym komputerze (obciążenie ok. 1,5). Przed zmianami z punktów 74 i 75 było 2,85 ± 0,66, ale wtedy komputer budował inne programy (obciążenie ok. 5), więc to porównanie jest orientacyjne. To nasz pierwszy oficjalny wynik, ale bez okna: rysujemy każdą klatkę 1280×800, a nie przekazujemy jej systemowi. Z Chrome go jeszcze nie porównaliśmy.

Najwolniejsze: `TodoMVC-jQuery` 577 ms, `React-Stockcharts-SVG` 468 ms, `NewsSite-Next` 452 ms, `NewsSite-Nuxt` 421 ms. Najszybsze: `TodoMVC-WebComponents` 74 ms i `Editor-CodeMirror` 96 ms.

**Błąd, którego nie widać w krótkim przebiegu:** pierwsza próba z 10 powtórzeniami stanęła po kilku minutach przy 1 GB pamięci. Każda strona zastąpiona w ramce zostawała na zawsze: okno zachowuje swój numer, a zawartość starego przenosi się pod nowy, i ten nowy numer nigdy nie schodził z dziennika świeżych wartości silnika. Po poprawce pamięć zatrzymuje się na ok. 180 MB. Pilnuje tego test w `crates/js`.

**Po drodze:** ustawienie `iframe.src` na ten sam adres z `#` nie wczytuje strony od nowa, tylko przewija. Tak mówi specyfikacja, a skutek jest taki, że pojedynczy zestaw uruchomiony kilka razy z rzędu działa na jednym dokumencie. Wycieku nie było więc widać, dopóki zestawy się nie przeplatały.

## 79. Usterki z żywych stron: trzy podejrzenia, dwa błędy

- **GitHub, dwie podpowiedzi naraz w polu e-mail:** błąd nasz. `::placeholder` nie znał `opacity`. Podpowiedź to sam tekst bez własnego pudełka, więc przezroczystość niesie jego kolor.
- **Wikipedia, akapit 230 px za nisko:** błąd nasz. Przy `overflow-wrap: break-word` słowo ma wypełnić szczelinę między obrazkami, jeśli mieści się w niej choć jeden znak. Schodziliśmy z całym słowem pod obrazki. Teraz zgadza się z Chromium także w przypadkach granicznych.
- **BBC, pusty pas u góry:** nie błąd. Strona sama daje mu `height: 278px` na reklamę.

Testy CSS: 1 naprawiony, 0 zepsutych. Testy skryptowe bez zmian. 28,7% elementów Wikipedii „na miejscu” to suma ułamków piksela na 94 tys. pikseli wysokości, a nie jeden duży błąd. `tools/geometria.py` nie dolicza `transform`, więc przesunięte nim elementy zgłasza fałszywie.

## 80. Układ częściowy: granicą może być zwykły blok

Na GitHubie drobne zmiany (przewijany tekst, kursor, licznik) kończyły się układem całej strony. Powód zawsze ten sam: przeliczanie szło w górę do pudełka, które zamyka w sobie marginesy i elementy pływające, a takiego między akapitem a `<body>` zwykle nie ma.

Teraz wystarczy zwykły blok, jeśli po przeliczeniu ma te same: rozmiar i marginesy łączące się z sąsiadami, a w nim i obok niego nic nie pływa.

| Zapisany GitHub, te same 40 zmian | przed | po |
|---|---:|---:|
| instrukcje | 14 571 mln | 12 735 mln (−13%) |
| pamięć w szczycie | 75,9 MB | 76,7 MB |

Obraz identyczny co do bajtu.

**Pierwsza wersja była błędna.** Nieudana próba odcina element od drzewa, więc próba piętro wyżej nie widziała już jego marginesów ani opływania i przyjmowała zły układ. Wykrył to nowy test. Teraz spisujemy je przed pierwszą próbą.

**Sprawdzian:** po każdym udanym układzie częściowym liczyliśmy pełny i porównywaliśmy położenia. Na testach skryptowych i 8 stronach 2930 z 2942 zgodnych. Pozostałe 12 dawał też stary kod. Ten sam sprawdzian na testach obrazowych pokazał kolejne dawne błędy, a po poprawkach 3813 porównań jest zgodnych. Naprawione przy okazji:

- dopisanie dłuższej opcji do `<select>` albo zmiana `cols` nie zmieniały szerokości pola, bo układ zakładał, że pole ma stały rozmiar. Wyjątek usunięty;
- zmiana `size` nie docierała do układu wcale;
- obraz bez podanej szerokości zostawał po wczytaniu z szerokością 0;
- element `position: absolute` po usunięciu `top` lub `left` nie wracał na miejsce z przepływu.

Testy CSS: 9 naprawionych, 0 zepsutych (76,3 → 76,4%). Pełny zestaw był potrzebny: tabele ze wspólnymi krawędziami panikowały, a testy jednostkowe i strony tego nie pokazały.

Różnice na Wikipedii (do 0,6 px, do wczytania reszty strony) są zamierzone: obraz o proporcjach bliższych niż 2% od zapowiedzianych nie przesuwa treści.

## 81. Zagnieżdżone flexy kosztowały wykładniczo

Profil Speedometera pokazał, że pełny układ strony z 1,5 tys. pudełek trwa do 100 ms. Licznik wyjaśnił dlaczego: na `NewsSite-Nuxt` 198 779 ułożeń, z czego **95% to dokładne powtórki**. Jeden obrazek układaliśmy 900 razy.

Flex i siatka układają dziecko najpierw na próbę, a potem ostatecznie, więc koszt podwaja się z każdym poziomem. To znana pułapka, w którą wpadły też inne przeglądarki. Powtórzyliśmy cudzy błąd, stąd nowa zasada w `AGENTS.md`.

**Rozwiązanie:** próba pyta tylko o wysokość i linię bazową, a te dla tych samych wymiarów pamiętamy. Ostateczny układ odpada, gdy wnętrze jest już ułożone dla tych wymiarów. Pamięć żyje tylko przez jeden układ strony. Nie działa tam, gdzie wynik zależy od czegoś więcej: w kolumnach, piśmie pionowym, komórkach tabel i nad podsiatkami.

| Instrukcje | przed | po |
|---|---:|---:|
| `NewsSite-Nuxt` | 12 342 mln | 7 020 mln (−43%) |
| `NewsSite-Next` | 11 980 mln | 7 239 mln (−40%) |
| zapisany GitHub | 12 735 mln | 9 932 mln (−22%) |

Szczyt pamięci bez istotnej zmiany (GitHub 76,7 → 77,1 MB).

**Pierwsza wersja była o 44% wolniejsza** na GitHubie. Wyłączała się na każdej stronie z siatką, a wtedy układała elementy po próbie jeszcze raz.

**Sprawdzian:** każdy pełny układ policzony z pamięcią i bez niej, 26 375 porównań na testach CSS, żywych stronach i Speedometerze, bez ani jednej różnicy. Test `glebokie_zagniezdzenie` układa 40 poziomów i bez pamięci by się nie skończył.

## 82. User data on disk without a slower start

Cookies, history and bookmarks are plain text files, read only when something first needs them: cookies by the first network request, history by the first keystroke in the address bar. Other browsers put this in SQLite. We don't need a database here: history is appended line by line, and everything else is replaced through a temporary file and a rename.

An empty window without a screen, `--release`, median of 9 runs (memory), best of 15 (instructions):

| | main | with user data | with 10,000 pages and 3,000 cookies |
|---|---:|---:|---:|
| instructions until the first frame | 34 M | 34 M | 34 M |
| private memory | 6,236 KB | 6,240 KB | 6,240 KB |
| all memory (PSS) | 14,935 KB | 15,486 KB | 15,610 KB |
| program size | 24.28 MB | 24.89 MB | |

**The cost:** about 0.55 MB more memory in an empty window (+3.7%) and 0.61 MB more on disk (+2.5%). All of the memory is program code mapped from the file.

Downloads go straight to disk. A 40 MB file raised memory from 16.6 to 18.3 MB, not by 40.

**Found on the way:** cross-site frames were getting cookies. The check asked for the pages above the frame, but the parent was busy at that moment and the list came back empty, which meant "no third party". A frame now remembers its ancestors from the moment it is created. The new test failed before the fix.

**First versions that were wrong:**

- one invalid byte in the cookie file dropped every cookie from memory. Now only the damaged line is lost;
- deleting history waited up to 5 seconds for the next save, so a crash could bring it back. It now starts at once;
- typing a full path in the file picker and pressing Enter sent the file straight away. A page could open the picker while someone was typing and get a file they never meant to give. Enter now only points at the file, and choosing it takes a second one.

## 83. Crashes, touchpad scrolling and a window without a title bar

The user reported three things about a real window: it crashes, scrolling is slow, and the title bar is in the way.

**Two crashes, both ours.** An error with no name and no message made two functions describe it by asking each other, until the stack ran out. The other one was worse: the layout memory from entry 81 broke the live GitHub home page every time. The saved copy of that page, on which we had measured everything, never showed it. When a replaced fragment sits at the end of the box table and the new one is smaller, the parent pointed for a moment at a box that no longer existed, and with a subgrid on the page layout looked for parents at exactly that moment. The full WPT run hadn't caught either crash.

What we change: live pages are part of the check before a build goes out, not only saved ones. A panic now closes only the page that caused it. Running out of stack can't be caught, so it still ends the program.

**Touchpad.** We moved the page by exactly as much as the system reported. GTK multiplies that by 2.5 and Firefox by about 4. Ours goes from 2 for slow, precise movement to 4 for fast. Rolling after the fingers lift needed no second mechanism: it follows the same curve as our smooth wheel scrolling (the remaining distance shrinks exponentially), only 8 times slower. Speed comes from the last 80 ms, and reports that a slow frame delivered all at once count as spaced out, or the page would shoot off.

**Window.** The tabs and the address bar are the title bar. The address field drags the window as well: a press that moves carries the window, one that doesn't starts typing. winit's default frame and the libraries it brought are gone (88 lines of `Cargo.lock`). The price is a window without a shadow or rounded corners; a one-pixel line separates it from what is underneath.

We tested the real window on a hidden desktop (`mutter --headless`) with simulated input: rolling took 77 and 124 frames in two runs and then no frames at all, and moving, resizing, maximizing and closing from the corner of the screen all worked.

## 84. Układ CSS: jeden model, a nie osobna ścieżka na właściwość

Zadanie: testy css/ z WPT, które przechodzą Chrome i Firefox, a my nie. Punkt wyjścia: `main` z punktu 78.

**Wynik (WPT, cały css/, te same 24 469 testów):** 76,7% → **87,2%**. Chrome 159 ma 86,9%, Firefox 162 81,2%. To wyniki tych przeglądarek z wpt.fyi, a nie z naszego komputera. Wciąż jest 1128 testów, które przechodzą obie, a my nie, i 3347, które przechodzimy my, a nie przechodzi co najmniej jedna z nich.

**Zmieniliśmy przy tym regułę liczenia.** Test zgodny z wzorcem, ale jednolity, był dotąd „pusty” i nie liczył się. Teraz pusty jest tylko obraz cały biały, a i on się liczy, gdy wzorcem jest `blank.html`. Zmiana dodaje 83 testy również `main` (76,3% → 76,7%), więc obie liczby wyżej są liczone tak samo.

Co się sprawdziło:

- **`shape-outside`** zamienia kształt, gradient albo obraz na jeden kontur z odcinków. Wiersz pyta tylko o ten kontur, więc pudełka, wielokąty i obrazy z przezroczystością idą jedną drogą, także w piśmie pionowym.
- **Kotwice**: elementy zakotwiczone czekają w kolejce, aż kotwica ma swoje miejsce. Przy przewijaniu przesuwa się gotowy element, bez układania. Wyjątek: gdy leży w innym przewijanym obszarze niż kotwica, układa się cała strona.
- **`::first-line`** to podmiana stylu dla jednego wiersza przy łamaniu, a nie osobne pudełko.
- **`line-clamp`** układa treść dwa razy: pierwszy raz liczy wiersze, drugi raz zna już miejsce ucięcia.
- **Linie w odstępach** (css-gaps) dla siatki, flexa i kolumn rysuje jeden moduł z listy odstępów. 91,1%, a Chrome ma 61,6%.
- **Kontener flex w kolumnie** pamięta, z jaką wysokością był mierzony. Gdy układ wypada tak samo, drugi przebieg odpada.
- **`attr()` z rodzajem i `sibling-index()`** podstawiają się jak `var()`, na poziomie tekstu. Taki element nie dzieli stylu z innymi, bo dwa takie same mogą wyglądać różnie.
- **`currentColor` w wyrażeniach** dziedziczy się nierozwiązany. Styl trzyma numer zapisanego wyrażenia, więc sam kolor w stylu nie urósł.
- **Obraz ramki**: rozciągnięte wycinki mieszały na brzegach kolory sąsiadów. Próbkowanie nie wychodzi teraz poza wycinek. Naprawiło to 19 testów naraz.
- **XHTML** czytamy parserem XML także w testach. Część dawnych porażek CSS2 to były błędy odczytu strony, a nie układu.

Co się nie sprawdziło:

- **Zaokrąglanie początku tekstu do pełnego piksela**: +14 testów i −375. Wycofane.
- **Sklejanie sąsiednich kawałków linii w odstępach** w jedną dłuższą: wynik był gorszy. Wycofane.

**Testy WPT nie wystarczą.** Kiedy pozycjonowane elementy śródliniowe dostały własne miejsce w kolejności malowania, zniknęli ich pozycjonowani potomkowie, jeśli element miał też `z-index`, `opacity` albo `isolation`. Tak zbudowana jest niejedna rozwijana lista w menu. Liczba przechodzących testów nawet nie drgnęła, bo brakowało ich i w teście, i we wzorcu. Błąd wyszedł przy oglądaniu obrazu innego testu. Teraz pilnuje go `crates/render/tests/obraz.rs`.

**WPT does not see everything either.** Comparing element rectangles with Chromium on about 40 live pages found bugs that no test covers: `flex-shrink` weighed the padding too, icon fonts lost their mandatory ligatures (`rlig`), block-level controls did not wrap their content, and floats dropped to the next row over differences below 1/64 px. react.dev went from 60.7% to 95.0% of elements in place, wp.pl from 83.5% to 98.8%.

**Trial layouts (section 81) and the new features.** The memo key also holds what a parent passes besides sizes: an indefinite height, being inside a cell, being inside a shrink-to-fit container, and an item measured without its own `height`. The result also remembers whether a percentage height went unanswered. Each recalled result was compared with a fresh layout: 39,360 in the CSS tests and 324,750 on 46 saved pages, no differences. One case is still exponential: grids nested in grids with `align-items: last baseline` on every level, because it needs finished content twice.

**Boxes from a failed partial layout** left their gap lines under numbers that new boxes then received. `Tree::forget` now clears everything stored about a box in one place.

**Cost** (release build, `tools/licznik.py -n 5`, saved pages without scripts from the network, `main` → branch):

| Page | Instructions | Peak memory |
|---|---:|---:|
| blank | 30 → 30 M | 20.0 → 20.9 MB |
| Hacker News | 110 → 116 M (+5%) | 22.2 → 22.7 MB |
| MDN | 296 → 318 M (+7%) | 28.8 → 30.2 MB |
| Wikipedia | 875 → 929 M (+6%) | 43.0 → 44.6 MB |
| GitHub | 1348 → 1394 M (+3%) | 47.3 → 48.5 MB |
| The Guardian | 2093 → 2023 M (−3%) | 47.8 → 49.9 MB |
| onet.pl | 1336 → 1401 M (+5%) | 66.4 → 67.6 MB |

The program file grew from 24.3 to 25.3 MB. So this is a real price: up to 7% more work and 0.5–2.1 MB per page.

## 85. SVG filters, masks and clipping on HTML elements, and filters with a bounded cost

`filter: url(#id)`, `<mask>` and `<clipPath>` now work on ordinary elements, and `backdrop-filter` works inside transformed groups. All of it runs on the existing rasterizer, with no new dependencies. A page keeps its SVG builder alive while the display list is built, so a filter from the document becomes a short program of steps on 16-bit pixels.

| WPT, image tests | before | after | Chrome 159 | Firefox 162 |
|---|---:|---:|---:|---:|
| `css/filter-effects` | 57.2% | **90.2%** | 91.0% | 82.4% |
| `css/css-masking` | 71.8% | **87.1%** | 88.8% | 89.7% |
| all of `css/` | 87.2% | **88.1%** | 86.9% | 81.2% |

233 tests gained, 1 lost: `reference-filter-geometry-004`. Chrome and Firefox fail it too, and it contradicts `filter-region-*-child`, which both pass. Script tests in the two sections: 6307 → 6752 of 9424, no file got worse.

**Tests that passed by comparing nothing with nothing.** `getComputedStyle` used to return an empty string for most `clip-path` values, so the interpolation tests compared two empty strings and passed. Once section 84 taught it the real value, 275 of them failed. The bugs had been there all along: radii below zero, `circle(farthest-side)` that slid instead of switching, and `animation-composition: add` that replaced a figure instead of adding to it. Fixing them brought back 233.

**A page could take gigabytes with one line of CSS.** The image being filtered reaches three radii beyond the window, and nothing limited it. `blur(5000px)` on a 9000 px element, which worked this way before SVG filters too:

| 1280 × 800 | before | after |
|---|---:|---:|
| `blur(5000px)` | 7361 MB, 516 G instructions | 44 MB, 2.8 G |
| `drop-shadow(0 0 3000px)` | 4160 MB, 214 G | 60 MB, 2.9 G |
| SVG blur, offset and dilation by 3000 | 1637 MB, 82 G | 107 MB, 4.2 G |
| 6 nested `blur(900px)` | killed at the 12 GB limit | 123 MB, 33 G |
| 64 × 64 convolution of the whole window | 47 MB, 493 G | 19 MB, 8.6 G |

(The two SVG rows compare with the first version of this work, because `main` skipped SVG filters.)

**Solution:** one filtered image may have at most four windows of pixels, fewer when the filter has many steps or a big kernel. A bigger one is drawn on a coarser grid and stretched, using the path that already existed for rotated groups. The radius stays right. The grid starts at the corner of the element, so scrolling doesn't make it shimmer.

**The price:** when a filter leaves sharp content, e.g. a shadow with a radius of hundreds of pixels under a window-sized element, that content gets softer.

**Two mistakes on the way:**

- The limit first applied to perspective too, and two 3D tests went blurry: the near end of a plane is big on the screen even when the whole plane is huge. Groups in perspective have a separate fixed limit (32 million pixels, about 130 MB in the test).
- The filter's reach was capped in pixels of the grid, so a coarser grid asked for relatively more. Memory stayed at 1.1 GB until the cap went away.

**Cost of ordinary pages:** images of MDN, Wikipedia and Hacker News are identical to the byte, instructions within the noise (0% on MDN and Hacker News, ±5% on Wikipedia between runs of the same program). `blur(200px)` +6%, `backdrop-filter: blur(20px)` +7%. Allocated memory +4 KB; peak memory up to 0.7 MB higher, because more of the program file is mapped. The program grew by 0.42 MB (1.7%).

**Still limited per element, not per page:** a hundred big filters still add up.

## 86. A short loop for simple JavaScript operations

One empty function call cost 607 processor instructions, and a simple operation such as an addition about 40. Stepping through one turn of a loop instruction by instruction (`gdb`, `stepi`, `addr2line`) showed why: the main loop handles over 150 operations, so the compiler keeps its state in memory and reloads it every time.

**What we did.** Simple operations moved to a loop of their own (`sprint.rs`) that holds only what can't throw: numbers, comparisons, jumps, remembered properties, array elements, creating objects and closures, and plain calls and returns. The main loop keeps the rare variants and no longer repeats the simple ones. A short function called from Rust, such as a `sort` comparator, never enters the main loop at all. Loop conditions moved to the end of the loop.

| Instructions, millions | before | after |
|---|---:|---:|
| 30 million turns of a loop | 12,722 | 9,092 |
| `fib(32)` | 5,747 | 4,013 |
| 3 million empty calls in a loop | 2,607 | 1,779 |
| `sort` with a comparator | 5,000 | 4,053 |
| closures and destructuring | 7,554 | 7,899 |

Our microbenchmarks went from 821 to 754 ms. The first version, with no calls or loop starts in the short loop, was a loss: `fib` got 8% slower, because leaving and entering it cost more than it saved. Closures and destructuring are still 5% worse.

**Speedometer 3.1 hardly noticed:** 0 to 4% fewer instructions in the six suites we counted. Real applications spend their time elsewhere, in the DOM, styles and layout, so that is where to look next. The run times suggested a suite 48% slower and others 18% faster. It was the computer heating up; instruction counts don't have this problem.

test262: the same 215 failures as before, none new, also when collecting memory at every opportunity.

## 87. The interface: one address field, tabs like the lion's locks

**One field in two places.** On an empty tab the address field itself moves under the lion on the start page. Chrome and Firefox draw a second, fake field there and pass the typing on; we have one field with one logic, so there is nothing to keep in step.

**One rule of looks.** Whatever is current is a solid dark pill: the active tab, the chosen suggestion, the open section. Red marks only what is alive, such as the caret or loading. Errors use a darker red, a warning sign and words, so they never depend on colour alone. Small text has a contrast of at least 4.5, apart from disabled buttons.

**Dark mode** follows the system, for the interface and for pages that ask (`prefers-color-scheme`). GitHub and MDN turn dark by themselves. We read the setting at start and when the window gets focus. A change made while the window keeps focus waits for the next focus: listening to the system bus would need a dependency or a thread.

**Menus press shortcuts.** A menu item presses its keyboard shortcut instead of having code of its own, so the shortcut it shows is always the one that works.

| `--profile pomiar`, 1280×860 | before | after |
|---|---:|---:|
| Start, instructions, millions | 26 | 34 |
| Start and two small pages, instructions, millions | 124 | 137 |
| Memory after start (PSS), MB | 20.4 | 20.3 |
| Peak memory at start, MB | 23.5 | 23.4 |
| Program, KB | 26,258 | 26,493 |

**The start got 8 million instructions more expensive.** That is the price of the lion. It was 13 million at first: every lock went through a mask pixel by pixel, and a fast path for whole rows won back 5 million with an identical picture.

**What did not work:**

- Site icons in the bar stayed blank, because interface pages load nothing. Wrapping them in SVG did not help. A page without a loader now decodes the pictures it carries in its own HTML.
- Smooth zooming lays the page out again at every step, so it moves in steps of 5% instead of following the fingers exactly. Scaling the finished picture during the gesture would be smoother and is not done.
- The window has square corners. Round ones need transparency, which `softbuffer` does not give us.

The release build grew from 25,777 to 26,007 KB. The WPT CSS set (24,466 tests) shows no test fixed and none broken against `main`.

## 88. A cheaper start, painting features and colours written into the finished list

**The start.** The lion on the start page had made it 8 million instructions more expensive. Two changes helped every page, with no special case for the logo:

- **Masks work on eight pixels at a time.** Whole groups that are empty or solid skip the arithmetic, and the rest is a loop the compiler turns into vector instructions.
- **Font directories are found without an XML parser.** `fontdb` read 40 fontconfig files into documents to find two kinds of elements. That was a sixth of the whole start. Two dependencies are gone (`fontconfig-parser`, `roxmltree`).

| Release build, empty start, 1280×860 | before | after |
|---|---:|---:|
| Instructions, millions | 32.2 | 22.2 |
| Peak memory, MB | 23.7–24.0 | 23.8–23.9 |
| Program, KB | 26,007 | 26,443 |

The start picture is identical pixel for pixel. The program grew by 1.7%: that is the price of the new features below.

**New colours go into the finished display list.** A colour change used to build the whole list again. Now every item that takes its colour from a box remembers which one. The number fits in padding, so the item did not grow. When only colours change, one pass over the list replaces them. Outside groups the list is also divided into parts of up to 64 items, and only the parts that changed are prepared for painting again. A changed icon replaces its drawing the same way.

| Instructions per frame, 1280×800, 300 paragraphs, `examples/ruch` | before | after |
|---|---:|---:|
| smooth change of background colour, millions | 7.7 | 0.40 |
| smooth change of text colour, millions | 7.7 | 0.40 |
| a script switches a class with other colours, millions | 18.8 | 14.8 |

In the last row nearly all of the rest is painting the whole window: without a running animation we don't keep the previous frame to compare with.

The list is still built again when a colour reaches further than its box: `currentColor` in gradients, shadows and outlines, tables with shared borders, `::first-line`, list markers, native controls, and a part that was transparent and appears. A test compares 100 class changes with a list built from scratch. The full WPT run found what that test had missed: a change inside `<clipPath>`, `<mask>` or `<filter>` leaves no trace in any box, so eight tests kept an old picture. A list that refers to such an element is now always built again.

**New in CSS:** COLR version 1 fonts, `font-palette`, `font-size-adjust`, font alternates, `@font-face` ordered by layers, `transform-box`, `object-view-box`, `zoom`, `offset-path` (without `url()`), `mask-border` with its old name `-webkit-mask-box-image`, and about 50 more properties in `getComputedStyle`. WPT has almost no picture tests for motion paths and `mask-border`, so those were compared with Chrome on our own pages.

| WPT, picture tests, % | before | after | Chrome | Firefox |
|---|---:|---:|---:|---:|
| `css-fonts` | 65.6 | 76.4 | 84.4 | 86.9 |
| `css-images` | 81.7 | 88.3 | 79.5 | 86.1 |
| `css-transforms` | 91.7 | 96.4 | 99.0 | 98.7 |
| `css-masking` | 87.1 | 88.8 | 88.8 | 89.7 |
| all of CSS (24,466 tests) | 88.1 | 88.6 | 86.9 | 81.2 |

122 tests more pass. One is lost: `font-palette-mix.html` used to pass because neither the test nor its reference had its colours. `palette-mix()` is missing.

**What did not work:**

- **`initial-letter` without layout.** Parsing alone would make `@supports (initial-letter: 2)` true, and pages use that to switch off their own floated letter. A half-supported property is worse than none, so nothing was added. It needs `crates/layout`.
- **`object-view-box` as clipping.** The first version cut the picture to the chosen part. The rest of the picture has to stay visible when the box has different proportions.

**Missing:** `corner-shape` and `border-shape` (almost all of the failures in `css-borders`), `offset-path: url()`, `zoom` inside frames and in the lengths of SVG filters.

## 89. Text and layout: own line breaking, words without spaces, drop caps and alignment of blocks

Share of passed reference tests from WPT, the same list for all three browsers. The numbers of Chrome 159 and Firefox 162 come from wpt.fyi.

| | before | after | Chrome | Firefox |
|---|---:|---:|---:|---:|
| All of CSS, 24,466 tests | 88.1% | 89.4% | 86.9% | 81.2% |
| `css-text` | 68.5% | 80.8% | 80.4% | 75.6% |
| `css-inline` | 50.0% | 66.8% | 85.2% | 58.2% |
| `css-align` | 69.0% | 88.1% | 95.2% | 77.4% |
| `css-position` | 84.7% | 92.5% | 98.9% | 78.0% |
| `css-pseudo` | 57.7% | 62.6% | 90.0% | 70.1% |
| `css-sizing` | 82.4% | 84.5% | 89.6% | 79.0% |

**Line breaking** follows UAX #14 with our own rules, hyphenation uses patterns, and Thai, Lao, Khmer and Burmese are divided into words with dictionaries. The dictionaries keep a full word every 16 entries and only the differences between them: about 0.87 MB in memory instead of 2.3 MB. They are read only when a page has such letters.

**A drop cap is a float.** `initial-letter` has no layout mode of its own. The first letter becomes a float whose content is the ink of its glyphs, as measured in Chromium. Its size comes from the height of capitals. Only three small rules are special: letters clear each other, a raised letter lowers the first line, and the indent moves the letter.

**`justify-self` and `justify-items` align blocks**, because Chrome 159 does it in ordinary block layout. A block with its own scrolling gives an `inline-block` its bottom margin as the baseline.

**Nested grids with `align-items: last baseline`** took exponential time. 14 levels fell from 1,238 to 17 million instructions, because the last baseline is remembered with the size.

| `--profile pomiar`, instructions in millions | before | after |
|---|---:|---:|
| Hacker News | 92 | 93 |
| MDN | 268 | 268 |
| Wikipedia, "Poland" | 1,817 | 1,864 |
| HTML specification in one page | 51,955 | 52,657 |

**What got worse.** Wikipedia needs 2.6% more instructions and 2.5 MB more memory. Most of the instructions go to the dictionaries, for 275 letters in the list of languages: without those letters the difference is 0.6%. The specification needs 1.4% more instructions and 8 to 12 MB more on top of about 805 MB. The program built with `--profile pomiar` grew from 26,493 to 27,789 KB, mostly by the dictionaries and patterns. The release build with sections 88 and 89 together has 27,817 KB, against 26,443 KB with section 88 alone.

The tables come from before the merge with section 88. Together they pass 89.8% of all CSS tests.

**What did not work:**

- A word graph (DAWG) instead of the lists of words halves the memory, but its files are 1.5 times larger.
- "Nothing joins across a space" as a shortcut for shaping: fonts do kern the space with a letter such as T. The pair is measured now, once for each style.
- The first version cost 5% on the specification. The line breaker went through every letter inside a word, kerning with the space was measured at every word, and each list item copied the rare part of its style.
- 18 tests are newly broken. Most of them passed only because missing glyphs were invisible, and now they are boxes. Nine are counter styles in Chinese, Japanese and Korean, where the counters themselves are wrong for very large values.

**What is left:** `::selection` and `::highlight` (about 70 tests in `css-pseudo`), drop caps in vertical text and next to ruby, `text-box-trim` in columns, `baseline-shift` and `alignment-baseline`.

## 90. Pages with scripts: files ordered early, known styles kept while the page grows

Live sites, `tools/milestones.py`, 5 runs of each browser in turns, an empty cache every time, medians in milliseconds. "Before" is `main` without this section. Both are built with `--profile pomiar`. The computer was shared (load average 4 to 8), so differences under about 15% mean nothing.

| | first picture: before | after | Chromium | `load`: before | after | Chromium |
|---|---:|---:|---:|---:|---:|---:|
| GitHub | 1264 | 783 | 760 | 1844 | 1788 | 1349 |
| Wikipedia, "Polska" | 745 | 684 | 604 | 3332 | 3146 | 1223 |
| MDN | 404 | 243 | 460 | 1655 | 1306 | 536 |
| Hacker News | 649 (no styles yet) | 833 | 1004 | 1034 | 1016 | 1129 |
| BBC | 306 | 285 | 280 | 1204 | 1059 | 800 |

The first picture comes clearly sooner on GitHub and MDN. `load` is better only on MDN, and there the runs differ by a factor of three. **Chromium still reaches `load` sooner everywhere except on Hacker News, on Wikipedia 2.6 times sooner.**

**What changed:**

- **Files are ordered while the HTML is still arriving**, by a scanner on the downloading thread. Sheets go before scripts. Images with `loading=lazy` start when the window is 1250 pixels away.
- **The first picture comes before further scripts**, but only once the sheets are there.
- **The parser says what it added**, and known styles stay between layouts. A new sheet, a class on `<body>` or a moved element restyles only what a selector can reach.
- **`RUSTAFARI_TRACE=1`** prints a timeline of loading.

**An oracle found the bugs.** A test makes random changes and compares remembered styles and positions with ones computed from scratch. The full layout after parsing used to hide mistakes in partial updates: transforms and containing blocks, columns, renamed slots, `dir=auto`, `:nth-child(of :has())`, boxes split by blocks inside inline elements. They are fixed.

**Three mistakes of our own that looked like something else:**

- GitHub's first picture at 322 ms was a page without styles. The list of sheets was out of date when the window asked about it. `main` had the same fault on Hacker News, which is why its number there looks better.
- The fix for that could put the page to sleep just before `load`, until something else woke it. The results of WPT did not change, only about 55 tests took 5 seconds each. Look at the times, not only at the results.
- It also made the window draw frames with nothing new while the sheets were on their way. Hacker News took twice the processor time. Only measuring processor time showed it.

| Costs | before | after |
|---|---:|---:|
| Program, release, KB | 27,817 | 28,129 |
| Peak memory, MB: GitHub | 131 | 128 |
| Wikipedia | 132 | 124 |
| MDN | 81 | 82 |
| BBC (one series of 4) | 126 | 136 |
| Processor time until quiet, s: GitHub | 3.6 | 2.9 |
| Hacker News | 0.11 | 0.10 |
| BBC, with 7 more seconds | 9.2 | 8.9 |

**What got worse:** the program is 1.1% larger, and BBC peaks about 10 MB higher. Lazy images far down the page appear a moment after a quick scroll instead of being there already.

**What did not work:**

- Letting the parser finish before the first picture changed nothing.
- Failed partial layouts looked like the cost of Wikipedia. They take about 10 ms each; the full layouts after them are the cost.

**What is left**, in order of cost:

1. **Wikipedia lays out all 90,000 pixels seven or eight times before `load`**: about 2.0 of 2.7 seconds. Each time the flow takes about 100 ms and the display list 29 ms, because a partial layout gives up when a size changes. Reusing unchanged subtrees is the largest gain available.
2. Restyling `<body>` can build a whole tree and throw it away: 160 ms once on Wikipedia.
3. A script that asks about positions gets a new display list too, which it does not need: about 35 ms on Wikipedia.
4. BBC spends seconds in single tasks of scripts, from 0.6 to 1.3 s each.

## 91. JavaScript: objects without an allocation, faster built-ins, JetStream 3, and what a JIT would bring

Measured with other programs running, so instructions count more than times. Node is version 24.12; "no JIT" means `--jitless`, which is V8's interpreter alone. Before = `267e8b8`.

| Microbenchmarks, `--profile pomiar` | before | after | V8, no JIT | V8 with JIT |
|---|---:|---:|---:|---:|
| Sum, millions of instructions | 34,168 | 25,185 | 22,119 | |
| Sum, ms (best of 5) | 1,022 | 721 | 589 | 138 |
| loop and integers, ms | 120.9 | 64.5 | 87.8 | 3.5 |
| new objects | 83.8 | 39.9 | 39.8 | 6.8 |
| arrays | 70.7 | 50.0 | 28.9 | 13.7 |
| sorting | 112.6 | 72.0 | 62.7 | 33.7 |
| Map and Set | 67.4 | 50.8 | 29.2 | 16.9 |
| JSON | 53.0 | 28.4 | 20.5 | 20.4 |
| closures and destructuring | 196.1 | 117.8 | 126.7 | 2.7 |
| `Float64Array` | 111.8 | 90.2 | 52.4 | 1.1 |
| fields and methods of a class | 63.5 | 66.5 | 44.0 | 2.6 |
| joining strings | 46.4 | 51.1 | 23.4 | 15.4 |

**What helped:**

- One or two fields, and one or two captured variables, lie in the entry of the object or environment itself (`Slots`). Only from the third is there a vector.
- Free places on the heap are found from the bitmap of the last collection, so there is no list of them.
- The fast loop calls native functions and constructors itself, and has instructions with a small constant in place of a register.
- Callbacks of `map`, `sort` and the like cost less to enter. `JSON`, iteration, `for-in`, spread and turning numbers into text have paths of their own for unchanged built-ins.
- A regular expression first searches for a text that every match must contain, and looks at the next character before it stores a place to return to. One pattern from Octane fell from 723 to 63 ms.

| Peak memory of 500,000 pieces, MB | before | after | V8, no JIT | V8 with JIT |
|---|---:|---:|---:|---:|
| objects with 2 fields | 55.7 | 39.9 | 87.0 | 97.0 |
| objects with 3 fields | 55.6 | 55.8 | 93.1 | 100.8 |
| closures | 67.7 | 56.3 | 129.3 | 139.4 |
| short strings | 33.5 | 26.9 | 74.6 | 84.6 |
| promises | 63.1 | 62.4 | 90.9 | 100.4 |
| empty script | 6.8 | 6.8 | 38.2 | 42.7 |

**Live pages**, `--shot`, release builds of `main` and of this work in turns, median of 3. The content of the last three changes between loads, so only a trend can be read from them:

| | instructions, millions | memory, MB |
|---|---:|---:|
| wikipedia.org (no scripts) | 766 → 764 | 48.3 → 48.5 |
| github.com/rust-lang/rust | 7,631 → 7,371 | 100.7 → 100.7 |
| react.dev | 3,216 → 2,898 | 65.7 → 68.9 |
| onet.pl | 21,395 → 16,187 | 220.8 → 195.8 |
| youtube.com | 53,846 → 48,529 | 172.5 → 157.9 |
| bbc.com | 19,299 → 16,101 | 118.9 → 119.2 |

**Speedometer 3.1 almost didn't move:** 0.6% fewer instructions, and the same score within noise. Most of its time goes to style, layout and built-in functions; the interpreter itself takes about 21%.

**test262:** 44,304 → 44,496 passed, 215 → 49 failed, 9,566 skipped. 46 of the 49 are in `intl402`: words and formats of languages we have no data for, and calendars other than Gregorian. Rules of language tags, digits and regions come from CLDR in a 19 KB table.

**JetStream 3, for the first time.** The shell version runs all 62 tests written in JavaScript; the tests with WebAssembly can't run. It revealed a slow `^`, copying of long strings by `slice`, missing old properties of `RegExp`, and an error in `super()` next to `eval`. Our score here is a geometric mean for 5 iterations of each test, the three engines in turns, so it is not comparable with published scores:

| 62 tests | ours | V8, no JIT | V8 with JIT |
|---|---:|---:|---:|
| score, higher is better | 21.2 | 31.7 | 117.3 |
| peak memory, geometric mean, MB | 30.7 | 92.6 | 109.1 |

We use less memory than V8 in all 62. We are faster than its interpreter in the numeric tests (`crypto` 2.4 times, `stanford-crypto-aes` 1.7, `navier-stokes` 1.5), and slowest against it in `doxbee-promise` (4.5 times), `WSL` (3.4), `cdjs` (3.3), `bigint-noble` (2.9) and `OfflineAssembler` (2.4).

**Pauses of the collector are not solved.** With 1.2 million live objects the longest pause is about 50 ms, before and after (V8 without JIT: 43–77 ms in the same test). It grows with the live heap, because we mark everything at once. Three frames are lost there. Marking in steps is the next thing to try.

### What a JIT would bring and cost

Not built. V8 with and without its JIT shows how much there is to win; whether ours would win as much is not known.

| | gain from the JIT in V8 |
|---|---:|
| microbenchmarks | 4.3 times |
| JetStream 3, JavaScript tests | 3.7 times |
| of these: `raytrace`, `richards`, `mandreel` | 11, 19 and 30 times |
| of these: code that runs once (`octane-code-load`, `first-inspector-code-load`, `babylonjs-startup`) | 1.0, 0.6 and 0.9 |
| Speedometer 3.1 on our engine | at most 1.27 times, if the interpreter took no time at all |

| Priority | cost |
|---|---|
| Rendering quality | none directly. A page with heavy computation, such as a game, would run more smoothly |
| Memory | V8 takes 10–17 MB more with the JIT in the same tests (median 74.5 → 84.5 MB). That is about half of our whole peak in a typical JetStream test (18.9 MB) |
| Startup | an empty script: no difference in V8 (73 million instructions both ways). Code that runs once gets slower, up to 1.7 times |
| No `unsafe` | impossible to keep. Machine code needs memory that can be executed and a jump into it, and neither exists in safe Rust. A mistake in the generated code is a hole in security |
| Windows port | a second way of getting memory (`VirtualAlloc`, `VirtualProtect`), registration of frames for exceptions (`RtlAddFunctionTable`) and another calling convention. Not measured, known from the documentation of the system |
| Program size | not measured |

**Conclusion:** not now. On pages like those in Speedometer a JIT can give 1.27 times at the very most, and the interpreter still has 1.5 times to catch up with V8's interpreter in JetStream without any of these costs. A JIT is worth coming back to when pages with long computation matter more, and then as WebAssembly first: there the types are known in advance and the compiler can be simple. That last sentence is a guess, not a measurement.

**What got worse:**

- Joining strings needs 11% more instructions (1,556 → 1,720 million), and class methods are no faster in time. A read of a property costs about 10 instructions more, because fields can lie in two kinds of places.
- A new realm takes 5% more bytes (121 → 128 KB).
- The release program grew by 198 KB, from 27,817 to 28,015 KB.
- react.dev takes about 3 MB more; the runs differ by up to 5 MB.

**What did not work:**

- A stack of registers with a large constant size, to leave out range checks: clearing it made the start of a realm slower. It grows on demand now.
- Comparing JetStream scores from separate runs: with other programs working, ours fell from 21.3 to 15.7 with the same number of instructions. Only running the engines in turns for each test gives a stable ratio.

**What is left:** marking in steps, promises (6,700 instructions a cycle against about 2,000), arrays, `Map` and calls of getters, `Temporal`, WebAssembly.

## 92. Live pages next to Chromium: what readers would notice, marked text, and animations that cost a whole core

29 public pages (news, shops, forums, documentation, video, maps, an encyclopedia, government) were chosen and compared by eye with headless Chromium at 1280x800, also further down. Five of them refuse automated browsers and were skipped, two opened in neither browser. Differences were sorted by cause. No site has a rule of its own in the engine, nobody logged in and no consent dialog was accepted.

| Seen on | Cause in the engine | State |
|---|---|---|
| YouTube: only a skeleton | `document.all` missing; the page never learned when it was drawn; `cssText` lost rules | the home page looks like Chromium's; on a video's page the video doesn't play |
| Wykop, Spider's Web: no dialog | `super()` in a function whose arrow captured `this` | fixed |
| Onet: broken header | sheets with `media="print"` switched on by a script | fixed |
| Onet, WP, Gazeta: stuck under a dialog | a page with `overflow: hidden` couldn't be scrolled by scripts | fixed |
| Spider's Web: missing letters | a font has the letter only in parts | fixed, put together from the parts |
| Python docs: opened at the top | the fragment was looked for once, before scripts had finished | fixed, it is tried until the page has loaded or somebody scrolls |
| Wikipedia: a core busy all the time | one flag for the whole page | fixed, below |

| WPT, passed reference tests | before | after | Chrome | Firefox |
|---|---:|---:|---:|---:|
| All of CSS, 24,466 tests | 89.8% | 90.0% | 86.9% | 81.2% |
| `css-pseudo` | 62.6% | 72.6% | 90.0% | 70.1% |
| `css-counter-styles` | 89.6% | 93.1% | 64.3% | 61.9% |

**Marked text has one path.** The user's selection, `::selection`, `::highlight()` and `::target-text` are marks over the finished display list, so selecting costs no layout. `getSelection()` and the user's selection are now the same thing.

**One flag cost a whole core.** A changed transform or opacity is written into the finished list, but not when the page had columns or a third dimension *anywhere*. Wikipedia has columns in its references and one pulsating dot of 36 pixels, so 60 times a second the list of a page with tens of thousands of boxes was built from nothing. The flag now belongs to the group. Two maps of all boxes, made in every frame, went too.

| Wikipedia, "Polska", nobody touches it | before | after |
|---|---:|---:|
| Frames per second | 15 to 24 | 60 |
| Of one core | 97% | 8 to 10% |

**Counters in Chinese, Japanese and Korean** were right. The numbers were wrong: CSS integers went through `f32` and lost digits, which also made `z-index: 2147483646` and `2147483647` equal.

| `--profile pomiar`, instructions in millions | before | after |
|---|---:|---:|
| Hacker News | 118.2 | 119.2 |
| MDN | 280 | 286 |
| Wikipedia, "Polska" | 1,916 | 1,955 |
| Onet | 5,813 | 6,066 |

**What got worse:** 1 to 2% more instructions, 4% on Onet. Peak memory is the same except for Onet, 95 → 99 MB, and MDN, 32.6 → 33.4 MB. The program is 0.5% larger (28.70 → 28.85 MB, `--profile pomiar`). The causes of these costs were not looked for. 18 tests are newly broken. They passed only because highlights used to be invisible, in the test or in its reference: 11 need `caret-shape`, three `:visited`, which we deliberately never match, and four are single cases, such as a selection in uppercase text whose letters change in number.

**What did not work:** `wait` in `--drive` waits for quiet and ignores a number. A search field looked as if it had no suggestions, only because it had not been given its 400 ms. `watch SECONDS` lets time pass.

**What is left:** on the long Wikipedia article any change of layout builds the whole display list again, about 38 ms, and a child added to `<body>` costs 210 to 360 ms. Then typing in its search field drops to a few frames per second for some seconds. Web Workers (the map of OpenStreetMap), streams (the results of MDN's examples), `scroll-snap`, `caret-shape`, and shadows and underlines in `::highlight()` are missing.

## 93. Smoothness: painting only what changed, scrolling that moves the finished picture, zooming that stays sharp, and settings

Saved copies of Wikipedia ("Polska"), GitHub (rust-lang/rust) and BBC News, 1280×860, `--profile pomiar`, one computer shared with other work. Times moved by up to half between runs, so where a table has instructions, trust those. "Before" is commit b0b4dc0.

**Hover.** The page keeps the last picture and the list of what was painted, and compares it with the new one. Rules are found by the kind of state they look at (`:hover`, `:active`, `:focus`, form values, `:target`), so moving the mouse never touches a rule with `:focus`. An underline that appears is written into the finished display list.

| Two moves of the mouse, instructions in millions | before | after |
|---|---:|---:|
| Wikipedia, a link | 560 | 81 |
| GitHub, a button | 329 | 122 to 211 |
| GitHub, a row | 398 | 194 to 241 |
| BBC, a card | 484 | 0.3 to 24 |

The kept list costs 36 to 228 KB a page, the picture itself was kept already. PSS with the page open: Wikipedia 84.7 → 81.5 MB, GitHub 48.2 → 47.4, BBC 44.3 → 44.6.

**Scrolling.** The old picture is moved, and only the exposed strip and what doesn't move with the page (a sticky column, a header) are painted. A picture that arrives goes into the place the finished list keeps for it, instead of building the list again. The hover is worked out 80 ms after the page stops. Lazy images are ordered further ahead the faster the page moves.

| 200 frames, 120 px each: median / 95% / worst, ms | before | after | frames over 8 ms |
|---|---:|---:|---:|
| Wikipedia | 12.7 / 78 / 88 | 6.1 / 8.7 / 60 | 197 → 23 |
| GitHub | 2.3 / 13 / 18 | 1.0 / 8.1 / 9.3 | 20 → 11 |
| BBC | 10.6 / 46 / 80 | 2.7 / 15.9 / 47 | 101 → 51 |

No frame had a missing picture. At 400 px a frame BBC used to miss some in about 30 frames, and Wikipedia still has 96 of 200 frames over 8 ms (all 200 before).

**Zooming.** Others scale a bitmap during the gesture, which is blurred until the new layout comes, and then the text jumps, because it wraps elsewhere. Here the *finished layout* is painted at the new size from the letters themselves, so every frame is sharp. The new layout comes when the fingers pause for 250 ms or lift, and the word under the pointer stays at its height. It can still move sideways: the text wraps anew. A frame takes 11 to 18 ms on the three pages and 27 ms on The Guardian, so not every frame of a 60 Hz screen is met there. In a real window on a hidden desktop 40 movements of the fingers gave 41 frames (18 before), and none at rest. The layout after the gesture takes 70 to 390 ms.

**Settings** are one sheet over the page (Ctrl+,), drawn by the engine: colours, search engine, start page or the last tabs, zoom, downloads folder, deleting data. Every choice works at once. Deleting says what goes and what stays, and the way out comes first. Only choices that differ from the defaults are written to the file. Of the tabs that come back, only the one in front is fetched, the rest wait until somebody looks at them. The tabs belong to the first window, which holds a file lock: a second window would open every tab twice.

**Rounded window corners were not made.** `softbuffer` 0.4.8 gives Wayland buffers the format `Xrgb8888`, fixed in its code, so no pixel can be transparent. Mutter doesn't round windows without its own frame. Small transparent subsurfaces could add a shadow outside the window, but can't cut a corner out of an opaque one. What is left is our own presentation code for Wayland (shared memory, buffers, damage, scale), and a margin for the shadow in every buffer. That is a lot of code and some memory in every window for a decoration. The window keeps its one-pixel line. Worth another look when `softbuffer` offers transparency.

**What did not work:**

- Joining the changed places into as few rectangles as possible turned a sticky column and a strip into nearly the whole window. They are now cut into pieces that don't overlap. The first version of that alternately joined and cut the same two, for ever.
- The first version of the kept frame made GitHub's grey placeholders 20% more expensive (6,664 → 8,023 million instructions for 60 frames), because a `backdrop-filter` was worked out even outside the place being painted. Fixed: 5,395.
- The zoom button snapped to 100% within 3% also after the gesture, so a page at 103% looked unzoomed on the bar.
- The first setting ever changed could lose the tabs: the folder for the lock didn't exist yet, and a second window took the lock. A test failed once in four runs, and only under load.

**What got worse:** in a release build, against `main` with section 92, an empty start costs 24.3 → 24.6 million instructions, its peak memory is 24.6 → 24.7 to 24.8 MB, and the program grew 28.44 → 28.66 MB. That is the price of the code for all this.

**What is left:** the slow frames are those where the display list is built again, because a lazy picture has other proportions than its attributes said (about 38 ms on Wikipedia). BBC below 1280 px, so also when zoomed in, is laid out 4,675 px wide: the `fr` columns of a grid grow to the natural size of its pictures. It was so before this work. Nothing here was measured against Chrome or Firefox.

## 94. JavaScript: the garbage collector in steps, so that scripts stop for 4 ms and not for 57

`--profile pomiar`, one computer shared with other work (load 8 to 20). Pauses are therefore given in the thread's own CPU time, which the system counts in steps of about 1 ms. "Before" is `main` at cf3e1b3 for the two portals, Speedometer and the program size. The other numbers were taken earlier, on the code of section 92.

**Needless work first.** Every function noted the names of all scopes around it for `eval` and the debugger, and marking walked the whole chain again for each of them. On a YouTube video's page that was 422 million visits in one collection, and pauses of up to 655 ms. A scope now keeps the number of the collection that marked it: at most 75 ms, and 71 → 42 billion instructions for the page.

**Then steps.** Marking runs in steps between which the script goes on. The trap for others is the write barrier: one forgotten place in hundreds, and a living object is freed. Here the barrier sits in the only function that gives write access to an entry of the heap (`Arena::index_mut`), so no write to an object, string or scope can miss it. Only what compiled code remembers for itself is outside of the heap, and its few places tell the collector by themselves. A marked entry that is written to loses its mark and is looked at again. The collection ends when the roots and everything that changed fit in one step. Sweeping is lazy, also in steps.

| Consent dialog hidden by a local script, 10 screens scrolled, two runs each | before | after |
|---|---:|---:|
| wp.pl, longest stop | 57, 56 ms | 3.9, 4.0 ms |
| wp.pl, all stops together | 241, 308 ms | 168, 168 ms |
| gazeta.pl, longest stop | 31, 45 ms | 4.4, 3.0 ms |
| gazeta.pl, all stops together | 557, 611 ms | 592, 593 ms |
| gazeta.pl, stops over 16 ms by the clock | 21, 27 | 0, 0 |

On other pages the longest stop is 2.4 to 2.9 ms (Onet, BBC, YouTube, react.dev, measured when the computer was less busy). With the load at 13 the clock showed up to 8.5 ms on wp.pl, waiting for a core included.

| Cost, instructions in millions | before | after |
|---|---:|---:|
| Speedometer 3.1, one round (the score stays within its noise) | 58,266 | 58,521 (+0.4%) |
| Our microbenchmarks | 42,199 | 43,346 (+2.7%) |
| 1.2 million living objects, longest gap | 56 ms | 2.0 ms (node with a JIT: 55 ms) |
| the same, instructions | 8,105 | 9,853 (+21%) |

**Checked** by collecting in steps of every size at every possible moment, each time marking everything again at once and comparing. All of test262 ran that way: no living entry was missed, and one test more than usual ran out of time. To know that the check sees anything, the barrier and three of the notes for compiled code were removed one at a time: 40 to 1,780 tests noticed each.

**What did not work:**

- The first version emptied a `WeakMap` through the barrier at the very end of a collection. The map lost its own mark and was freed: `items.set is not a function` in the engine's CSSOM. The comparison didn't see it, because it ran *before* that point. It now runs after it, right before the first entry is freed.
- `WeakRef.deref()` noted its object for the rest of the job every time, also the same one a million times. The old collector walked that list once in a collection, the new one in every step, and counted it as living memory: 913 MB in a process of 54, so the page's script was stopped for its memory. It is a set now. The tests in `dom/ranges` that showed it need 43 → 25 MB.
- Small heaps reached the point at which marking stops waiting and does the rest at once: 9 ms on Onet. That point is now 16 MB of new memory at the earliest.

**What got worse:** the instructions above. Peak or final memory is 3% larger on wp.pl and gazeta.pl (117 → 121 and 141 → 146 MB) and in Speedometer (142 → 147 MB), because what dies during marking waits for the next collection. The program grew by 65 KB (0.2%).

**What is left:** wp.pl and gazeta.pl still stutter. Single jobs of their scripts take 0.6 to 3.8 s, and the collector was about 14% of that. Hidden classes are still swept at once, about 1 ms for 13 thousand of them. The estimate of living memory counts the contents of an array twice, so a page may hold about 256 MB in arrays instead of the 512 MB we meant.

## 95. The interface again: one line, where the active tab is the address

The first interface was rejected as brutalist: a 260 px lion over a black slab, black pills for every choice, raw addresses. Three directions were drawn in our own HTML with real pages under them, each with 0, 1, 5 and 25 tabs, light and dark.

| Direction | Height or width it takes | Why it stayed or went |
|---|---|---|
| One line: tabs, and the active one shows the site | 44 px always | **Chosen.** The page keeps 42 px more than before with several tabs, and nothing moves between one tab and five |
| Two quiet lines | 44 px, or 82 px with several tabs | Says the site twice and leaves a wide empty field in the middle |
| A column on the side | 220 px of width | Desktop pages laid out for 1280 px were cut off |

Safari's compact tabs were disliked because the address jumps about. Here tabs have equal widths while they fit. The address opens over the tab where it stood, without pushing the others. Only when tabs get narrow does the active one stay wider, so then switching does move some tabs.

**One set of tokens** at the top of `ui.rs`: surfaces, one transparent fill for hover and choice, two letter tones, corners of 8 and 14, letters of 12, 13 and 15. Red now means only that something is on its way.

**Stumbles found and fixed**

- Typing the start of a known site and pressing Enter searched for it. The rest of the name is now filled in and selected. Deleting removes it and it doesn't come back.
- A click was lost when the bar was built anew between press and release, as it is while a page loads. The press now remembers what it hit.
- Tab left the address field. Now it goes round the suggestions.
- Icons without names: a name and shortcut appear after half a second. A narrow tab shows its whole title.
- A download could only have its path copied. A click opens it, or shows it in its folder if its kind could run as a program.
- The link's address stayed on the screen after leaving the page and over open popups.
- Missing: "Paste and go", a bookmark item in the main menu, buttons for minimizing and maximizing on desktops that use them.
- Panels were 600 px tall for two rows.
- A reopened tab came back next to the current one. Now it returns to its old place.

**A crash in the engine, found by the way:** selecting text on a page without scripts that styles `::selection` ended in a panic. Fixed, with a test.

**Measured** (release builds, headless, 1280x860, the machine shared with other work). Every number is only the empty start or one local page:

| | Before | After |
|---|---|---|
| Empty start | 22.6 M instructions, 24.6 MB | 23.4 M, 24.4–24.8 MB |
| Program | 28,656,712 B | 28,661,512 B |

The start costs 0.8 M instructions (3.5%) more. The program is 4.8 KB larger. An empty tab still draws nothing at rest.

**What did not work:** two elements called `field` in the bar at once sent the typing to the wrong one. The first widths left the pointer over another tab's title after closing several tabs in a row, because the wider active tab slid under it.

**What is left:** bar buttons can't be reached with Tab, only by shortcuts. Dark site icons are hard to see on the dark bar. A reopened tab loses its history and its place on the page. A dragged tab jumps between places instead of following the hand. The window still has square corners.

## 96. The interface in use: tabs that hold still, a bar without a mouse, and what an hour of browsing found

**Crowded tabs.** The wide active tab of section 95 was dropped for narrow tabs. While each tab has at least 160 px, the active one is the address. Below that the address gets a fixed place before the tabs, and all tabs stay equally wide, so switching moves nothing and a second click in the same place hits the same tab. Under 72 px only icons are left. When 24 px each is still too much, the bar shows a part of the tabs and the wheel scrolls it. The price: the layout changes once, when the 160 px limit is crossed.

**Dragging.** The tab stays under the hand and the others glide aside. With `prefers-reduced-motion` they jump. Counted in the real window: no frames in 2 s at rest.

**Closed and saved tabs** keep their history and place on the page. After a restart up to 10 steps each way are kept.

**Site icons.** An icon is painted once on the bar's colour. If fewer than 20 of its 256 pixels stand out from it, it is shown with its lightness inverted and its hue kept. No disc behind the icons, and other icons are untouched.

**Keyboard.** Tab from the page goes to the buttons, the address and back to the page. Arrows move between buttons, Enter presses, Escape returns. The name of the button appears under it.

**Found by using it** in a real window on a hidden desktop: searching, results in background tabs, finding on a page, a PDF, a bookmark, coming back by part of a title, zoom, a form filled with the keyboard and not sent, gazeta.pl and wp.pl up to their consent windows.

- Background tabs opened from one page lined up in reverse.
- The first letters typed, or an address pasted, right after Ctrl+T were lost, because the field didn't exist before the first frame.
- The address of a link stayed on the screen after the link scrolled away.
- Redirect addresses crowded the suggestions, and a typed address without a title was suggested twice.
- Selected text was red, like an error. It is blue now.
- Date fields asked for `rrrr-mm-dd` and `gg:mm`. The hints are English now. The first attempt broke the calendar, because the code recognised it by the letter `r`; a test caught it.
- The crashed page promised that the other tabs were fine when there were none.

**Rounded borders.** Looking for the 0.8 M instructions that section 95 added to the start, removing one 1 px rounded border saved 5.6 M. Rows between round corners computed the coverage of every pixel inside the frame, where there is nothing to paint. Now that part is skipped. A page with six kinds of rounded borders gives identical files at scales 1, 1.5 and 2.

**Measured** (release builds, headless, 1280x860, 7 runs three times, the machine shared with other work):

| | Section 95 | Now |
|---|---|---|
| Empty start | 23.4 M instructions, 24.2–24.9 MB | 18.5 M, 24.6–24.9 MB |
| The page with rounded borders, 600x600 | 22.3 M | 17.5 M |
| Program | 28,661,512 B | 28,841,048 B |

The start is now below the 22.6 M from before the new interface. The program grew by 180 KB (0.6%). WPT CSS: 24,466 tests, 81.2% passed as before. `font-display-change.html` failed, as it does at random under load, and `opacity-animation-ending-correctly-001.html` failed in the full run but passed 6 times out of 6 alone.

**What is left:** the window has square corners. Bar buttons are reached as one group, so Tab doesn't stop at each of them. The Rust icon on the dark bar shows only its white R.

## 97. Layout that keeps what did not change

A page used to be laid out whole whenever a size changed: Wikipedia ("Polska", about 90,000 px high, 32,000 boxes) 7 or 8 times before `load`. Now a layout starts from the old tree. Boxes of elements that nobody touched stay where they are, with their finished lines. A box is laid out again only when its content, the room it gets or the floats around it differ. What only moved is shifted in the last pass. This is one mechanism: the separate partial layout and the in-place change of styles are gone (about 440 lines).

**Where others tripped.** [Chromium's LayoutNG](https://developer.chrome.com/docs/chromium/layoutng) came to be because a tree changed in place kept stale values, and results depended on what had been there before. Gecko had the same with dirty bits (bugs 1159042 and 1474771). So nothing here marks boxes as dirty. The key of a box is a hash of everything it was laid out for, and a test compares every result with a layout from nothing.

**Two prototypes were measured on Wikipedia.**

| | flow of one relayout | the rest of it |
|---|---:|---|
| before | 173 to 330 ms | 57 to 240 ms to build the boxes |
| A: build a whole new tree, take over the layout of equal parts | 1 to 59 ms | building stayed, and taking over cost 30 to 98 ms more |
| B: only changed elements get new boxes, behind the old ones in the same vector | 1 to 60 ms | 34 to 570 ms to build with styles, taking over under 0.01 ms outside the build |

B stayed. 71% of its building time is matching selectors, so the rest is a matter of styles. The times were taken under load.

**Against `main` (2a34ec1), `--profile pomiar`, live pages, median of 3:**

| | instructions, millions | peak memory, MB |
|---|---:|---:|
| Wikipedia | 16,147 → 13,191 | 125.8 → 132.4 |
| GitHub | 9,365 → 8,883 | 111.8 → 110.7 |
| MDN | 5,796 → 5,568 | 65.1 → 66.8 |
| HTML specification, saved, 2 layouts | 50,236 → 48,709 | 808 → 815 |
| HTML specification, saved, 3 layouts | 67,969 → 69,044 | 806 → 818 |

The specification is laid out 2 or 3 times depending on timing, and each row has only one or two runs. Memory at rest (PSS, median of 5): Wikipedia 112.9 → 108.3 MB, GitHub 107.4 → 106.9 MB.

**The `load` event, release builds, median of 5 (range), ms.** "Before" is cf3e1b3. The computer was busy with other work (load average 10 to 17), so compare only within a row.

| | before | after | Chromium |
|---|---:|---:|---:|
| Wikipedia | 5556 (5038-6046) | 4260 (1580-4522) | 1728 (1455-4151) |
| gazeta.pl | 6830 (4658-8867) | 5913 (2269-7673) | 1167 (1078-1505) |
| MDN | 1666 (848-1992) | 1581 (1165-1865) | 750 (555-1026) |
| wp.pl | 2182 (2074-2839) | 2132 (1935-2550) | 1586 (1189-2756) |
| GitHub | 3180 (1747-5673) | 3486 (1886-6515) | 2440 (1541-3198) |

Only Wikipedia is clearly better. The other differences are smaller than the spread. Chromium is still ahead on all five.

**wp.pl and gazeta.pl** with the consent dialog taken out by a script: until `load`, all layouts together took 4041 → 1715 ms and 3556 → 2543 ms (`pomiar`, median of 5, load average above 10, so roughly). After `load` nothing changed on wp.pl: 2888 → 2907 ms in about 55 relayouts. The flow itself takes 1 to 2 ms there. The rest is matching styles, up to 320 ms at once when a sheet arrives.

**Found on the way:**

- A least width of `fit-content` counted as `max-content`, so BBC News below 1280 px was 4,675 px wide. Now it has its columns.
- The parser says in which elements the page grew, instead of "somewhere". On gazeta.pl a new piece used to restyle about 2,000 elements, now often fewer than 100. This also covers `dir=auto` and `:empty`, which were left out before.
- Sets of CSS variables are compared by a hash. Without it GitHub needed 44% more instructions, because joining the trees compares many styles.
- The random changes found older bugs too: panics in `::first-letter`, columns and anchors, form controls that let floats out, and captioned tables with stale edges.

**The tests:** random documents and changes (floats, columns, tables, grids with subgrid, containers, anchors with fallbacks, clamping, counters, slots), and pages that arrive in pieces with a layout after each. The last rounds were three ranges of seeds, 5 minutes each, without a difference. On 15 live sites 223 relayouts were equal to fresh ones. That was before the last fixes. WPT: 4 tests fixed, none broken apart from `font-display-change.html`, which passed 3 of 6 runs in a row with the same program.

**What did not work:**

- The first version of B raised the peak on Wikipedia from 124 to between 145 and 161 MB, because a vector that doubles held two trees. It grows by an eighth now and gives the rest back.
- The random tests missed what WPT found: a width kept although the height it came from had changed, and an anchored box that kept the layout of another fallback. Both kinds of styles are in the random tests now.
- Keeping boxes of elements that were restyled to the same style: not built, because the time goes to matching, not to boxes.

**What got worse:** the peak on Wikipedia is 5% higher and on MDN 3%. Pages with vertical text or `::first-line` reuse nothing, so hovering there costs a whole layout even when only a colour changes. Pages with ruby or `text-emphasis`, such as the HTML specification, only keep their layout when nothing but the look changes.

**What is left:** the display list is built whole after every layout (50 to 75 ms on Wikipedia), also when a script only asks for a position and when a lazy picture has other proportions than its attributes said. Then matching styles. A change on `<body>` no longer builds a tree to throw it away, but this was not measured on its own.

## 98. What scripts of gazeta.pl and wp.pl spend their time on: many small things, and no half

The aim was half the script time. It was **not reached**: 11% less on gazeta.pl, 17% less on wp.pl. The longest stop is 26% and 33% shorter.

`--profile pomiar`, on a busy computer. Processor time of the thread, not the clock. Four runs of each program in turns against the live pages, averages; the consent dialog is hidden by a local script and nothing is accepted. "Before" is d3cd0e3. "After" also holds what others merged since then. The pages and their ads differ from run to run, so the spread is large: on gazeta.pl the fourth run after was slower than the one before (9,543 against 8,604 ms).

| CPU, ms | gazeta.pl before | after | wp.pl before | after |
|---|---:|---:|---:|---:|
| all script tasks | 9,293 | 8,232 (-11%) | 5,026 | 4,156 (-17%) |
| layout forced inside them | 3,171 | 3,353 (+6%) | 2,853 | 2,139 (-25%) |
| the rest | 6,122 | 4,880 (-20%) | 2,172 | 2,017 (-7%) |
| longest task | 3,119 | 2,320 (-26%) | 967 | 644 (-33%) |

**Where the rest of the time went.** The first guess, `querySelectorAll` and `textContent`, was wrong for this scenario: 1.1% and under 0.3% of the script time on gazeta.pl. The biggest single part is the consent manager, which goes through lists of vendors with `indexOf`, `hasOwnProperty`, `toString` and joined texts.

**What helped**, in millions of instructions:

| | before | after |
|---|---:|---:|
| the vendor loop, ids are numbers | 7,211 | 3,640 (-50%) |
| the vendor loop, ids are texts, as on the real page | 5,732 | 3,502 (-39%) |
| opening a page of 6,000 elements with 50 variables on `*`, as Tailwind writes them | 1,916 | 657 (-66%), the same picture |
| 600 observed targets, 16 levels deep, 8 s of scrolling | 23,999 | 4,270 (-82%) |
| Speedometer 3.1, one round, one run each | 58,584 | 57,304 (-2.2%) |

- **Small built-ins stay in the fast loop.** A built-in may have a second, short entry that can neither throw, run scripts nor collect garbage. It answers, or says "not me" and the ordinary call follows. Strings, `Math`, `Map`, `Set`, `Array.isArray` and `hasOwnProperty` have one.
- **Elements with the same declarations share one set of variables.** The cascade used to build the set anew for each element.
- **`IntersectionObserver` is one pass in Rust** over all observers, before any callback. It asked for each box twice and built a computed style for every ancestor of every target in every frame. Such a page took 67% of a core while scrolling and takes 12%. One more WPT test passes.
- **The estimate of living memory counted arrays twice**, so collections came too late. Peak memory in Speedometer 149 -> 142 MB, with instructions within the noise.

For comparison, node on the vendor loop with numbers: 0.52 to 0.59 s without its JIT and 0.22 to 0.25 s with it. We take 0.55 to 0.75 s, and took 1.26 to 1.54 s.

**What did not work, and mistakes on the way:**

- The first benchmark had numbers as ids. The real page has texts, and there the gain was half of what the benchmark promised. A benchmark cut out of a page has to keep the types of its data.
- The short `hasOwnProperty` said "no" for `window.hasOwnProperty('setTimeout')`, because the window makes its names when asked. It now answers only when it finds something.
- The first `IntersectionObserver` in Rust read its lists through the iterator of arrays, which a page may replace: shorter lists than expected would have stopped the program. They are now read directly.
- The same version kept targets in a list, which made `observe` quadratic: 8,000 targets 11 -> 46 ms, `unobserve` 7 -> 58 ms. It is a `Map` again: 9 and 10 ms.
- Copying less text while joining helps small texts (320 -> 259) and not one huge text (738 -> 751).

**What got worse:** the program grew by 33 KB from the short entries.

**What is left.** On gazeta.pl 41% and on wp.pl 51% of the script time is now layout that scripts force by asking for sizes, 130 to 142 times in a visit at 29 to 43 ms each. More speed in the JavaScript engine cannot touch that part; layout of only what changed can. The remainder is spread over generators, promises and decoding of consent strings, without one place that stands out. The same tasks in Chromium were not measured.

## 99. News portals: the reader never waits for a script

**The question.** wp.pl and gazeta.pl stuttered so much that they couldn't be read. Earlier checks had the consent window open, which locks the page. Here the page behind it is scrolled, with all its scripts, frames and timers. On gazeta.pl everything was refused ("Nie wyrażam zgody"). wp.pl offers no refusal without paying, so there a local script takes the dialog and its scroll lock away. The same was done on the three control pages.

**The measure.** `roll` waits for the browser before it moves the fingers again, so it hides exactly this problem. The new `ride DY SECONDS` moves them 60 times a second from another thread, whatever the browser is doing, and says how long each movement waited to be seen.

**The cause.** On gazeta.pl single script tasks take 0.6 to 3.8 s, and everything shares one thread, so nobody could scroll in that time. On wp.pl most of the time went to painting: headlines have `text-shadow: 0 1px 4px`, and every shadow was blurred anew in every frame.

**What was done.**

- *Serving the reader in the middle of a script.* Chrome scrolls on another thread, with its own copy of the page's picture. A copy of that kind would cost us an estimated 9 MB and get fixed elements wrong until the next real frame. Our engine stops a script every 5000 calls and jumps to look at its limits, so now it also asks whether input is waiting. If so, the finished layout is moved and painted, and the bar, tabs, menus and shortcuts work. The script sees a page that stands still. What the reader scrolled is added when it ends, also to a place the script itself scrolled to. Clicks and keys meant for the page wait for the end of the script and keep their order.
- *The window has a thread of its own*, which only passes events on.
- *A blurred text shadow is kept between frames* as a ready picture, for as long as it is visible.
- *Drawing runs no scripts.* They have their turn before the frame.

**Live pages**, 1280x860, 15 px 60 times a second for 12 s, base and new build in turns, two rounds, both numbers given. The new build here also holds sections 97 and 98. The computer was shared and loaded, so compare within a round. The wait is from the movement to the frame that shows it.

| | Median wait before | Now | 95% before | Now | Worst before | Now |
|---|---|---|---|---|---|---|
| wp.pl | 640, 151 ms | 42, 17 ms | 1204, 392 ms | 98, 35 ms | 1521, 594 ms | 430, 161 ms |
| gazeta.pl | 836, 319 ms | 21, 18 ms | 2116, 916 ms | 83, 43 ms | 2533, 1132 ms | 148, 77 ms |
| onet.pl | 16, 12 ms | 7, 7 ms | 602, 32 ms | 24, 24 ms | 1185, 149 ms | 97, 82 ms |
| interia.pl | 52, 126 ms | 15, 22 ms | 141, 379 ms | 34, 58 ms | 256, 544 ms | 148, 214 ms |
| bbc.com | 15, 12 ms | 11, 8 ms | 145, 97 ms | 29, 132 ms | 318, 172 ms | 109, 605 ms |

The gap between frames on wp.pl fell from 367 and 86 ms to 27 and 17 ms, on gazeta.pl from 278 and 97 ms to 18 and 18 ms. Without sections 97 and 98 the same change gave medians of 14 to 33 ms on both, so the gain is mostly from here.

bbc.com got no better in its rare long stops: 605 ms in one round, and in an earlier build once 2 s in a single frame, after the page itself was painted. The trace doesn't say where those 2 s went, and they didn't come back in five more runs.

**The price.** In the real window 2 MB more memory (23.7 to 25.7 MB in an empty tab) and one more thread. The time to the first frame differs less than between two measurements. The headless start takes as many instructions as before, 18.5 M. wp.pl at rest still takes most of a core because of its snow: 81% at 38 frames a second before, 87% at 50 now.

**A page that blocks its thread for 1.5 s again and again**, in the real window on a hidden desktop, scrolled for 4 s: 4 frames 1519 ms apart before, 240 frames 17 ms apart now.

**Found on the way.**

- `getBoundingClientRect` of `position: fixed` elements was off by the scroll of the page, and that of elements in a layer inside a scrolled box by the scroll of the box.
- The processor use shown by `watch` left out painting threads that had already ended, so it was up to twice too low.

**What went wrong on the way,** each caught by a test or a trace:

- Taking the scripts out of drawing also took out the place where a clicked link was followed. A test hung.
- A key pressed on the page no longer asked for a new frame, so a selection showed one frame late.
- With two threads the window drew up to 1.8 frames for each one the screen asked for, because the frame's own scripts asked for the next one before this one was drawn.
- `ride` first counted a movement at the end of the scripts, although frames in the middle had already shown it. That gave waits of 2.4 s that nobody saw.

**What is left.** Layout, a step of the garbage collector, parsing and long native calls such as `querySelectorAll` can't be interrupted, and they make up the worst waits. While a script runs, the keyboard doesn't scroll and the page isn't told about the wheel. A canvas that covers the window behind everything, like the snow on wp.pl, still repaints the whole window in every frame.

## 100. Web Workers: a thread with its own engine for a quarter of a megabyte

**The question.** Pages that move their work to a worker didn't work at all: the Prettier playground stayed at "Loading…". The usual way costs a lot: an idle worker takes 2.5 MB in Chromium and 1.4 MB in Firefox.

**What was done.**

- *A worker is a thread with its own script engine and loop.* Its environment is the one of a page with other names and an empty document, so there is one implementation of timers, `fetch`, `Blob` and events. What a worker doesn't use isn't loaded into it, as in a page.
- *A message is taken apart into plain data* that belongs to no engine, and put together by the receiver. `structuredClone`, ports, windows and workers use the same code.
- *A port knows where its other end is.* Within one tab a message goes straight to the queue of the receiver, and between threads through a box with a lock. Only the first message in an empty box wakes the receiver, which then takes all of them.
- *The network goes past the page.* A worker asks the loader directly, so a page busy with a script doesn't hold up the requests of its workers.
- *A page without workers pays nothing:* 44.4 million instructions for a small page before and now, and 25.2 to 25.9 MB in both builds.

**Measured** on the same computer, with other work running on it. Chromium 159 and Firefox ran without a window, ours through `--drive`.

| | Rustafari | Chromium | Firefox |
|---|---|---|---|
| Memory for each of 100 idle workers | 0.24 MB | 2.5 MB | 1.4 MB |
| 100 workers started and answering | 46, 51 ms | 572, 675 ms | 535, 504 ms |
| One worker started and answering | 8, 11 ms | 61 ms | 330 ms |
| A short message there and back | 78, 81 µs | 183 µs | 326 µs |
| 50,000 small objects there and back | 235, 236 ms | 323 ms | 372 ms |
| `structuredClone` of the same, median of 20 | 148 to 152 ms | 147 ms | 194 ms |

The times of the other two come from single runs, and the load of the computer changed between runs, so only the large differences mean something. The memory was measured twice for each browser, with the same result within 15 MB for the whole browser.

**Tests.** WPT `workers`: 792 of 1105 subtests, `webmessaging`: 280 of 308. Most of the missing ones in `workers` need `SharedWorker`. Among live pages the Prettier playground now formats code, and the Ace and Monaco editors run their workers.

**Found on the way.**

- Arrays that came out of `structuredClone` kept their elements as named properties, so every later use of them was slow. Now they are ordinary dense arrays. The copying itself got little quicker: the whole test page takes 9% fewer instructions, and its time is the same.
- `watch` of the window driver slept through everything that came from the background. The first measurements gave 2 ms for a message there and back, and one start of 20 workers took over a second. Both were errors of the tool, not of the browser.

**What doesn't work.** `SharedWorker`, `OffscreenCanvas` and `ImageBitmap` in a worker (sending one throws `DataCloneError`), and `requestAnimationFrame` there. The PDF.js viewer starts, but needs `ReadableStream`, which comes next.

**What got worse:** the program grew by 210 KB.

## 101. Video and sound

Until now `<video>` and `<audio>` did nothing. Now they play: MP4, WebM, MP3, Ogg, FLAC and WAV, with our own controls, full screen and `HTMLMediaElement`.

**Where decoders come from.** Measured before choosing, start of the decoder only:

| | Time | Memory | What is missing |
|---|---:|---:|---|
| FFmpeg of the system, opened at run time | 60 to 73 ms | 6.6 MB, 3.7 of it dirty | Nothing on a system that has it |
| dav1d, openh264, opus and vpx | about 4 ms | 0.6 MB | AAC, MP3 and Vorbis, and four interfaces in C to keep up |

FFmpeg was chosen. No decoder is linked in, so the program carries neither their code nor their patents, and a page without a film never opens the library. Without FFmpeg the film says "FFmpeg is needed to play this".

**Decoding happens in another process.** Decoders are where browsers have been broken into most often. The browser starts itself once more, opens the libraries, and then closes itself in: no files, no network, no new programs, no executable memory (seccomp, `no_new_privs`, limits). Containers are read in safe Rust in the browser, so the decoder gets packets, never a file. A crash costs one film. The walls exist on Linux x86-64 and ARM64. On ARM64 they have not been run.

**Picture.** libswscale took 11 to 20 ms for one 1080p picture, or 1.9 ms with blocky colours. Our own conversion with scaling takes 2.1 to 4.5 ms and keeps the colours smooth. The decoder makes the picture in the size it has on the screen, and none for a film out of sight.

**Sound.** The PulseAudio protocol spoken directly, which PipeWire understands too, without a library. The sound card's clock leads and pictures follow it. Measured with a flash and a beep on a silent device: 5 to 12 ms apart, 25 to 29 ms at the first beep. Only a real window may make sounds, so no test and no screenshot can be heard.

**Next to the others.** The same muted file and page, without windows, decoded by the processor, whole process trees, release build, a computer shared with other work. The middle one of three runs:

| | Rustafari | Chromium | Firefox |
|---|---:|---:|---:|
| 720p30 H.264, part of a core | 45% | 20% | 66% |
| 720p30 VP9 | 44% | 30% | 95% |
| 720p30 AV1 | 43% | 25% | 98% |
| 1080p60 H.264 | 164% | 82% | 120% |
| Memory (PSS), 720p H.264 | 112 MB | 473 MB | 728 MB |
| Memory (PSS), 1080p60 | 181 MB | 526 MB | 762 MB |
| Dropped of 480, 1080p60 | 0 | 0 | 0 |
| `playing` after `play()` | 1 to 8 ms | 1 to 8 ms | 0 to 1 ms |
| First counted picture after `play()` | 30 to 62 ms | 3 to 20 ms | 46 to 180 ms |

**We need a quarter of the memory and twice Chromium's processor time.** Decoding itself is less than half of ours at 1080p60. The rest is moving pictures: out of the decoder, into the page, into the frame, into the window, each time 8 MB, and painting uses six threads that mostly wait for the same memory. With one painting thread the same film took 129 to 144% instead of 172%, but that number of threads also decides how fast heavy pages paint, so it stayed. The way out is to give the picture to the graphics card without going through the page's painting. When the computer was overloaded (load 24 to 33), one of three runs dropped 131 of 480 pictures. Chromium dropped 51 then and Firefox 92.

In a real window the others also decode with the graphics card, so there the difference will be larger. None of the three pays here for showing the picture in a window.

A page with a paused film draws nothing.

**What it costs pages without films:** a blank page 24.3 → 24.5 million instructions and 21.2 → 22.6 MB at the peak, the program 28.9 → 29.7 MB. The saved GitHub page has two films nobody plays. It went from 3.89 to 4.55 billion instructions (17% more) and from 68 to 75 MB. At first it was 6.09 billion: now only a film near the screen gets a decoder, and that one only what the first picture needs.

**Mistakes found by measuring**

- Under load every third page lost a film. A change of size was written into the middle of a packet on its way to the decoder. One lock for a whole message: 60 of 60 pages, against 28 of 40.
- HTTP/2: the arrival of headers didn't wake the request. Small files never showed it, because their end did. A film of 96 MB never started, and a large download piled up in memory first. This was in the network layer from before.
- Controls drawn at the exact time caused another frame, and that one another: 70 frames a second for a film of 30. Their line moves ten times a second now.
- `object-fit` of a film was `fill`, so a film in a box of another shape was stretched. Browsers use `contain`.
- The `load` event didn't wait for the first picture, so a page could be drawn without it.

- The first comparison said 12% of a core for 720p, half of Chromium. It was false: the clock ran, `currentTime` and the counters moved, and the picture on the screen stood still. A film started more than a moment after its first picture was taken for one out of sight. Only comparing two screenshots showed it, and now a test does that.
- Packets over 100 KB were added to the queue with their size and taken off as one. A film of 80 Mbit/s stopped for good after 3 seconds.
- Every message from a film also drew the browser's bar anew.

**The decoder taken over by a hostile file.** Three gaps in the first version, found by tests that play the attacker:

- The sandbox forbade opening files, but not using ones already open. A file the browser had opened without close-on-exec stayed readable in the decoder. In the real window (Wayland, without a connection to a sound server) there were none beyond 0, 1 and 2, so nothing leaked in practice, but one library could have changed that. The decoder now closes everything above 2 before it loads anything.
- It could answer without end. Waiting sound (32 MB), pictures, the size of a message (4 MB), the number of answers and the text of an error (200 characters) are now limited. Going over ends the film.
- A decoder that stopped reading could stop the window, because messages were written with the player's state locked. Only the film's own threads write now, without that lock.

**What did not work:** killing the decoder with the parent (`PDEATHSIG`) killed it when the *thread* that had started it ended. libswscale, as above.

**What is left:** Media Source Extensions, so YouTube, Twitch and most portals' players still don't play. Decoding on the graphics card. Films on canvas and `requestVideoFrameCallback`. Subtitles exist for scripts, but aren't fetched or shown. HDR films have wrong colours. No ALSA without PulseAudio or PipeWire, and no Windows: sockets, shared memory and the walls are for Linux. `canPlayType` guesses until the first film has been played.

## 102. Blur and canvases: only what changed, and an event loop that sleeps

**The question.** The first thing a reader of wp.pl meets is a consent dialog over a page with `filter: blur(4px)`. It ran at 5 to 8 frames a second. Without the dialog the page took most of a core for its snow. onet.pl and gazeta.pl were already smooth under their dialogs (17 ms between frames), because they don't blur.

**The causes.**

- A group with a filter was computed anew in every frame, also when nothing in it had changed. On wp.pl that is the header, the whole body of the page and the snow, each as large as the window.
- A `<canvas>` counted as changed everywhere. The snow is about 87 flakes of 5x5 pixels, under 1% of the window.
- **The event loop never slept on a page with a running CSS animation.** The alarm for the next movement was set for "now", so the loop went round until the screen asked for a frame. One small moving box took a whole core. `--drive` has a clock of its own, so no measurement in this log could show it. It came out only when a covered window, with no frames at all, still took 98% of a core.

**What was done.**

- *A filtered group keeps its pixels together with the commands they were made from.* Equal commands: the pixels are used again. Commands that only moved: the pixels move. Some differ: only those places, grown by the reach of the filter, are painted and filtered again. The result is the same to the last bit, and a test compares it with a page painted anew.
- *A canvas remembers where it was painted* since the last frame that showed it, and clearing it erases only the places with ink.
- *A change next to a `backdrop-filter`* repaints as far as the filter reads, and no longer the filter's whole area.
- *The blur* skips transparent stretches, widens the row once, and multiplies instead of dividing. A test compares it with the definition.
- *The kept pixels go away after two seconds without a frame*, which replaced the rule that only pages with an animation may keep them.
- *What already moves sets no alarm*, because its frame has been asked for.

**wp.pl**, 1280x860, profile `pomiar`, programs in turns on a shared computer, all rounds given.

| | Before | Now | Chrome without GPU |
|---|---|---|---|
| dialog open: frames a second at rest | 5, 5, 6, 8 | 57, 59, 59 | 8 (snow) |
| dialog open: processor | 182 to 290% of a core | 95% | 120% |
| scrolling in the dialog: median between frames | 139 to 173 ms | 17 ms | not measured |
| the same, wait for a movement, median and 95% | 213 to 264, 289 to 377 ms | 12 to 13, 20 ms | not measured |
| page without the dialog, at rest: processor | 89 to 98% | 22 to 28% at 60 frames/s | 68% at 60 frames/s |
| real window behind another tab | 1% | 1% | not measured |
| real window covered by another | 94 to 99% | 3 to 4% | not measured |
| one small box with a CSS animation, real window | 98% | 2.5% | not measured |

Memory of wp.pl stays the same (106 to 112 MB with the dialog, before 113 to 121 MB). A start takes 18.6 M instructions as before. Ordinary scrolling costs the same: a saved onet.pl moved through 1200 frames takes 8,290 M instructions, before 8,338 M.

**Not needed.** Blurring at a lower resolution: the exact way is quick enough, so the picture didn't have to get worse.

**Measurements that were wrong at first.** Chrome in a window on the hidden desktop took 0.6% of a core, because it got no frames there and its snow stood still. With its GPU on and no window, the snow stood still too. Only Chrome without a window and without the GPU ran the snow, so that is the comparison above, and there is none with Chrome on a GPU. The first "covered" window wasn't covered either.

**What is left.** The dialog of wp.pl still takes about one core, for about 87 small blurs in every frame. A group larger than one and a half windows is computed again while it is scrolled.

## 103. Styles: a change restyles only what it could concern

On wp.pl and gazeta.pl a small change cost 80 to 120 ms of styles, and a sheet added by a script over 300 ms. The question was first why so many elements were looked at, then what each of them costs.

**Why so many (temporary counters, live pages):**

| cause | what it did |
|---|---|
| any new or changed sheet, also one `insertRule` of a CSS-in-JS library | threw away every finished style |
| one element appended to `<body>` | restyled 2,640 elements, because `:not([hidden]) ~ :not([hidden])` and `:nth-child()` can end anywhere |
| `:has()` anywhere on the page | the whole page again after each parsed piece |
| an inherited value changed | the rules matched again for every descendant |
| Tailwind's `*, ::before, ::after { --tw-…: … }` | about 50 variables and two invisible pseudo-elements worked out for each element |

Matching takes about 3 µs an element. Building the style took 60 to 70 µs, so remembering styles was worth more than faster matching.

**Where others stand.** Blink and Stylo keep sets of names for invalidation: a rule that ends with `.b` concerns everything with that class. That says nothing about a selector that ends with `:not([hidden])`, and Tailwind's do.

**What is there now:**

- After a change of the document the whole selector is matched, in three values: no, maybe, yes (`doubt.rs`). Only the names and lists of children that really changed are "maybe". A certain "no" was "no" before as well, so the element keeps its style. No sets to keep in memory.
- Sheets are compared rule by rule, once per layout. Only elements that the added and removed rules reach are matched again. `@property`, `@counter-style` and a new order of layers still restyle the whole page.
- A style that comes out equal keeps its old object, so nothing below it is touched. An element remembers its rules, so an inherited value doesn't match them again.
- `::before` and `::after` without content are not computed. An SVG picture is built again only when something in it changed.

**Layouts, release builds in turns, dialogs removed by a script, median of 5 (load average 9 to 22).** "Before" is 4263415. A layout here is everything: styles, boxes, positions and the display list.

| | until `load`, ms | after `load`, ms | longest after `load`, ms |
|---|---:|---:|---:|
| wp.pl | 1559 → 785 | 1578 → 564 | 300 → 119 |
| gazeta.pl | 1871 → 857 | 258 → 142 | 100 → 26 |
| Wikipedia ("Polska") | 2672 → 1702 | none | none |

Styles alone, `pomiar` with counters, one run each: wp.pl 883 → 141 ms until `load` and 807 → 109 ms after it, gazeta.pl 570 → 236 ms and 56 → 14 ms. "Before" there is 0424855, so it lacks the shared sets of variables that came from `main` in the meantime.

**The aim, no restyle over 8 ms after a small change:** 1 of 62 on wp.pl was longer (58 ms, a sheet that registers new `@property` names) and 0 of 21 on gazeta.pl. The others took at most 5 ms.

**The `load` event, ms.** wp.pl was measured in two rounds of pairs, 12 and 14: 1800 → 1384 and 3259 → 2693. The other rows are medians of 5 with Chromium in turns with "after"; "before" ran a few minutes earlier, so its column is only a hint.

| | before | after | Chromium |
|---|---:|---:|---:|
| wp.pl | 1786 | 2091 | 1675 |
| gazeta.pl | 4840 | 3738 | 1307 |
| Wikipedia | 3638 | 3198 | 1302 |
| GitHub | 2721 | 1632 | 1144 |
| MDN | 470 | 362 | 430 |

MDN is ahead of Chromium, the other four are behind. The wp.pl row contradicts the pairs, which shows how much a run a few minutes apart is worth.

**Instructions and peak memory, median of 3:**

| | instructions, millions | peak, MB |
|---|---:|---:|
| Wikipedia | 12,175 → 9,375 | 131.0 → 128.4 |
| GitHub | 8,377 → 8,028 | 109.9 → 112.0 |
| MDN | 1,551 → 1,273 | 48.4 → 47.1 |
| wp.pl | 22,893 → 20,022 | 113.4 → 111.9 |

**Tests.** Random changes of documents and sheets, each compared with a page styled from nothing: about 270 seeds of 300 rounds; the last 123 (300 to 422) without a difference. They found two older bugs: `attr(data-x)` in `::before` stayed old when a sibling selector mentioned `data-x`, and an element that got only a `<style>`, a `<script>` or white space still counted as `:empty`. WPT CSS: nothing broken; the script tests for selectors, CSSOM, variables, nesting and shadow DOM are the same as before.

**What did not work, and what is left:**

- The peak on GitHub is 2% higher.
- Sharing sets of variables was built here too, but `main` got the same idea first. That one stayed.
- A sheet with new `@property` names still restyles the whole page. Before the first picture every sheet does.
- The longest stops are now the display list, built whole after each layout.
- The runs above predate section 102: wp.pl kept the blur of its removed dialog, so frames took 200 to 300 ms in both programs. That doesn't change the times of layouts.

## 104. Streams: an answer is read while it comes

**The question.** The PDF.js viewer stopped at "ReadableStream is not defined". `Response.body` was a stand-in that gave everything at once, after the whole answer had come.

**What was done.**

- *All of the streams are one JavaScript file*, read when a page asks for the first name from it. `text()`, `json()` and `arrayBuffer()` of an ordinary answer never touch it: a body is plain bytes until somebody asks for `body`.
- *`fetch()` gives the answer when its head comes*, if the answer is longer than 64 KB or doesn't say how long it is. The thread of the network writes into a buffer shared with the script. A script that reads slowly makes the server wait after 16 MB. An answer that is dropped or abandoned closes the connection.
- *CORS is checked on the head of the answer*, before the first byte goes to the script.
- *A stream sent to a worker or another window* goes on through a pair of ports.
- *`CompressionStream` and `DecompressionStream`* use `flate2`, which the network already needed. Content cut short or with something after its end is an error.

**Measured.** WPT, passed subtests before and after: `streams` 44 of 2317 and 2458 of 2485, `compression` 0 and 460 of 636, `fetch` 1964 and 2211, `encoding` 225,197 and 378,862. In `compression` the missing ones need Brotli or WebAssembly. The PDF.js viewer shows its document, 14 pages, with 99 MB for the whole browser.

Medians of five. Other work was running, with a load between 10 and 25, so only large differences mean something. Two runs for ours, one for the others:

| | Rustafari | Chromium | Firefox |
|---|---|---|---|
| 50,000 chunks through a `ReadableStream` | 335, 575 ms | 270 ms | 429 ms |
| 20,000 chunks through a `TransformStream` | 714, 1128 ms | 513 ms | 771 ms |
| `gzip` of 4.4 MB | 207, 272 ms | 152 ms | 182 ms |
| and back, as text | 27, 23 ms | 30 ms | 51 ms |
| 60 MB from a local server, read in parts | 156, 105 ms | 174 ms | 359 ms |
| the same with `arrayBuffer()` | 254, 246 ms | 203 ms | 310 ms |

Small chunks are slower than in Chromium: each needs many promises, and promises are slow in our interpreter. A shortcut for a chunk that is already waiting and one shared settled promise took off only 2.5% of the instructions.

**Limits of workers.** A tab has at most 256 workers, and the next one gets an `error` event. One worker may have 512 MB, like a page, and all workers of a tab 1 GB together. Messages that nobody has received count as the sender's. When there is too much, a worker that has at least an even share is stopped, and its page learns why. Tests: 400 workers at once, endless objects, endless buffers, endless messages, and six workers with 300 MB each.

**Found on the way.**

- A script just below its limit of memory could collect garbage again and again with little to free. Now it is stopped when a whole collection leaves less than a sixteenth of the limit.
- The allocator kept up to 1.4 GB after greedy workers had ended. Now it is asked to give memory back when a worker with a large heap ends.
- An array of millions of elements that a script keeps adding to seems to be looked through again in every step of the collector: 500,000 additions took 9 s in the worst case. Not fixed yet.

**What doesn't work.** A stream as the body of a request is collected before it is sent. `XMLHttpRequest` still gets its answer whole. Methods of streams taken from another window don't work on ours. An answer with no new bytes for 20 seconds is broken off.

**What got worse:** a small page takes 45.0 million instructions instead of 44.6 and 28.8 MB instead of 28.1. This build also has the video and sound of section 101, and the two were not measured apart.

## 105. Media Source Extensions: films that scripts bring in pieces

**The question.** YouTube and the players of television stations don't give a `<video>` an address. A script fetches pieces of a film and puts them into a `SourceBuffer`. Without it all of them show an empty rectangle.

**What was done.**

- *Frames lie by time, not files by place.* A buffer takes the pieces apart as they come and keeps compressed frames in order of decoding. The player reads from it through the same interface as from a file, so jumps, stalls and sound work the same way.
- *Replacing what is just being played* keeps the old frames up to the next key frame. A change of quality in the middle of a film shows no hole.
- *Limits:* 64 MB of pictures and 8 MB of sound for a buffer. Then frames already played go, and when that is not enough, `appendBuffer` throws `QuotaExceededError`.
- *`isTypeSupported` and `navigator.mediaCapabilities` tell the truth.* AC-3, MPEG audio without a container and high dynamic range are refused. More than 720p at 30 frames is "not power efficient", because the processor decodes.
- *`requestVideoFrameCallback`* is called with the frame of the page that shows the picture.
- *No DRM:* `requestMediaKeySystemAccess` always rejects.

**Measured.** WPT, passed subtests: `media-source` without workers and `ManagedMediaSource` 348 of 377, `video-rvfc` 12 of 13, and `decodingInfo` in a page 37 of 37. Tests of long films need up to 60 s each here, so the harness takes the limit from `LIMIT`. Live pages, in a throwaway profile. Consent was refused on YouTube and Dailymotion, and the question of arte.tv was left without an answer:

| | what played | frames shown / dropped | processor | memory of all processes |
|---|---|---|---|---|
| YouTube | 854×480 AV1 and Opus, 17 s | 524 / 0 | 41% of a core | 326 MB |
| arte.tv | 1920×1080, 14 s | 343 / 0 | 115% | 179 MB |
| Dailymotion, its player alone | 1280×720, 8 s | 184 / 0 | 65% | 137 MB |
| the demo of hls.js | 1920×1080, 12 s | 720 / 12 | 55% | not measured |

Measured once each, with a load of about 11 from other work. Not compared with other browsers yet. Pages without films pay nothing that can be seen: the saved GitHub page takes 3463 million instructions before and after, and 0.5 MB more memory. The program is 0.2 MB larger.

**YouTube stops after a minute.** The server sends 60 seconds of a film and then answers without media, with the status "attestation required" (3, after "pending", 2). This is its check for bots. A jump past the first minute waits for ever, and after about half a minute more the player gives up. We haven't looked for a way around it, and we don't know whether the check fails because something ordinary is missing in our engine.

**Found on the way.**

- *A frame written with `document.write` never fired `load`.* The player of Dailymotion, like many advertisements, builds a frame with `<body onload>` and waits for it. Now `document.open()` forgets the old listeners, `close()` brings the usual events, and an opened document is not ended before `close()`. Before, a second `write` in a later task wiped the first. `dynamic-markup-insertion` went from 151 to 157 of 360 passed.
- The first version of that broke `write` straight after `close()`. Only a comparison with the build of `main` showed it.
- arte.tv started to work only with the streams of section 104.

**What doesn't work.** `MediaSource` in workers, `ManagedMediaSource`, `audioTracks` and `videoTracks`, MP3 and AAC without a container, `drawImage` of a film. The full page of Dailymotion plays too, but it takes 170 to 207% of a core at 14 to 36 frames a second, against 65% for the player alone. The cause has not been looked for. The player of wideo.wp.pl doesn't start without consent, and that was not given.

## 106. Fifty everyday pages: what stopped a reader

**The question.** What keeps a person in Poland from using this browser every day? About 50 pages were opened next to Chromium at 1280 pixels: portals, shops, offices, maps, search, video sites up to the player. They were compared at the top and after scrolling, and then used: menus, suggestions, filters, sliders, going back. Nothing was accepted, sent or signed in to; dialogs were refused where the page allows it, otherwise hidden by a local script.

**Causes, from the ones that broke whole pages.**

- *One unknown thing stops a whole program.* `:not(#\#)`, which StyleX writes on every rule, a `var` in a module named like a function, `await` in the parameters of a function that isn't async, a missing `indexedDB` or `WebSocket`: each left a page empty or half built. IndexedDB, WebSocket, `crypto.subtle`, clipboard, locks and the interfaces of SVG elements are here now.
- *Embedded frames had a border the page had switched off* (`frameborder`), and the base address was read too late.
- *Maps*: pinching and the wheel with Ctrl belonged only to the browser, so they enlarged the page. Now the page may take them.
- *A script that moves the focus* did not scroll, and later scrolled the page for a field in a fixed bar, so a shop opened 250 pixels down.
- *Fields*: styled sliders had no track, a field with a width in percent pushed its neighbours out of a flex row, a long choice spilled out of a list.
- *Writing* in `contenteditable`, and `alert`, `confirm` and `prompt`, did nothing.

**A hundred placeholders below the window.** A list of laptops in a price comparison kept a core busy at rest: 96 grey placeholders with a sliding gradient, nearly all outside the window, and the whole display list of 12,000 boxes was built again in every frame. A background that an animation moves or resizes now moves in the finished list. That alone changed nothing, because three guards refused in turn, each hiding the next: a list with a clip from the document was never recoloured, nor one of a page with `::first-line`, and one box that turned refused the change for all. Only logging the refusals on the live page showed them.

| Laptop list, at rest, 1280x752, shared computer | Before | Now |
|---|---|---|
| processor | 90 to 93% of a core | 47% |
| frames a second | 32 to 45 | 58 to 59 |

**What it costs.** Release builds, `main` at 04:28 (which already had the films of section 105) and this work without them, saved pages with scripts and no network:

| | instructions, million | memory, MB |
|---|---|---|
| a page of one paragraph | 29.0, now 29.1 | 25.0, now 25.5 |
| Hacker News | 117.2, now 117.4 | 27.0, now 27.8 |
| Wikipedia | 1892, now 1897 | 83.8, now 84.6 |
| onet.pl | 380 to 391, now 373 to 384 | 34.1 to 34.7, now 34.4 to 34.9 |

The program grew by at least 0.3 MB, to 31.1 MB. At first onet.pl seemed to cost 2.8% more. The saved page fetches advertisements from the live network, and each run gets others: the same two programs then differed by 2% the other way. `unshare -rn` cuts the network off, and three rounds in turns gave the numbers above.

**What did not work, and what was wrong at first.**

- The first test of the sliding background read a flag that the function under test had already cleared, so it failed on working code.
- The zoom-out button on OpenStreetMap looked missing. It lies over a street name of the same colour, and in Chromium too.
- A filter in the laptop list "did nothing": it was covered by the consent dialog, and it waits for a second button.
- Six reference tests passed only because neither the page nor its reference scrolled to the focus. When scripts began to scroll there, a fixed box that follows an anchor on the page showed that it needs an exception.
- Sideways scrolling on Wikipedia and gazeta.pl is as wide in Chromium (2539 and 1320 pixels).

**What is left.** While a results page of Bing loads, every script it adds to `<body>` costs about 35 ms of styles and 75 ms of painting the whole window; it is quiet after about 14 seconds. pl.wikipedia.org/wiki/Polska (36,600 boxes) pays 70 to 110 ms of layout and 60 ms of list for any change. Missing: undo and bold in `contenteditable`, `beforeunload`, `EventSource`, XPath, `Intl.DisplayNames`, WebSocket and IndexedDB in workers. Pages behind bot checks (allegro, mediaexpert, Stack Overflow, claude.ai) could not be judged.
## 107. Connections that stay silent, and who gets cookies

**The problem.** An answer with no new bytes for 20 seconds was broken off. Chats, notifications and `EventSource` are silent for minutes. `EventSource` and `WebSocket` were missing. And the `credentials` of a request never reached the network: a request to another server of the same site went without cookies, even when both sides wanted them.

**Silence.**

- *A limit of time only where silence means trouble:* 20 s for connecting and for data that the server should take, 5 minutes for the head of an answer, and 30 s for a sheet or a script that the parser waits for. After the head there is none.
- *Dead connections are found by asking.* The system asks a silent connection after 45 s and then every 10 s, and gives up 30 s after something it sent was not confirmed. HTTP/2 also sends a ping along with a new request on a connection that has been silent. Time asleep counts, because the clock on the wall is read too. Measured once with a network taken away in the middle of an answer: 58 s over HTTP/1.1, and 30 s over HTTP/2, where something was still waiting to be confirmed. On Windows the system isn't told to ask yet, so there a silent answer can hang on a dead connection.
- *A request given up closes its connection at once*, so the server knows. Leaving a page does the same with everything it had open.
- *Silent answers don't take the threads that load pages.* Test: 84 silent streams on one page, and the next request is still answered.

`EventSource` comes back by itself with `Last-Event-ID`, listens to `retry`, and gives up for good when the server refuses. `WebSocket` answers pings, holds back a page that sends faster than the network takes, and has no compression. A page that came over HTTPS can open a plain `ws:` line only to this computer (one from this computer may also reach devices nearby), and its frames and workers without an address of their own can't get around that.

**Two of them at once.** Section 106 brought another WebSocket, written at the same time. One is left: this one, because it holds back a fast sender and counts what waits. From the other come its tests and the rule about secure pages.

**Cookies.** Now `fetch`, `XMLHttpRequest`, `EventSource`, workers and `crossorigin` say whether cookies may go along. Cookies of other sites stay blocked in every case. When cookies may go along, the consent must name the page and say `Access-Control-Allow-Credentials: true`, and `*` is only a name.

- *The question before an unusual request* (`OPTIONS`) moved from the scripts to the network. Now a redirect to another server asks there too, a consent is remembered for as long as the server says (at most 2 hours), and the question reuses an open connection.
- *After a redirect through another server* the last one hears `Origin: null`, and a redirect with a name or password in the address is refused.
- *The cache keeps answers with and without cookies apart.*

**Measured.** WPT with its own server, passed subtests. The pages have to be on `web-platform.test`: on `.localhost` they are secure contexts, so the rule about plain lines stops 216 more subtests of `websockets`. "Before" has the new connections and the old handling of cookies. The first two had nothing before.

| | before | after |
|---|---|---|
| `eventsource` | | 142 of 153 |
| `websockets` | | 805 of 840 |
| `fetch/api/cors` | 190 | 642 of 690 |
| `fetch/api/credentials` | 17 | 23 of 30 |
| `cors` | 215 | 313 of 459 |

In `cors` most of the rest needs synchronous `XMLHttpRequest`, in `eventsource` a `SharedWorker`. Tests with `https` fail because the certificate of the test server is not trusted here. WebSocket cookies for another site are refused on purpose.

**What doesn't work.** Synchronous `XMLHttpRequest`, `redirect: 'manual'`, `window.stop()`, passwords of HTTP, compression in WebSocket and WebSocket over HTTP/2.

**What got worse:** a server that takes the connection and never answers holds up a page for up to 30 s, before 20 s. The first use of a preflight cache can keep an old consent for the time the server allowed. Start and a small page with a script cost the same as before: 24.0 and 28.1 million instructions, and 21.5 and 26.0 MB (0.3 MB more for the second). wp.pl takes 112 MB and gazeta.pl 143 MB, before 114 and 142.

## 108. A playing film: what a frame costs, and films nobody watches

Measured with our driver on the shared computer (load 8 to 20), profile `pomiar`, processor time of all processes in percent of one core, films without sound. "Dailymotion" is the page of one film after refusing its trackers; its content differs from visit to visit, so take those figures as rough.

| | before | after |
|---|---|---|
| Full Dailymotion page, frames/s | 6-8 | 44-55 |
| Dailymotion, browser's processor time per frame | ~136 ms | ~32 ms |
| Own page with the same pulsing glow (blur 48 px) next to a 720p film | 166-186%, 21-27 frames/s | 91%, 60 frames/s |
| 600 boxes of text and a small film, browser's processor time in 8 s | 1.30 s | 0.66 s |
| Silent film 20000 px below the window, on top of the page's own 4% | 13% (decoder) | nothing measurable |
| Silent film in a hidden tab | decoded on | 0.0% |
| Silent film in a covered window | 41% | 0.6% |

**The film was not the problem.** On Dailymotion the decoder takes 10% of a core. The rest went into decorations around the film, and each needed its own profile:

- *A glow that pulses.* A gradient of 660 by 460 pixels under `blur(48px)` changes its size in every frame, and each time it was blurred anew. Now a group under a wide blur is made on a coarse grid of its own, so that the blur is 6 to 12 pixels there, and is then only read at the right place and size. Against the exact picture the difference is at most 3 levels of 255.
- *The first version of this used the coarse grid only for groups that had just moved.* On our own page it worked. On Dailymotion the pulse is slow and scripts change the list, so the group kept falling back to the full blur. The condition was worth nothing: the grid is good enough for still pictures too, and the code got shorter.
- *Without a faster way to read it, the grid gained almost nothing* (61 to 55 ms per frame): 88% of the time went into sampling pixel by pixel. Reading in whole rows brought it to 20 ms, and a loop without checks to 13 ms. Pictures of any other size than their own use the same loop now.
- *`filter: opacity(1)`.* The player writes it on its film. It changes nothing, but every frame went through a layer of its own. Filters that leave the picture as it is are dropped, and the group still counts as a backdrop root.
- *Rounded corners* sent the whole film through the slow way, pixel by pixel. Only the edge goes that way now, and rows between the corners are copied.

**One film no longer prepares the whole page.** A list with a film, a canvas or an embedded page was turned into commands from its start in every frame. Now only the parts with them are. On the saved GitHub page, with 24 commands in the window, this saved nothing measurable (16.8 G instructions either way); on a page dense with text it halved the processor time of the browser.

**Films nobody watches.** A silent film that is not painted for a second gets no pictures, and after another second its decoder ends. Only the clock goes on; with Media Source it stops where the data ends, and the decoder comes back to deal with that. When somebody looks, turns the sound on, or a script asks for `requestVideoFrameCallback`, the decoder starts at the current time. What went wrong on the way:

- Messages for a decoder that had just been dismissed stayed in the queue, and two threads spun on them at 134% of a core. A test in a process of its own now counts the processor time of resting films.
- Short clips that play in a loop never rested, because every new start began the countdown again. That is the most common kind of silent film.
- A covered window still painted every film frame, because each new picture marked the window as changed. Nothing is painted there now, and uncovering always paints once: otherwise a resting film would have waited for a frame that nobody asked for.

What was still open here, hidden pages that don't know it and the old picture after uncovering, is in section 113.

## 109. Long stops: what stood in the reader's way for more than a tenth of a second

**The question.** Scrolling a news portal was smooth most of the time, and then stood still for a tenth of a second or more. What ran in those frames? A sampler took the stack of the main thread every 4 ms, with a mark at each frame, while the live pages were scrolled for 22 s with all their scripts, ads and frames.

**The causes, and what was done.**

- *A frame decoded pictures, or waited for the thread that was decoding one* (up to 380 ms). Now a frame takes any pixels that are ready, decodes at most a million pixels itself, and leaves the rest to the loader.
- *A layout asked for by a script* (100 to 350 ms, two thirds of it building boxes with their styles). The new boxes are built behind the old ones, so every 32 elements the old page can be lent to the window, scrolled and painted. Only scrolling the page itself is served then. The bar, clicks and areas that scroll on their own wait for the end of the layout.
- *A frame laid the page out while it was being drawn*, where nobody could be served. The layout now comes before the drawing.
- *A page that listens for the wheel* and lays itself out in the listener held up the next movements of the wheel (214 ms on wp.pl). The wheel is now served like clicks.
- *`getComputedStyle(x)[i]`* built the list of all property names again for every `i` (up to 230 ms on interia.pl).
- *Parsing a large script* (50 to 92 ms) and *many calls of native functions in a row* gave nobody the word. Now they do, every 64 statements and every 100 calls.
- *`toLowerCase`* of long strings outside Latin-1 went letter by letter (about 100 ms on gazeta.pl).

**The live pages**, 1280x860, profile `pomiar`, `ride` for 22 s, the browser before and after this work in turns on a shared computer (load 8 to 20), all three rounds given. Both programs measure with the same code. By a mistake in the build, "before" already had the changes in the JavaScript engine (the parser, native calls, `toLowerCase`), so the table shows the rest of the work and says nothing about those three.

| | Worst stop, before | Worst stop, now | 95% between frames, before | 95%, now |
|---|---|---|---|---|
| wp.pl | 124, 164, 133 ms | 48, 51, 47 ms | 35, 35, 35 ms | 34, 33, 33 ms |
| gazeta.pl | 388, 48, 50 ms | 47, 43, 57 ms | 29, 30, 26 ms | 27, 26, 31 ms |
| interia.pl | 126, 50, 95 ms | 78, 54, 52 ms | 63, 36, 37 ms | 36, 36, 35 ms |
| onet.pl | 102, 59, 104 ms | 73, 43, 94 ms | 33, 33, 36 ms | 35, 27, 34 ms |
| bbc.com | 93, 89, 41 ms | 40, 55, 44 ms | 29, 32, 26 ms | 26, 30, 32 ms |

7 of 15 rides had a stop over 100 ms, and now none has. The rare long stops went away. The usual frame is as quick as it was: 8 to 25% of the frames still take over 20 ms. Chrome was not measured in this way.

**What it costs.** Nothing measurable. Loading copies of onet.pl, bbc.com and a Wikipedia article without scripts takes 1,527, 1,673 and 2,174 M instructions (before 1,620, 1,688 and 2,176 M). Scrolling onet.pl and bbc.com through 1200 frames takes the same to 0.1%. An empty window shows its first frame after 57 ms on the loaded computer (before 56 ms) and holds 26.8 MB (before 26.7 MB). The pictures of the three copies are the same as before, except for the moving dots of onet.pl.

**What got worse.** When the reader scrolls faster than the loader decodes, a picture of more than a million pixels, or one beyond the million of its frame, comes in a moment after the rest. Before, the page stood still until it was ready.

**Tried and dropped.** A limit for each picture (131,072 pixels) in place of one for the whole frame. After a jump, an ordinary picture of 600x600 was missing from the first frame, and many small ones could still make a frame late.

**Measurements that were wrong at first.**

- *Stops of 1 to 2 s with nothing in them* came from the measuring. The trace was written to a file, and an append to a busy disk blocked for up to 1.2 s. With the output in memory there was no such hole.
- *The top and the bottom of a page* counted as stops, because nothing moves there.
- *The first comparison was unfair.* The older program counted the ends of the page, loading and the pauses between rides as stops, and the newer one did not. The table comes from an older browser built with the new measuring code, and shows a smaller gain (interia.pl had seemed to go from 930 to 99 ms).
- *Saved copies of onet.pl and bbc.com* end in their own error screen when they are opened from a file, so instruction counts taken on them say nothing about the pages. The counts above come from copies without scripts. Earlier sections that used "a saved onet.pl" should be read with that in mind.

**What is left.** Each new style sheet still builds the whole cascade again (36 to 64 ms on wp.pl). Joining the kept parts of a layout, placing the boxes and making the display list can't be interrupted (10 to 45 ms each).

## 110. JavaScript: no single thing makes the collector stop scripts for long, and cheaper promises

`--profile pomiar` on the shared computer, load 10 to 22, so stops are in the processor time of the thread. "Before" is `main` at 8012877.

**The question.** Section 94 cut the collector's work into steps, but a step could not end inside one object. An array of millions of elements was read whole, and read again after every `push`.

**What changed**

- *Big arrays, dictionaries, maps and sets are read in parts* of 1024 entries. The collector goes on from where it stopped.
- *Putting one value into an object only tells the collector about that value.* Before, the whole object was read again. This covers `push`, `pop`, overwriting elements and fields, new keys of a dictionary, and maps. `shift` needs a new look only when the array has been read in part, because elements move from the unread part to the read one. Everything else (`splice`, `sort`, `reverse`) still has the object read again.
- *The clock ends a step, not only the count of bytes*: 2 ms, or 4 ms when a script allocates faster than the collector marks. The same number of bytes took from 1 to 14 ms, depending on where they lay in memory.
- *Weak maps lose their dead entries in steps*, and memory goes back to the system in steps. Until a weak map is clean, new objects don't take the places of its dead keys.

| Longest stop | before | after |
|---|---:|---:|
| 500,000 `push` to an array of 3 million | 16.5, 18.4 ms | 4.1 to 4.2 ms |
| 1.2 million objects, replaced one by one | 8.6, 9.1 ms | 1.1 ms |
| A dictionary with 300,000 keys, growing | 6.1 ms | 1.0 ms |
| A map with 500,000 keys | 14.9, 15.2 ms | 1.1 ms |
| A `WeakMap` with 300,000 keys, all replaced | 132, 134 ms | 4.9 to 5.0 ms |
| Buffers of 8 MB one after another | 23, 24 ms | 3.9 to 4.4 ms |
| wp.pl | 4.1 ms | 2.9 ms |
| gazeta.pl | 3.4 ms | 2.2 ms |

By the clock the two portals showed up to 19 ms earlier. Most of that was waiting for a core: with the load at 22 the clock still shows 13 ms after this change.

| Instructions in millions, whole program | before | after |
|---|---:|---:|
| 500,000 `push` | 28,209 | 2,930 |
| Objects replaced one by one | 24,138 | 3,147 |
| Map | 36,457 | 4,825 |
| Dictionary | 11,306 | 2,459 |
| Buffers | 14,866 | 6,410 |
| Our microbenchmarks | 43,539 | 43,604 (+0.1%) |

**Promises.** The two functions given to `new Promise` keep their values in fields of the function object, under private names. A promise lies in its object, and one `await` on it needs no allocation. A function with one parameter, like `resolve => ...`, can't see `reject`, so `reject` isn't made for it. `then` doesn't ask for `constructor` and `Symbol.species` when nobody has changed them.

| Instructions for one, with the loop | before | after | node 24 `--jitless` |
|---|---:|---:|---:|
| `new Promise(r => r(1))` | 3,890 | 2,300 | 1,030 |
| `.then(f)` | 3,250 | 2,370 | 1,070 |
| `await` of a number in a loop | 1,670 | 1,310 | 1,540 |
| `await` of an async function that awaits too | 5,130 | 4,240 | 2,850 |
| `for await` over an async generator | 5,800 | 4,920 | 3,750 |
| `Promise.all`, for each of 10 | 6,370 | 4,030 | 1,470 |

Our own streams gain only 6% of instructions (17,608 → 16,499 million for the page that sends 50,000 and 20,000 chunks three times), and their time stayed within the noise. So promises are not their main cost; what is has not been profiled.

**Checked.** test262 passes as before (44,496 of 44,545), and with a collection at every occasion one test runs out of time, as before. A new test changes long lists while they are being marked. Five parts of the new code were switched off one at a time, and each was noticed.

**What did not work**

- That test first missed three of the five. Its other changes had the whole list read again, which hid the fault, and its steps were too small or too big to stop inside a list.
- While weak maps are being cleaned, new objects go to the end of the tables. When that happened after every collection, the tables doubled: 32 → 46 MB for the streams page. Now a map is cleaned at once if that takes under 1 ms, and the page takes 34 MB.

**What got worse.** Memory, where a script allocates faster than the collector marks: 97 → 135 MB for the buffers of 8 MB, 128 → 151 MB for the big `WeakMap`. wp.pl, gazeta.pl, a blank page and a small page with a script stay within the noise.

**What is left.** `shift` on a long array moves all of it: 100,000 calls on 100,000 elements take 3.4 s. The last look at the entries of a weak map with unmarked keys happens in one go, so millions of them would still pass 5 ms.

## 111. The display list: places first, paint only near the window, and a first picture from the start of the page

After 103 the largest cost of a layout on long pages was the display list, built whole each time, also when a script only asked for a position.

**What is there now:**

- Building has two steps. After a layout only the geometry is found: areas, groups, the size of the page and how far each box paints. Paint commands and hit targets are made before a frame, before a search under the mouse, and before `load` is declared, because backgrounds are ordered there.
- Commands exist only for boxes within four windows of the visible part. They are made again when less than two windows remain. Boxes that move by themselves (transforms, sticky, followers of anchors) are always in. Where a box is no longer comes from a search through the hit targets, but from the geometry.
- A `data:` picture is no longer copied character by character when its address is parsed.
- In pages with vertical text or `::first-line`, where trees can't be joined, new colours are put into the finished tree (`tint.rs`), also next to `::before` and `::after`.
- A page of over 12,000 elements gets its first picture from its first 4,000. The whole layout follows right after that frame, and always before a script can ask for a position.

**Medians of 3 live runs in turns, `pomiar`, before (103) → after (without the last merge of `main`):**

| | layouts, ms | list, ms (places + commands) | PSS, MB |
|---|---:|---:|---:|
| wp.pl | 1443 → 1170 | 397 → 118 + 73 | 109.0 → 103.9 |
| gazeta.pl | 1085 → 933 | 358 → 132 + 57 | 111.8 → 112.1 |
| Wikipedia ("Polska") | 2758 → 1910 | 775 → 304 + 60 | 115.3 → 113.0 |

"After" also has work merged from `main` in the meantime, so not every millisecond is from here. The split alone, without the limit to a few windows, gained nothing on Wikipedia: nearly every layout there is followed by a frame.

**A colour under the mouse, no trees to join, `pomiar`:** on a page of 6,000 paragraphs with one vertical heading 366 to 429 → 24 to 30 ms. On Wikipedia with a `::first-line` rule added 589 to 1025 → 25 to 88 ms. What stays slow is an element whose `::before` and `::after` are both in the middle of an animation: Wikipedia has one, so with a vertical heading added a hover there still costs a whole layout.

**First content / `load`, ms, medians of 5, `pomiar`, load average 8 to 20:**

| | before | after | Chromium |
|---|---:|---:|---:|
| Wikipedia | 1012 / 3349 | 518 / 2910 | 724 / 2042 |
| gazeta.pl | 630 / 5099 | 476 / 5108 | 616 / 1246 |
| wp.pl | 521 / 2266 | 396 / 2086 | 864 / 1829 |
| GitHub | 929 / 2845 | 903 / 2609 | 1092 / 1790 |
| MDN | 251 / 1042 | 235 / 1364 | 552 / 671 |

The first content is ahead of Chromium on all five, `load` is behind on all five. On MDN it came later than before: in the one pair of traces compared, the live example's frame now starts and `load` waits for it. The first picture of Wikipedia, held still, differs from the finished page only in its scroll bars.

**What `load` waits for on gazeta.pl** is JavaScript, not styles or the network: two tasks of about 1.5 s and 3 to 4 s, with 84 % of the samples in the interpreter and 65 % under `Array.prototype.forEach`. On Wikipedia the first whole layout is still the largest piece.

**Tests.** WPT CSS: nothing fixed and nothing broken at the end. After one merge eight tests were broken, all by commands that are made later than the layout: lines whose owner had changed, first lines, fonts of a clip, backgrounds of embedded pages. An earlier version was also run with the margins cut to a tenth of a window, to provoke mistakes: nothing broken in the 13,113 tests of the first two groups; the third group didn't finish, so it says nothing. `css-fonts/font-display/font-display-change.html` passes and fails in turns with one and the same program, also without these changes.

**Together with 109.** During a layout the reader is shown the old page only when its paint commands are ready and reach two windows further. When a script asks for two layouts with nearly nothing between them, the second one has only places to show, and the reader waits for it.

**A mistake on the way.** Making the commands moved the areas once more, and whatever followed a sticky box took that as a scroll and asked for a new layout, after every frame. The page never rested. The tests of anchors showed it by never ending, and a summary that counts only finished groups hid it: 13,113 tests instead of 24,466.

**A bug found on the way:** `p:has(+ .b) .c`, `:has(> :not(.x))` and `:has(> *)` kept an old style when an element without a name in the selector came or went. The random changes of styles found it at seed 502.

## 112. Everyday pages, second round: what the first one cost, and twelve new pages

**The questions.** Did the first round (106) make gazeta.pl 8% dearer, as the live measurements said? And do its fixes hold on pages nobody had looked at?

**gazeta.pl.** A saved copy, without a network, release against release:

| Million instructions | before round 1 | with round 1 |
|---|---:|---:|
| without scripts | 735.5 | 737.4 |
| with the page's own scripts | 1204 | 1230 |
| the scripts alone | 184.8 | 184.5 |

So neither the interpreter, nor storage, nor cloning had become dearer. The 2% came from one walk over the whole document before every script, to look for new sheets. Now the parser says when it added one: 400 empty scripts among 3,000 paragraphs went from 2339 to 516 million. An animation that changes nothing in the look also built the display list again in every frame (16 lists in 6 seconds, now 1 or 2).

The rest of the live difference is not work we added. The consent script of that page goes ten times over some 700 vendors with a search inside a search, and does exactly the same ten passes in the browser from before round 1, in the one after it, and in Chrome. A pass takes about 250 ms here and 80 ms in Chrome. The profile of the loop is flat (47% interpreter, 16% searching, 9% calls back), so there was nothing cheap to win. The saved copy of onet.pl has the page's HTML, sheets and inline scripts, but no outside scripts, so it says nothing about those.

At the end of the second round, with everything merged from others, release builds on the same saved copies (million instructions, best of 5):

| | before round 1 | with round 1 | now |
|---|---:|---:|---:|
| gazeta.pl without scripts | 759 | 735 | 710 |
| gazeta.pl with its own scripts | 1200 | 1226 | 1093 |
| onet.pl | 340 | 338 | 336 |
| program size, bytes | 30,810,136 | 31,134,808 | 32,010,656 |
| memory of an empty window, MB (PSS, middle of 3) | 21.9 | 21.9 | 23.2 |

The first number moved by 3% against the table above although the program is the same, so differences of that size say nothing here. The size and the memory grew with the work of everybody, not of this round alone.

**Twelve new pages:** meteo.pl, e-podroznik.pl, biedronka.pl, castorama.pl, mbank.pl, podatki.gov.pl, um.warszawa.pl, elektroda.pl, kwestiasmaku.com, geoportal.gov.pl, otomoto.pl, pepper.pl. What they showed:

- *Hidden inputs were seen* when a page gives all inputs a `display`, as Bootstrap does: seven white squares above the search on e-podroznik.pl, a search form in pieces on um.warszawa.pl. The specification has `!important` there.
- *The browser aborted* on meteo.pl, in one visit out of about twenty. `getElementById` followed a note about an element that was freed, whose place at the end of the document was gone.
- *The scroll bar of a carousel lay over an open menu* (castorama.pl). It waited for the end of the whole stacking context, and now only for the last element of its own box.
- geoportal.gov.pl stops at 40%, because its loader needs synchronous `XMLHttpRequest`.
- pepper.pl asks both browsers for a proof of being human. elektroda.pl refused both. castorama.pl, um.warszawa.pl and otomoto.pl refused the Chromium used for comparison, so there our picture was judged alone.

**Tried and dropped.** otomoto.pl asks for the places of its elements in every frame, and half of the time went into walks through the display list. An index of the list, made at the first question, took a page with 5,000 such questions from 6644 to 697 million instructions, and otomoto.pl from 33 to 43 ms of processor time a frame to 12. At the same time 111 made places come from the geometry, without the list. That is simpler, so the index went away at the merge.

SVG pictures were also made before the frame's scripts instead of during the layout, in the hope of the numbers on meteo.pl described below. It changed nothing there, and a local page that draws such a picture in its first frame still drew nothing, so it was taken back.

**What was wrong at first.**

- onet.pl was said to cost 2.8% more. It was the advertisements (see 106).
- The missing numbers under a chart on meteo.pl looked like an effect of our refusing the position. Chrome with the position refused draws them all the same.
- The panic was first put down to a thread at the end of the program. Only the whole output, kept from twenty runs, showed the main thread.
- `git checkout --theirs` takes the whole file and not only the places in conflict. It silently threw away earlier work in `page.rs`; comparing with `main` showed it.

**What is left.** On meteo.pl the chance of rain is missing under the chart, and the map opens closer than in Chrome, without the weather on it. The numbers are SVG pictures drawn on a canvas by Chart.js. The data are there, and calling `draw()` on the finished chart shows them, so they were drawn before the pictures were ready and never again.

## 113. Pages nobody sees

**The question.** A page in a hidden tab was told that it is visible, and one in a covered window ran all its timers as if somebody watched. What does that cost, and what do pages do once they know?

**What it is now.** `document.hidden`, `visibilityState`, `hasFocus()` and `visibilitychange` tell the truth, in frames too, for a tab in the background and for a window that is covered or minimised. No frame is drawn there, so neither `requestAnimationFrame` nor `requestVideoFrameCallback` runs. Timers rest on one beat, a second apart and common to all tabs, so ten pages wake the processor once and not ten times. Chrome's exceptions hold: a page that plays a sound keeps its full pace (994 ticks of a 50 ms timer in 50 s), and one with an open WebSocket runs once a second but isn't frozen (51 ticks). Any other page in a hidden tab is still frozen after 30 s. That is stricter than Chrome, which waits for minutes, and a page may notice it. There is no `AudioContext` in the engine yet, so there is nothing to make an exception for.

One page in a covered window, seconds 2 to 17, on a computer that other work kept busy. The portals stood behind their questions about consent, which nobody answered, and each was measured once:

| page | before: core | woke per second | after: core | woke per second |
|---|---|---|---|---|
| own page: ten intervals, a chain of 10 ms timers, a frame loop | 2.00% | 170 | 0.26% | 1 |
| gazeta.pl | 0.47% | 13 | 0.19% | 1 |
| wp.pl | 5.44% | 3 | 0.00% | 1 |
| theguardian.com | 0.07% | 5 | 0.00% | 1 |

**Ten portals in hidden tabs gained almost nothing.** They already ran at most once a second and froze after 30 s: 0.0 to 0.5% of a core after 45 s, before and after. The first 15 s say nothing, 0.2 to 28% before and 0.4 to 14% after, because that is the end of loading and the adverts are different each time. Our own busy page in ten tabs went from 1.59% to 1.50% in the first 15 s. Only one run in a few stood out, with a steady 1.2% that never ended, and its cause was a film.

**A film played in the background.** An advert that was paused out of sight and that a script started later was never counted as unseen, so its decoder worked until the tab was closed. Now it rests like any other. A test sees 63 pictures become 88 without the change.

**The old picture after uncovering.** Most of it is decoding from the last key picture up to now. On that way the decoder leaves out the pictures that no other one needs: 42% less processor time for our 720p file and 23% less for the 1080p60 one, measured with the `ffmpeg` program. On the clock it is much less certain. Medians of eight tries were 205 and 226 ms before, 203 and 144 ms after with the 720p file, and 174 and 237 against 220 and 178 ms with a key picture every two seconds, where there is little to leave out. The load of the computer moves these numbers more than the change does. Up to 0.7 s is still possible when the last key picture is far away.

**What went wrong on the way.** The first version spun at 57 to 77% of a core as soon as a *blank* tab was in the background: it was given a time to wake at, and without a page nothing ever cleared it. All tests passed. Only the measurement of a covered window showed it, and now a test counts the wake-ups.

**Three causes behind `document.open()`**, found with the same test pages:
- `location = 'blob:...'` in a frame did nothing. It opens the blob now, but only for the same origin.
- A frame written in its own `load` was told of a second one, which could go on for ever. The next `load` is kept from it, as the specification asks.
- A page didn't always wait for a frame that `document.open()` had started anew, because it could look before the frame's turn to notice. One such test passed 9 times out of 24, now 24 out of 24.

## 114. Scrolling before scripts, and what made onet.pl late

**A scrolled page is painted before it hears about it.** wp.pl's scripts work through nearly all of a scroll. When a movement came between two of their tasks, our frame first gave the page another task and its frame callbacks, and only then painted: 7 ms at the median. Now the picture comes first and the page gets its turn right after it.

wp.pl, `ride 15 10` with the consent dialog and its blur removed, four pairs in turns, `pomiar`, load average 11 to 25:

| | before | after |
|---|---:|---:|
| frames over 20 ms | 145, 136, 149, 134 | 116, 103, 76, 103 |
| frames shown in 10 s | about 530 | 597 |
| median wait for a movement, ms | 18.6, 9.9, 10.6, 11.4 | 10.4, 8.5, 7.9, 8.3 |
| start of a frame between tasks to its painting, median ms | 7.3 | 0.1 |
| processor time per frame shown, ms | 22.2 to 25.6 | 22.9 to 24.3 |

The price: what a page changes on `scroll` is one frame late. On gazeta.pl, onet.pl and wp.pl the headers are held by CSS, so they don't jump. A frame later came onet's switch to a smaller header and 4 px of gazeta's at the first step.

**`scrollend` came with every `scroll`.** Some visits to wp.pl get a script that sends a report on `scrollend`, and it sent hundreds. Now the event comes once, after 100 ms without movement. Fingers that rest on the touchpad for longer than that end the scroll too early.

**onet.pl: `load` waits for JavaScript.** Tasks fill 77 to 90 % of the time before it. In three of six runs on a loaded machine one task of 2.9 to 5.9 s stood out: Sentry's session replay, which the site starts for some visitors and which copies the document with its style sheets. The same call takes Chromium about 0.1 s. Found there:

- Scripts could read the rules of sheets from other servers. Chromium answers with a `SecurityError`, so it has far less to copy. Now we do too, and `<link crossorigin>` asks the server for its consent.
- A rule's declarations were parsed anew at every access. Reading all properties of 3,000 rules didn't end in 25 s; now it takes 0.27 s (Chromium 0.21 s).
- `document.styleSheets` searched the whole document at every index and every `length`.

The same call, started by hand after `load` with a transport that sends nothing: 4.0 to 4.6 s before, 0.7 to 0.9 s now, Chromium 0.09 to 0.22 s. What is left has no single large piece: the interpreter, a layout for the first position it asks for (19 % of the samples), compiling.

**Pictures with `loading=lazy`** don't hold up `load` any more; a reader who scrolled kept putting it off.

**Late pictures on onet.pl** come from long stops of the scripts, not from a slow server or our queue: scrolled at 2,500 px/s on a loaded machine, most of the missing ones had been ordered about 50 ms before they came into view and took 50 to 250 ms. After a stop the page moves by more than a window at once, which `approach` takes for a jump. Ordering four windows ahead then was tried and didn't help: 65 pictures still waiting in six runs against 70 in six without it. It's out again. `load` in the same runs came after 8 to 16 s with both programs, so on a loaded machine the changes above don't show in it. Chromium in eight earlier runs with less load: pictures were missing at five looks of 338, `load` 1.4 to 3.1 s after the scrolling began.

**MDN's `load`** isn't later than before after all: 998 ms before, 928 ms now, Chromium 1371 (medians of 7). The spread is large, 0.8 to 2.6 s, because the page's live example is a frame that sometimes starts before `load` and then holds it up, as the rules say. In five runs of Chromium it always started after.

## 115. JavaScript: the long tasks of gazeta.pl, wp.pl and onet.pl

The goal was no task over 500 ms on these three pages. **gazeta.pl misses it**: its two longest tasks are now 0.7 to 1.05 s of processor time. onet.pl was already under, and wp.pl is at the edge.

`--profile pomiar`, a shared computer with a load of 6 to 10, processor time of the page's thread, the sampler switched on. Both builds ran in turns, three rounds. A load of more programs than cores makes these times longer than on a computer at rest. The release build was not measured. Consent dialogs were only hidden by a local script.

| Two longest tasks, ms | before (c80f240) | after |
|---|---|---|
| gazeta.pl | 2544 + 1102, 1743 + 806, 2562 + 1117 | 963 + 852, 700 + 675, 1052 + 913 |
| wp.pl | 637 + 523, 469 + 455, 310 + 272 | 505 + 316, 392 + 260, 462 + 425 |
| onet.pl | 272 + 222, 319 + 226, 339 + 311 | 374 + 298, 353 + 255, 301 + 279 |

On wp.pl and onet.pl the differences are within the noise.

**What gazeta.pl does.** Both tasks belong to OneTrust, the consent dialog. For each of 1,043 vendors it looks twice through a growing list of strings with `findIndex`: about 4 million calls of a function with two `toString`, two concatenations and two `includes`. Then it clones the list of vendors through 11 nested helpers for object spread. The `Promise` constructors seen in the first profile are only the wrappers around it.

**What changed**

- *Callbacks of `forEach`, `some`, `every`, `find`, `findIndex`, `filter` and `map` take the next element in the same frame*, without leaving the fast loop.
- *The last 16 joins of two short strings are remembered* until the next collection.
- *Fields that are not there are cached* like those that are, and so are the shapes of `arguments`. Computed string keys, `in` and property descriptors written as literals have short paths.
- *`Object.assign`, `slice` and `Array.from` of ordinary objects and arrays copy at once.*
- *`form.elements` and `form.name` walk the form and not the document*, unless some element has a `form` attribute.
- *`crypto.getRandomValues` fills the array in place.*

| Instructions | before | after | node `--jitless` |
|---|---:|---:|---:|
| The `findIndex` loop, millions | 2,847 | 1,850 | 2,432 |
| Cloning the vendor list, millions for each | 255 | 224 | 88 |
| `Object.assign` | 4,879 | 2,652 | 1,073 |
| `arguments[1]` | 3,179 | 2,346 | 830 |
| `defineProperty` with a literal | 4,615 | 2,645 | 2,812 |
| `slice` | 1,969 | 1,560 | 539 |
| `in` | 670 | 417 | 258 |

The `findIndex` loop took 432 to 458 ms in five runs, against 771 to 871 before, 557 to 709 in node `--jitless` and 243 to 287 in node with its compiler. A form lookup on a page with 18,900 paragraphs, together with a change of class: 4.05 → 0.014 ms, or 5.3 → 3.9 ms when an element has a `form` attribute.

**A fault found on the way.** Structured clone counted 2,000 levels and never looked at the stack. In a debug build a deep object sent from a worker ran out of it, which ends the whole program. It now checks the stack that is left.

**What did not work**

- A path of its own for the next key of `for-in`: nothing with 3 keys, 4% with 30. Removed.
- A pool of short vectors taken from dead objects: at most 8% on `arguments`, nothing on cloning. Removed.
- `shift` that moves the start of the array was not built. An array is a plain `Vec` in 57 places, and a type of our own would add a check to every access. A pair of `push` and `shift` costs 0.9 µs with 1,000 elements and 4.7 µs with 10,000 (node `--jitless`: 0.6 and 0.35). With 100,000 it is 60 µs, and node needs 57.

**What is left.** Against node `--jitless` we still need 6.5 times the instructions for `Array.from` of a string, 4 times for a spread call and `for-in`, 3 times for `split('')`, `freeze` and `concat`. On wp.pl an advert sorts elements with `getComputedStyle` in the comparator, about 80 ms.

## 116. Signing in

**The question.** Everybody signs in somewhere every day, and nobody had tested it. No real site was used: a local server plays a site (`localhost`) and an identity provider (`127.0.0.1` on another port, so another site). The same clicks and keys go to our browser and to Chrome 159, and both the pages and the log of requests are compared.

**What already worked like in Chrome:** a form with a hidden token, a refusal with 422, a redirect with 303 and 307, cookies with `SameSite`, `Secure`, `HttpOnly`, `__Host-` and `__Secure-`, a session that lasts after the program is closed and one that must not, a token kept by a script with a rotated refresh cookie, sign-in through another site with a code and PKCE, the same with the answer sent by a form (`form_post`), a dialog, `XMLHttpRequest` with a token from a cookie.

**What didn't:**

| Pattern | Before | Now |
|---|---|---|
| "Show password" and back | the caret jumped to the start, so `sec` + `ret` became `retsec` | the caret stays |
| `autofocus`, two-step forms | no focus, typed text was lost | like Chrome |
| Sign-in in a small window (`window.open`, `opener`, `postMessage`, `close`) | the window opened, but the two never heard of each other | works, 1 click = 1 window |
| `BroadcastChannel` and `storage` events between tabs | only inside one tab, `storage` never | works |
| `Clear-Site-Data` on signing out | ignored | removes the cookies of the site |
| A form sent to a named window, as payments do | opened in the same tab | goes to that window |

**How windows talk.** Tabs don't share a JavaScript engine, so a page never gets the other window, only an object that can send a message, go to an address, close, and say whether it is closed. The address of the other page can be read from the same origin only. `Cross-Origin-Opener-Policy` and `noopener` cut the tie. A new window starts with a copy of `sessionStorage`, because the page that comes back with the code looks for its verifier there. A tab that waits for a window it opened doesn't go to sleep.

Channels between tabs made one new leak possible: a foreign frame could have recognised itself on two sites. Channels are therefore kept apart by the site on top, like storage.

**What the first version got wrong.** A tab stood there for all the pages in it, and a review found two faults with that one cause:

- An advertisement in a frame could call `open('https://false', 'login')`, or send a form with `target=login`, and so lead the sign-in window of the page around it to a false address. Now a window remembers the origin that opened it. Only a page of that origin in that tab finds it by its name, leads it or closes it. An opaque origin has a number of its own, so it equals only itself.
- When a frame opened the window, as embedded sign-in buttons do, `opener` was the page around the frame, and the answer went there. Now it is the frame: its inbox, its origin, its address, and `null` once the frame is gone. Another page in the same frame leaves the tie, but gets no power over the window if its origin differs.

A frame can also be led by the window it opened, if both are of one origin. That order goes to the frame by mail, because sending it to the tab would have moved the whole page.

**On purpose different from Chrome:**

- Cookies of a foreign site in a frame are not sent, so signing in silently in a hidden frame answers "login required", as in Safari. Sites then use a redirect.
- A window can't lead its opener to another address, unless they are of one origin. Chrome allows it, and it is used for phishing.

**What is left.** A window can't call functions of its opener or write into the other document, even from the same origin (`opener.done()`, `w.document.write()`). HTTP Basic came later, see section 120. There are no passkeys (`PublicKeyCredential`), and no saved passwords. `Clear-Site-Data` clears cookies only, not storage. Requests carry no `Sec-Fetch-*` headers.

## 117. Keys, areas inside the page and letters while the page is busy

**The question.** The wheel no longer waited for scripts and layouts (section 109). Everything else a reader does still did: arrow keys and Page Down, scrolling an area inside the page, typing in a search field.

**What was done.**

- *Keys scroll at once, during scripts and layouts.* A page may want a key for itself, and it can't be asked in the middle of its own script. So its last answer counts: a key that nobody listens for, or that the page let scroll the last time, scrolls now, and the page hears about it afterwards. A key it has not answered yet waits. So does every key while a field has the focus.
- *Areas inside the page scroll during a layout.* The layout has already asked where they are, so they move only in the picture, go back before it continues, and are moved for good at its end.
- *The page hears about the wheel* that moved it during a script: one event for all the movements. Before, it heard nothing.
- *A letter is painted before the page's own reaction to it.* The scripts that answer a letter can take many times longer than the letter.
- *What moves on a page costs its own boxes.* Every animated frame walked the whole tree to find them. They are now remembered until the next layout.
- *No second layout after a layout forced by a script.* The list of a forced layout has no paint commands yet. An animation took that for a list it could not change, and asked for a new one. On Wikipedia, where a dot pulses, every forced layout was paid for with another 14 to 27 ms.
- *The element under the wheel* is looked up only when somebody listens for the wheel.

**The live pages**, 1280x860, profile `pomiar`, on a shared computer, `main` and this work in turns. Wait from the movement to the finished picture, medians of the rounds:

| | arrow held, 95% before | now | worst before | now | wheel, worst before | now |
|---|---|---|---|---|---|---|
| gazeta.pl (4 rounds) | 290 ms | 21 ms | 423 ms | 46 ms | 80 ms | 34 ms |
| onet.pl (4) | 31 ms | 21 ms | 56 ms | 37 ms | 121 ms | 31 ms |
| wp.pl (4) | 38 ms | 39 ms | 62 ms | 79 ms | 134 ms | 34 ms |
| Wikipedia, "Polska" (8) | 78 ms | 56 ms | 108 ms | 77 ms | 86 ms | 85 ms |

The arrow on wp.pl got no better: the worst waits were 61, 77, 63, 51 ms before and 45, 113, 155, 40 ms now. The portals were measured just before the last change (the element under the wheel), Wikipedia after it.

**Letters**, eight a second, wait until each is seen, medians of 4 rounds:

| | median before | now | worst before | now |
|---|---|---|---|---|
| onet.pl | 40 ms | 19 ms | 106 ms | 46 ms |
| gazeta.pl | 157 ms | 194 ms | 441 ms | 719 ms |
| Wikipedia | 1,082 ms | 1,111 ms | 1,457 ms | 1,194 ms |

Only onet.pl gained. On Wikipedia a letter waits for the scripts of the letters before it: the first ones load the search, and then each makes several layouts of the whole page (36,000 boxes, 45 to 80 ms each) because a hidden element changes its style. That needs layouts that cost as much as the change.

**At rest.** Wikipedia with its dot: 3.5 to 4.5% of a core, before 10 to 12%. For 20 s after the ride and the letters: gazeta.pl 35% (before 50%), Wikipedia 21% (23%), wp.pl 19% (20%), onet.pl 11% (11%).

**Chrome**, headless, without a graphics card, one run each (on Wikipedia the arrow and the letters were measured twice), consent dialogs removed by a script. Its times end when the picture is presented, ours when it is finished in memory, so ours leave out a part of the way, and small differences mean nothing:

| | arrow, 95% | arrow, worst | letters, median | at rest, 20 s |
|---|---|---|---|---|
| gazeta.pl | 52 ms | 63 ms | not reported | 12% |
| onet.pl | 56 ms | 64 ms | 26 ms | 18% |
| wp.pl | 89 ms | 107 ms | no field found | 64% |
| Wikipedia | 38, 55 ms | 45, 70 ms | 42, 59 ms | 9% |

The scripts and adverts of a portal differ from visit to visit and between browsers, so the numbers at rest don't show who is better at the same work. Typing on Wikipedia is where Chrome is far ahead, and gazeta.pl at rest takes us three times as much.

**What got worse.** A page that changes its mind about a key sees one step of scrolling before its answer counts. A script that measures the scroll position in its own `wheel` listener hears about the movements made during another script late, and all at once.

**What it costs.** Nothing measurable. An empty window holds 25.7 MB with and without this work and shows its first frame after 33 to 43 ms on the loaded computer. Loading and scrolling copies without scripts takes 2,394 M instructions on Wikipedia (before 2,394), 2,809 on onet.pl (2,792) and 3,303 on bbc.com (3,398). The pictures of Wikipedia and bbc.com are the same to the bit; on onet.pl `main` differs from itself as much, where the page moves.

**What still waits.** The browser's bar, and frames that scroll by themselves, wait for the end of a layout that is being made: mostly under 100 ms, several hundred for the first ones of a very long page. Clicks on the page wait for its script, because the script may be changing what is under the mouse.

**Together with section 114**, which shows a page moved by the wheel before its scripts hear about it. The tables above come from before the two were put together. Six rounds each, worst wait with the arrow held, medians: onet.pl 65 ms apart and 53 ms together, wp.pl 129 and 73 ms, gazeta.pl 52 and 66 ms.

**Tried and not taken.** The same order, picture first and scripts after, for every frame of a glide, which is how keys scroll. The worst wait with the arrow held went from 53 to 41 ms on onet.pl and from 66 to 44 ms on gazeta.pl, but from 73 to 80 ms on wp.pl. Six rounds are too few to tell this from noise.

**Measurements that were wrong at first.**

- *Keys that a script held up were not counted* by the drive command, which took "no new picture" for the end of the page. The older browser looked better than this work until that was put right.
- *Chrome on gazeta.pl looked perfect*, because the consent dialog had locked the page and nothing moved.
- *Three rounds on Wikipedia said that the wheel got worse* (worst 111 to 151 ms, before 67 to 98). Eight short rounds in changing order said that nothing had changed.

## 118. Films: fewer copies, nothing painted behind them, and no graphics card

**The question.** A playing film cost up to 1.7 cores. Is it the copying, the painting, or work for a graphics card?

**Copies.** A picture went from the decoder's memory to a buffer of ours, from there into the frame (over a background painted twice) and from the frame into the window. For 1080p each pass goes over 8 MB, and the memory is the limit, not the processor: six threads copy as fast as one and burn more than twice the time. Now the browser reads the picture straight from the decoder's memory into the window, as long as nothing lies over the film. Otherwise it goes through the frame, painted by one thread. The decoder gets the place back when the picture has left the screen.

**Nothing behind a film.** Dailymotion keeps a still photo behind its film and a large blurred glow around it that grows and shrinks at the full 60 frames a second. The photo was scaled and painted in every frame, and then the film covered it: 24% of all painting. Each strip of the picture is now cut around the film, and in the middle painting starts with the film. Rows with round corners are still painted whole. Also: opacity goes into the scaling of a magnified layer instead of a second pass (pixels differ by at most 1 of 255), a shadow computes its error functions once per row and column, and a full repaint starts at 85% of the window instead of 60%. Painting on Dailymotion went from 29 to 18 ms of processor time per frame with the first of these alone.

Percent of one core for the browser and its decoder, old and new build in turn, on a computer other work kept busy (load 9 to 18). No picture was dropped:

| | before | after | browser alone |
|---|---|---|---|
| 720p30, 1280x800 | 42 | 26 to 27 | 21 to 5.5 |
| 1080p60, 1920x1160 | 169 to 186 | 97 to 100 | 85 to 92, now 19 to 21 |
| own page: 560 px film, photo behind, growing glow | 113 to 125 | 68 to 86 | 93 to 103, now 50 to 60 |
| Dailymotion, the same film | 148 to 149 | 119 to 133 | 137 to 139, now 109 to 123 |

Dailymotion is the least certain row. Its adverts are different each time and are painted too: builds from this work measured half an hour apart gave 117 and 210% for the same code. Half of a core there is the page's own thread. Memory while 1080p60 plays: browser 72 MB before and after, decoder 109 and 95 MB. Paused: 65 to 73 MB before, 57 MB after.

**The graphics card: not now.** A prototype outside the browser (`wgpu` 27, Vulkan, a separate graphics card) uploaded the three planes, converted them in a shader and laid them over a page. A second scene had a 564 px film, a magnified glow and two layers of a page. It drew into a texture and never showed anything in a window, so these are the best numbers a real one could reach:

| | |
|---|---|
| processor per frame, 1080p60 | 1.0 to 1.4 ms (6 to 8% of a core) |
| processor per frame, film with glow | 0.5 to 0.6 ms (3 to 4% of a core) |
| memory of the process | 78 to 110 MB, 1 MB before the card is opened |
| until the first frame | 217 to 500 ms, 180 to 300 ms of it processor time |
| memory of the card | 42 MB |
| size of the program | 7 MB |

- The conversion costs our decoder about 38% of a core at 1080p60, so a card would bring that film from about 100% to about 70% at best, and 720p30 by a few points.
- The glow would gain more, about 30 points. But it is laid between other parts of the page, so all of the page would have to be composed by the card: a second painter that has to give the same pixels as the first, with new uploads whenever the page changes.
- It would more than double the memory of the browser on such a page, and lightness comes before that. A blank tab would pay nothing if the card were opened only for a film. This was seen in the prototype (1 MB without the card) and not measured in the browser, because the code was left out.
- Without a card (an empty list of drivers) asking for one fails cleanly, so the painter we have would have to stay anyway.

Worth another look when 4K films or a laptop on battery matter. Power was not measured. An idea not tried: a Wayland subsurface that takes the planes as they are, so the compositor converts them without `wgpu`.

**What didn't work.**
- Painting straight in the frame alone gave nothing for a film that fills the window, because that always took the way of a full repaint.
- Writing past the caches (`_mm256_stream_si256`) in the decoder: 104 to 110% of a core with it, 105 to 108% without. Dropped.
- The first test of the short way to the window could not fail: its film was 160x90 in a 320x240 element, so the short way was never taken. Then it compared two pictures that had both lost the same place. Switching the repair off on purpose showed both.

**Two older faults found on the way.**
- *A jump to a place that hadn't come yet lost a picture.* Moving a silent film before playing it could hang for ever at "seeking", or show a later key picture: a jump to 3 s led to the picture of 4 s. The sign that tells a waiting reader to give up also hit the first read at the new place, and that read was the picture all others build on. With sound it was often a packet of sound that got lost, so nobody noticed.
- *A looping film in a covered window sometimes woke its decoder for a second*, about 16 pictures nobody saw. The jump back to the start came while the clock was telling the page of the end, and the clock took it for a need of the decoder. A test caught it on a busy computer. It now asks whether the decoder rests instead of waiting a fixed time.
- *A resting film counted one picture too many.* `a_film_played_in_the_background_rests` went on failing, about once in many full runs, and the reason first given here for it was wrong. Nothing woke the decoder. Between the moment it is sent away and the moment its line is cut, a little later, a picture could still come in. It lay there until the film reached its end, where the clock stops dozing until the page jumps back, and was then shown. The test looked for 1.5 s and the end came after 1.96 s, so it failed only when the computer stretched the wait. 60 runs under load on purpose never showed it. With the gap widened to 50 ms and a look of 2.5 s, 60 of 60 runs failed, and none of 60 after the repair: a decoder that is sent away ends its turn, so whatever it still says is old. The test looks for 2.5 s now, and another one hands over a late picture directly.
- *The bar went on saying "loading" when a film was the last thing a page waited for.* The red line and the ✕ in place of the reload button stayed until something else changed the bar: every time on a page with a film and no scripts, now and then on others. Events of films don't repaint the bar, which was done here to save work, and one of them ends the waiting. It showed as a test that failed once on a busy computer, with different pixels in the toolbar (`a_film_that_skips_the_page_looks_the_same`). The test was right.

## 119. Synchronous requests, frames that keep their page, and `arguments` without an object

**The long tasks of gazeta.pl.** The goal of 500 ms is still missed. Processor time of the two longest tasks, the previous build and this one in turns, `--profile pomiar`, a shared computer with a load of 5 to 9:

| ms | before | after |
|---|---|---|
| gazeta.pl | 727 + 662, 1045 + 727, 823 + 704 | 617 + 427, 753 + 606, 1031 + 539 |
| wp.pl | 382 + 288, 551 + 451, 379 + 328 | 216 + 180, 412 + 288, 259 + 193 |

On gazeta.pl the two together went from 1,563 to 1,324 ms on average, but the longest one of the third round was worse than before, so three rounds don't settle how much was gained. The release build doesn't help: with the code of section 115 and a load of 14 to 17 it needed 1031 + 749, 1052 + 813 and 1090 + 737 ms. Nothing was measured on a computer at rest.

- *`arguments` that is only read by index or asked for its length makes no object.* The helpers that compilers write for object spread do just that.
- *`Object.getOwnPropertySymbols` of a plain object answers at once.*
- Cloning the vendor list: 224 → 183 million instructions for each (node `--jitless`: 88). The helper for spread of an empty object: 3,160 → 1,027 (779), with one source 15,048 → 12,191 (5,811).
- *Copying shape and fields at once doesn't apply here.* The engine does it for real spread syntax. These helpers are compiled to `Object.keys`, `forEach` and `defineProperty` with a callback for each key, and what is left is spread over all those calls.

**Synchronous `XMLHttpRequest`.** Firefox ran a nested event loop during such a request, and for years `load` handlers, timers and promises of the page ran in the middle of a script that thought it was alone (Bugzilla 521894, 749145, 1168781). We have no such loop. The script's thread waits for its own answer on a line of its own, and the page can't run anything because its engine is still busy. The browser goes on as in any long script: the reader scrolls what is painted, closes the tab or leaves, and leaving ends the wait.

- One task waits at most 30 s for all its requests together. Then the request fails with an error. Chrome once had a limit of 10 s for each request by mistake (crbug.com/844268), and WPT has a test against it, which took 12 s, so our first limit of 10 s was wrong too.
- *A page that nobody looks at gets 1 s.* All tabs share one thread for scripts, so its wait holds up the tab being read. That goes for a hidden tab and a covered window, with their frames of any origin. All hidden pages together get no more than that 1 s either, and what was used comes back ten times slower, so they can take a tenth of the time at most. A page that used up its own second is refused, before anything is sent, until it has asked for nothing for 10 s. A refusal is a plain `NetworkError`.
- *The page counts as hidden the moment the reader goes away*, also in the middle of a request. A server that never answers, and the reader goes to another tab, opens a new one, or covers the window: the wait went on for 0.99 s each time, from the page itself and from a frame of another origin. Two hidden tabs that ask in a loop, and a timer of 10 ms in the tab in front: it stood still for 1.02 s at most, and for 1.5 s of 8 s altogether.
- What it costs: the page in front can still hold up everything for 30 s while the reader stays with it. A page that loads in a background tab may need more than 1 s of synchronous requests for that.
- *Such a page loads again when the reader comes to it*, unless it has been seen before. geoportal.gov.pl opened in the background lost one of its modules and never started, however long the reader then waited. A script stopped in the middle can't be put aside until the reader comes, so the page begins anew, now with all the patience. The first load is lost, and an address that works only once would not survive it.

WPT `xhr`, with the server of WPT: 194 → 273 of 416 files pass whole, 1,465 of 2,123 subtests.

**Frames that keep their page.** geoportal.gov.pl was said to stop at 40% for want of synchronous requests. That was wrong: with them it stopped at 37%. Its application is made with GWT, which puts a frame with `src="javascript:''"` into the page, opens its document with `document.open()`, and keeps all its code there. We went to the `javascript:` address later and threw that document away, code included. Now `document.open()` ends any way to another page, as the standard says. The map, the menus and the tools appear.

The map of Poland itself stayed white even then; section 122 tells why. And it starts slowly. The page adds 100 boxes to the list of layers and asks for a size, about 280 times in one task, and each time we lay out again and compute the places of all boxes, up to 17,000. With a load of 15 two tasks reached the limit of 10 s, 7.9 s of it layout, and the list stayed empty. With a load of 9 the longest took 5.5 s and the list appeared. One run each.

## 120. Everyday pages once more, and signing in to a router

**The pages.** One of each kind that people open every day: a recipe, local news, a city timetable, a school, trains, a parcel service, an online pharmacy, football results, a shop with filters, a forum, a clinic, a school register. Each was opened in ours and in Chrome 159 in a window of the same size, the computed styles and places of its elements were compared, and then the same clicks and letters went to both. No consent was given: the dialogs were hidden with a local script. No form was sent.

**What was wrong,** all of it general:

| Seen as | Cause | Now |
|---|---|---|
| The header of the clinic scrolled away | `<app-root><header>`: an inline element broken up by a block was taken for the area in which `sticky` holds | sticks like in Chrome |
| Advertising tiles of the results page lay on top of each other | `getComputedStyle().top`, `right`, `bottom`, `left` gave `auto` or a percentage, where scripts expect the used pixels | the same numbers as Chrome's on the test page |
| A shop's grid had no columns | `grid-template: … var(--x) / …` was dropped whole, because the `/` of a comment was counted as the divider | tokens are counted, not letters |
| No worker started on any `http` page | the worker's globals copied `navigator.locks` and `storage`, which such pages don't have | workers start |
| Text in the fields of the train search about 6 px too low | Bootstrap gives a field a line as tall as its box and padding on top, and the text was centred only when there was room to spare | in the middle, as Chrome does it, also when the line is taller than the field |
| Found by the script tests | the root element could be `inline` (`<foo/>` in XML), and the fix of the sticky header made its `width` `auto` | the root is always a block, as the specification says |
| The caret as tall as the field | it had the height of the line | it has the height of the font |
| Placeholders darker than intended | the old name `::-webkit-input-placeholder` was ignored | works |

Suggestions, calendars, menus and filters answered to the mouse and the keyboard as in Chrome on every page where both could be tried (trains, pharmacy, local news, forum). The filters of the shop and the timetable were checked in ours alone, because Chrome got an error page there.

**What is left.**

- The clinic runs Angular's change detection and some fifteen advertising scripts in every frame: 95% of a core at 2–24 frames/s, where Chrome needs about 10%. One pass takes about 40 ms against 1.7 ms. The profile is flat, 44% of it is the interpreter's main loop. This is the distance between an interpreter and a JIT, and no small change will close it.
- There the row "Dla pacjentów" stands elsewhere than in Chrome, and the shop reports one `undefined (reading 'prototype')` in an experiment script. Neither cause is known.
- The pharmacy once scrolled at 13 frames/s. Repeated on a quieter computer it gave 48–60, so that was the load of the other work and not a fault.
- Refused to us by protection against robots, and left alone: forum.purepc.pl, morele.net, 4programmers.net. przepisy.pl refused both browsers.

**HTTP Basic.** Until now a router showed only its "401". Now the reader is asked, by our own interface.

- The question comes only for the page of a tab, after the server's answer has taken its place there, so it never stands over somebody else's page. Pictures, frames and scripts can't cause it. Frames of the same origin can't either, which Chrome allows.
- It shows the whole address with the port, broken into lines if it is long, because the end says whose it is. The `realm` is not shown: it is text of the server, and has been used to ask for other passwords. On an unencrypted connection it says that the password can be read.
- The login belongs to one origin: scheme, host and port. It lives in memory only, and goes away with the program, with a refusal, and with deleting cookies.
- **Stricter than Chrome.** Chrome's rule lets a page from the internet use a login it doesn't know, for example with `<img src="http://192.168.1.1/reboot">`. Ours goes only with requests of the origin's own pages, in frames only if everything around them is of the same origin, and with links that the reader follows. A form of a foreign page doesn't get it. What still works for an attacker is a plain link, as with `SameSite=Lax` cookies.

A login refused after a sent form asks again with GET, so the form has to be sent once more. A server with two different realms asks again when the reader moves between them. `Digest` is not supported. Tested with two local servers and made-up values. Taking out any of five parts of it (who may ask, which origin, only Basic, waiting for the reader in another tab, the words after a refusal) makes the test fail.

## 121. At rest, and in a real window

**The question.** Section 117 said that gazeta.pl at rest takes us 35% of a core and Chrome 12%, and that letters there got slower. All numbers on scrolling came from `--drive`, which has no screen. `tools/window.py` opens browsers in a real window on a hidden screen, measures them at rest, and moves two fingers on a touchpad. It runs on a bus of its own, so it can't touch the reader's windows.

**Letters and the arrow on gazeta.pl are not worse.** Nine rounds in changing order, most of them started on a quiet computer, medians of the rounds:

| | arrow, 95% | worst | letters, median | worst |
|---|---|---|---|---|
| `main` with section 114, without 117 | 33 ms | 53 ms | 65 ms | 263 ms |
| section 117 without 114 | 19 ms | 45 ms | 222 ms | 776 ms |
| both | 28 ms | 50 ms | 56 ms | 300 ms |

The slow letters were real, but only before the two works were put together.

**What gazeta.pl does at rest.**

- *The 35% were no rest.* Those 20 s came right after scrolling, which makes the page load adverts for another 15 s. Then it takes 5 to 9%.
- *After a minute the page opens itself anew* at `/0,0.html`. That is the peak in the table below, in Chrome too.
- *Then a loop asks 233 times a second* whether `pp_gemius_identifier` exists. It gives `setTimeout` an undefined delay. Nobody can see it, and Chrome runs it as often (2,340 calls in 10 s, we 2,361). The page's own code takes 8 ms of each second, we took 75.

**What was done.**

- *A frame that nobody touched gets no turn.* Each wake-up of a page took every frame's page out, asked its scripts and put it back, and gazeta.pl has 21 frames. A frame now remembers that it had nothing to do until its page, scripts or size change.
- *In a real window the reader gets pictures also during a frame's own layout.* The window asked for one picture at a time and took the request back only after that layout. So the page could be moved during it, but nobody saw that. Now the reader's movement may ask for another one. The page's own scripts still may not, because the window would draw more pictures than the screen shows.

| | before | now |
|---|---|---|
| 30 idle frames and a 4 ms timer, 20 s | 4,150 M instructions | 770 M |
| the same without frames | 149 M | 148 M |
| gazeta.pl from 95 s to 115 s, `--drive`, 3 rounds | 7.4, 7.7, 7.6% of a core | 3.5, 4.4, 3.4% |

**Rest in the window**, gazeta.pl untouched, its consent dialog open, 2 rounds, % of a core:

| seconds | 10-30 | 30-50 | 50-70 | 70-90 | 90-110 | 110-130 | mean |
|---|---|---|---|---|---|---|---|
| before | 2.8, 1.2 | 0.6, 0.6 | 1.1, 7.2 | 26.5, 20.6 | 5.2, 4.8 | 4.9, 4.3 | 6.7 |
| now | 1.0, 1.0 | 0.4, 0.5 | 12.3, 5.2 | 8.5, 15.8 | 3.7, 4.2 | 4.1, 4.0 | 5.1 |
| Chrome | 18.0, 17.6 | 2.4, 2.4 | 13.6, 14.4 | 14.1, 35.5 | 6.3, 18.5 | 0.8, 14.5 | 13.2 |

Chrome counts with all its processes. In one round of two it ended lower than we do.

**The ride in the window**, 8 s at 900 px/s, medians of the rounds. The computer was fully taken by other work, so only the comparison counts:

| | pictures apart, 95% before | now | worst before | now |
|---|---|---|---|---|
| Wikipedia, "Polska" (6 rounds) | 67 ms | 59 ms | 124 ms | 98 ms |
| gazeta.pl, consent refused (8) | 41 ms | 40 ms | 73 ms | 65 ms |
| bbc.com, 6 s after it opened (6) | 25 ms | 25 ms | 46 ms | 41 ms |

On bbc.com the page is still loading 6 s after it opened, and the difference is in how long the first picture takes. In three rounds of six it came 726 to 888 ms after the first movement, now 62 ms at most in all six. Six rounds are few for something that happens in half of them. The table doesn't show it, because the tool counted gaps from the first picture; now it counts from the first movement. Chrome, in the same rounds, stood still for 2.3 to 2.7 s in every one.

**What it costs.** An empty window: 26.9 MB before and 27.1 MB now, first frame after 48 and 44 ms (8 starts on the loaded computer; "now" also holds section 118).

**What still waits.** The aim, 95% of pictures within 17 ms, is not reached on any of these pages. On Wikipedia a layout can't show anything at its end: 33 to 41 ms for the geometry of 36,000 to 44,000 boxes, then commands and painting. The page asks for about 30 such layouts in 8 s. On gazeta.pl no single thing is left: painting takes 9 ms under this load (4 to 5 on a quieter computer), and a picture waits about 6 ms for its turn.

**Tried and not taken.** Again the picture before the scripts in every frame of a glide (section 117). In the window it changed nothing on Wikipedia in five rounds. The gaps between pictures measured for it with the arrow were worthless, see below.

**Measurements that were wrong at first.**

- *`--drive` drew a gliding page only when a key came*, every 33 ms, while a script ran. A window has a screen that asks for pictures in between. The drive command now has one too, so its gaps with the arrow can't be compared with older ones.
- *`--drive` never showed the fault with the requests*, because only the window has them.
- *The first two rounds on Wikipedia said 37 ms instead of 70.* Six rounds said 59 instead of 67.

## 122. The order of what happens, the place of a link, and a design for WebAssembly

**A white map.** On geoportal.gov.pl the neighbours of Poland appeared and Poland did not. The page shows its layers, sets a timer of 300 ms to check them again, and meanwhile hears fifteen descriptions of layers; one of them hides the map until that check. All fifteen answers had been waiting since long before, behind one long task. Chromium runs what became ready first, so the timer comes last and the map returns. Our window takes results from the network for 12 ms at a time and then lets scripts work, and there a timer that was already due overtook answers that had come seconds earlier. Now *a timer waits behind everything that came before the moment it was set for*. It is one queue in order of time, so nothing can wait for ever. The map appeared in 3 of 3 loads, before in 0 of 3, taken in turns with a load of 25, and it looks like the one in Chromium. The rule holds for every page. Workers kept this order already.

**Ticks that were not there.** On the same page ticked boxes were plain blue and the list of languages had no arrow. Both marks are a turned rectangle, painted in coordinates of its own and then moved into place. How much of such a group is made was limited to the surroundings of the clip, but in the coordinates of the screen, so far from its origin and in a small clip the group was cut away. The limit now lies around the point that is seen. It concerned any page with something moved, turned and cut by a small box, and the older builds that were checked had the same fault. Planes with perspective keep the old limit.

**The place of a link.** `getBoundingClientRect`, `getClientRects`, `offsetWidth` and `offsetTop` of an inline element looked through the lines of the whole page. Now they look at the lines of the block around it. A page with 4,000 paragraphs, asked about 400 links, three rounds in turns:

| ms for 400 calls | before | after |
|---|---|---|
| `getBoundingClientRect` | 942–1133 | 3.3–6.4 |
| `getClientRects` | 846–1076 | 3.8–4.2 |
| `offsetWidth` | 1366–1743 | 1.4–4.4 |
| `offsetTop` | 1429–1799 | 1.7–4.7 |
| `offsetParent` | 2.3–6.0 | 0.8 |

Asked about all 4,000, the old one was stopped at the limit of 10 s. The short way was compared with the long one on wp.pl, gazeta.pl, onet.pl, Wikipedia, GitHub and geoportal.gov.pl: 5,610 questions, and never a line missed.

**Which built-ins pages really call.** Counted on one visit each, with a load of 20. The things that were slow in small tests (`freeze`, `split('')`, `concat`, spread in calls, `for-in`) take from a few to about 50 ms of a visit, so they stay as they are. What costs is the layout that a question forces: of the 733 ms that wp.pl spends asking for sizes, 726 are in a few long calls, and on gazeta.pl 757 of 759 ms of its test for overlapping. `JSON.parse` takes 444 ms on onet.pl in 589 calls, but on 750 KB of objects we need 10.5 ms and node `--jitless` 7.5, so there is little to win.

**Long tasks, once more.** The three longest tasks in ms by the clock, three rounds in turns with a load of 23 to 35, this build with the film work of main against the one before:

| | before | after |
|---|---|---|
| gazeta.pl | 1830 + 981 + 452, 4041 + 2683 + 693, 1096 + 737 + 272 | 1659 + 1177 + 311, 1928 + 1445 + 420, 1068 + 698 + 215 |
| wp.pl | 537 + 401 + 358, 540 + 254 + 252, 587 + 268 + 257 | 347 + 303 + 259, 854 + 260 + 205, 420 + 272 + 219 |

Too noisy to claim a gain, and the goal of 500 ms on gazeta.pl is still missed.

**WebAssembly, a design. Nothing is built yet.**

*Who needs it.* Few pages, but those can't do without. According to the [Web Almanac 2025](https://almanac.httparchive.org/en/2025/webassembly) 0.35% of sites use it on the desktop, and 2% of the first thousand. Half of the modules are under 14 KB, nine tenths under 381 KB, the largest has 234 MB. About 80% use bulk memory and 20% sign extension. Our own look, with Chromium, no login, 12 to 14 s for each front page: of 20 sites only Google Earth (its own engine, in a folder called `multi-threaded`, and CanvasKit) and Spotify (a module of 286 bytes) started any. wp.pl, gazeta.pl, onet.pl, Allegro, YouTube, Google Maps, GitHub, OpenStreetMap, WhatsApp, Figma, Photopea, X, Twitch, Reddit, OLX, CDA, Excalidraw and Squoosh started none there. Workers and frames in other processes were not seen, and neither was anything behind a login or a click, which is where Figma and Squoosh would need it.

*What others learned.* [Wizard](https://arxiv.org/pdf/2205.01183) runs the bytes of the module as they are, with a side table for jumps that adds 30%, where translations take 2 to 4 times the size of the code; wasm3, which translates, is 2 to 3 times faster than most other interpreters and about 10 times slower than optimised machine code. [wasmi](https://wasmi-labs.github.io/blog/posts/wasmi-v0.32) began with a stack machine and had to rewrite it for registers, which gave 1.7 to 2.2 times on CoreMark; it translates a function only when it is first called.

*Our own probe*, thrown away afterwards: one loop of 20 million rounds with a load, a store and arithmetic, safe Rust, a load of 35, three rounds.

| | s |
|---|---|
| machine code from Rust | 0.04–0.07 |
| operations of 8 bytes on registers | 0.72–1.19 |
| the bytes of the module as they are | 3.70–4.52 |
| the same loop in JavaScript, our engine | 5.37 |
| the same, node `--jitless` | 3.99 |
| the same, node with its JIT | 0.09 |

So registers, five times faster than running the bytes here, although Wizard shows a smaller gap in a language with free control of the machine. One loop flatters both: it fits in the cache and calls nothing. For whole programs I expect 10 to 20 times slower than Chrome.

*The plan.*

1. A part of `rf-js`, not a crate of its own and not a dependency: functions, errors, the collector and `ArrayBuffer` are shared. No `unsafe`, as in the rest of the engine, so every access to memory is checked.
2. The whole module is read and validated at once, because `compile` has to report errors. One walk, keeping only the bytes and where each function begins. A function is translated when first called. A module of 10 MB of which a tenth runs then costs its 10 MB and 2 to 4 more, not 40.
3. Operations of 8 bytes: a code and three registers of 16 bits, or two and a small constant. Local variables and the stack become registers of one shared array of `u64`. Joined operations only where a measurement of real modules asks for them: a comparison with its jump, arithmetic with a constant, an address with an offset.
4. A loop of its own, next to `sprint`. A shared one would make both slower, since the compiler already can't keep the state of the large one in the processor's registers. Shared are the limit of time, the `pause()` that lets the window live, and the limit of memory, asked at backward jumps and calls.
5. The memory is the `Vec<u8>` of an `ArrayBuffer`, the only copy. The loop borrows it while it runs and gives it back before every call to JavaScript. `memory.grow` detaches the old buffer, as the standard says.
6. Calls between functions of a module don't use the stack of the process, so deep recursion ends with a `RangeError` and not with a crash.
7. Order: the MVP with sign extension, bulk memory, conversions that saturate, several results and reference types; then `compileStreaming` and modules sent to workers; then exceptions; then SIMD, one operation at a time in plain Rust. Threads need memory shared between threads, which can't be done without `unsafe` or an atomic operation for every byte, so they stay out, and `crossOriginIsolated` stays `false`, which is how pages learn to take their other version. Garbage-collected types come last.

*What it should cost and give.* My estimates, to be checked: 5,000 to 6,000 lines, 250 to 400 KB of the program, nothing in memory and nothing at the start until a page asks for it. Tests: the official suite of the standard, then `wasm/jsapi` from WPT, damaged modules on purpose as with films, and the WebAssembly part of JetStream 3. It is worth stopping after step 3 if CoreMark is not at least three times faster than the same program in our JavaScript.

*What it won't give.* Google Earth and large games will be too slow to use, and Earth needs WebGL too. The gain is for small modules: passwords, compression, pictures, documents.

## 123. Films on a canvas, sound without a container, shadows, and the three browsers next to each other

**`drawImage` and `createImageBitmap` take a film.** Pages make previews and thumbnails this way, often from a film that is never on the page. Ours makes no pixels for a film nobody sees, so the script now asks for them: the player remembers the size for two seconds, and a paused film decodes its picture once more. The first call waits for that, at most 300 ms, and draws nothing when that is too short. A film drawn small is halved step by step first, like photos, so it doesn't flicker with single pixels.

**What another server sent stays secret.** A canvas with such a film can't be read, unless the server agrees (`crossorigin`). An address that leads to another server and back counts as foreign too, because the other server chose where it ends. Pictures had this gap before: `<img>` looked only at the last address. The request now carries a mark that `Client` sets.

**MP3 and AAC without a container in `SourceBuffer`.** Such frames say nothing about time, so they are heard in the order in which they come, and `mode` can't be `segments`. ID3 tags, the frame that only describes the file, and up to 128 kB of rubbish are skipped. 40,000 damaged files ended without a crash.

**`mediasource-duration.html` passed 3 or 4 times out of 12, now 11 of 12.** After a shorter `duration` the page asked whether the film stands beyond the new end, but the player had sometimes moved it there already. Now it asks first. The one failure left was not looked into.

**Shadows of boxes.** Each pixel of a blurred shadow was counted anew in every frame that touched it. Now it is counted once. How dark a pixel is depends only on the distance from the edges, so the four corners with one row and one column between them are enough for a box of any size, and boxes with the same corners and blur share them. One byte per pixel will do, because painting rounds to 1/255 anyway. At most 512 kB is kept for one shadow and 4 MB for all, and only while the last frame uses them. Larger ones are counted each time.

A page with nine cards of 380x180 px, corners of 12 px and a blur of 40 px, all of it painted again in each frame, millions of instructions per frame without the 2.8 for the rest of the page:

| | |
|---|---:|
| before | 270 |
| kept, pixel by pixel | 39 |
| kept, a stretch at a time | 9.5 |
| kept, a true blur | 9.2 |

The memory of that page went from 29.4 to between 29.7 and 30.0 MB.

*First with the same pixels, then with better ones.* The first version gave exactly the old pixels: 0 of 3.8 million were different. Only then did a look at the picture show that the old ones were wrong. The distance from a round corner was a rough one, and it jumped where the corner begins, so large shadows had square seams at their corners. Now the shadow is what the specification asks for, a box under a Gaussian blur: exact along the rows, and down the columns a sum of strips that are thinnest at the tip of a corner. Six kinds of boxes are within 1.5 of 255 of a slow reference from a blur of 5 px up. Against Chrome, on a page with seven kinds of shadows:

| | before | now |
|---|---:|---:|
| mean difference of 255 | 1.92 | 0.65 |
| pixels more than 8 apart | 7.06% | 0.06% |

What is left are single pixels on round edges.

*What didn't work.* Adding the width of a pixel to the blur made straight edges worse, 8 of 255 instead of 4 at a blur of 2 px, because they lie on whole pixels already.

**Next to the others again.** The same way of measuring as in section 101: local pages, no windows, no graphics card, no sound, whole process trees, release build, the three browsers in turn. The computer was busy (load 21 to 30), the same for all. The middle one of three runs:

| | Rustafari | Chromium | Firefox |
|---|---:|---:|---:|
| 720p30 H.264, part of a core | 24% | 23% | 106% |
| 1080p60 H.264 | 105% | 88% | 161% |
| 720p30 drawn on a 640 px canvas | 54% | 54% | 119% |
| Memory (PSS), 720p30 | 106 MB | 390 MB | 703 MB |
| Memory (PSS), 1080p60 | 169 MB | 444 MB | 696 MB |
| Memory (PSS), canvas | 94 MB | 844 MB | 668 MB |
| Dropped of 480, 1080p60, three runs | 0, 0, 0 | 12, 1, 2 | 20, 15, 20 |
| First counted picture after `play()`, 720p30 | 52 ms | 6 ms | 156 ms |

In section 101 it was 45% against 20% at 720p, and 164% against 82% at 1080p60. Now 720p costs the same as in Chromium with about a quarter of the memory, and 1080p60 still a fifth more. The first picture comes 30 to 50 ms later than in Chromium, because our decoder starts only when somebody wants to see the film.

This doesn't say how it is in a window. There the others decode and compose with the graphics card, and all three also pay for showing the picture. Browsers in windows were not compared.

## 124. Who asks and what for, and a server that empties its data

**`Sec-Fetch-*`.** Servers use these four headers to refuse requests forged by another site. We sent none. The reference was Chrome 159 with a local server on three origins (own, same site, foreign): 145 kinds of requests, with redirects between the origins, links, forms, scripts with and without a click, loading again and going back, frames, sandboxes and workers.

| Compared kinds | Count |
|---|---|
| different before | 126 of 128 |
| different now | 12 of 145 |

The twelve that are left:

| Kind | Ours | Chrome |
|---|---|---|
| WebSocket (2) | `websocket`, `empty`, as the specification says | nothing |
| `<object>` and `<embed>` with a page (2) | first tried as a picture, then asked for as a page, so the server gets two requests | one request |
| `SharedWorker`, `<track>`, the manifest (3) | not asked for at all | asked for |
| the site icon after loading again (5) | kept | asked for again |

- A redirect is remembered: own → foreign → own is `cross-site`. The page that typed the address is `none`, also after a redirect.
- `Sec-Fetch-User` needs the reader's click within the last five seconds, or the reader's own act in our interface. It isn't sent when a page moves by itself.
- They go only over connections nobody can listen to (HTTPS and the own computer), as the specification says. A page on a router gets none.
- Our cache takes `Vary: Sec-Fetch-Dest` seriously, so things fetched ahead carry the same words as the later real request.
- Three faults came out of the comparison. The parts of a sandboxed page were fetched ahead in the name of its server, with its cookies, and then once more without them. `location.reload()` repeated the request of whoever had led to the page. An outside drawing in `<use>` followed redirects to foreign servers.

**`Clear-Site-Data`** emptied only cookies and logins. Now `"storage"` empties `localStorage`, `IndexedDB` and `sessionStorage` of all tabs, `"cache"` the cached answers, and `"*"` everything. It happens before anybody gets the answer, so the next script sees the empty storage. A server shown inside a page of another site can empty only what it keeps there. Requests without credentials change nothing. Thirteen steps on two origins gave the same results as Chrome. `"executionContexts"` and `"clientHints"` are ignored.

**The two unknown causes from section 120** are both outside the browser:

- *The row of the clinic.* The page chooses its layout by `screen.availWidth`, and Chrome without a window says 800 px, so it was Chrome that got the layout for phones. Read from the page's code and the numbers both browsers gave. A second run with a real screen got an empty page, so there is no direct proof. Comparisons now give Chrome a screen of 1920x1080.
- *The shop's `undefined (reading 'prototype')`.* The page reads `window.HIncludeElement.prototype`, which nothing on it defines in the scripts we could read, catches the error itself and prints it. Any browser would.

## 125. Session cookies last as long as the tabs

A site that signs in with a cookie without a date forgot the reader at every start, even when the browser brought the last tabs back. Chrome and Firefox keep such cookies then. Now we do too, only with the setting "Last tabs".

- They have a file of their own, `cookies-session`, with the same rules as the other: readable by the owner only, replaced whole, shared by several windows under a lock. Turning the setting off is then the removal of one file, and the start doesn't have to read anything to know that nothing was left.
- *The setting on the disk decides at every save.* A window that still remembers "on" would otherwise bring the file back after another window has turned it off.
- With the setting off nothing is noted or written. A file left by a run that ended badly goes away at the start, before any page.
- "Cookies and site data", `Clear-Site-Data` and a server that takes a cookie back empty both files. Logins of HTTP Basic stay in memory only.
- *What it costs the reader:* with "Last tabs" on, "until the browser closes" no longer means that. A site's own sign-out still works, and so does deleting cookies.

## 126. The longest wait, and whatever can nest

**Question.** The median wait for the wheel on wp.pl was fine, and yet once in every ride the page stood still for 0.1 to 0.9 s. What runs then? And after a page had nested the postponed wheel until the program died (section 117), what else can a page nest?

**The longest wait on wp.pl** had four causes, each found from a trace of what was refused to the reader and why:

- *The finished picture had lost its commands.* While a layout builds its boxes, the reader moves the picture of the layout before it (section 114). When a script asks for two layouts in a row, nobody has painted the first one, so it has no commands yet, and the whole second layout, 110 to 210 ms with all styles, passed with nothing to show. A background in SVG that had just arrived emptied the list too, at the very beginning of the layout. Now the commands are made before a layout that is going to be long, about 2 ms.
- *A script was asked for a pause after a hundred native calls*, however long they took. A chain of small layouts of 5 to 10 ms each let nobody in for up to 0.4 s. A layout now tells the engine to ask at the next occasion.
- *A frame under the mouse took the wheel over.* The wheel over a frame that scrolls has to wait for the end of a layout, and advertisements pass under the mouse all the time. As in Chrome, a gesture that scrolls the page goes on scrolling it until the fingers lift, the mouse moves or half a second passes. This also is what the reader expects.
- *The wheel waited for what had been put off before it.* `catch_up` and the page's own listener came before the movement. A page that is already scrolling now moves first and hears about it afterwards. It can't stop a movement that it has let begin, as in Chrome.

12 rounds by turns, `--drive`, consent dialog removed by a local script, load 14 to 22, ms:

| | median wait | 95% | longest wait: median of rounds | highest |
|---|---|---|---|---|
| `ride 15 10` before | 13.7 | 28.2 | 252 | 616 |
| now | 12.6 | 21.6 | 45 | 91 |
| `ride 60 4` before | 11.0 | 27.9 | 64 | 250 |
| now | 10.4 | 24.0 | 42 | 72 |

What remains are 50 ms at the beginning of a layout with new sheets, before it builds its first box, and the first picture with new fonts.

**What a page can nest.** 40 pages that call themselves through the browser's own code: clicks, events, focus, custom elements, frames, `document.write`, getters, sorting with a function that sorts, and so on. Scripts stop at the engine's own limit everywhere. Four things ended the whole program with a stack overflow: about 400 frames made by a function that calls itself for each of them, and 20,000 nested rules, `calc()` or `:not()` in CSS. Frames now go 64 deep, brackets in CSS 200. Conditions of `@supports` have the same limit. The page's scripts no longer run in the middle of drawing either: at the end of a glide, while a selection pulls the page, and when the window changes its size. A script that measured something there led back to the window that was being drawn, and that is a panic.

Two slow cases are left: thousands of `div` in one another take 10 s and more to lay out (`top_strut` and `flat` start again at every depth), and 20,000 nested `var()` take 19 s. (The first is mended in section 128.)

**Ten minutes in a hidden window** on each page: fingers, held arrows, letters in the address bar and Home, 25 rounds. No crash and no panic in any of them.

| | memory (PSS), start to end, MB | gap between pictures, fingers: median / 95% / worst, ms | held arrow | letter to picture |
|---|---|---|---|---|
| wp.pl | 114 → 175, still growing | 20.5 / 38.6 / 200 | 20.7 / 35.5 / 279 | 9.9 / 21.4 / 52 |
| wp.pl, with the leak below closed | 111 → 150, still growing | 21.1 / 40.3 / 307 | 19.7 / 37.0 / 256 | 10.1 / 26.2 / 249 |
| gazeta.pl | 178 → 479, level after about 4 minutes | 25.1 / 51.6 / 246 | 20.3 / 43.8 / 393 | 26.2 / 58.4 / 282 |
| onet.pl | 208 → 389, level after about 5 minutes | 18.9 / 33.5 / 183 | 17.0 / 28.0 / 275 | 10.4 / 25.0 / 59 |
| Wikipedia | 111 → 134, level after about 3 minutes | 16.8 / 35.6 / 244 | 12.4 / 47.2 / 247 | 13.7 / 119.8 / 292 |

One run each at a load of 18 to 39, so the worst gaps are partly the machine's, and the two rows of wp.pl aren't a clean comparison. Gaps of 0.2 to 0.4 s are still there on every page.

**In a hidden window**, `tools/window.py --ride`, six rides of 8 s by turns, machine with no idle time (load 28 to 40), medians of rounds, ms:

| | gap: median / 95% / worst | wait: median / 95% / worst | highest wait |
|---|---|---|---|
| wp.pl before | 23.5 / 37.5 / 66.8 | 11.6 / 27.6 / 58.2 | 131 |
| now | 19.5 / 31.5 / 50.2 | 9.9 / 24.2 / 44.0 | 74 |
| onet.pl before | 21.6 / 40.0 / 70.3 | 10.6 / 29.0 / 60.1 | 88 |
| now | 21.2 / 39.5 / 78.7 | 10.9 / 28.4 / 70.0 | 102 |

wp.pl gains, onet.pl doesn't: its worst waits are, if anything, longer, within the spread of six rides. An empty window starts as before: first frame after 44 ms, 27.1 MB.

**A leak of styles.** The cascade keeps computed styles for elements with the same rules and parent, and throws away those nobody uses. The key holds the parent's style, so one pass let go only of the innermost styles of an old branch. The limit then was set to twice of what was left and grew with every pass. An animated element makes a new branch in every frame. The cleaning now goes on until nothing more can go. The test holds more than 200 styles without it. On wp.pl it is only a small part of the growth: 136 MB after 15 rounds of arrows against 137. The heap of scripts isn't the rest: with a full collection every 5 s its live part stays at 15 to 16 MB, without one it swings between 18 and 33 MB, and memory grows in both cases (102 to 121 MB and 102 to 136 MB in 12 rounds). What the rest of the growth is, is still open.

**Measurements that were wrong at first.**

- *The traces themselves stopped the program.* They went to a file on a busy disk, and one write took up to 0.4 s, seemingly inside painting. They now go to a file in memory.
- *Nobody saw programs die*, because their messages went to `/dev/null`. `tools/window.py` now says so and ends with an error.
- *`ride` counts a movement as shown only by a picture after the whole wheel was handled*, also when an earlier one may already have had it. Part of the longest waits in the old version may be that, so the rides in the window below count more.

## 127. YouTube searches again, and why a film ran at one frame a second

**Searching did nothing.** YouTube takes an untouched `replaceState` from an empty frame and calls it on the history of the page. Our classes written in JavaScript were made anew for every window, each with its own private names, so a function from one window refused the objects of another. That was true of `Headers`, `URL`, `XMLHttpRequest`, `Range` and others too: 13 of 26 checks failed, and all pass in Chromium. Now the private names of our own files are shared by all windows. Classes of pages keep theirs apart.

**Half a page.** The limit of 10 s for one script counted the time on the wall. On an overloaded computer YouTube's main script got too little of the processor and was stopped before it had built the search box. Now the work of the thread counts. The clock of the thread is asked only after 10 s have passed, so it costs nothing before.

**A film at 1 to 2 frames a second, with the main thread full.** A sample of the functions of the page showed 69% in `intersection-observer.min.js` and 27% in `web-animations-next-lite.min.js`. The first is a substitute for browsers without `IntersectionObserver`. It asks whether `intersectionRatio` is on the prototype of an entry, and we kept it on the entry itself.

| Film of 720p at 60 frames, signed out, window of 1269x857 | frames shown a second | of a core |
|---|---|---|
| before | 1 | 91 to 100% |
| after | 43 | 50% |

Single runs, on a computer busy with other work (load 15 to 25). `getVideoPlaybackQuality` says that no frame was dropped in either, which is wrong for the first: it counts what was decoded, not what was shown.

**What else pages may miss.** The same question asked for every class of Chromium found 791 members missing from 118 of our prototypes. Part of them are values we have, only in the wrong place.

## 128. Hangs, a crash and wrong places that random changes found

A search over random documents, each changed step by step, compares the layout and the picture after every change with those made from the start. It was written for another work, but these faults were on main as well. Each has a test of its own that fails without the fix.

- **A page of four lines hung the browser**: columns in columns, with forced breaks around them. The outer columns were made higher and higher for content that no height could help. A row now knows when it is bound by a forced break. The heights are the same as Chromium's.
- **Three containers of columns in each other hung it too**, without any forced breaks. At some height nothing got to the last row of the innermost one, and that row was made higher for ever. The height is now Chromium's, but the innermost columns still start one column later than there, and spill over at the end.
- **Thousands of nested `<div>` hung it**: more than 25 s for 5,000. Which margins meet was worked out again at every depth, for everything below. Now it is remembered for boxes with children, and forgotten when their content changes. The test counts boxes looked at: twice the depth is twice the work, in nine kinds of nesting.
- **A crash**: `transform` on an inline element in columns, with something positioned in it.
- Columns in a button made the columns around the button lose their list of columns.
- A box with a `column-span: all` inside kept a width measured with other columns. The first fix for it was wrong the other way round: a width measured without columns stayed when they came. The search found that as well.
- A list marker hidden by `line-clamp` came back, and `top: 10%` spoiled the last baseline of what the box is in.
- Shared borders of a table were painted over a box out of the flow that only stands in a row. Chromium paints them under it.
- A `<body>` that got its first background from a change of colours alone left the page white.

## 129. A check that never ended, because we ended it

Pages behind Cloudflare stood at "Verifying…" for ever. Cloudflare's [diagnostic page](https://debug.challenges.cloudflare.com/) found nothing wrong with the browser. Our own console did: the script of the check works for 2 to 10 s at a time in our interpreter, and the limit of 10 s stopped it when the computer was busy with a harder part.

A page's script may now work for 30 s. That is long, but the window scrolls meanwhile, and leaving got faster: when the reader closes the tab, goes back or loads something else, the script has one second in all, and not what is left of the limit. A page with `for (;;)` lets go of its tab after a second, before it took ten.

Now the check gets to its end and shows the box for a person to click. We didn't click it, so we don't know what it says then. Nothing about the browser was disguised: it still says it is Rustafari, and Cloudflare calls new engines "limited support".

**YouTube's minute is another matter.** Its check loads the same files here as in Chromium, starts, leaves the same objects on the page and reports no error. Still the server sends 60 s of a film and no more, before and after the changes above. So what is left is what the check finds and how the server judges it. We don't take the check apart to please it. Members and interfaces that Chromium has and we don't are being added for all pages, and the film gets tried again after that. Headless Chromium was no use for comparison: its film stopped at the fourth second.

## 130. PDF files in a tab

Until now a PDF was only saved to disk. Now it opens in the tab: pages under each other, text to select, find and copy, links, zoom, and saving.

**What others went through.** *pdf.js* turns the fonts of a file into web fonts, and the sanitizer of the browser refuses some of them (its issues 10665, 11955 and 14843, Firefox bugs 1146106 and 1252420). We draw outlines straight by the number of the letter, so there is nothing to convert. *PDFium* has a long history of memory errors that a file from a stranger could use (CVE-2017-5108, CVE-2017-5127, CVE-2019-5820). *MuPDF* is under the AGPL, which our licence can't take. `lopdf` is an editor and draws nothing. `pdf-writer` and `krilla` only write.

**Our own, or a crate.** The painter, the page, the text over the picture and everything around them are ours. The file is taken apart by `hayro-interpret` (Apache-2.0 or MIT, 2026): it reads the objects, the fonts and the content of a page, and calls our painter for every path, letter and picture. This is more than a parser, so it is a decision to look at once more: the `hayro` crates are 66 thousand lines, 23 new packages in the lock file with what they need. Reading fonts of four kinds, CMaps, JBIG2, CCITT, JPEG 2000 and encryption ourselves would be about as much again, without the 1500 files on which they are tested. The renderer of the same project isn't used.

Our side is about 2700 lines with the unit tests in them: 2146 for reading and painting, 581 for the page.

**A closed process.** The file is read and painted in a process of its own, the same program started once more in the sandbox of the film decoder: no files, no network, no other programs. Where there is no sandbox, no PDF opens. It gets 20 seconds for an answer, then it is ended and started again, and it leaves by itself after 20 seconds without a question. JavaScript, starting of programs, sending of forms and links to other files are thrown away inside it. Of links only `http`, `https`, `mailto` and places in the same file are left.

**The page is an ordinary page.** Every sheet is a `<section>` with a `<canvas>` and transparent text over it, so scrolling, going back, `#page=3`, selection and the search bar are those of all pages. Only sheets near the window are drawn. A sheet that would be larger than 4 million pixels when enlarged gets a rough picture and a sharp one of the part in the window.

**1111 files from the tests of pdf.js**, first pages, none of them in this repository:

| | files |
|---|---:|
| ended with a crash | 0 |
| refused as damaged (most are damaged on purpose) | 10 |
| refused for a password | 9 |
| no picture within 20 seconds (`issue16263`) | 1 |

The reading process takes 14 MB in the middle case at its peak, 23 MB in 95 of 100, and 216 MB at worst. The files in `tests/files.rs` are our own, damaged ones among them. Of 1500 damaged copies of the pdf.js files 890 still opened and were painted, and no process ended.

**Next to Chromium.** 1045 of the first pages could be compared (others are wider than its window, or didn't open). The mean difference of 255, after a blur over 8 pixels that hides how letters are smoothed:

| difference | files |
|---|---:|
| under 0.5 | 524 |
| 0.5 to 2 | 295 |
| 2 to 5 | 149 |
| over 5 | 77 |

Chromium got under two seconds for a page, and 21 pages were taken once more with 4.5 seconds because it seemed not to be ready. Five of them then came close and are counted so. About ten others it never showed at all, and two open its print dialog. In other files it puts the page in another place, or shows its own marks on form fields. So the last row is not a count of our mistakes, but some of them are: they are in the list of what is missing. The rest of the row wasn't looked at file by file.

**Fonts that others forgive.** Two files lost letters. In one, a bank statement, the letters of the font lie in another order than their numbers, and `skrifa` refuses every letter whose end is before its start. In the other the size of the numbers in that table is written with its bytes swapped. Such a font is now put in order once (`mend.rs`) and read again. The differences to Chromium went from 6.1 to 1.0 and from 8.9 to 1.0.

**A thousand pages.** The first version laid out the text of the whole file as soon as somebody searched in it. With 1000 pages of 55 lines the browser went to 580 MB and 89% of a core. Now the search goes through plain text, and only pages near the window have text that is laid out: 48 MB for the same search, 59 MB after stepping through 81,533 matches. The word on page 701 is found after about 5 seconds on a busy computer.

**The way back.** Going back to a PDF, or loading it again, always led to its start. The first layout ran before the page knew the width of the window, so its sheets were a few pixels high, and the place in the history was cut to that height. The test of the way back in the same file had not shown it. Now the first layout is right, and there is one less.

**What it costs.** Release builds of `main` and of this work by turns, `--drive`, a small local page, the middle of five:

| | `main` | first version | now |
|---|---:|---:|---:|
| program on disk | 32.4 MB | 40.0 MB | 38.7 MB |
| memory (PSS) without a PDF | 23.9 MB | 25.1 MB | 23.7 MB |
| instructions to start and show the page | 44.7 M | 45.0 M | 45.1 M |

The first version took 1.2 MB from everybody, also from those who never open a PDF. The code itself isn't loaded until it is needed, but the crates have large tables of pointers, and the loader of the system has to fill in every one of them at start: 0.4 MB of tables and 0.5 MB of records that say where. Now these records are packed (`-z pack-relative-relocs` in `crates/shell/build.rs`). In a test build they went from 1.4 MB to 23 kB, those of the rest of the browser too, so this would help without any PDF as well. Such a program needs glibc 2.36, from 2022. The tables themselves are still filled in.

The disk is where it does cost: 6.3 MB, a fifth more.

With a PDF of 14 pages open (`tracemonkey.pdf`) the browser takes 34.5 MB and the reading process 18 MB more, until it leaves after 20 seconds. Enlarged three times and scrolled to the end it is 56 MB.

**What is missing.** Forms can't be filled in, and fields and notes without a picture of their own aren't shown. Knockout groups are painted as ordinary ones. Chinese, Japanese and Korean fonts that aren't in the file are replaced badly. A replaced font isn't squeezed to the widths in the file. Brotli with predictors, which is not in the standard yet, doesn't open. The search doesn't see a phrase that goes on in the next line. The whole file is loaded before the first page shows. Select all works on files up to 100 pages. Vertical text and text from right to left are painted, but selecting them is rough.

## 131. What portals left open keep in memory, and helpers that came too late

**Question.** gazeta.pl and onet.pl took 390 to 480 MB after ten minutes, and wp.pl kept growing. Is that bad, and whose memory is it?

**Next to the others**, PSS of all processes in MB, one run each, a real window of 1280 × 860 on a hidden screen, two fingers down and up every 30 s. Consent refused on gazeta.pl and onet.pl; the dialog of wp.pl, which can't be refused for free, taken out by a local script:

| after 10 minutes | Rustafari | Chrome 159 | Firefox 162 |
|---|---|---|---|
| wp.pl | 129 | 538 | 751 |
| gazeta.pl | 411 | 835 | 1161 |
| onet.pl | 333 | 812 (after 1.5 minutes) | 1357 |

So it only looks bad. Chrome's figure for onet.pl is from a shorter run, because the first one broke off.

**By kind**, MB. One allocation in every 128 KB is kept with its stack, and the innermost frame that tells decides:

| | wp.pl: 0, 2, 5, 10 min | gazeta.pl | onet.pl |
|---|---|---|---|
| PSS | 103, 112, 117, 129 | 176, 297, 406, 412 | 198, 325, 325, 334 |
| script heap, reserved | 45, 44, 45, 44 | 109, 219, 238, 231 | 77, 131, 239, 250 |
| code of scripts | 2, 1, 2, 1 | 19, 39, 46, 32 | 23, 21, 16, 14 |
| styles and sheets | 5, 8, 18, 21 | 5, 6, 7, 7 | 14, 8, 10, 10 |
| layout and display lists | 2, 3, 5, 6 | 5, 5, 5, 5 | 5, 5, 6, 6 |
| DOM | 4, 4, 4, 4 | 4, 9, 10, 9 | 1, 3, 3, 3 |
| decoded pictures | 3, 5, 6, 6 | 5, 8, 9, 8 | 19, 22, 8, 9 |
| glyphs and frames of the window | 8, 8, 8, 8 | 4, 5, 5, 5 | 4, 5, 5, 5 |
| network and its cache | 1, 1, 1, 1 | 3, 9, 9, 9 | 3, 9, 14, 14 |
| free, kept by the allocator (partly not resident) | 22, 24, 15, 23 | 4, 13, 47, 78 | 17, 80, 30, 91 |
| `malloc_trim` gives back at the end | 10 | 12 | 1 |

The guesses were wrong: neither documents of replaced adverts, nor pictures out of sight, nor fragmentation weigh much. It is the heap of scripts.

**Do we keep objects that the page has let go?** No. After a forced collection we hold about 100 to 107 MB on gazeta.pl and 102 to 111 on onet.pl. Chrome holds 106 and 98 at the same moment. The rest was garbage waiting for a collection, and holes: the table of objects had 1.37 million places for 400 thousand living objects.

**wp.pl grew because of styles.** The cascade keeps computed styles under a key with the parent's style. When a parent changes in every frame and the child comes out the same, the child keeps its old object, and the table gets one more entry with a dead parent and a living result. Cleaning asked only about the result. 870 styles were in use, the table had 4,700 after four minutes. Now an entry stays only if somebody outside the table has both the parent and the result. That also replaces the repeated passes of section 126. By turns with the old version, wp.pl after 10 minutes: 131 MB and rising before, 120 now and level since 5.5 minutes.

**A collection when it pays.** The heap was allowed to double before the next collection, which on a page that allocates 4 MB/s came every 10 to 25 s. Now a collection also starts when garbage reaches a quarter of the living data and the last one cost less than 2% of the time since. Scripts that allocate fast still meet the old rule first. Old and new side by side, one pair each, after 6 minutes: gazeta.pl 444 and 364 MB, onet.pl 390 and 368. The second difference is close to what two runs of one version differ by.

**Late helpers.** The gaps of 0.2 to 0.4 s in the ten-minute runs, and the 65 to 100 ms on onet.pl, turned out to be mostly the computer's: with the time in which the main thread waited for a processor subtracted, 7 of the 190 gaps over 33 ms on onet.pl are left. But much of what is left was ours. A picture is painted in strips by five helpers started for it, and it is ready when the last of them is, also when that one has only waited for its turn. Now their number follows from experience: if the main thread waited longer than it painted, half of them go, and after eight calm pictures one comes back. Both ways inside the same ride, 20 pictures by turns, time of one painting in ms, load 20 to 24:

| | always five: mean / 95% | learning | always two | alone |
|---|---|---|---|---|
| onet.pl | 3.1 / 6.0 | 2.2 / 4.7 | 2.3 / 4.5 | 2.4 / 5.6 |
| gazeta.pl | 3.0 / 5.5 | 2.5 / 4.8 | 2.7 / 4.9 | 2.6 / 6.1 |
| onet.pl, `nice 15` | 7.3 / 20.9 | 6.5 / 20.3 | 7.2 / 21.8 | 5.7 / 23.2 |
| gazeta.pl, `nice 15` | 9.6 / 25.5 | 6.5 / 23.8 | 6.0 / 16.0 | 5.4 / 17.8 |

With that, gazeta.pl in seven rides at normal priority: longest wait for the wheel or a held arrow 41 ms.

**What measured nothing.** Whole rides by turns, six on gazeta.pl and five on onet.pl, said that learning helpers are twice as good on one page and half as good on the other. Only turns inside one ride showed the difference. Two first versions of tests passed also without the change they were for. A third one timed the collector by the clock, passed by accident and failed on a busy computer; now it checks the decision itself.

**What is left.** Wikipedia's long article lays itself out again while it scrolls, about 45 ms each time, 92 times in half a minute. On a busy computer the collector's cost is measured by the clock on the wall, so it comes more rarely than it could. The holes in the tables of objects stay as they are.

## 132. Ten pages from around the world, next to Chromium

A shop, a map, a drawing editor, a WordPress blog, two sites with documentation, the weather, a news site with a live blog, a booking site, a forum. Same size of window in both browsers; the computer was busy (load 25), so this section counts instructions, not seconds, unless it says otherwise.

**Stack Overflow is a bot check, not a slow page.** One traced load: 403 for the document, about 20 s of the check's own scripts on the main thread (tasks of 9.0, 6.8, 2.4 and 1.6 s), then the document again, by then with 429, because we had loaded it some 16 times that day. We stopped there and leave it alone. Whether the check looks at `Sec-Fetch-*` stays unknown. Local copies of pages answer the other question: the build with section 124 costs the same as the one before it (Wikipedia 2245 and 2245 M instructions, MDN 332 and 332, Hacker News 130 and 130), and a made-up page with 520 requests costs 2% more, about 30 thousand instructions a request.

**Airbnb could not be used**: tasks of 5 to 18 s, still busy after 80 s, only grey boxes. Three causes, none of them the site's own:

- *Rules under one class.* Its rules look like `.dir.atm_1k_y6tde7`, and every element has the class `dir`. The index filed a rule under its first class, so every element was tested against all of them. A rule now goes under the class with the fewest rules so far. 87% of the time was in matching; `load` came after 4.0 s instead of 23.8 s.
- *A filter that was full.* The filter of names above an element had 512 bits. With tens of classes on every element it let 30% of the tested selectors through; with 4096 bits, 13%. Other pages: Wikipedia 2245 → 2210 M instructions, MDN 331 → 333, Hacker News 130 → 131.
- *`:has()` asked by every ancestor.* `.x :has(.wrapper > *)` has no other condition on the element, so after a change each of some 30 ancestors searched everything inside it. One search from the topmost of them now answers for all. This part of a layout went from 32% to 5%.

What stays: opening the calendar still cost about 10 thousand million instructions before the third fix, most of it in the page's own scripts, and it hasn't been counted alone since.

**Pictures.** `sizes="auto"`, which WordPress gives to lazy pictures, was ignored, so a place of 254 pixels got a file of 1536. The file is now chosen when the picture comes near the window and its place is known. The front page of wordpress.org/news fetches 139 KB of pictures instead of 675 KB. `currentSrc` told the `src` whatever was shown, and `naturalWidth` ignored the density.

**Frames for nothing.** `getComputedStyle` on an element inside `display: none` started its CSS animation, and the page then drew 59 frames a second for ever. The quick path knew this rule, the other one didn't.

**Text beside an inline element with a block inside.** `AAAA<a>bbbb<div>x</div>cccc</a>DDDD` broke the line before `bbbb` and after `cccc`. Only a split element inside another split one shared its lines. Now any does, also underlined and with `position: relative`. An absolutely positioned child of such an element can still lie elsewhere than in Chrome.

**A closed `<details>` showed its bare text**, and any `display` from the page brought back the rest, because it was a rule of the style sheet. It is now a matter of the tree.

**Boxes looked up by their number.** Once parts of a split element could lie outside its container, "the last box of an element is its own" stopped being true after a partial layout, and `getBoundingClientRect` told the size of a part. Two tests with random changes caught it.

A forum thread on Discourse: the same height as in Chromium, 228 MB (PSS) for the whole program against 578 MB for all of Chromium's processes, 0 frames a second at rest.

Smaller: form controls name `Arial`, `performance.navigation` has its interface.

**Left out on purpose:** `OffscreenCanvas` in workers. WordPress uses it to test for emoji. Without the system's fonts in the worker the answer would be a false "no", and a download of replacements; with them every visit would load the fonts twice.

**Broken in WPT:** `white-space-trim-block-in-inline`. We don't have `white-space-trim`; the test passed only because of the wrong line break.

**Wrong tracks.** yr.no never finished loading, which looked like our fault, since two older builds loaded it. It was one tracker's server that had just stopped answering; minutes later the older builds waited too. A freehand line in Excalidraw ended before the pointer did; in Chrome it ends at the same pixel. Differences in `currentSrc` on the Guardian were pictures that Chrome had not loaded yet.

**A page that couldn't stop its own worker.** Messages nobody has taken count as the sender's memory. A page that flooded a worker
was interrupted at its limit of 512 MB, and because the messages still lay there, so was its next script, even one that only wanted to
call `terminate()`. Whether that happened depended on how fast the worker took them: `greedy_workers` failed 2 times out of 6 on one
tree and 0 out of 4 on another. Now `postMessage` throws a `DataCloneError` once 256 MB are waiting, and `terminate()` throws the
messages away itself. The test takes 3 s instead of 49 and passed 20 times out of 20.

## 133. Changes that can't get out of their element

A letter typed in Wikipedia's search on "Polska" laid out 36,500 boxes, although the field is a fixed box and nothing around it can tell what is written there. A script that moved a hidden element of its own (`div.imeselector`, several times per letter) cost as much.

**What others tripped over.** Chromium and WebKit decide by the style of an element whether a change stops at it ("relayout boundary"), and had to take cases back one by one: widths in percent that a shrinking ancestor reads from the content ([Chromium](https://codereview.chromium.org/2643703002), [WebKit](https://lists.webkit.org/pipermail/webkit-changes/2022-November/278956.html), whose fix was itself [reverted](https://lists.webkit.org/pipermail/webkit-changes/2022-December/279685.html) because pages loaded slower), heights in percent that turn into `auto`, [baselines](https://bugs.webkit.org/show_bug.cgi?id=288421), [lines](https://bugs.webkit.org/show_bug.cgi?id=290359). About Servo nothing was found.

**Here the style only proposes, and the result decides.** `layout/src/local.rs` takes boxes out of the flow, text fields, and boxes of a fixed size with a context of their own. It lays out the inside, then compares what the surroundings read from it: both baselines and the height of the text. When they differ, the page goes the usual way. So it does with columns, vertical text, anchors, first letters and clamped lines. The plan of the display list is mended for that box too, and a page that shrinks because of it gets a new plan. A change of the list alone no longer makes a new plan either, unless something that moves has changed its style meanwhile: commands are filled into the old one.

"War" and then "sza" typed in the search on "Polska", five pairs in turns, `pomiar`, load average 6 to 11, against main with 117 in it; median and largest layout in ms:

| | before | after |
|---|---:|---:|
| a letter in the field | 58.1 (112) | 6.3 (9) |
| styles only | 40.9 (64) | 2.3 (61) |
| suggestions coming and changing, and mixed changes | 48.4 (92) | 14.1 (49) |
| list only, about once in a run | 27.7 (29) | 21.1 (26) |
| all layouts from the first letter on, median of the sums | 1449 | 360 |

Chromium needs about 0.5 ms for a letter and 148 to 197 ms for all of it. The two are not quite the same work: our figures include the plan of the list, and Chromium's are its counters of layout and style. What we have left per letter is mostly walks over all boxes to find a few. The menu that appears still takes the usual way, up to 49 ms, because the element around it gets a new child.

**Random changes** compared with a layout from nothing, as in 97, now also inside such elements, with letters typed into fields, and the mended list compared by pixels. The first searches, with 3,600 documents, were not enough (see below). The last ones, on the final code, are at the end of this section. On the way there were, among others:

- `display: none` taken for a new colour. The quick way for colours put the old `display` into the new style before comparing, so a menu that closed stayed open. That was possible before on pages with vertical text; the new code would have brought it to all pages.
- A `::first-letter` that goes away leaves no trace in the new style.
- An element with `display: contents` has no box, but what it generates does.
- Lines between columns get their colour from the layout, so a new `currentColor` didn't reach them. WPT found this one (two tests), not the random changes: they didn't compare those colours, and now they do.
- A block with `text-box: trim-both` cuts the last line even deep inside an element of a fixed size. It showed only in the last search, once in 900 documents.
- `<img style="display: contents">` and controls were still drawn. By the specification nothing is left of them.

A search on other seeds, run before the merge, still found two differences, so 3,600 documents were too few:

- Two changes at once, one of which stayed in its element while the other turned out to need the whole page. The first was then already in the tree, the new tree came out equal to it, and equal means that only colours are to be repainted. What had changed was never painted. It depended on the random order of a set, so the same seed failed in 25 of 60 runs. The order is now fixed, and a tree changed halfway counts as different.
- An element that moved into a `@container` kept the old styles inside. That was the test, on main too: it said of the moved element that what is in it stays as it was, while the browser has always looked at all of it again. The browser's own test now has such a move.

While these were checked, a third one turned up, once in about 10,000 documents: an element whose `::after` appeared was taken for one that already had it, because a child with `display: contents` had the same one, and what such a child generates lies in the parent's box.

Wider and wider searches followed, with tens of thousands of documents. Most of what they found was on main too, and section 128 lists it. Two more came with this work. A `<td>` in a grid became `display: block`. Items of a grid are blocks anyway, so the styles were equal and nothing seemed to have changed, but the box was still built as a cell of a table. Now an item is built as a block from the start, and the code that turned rows back into blocks afterwards is gone.

The other was a `<body>` with `position: absolute`. It counted as an element that nothing around can look into, but the page takes its background and scrolling from it, so a new background stayed inside. Now `<html>` and `<body>` are never such elements.

The pixel test used to compare the list only after a change inside an element. Now it does so after changes of colours alone too, and that showed a fault that main has too: a `<body>` that got its first background between the plan of the list and its commands left the page white.

**The first whole layout** of the same article (saved without scripts and pictures, loaded four times): 12.71 to 12.84 billion instructions before, 11.13 to 11.14 after, for the whole program, so 12.5 % fewer.

- Of 1.13 million rules tried, 845,000 were turned down because of the ancestors, with the same answer for each of the siblings. Mostly rules without names, like `.wikiflex > *`. A long list is now sifted once per parent.
- Quick conditions of a selector go first: `a:not([role=button]):hover` asks for the mouse before the attribute.
- A font remembers its glyphs for the characters below U+0250.

Wall time wasn't fit for judging this: under the same load the medians of one program differed by a third between rounds, and the first of these steps once looked like 20 % when it was 2 to 3.

**The last searches, on the final code.** 6,000 seeds compared by pixels (51000000 to 51005999) and 6,000 compared by layout, with three documents to a seed (52000000 to 52005999): no difference and no hang. The round before it, on almost the same code, had other seeds, as many of them, and was clean too. The round before that still had three faults in 12,000 seeds, so a clean round means rare, not none.

**Two of these faults were in the idea itself**, not beside it: the change that stopped halfway, and the `<body>` out of the flow. Both let something out of an element that was said to keep it in.

## 134. Twenty-four everyday pages, shared workers, typed variables, and what outlives a layout

**The survey.** 24 pages (news, shops, maps, front pages of mail, video) were opened here and in Chromium, with the names a page
touches counted there. Nothing was accepted, logged into or worked around; shops behind a wall against bots were left alone.
What was broken, by what it touched:

- Listeners that are objects (`handleEvent`, so every page made with Lit) were dead when the collector ran before a page had first
  used that name: the key was held only by the browser and nothing marked it. Reddit showed it.
- `border-radius: calc(infinity * 1px)`, which is `rounded-full` of Tailwind 4: the sum of two such radii overflowed and the pill
  came out square (proton.me).
- `sendBeacon` with JSON has to ask the server first (booking.com), and `PerformanceNavigation` was missing (reddit).

Candidates that turned out not to matter on these pages: `progress` of `XMLHttpRequest` 0 pages, `SharedWorker` 0,
`OffscreenCanvas` 1, `createImageBitmap` 1. WebGL is asked for by 6 of 24 and is the largest missing piece. AES-CBC is
asked for by one page (amazon.pl) and still rejected.

**The longest tasks of gazeta.pl, in instructions** (the load of the computer doesn't matter then): 6,038 M, 3,818 M, 587 M. The first is
a loop of the consent dialog: 13,320 calls of `findIndex` over up to 665 vendors, 4.4 million rounds of a callback at about 1,240
instructions each. Tuning would take an estimated 4 to 5% off the page, so it was left alone; only compiled code would shrink it.
The second copies objects through descriptors. For 100,000 objects with 12 fields, in millions of instructions:

| | before | after |
|---|---|---|
| `Object.assign({}, a)` | 756 | 300 |
| `getOwnPropertyDescriptors` | 2,561 | 886 |
| `defineProperties` with those | 4,500 | 2,650 |
| `getOwnPropertyDescriptor` | 212 | 156 |
| Babel's `_objectSpread2`, odd arguments | 5,430 | 5,430 |

The tasks of the page itself were not counted again after this.

**`SharedWorker`.** Pages of one site meet in one worker through a table shared by all tabs, by site, address and name. Every page
holds the worker, so it outlives the one that started it and ends with the last. WPT `workers` and `webmessaging`: 730 of 994
subtests before, 906 of 1,007 after. Not done: `extendedLifetime`, and different `credentials` as a reason to refuse.

**`@property`.** The type used to matter only for lengths and for motion between two values. Now a registered variable checks every
value, falls back to the inherited or the initial one, and is computed where it is written. One measured in the font of its element
has no value while that font is being worked out. The syntax is read once per sheet; the result is shared by elements with the same
rules unless it depends on the element. `calc()` with percentages alone also works as a percentage now. WPT
`css-properties-values-api`: 443 of 1,029 before, 812 after. Left: adding animations of variables, `lh`, colours other than
plain ones as text. A sheet with new `@property` names still restyles the whole page (58 ms on wp.pl when it was last measured).

**What outlives a layout.** The survey also crashed the browser, on ceneo.pl. The table from nodes to boxes, which `rect` has used
since section 122, was cleared at the end of an update, but focus is brought into view before that, so a page that had shrunk was
read past its end. Everything kept by box number was gone through:

| kept | why it can't be stale |
|---|---|
| the table of boxes | goes in `take_view`, the only place where a page gives its layout away |
| `marks`, hits of the search | made again by `remark` after each layout, before anything is painted |
| `lazy` | dropped unless the list of commands stays, and that stays only when no box was renumbered |
| clips, sticky boxes, scrolling areas | inside the list, which is replaced or kept together with the tree |
| the still picture shown during a layout | takes the old tree, the old list and the old marks together |
| rows, letters, pieces of text, hits of the mouse | live for one call |

Focus, selection, `reveal`, offsets, the drag of a scrollbar and frames go by node. A test now does random things to random pages:
scripts ask for places, change, shrink, focus, select and scroll, and the reader clicks, types, searches and lets the tab sleep.
Without the clearing it fails in 3 of the first 100 seeds, in two readers of the table other than the one that crashed. With it, one of 3,000
seeds found another fault: a place in a text is a number of bytes, and when a page replaced selected text by one with Polish
letters, the place fell inside a letter and the browser crashed. Now it goes back to the letter that is there. After that 6,000 other seeds
ran without a panic. The suite runs 60 (`SEEDS` and `FROM` choose others).

## 135. Google's editors, and attributes in the wrong place

**A document of Google stopped after 10 s.** The place in the error was the call of the one function that holds the whole file, 8.4 MB
with 45,000 `var` and 58,000 functions, so the time went to compiling it, before its first line ran. Three searches walked through
everything around, once for each small thing inside:

- the parser threw away uses of `this` and repeated names by walking the list of uses of all the functions around, for each function;
- the compiler looked through all variables of all open scopes for each `[...]` and `{...}`, to learn whether its register holds one;
- the hash of numbers with a fraction, or above 2^31, had only zeros in the bits that choose a place in the table. 80,000 such
  constants in one array took 13.2 s, and now take 0.18 s. The same hash in the DOM crate had the missing line.

| s of the processor to compile that file | |
|---|---|
| before | 7.3 |
| the parser | 1.0 |
| the variables | 0.6 |

**One big drawing with a thousand icons.** 36% of the samples of the same page were in curves: every icon is cut from one drawing, and all
of the drawing was turned into lines for each icon. Now a path whose control points all lie on one side of the clip is left out.
**The caret** of the document stands still for three quarters of its animation, between keyframes with equal values, and woke the
page 60 times a second anyway. Now only a change wakes it.

| the same document, profile `pomiar`, one run each | before | after |
|---|---|---|
| processor for the load and 18 s of rest, s | 18.9 | 11.7 |
| at rest, of a core | 20.8% | 5.0% |

Documents and Sheets open, and a document takes text and saves it. Slides stopped without a word, on `unsuspendRedraw` of an `<svg>`, a method that the
specification keeps and defines as doing nothing. Now it opens, but its words lie on top of each other: we give no place to anything inside
an `<svg>`. `getBBox`, `getBoundingClientRect` and `getComputedTextLength` say 0 there, and a click hits the whole drawing. That is the
next thing to do, because every chart with labels asks the same. Gmail does come to rest: 69%, 32%, 16%, 0.55% and 0.10% of a core in the
five stretches of 10 s after its load.

**Attributes in the wrong place.** After section 127 the lists of members of all prototypes were compared again. Values that we
had, but on the object, went to the prototype: records of mutations, entries of `performance`, points, matrices, sheets, fonts, subtitles, the
orientation of the screen. The values lie in hidden fields of the same object, so a record takes no more memory. `DOMMatrix` is now a real matrix of
four by four with all its methods; before, it flattened everything and said `is2D`. Missing from Chromium's list: 806 members before,
567 after. The rest are mostly things we don't have (`Navigator.gpu`, `requestPictureInPicture`), and those stay missing: a false yes is
worse than a no. A test goes through 50 kinds of objects and fails when one keeps an attribute for itself. It found three more on its first runs.

What it costs: an attribute behind a getter takes about 0.14 us to read and a plain field 0.03, so reading 100,000 coordinates of points went
from 3 ms to between 20 and 33. Making a point went from 1.1 to 1.7 us. Records of mutations and marks stayed within the noise, which was large (load 20 to 30).

## 136. The first page of a long PDF before the rest

A PDF keeps its table of what is where at the end, so a reader that waits for the whole file shows nothing until then.

**Waiting only for the start doesn't work.** For most of the pdf.js test files the first page needs 80-100% of the bytes counted from
the start, because fonts and tables are written last. So the parts have to be asked for by range.

**Finding what is missing.** pdf.js throws an exception at the first missing byte and starts over, which costs a round for each gap.
Here the file is a buffer of its full length with gaps, and a walk from the root over everything that page 1 leads to collects all
gaps it can see at once. An incremental update with a root of our own is appended to the partial file, so the parser always opens it.

Simulated with 128 kB of the start and 32 kB of the end: of 261 files over 60 kB, 242 open this way. The other 19 (encrypted or damaged
among them) go the old way. Share of bytes needed: 2% of issue3188 (8 MB), 12% of freeculture (352 pages), 24% of tracemonkey, 47% of
TAMReview. Files with a single page need nearly everything and gain nothing.

**Two faults that only the pictures showed.** Page 1 painted from the file with gaps was compared byte for byte with the whole file.
In issue3188 the letter "A" was gone. The walk skips keys that lead away from a page (`/A` is what a link does), and in a font `/A` is
the letter. They are now skipped only in pages and notes. Before that I had blamed the parser guessing in gaps, and gave the painted file
an update with a root that knows only page 1, and the walk the true length of streams. Neither cured it; both stayed as safeguards.
Now 241 of 242 are the same. The last one, issue19517, has no picture either way.

**Time to the first page**, local server, 2 MB/s shared by all requests, 40 ms delay, `pomiar` profile, 3 runs each, median:

| file | whole file first | parts |
|---|---:|---:|
| issue3188, 8 MB | 4302 ms | 338 ms |
| freeculture, 2.5 MB | 1403 ms | 381 ms |
| big (own, many pages) | 1077 ms | 680 ms |
| tracemonkey, 1 MB | 578 ms | 551 ms |

Chromium on the same server showed its final picture after about 4.7 s, 2.0-6.1 s, 1.5-2.4 s and 0.9 s. That is only a rough comparison:
it was read from screenshots taken every 30 ms or slower, which hold the browser up, and two files had 2 usable runs instead of 3.

**The price.** The parts are fetched twice, once by range and once by the download that runs on, and on a full line they slow it down. Nothing is
asked for in files under 512 kB, or when a round would need more than half of the file. Without `Accept-Ranges`, a length and a version (`ETag` or
`Last-Modified`) everything works as before.

Until the rest is here only page 1 can be seen and searched, and the corner says "loading". If the connection breaks, page 1 stays and the corner says so.
1500 damaged files, each also opened in parts: no reader process ended.

## 137. Reading scripts: fewer steps for a name, and data that never becomes code

GitHub, the BBC and gazeta.pl send 10.2 MB of scripts in 112 files (saved once, so every run reads the same). Before a page can do anything, each of them has to be read. Counted in instructions, one pass over all of them, `pomiar`:

| | before | after | V8 without its JIT |
|---|---:|---:|---:|
| all 112 scripts | 1,686 M | 1,215 M | about 1,260 M |
| a page's state written as an object, 0.8 MB | 116 M, 11.8 MB | 51 M, 9.3 MB | about 174 M |
| the same through `JSON.parse('...')` | 103 M | 101 M | about 99 M |

V8's column is node with `--jitless --single-threaded`, less what an empty program costs it.

On live pages, processor time of a screenshot in samples, two runs each in turns. "Before" is an earlier build of main, which also lacks other changes, so only the columns for reading are a comparison of this work:

| | all, before | all, after | reading, before | reading, after |
|---|---:|---:|---:|---:|
| YouTube | 674 | 532 | 216 | 68 |
| GitHub | 404 | 399 | 43 | 29 |
| Naver | 341 | 347 | 59 | 53 |
| BBC | 453 | 410 | 23 | 15 |
| Al Jazeera | 976 | 960 | 43 | 36 |
| Flipkart | 720 | 716 | 97 | 77 |

Only on YouTube is the difference big enough to feel; elsewhere reading was between a twentieth and a sixth of the work. The table was measured before "Two more of the same kind in the compiler" below.

**A quadratic walk.** Closing a function removed the uses of `this` by going through the uses of all functions around it too, from the first one. In a script where everything sits in one big function, that is every function times every name. It took a sixth of the processor time of YouTube's start page. Now one pass over the function's own uses answers all five questions at once.

**Two more of the same kind in the compiler.** Before every array, object and condition it asked whether a register belongs to a variable, by going through all variables of the function. And a function that looks for a name in the scopes around it went through all their variables one by one. In a bundle wrapped in one function both are thousands. The registers of a scope follow one another, so the first is now a comparison with two numbers. For the second a big scope keeps its places sorted by name, 2 bytes each, from the first time somebody looks. A bundle of 6,000 variables and 6,000 functions that each run once: 2,302 M instructions before, 378 M after, about 540 M in V8 without its JIT. On YouTube these walks were two thirds of the time of compiling, which itself was a fifth of the whole.

**Results that fit in registers.** Every small function of the parser returned a result with room for an error message in it, through memory. The error is in a box now, and the next token is written over the old one instead of being carried up through four functions.

**Short names as numbers.** Most names in minified scripts have fewer than 8 letters. Eight bytes are read at once, their length comes out of a few additions, and the name itself is a number that a table of 8 kB turns into the unique string. Simdjson finds the ends of strings in a similar way ([Langdale, Lemire](https://arxiv.org/abs/1902.08318)); here ordinary 64-bit numbers do.

**No list of its own for each list.** Arguments, elements and statements that aren't finished yet lie in one vector shared by all constructions.

**Data stays text.** Pages carry their state as an object written in the script: `var ytInitialData = {...}`, `window.__STATE__ = {...}`. We made a node of every number in it, then an instruction, then a value, and threw the first two away after one use. V8's authors [advise](https://v8.dev/blog/cost-of-javascript-2019#json) pages to write `JSON.parse('...')` instead, since JSON is simpler to read. The engine can see that by itself: a literal that is JSON all the way through is checked once, and the only thing left of it is its place in the source. When the code gets there, the reader of JSON builds the object from the source. It needs half of what `JSON.parse` of the same text does, because nobody has to unpack the string first. Names without quotes, `!0` and `!1` count as data too, since minifiers write them.

Where that could go wrong:

- `__proto__` is an ordinary name in JSON and sets the prototype in a script, so such an object is read as code. So are names with escapes, which could hide it.
- `[[], {}] = x` is an assignment. A literal without a single string or number is never data.
- Looking for data in every bracket could be quadratic in nested ones. What stopped one look would stop every one that begins before that place, so no piece is looked at twice.
- Code of a function may run many times, and then ready instructions are quicker than reading. There data starts at 4 kB, elsewhere at 256 bytes.

`new Function(text)` without parameters read the text three times: to check the body, to check the parameters, and to use it. The first two say nothing new when there are no parameters.

**A measurement that misled.** The first program for this measured `new Function` on every script. Two thirds of it was turning text from one form into another and reading it again, which no page does. It showed the parser at 2.8 times V8's cost when the truth was 1.3.

**Checked.** The parts of test262 for the language, `Function`, `JSON` and annex B give the same three failures as before (25,141 passed), and a new test covers the cases above.

## 138. WebAssembly: the engine, without the browser yet

The design of section 122 is built, up to the point where JavaScript begins: `crates/wasm` reads and checks modules and runs them. No page can use it yet. Pages lose and gain nothing so far.

**What changed against the design, and why.**

- *A crate of its own.* The plan put it into `rf-js`, because functions, errors, the collector and `ArrayBuffer` are shared. But a call to JavaScript is not a call back here. The interpreter stops and says what it needs, like it does when its time is up. So the core needs nothing from the JavaScript engine, borrows nothing while scripts run, and is built and tested in seconds.
- *Operations of 16 bytes instead of 8.* See below. Code that has run takes more memory for it, code that hasn't still takes none.
- *SIMD and exceptions came with the rest*, because the official tests made it cheap to check them. So did tail calls.
- *Atomic operations.* ffmpeg's build for one thread is full of them. On memory that isn't shared they are ordinary operations, so they are here, and shared memory still isn't.

**What the others teach.** [Titzer's interpreter in place](https://arxiv.org/abs/2205.01183) and JavaScriptCore's IPInt run the module's own bytes, which starts at once and takes little memory, but both are written in assembler, which is where their speed comes from. [Whose baseline compiler is it anyway?](https://arxiv.org/abs/2305.13241) and [Copy-and-Patch](https://arxiv.org/abs/2011.13127) make machine code in one walk; that needs memory that can be executed, so `unsafe` and a much larger target for attacks. [wasmi's change to registers](https://wasmi-labs.github.io/blog/posts/wasmi-v0.32) and wasm3 stay within reach of plain code. The one trick of wasm3 that seemed out of reach was the last step of every operation: a jump to the next one, with the state of the machine in registers. Rust has no guaranteed tail calls yet (`become` is not stable). But an optimised build does turn a last call into a jump, if nothing is left on the stack.

**Speed.** Millions of processor instructions (`tools/licznik.py`), which don't depend on the load. Six small programs from C, `clang -O2`. The same results as node in all of them.

| | fib 32 | SHA | sieve | matrices | sorting | n-body |
|---|---:|---:|---:|---:|---:|---:|
| one loop with a `match`, 8 bytes | 1410 | 4563 | 3471 | 3266 | 5516 | 2070 |
| a function for each operation | 1062 | 2840 | 2128 | 2051 | 3530 | 1291 |
| 16 bytes, with the function in it and constants of 32 bits | 977 | 2347 | 1508 | 1810 | 3070 | 1134 |
| pairs of operations in one | 977 | 2183 | 1508 | 1471 | 2934 | 1035 |
| wasm3 | 766 | 1503 | 1029 | 1033 | 2538 | 620 |

So wasm3, in C, is still ahead: by time 1.0 to 1.5 times. We check every access to code and memory, and count jumps so that a page can be stopped. Next to a compiler every interpreter is slow: node needs 28 ms for the first and we about 130, for the matrices 35 and 205.

- The loop with a `match` lost its time around the operations, about 20 instructions for each: the compiler kept the state in memory and took all fields of an operation apart before it knew which it was. With a function for each operation the state is in its arguments, and there are only as many as a call passes in registers.
- *Nothing says when a last call isn't a jump.* The stack just grows until the program dies. A long loop on a small stack found it in the first run: an array of lanes read at a variable place, and a function that gave its result back through memory. Now a test runs each of the about 470 operations 40,000 times on 128 KB of stack. Builds without optimisation go back to a loop after every operation.
- `Option<u64>` comes back in registers and `Result<u64, Trap>` doesn't. That alone decided whether one operation could jump.

**Start.** Everything is checked when the module is read, since `compile` has to report errors, and a function gets its code at its first call. Checking goes through several threads when there is much of it.

| | MB | one thread, ms | several, ms | node, ms |
|---|---:|---:|---:|---:|
| sql.js | 0.7 | 13 | 5–8 | 3 |
| ffmpeg | 32 | 448 | 98–103 | 72 |
| OpenCASCADE | 66 | 874 | 228–229 | 157 |

In memory such a module takes its own size and 32 bytes for each function until something runs.

**Tests.**

- The official suite of version 2.0: 52,732 passed, 6 failed. The six expect an error where version 3.0, and Chrome, allow a constant to read a global variable of the same module.
- The suite of version 3.0: 58,176 passed, 63 failed and 3,954 not read by the parser of the test. That is what isn't built: several memories, memory with 64-bit addresses, types with a garbage collector, references to functions with a type.
- The older form of exceptions, which compilers still write: 88 of 88. Atomic operations: 305 of 307, and the two wait on shared memory.
- 85,680 damaged modules, of which about 8,000 were still valid and were run: no panic. Another 16,060 with overflow checks on, the same.

**Not yet:** JavaScript, a comparison on CoreMark, several memories.

## 139. Menus under the right button

A page now hears the right button: `pointerdown`, `mousedown` and `contextmenu`, and when it stops the last one, our menu stays away and the page gets `mouseup` and `auxclick` as well. While the button is down, `buttons` is 2, which maps that turn under the right button need. The middle button used to be reported as the left one there.

- **Shift and the right button** always open our menu, as in Firefox. In Chrome a page can take the menu away for good.
- Chrome opens the menu on the press and then doesn't tell the page about the release. We do the same, so a page doesn't get events that no other browser sends.
- The menu is about what lies under the mouse in the page or in a frame of another site. The old code asked for the link that was lit up, so it knew nothing when the keyboard asked.
- A picture that a script made (`blob:`) can be saved: its bytes come from the page the moment the menu opens. A picture from the network is asked for again, with the page as its sender.
- What is selected stays only when the button was pressed on it. Before, "Copy" and "Search for" about words elsewhere on the page came up under a link.

**Order.** [Split menus (Sears and Shneiderman, 1994)](https://drum.lib.umd.edu/handle/1903/386) cut the time in the field by 17 to 58 %, because the frequent items stood on top. [A later comparison (Findlater and McGrenere, 2004)](https://www.cs.ubc.ca/labs/edapt/papers/findlater2004.pdf) found that a menu which rearranges itself by use is slower than one that stays put. So nothing in our menus moves by itself, and a menu is only about what was pointed at: the rows of the page (back, reload, bookmark) come up where there is no link, picture or selected text. A picture inside a link would have at least 10 rows with them and has 6 without.

**Beside a short word.** The first version kept the selection only when the mouse was exactly on it. A paragraph is as wide as the page and a selected word is not, so the button pressed a little to the side lost it. Now the whole line beside the selection counts, unless something else lies there.

**What it costs.** Nothing measurable. An empty window shows its first frame after 29.7 ms (before 30.8) and holds 26.1 MB (before 26.8), medians of 10 starts each in turns, old and new on the same loaded computer. The program is 40 KB larger.

## 140. The interpreter on live pages: where its caches miss, and what machine code could bring

Before building better property caches, the engine counted what it does on five start pages (BBC, YouTube, GitHub, Al Jazeera, Flipkart).

| Reads of a property the cache at that place couldn't answer | BBC | YouTube | GitHub | Al Jazeera | Flipkart |
|---|---:|---:|---:|---:|---:|
| the object had another class than last time | 181 k | 292 k | 275 k | 556 k | 220 k |
| some prototype had changed since | 0.1 k | 23 k | 3 k | 2 k | 1.8 k |

**One number for all prototypes is enough.** Any change of any prototype makes all caches that go through prototypes ask again. It looked wasteful, and caches that depend on names were planned instead. They would save almost nothing: see the second row.

**`x["name"]` had no cache at all.** A text in brackets went the long way through a search in the class, although it is as constant as a name after a dot. Obfuscated code writes everything that way: the check for robots on Flipkart is a hash made of small functions that pass their state in `this["..."]`, more than 70% of the operations on that page. Now the parser makes the same thing of both. Numbers in quotes stay indices.

**Operations that end the loop.** The short loop started its frame again after each object literal, `typeof`, `in`, joined text or property under a computed key. They work on the heap alone, so they get just that, and the loop goes on. It also no longer looks up the realm and `this` at the start of every call.

| Instructions | before | after | V8 without its JIT |
|---|---:|---:|---:|
| a hash like the one on Flipkart, with names in brackets | 1,551 M | 840 M | about 610 M |
| 40 programs (JetStream, microbenchmarks, our own), geometric mean, from the change of the loop alone | 1 | 0.984 | |

The time of those 40 programs did not change measurably. Live pages, three pairs in turns, medians. "Before" is a build of section 137 without its "Two more of the same kind in the compiler", so a part of the difference, on YouTube probably most of it, comes from there:

| | instructions before | after | processor time before | after |
|---|---:|---:|---:|---:|
| Flipkart | 28.3 G | 23.4 G | 7.1 s | 6.3 s |
| YouTube | 17.9 G | 14.4 G | 5.2 s | 4.6 s |
| BBC | 14.4 G | 13.9 G | 4.6 s | 4.5 s |
| Al Jazeera | 32.1 G | 32.2 G | 9.5 s | 9.1 s |
| GitHub | 14.5 G | 14.5 G | 4.6 s | 4.9 s |

Al Jazeera and GitHub did not change; their times differ no more than single runs do. Memory did not change either.

**Tried and dropped: a miss answered inside the loop.** A place that meets objects of many classes searched the class by itself instead of leaving the loop. A test made of nothing else took 12% fewer instructions and `splay` 10%, but most other programs took 0.1 to 2.4% more, because the loop grew. V8 keeps a table of (class, name) for such places. Ours was not built: on the BBC and YouTube the searches that come from such misses take under 2% of the time, and the table would take memory in every tab and worker.

**What is left in the loop** is about 9 machine instructions to get from one operation to the next, a quarter of its work. Joining pairs of operations could save some of them; the most frequent pair on the BBC, a move before a call, is 7% of the operations there. Not tried. [Deegen](https://arxiv.org/abs/2411.11469) generates an interpreter where each operation jumps straight to the next, which needs guaranteed tail calls. Stable Rust has none.

### Machine code: numbers from real pages

Time in scripts that Chromium itself reports, mean of two runs on a busy computer, with and without its JIT. The last column is from our own profile: how much faster the whole page would be if the interpreter's loop, calls and rare operations took no time at all.

| | Chromium without JIT | with JIT | gain in scripts | ours, whole page, at the very most |
|---|---:|---:|---:|---:|
| BBC | 3.9 s | 2.7 s | 1.5 times | 1.5 times |
| YouTube | 4.7 s | 3.5 s | 1.4 | 1.2 |
| GitHub | 1.8 s | 1.2 s | 1.5 | 1.1 |
| Al Jazeera | 3.3 s | 1.8 s | 1.8 | 1.3 |
| Flipkart | 6.1 s | 3.2 s | 1.9 | 1.7 |

Two runs of the same page differed by up to 1.9 times, so the gains are rough. The costs from section 91 stand: 10 to 17 MB more in V8, `unsafe` that can't be avoided, a second way to get memory on Windows. The size of the program was not measured. Reading and compiling scripts takes 6 to 20% of the same pages, and a part of it could be saved on a second visit without any of those costs, so that comes first.

## 141. Pages in other scripts, motion nobody sees, `<details>` and `white-space-trim`

**Every Hindi news page crashed.** `swash`, the library that turns letters into glyphs, loses count when a syllable has a sign that goes above it from the front (reph), as in पार्टी (party) or शर्मा (Sharma). System fonts weren't guarded, so the whole page went down. Web fonts were, but one such word switched the font off for the whole page. Now such a word is shaped again without the rules of its script, and the page stays.

How often the library is wrong without crashing was measured with a separate program: words from the front pages of the BBC in eleven languages, shaped by `swash` 0.2.11 and by HarfRust 0.3.2, a port of the HarfBuzz that Chrome uses.

| language, font | words | look different | of them other glyphs | panics | ns a word: `swash` | HarfRust |
|---|---|---|---|---|---|---|
| Hindi, FreeSerif | 1359 | 1177 | 103 | 3 | 7619 | 9650 |
| Bengali, Noto Serif | 1205 | 286 | 255 | 3 | 7323 | 8411 |
| Gujarati, Noto Sans | 1527 | 77 | 64 | 2 | 10321 | 12228 |
| Telugu, Noto Sans | 1617 | 545 | 390 | 0 | 9782 | 14928 |
| Sinhala, Noto Serif | 1368 | 110 | 110 | 0 | 7520 | 10409 |
| Burmese, Padauk | 924 | 872 | 614 | 0 | 5843 | 145687 |
| Punjabi, FreeSerif | 1346 | 46 | 39 | 0 | 2867 | 3018 |
| Thai, FreeSerif | 614 | 6 | 0 | 0 | 11277 | 8369 |
| Tamil, Noto Sans | 1742 | 0 | 0 | 0 | 8171 | 8267 |
| Amharic, FreeSerif | 1936 | 0 | 0 | 0 | 2105 | 1343 |
| Arabic, the site's own | 1816 | 4 | 4 | 0 | 6183 | 3716 |
| Arabic, FreeSerif | 1816 | 177 | 1 | 0 | 3730 | 2959 |

Other glyphs mean a misspelled word: the front page of the BBC in Hindi opens now, but रिकॉर्ड (record) in its headline reads रिकॉडड. Where the glyphs are the same, they stand in other places: Hindi comes out about 4% too tight. The times are one run on a busy computer, with HarfRust's plan kept between words, as a browser would. Changing the shaper is the next step. It isn't clear yet why Burmese takes it so long.

**Al Jazeera's front page was blank.** It fades its articles in and out with `animation-timeline: view()`. We don't have animations driven by scrolling: such an animation stands at its end, which was fine for fading in and hid everything as soon as a page faded out too. But `@supports` said that we have them. Now it says no, and pages show what they keep for such browsers.

**A picture kept the width from its attributes.** `<img width=1470 height=1131 style="width:100%;height:auto">` holds a place before the file comes. When the file had the same proportions, the layout wasn't done again. But in a column that is as wide as its content the file's own width counts, so a story on haaretz.co.il had 78 pixels for its text and Chrome gave it 390. The layout already remembers which boxes were asked for the width of their content, and now only a picture in such a box has it done again, so the hundreds of others still cost nothing.

**Motion that nobody can see doesn't wake the page.** The Guardian has two endless animations on a play button 4,250 pixels down the page. With the window at the top they cost 59 frames a second and 18 to 20% of a core, and now the page draws 6 to 7 frames and takes 2.2 to 2.4% (three pairs, old and new in turns, on a busy computer). An animation rests when none of the places it passes through, with a margin of 100 pixels, is in the window. It has to change only colours or the transform, it mustn't be a transition, and its events still come on time. Scripts that ask get the state of this moment. Firefox slows such animations down instead of stopping them.

**`<details>`** has `::details-content`, one box for everything but the summary, which `content-visibility` hides. Without a `<summary>` there is a "Details" label that can be clicked. **`white-space-trim`** has all its values, with `discard-inner` of a block taking away whole lines only. One test stopped passing on the way, because it uses `white-space-collapse`, which we didn't have, and it had passed only since nothing was trimmed. That property works now, and so do `grid-row`, `grid-column` and `grid-area` in `getComputedStyle`, which used to be empty. In the ten folders of WPT that all this touches 24 more reference tests pass and none is lost. In the script tests of parsing for text and grid 73 more parts pass.

**The zoom test** failed under load because the driver moved the clock before it handed over the movement of the fingers, and the window does it the other way round. With the order of the window it passed 24 times out of 24 with eight copies at once.

**The plain dev build checks for overflow and is slow, and both showed something.** A flex container without items but with a line in its gaps counted to minus one. And a test of scrolling during a layout assumed how fast the layout is: without optimisation the reader got 1,313 pixels down and out of sight of what the test looks at.

**gov.pl doesn't open, and it isn't us.** `curl`, `openssl` and Chrome get the same: the server takes the connection, says nothing for about 12 seconds and hangs up. The error page used to say that the site couldn't prove who it is. Now it says that the site closed the connection.

## 142. Parts of a drawing have a place

Nothing inside an `<svg>` has a box in the layout, so `getBBox`, `getCTM`, `getBoundingClientRect` and the lengths of texts said 0, a click hit
the whole drawing and `:hover` never came to a bar of a chart. Every library of charts measures its labels, so they lay on top of each other.

**Nothing is written down while the scene is made.** An answer is worked out from the asked element and the elements around it: their transforms,
viewports and clips, multiplied on the way down. Only the pointer keeps something: a list of areas for the last drawing it was over, and only until
that drawing changes. A page with 1,500 icons and 1,500 labels that asks nothing takes 844 million instructions, and 826 before. The other 2% are the
same without the labels; they also hold what was merged meanwhile, and were not taken apart. The first count said 907: every path got its exact box, in case
a gradient wanted it. Only the count showed that, no test and no picture.

A page with 462 questions was asked in Chromium and here. 327 answers were different before, and 6 are now: two boxes that are empty by the specification
(below), two texts that Chromium makes wider by a pixel, and two of an emoji, whose font has other heights here.

**The first version was slower than having no answers.** A script that adds a label, measures it and adds the next one forces a layout each time,
and each layout made the whole scene again: 89% of the samples, a third of them in outlines of letters. But the answer doesn't come from the scene. Now a layout
forced by a script only marks the drawing as changed, and it is made once, when a frame or the pointer needs it. A drawing with an animation or a transition
from CSS is still made at once, because the start of a transition is found there.
A script that asks about motion, as `getAnimations` does, has it made too. That was missing at first: an animation in a drawing nobody had made yet
didn't exist, the script got an empty list, and two reference tests of `clip-path` waited for a frame that never came.

| ms, the best of three rounds in turns, on a busy computer | before | after | Chromium |
|---|---|---|---|
| 200 labels, each added and measured, beside 1,000 shapes | 1,356 | 112 | 25 |
| the same in an empty drawing | 984 | 35 | 10 |
| 5,000 `getBBox` | 36, all of them 0 | 86 | 12 |
| 5,000 `getBoundingClientRect` | 16, all of them 0 | 40 | 15 |
| the first `elementFromPoint` over 5,000 shapes | only the drawing | 16 | 3 |
| 1,000 `elementFromPoint` | only the drawing | 37 | 449 |

`getBBox` is still seven times slower than in Chromium, because each call works out the styles of everything around the element again.

In WPT ten folders of SVG went from 5,460 of 12,091 subtests to 6,803. Four files that used to fail at once now wait until the time runs out: the click
used to be refused, because something else seemed to lie over the element, and now they wait for a hand that this runner doesn't have.
Chromium gives a rectangle without a width its corner in `getBBox`. The specification says four zeros, and so do we; `getBoundingClientRect` keeps
the corner, because pages place tooltips by it.

**Patterns were empty.** The picture that compared gradients on text showed one text missing. The contents of a `<pattern>` were moved by the place of the tile,
so they fell outside it unless the tile started at zero, and with the default units it starts where the shape does. Now they start in the
corner of the tile, as in Chromium: seven kinds of patterns look the same.

Missing: `textPath`, `textLength`, `rotate` and the options of `getBBox`. The pointer takes a stroke with `non-scaling-stroke` for one that grows.
The line under a text has the colour of each part and not that of the element that asked for it.

## 143. Text of a PDF as a person would write it

A PDF says which shape stands where, not what was written. Arabic often comes backwards, with a character for each shape of a letter
or with dots apart from their letters. An Indian vowel comes before its consonant. A column of Japanese is one letter per line.

**Measured, not looked at.** 14 texts whose words are known (article 1 of the Universal Declaration of Human Rights, and sentences that mix scripts,
numbers and brackets) were printed to PDF by Chrome, Firefox and Cairo, and the files of Chrome and Cairo once more through Ghostscript, which throws
away most of what they say about their text. "All" was selected and copied in each viewer. 100 = every letter in its place, by edit distance; the
mean over the programs that printed the text:

| script | Chrome | Firefox | Poppler | before | now |
|---|---:|---:|---:|---:|---:|
| Arabic | 28 | 33 | 69 | 28 | 100 |
| Persian | 28 | 33 | 70 | 38 | 100 |
| Urdu | 31 | 34 | 71 | 51 | 99 |
| Hebrew | 70 | 66 | 88 | 27 | 100 |
| Hindi | 90 | 86 | 78 | 87 | 98 |
| Bengali | 93 | 71 | 62 | 73 | 99 |
| Tamil | 87 | 84 | 79 | 84 | 92 |
| Thai | 92 | 97 | 81 | 98 | 100 |
| Japanese | 100 | 94 | 96 | 94 | 100 |
| Japanese, columns | 100 | 83 | 6 | 83 | 100 |
| Chinese | 100 | 86 | 94 | 86 | 100 |
| Chinese, columns | 100 | 73 | 3 | 73 | 100 |
| Korean | 99 | 99 | 97 | 99 | 99 |
| English | 100 | 100 | 98 | 100 | 100 |
| **all 60 files** | 76.6 | 72.1 | 72.6 | 70.6 | 98.9 |

Files copied without a fault: 17, 5, 17, 5 and 46. For Firefox the text of the selection was taken, with joined shapes turned into letters as its
viewer does when it copies.

**What did it:**
- *Positions decide, never the order in the file.* Letters of a row are sorted by place, and the Unicode bidirectional algorithm (UAX 9) is undone.
  So it doesn't matter whether a program wrote the text in reading order or in that of the paper; reversing the first kind once more is what others trip over.
  A test runs random rows forward through the page's own layout and back.
- *`ActualText`.* Chrome and Firefox write the true letters there, and Chrome's viewer still gets only 25% of the Arabic that Chrome printed.
- *Brackets vote.* Some programs store the typed bracket and some the mirrored one. All brackets of a page are turned if they pair up better that way.
- *Vowels vote.* If more than a fifth of the Indian vowels that are painted first have no consonant before them, the page has them in the order of the shapes.
- *Tags.* In a tagged file, lines come in the order of its author. The way up from the pieces of one page is enough, so the tree of a book
  is never walked. It changed 5 of the 1134 pdf.js files, and all five read better: a title before its labels.

**Nothing else moved.** Of the 1134 files, 31 gave other text than before the change (before tags), and those 31 were looked at. One can't be judged: its
letters are mirrored, and its map says other words than the shapes.

**Selection.** CSS puts no space between joined letters, so the usual trick of stretching the substitute font by `letter-spacing` left Arabic a fifth too
wide. A line with joined letters is stretched as a whole, and the space after each word takes up the rest. Placing every word by a margin
was exact too, but left gaps and overlaps in the coloured band.

**The price.** Reading the text of a book of 352 pages takes 13% more instructions (2517 to 2834 million) and 1.6 MB more in the reader's process. The first
version took 18%: it copied every letter once more. Start-up memory is the same.

**Not solved:** a font whose map is lost (Tamil through Ghostscript: 60). The shapes themselves could still be recognised. A Korean word split at the
end of a line gets a space, in every viewer. A search for papers brought
benchmarks of English articles (Bast and Korzen, 2017) and none on the order of letters in other scripts; the notes that exist are in issues of extraction tools.

## 144. Animations that run with scrolling

`scroll()` and `view()`, named timelines with `timeline-scope`, `animation-range`, keyframes such as `entry 25%`, and `ScrollTimeline` and `ViewTimeline` in scripts. Until now such an animation stood still: at its beginning for `scroll()`, at its end for `view()`.

**What others tripped over.** A timeline depends on the layout and an animation may change the layout, so the specification lets a page settle once per frame. Chromium keeps a snapshot of every timeline and invalidates it. It also stored one offset for each moment when an edge of the element meets an edge of the scroller, which gives the wrong `contain` when the element is sticky at that moment ([crbug 1448294](https://crbug.com/1448294)).

**Here a timeline is not an object that lives.** An animation holds only the description of its timeline. After a layout, and in a frame in which something has scrolled, the engine reads the place from the finished layout and gives the animation its time in percent. When that changes the layout, it is done again, at most three times. The rest is the same as with ordinary animations: transforms, opacity and filters go straight into the ready list of commands. A timeline never asks for a frame by itself. Only a new animation that waits for its timeline asks, once. A page without such animations pays for one comparison of a flag.

Every meeting of two edges has a first and a last moment, because a sticky box can hold an element at an edge for a while. `contain` takes the outer ones and the crossings the inner ones.

**What the tests found:**

- Boxes of moving elements were found by the address of their old style. Elements that look alike share a style until they move, so a change of one could go to all of them. That was so for ordinary animations too, when several elements began to move at different moments. Now the element decides, and the address only tells its text from what is generated in it.
- A script heard that its animation was ready only if it asked. When a layout, and not a frame, started the animation, nobody told the script, and `await animation.ready` waited for ever.
- `scrollLeft = -50` did nothing on a page that begins on the right, while `scrollTo(-50, 0)` worked: negative places were taken for the beginning.

`@supports (animation-timeline: view())` says yes again (section 141 had turned it off). Al Jazeera's front page, which was blank because of it, shows its articles at the top and further down.

WPT `scroll-animations`: 29 of 34 pictures (0 before) and 980 of 1059 assertions. What is missing: names of timelines kept apart between a shadow tree and the page, scrollers that scroll one way only and are passed over by the other axis, `ident()`, sums as `CSSMathSum`, and shorthands put together again in `style.cssText`.

## 145. What a hostile page could do, part one: other sites and the line

A review of our own code from the side of a page that means harm. Every fault below was found by reading, has a test, and is closed.

**Between sites**

- *A secure page took scripts over an open line.* Nothing stopped `http:` parts of an `https:` page, so anybody on the way could put a script into it. All its parts and frames now go to HTTPS. Other browsers refuse such scripts and move only pictures. One rule is as safe and mends more pages.
- *A frame of another site could send the reader away.* `top.location` worked at any moment. Now the frame has to be touched first, or be of the same site, or have `allow-top-navigation`.
- *A frame could act with the reader's login.* A foreign frame that moved itself to our server counted as a followed link, and cookies with `SameSite=Lax` went along. Now only those with `SameSite=None` do.
- *A page saved on the disk could read other files* through a canvas, `cssRules` or a JSON module. It still shows them, but gets nothing from them.
- *A picture could run as a script*, and `X-Content-Type-Options: nosniff` was ignored. A sheet from another server has to be called a sheet, or a private page could be read in pieces as CSS.
- `Referrer-Policy`, in the header, in `<meta>`, on links and in `fetch`. It can only hide more than we do ourselves: `unsafe-url` counts as the usual policy.

**The line**

- `Strict-Transport-Security`. The rule lives among the cookies, under a path that no address can have, so it got the match of domains, the file and the merging of several windows for nothing. Only a page opened by the reader may set it, and third parties don't use it, because hosts that are or aren't in the list can carry a number that names the reader.
- Two different `Content-Length` end the answer, and a connection with bytes left over is not used again. Before, the rest passed for the answer to the next request.
- WebSocket: a length close to 2^64 after a first fragment got past the limit; pongs piled up for a server that sends pings and doesn't read; thousands of tiny frames in one read were each paid for with a copy of the rest.

**Names of servers.** The network and the scripts read them in two ways. `http://2130706433/` was this computer for one and a stranger for the other, and a link to `bücher.example` led to a path on the page's own server. Now one function does it for both. Addresses always show Punycode, so letters of another alphabet can't pose as a known name.

**Regular expressions.** A dear pattern ended with an error after 300 million steps. Now, after the first million, the matching remembers which choices have failed at which place, and doesn't try them again. That is right only when the past of a choice doesn't matter, so not with references to groups, inside of counted loops or inside of lookarounds. `^(a+)+$` on 3,000 letters gets its answer instead of an error. 60,000 random patterns give the same answers with the memory and without. Sources: Davis, Servant and Lee, *Using Selective Memoization to Defeat Regular Expression Denial of Service* (IEEE S&P 2021); Barrière and Pit-Claudel, *Linear Matching of JavaScript Regexes* (PLDI 2024).

**Looked at and found sound:** HTTP/2 against floods and broken frames, HPACK, limits of unpacked data, CORS, names of downloads, files of the profile (rights, saving in one move, a lock between windows).

**What a page can nest, part two.** Section 126 left more ways to end or hang the whole program, each a few lines long. A screenshot of the page, program start included, stopped after 30 s:

| Page | Before | Now |
|---|---:|---:|
| 50,000 elements put into one another by a script | stack overflow, the program ends | 0.4 s |
| `:has(` 50,000 times | over 30 s | 2.2 s |
| `columns: 2` in 100 levels: every container tries several heights, and lays out all inside it for each | over 30 s | 0.6 s |
| 60 variables, each `var(--next, var(--next))`, and the last one missing | over 30 s | 1.8 s |
| 60 variables, each using the next one three times | 8.9 s | 0.3 s |
| `var(--a,` 50,000 times | over 30 s | 0.5 s |
| One tag with 100,000 attributes: each name was compared with all before it | over 30 s | 3.8 s |

- An element inside of more than 640 others has no boxes. The HTML parser stops at 512, so only scripts and XHTML get that far. Firefox has a limit of the same kind (`MAX_REFLOW_DEPTH`). The deepest page allowed needs 2 to 4 MB of stack in 26 kinds of boxes, and a little over 4 in one; the window has 8. The linker is told to give as much on Windows too, where the default is 1 (not tried there).
- Columns inside of four other columns aren't divided. This is less than other browsers do.
- The value of a variable is remembered while the others are looked for, and all values of one element that are put together from others may have 16 MB.

**The window**

- A page could make the history of its tab grow for ever with `pushState`, and push everybody else out of the 10,000 places of the browser's history. A tab keeps 50 steps, as in Chrome, and one server gets at most a quarter of the places.
- The name of a server too long for the tab or for a question lost its end, which is the part that tells whose it is. Now it loses its beginning.
- A page that takes the whole screen could draw a browser with any address on it. It is named there for 4 seconds, and can't take that away.

## 146. Dragging, and a clipboard of our own on Wayland

Files, links, pictures and selected text can be dragged into pages, out of them, between them, onto the bar and into other programs. `winit` has no dragging on Wayland, and `smithay-clipboard` carried only text and waited for the other program without end: with one that never answers, the whole browser stood still. `crates/shell/src/wayland.rs` replaces it. It stands on `wayland-client`, which `winit` brings anyway, with one listening thread, as before. Whoever reads or writes another program's data does it on a thread that nobody waits for.

**One path for everybody.** The page has two sides, "what do you give away" and "what would you do with this here", and the browser stands between them. On Wayland the system moves the mouse during a drag; elsewhere, and in tests, the browser does the same with its own. So the tests need no window, and X11 and Windows have dragging inside the browser already.

**Where others tripped, and we first did too:**

- *A pipe that says "later".* GTK reads the clipboard through a pipe that doesn't wait when it is full. A plain write to it ends after 64 KB with an error, and of 320 KB of text a fifth arrived. Now the writer tries again, and gives up only after 30 s in which nobody reads.
- *The path of a file.* File managers send the paths of the files as plain text too. A page would learn the reader's name and folders from it. Text that comes with files is thrown away, as in Chrome.
- *A file by its address.* A page can put `file:///etc/passwd` into what is dragged, and the program where it is dropped would take that for the reader's file. Only `http` and `https` addresses leave the browser, and only those open on the bar.
- *Ctrl during a drag.* The keyboard is silent then and the system chooses the effect by itself. When it chooses a copy although we asked for a move, that is Ctrl. If we then asked for a copy ourselves, it would stay one after Ctrl goes up.
- *A program that never says it is done.* The next press ends such a drag, or the mouse would go on carrying a thing that is long gone.
- *Finishing what nobody took* is an error for which the system closes the whole window, so it is said only after an accepted drop.

**Decisions.** A file that the page doesn't want opens in a new tab. Chrome and Firefox put it in place of the page, and whoever misses a drop zone by a few pixels loses the form. A link let go over its own page does nothing. A press on selected text no longer takes the selection away, only a click does; before, selected text couldn't be picked up at all.

**Checked** on a hidden screen with a GTK window as the other program: text of 100,000 letters in both directions, a picture into the page, the marked text both ways, a file into a drop zone, text into a field, a link into the other window, a drag given up, a program that never answers and one whose window has closed.

**Dark controls.** `<meta name="color-scheme">` now counts, and showed at once that a dark page had blue links on black and white fields. Links, fields, buttons, bars and the names of the system's colours have their dark variants, measured in Chromium. Side by side the two pictures differ in the drawing of dates, the arrow of lists and the corner of `<textarea>`, as in light.

**What it costs.** Nothing measurable. First frame of an empty window: 13.8 ms without dragging and 13.9 with it. Memory: 26.6 and 26.9 MB, with the program's own pages the same to within 20 kB. The program is 15 KB smaller, since `smithay-clipboard` and what it brought are gone. A paste of 200,000 letters into a field takes 0.1 s in both. Medians of 10 starts in turns, on one loaded computer.

**A false alarm worth knowing.** The first comparison said 2 MB more. All of it was clean pages of the program's file, which the system maps from its cache in larger or smaller pieces depending on how the file got there. Two copies made at the same moment take the same. Whoever compares memory of two builds should copy both afresh first, or look at `Private_Dirty`.

## 147. What the engine learned about a script, kept for the next visit

Our parser checks every function once, throws its body away and remembers where the function ends and which outer names it uses. When the function is called for the first time, it is read again, and the functions inside it are skipped. So most of the reading on a page is spent on functions that nobody calls. Now this table is kept on disk, and on the next visit the parser jumps over a function without looking at it.

**What others do.** [V8](https://v8.dev/blog/code-caching-for-devs) keeps the bytecode of functions compiled by the time the script ends; the second visit makes it and the third uses it. [Firefox](https://blog.mozilla.org/javascript/2017/12/12/javascript-startup-bytecode-cache/) keeps bytecode too, together with the source. Bytecode is a program: when it is damaged, the engine runs something else than the page wrote. A table only says where to skip, is many times smaller, and works from the second visit on. [V8's preparser](https://v8.dev/blog/preparser) makes a similar table, but we found no sign that it is kept between visits.

**Which functions ran, too.** The first idea was to compile those at once. It would bring nothing here: with a table a function that runs is read exactly once whenever it is compiled. The knowledge makes the table small instead. What sits inside a function that never ran is left out, because nobody will ask about it. If somebody does, that one function costs as much as on the first visit.

**When it can't go wrong.** A table belongs to a hash of the whole script, of whether it is a module, and of the engine's own sources, so a new build never meets an old table. The file starts with a hash of the rest. The table is checked again while it is unpacked, and when the parser fails with one, it starts over without it. 40,000 tables damaged on purpose, past the hash: no panic.

**On disk.** One file per site and embedding site, named by a hash, at most 1 MB, all of them at most 24 MB. It is written at least 5 s after the first script, once the page has loaded or after half a minute. Clearing history or site data removes it, and so does a server's `Clear-Site-Data: "cache"`. Without a folder nothing is kept, which is the place for private windows.

| | first visit | second visit |
|---|---:|---:|
| reading 112 scripts, 10.2 MB, with nothing run | 1,243 M instructions | 80 M |

Live pages, a new process each time, three pairs in turns on a busy computer, 14 s of watching, medians for the whole browser:

| | YouTube, first | second | Flipkart, first | second | BBC, first | second |
|---|---:|---:|---:|---:|---:|---:|
| instructions | 17.0 G | 15.6 G | 36.8 G | 35.0 G | 22.9 G | 22.6 G |
| processor time | 5.22 s | 4.91 s | 10.01 s | 9.53 s | 7.87 s | 7.84 s |
| time in scripts | 1.47 s | 1.09 s | 1.64 s | 1.65 s | 0.76 s | 0.66 s |
| first content | 304 ms | 291 ms | 154 ms | 173 ms | 186 ms | 198 ms |
| memory (PSS) | 199 MB | 199 MB | 203 MB | 191 MB | 127 MB | 128 MB |
| file on disk | | 300 kB | | 161 kB | | 83 kB |

**What the first visit pays.** Making a table for one 615 kB script took 9 M instructions on top of 383 M in the bare engine, 2%. Hashing the script and writing the file come on top and were not measured apart.

The first content does not come sooner: the differences are as large as those between single runs, and these pages show something before their big scripts run. Memory did not change either; Flipkart's 11 MB is not explained by tables, which are far smaller. The scripts themselves are still fetched again, because our HTTP cache lives in memory only.

**Smaller tables.** Functions next to each other often use the same outer names. A name is now written once for all of them, unless a block around them declares it again. Finding that out costs 1% more instructions on the first reading (1,230 to 1,243 M). Deflate, already in the program for other uses, takes off another third.

## 148. WebAssembly on pages

Pages can use WebAssembly now: modules, instances, memories, tables, global variables, tags and exceptions, compiling while a file arrives, 64-bit numbers as `BigInt`, and modules sent to workers. The engine is the one from section 138.

**What if a last call isn't a jump?** That engine relies on the compiler turning the last call of every operation into a jump, and nothing in the language promises it. If one build didn't, a loop on a page would overflow the stack and end the browser. Now the program checks itself. Before the first function gets its code, each of the about 470 operations runs twice, and an operation behind it says how deep the stack is. If the depth ever differs, all code gets a return to the main loop before every operation. That is 2.1 to 2.8 times as many instructions, but the stack can't grow. The check takes about 0.5 ms, once, and only when a page uses WebAssembly. A bounded depth, counted in every operation, was the other choice; it would have cost something in each of them, in all builds.

*The check was wrong twice, and each error hid the other.*

- It asked for the address of `&0u8`. Rust makes a constant of that, at the same place for every caller, so the check compared a number with itself and measured nothing.
- Its own sample of one operation was a word too short, so it stopped early and called every build bad. All builds took the slow way, and all tests passed. Only the measured speed showed it.
- With the second error repaired, a build without optimisation was called good, and a test overflowed its stack: the one that says a page can't do that.

Now four tests hold the check. It has to get to its end in every build, to see that a deeper call has another address, and to say "jumps" in optimised builds and "no" in others. The fourth runs every operation 40,000 times on a small stack. I also spoiled one operation in an optimised build on purpose, and the check noticed. It took 4.8 ms at first. Most of that was the stack of a new store, and asking the system for the number of processors for a module of 60 bytes, which every small module of a page would have paid too.

**Who owns the bytes of a memory.** Scripts see a memory as an `ArrayBuffer`, and the interpreter wants it as plain bytes, without `unsafe` and without copying. So the bytes always live in the buffer. When an operation needs them, the interpreter stops, takes them, and goes on; before any script, pause or garbage collection they go back. Both moves are a swap of a vector.

**A page can't freeze or fill the tab.**

- Loops count their jumps, and after 65,536 of them the page's clock is checked: the same 30 seconds as for scripts, the same stop button. Copying and filling memory count by their length.
- Memories, tables and exceptions count to the memory of the tab. `memory.grow` gives −1 when there is no room, after a garbage collection.
- Modules over 100 kB are checked on another thread.

**What pages without it pay.** The same commit without and with WebAssembly, on the same computer:

| | before | after |
|---|---:|---:|
| page without scripts, million instructions | 26.9 | 26.9 |
| page with scripts, million instructions | 142.7 | 142.8 |
| page without scripts, memory, median of 5 | 25.1 MB | 24.5 MB |
| page with scripts, memory, median of 5 | 30.5 MB | 30.4 MB |
| program, `pomiar` profile | 39.18 MB | 39.80 MB |

The differences in instructions and memory are noise. The name `WebAssembly` is made when a script first mentions it.

**Real pages.**

- *A game.* [Doom](https://diekmann.github.io/wasm-fizzbuzz/doom/) can be played, at 32 to 36 pictures a second of the 35 it aims at. It takes about 41% of a processor core, painting the page included, and took about 60% in the slow mode.
- *A photo tool.* [Squoosh](https://squoosh.app/) compresses its sample photo from 2.79 MB to 862 kB with MozJPEG. It takes 18 to 29 s, depending on what else the computer does, which is slow (61 s in the slow mode), though the page stays smooth meanwhile, since the work is in a worker. The tab takes up to 650 MB then.
- *A map.* The [GeoPackage viewer](https://ngageoint.github.io/geopackage-viewer-js/) opens a database of rivers with SQLite and draws it, 27 to 82 ms for each tile. The map under the rivers stays empty, because its server didn't accept a secure connection, from `curl` either.
- *Video.* ffmpeg (32 MB) on a page of our own, in a worker: ready in 3.0 s, a frame of a WebM film as PNG in 2.2 s, and one second of it to H.264 in 2.0 s, at 320×180. Its own demo page asks for consent, which we don't give.
- [Graphviz](https://viz-js.com/), [SQLite](https://sql.js.org/examples/GUI/), [OpenCV](https://docs.opencv.org/4.x/js_canny.html) and [wat2wasm](https://webassembly.github.io/wabt/demo/wat2wasm/) work.

**Tests of web-platform-tests.**

| | passed | of |
|---|---:|---:|
| `wasm/webapi` | 572 | 572 |
| `wasm/jsapi` | 2,088 | 2,213 |
| `wasm/serialization` | 24 | 34 |

Tests marked as tentative are left out, as everywhere here. In `jsapi` 108 of the 125 failures are two proposals we don't have: strings of JavaScript as imports (68), and suspending a call on a promise (40). Another 10 need memory shared between threads, 5 need windows opened by a frame, and in 2 the property `stack` of an exception doesn't throw on the prototype. In `serialization` some tests lack files we didn't download. Others need `Notification` in workers or windows opened by scripts, and one expects a `SharedWorker` to refuse a module, which ours takes.

**Not yet:** shared memory and threads, those two proposals, types with a garbage collector, several memories and 64-bit addresses. Pages that ask first are told no. Many games also need WebGL.

## 149. A film that keeps in step with the screen

**The question.** A film of 60 pictures a second ran at 43 on YouTube, while `getVideoPlaybackQuality` said that none was dropped. Is it speed?

**First the counter.** It counted what was decoded. Now a picture that gave way to the next one before anybody painted it is a dropped one. While the film is out of sight, or the window is covered, none is.

**It was not speed.** With an honest counter the window showed 59.5 frames a second, and still 4 to 41 of the film's 60 pictures never got into any of them. A sleeping thread put each picture in its place at the right time, and the screen took whatever was there. When the two were close in time, one frame got two pictures and the next one none, for minutes, until they drifted apart. How bad it was depended only on the moment in which the film had started.

**Now the frame takes the picture.** The film's thread hands pictures over up to 8 ms early, with the time when each is due. At most three wait. Every frame of the window takes the next one, and leaves one out only when the one after it is 40 ms late. A film a frame behind its sound is not noticed; a missing picture is. Callbacks of `requestVideoFrameCallback` come with the frame that shows their picture, and `mediaTime` is the time of that picture.

A real window on a hidden screen of 60 Hz, old and new by turns on the same busy computer, pictures dropped a second (each number is five seconds of one run):

| | before | after |
|---|---|---|
| 1080p60 | 0.8, 1.8, 2.0, 2.2 | 0.0, 0.0, 0.4, 0.2 |
| 720p60, the page works 3 ms in each frame | 1.6, 0.8 | 0.0, 0.2 |
| 1080p60, the same page | 1.6, 4.0 | 0.2, 0.6 |

How it compares with Chrome is in the next section.

On a computer that is busier still, so that the window itself gets only 45 to 55 frames a second, both versions lose what there is no frame for.

**A decoder that fell behind showed 5 pictures a second.** It decoded nearly all of them and threw them away unpainted, although painting is a fifth of the work. Now everything up to 45 ms late is painted, and after that 30 pictures a second.

**The first picture.** After `play()` a film that is ready shows its next picture in 7 to 18 ms, and that picture is due after 17. The 52 ms of the last comparison were a film whose decoder was not running. Two such cases:

| ms, busy computer | Rustafari | Chrome | Firefox |
|---|---|---|---|
| a new film, `play()` at once | 94, 103, 127, 120 | 65, 119, 90, 70 | 99, 74, 83, 71 |
| paused for 10 s, then `play()` | 83, 111, 674 | 5 | 126 |

After 8 s of pause our decoder goes away and its memory with it. Now the mouse over a paused film brings it back, also when the page has its own controls above the film: it gets there long before the click. Starting with the keyboard still takes that long. For a new film we stay about 30 ms behind. A third of the time is the system loading FFmpeg with some ninety libraries. A spare decoder would save it and take 7 MB on every page with a film, so it was not made.

**What didn't work.** A store of decoded pictures that grew from 6 to 14 when a film came late took 28 MB more at 1080p. Where the computer has time for the film it was not needed, and where it hasn't it was drained as fast. Removed.

**What misled.** At a low priority (`nice 15`) on a full computer the decoder gets too little time and every version looks equally bad, so the versions could only be told apart at normal priority. And the first good result was luck: only several starts of the same film showed how much depends on the phase.

## 150. The compositor paints the film

**The idea.** A film with nothing above it needs no pixels from us. The decoder has planes of brightness and colour, and the compositor can read those from shared memory and make pixels of them on the graphics card, where all windows are put together anyway. Wayland has everything for it: `wl_subsurface`, `wp_viewporter`, `wl_shm` with YUV 4:2:0, and `wp_color_representation` for the matrix. No new library: `winit` and `softbuffer` bring these already.

**A prototype first.** A separate program of 80 lines, one new 1080p picture in each frame. Pixels: 10% of a core for the program and 27% for the compositor. Planes: 4% and 9%. The compositor gains the most, because three bytes for two pixels go to the graphics card instead of eight.

**What the browser does.** The decoder copies the planes into the shared memory instead of painting. When the film is shown smaller, it makes them smaller with the filter of our own painting, because the compositor's is worse. A larger one is stretched by the compositor. The film lies on its own surface above the window. Moving, cropping at the window's edge and the next picture all change in the same frame as the page. While only the film changes, the page paints nothing.

**What lies on the film.** YouTube has round corners and controls there, so "nothing above it" would leave out the most important site. Each such place gets a small surface of its own. Its transparency needs no special code for corners, gradients or blending: the place is painted once over a black film and once over a white one, and the difference says how much shines through. It is painted again only when it changes. Where something reads the film (`backdrop-filter`), where a popup of the browser covers it, or with a fractional scale of the screen, the window paints the film as before.

**What went wrong.** The first photograph of the screen had steps on the edges of colours. GNOME's compositor smooths nothing when a surface is shown in its own size, not even the planes of colour, which have half the samples. A source narrower by 1/256 of a pixel turns smoothing on and changes no brightness. It also ignores `chroma_location` and looks for colour between two pixels, while films have it on the left one. So the decoder moves colour by a quarter of a sample. On a test picture with strong colours the error against the original colour was 6.8 for our own painting, 9.5 without smoothing, 8.8 without moving, 8.3 with a linear filter, and 7.5 with the cubic one that stayed. So in a film shown in its own size, edges of strong colours are a little softer than in our own painting.

The second photograph had soft red letters in a film shown smaller: half of the samples of the smaller picture are fewer than the film has. Such films go as YUV 4:4:4, with a sample of colour for each pixel. Next to our own painting 99.5% of the pixels differ by 0 or 1 of 255, and none by more than 3.

Naming the place of colour for 4:4:4 is an error of the protocol, and the compositor closes the whole window for it. It can be taken back only by making the object anew.

**What misled.** The script counted the time of threads that were alive at the end. Our painting started helpers for each picture, and those were gone by then, so it looked cheaper than it was. Now whole processes are counted.

A film in a real window of a hidden 60 Hz screen, old and new by turns on the same busy computer. Chrome and Firefox had one or two runs each, on the same morning but not by turns with ours, so small differences to them mean nothing. Per cent of one core, the browser with its decoder and then the compositor:

| | before | now | Chrome | Firefox |
|---|---|---|---|---|
| 1080p60 shown in 720 lines | 133 + 17, 126 + 14 | 107 + 8, 108 + 8 | 109 + 4, 113 + 4 | 92 + 2 (44 frames a second) |
| 720p60, the page works 3 ms in each frame | 94 + 15, 98 + 16 | 59 + 9, 63 + 9 | 81 + 4 | 107 + 3 |
| 720p60 with round corners and a bar of controls | 89 + 16, 85 + 16 | 43 + 8, 42 + 8 | 74 + 4 | |
| memory, 1080p60 | 136 MB | 128 MB | 603 MB | 749 MB |

At 1080p60 that is level with Chrome, not ahead: making the planes smaller takes about a third of a core. At 720p60 it is ahead.

**Two mistakes on the way.** `requestVideoFrameCallback` was tied to the pictures that reach the page. A film out of sight is decoded without pixels, so none reach it, and scripts waited for ever: 8 of 13 web platform tests instead of 11. Films out of sight go by the player's own count again, and 12 pass.

A paused film sends its decoder away after 8 seconds, and then the window paints it once more. After painting, the page looks at what is under the mouse, and a film under the mouse got its decoder back, because a click may follow. So a paused film with the mouse on it would have started a decoder again and again. Now only a mouse that has moved does that.

## 151. What one change on a long page still made anew

The long Wikipedia article (World War II, 38,000 boxes) in a real window: after the seams of section 133 a change that no seam could hold still cost 70 to 90 ms. The question was whether the plan for painting should wait until somebody paints.

**It shouldn't.** In rides of 30 to 35 s, 13 to 19 plans were made and none was thrown away unpainted. A lazy plan would only move its cost to another place of the same frame. What helped was doing less:

- **False dependencies in the tree.** Changing one paragraph built 8,900 boxes again, because an element that reads a counter or a quotation mark counted as depending on everything before it. Eight `<q>` in the list of sources were enough. Now the tree notes which counters from outside an element has read or changed and what they were. If they are the same again, its boxes stay, and the counters go on from the noted values. The depth of quotations is one more such counter. `counters()`, a counter that nobody has started and one behind `contain: style` are still taken for a change.
- **Floats that leave their box** were looked up in a way that grew with the square of their number. Now one walk finds them all.
- **The plan.** The layout marks boxes that are not exactly as they were, or have moved otherwise than as a whole. The plan keeps an entry for plain content (nothing in it is clipped, grouped or out of order) with the area it takes, and passes by such a box when it isn't marked and its surroundings mean the same. What it notes about heights counts from the top of the box, so it stays true when the box moves.

| median of 21, the range of six rounds in turns | before | counters and floats | with the plan |
|---|---|---|---|
| another colour in the contents | 67 to 77 ms | 21 to 34 ms | 19 to 23 ms |
| folding a part of the contents | 65 to 82 ms | 17 to 34 ms | 19 to 22 ms |
| padding of one paragraph | 73 to 96 ms | 45 to 71 ms | 19 to 29 ms |

For the first two the last step is inside the noise of the clock, so instructions decided: one fold takes 41 million instead of 75. A plan now looks at 6,600 of 38,700 boxes and takes 4 to 5 ms instead of 16. Peak memory didn't grow.

**In the window**, two rides of 30 s with two fingers down the article. The layouts of a ride together took 1,446 ms before and 416 now, the longest 94 ms and 21. How even the pictures were depended on what else the computer did:

| 95 % of the gaps / the worst one | before | counters and floats | with the plan |
|---|---|---|---|
| busy computer | 27.9 / 89 ms | 23.5 / 123 ms | 22.5 / 114 ms |
| half idle or less busy | 22.1 / 74 ms | 18.2 / 47 ms | 18.9 / 39 ms |

So the plan did not make scrolling itself more even than counters and floats had. The article only makes a dozen plans in such a ride. In the calmer ride four of the five longest gaps (33 to 39 ms) are still the moment when a new section gets marked in the contents: 16 to 21 ms of layout, 6 to 7 of commands and 3 to 5 of painting, all in one frame. The fifth is one slow painting.

**What went wrong on the way.** The first version of the plan passed all tests and did nothing on the real page: it gave up on pages with columns, where the sources are, and was slower than before. Only a count of the boxes it looked at showed that, and a test now holds that count. In the notes about counters, an element that touched one counter twice, once its own way and once through `counters()`, kept only the nearer origin, and old numbers would have stayed on the page. A test found it. The random search couldn't have, because its rules used `counters()` only where the counter was started; now they don't.

**Research.** "Spineless Traversal for Layout Invalidation" (Kirisame, Wang, Panchekha, arXiv 2411.10659) walks only the dirty fields, in the order of a priority queue over an order-maintenance structure: 1.8 times faster on average than two dirty bits, over 2,216 frames, and slower on 17 % of them. No browser has it. It speeds up finding what is dirty. Here that was a small part: the time went into things that were called dirty and weren't. So the notes above come from the other half of the idea, self-adjusting computation (Acar; Adapton): keep what a piece has read, compare values and not only the fact of a change.

**Tests.** Random changes, each compared with a layout and a plan from nothing: 3,000 seeds by layout and 1,400 by pixels, every one with three kinds of documents and 30 or 40 rounds: no difference. After the merge with main 1,000 more by layout and 300 by pixels, also without one.

## Do zbadania

- Układ częściowy: wysokość w procentach w rozciągniętym elemencie siatki (`dynamic-grid-flex-abspos.html`) i SVG o zerowej wysokości wczytany do `<img>`.

- Skok na drugi koniec strony z wielkimi zdjęciami trwa ok. 120 ms, bo dekodują się w tej samej klatce. JPEG da się od razu dekodować w mniejszym rozmiarze, ale używany dekoder tego nie umie.

### Damaged pieces

The bytes given to a `SourceBuffer` are taken apart in the browser's own process, so before the merge they were damaged on purpose: 170,000 random cases (`crates/media/src/damaged.rs`), 20,000 of them with overflow checks. Three faults were found and fixed:

- A frame of length zero where playing should start panicked (`clamp` with its limits reversed).
- Frames without data didn't count towards the limit of memory, so a table of a few bytes could describe half a million of them for free. Each now costs 160 bytes, and there is a limit inside one `appendBuffer` too.
- Every new frame looked through all those of the last ten seconds. A file with nothing but very short frames ran for over a minute without reaching the limit. Now it looks only as far as frames have really been reordered, and reaches the limit in 0.36 s.
