//! Cudzysłowy dla `quotes: auto` według języka (dane z CLDR).

/// Język i jego znaki: otwierający i zamykający, a potem zagnieżdżony otwierający i zamykający.
const LANGUAGES: &[(&str, &str)] = &[
    ("am ast fa fr-ch", "«»‹›"),
    ("ar ur", "”“’‘"),
    ("be ru uk", "«»„“"),
    ("bg lt", "„“„“"),
    ("bs", "„”‘’"),
    ("ca el es it pt-pt sq", "«»“”"),
    ("cs de is sk sl", "„“‚‘"),
    ("cy nl", "‘’‘’"),
    ("et", "„“«»"),
    ("fi he sv", "””’’"),
    ("fr hy", "«»«»"),
    ("hr", "„”‚’"),
    ("hu", "„”»«"),
    ("ja zh-hant zh-tw zh-hk", "「」『』"),
    ("mk sr", "„“‘’"),
    ("nb nn no", "«»‘’"),
    ("pl ro", "„”«»"),
];

/// Znaki dla języka z atrybutu `lang`. Bez wpisu dla regionu decyduje sam język.
pub(crate) fn pairs(lang: &str) -> [char; 4] {
    let mut lang = lang.to_ascii_lowercase();
    let found = loop {
        if let Some(e) = LANGUAGES.iter().find(|e| e.0.split(' ').any(|l| l == lang)) {
            break e.1;
        }
        match lang.rfind('-') {
            Some(i) => lang.truncate(i),
            None => break "“”‘’",
        }
    };
    let mut c = found.chars();
    std::array::from_fn(|_| c.next().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wedlug_jezyka() {
        assert!(LANGUAGES.iter().all(|e| e.1.chars().count() == 4));
        assert_eq!((pairs("pl-PL")[0], pairs("fr-CH")[2], pairs("fr-FR")[2], pairs("zz")[0], pairs("")[3]), ('„', '‹', '«', '“', '’'));
    }
}
