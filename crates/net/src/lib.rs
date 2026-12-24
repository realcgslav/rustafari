//! Sieć: adresy URL i klient HTTP/1.1 i HTTP/2 z TLS, ciasteczkami i pamięcią podręczną.

mod budget;
mod cache;
mod cancel;
mod cookies;
mod date;
mod h2;
mod hpack;
mod http;
mod site;
mod url;

pub use cancel::Cancel;
pub use http::{Client, Request, Response, agent, percent_decode};
pub use site::site;
pub use url::Url;

/// Losowe bajty z systemu, dobre do kluczy.
pub fn random(out: &mut [u8]) {
    rustls::crypto::ring::default_provider().secure_random.fill(out).expect("system nie daje losowych liczb");
}
