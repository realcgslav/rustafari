# Rustafari

Przeglądarka internetowa w Rust z własnym silnikiem. Otwartość Firefoksa, jakość wyświetlania Chrome.
Najpierw Linux, później port na Windows.

## Priorytety (obowiązują przy każdym kroku i każdego agenta)

Kolejność ma znaczenie: przy konflikcie wygrywa punkt wyższy.

1. **Jakość wyświetlania stron**
2. **Lekkość**, szczególnie zużycie RAM i czas startu
3. **Design**

Przed każdą zmianą sprawdź ją względem tych trzech punktów. Jeśli zmiana pogarsza któryś z nich,
powiedz o tym użytkownikowi wprost, zamiast to przemilczeć.

W praktyce:

- Jakość: wzorcem jest specyfikacja i zachowanie Chrome. Efekt sprawdzaj na wyrenderowanym obrazie,
  a nie tylko testem jednostkowym.
- Lekkość: RAM i czas startu mierz, nie zgaduj. Nową zależność dodawaj tylko z uzasadnieniem kosztu.
  Rzeczy niepotrzebne do pierwszej klatki ładuj leniwie.
- Design: interfejs przeglądarki ma być dopracowany, ale nie kosztem punktów 1 i 2.

Uruchamiając subagenta, wklej mu te trzy priorytety i zasady pracy do promptu. Nie każdy typ agenta wczytuje ten plik.

## Zasady pracy

- **DRY i KISS wszędzie.** Jedno źródło prawdy, najprostsze rozwiązanie, które działa. Bez warstw i abstrakcji na zapas.
- To poważny produkt: powstaje, bo dostępne przeglądarki są słabe. Nie robimy zabawki ani demo.
- **Wymyślaj i testuj nieszablonowe rozwiązania.** Nie kopiuj architektury innych przeglądarek z przyzwyczajenia.
- **Nie powtarzaj cudzych błędów.** Zanim coś zbudujesz, sprawdź, na czym potknęli się w tym miejscu inni (Chrome, Firefox, WebKit, Servo, Ladybird) i co musieli potem przepisać. Zacznij od rozwiązania, które tę pułapkę omija.
- **Nie bój się przebudowy i zmiany paradygmatu**, gdy pomiar pokazuje lepszą drogę. Stary wariant wtedy usuń.
- **Celem nie jest dorównać Chrome i Firefoksowi, tylko być lepszym.** Testuj, krytykuj własne rozwiązania i ulepszaj. Przewagę wykazuj porównaniem: ta sama strona, ten sam komputer, te same warunki.
- O pomyśle decyduje pomiar. Wynik, także negatywny, dopisz do `docs/EKSPERYMENTY.md`.

## Praca publiczna

Projekt powstaje na oczach ludzi: https://github.com/realcgslav/rustafari

- Małe commity, gdy testy przechodzą, wypychane na bieżąco. Podpisuje je tylko tożsamość z lokalnego `git config`, bez dopisków.
- README zawsze opisuje stan faktyczny: co działa, czego brakuje i zmierzone liczby, także słabe.
- Agent w osobnym worktree commituje na swojej gałęzi. Scala i wypycha główna sesja.
- Każdy worktree buduje w swoim `target/build-dir` (ustawia to `.cargo/config.toml`). W nowym worktree zacznij od `tools/zasiew.sh`: przejmie gotowe zależności z głównego katalogu.
- Układ i testy WPT sprawdzaj na `--profile pomiar`. `--release` (LTO, kilka minut) tylko do końcowego pomiaru czasu i pamięci. Przy pracy równoległej dawaj `-j 6`.
- Przed commitem sprawdź kod wyjścia samego `cargo`, a nie polecenia za potokiem.

## Decyzje użytkownika

- Własne: HTML, CSS, DOM, layout, malowanie, HTTP, UI i silnik JavaScript.
- Z crate'ów: TLS (`rustls`), okna (`winit`), dostęp do GPU (`wgpu`), fonty i shaping, dekodery obrazów.
- Silnik JavaScript powstaje od początku, równolegle z renderowaniem.
- Licencja: MIT OR Apache-2.0.
- Kod ma pozostać przenośny na Windows: elementy zależne od platformy trzymaj w wydzielonych modułach.

## Język

Z użytkownikiem rozmawiaj po polsku, z pełnymi znakami diakrytycznymi. Komentarze w kodzie też po polsku.
