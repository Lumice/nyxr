//! The ciphers a call needs. str0m asks for them through a provider, and its own
//! ones bring a second crypto library along, so this one uses ring, which is here
//! for TLS already, and small crates for the two things ring doesn't have.
//! At the bottom is the encryption between the people in a call.

use super::video::Codec;
use aes::cipher::{BlockCipherEncrypt, KeyInit, KeyIvInit, StreamCipher};
use ring::{aead, digest, hmac, pbkdf2, rand, rand::SecureRandom, signature, signature::KeyPair};
use std::sync::Arc;
use std::time::Instant;
use str0m::crypto::dtls::{
    DtlsCert, DtlsImplError, DtlsInstance, DtlsOutput, DtlsProvider, DtlsVersion, ProtocolVersion,
};
use str0m::crypto::{
    AeadAes128GcmCipher, AeadAes256GcmCipher, Aes128CmSha1_80Cipher, CryptoError, CryptoProvider, Sha1HmacProvider,
    Sha1Provider, Sha256Provider, SrtpProvider, SupportedAeadAes128Gcm, SupportedAeadAes256Gcm,
    SupportedAes128CmSha1_80,
};

type Res<T> = Result<T, CryptoError>;

fn bad(what: &str) -> CryptoError {
    CryptoError::Other(what.into())
}

pub fn provider() -> CryptoProvider {
    CryptoProvider {
        srtp_provider: &Own,
        sha1_hmac_provider: &Own,
        sha1_provider: &Own,
        sha256_provider: &Own,
        dtls_provider: &Own,
    }
}

#[derive(Debug)]
struct Own;

impl Sha1Provider for Own {
    fn sha1(&self, data: &[u8]) -> [u8; 20] {
        digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, data).as_ref().try_into().unwrap_or_default()
    }
}

impl Sha256Provider for Own {
    fn sha256(&self, data: &[u8]) -> [u8; 32] {
        digest::digest(&digest::SHA256, data).as_ref().try_into().unwrap_or_default()
    }
}

impl Sha1HmacProvider for Own {
    fn sha1_hmac(&self, key: &[u8], parts: &[&[u8]]) -> [u8; 20] {
        let mut h = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key));
        for p in parts {
            h.update(p);
        }
        h.sign().as_ref().try_into().unwrap_or_default()
    }
}

// ---- sound packets on the wire ----

impl SrtpProvider for Own {
    fn aes_128_cm_sha1_80(&self) -> &'static dyn SupportedAes128CmSha1_80 {
        &Own
    }
    fn aead_aes_128_gcm(&self) -> &'static dyn SupportedAeadAes128Gcm {
        &Own
    }
    fn aead_aes_256_gcm(&self) -> &'static dyn SupportedAeadAes256Gcm {
        &Own
    }
    fn srtp_aes_128_ecb_round(&self, key: &[u8], input: &[u8], output: &mut [u8]) {
        round(&aes::Aes128::new_from_slice(key).expect("a 16-byte key"), input, output);
    }
    fn srtp_aes_256_ecb_round(&self, key: &[u8], input: &[u8], output: &mut [u8]) {
        round(&aes::Aes256::new_from_slice(key).expect("a 32-byte key"), input, output);
    }
}

/// One block, and the block of padding that str0m expects behind it.
fn round(c: &impl BlockCipherEncrypt, input: &[u8], output: &mut [u8]) {
    for (from, to) in [input, &[16; 16]].into_iter().zip(output.as_chunks_mut::<16>().0) {
        to.copy_from_slice(from);
        c.encrypt_block(to.as_mut_slice().try_into().expect("16 bytes"));
    }
}

impl SupportedAes128CmSha1_80 for Own {
    fn create_cipher(&self, key: [u8; 16], _: bool) -> Box<dyn Aes128CmSha1_80Cipher> {
        Box::new(Counter(key))
    }
}
impl SupportedAeadAes128Gcm for Own {
    fn create_cipher(&self, key: [u8; 16], _: bool) -> Box<dyn AeadAes128GcmCipher> {
        Box::new(Gcm::new(&aead::AES_128_GCM, &key))
    }
}
impl SupportedAeadAes256Gcm for Own {
    fn create_cipher(&self, key: [u8; 32], _: bool) -> Box<dyn AeadAes256GcmCipher> {
        Box::new(Gcm::new(&aead::AES_256_GCM, &key))
    }
}

struct Counter([u8; 16]);

impl std::fmt::Debug for Counter {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Counter")
    }
}

impl Aes128CmSha1_80Cipher for Counter {
    fn encrypt(&mut self, iv: &[u8; 16], input: &[u8], output: &mut [u8]) -> Res<()> {
        let out = output.get_mut(..input.len()).ok_or_else(|| bad("no room"))?;
        out.copy_from_slice(input);
        ctr::Ctr128BE::<aes::Aes128>::new(&self.0.into(), iv.into()).apply_keystream(out);
        Ok(())
    }
    fn decrypt(&mut self, iv: &[u8; 16], input: &[u8], output: &mut [u8]) -> Res<()> {
        self.encrypt(iv, input, output)
    }
}

#[derive(Debug)]
struct Gcm(aead::LessSafeKey);

impl Gcm {
    fn new(kind: &'static aead::Algorithm, key: &[u8]) -> Gcm {
        Gcm(aead::LessSafeKey::new(aead::UnboundKey::new(kind, key).expect("a key of the right size")))
    }
    fn seal(&self, iv: &[u8; 12], aad: &[u8], input: &[u8], output: &mut [u8]) -> Res<()> {
        let n = input.len();
        if output.len() < n + 16 {
            return Err(bad("no room"));
        }
        output[..n].copy_from_slice(input);
        let nonce = aead::Nonce::assume_unique_for_key(*iv);
        let tag = self
            .0
            .seal_in_place_separate_tag(nonce, aead::Aad::from(aad), &mut output[..n])
            .map_err(|_| bad("could not encrypt"))?;
        output[n..n + 16].copy_from_slice(tag.as_ref());
        Ok(())
    }
    fn open(&self, iv: &[u8; 12], aads: &[&[u8]], input: &[u8], output: &mut [u8]) -> Res<usize> {
        let mut buf = input.to_vec();
        let nonce = aead::Nonce::assume_unique_for_key(*iv);
        let plain = self
            .0
            .open_in_place(nonce, aead::Aad::from(aads.concat()), &mut buf)
            .map_err(|_| bad("could not decrypt"))?;
        output.get_mut(..plain.len()).ok_or_else(|| bad("no room"))?.copy_from_slice(plain);
        Ok(plain.len())
    }
}

impl AeadAes128GcmCipher for Gcm {
    fn encrypt(&mut self, iv: &[u8; 12], aad: &[u8], input: &[u8], output: &mut [u8]) -> Res<()> {
        self.seal(iv, aad, input, output)
    }
    fn decrypt(&mut self, iv: &[u8; 12], aads: &[&[u8]], input: &[u8], output: &mut [u8]) -> Res<usize> {
        self.open(iv, aads, input, output)
    }
}
impl AeadAes256GcmCipher for Gcm {
    fn encrypt(&mut self, iv: &[u8; 12], aad: &[u8], input: &[u8], output: &mut [u8]) -> Res<()> {
        self.seal(iv, aad, input, output)
    }
    fn decrypt(&mut self, iv: &[u8; 12], aads: &[&[u8]], input: &[u8], output: &mut [u8]) -> Res<usize> {
        self.open(iv, aads, input, output)
    }
}

// ---- the handshake ----

impl DtlsProvider for Own {
    fn generate_certificate(&self) -> Option<DtlsCert> {
        certificate()
    }
    fn new_dtls(
        &self,
        cert: &DtlsCert,
        now: Instant,
        version: DtlsVersion,
        mtu: Option<usize>,
    ) -> Res<Box<dyn DtlsInstance>> {
        // The other side has proven its address before this starts.
        let mut b = dimpl::Config::builder().use_server_cookie(false);
        if let Some(m) = mtu {
            b = b.mtu(m);
        }
        let config = Arc::new(b.build().map_err(|e| bad(&e.to_string()))?);
        let cert = cert.clone();
        Ok(Box::new(Dtls(match version {
            DtlsVersion::Dtls12 => dimpl::Dtls::new_12(config, cert, now),
            DtlsVersion::Dtls13 => dimpl::Dtls::new_13(config, cert, now),
            _ => dimpl::Dtls::new_auto(config, cert, now),
        })))
    }
}

struct Dtls(dimpl::Dtls);

impl std::fmt::Debug for Dtls {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Dtls")
    }
}

impl DtlsInstance for Dtls {
    fn set_active(&mut self, active: bool) {
        self.0.set_active(active);
    }
    fn handle_packet(&mut self, packet: &[u8]) -> Result<(), DtlsImplError> {
        self.0.handle_packet(packet)
    }
    fn poll_output<'a>(&mut self, buf: &'a mut [u8]) -> DtlsOutput<'a> {
        self.0.poll_output(buf)
    }
    fn handle_timeout(&mut self, now: Instant) -> Result<(), DtlsImplError> {
        self.0.handle_timeout(now)
    }
    fn send_application_data(&mut self, data: &[u8]) -> Result<usize, DtlsImplError> {
        self.0.send_application_data(data)
    }
    fn is_active(&self) -> bool {
        self.0.is_active()
    }
    fn protocol_version(&self) -> Option<ProtocolVersion> {
        self.0.protocol_version()
    }
    fn is_closing(&self) -> bool {
        self.0.is_closing()
    }
    fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
    fn close(&mut self) -> Result<(), DtlsImplError> {
        self.0.close()
    }
}

/// One DER value: what it is, how long it is, and what is in it.
fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let mut v = vec![tag];
    match body.len() {
        n @ 0..=127 => v.push(n as u8),
        n @ 128..=255 => v.extend([0x81, n as u8]),
        n => v.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    v.extend(body);
    v
}

/// A certificate for one call. Nobody checks what it says: the other side only
/// compares its fingerprint with the one that came over the secure connection.
fn certificate() -> Option<DtlsCert> {
    const SEQ: u8 = 0x30;
    const ECDSA_SHA256: &[u8] = &[0x06, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2];
    const EC_KEY: &[u8] = &[0x06, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1];
    const P256: &[u8] = &[0x06, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7];
    const COMMON_NAME: &[u8] = &[0x06, 3, 0x55, 4, 3];
    let rng = rand::SystemRandom::new();
    let kind = &signature::ECDSA_P256_SHA256_ASN1_SIGNING;
    let private = signature::EcdsaKeyPair::generate_pkcs8(kind, &rng).ok()?;
    let pair = signature::EcdsaKeyPair::from_pkcs8(kind, private.as_ref(), &rng).ok()?;
    let mut serial = [0; 16];
    rng.fill(&mut serial).ok()?;
    // Positive, and without a leading zero.
    serial[0] = serial[0] & 0x7f | 0x40;
    let alg = der(SEQ, &[ECDSA_SHA256]);
    let name = der(SEQ, &[&der(0x31, &[&der(SEQ, &[COMMON_NAME, &der(0x0c, &[b"WebRTC"])])])]);
    let body = der(
        SEQ,
        &[
            &der(0xa0, &[&der(2, &[&[2]])]),
            &der(2, &[&serial]),
            &alg,
            &name,
            &der(SEQ, &[&der(0x17, &[b"200101000000Z"]), &der(0x17, &[b"491231235959Z"])]),
            &name,
            &der(SEQ, &[&der(SEQ, &[EC_KEY, P256]), &der(3, &[&[0], pair.public_key().as_ref()])]),
        ],
    );
    let sig = pair.sign(&rng, &body).ok()?;
    Some(DtlsCert {
        certificate: der(SEQ, &[&body, &alg, &der(3, &[&[0], sig.as_ref()])]),
        private_key: private.as_ref().to_vec(),
    })
}

// ---- between the people in the call ----

/// Encrypts sound so that the voice server can pass it on but not listen. Fluxer
/// itself hands out the key, so this is no secret from Fluxer. This is LiveKit's
/// format: the first byte stays readable, then the encrypted rest, the
/// nonce, its length and the number of the key.
pub struct Secret {
    gcm: Gcm,
    rng: rand::SystemRandom,
}

const TAIL: usize = 12 + 2;

impl Secret {
    pub fn new(key: &str) -> Secret {
        let mut k = [0; 16];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            std::num::NonZeroU32::new(100_000).expect("not zero"),
            b"LKFrameEncryptionKey",
            key.as_bytes(),
            &mut k,
        );
        Secret { gcm: Gcm::new(&aead::AES_128_GCM, &k), rng: rand::SystemRandom::new() }
    }

    pub fn seal(&self, frame: &[u8]) -> Option<Vec<u8>> {
        self.seal_after(frame, 1)
    }

    pub fn seal_vp8(&self, frame: &[u8]) -> Option<Vec<u8>> {
        self.seal_after(frame, if frame.first()? & 1 == 0 { 10 } else { 3 })
    }

    fn seal_after(&self, frame: &[u8], clear: usize) -> Option<Vec<u8>> {
        let (head, rest) = frame.split_at_checked(clear)?;
        let mut iv = [0; 12];
        self.rng.fill(&mut iv).ok()?;
        let mut out = Vec::with_capacity(frame.len() + 16 + 12 + 2);
        out.resize(frame.len() + 16, 0);
        out[..clear].copy_from_slice(head);
        self.gcm.seal(&iv, head, rest, &mut out[clear..]).ok()?;
        out.extend(iv);
        out.extend([12, 0]);
        Some(out)
    }

    pub fn open(&self, frame: &[u8]) -> Option<Vec<u8>> {
        self.open_after(frame, 1)
    }

    /// The same for a picture, of which more stays readable: what the server needs to
    /// tell pictures apart.
    pub fn open_picture(&self, codec: Codec, frame: &[u8]) -> Option<Vec<u8>> {
        match codec {
            Codec::Vp8 => {
                let whole = frame.first()? & 1 == 0;
                self.open_after(frame, if whole { 10 } else { 3 })
            }
            Codec::H264 => {
                let head = slice_at(frame)? + 2;
                let (head, rest) = frame.split_at_checked(head)?;
                self.open_after(&[head, &unescape(rest)].concat(), head.len())
            }
        }
    }

    fn open_after(&self, frame: &[u8], head: usize) -> Option<Vec<u8>> {
        let (rest, tail) = frame.split_at_checked(frame.len().checked_sub(TAIL)?)?;
        let (head, rest) = rest.split_at_checked(head)?;
        if tail[12] != 12 || rest.len() < 16 {
            return None;
        }
        let mut out = head.to_vec();
        out.resize(head.len() + rest.len() - 16, 0);
        self.gcm.open(tail[..12].try_into().ok()?, &[head], rest, &mut out[head.len()..]).ok()?;
        Some(out)
    }
}

/// Where the first part of an H.264 frame begins that holds a bit of the picture.
fn slice_at(frame: &[u8]) -> Option<usize> {
    let mut at = frame.windows(4).enumerate().filter(|(_, w)| w[..3] == [0, 0, 1]);
    at.find(|(_, w)| matches!(w[3] & 31, 1 | 5)).map(|(i, _)| i + 3)
}

/// Takes out the bytes that keep encrypted data from looking like a start of a part.
fn unescape(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut zeros = 0;
    for &b in b {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Pictures as they were packed, and as LiveKit's JavaScript sealed them.
    pub fn frames() -> Vec<(Codec, bool, Vec<u8>, Vec<u8>)> {
        let lines = include_str!("../../tests/frames.txt").lines().filter(|l| !l.starts_with('#'));
        let bytes = |s: &str| crate::prefs::unbase64(s).unwrap();
        lines
            .map(|l| {
                let v: Vec<&str> = l.split(' ').collect();
                let codec = Codec::ALL.into_iter().find(|c| c.name() == v[0]).unwrap();
                (codec, v[1] == "key", bytes(v[2]), bytes(v[3]))
            })
            .collect()
    }

    /// The same nonsense each time, with many zeros, ones and threes in it.
    pub fn noise(seed: u32, len: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2654435761) | 1;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        (0..len).map(|_| if next() % 3 == 0 { next() as u8 } else { [0, 0, 1, 3, 0x65][next() as usize % 5] }).collect()
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn ciphers_match_the_published_examples() {
        // FIPS 197, C.1, and what follows it in str0m's key derivation.
        let mut out = [0; 32];
        let key = hex("000102030405060708090a0b0c0d0e0f");
        Own.srtp_aes_128_ecb_round(&key, &hex("00112233445566778899aabbccddeeff"), &mut out);
        assert_eq!(out[..16], hex("69c4e0d86a7b0430d8cdb78070b4c55a"));
        // SP 800-38A, F.5.1.
        let mut c = Counter(hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap());
        let iv = hex("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff").try_into().unwrap();
        let mut out = [0; 16];
        c.encrypt(&iv, &hex("6bc1bee22e409f96e93d7e117393172a"), &mut out).unwrap();
        assert_eq!(out[..], hex("874d6191b620e3261bef6864990db6ce"));
        // RFC 2202, case 2.
        let mac = Own.sha1_hmac(b"Jefe", &[b"what do ya want ", b"for nothing?"]);
        assert_eq!(mac[..], hex("effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"));
    }

    #[test]
    fn a_frame_opens_only_with_its_key() {
        let (a, b) = (Secret::new("one"), Secret::new("two"));
        let frame = a.seal(b"\x78some sound").unwrap();
        assert_eq!(frame.len(), 11 + 16 + TAIL);
        assert_eq!(a.open(&frame).unwrap(), b"\x78some sound");
        assert!(b.open(&frame).is_none());
        for cut in 0..frame.len() {
            assert!(a.open(&frame[..cut]).is_none());
        }
        let mut other = frame.clone();
        other[0] ^= 1;
        assert!(a.open(&other).is_none(), "the readable byte is protected too");
    }

    #[test]
    fn pictures_open_as_livekit_seals_them() {
        let (ours, other) = (Secret::new("the key"), Secret::new("another"));
        for (codec, _, plain, sealed) in frames() {
            assert_eq!(ours.open_picture(codec, &sealed).as_ref(), Some(&plain), "{codec:?}");
            assert!(other.open_picture(codec, &sealed).is_none());
            for cut in 0..sealed.len() {
                assert!(ours.open_picture(codec, &sealed[..cut]).is_none());
            }
            // All but the last byte, the number of the key: there is only one key.
            for i in 0..sealed.len() - 1 {
                let mut bad = sealed.clone();
                bad[i] ^= 1;
                assert!(ours.open_picture(codec, &bad).is_none(), "{codec:?} with byte {i} changed");
            }
        }
    }

    #[test]
    fn nonsense_is_no_picture() {
        let s = Secret::new("the key");
        for n in 0..3000 {
            let b = noise(n, n as usize % 200);
            Codec::ALL.iter().for_each(|c| assert!(s.open_picture(*c, &b).is_none()));
            assert!(unescape(&b).len() <= b.len());
            if let Some(at) = slice_at(&b) {
                assert!(at >= 3 && at < b.len() && b[at - 3..at] == [0, 0, 1] && matches!(b[at] & 31, 1 | 5));
            }
        }
    }

    #[test]
    fn what_was_escaped_comes_back() {
        // As LiveKit does it.
        let escape = |b: &[u8]| {
            let (mut out, mut zeros) = (vec![], 0);
            for &b in b {
                if b <= 3 && zeros >= 2 {
                    out.push(3);
                    zeros = 0;
                }
                out.push(b);
                zeros = if b == 0 { zeros + 1 } else { 0 };
            }
            out
        };
        for n in 0..3000 {
            let b = noise(n, n as usize % 200);
            let e = escape(&b);
            assert!(!e.windows(3).any(|w| matches!(w, [0, 0, 0..=2])), "a start code is left");
            assert_eq!(unescape(&e), b);
        }
        assert_eq!(slice_at(&[0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x65]), Some(9));
        assert_eq!(slice_at(&[0, 0, 0, 1, 0x67, 9, 0, 0, 1]), None);
    }
}
