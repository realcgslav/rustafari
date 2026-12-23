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

## Do zbadania

- Okno z Wikipedią zajmuje 132 MB PSS. Do sprawdzenia: ile daje dekodowanie obrazów w rozmiarze wyświetlania i zwalnianie tych daleko od widoku.
