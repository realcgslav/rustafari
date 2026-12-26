//! Sieć: adresy URL i klient HTTP/1.1 i HTTP/2 z TLS, ciasteczkami i pamięcią podręczną.

mod alive;
mod body;
mod budget;
mod cache;
mod cancel;
mod cookies;
mod cors;
pub mod date;
mod h2;
mod host;
mod hpack;
mod http;
mod login;
mod metadata;
pub mod record;
mod site;
mod trace;
pub mod crypto;
mod url;
mod ws;

pub use body::{Body, Part};
pub use cancel::{Cancel, Watch};
pub use cookies::Changes;
pub use cors::{Credentials, REFUSED, Redirects, is_simple, listed};
pub use http::{Client, Mark, Rank, Request, Response, Sink, agent, encode64, percent_decode};
pub use host::{NOT_IN_HOSTS, host, ipv6};
pub use metadata::Refer;
pub use site::{same_site, site};
pub use trace::trace;
pub use url::Url;
pub use ws::{News, Outbox};

/// Losowe bajty z systemu, dobre do kluczy.
pub fn random(out: &mut [u8]) {
    rustls::crypto::ring::default_provider().secure_random.fill(out).expect("the system gives no random numbers");
}
