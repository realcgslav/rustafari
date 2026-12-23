//! Sieć: adresy URL i klient HTTP/1.1 z TLS.

mod http;
mod url;

pub use http::{Client, Response};
pub use url::Url;
