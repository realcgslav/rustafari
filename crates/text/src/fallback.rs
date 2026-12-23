//! Kolejność krojów zapasowych. Na Linuksie ustala ją fontconfig, o to samo pyta go Chromium.
//!
//! Biblioteka ładuje się dopiero przy pierwszym znaku, którego nie ma w fontach strony. Większość stron nigdy
//! jej nie potrzebuje, a kosztuje ok. 14 ms i 2 MB.

use std::{collections::HashMap, path::PathBuf, rc::Rc};

/// Ile różnych języków obsłużymy osobno. Chroni przed stroną, która wymyśla je bez końca.
const MAX_LANGS: usize = 512;

#[derive(Default)]
pub(crate) struct Orders {
    langs: HashMap<Box<str>, usize>,
    /// Różne kolejności. Wiele języków ma tę samą.
    lists: Vec<Rc<[fontdb::ID]>>,
    /// Plik i numer kroju w pliku.
    files: HashMap<(PathBuf, u32), fontdb::ID>,
}

impl Orders {
    /// Kroje w kolejności, w której należy szukać w nich znaku, i numer tej kolejności.
    pub fn get(&mut self, lang: &str, db: &fontdb::Database) -> (usize, Rc<[fontdb::ID]>) {
        // Nazwa języka pochodzi ze strony.
        let known = lang.len() <= 35 && lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let lang = if known && (self.langs.len() < MAX_LANGS || self.langs.contains_key(lang)) { lang } else { "" };
        let i = self.langs.get(lang).copied().unwrap_or_else(|| {
            let list = self.build(lang, db);
            let i = self.lists.iter().position(|l| **l == *list).unwrap_or_else(|| {
                self.lists.push(list.into());
                self.lists.len() - 1
            });
            self.langs.insert(lang.into(), i);
            i
        });
        (i, self.lists[i].clone())
    }

    fn build(&mut self, lang: &str, db: &fontdb::Database) -> Vec<fontdb::ID> {
        if self.files.is_empty() {
            self.files = db
                .faces()
                .filter_map(|f| match &f.source {
                    fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) => Some(((p.clone(), f.index), f.id)),
                    fontdb::Source::Binary(_) => None,
                })
                .collect();
        }
        let mut list: Vec<fontdb::ID> = Vec::new();
        for id in os::sorted(lang).into_iter().filter_map(|key| self.files.get(&key).copied()) {
            if !list.contains(&id) {
                list.push(id);
            }
        }
        if list.is_empty() {
            list.extend(db.faces().filter(|f| f.weight.0 == 400 && f.style == fontdb::Style::Normal).map(|f| f.id));
        }
        list
    }
}

/// Bez systemowej podpowiedzi kolejność jest taka jak w bazie fontów. Na Windows zastąpi to DirectWrite.
#[cfg(not(target_os = "linux"))]
mod os {
    pub fn sorted(_: &str) -> Vec<(std::path::PathBuf, u32)> {
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::{
        ffi::{CStr, CString, OsStr, c_char, c_int, c_void},
        os::unix::ffi::OsStrExt,
        path::PathBuf,
        ptr::{null, null_mut},
        sync::OnceLock,
    };

    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const RTLD_NOW: c_int = 2;

    #[repr(C)]
    struct FontSet {
        count: c_int,
        room: c_int,
        fonts: *mut *mut Pattern,
    }
    enum Pattern {}

    /// Funkcje biblioteki pod ich własnymi nazwami.
    macro_rules! library {
        ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
            #[allow(non_snake_case)]
            struct Library { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }

            impl Library {
                fn open() -> Option<Library> {
                    // SAFETY: typy odpowiadają nagłówkowi fontconfig.h, a tego interfejsu biblioteka nie zmienia od lat.
                    // Biblioteki nigdy nie zamykamy, więc wskaźniki są ważne do końca programu.
                    unsafe {
                        let lib = dlopen(c"libfontconfig.so.1".as_ptr(), RTLD_NOW);
                        if lib.is_null() {
                            return None;
                        }
                        Some(Library { $($name: {
                            let f = dlsym(lib, concat!(stringify!($name), "\0").as_ptr().cast());
                            if f.is_null() {
                                return None;
                            }
                            std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(f)
                        },)* })
                    }
                }
            }
        };
    }

    library! {
        FcPatternCreate() -> *mut Pattern;
        FcPatternAddString(*mut Pattern, *const c_char, *const c_char) -> c_int;
        FcPatternAddBool(*mut Pattern, *const c_char, c_int) -> c_int;
        FcConfigSubstitute(*mut c_void, *mut Pattern, c_int) -> c_int;
        FcDefaultSubstitute(*mut Pattern);
        FcFontSort(*mut c_void, *mut Pattern, c_int, *mut *mut c_void, *mut c_int) -> *mut FontSet;
        FcPatternGetString(*mut Pattern, *const c_char, c_int, *mut *const c_char) -> c_int;
        FcPatternGetInteger(*mut Pattern, *const c_char, c_int, *mut c_int) -> c_int;
        FcPatternGetBool(*mut Pattern, *const c_char, c_int, *mut c_int) -> c_int;
        FcPatternDestroy(*mut Pattern);
        FcFontSetDestroy(*mut FontSet);
    }

    /// Skalowalne kroje od najlepszego dla języka. Pusty język oznacza język systemu.
    pub fn sorted(lang: &str) -> Vec<(PathBuf, u32)> {
        static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
        let (Some(fc), Ok(lang)) = (LIBRARY.get_or_init(Library::open), CString::new(lang)) else { return Vec::new() };
        let mut out = Vec::new();
        // SAFETY: wzorzec i zestaw żyją do zwolnienia na końcu, a napisy kopiujemy przed nim.
        // Zero w miejscu ustawień oznacza bieżące, które biblioteka wczytuje sama.
        unsafe {
            let want = (fc.FcPatternCreate)();
            if want.is_null() {
                return out;
            }
            if !lang.is_empty() {
                (fc.FcPatternAddString)(want, c"lang".as_ptr(), lang.as_ptr());
            }
            (fc.FcPatternAddBool)(want, c"scalable".as_ptr(), 1);
            (fc.FcConfigSubstitute)(null_mut(), want, 0);
            (fc.FcDefaultSubstitute)(want);
            let set = (fc.FcFontSort)(null_mut(), want, 0, null_mut(), &mut 0);
            (fc.FcPatternDestroy)(want);
            if set.is_null() {
                return out;
            }
            for i in 0..(*set).count as usize {
                let font = *(*set).fonts.add(i);
                let (mut file, mut index, mut scalable) = (null(), 0, 0);
                (fc.FcPatternGetBool)(font, c"scalable".as_ptr(), 0, &mut scalable);
                (fc.FcPatternGetInteger)(font, c"index".as_ptr(), 0, &mut index);
                if scalable != 0 && (fc.FcPatternGetString)(font, c"file".as_ptr(), 0, &mut file) == 0 {
                    let path = OsStr::from_bytes(CStr::from_ptr(file).to_bytes());
                    // Starsze bity to numer odmiany fontu zmiennego.
                    out.push((path.into(), index as u32 & 0xFFFF));
                }
            }
            (fc.FcFontSetDestroy)(set);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrogie_nazwy_jezykow() {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let mut o = Orders::default();
        let default = o.get("", &db);
        assert!(!default.1.is_empty());
        for bad in ["\"\0;", "ż", &"a".repeat(1000)] {
            assert_eq!(o.get(bad, &db).0, default.0);
        }
        assert_eq!(o.langs.len(), 1);
    }
}
