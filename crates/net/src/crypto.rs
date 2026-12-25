//! Cryptography for `crypto.subtle`, done by the library that already serves TLS.

use ring::{aead, digest, hkdf, hmac, pbkdf2, rand::SystemRandom, signature as sig};

/// Everything one hash is known by in the library.
struct Hash {
    digest: &'static digest::Algorithm,
    hmac: hmac::Algorithm,
    hkdf: hkdf::Algorithm,
    pbkdf2: pbkdf2::Algorithm,
}

fn hash(name: &str) -> Option<Hash> {
    let h = |digest, hmac, hkdf, pbkdf2| Some(Hash { digest, hmac, hkdf, pbkdf2 });
    match name {
        "SHA-1" => h(&digest::SHA1_FOR_LEGACY_USE_ONLY, hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, hkdf::HKDF_SHA1_FOR_LEGACY_USE_ONLY, pbkdf2::PBKDF2_HMAC_SHA1),
        "SHA-256" => h(&digest::SHA256, hmac::HMAC_SHA256, hkdf::HKDF_SHA256, pbkdf2::PBKDF2_HMAC_SHA256),
        "SHA-384" => h(&digest::SHA384, hmac::HMAC_SHA384, hkdf::HKDF_SHA384, pbkdf2::PBKDF2_HMAC_SHA384),
        "SHA-512" => h(&digest::SHA512, hmac::HMAC_SHA512, hkdf::HKDF_SHA512, pbkdf2::PBKDF2_HMAC_SHA512),
        _ => None,
    }
}

pub fn sha(name: &str, data: &[u8]) -> Option<Vec<u8>> {
    Some(digest::digest(hash(name)?.digest, data).as_ref().to_vec())
}

pub fn hmac(name: &str, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    Some(hmac::sign(&hmac::Key::new(hash(name)?.hmac, key), data).as_ref().to_vec())
}

pub fn hmac_check(name: &str, key: &[u8], data: &[u8], tag: &[u8]) -> bool {
    hash(name).is_some_and(|h| hmac::verify(&hmac::Key::new(h.hmac, key), data, tag).is_ok())
}

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

pub fn hkdf(name: &str, secret: &[u8], salt: &[u8], info: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0; len];
    let key = hkdf::Salt::new(hash(name)?.hkdf, salt).extract(secret);
    key.expand(&[info], Len(len)).ok()?.fill(&mut out).ok()?;
    Some(out)
}

pub fn pbkdf2(name: &str, secret: &[u8], salt: &[u8], rounds: u32, len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0; len];
    pbkdf2::derive(hash(name)?.pbkdf2, rounds.try_into().ok()?, salt, secret, &mut out);
    Some(out)
}

fn gcm(key: &[u8], iv: &[u8]) -> Option<(aead::LessSafeKey, aead::Nonce)> {
    let kind = if key.len() == 16 { &aead::AES_128_GCM } else { &aead::AES_256_GCM };
    Some((aead::LessSafeKey::new(aead::UnboundKey::new(kind, key).ok()?), aead::Nonce::try_assume_unique_for_key(iv).ok()?))
}

/// AES-GCM. The tag stands at the end of the ciphertext.
pub fn seal(key: &[u8], iv: &[u8], extra: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let (key, iv) = gcm(key, iv)?;
    let mut out = data.to_vec();
    key.seal_in_place_append_tag(iv, aead::Aad::from(extra), &mut out).ok()?;
    Some(out)
}

pub fn unseal(key: &[u8], iv: &[u8], extra: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let (key, iv) = gcm(key, iv)?;
    let mut out = data.to_vec();
    let n = key.open_in_place(iv, aead::Aad::from(extra), &mut out).ok()?.len();
    out.truncate(n);
    Some(out)
}

fn curve(name: &str) -> Option<(&'static sig::EcdsaSigningAlgorithm, &'static sig::EcdsaVerificationAlgorithm)> {
    match name {
        "P-256" => Some((&sig::ECDSA_P256_SHA256_FIXED_SIGNING, &sig::ECDSA_P256_SHA256_FIXED)),
        "P-384" => Some((&sig::ECDSA_P384_SHA384_FIXED_SIGNING, &sig::ECDSA_P384_SHA384_FIXED)),
        _ => None,
    }
}

/// A new private key in PKCS #8, with the public one inside.
pub fn ec_new(name: &str) -> Option<Vec<u8>> {
    Some(sig::EcdsaKeyPair::generate_pkcs8(curve(name)?.0, &SystemRandom::new()).ok()?.as_ref().to_vec())
}

/// The curve decides about the hash: P-256 goes with SHA-256, P-384 with SHA-384.
pub fn ec_sign(name: &str, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let rng = SystemRandom::new();
    let key = sig::EcdsaKeyPair::from_pkcs8(curve(name)?.0, key, &rng).ok()?;
    Some(key.sign(&rng, data).ok()?.as_ref().to_vec())
}

pub fn ec_check(name: &str, key: &[u8], data: &[u8], sign: &[u8]) -> bool {
    curve(name).is_some_and(|c| sig::UnparsedPublicKey::new(c.1, key).verify(data, sign).is_ok())
}

/// `name` is the padding and the hash, as in `PKCS1 SHA-256`.
pub fn rsa_sign(name: &str, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let pad: &dyn sig::RsaEncoding = match name {
        "PKCS1 SHA-256" => &sig::RSA_PKCS1_SHA256,
        "PKCS1 SHA-384" => &sig::RSA_PKCS1_SHA384,
        "PKCS1 SHA-512" => &sig::RSA_PKCS1_SHA512,
        "PSS SHA-256" => &sig::RSA_PSS_SHA256,
        "PSS SHA-384" => &sig::RSA_PSS_SHA384,
        "PSS SHA-512" => &sig::RSA_PSS_SHA512,
        _ => return None,
    };
    let key = sig::RsaKeyPair::from_pkcs8(key).ok()?;
    let mut out = vec![0; key.public().modulus_len()];
    key.sign(pad, &SystemRandom::new(), data, &mut out).ok()?;
    Some(out)
}

pub fn rsa_check(name: &str, n: &[u8], e: &[u8], data: &[u8], sign: &[u8]) -> bool {
    let kind = match name {
        "PKCS1 SHA-1" => &sig::RSA_PKCS1_2048_8192_SHA1_FOR_LEGACY_USE_ONLY,
        "PKCS1 SHA-256" => &sig::RSA_PKCS1_2048_8192_SHA256,
        "PKCS1 SHA-384" => &sig::RSA_PKCS1_2048_8192_SHA384,
        "PKCS1 SHA-512" => &sig::RSA_PKCS1_2048_8192_SHA512,
        "PSS SHA-256" => &sig::RSA_PSS_2048_8192_SHA256,
        "PSS SHA-384" => &sig::RSA_PSS_2048_8192_SHA384,
        "PSS SHA-512" => &sig::RSA_PSS_2048_8192_SHA512,
        _ => return false,
    };
    sig::RsaPublicKeyComponents { n, e }.verify(kind, data, sign).is_ok()
}
