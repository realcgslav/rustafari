//! Kompresja nagłówków HTTP/2 (HPACK, RFC 7541).

use std::collections::VecDeque;

/// Rozmiar tablicy dynamicznej po obu stronach. To wartość domyślna, więc nie trzeba jej ogłaszać.
const TABLE: usize = 4096;
/// Narzut wpisu narzucony przez specyfikację.
const ENTRY: usize = 32;

const STATIC: [(&str, &str); 61] = [
    (":authority", ""), (":method", "GET"), (":method", "POST"), (":path", "/"), (":path", "/index.html"), (":scheme", "http"), (":scheme", "https"),
    (":status", "200"), (":status", "204"), (":status", "206"), (":status", "304"), (":status", "400"), (":status", "404"), (":status", "500"),
    ("accept-charset", ""), ("accept-encoding", "gzip, deflate"), ("accept-language", ""), ("accept-ranges", ""), ("accept", ""),
    ("access-control-allow-origin", ""), ("age", ""), ("allow", ""), ("authorization", ""), ("cache-control", ""), ("content-disposition", ""),
    ("content-encoding", ""), ("content-language", ""), ("content-length", ""), ("content-location", ""), ("content-range", ""), ("content-type", ""),
    ("cookie", ""), ("date", ""), ("etag", ""), ("expect", ""), ("expires", ""), ("from", ""), ("host", ""), ("if-match", ""), ("if-modified-since", ""),
    ("if-none-match", ""), ("if-range", ""), ("if-unmodified-since", ""), ("last-modified", ""), ("link", ""), ("location", ""), ("max-forwards", ""),
    ("proxy-authenticate", ""), ("proxy-authorization", ""), ("range", ""), ("referer", ""), ("refresh", ""), ("retry-after", ""), ("server", ""),
    ("set-cookie", ""), ("strict-transport-security", ""), ("transfer-encoding", ""), ("user-agent", ""), ("vary", ""), ("via", ""),
    ("www-authenticate", ""),
];

/// Długości kodów Huffmana dla bajtów 0–255 i znaku końca. Same kody wynikają z długości, bo kod jest kanoniczny.
const LENGTHS: [u8; 257] = [
    13, 23, 28, 28, 28, 28, 28, 28, 28, 24, 30, 28, 28, 30, 28, 28, 28, 28, 28, 28, 28, 28, 30, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    6, 10, 10, 12, 13, 6, 8, 11, 10, 10, 8, 11, 8, 6, 6, 6, 5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 7, 8, 15, 6, 12, 10,
    13, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 8, 7, 8, 13, 19, 13, 14, 6,
    15, 5, 6, 5, 6, 5, 6, 6, 6, 5, 7, 7, 6, 6, 6, 5, 6, 7, 6, 5, 5, 6, 7, 7, 7, 7, 7, 15, 11, 14, 13, 28,
    20, 22, 20, 20, 22, 22, 22, 23, 22, 23, 23, 23, 23, 23, 24, 23, 24, 24, 22, 23, 24, 23, 23, 23, 23, 21, 22, 23, 22, 23, 23, 24,
    22, 21, 20, 22, 22, 23, 23, 21, 23, 22, 22, 24, 21, 22, 23, 23, 21, 21, 22, 21, 23, 22, 23, 23, 20, 22, 22, 22, 23, 22, 22, 23,
    26, 26, 20, 19, 22, 23, 22, 25, 26, 26, 26, 27, 27, 26, 24, 25, 19, 21, 26, 27, 27, 26, 27, 24, 21, 21, 26, 26, 28, 27, 27, 27,
    20, 24, 20, 21, 22, 21, 21, 23, 22, 22, 25, 25, 24, 24, 26, 23, 26, 27, 26, 26, 27, 27, 27, 27, 27, 28, 27, 27, 27, 27, 27, 26,
    30,
];
const LONGEST: usize = 30;

struct Huffman {
    codes: [u32; 257],
    /// Symbole w kolejności kodów.
    order: [u16; 257],
    /// Dla każdej długości: pierwszy kod, liczba kodów i miejsce pierwszego w `order`.
    first: [u32; LONGEST + 1],
    count: [u32; LONGEST + 1],
    start: [usize; LONGEST + 1],
}

static HUFFMAN: Huffman = huffman();

const fn huffman() -> Huffman {
    let mut h = Huffman { codes: [0; 257], order: [0; 257], first: [0; LONGEST + 1], count: [0; LONGEST + 1], start: [0; LONGEST + 1] };
    let (mut code, mut placed, mut len) = (0, 0, 1);
    while len <= LONGEST {
        code <<= 1;
        (h.first[len], h.start[len]) = (code, placed);
        let mut symbol = 0;
        while symbol < 257 {
            if LENGTHS[symbol] as usize == len {
                h.codes[symbol] = code;
                h.order[placed] = symbol as u16;
                h.count[len] += 1;
                code += 1;
                placed += 1;
            }
            symbol += 1;
        }
        len += 1;
    }
    h
}

fn huffman_encode(s: &[u8], out: &mut Vec<u8>) {
    let (mut acc, mut bits) = (0u64, 0);
    for &b in s {
        let n = LENGTHS[b as usize] as u32;
        acc = acc << n | HUFFMAN.codes[b as usize] as u64;
        bits += n;
        while bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    if bits > 0 {
        // Resztę bajtu wypełniają jedynki, czyli początek znaku końca.
        out.push((acc << (8 - bits)) as u8 | 0xFF >> bits);
    }
}

fn huffman_decode(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 8 / 5);
    let (mut code, mut len) = (0u32, 0);
    for bit in s.iter().flat_map(|b| (0..8).rev().map(move |i| (b >> i & 1) as u32)) {
        code = code << 1 | bit;
        len += 1;
        if len > LONGEST {
            return None;
        }
        let nth = code.wrapping_sub(HUFFMAN.first[len]);
        if nth < HUFFMAN.count[len] {
            // Znak końca (256) nie może wystąpić w tekście.
            out.push(u8::try_from(HUFFMAN.order[HUFFMAN.start[len] + nth as usize]).ok()?);
            (code, len) = (0, 0);
        }
    }
    (len < 8 && code == (1 << len) - 1).then_some(out)
}

type Field = (Vec<u8>, Vec<u8>);

/// Tablica dynamiczna, wspólna dla obu kierunków. Najnowszy wpis jest na początku.
struct Table {
    list: VecDeque<Field>,
    size: usize,
    max: usize,
}

impl Default for Table {
    fn default() -> Self {
        Table { list: VecDeque::new(), size: 0, max: TABLE }
    }
}

fn weight(name: &[u8], value: &[u8]) -> usize {
    name.len() + value.len() + ENTRY
}

impl Table {
    fn resize(&mut self, max: usize) {
        self.max = max;
        while self.size > max {
            let Some((n, v)) = self.list.pop_back() else { break };
            self.size -= weight(&n, &v);
        }
    }

    /// Wpis większy od całej tablicy tylko ją opróżnia, tak każe specyfikacja.
    fn add(&mut self, name: Vec<u8>, value: Vec<u8>) {
        let (max, new) = (self.max, weight(&name, &value));
        self.resize(max.saturating_sub(new));
        self.max = max;
        if new <= max {
            self.size += new;
            self.list.push_front((name, value));
        }
    }

    fn get(&self, index: usize) -> Option<(&[u8], &[u8])> {
        match STATIC.get(index.checked_sub(1)?) {
            Some((n, v)) => Some((n.as_bytes(), v.as_bytes())),
            None => self.list.get(index - 1 - STATIC.len()).map(|(n, v)| (&n[..], &v[..])),
        }
    }

    /// Numer wpisu o tej nazwie i informacja, czy zgadza się też wartość.
    fn find(&self, name: &[u8], value: &[u8]) -> Option<(usize, bool)> {
        let all = || (1..).map_while(|i| Some((i, self.get(i)?))).filter(|(_, e)| e.0 == name);
        all().find(|(_, e)| e.1 == value).map(|(i, _)| (i, true)).or_else(|| all().next().map(|(i, _)| (i, false)))
    }
}

/// Liczba z przedrostkiem o `bits` bitach. `flags` to pozostałe bity pierwszego bajtu.
fn put_int(out: &mut Vec<u8>, flags: u8, bits: u32, mut n: usize) {
    let max = (1 << bits) - 1;
    if n < max {
        return out.push(flags | n as u8);
    }
    out.push(flags | max as u8);
    n -= max;
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn put_text(out: &mut Vec<u8>, s: &[u8]) {
    let packed = s.iter().map(|&b| LENGTHS[b as usize] as usize).sum::<usize>().div_ceil(8);
    if packed < s.len() {
        put_int(out, 0x80, 7, packed);
        huffman_encode(s, out);
    } else {
        put_int(out, 0, 7, s.len());
        out.extend(s);
    }
}

#[derive(Default)]
pub struct Encoder {
    table: Table,
    /// Najmniejszy rozmiar tablicy od ostatniego bloku. Trzeba o nim powiedzieć na początku następnego.
    resized: Option<usize>,
}

impl Encoder {
    /// Ile tablicy chce pamiętać serwer.
    pub fn limit(&mut self, max: usize) {
        let max = max.min(TABLE);
        if max != self.table.max {
            self.resized = Some(self.resized.map_or(max, |r| r.min(max)));
            self.table.resize(max);
        }
    }

    /// Koduje jeden blok. Nazwy muszą być małymi literami.
    pub fn encode<'a>(&mut self, fields: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(low) = self.resized.take() {
            if low < self.table.max {
                put_int(&mut out, 0x20, 5, low);
            }
            put_int(&mut out, 0x20, 5, self.table.max);
        }
        for (name, value) in fields {
            let (n, v) = (name.as_bytes(), value.as_bytes());
            let found = self.table.find(n, v);
            if let Some((i, true)) = found {
                put_int(&mut out, 0x80, 7, i);
                continue;
            }
            let (flags, bits) = match name {
                // Hasła nie wolno zapamiętać żadnemu pośrednikowi po drodze.
                "authorization" => (0x10, 4),
                // Wartości jednorazowe tylko wypychałyby z tablicy te, które się powtarzają.
                ":path" | "content-length" | "if-none-match" | "if-modified-since" => (0, 4),
                _ if weight(n, v) > self.table.max => (0, 4),
                _ => (0x40, 6),
            };
            put_int(&mut out, flags, bits, found.map_or(0, |f| f.0));
            if found.is_none() {
                put_text(&mut out, n);
            }
            put_text(&mut out, v);
            if flags == 0x40 {
                self.table.add(n.to_vec(), v.to_vec());
            }
        }
        out
    }
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }

    /// Dokańcza liczbę, której pierwszy bajt już odczytano.
    fn int(&mut self, first: u8, bits: u32) -> Option<usize> {
        let max = (1usize << bits) - 1;
        let mut n = first as usize & max;
        if n < max {
            return Some(n);
        }
        // Cztery bajty dają ponad 268 milionów, dużo więcej niż wynoszą nasze limity.
        for shift in [0, 7, 14, 21] {
            let b = self.byte()?;
            n += (b as usize & 127) << shift;
            if b < 128 {
                return Some(n);
            }
        }
        None
    }

    fn text(&mut self) -> Option<Vec<u8>> {
        let first = self.byte()?;
        let n = self.int(first, 7)?;
        let (s, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        if first & 0x80 != 0 { huffman_decode(s) } else { Some(s.to_vec()) }
    }
}

#[derive(Default)]
pub struct Decoder(Table);

impl Decoder {
    /// Rozkodowuje cały blok. `limit` dotyczy rozmiaru po rozkodowaniu, bo jeden bajt może wskazywać wpis
    /// długi na 4 KB. Po błędzie tablica nie zgadza się już z serwerem i połączenie trzeba zamknąć.
    pub fn decode(&mut self, block: &[u8], limit: usize) -> Option<Vec<(String, String)>> {
        let (mut input, mut out, mut size) = (Input(block), Vec::new(), 0);
        while let Some(b) = input.byte() {
            let field = if b & 0x80 != 0 {
                let (n, v) = self.0.get(input.int(b, 7)?)?;
                (n.to_vec(), v.to_vec())
            } else if b & 0xE0 == 0x20 {
                let max = input.int(b, 5)?;
                if max > TABLE || !out.is_empty() {
                    return None;
                }
                self.0.resize(max);
                continue;
            } else {
                let store = b & 0x40 != 0;
                let name = match input.int(b, if store { 6 } else { 4 })? {
                    0 => input.text()?,
                    i => self.0.get(i)?.0.to_vec(),
                };
                let field = (name, input.text()?);
                if store {
                    self.0.add(field.0.clone(), field.1.clone());
                }
                field
            };
            size += weight(&field.0, &field.1);
            if size > limit {
                return None;
            }
            let text = |b: Vec<u8>| String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            out.push((text(field.0), text(field.1)));
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    fn fields(text: &str) -> Vec<(String, String)> {
        text.split('|').map(|l| l.rsplit_once(": ").filter(|p| !p.0.contains(' ')).or_else(|| l.split_once(": ")).unwrap()).map(|(a, b)| (a.to_owned(), b.to_owned())).collect()
    }

    /// Dodatek C w RFC 7541: po trzy bloki na jednym połączeniu, z rozmiarem tablicy po każdym.
    #[test]
    fn przyklady_z_rfc() {
        let get = ":method: GET|:scheme: http|:path: /|:authority: www.example.com";
        let requests = [get.to_owned(), format!("{get}|cache-control: no-cache"), ":method: GET|:scheme: https|:path: /index.html|:authority: www.example.com|custom-key: custom-value".into()];
        let tail = "cache-control: private|date: Mon, 21 Oct 2013 20:13:21 GMT|location: https://www.example.com";
        let responses = [
            format!(":status: 302|{tail}"),
            format!(":status: 307|{tail}"),
            format!(":status: 200|{}|content-encoding: gzip|set-cookie: foo=ASDJKHQKBZXOQWEOPIUAXQWEOIU; max-age=3600; version=1", tail.replace(":21 G", ":22 G")),
        ];
        // Rozmiar tablicy, wzorce i trzy bloki szesnastkowo.
        let cases = [
            (4096, &requests, [57, 110, 164], [
                "828684410f7777772e6578616d706c652e636f6d",
                "828684be58086e6f2d6361636865",
                "828785bf400a637573746f6d2d6b65790c637573746f6d2d76616c7565",
            ]),
            (4096, &requests, [57, 110, 164], [
                "828684418cf1e3c2e5f23a6ba0ab90f4ff",
                "828684be5886a8eb10649cbf",
                "828785bf408825a849e95ba97d7f8925a849e95bb8e8b4bf",
            ]),
            (256, &responses, [222, 222, 215], [
                "4803333032580770726976617465611d4d6f6e2c203231204f637420323031332032303a31333a323120474d546e1768747470733a2f2f7777772e6578616d706c652e636f6d",
                "4803333037c1c0bf",
                "88c1611d4d6f6e2c203231204f637420323031332032303a31333a323220474d54c05a04677a69707738666f6f3d4153444a4b48514b425a584f5157454f50495541585157454f49553b206d61782d6167653d333630303b2076657273696f6e3d31",
            ]),
            (256, &responses, [222, 222, 215], [
                "488264025885aec3771a4b6196d07abe941054d444a8200595040b8166e082a62d1bff6e919d29ad171863c78f0b97c8e9ae82ae43d3",
                "4883640effc1c0bf",
                "88c16196d07abe941054d444a8200595040b8166e084a62d1bffc05a839bd9ab77ad94e7821dd7f2e6c7b335dfdfcd5b3960d5af27087f3672c1ab270fb5291f9587316065c003ed4ee5b1063d5007",
            ]),
        ];
        for (max, texts, sizes, blocks) in cases {
            let mut d = Decoder::default();
            d.0.resize(max);
            for ((text, size), hex) in texts.iter().zip(sizes).zip(blocks) {
                assert_eq!(d.decode(&bytes(hex), 1 << 16).unwrap(), fields(text), "{hex}");
                assert_eq!(d.0.size, size);
            }
        }
        // Pojedyncze wpisy z C.2.
        for (hex, text, size) in [
            ("400a637573746f6d2d6b65790d637573746f6d2d686561646572", "custom-key: custom-header", 55),
            ("040c2f73616d706c652f70617468", ":path: /sample/path", 0),
            ("100870617373776f726406736563726574", "password: secret", 0),
            ("82", ":method: GET", 0),
        ] {
            let mut d = Decoder::default();
            assert_eq!((d.decode(&bytes(hex), 1 << 16).unwrap(), d.0.size), (fields(text), size));
        }
        // Liczby z C.1.
        for (n, bits, hex) in [(10, 5, "0a"), (1337, 5, "1f9a0a"), (42, 8, "2a")] {
            let mut out = Vec::new();
            put_int(&mut out, 0, bits, n);
            assert_eq!(out, bytes(hex));
            assert_eq!(Input(&out[1..]).int(out[0], bits), Some(n));
        }
    }

    #[test]
    fn kodowanie_tam_i_z_powrotem() {
        let (mut e, mut d) = (Encoder::default(), Decoder::default());
        // Koder daje dokładnie to, co przykład C.4 z RFC, poza ścieżką, której nie zapamiętuje.
        assert_eq!(e.encode([(":method", "GET"), (":scheme", "http"), (":path", "/"), (":authority", "www.example.com")]), bytes("828684418cf1e3c2e5f23a6ba0ab90f4ff"));
        d.decode(&bytes("828684418cf1e3c2e5f23a6ba0ab90f4ff"), 9999).unwrap();
        let all: String = (0..=255u8).map(char::from).collect();
        let long = "x".repeat(5000);
        let list = [(":path", "/a?b"), ("cookie", "a=1; b=2"), ("authorization", "Basic abc"), ("x-all", &*all), ("x-long", &*long), ("cookie", "a=1; b=2")];
        let mut sizes = Vec::new();
        for max in [4096, 4096, 100, 0, 9000, 4096] {
            e.limit(max);
            let block = e.encode(list);
            let got = d.decode(&block, 1 << 16).unwrap();
            assert!(got.iter().map(|(a, b)| (&**a, &**b)).eq(list), "{max}");
            assert_eq!(e.table.size, d.0.size);
            assert!(!e.table.list.iter().any(|f| f.0 == b"authorization"));
            sizes.push(block.len());
        }
        assert!(sizes[1] + 300 < sizes[0], "powtórzone nagłówki mają być krótkie: {sizes:?}");
        // Zmniejszenie i powiększenie między blokami: serwer musi poznać też to mniejsze.
        (e.limit(0), e.limit(4096));
        assert_eq!(&e.encode([(":method", "GET")])[..], bytes("203fe11f82"));
    }

    #[test]
    fn uszkodzone_bloki() {
        for hex in [
            "80", "be", "ff", "ffffffffffff7f", // zły numer wpisu
            "40", "400a", "0084ffffffff", // ucięty tekst i sam znak końca
            "008118", "0082ffff", // złe dopełnienie Huffmana
            "3fe21f", "8220", // za duża tablica i zmiana rozmiaru w środku bloku
        ] {
            assert_eq!(Decoder::default().decode(&bytes(hex), 1 << 16), None, "{hex}");
        }
        // Bomba: wpis na 4 KB wskazany tysiąc razy.
        let mut bomb = Encoder::default().encode([("a", &*"~".repeat(4000))]);
        bomb.extend([0xBE; 1000]);
        assert_eq!(Decoder::default().decode(&bomb, 1 << 18), None);
        // Losowe bajty nie mogą wywołać paniki ani przekroczyć limitu tablicy.
        let mut seed = 1u64;
        let mut d = Decoder::default();
        for _ in 0..20_000 {
            let block: Vec<u8> = (0..40).map(|_| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed as u8 }).collect();
            d.decode(&block, 1 << 12);
            assert!(d.0.size <= TABLE && d.0.size == d.0.list.iter().map(|f| weight(&f.0, &f.1)).sum::<usize>());
        }
    }
}
