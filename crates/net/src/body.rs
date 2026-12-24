//! Treść wysyłana na serwer. Pliki czyta się z dysku dopiero w trakcie wysyłania, więc nie zajmują pamięci.

use std::{
    fs::File,
    io::{self, Read},
    path::PathBuf,
    sync::Arc,
};

#[derive(Clone, PartialEq, Debug)]
pub enum Part {
    Bytes(Arc<[u8]>),
    /// Plik i jego rozmiar z chwili, gdy powstało żądanie.
    File(PathBuf, u64),
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Body(Vec<Part>);

impl From<Vec<u8>> for Body {
    fn from(b: Vec<u8>) -> Body {
        Body(if b.is_empty() { vec![] } else { vec![Part::Bytes(b.into())] })
    }
}

impl From<Vec<Part>> for Body {
    fn from(parts: Vec<Part>) -> Body {
        Body(parts)
    }
}

impl Body {
    pub fn len(&self) -> u64 {
        self.0.iter().map(|p| match p {
            Part::Bytes(b) => b.len() as u64,
            Part::File(_, size) => *size,
        }).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    /// Czyta treść od początku. Plik krótszy niż zapowiedziany to błąd, a z dłuższego idzie tylko zapowiedziana część.
    pub fn read(&self) -> Reader {
        Reader { parts: self.0.clone().into_iter(), now: None, left: 0 }
    }
}

pub struct Reader {
    parts: std::vec::IntoIter<Part>,
    now: Option<Box<dyn Read + Send>>,
    /// Ile brakuje do końca bieżącej części.
    left: u64,
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.left == 0 {
            let Some(p) = self.parts.next() else { return Ok(0) };
            let (r, size): (Box<dyn Read + Send>, u64) = match p {
                Part::Bytes(b) => (Box::new(io::Cursor::new(b.clone())), b.len() as u64),
                Part::File(path, size) => (Box::new(File::open(path)?), size),
            };
            (self.now, self.left) = (Some(r), size);
        }
        let most = (out.len() as u64).min(self.left) as usize;
        let n = self.now.as_mut().map_or(Ok(0), |r| r.read(&mut out[..most]))?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "wysyłany plik się skrócił"));
        }
        self.left -= n as u64;
        Ok(n)
    }
}
