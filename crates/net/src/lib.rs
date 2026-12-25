//! Sieć: adresy URL i klient HTTP/1.1 i HTTP/2 z TLS, ciasteczkami i pamięcią podręczną.

mod body;
mod budget;
mod cache;
mod cancel;
mod cookies;
pub mod date;
mod h2;
mod hpack;
mod http;
pub mod record;
mod site;
mod socket;
mod trace;
pub mod crypto;
mod url;

pub use body::{Body, Part};
pub use cancel::Cancel;
pub use cookies::Changes;
pub use http::{Client, Rank, Request, Response, Sink, agent, encode64, percent_decode};
pub use site::site;
pub use socket::{Heard, Line, Socket};
pub use trace::trace;
pub use url::Url;

/// Losowe bajty z systemu, dobre do kluczy.
pub fn random(out: &mut [u8]) {
    rustls::crypto::ring::default_provider().secure_random.fill(out).expect("the system gives no random numbers");
}
