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

## Do zbadania

- Okno z tą samą stroną zajmuje 132 MB PSS. Podejrzane są obrazy trzymane w pełnym rozmiarze i drzewo pudełek; rozkład nie jest jeszcze zmierzony.

## SVG jako scena wektorowa zamiast bitmapy (2026-12-23)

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

## Pamięć złożonych rysunków SVG (2026-12-23)

- **Problem:** duży rysunek liczony od nowa zajmował 8–15 ms w każdej klatce.
- **Zmiana:** scena od 1500 punktów trafia do bitmapy w rozmiarze ekranowym i znika po pierwszej klatce, w której jej nie widać. Wszystkie bitmapy razem mają limit czterech ekranów.
- **Pomiar (rysunek jako cała strona, skala 1, mediana klatki):** tygrys Ghostscript 8,5 → 0,4 ms, układ okresowy 9,9 → 0,35 ms, logo Wikipedii 2,4 → 0,2 ms. PSS: 13 → 18, 13 → 15 i 9 → 9 MB.
- **Bez poprawy:** szkielet (862 KB) większy od limitu nadal kosztuje ok. 10 ms na klatkę, a w skali 2 ok. 15 ms.
- **Skala 2:** pierwsza klatka tygrysa trwa 28 ms, a PSS sięga 51 MB. To najsłabszy wynik pod względem pamięci.
- **Decyzja:** zostaje, zwykłe ikony nadal są rysowane wprost.
