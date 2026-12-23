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

## 31. Silnik JavaScript: zgodność z test262 (2026-12-23)

Pomiar: `cargo run --release -p rf-js --example test262 -- ŚCIEŻKA`, klon z 2026-12-23, każdy plik w trybie zwykłym i ścisłym, 49 s na 6 wątkach.

| Katalog | Udane | Błędne | Pominięte | Udane z uruchomionych |
|---|---|---|---|---|
| `language` | 23 419 | 2 | 566 | 99,99% |
| `built-ins` | 18 918 | 2 | 5 088 | 99,99% |
| `annexB` | 1 012 | 0 | 62 | 100% |
| `harness` | 119 | 0 | 0 | 100% |
| `intl402` | 828 | 219 | 2 389 | 79,1% |
| razem | 44 296 | 223 | 9 592 | 99,50% |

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

## 32. Leniwe kompilowanie funkcji JavaScript (2026-12-23)

- **Hipoteza:** strona używa małej części swojego kodu, więc ciało funkcji wystarczy sprawdzić składniowo, a kompilować przy pierwszym wywołaniu.
- **Pomiar:** samo załadowanie biblioteki, release, jeden rdzeń, najlepszy z 10 przebiegów, z czasem startu procesu.

| Biblioteka | Leniwie | Wszystko od razu |
|---|---|---|
| typescript.js (9,1 MB) | 179 ms, 34 MB RSS | 370 ms, 77 MB RSS |
| lodash.js (546 KB) | 8,0 ms, 6,7 MB | 9,3 ms, 7,7 MB |
| acorn.js (245 KB) | 6,4 ms, 6,0 MB | 8,0 ms, 6,7 MB |

- **Decyzja:** zostaje. Pierwszy przebieg zapisuje granice funkcji i ich wolne zmienne, więc przy kompilacji nie czyta wnętrza funkcji zagnieżdżonych.
  Funkcje w nawiasie wywoływane od razu kompilujemy bez czekania.

## 33. Start i pamięć silnika JavaScript (2026-12-23)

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

## 34. Szybkość interpretera JavaScript (2026-12-23)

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

## Do zbadania

- Okno z tą samą stroną zajmuje 132 MB PSS. Podejrzane są obrazy trzymane w pełnym rozmiarze i drzewo pudełek; rozkład nie jest jeszcze zmierzony.
