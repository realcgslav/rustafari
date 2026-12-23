//! Sieć: adresy URL i klient HTTP/1.1 i HTTP/2 z TLS, ciasteczkami i pamięcią podręczną.

mod cache;
mod cookies;
mod date;
mod h2;
mod hpack;
mod http;
mod site;
mod url;

pub use http::{Client, Request, Response};
pub use url::Url;
