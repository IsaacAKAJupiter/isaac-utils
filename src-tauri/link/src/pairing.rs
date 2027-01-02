//! The secrets of a connection, and how two devices check that the user typed the right PIN.
//!
//! A PIN only has a million possibilities, so nothing that is made from the whole PIN may ever be sent: someone in
//! between could try them all. Instead, both sides show that they know it one bit at a time, as Bluetooth's passkey entry
//! does. For each bit, both first commit to it, and only then reveal what they committed to. Someone in between has to
//! guess each bit before seeing it, and the first wrong guess ends the attempt. The next one gets a new PIN.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::Generate;
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
use sha2::{Digest, Sha256};

/// Enough bits for six digits.
pub const PIN_BITS: u32 = 20;

/// The side that opened the connection, or the one that answered it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Caller,
    Answerer,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Caller => Side::Answerer,
            Side::Answerer => Side::Caller,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Side::Caller => "caller",
            Side::Answerer => "answerer",
        }
    }
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system always has random numbers");
    bytes
}

pub fn new_pin() -> u32 {
    loop {
        // Leaves out the last, incomplete million, so that every PIN is as likely.
        let number = u32::from_le_bytes(random());
        if number < u32::MAX / 1_000_000 * 1_000_000 {
            return number % 1_000_000;
        }
    }
}

fn mac(key: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("any length works");
    parts.iter().for_each(|part| mac.update(part));
    mac
}

/// One side of a key exchange. Someone listening in sees both public keys, but can't work out the secret.
pub struct KeyExchange(EphemeralSecret);

impl KeyExchange {
    pub fn new() -> Self {
        KeyExchange(EphemeralSecret::generate())
    }

    pub fn public_key(&self) -> String {
        hex::encode(self.0.public_key().to_public_key_der().expect("always valid").as_bytes())
    }

    /// `said` is everything said so far, so changing any of it on the way gives the two sides different secrets.
    pub fn agree(self, their_key: &str, said: &[&[u8]]) -> Option<Secret> {
        let key = p256::PublicKey::from_public_key_der(&hex::decode(their_key).ok()?).ok()?;
        let shared = self.0.diffie_hellman(&key);
        let mut all = Sha256::new();
        for part in said {
            all.update((part.len() as u64).to_le_bytes());
            all.update(part);
        }
        Some(Secret(mac(shared.raw_secret_bytes(), &[&all.finalize()]).finalize().into_bytes().into()))
    }
}

/// Known only to the two ends of one connection. Everything else is derived from it.
pub struct Secret([u8; 32]);

impl Secret {
    fn derive(&self, purpose: &str, side: &str, input: &[u8]) -> Hmac<Sha256> {
        mac(&self.0, &[purpose.as_bytes(), &[0], side.as_bytes(), &[0], input])
    }

    /// Shows that `side` has the pairing key, without revealing it.
    pub fn proof(&self, side: Side, key: &[u8]) -> String {
        hex::encode(self.derive("proof", side.name(), key).finalize().into_bytes())
    }

    pub fn check_proof(&self, side: Side, key: &[u8], proof: &str) -> bool {
        hex::decode(proof).is_ok_and(|proof| self.derive("proof", side.name(), key).verify_slice(&proof).is_ok())
    }

    /// For the next connections, after the PIN was right.
    pub fn new_pairing_key(&self) -> [u8; 32] {
        self.derive("pairing", "both", &[]).finalize().into_bytes().into()
    }

    /// Encrypts what `side` sends.
    pub fn cipher(&self, side: Side, key: &[u8]) -> FrameCipher {
        let key: [u8; 32] = self.derive("cipher", side.name(), key).finalize().into_bytes().into();
        FrameCipher { aead: Aes256Gcm::new(&key.into()), count: 0 }
    }

    /// Settles on a bit of the PIN without showing it, until `nonce` is revealed.
    pub fn commit(&self, side: Side, pin: u32, bit: u32, nonce: &[u8; 32]) -> String {
        hex::encode(self.commitment(side, pin, bit, nonce).finalize().into_bytes())
    }

    pub fn check_commit(&self, side: Side, pin: u32, bit: u32, commit: &str, nonce: &str) -> bool {
        let Some(nonce) = hex::decode(nonce).ok().and_then(|n| <[u8; 32]>::try_from(n).ok()) else { return false };
        hex::decode(commit).is_ok_and(|c| self.commitment(side, pin, bit, &nonce).verify_slice(&c).is_ok())
    }

    fn commitment(&self, side: Side, pin: u32, bit: u32, nonce: &[u8; 32]) -> Hmac<Sha256> {
        mac(nonce, &[&self.0, side.name().as_bytes(), &[0, bit as u8, (pin >> bit & 1) as u8]])
    }
}

/// Encrypts what is sent in one direction. Anything changed, repeated or reordered on the way fails to decrypt.
pub struct FrameCipher {
    aead: Aes256Gcm,
    count: u64,
}

impl FrameCipher {
    fn nonce(&mut self) -> Nonce<aes_gcm::aead::consts::U12> {
        let mut nonce = [0; 12];
        nonce[..8].copy_from_slice(&self.count.to_le_bytes());
        self.count += 1;
        nonce.into()
    }

    pub fn seal(&mut self, data: &[u8]) -> Vec<u8> {
        let nonce = self.nonce();
        self.aead.encrypt(&nonce, data).expect("frames are far below the limit")
    }

    pub fn open(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let nonce = self.nonce();
        self.aead.decrypt(&nonce, data).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets() -> (Secret, Secret) {
        let (a, b) = (KeyExchange::new(), KeyExchange::new());
        let (for_a, for_b) = (b.public_key(), a.public_key());
        (a.agree(&for_a, &[b"hello", b"hi"]).unwrap(), b.agree(&for_b, &[b"hello", b"hi"]).unwrap())
    }

    #[test]
    fn both_ends_get_the_same_secret_only_if_they_heard_the_same() {
        let (a, b) = secrets();
        assert!(b.check_proof(Side::Caller, b"key", &a.proof(Side::Caller, b"key")));
        assert!(!b.check_proof(Side::Caller, b"other", &a.proof(Side::Caller, b"key")));
        // Sending someone's own proof back to them doesn't work.
        assert!(!a.check_proof(Side::Answerer, b"key", &a.proof(Side::Caller, b"key")));

        let (a, b) = (KeyExchange::new(), KeyExchange::new());
        let (for_a, for_b) = (b.public_key(), a.public_key());
        let (a, b) = (a.agree(&for_a, &[b"ab", b"c"]).unwrap(), b.agree(&for_b, &[b"a", b"bc"]).unwrap());
        assert!(!b.check_proof(Side::Caller, b"key", &a.proof(Side::Caller, b"key")));
        assert!(KeyExchange::new().agree("nonsense", &[]).is_none());
    }

    #[test]
    fn commitments_bind_to_everything() {
        let (a, b) = secrets();
        let nonce = random();
        let (commit, revealed) = (a.commit(Side::Caller, 0b10, 1, &nonce), hex::encode(nonce));
        assert!(b.check_commit(Side::Caller, 0b10, 1, &commit, &revealed));
        assert!(!b.check_commit(Side::Caller, 0b00, 1, &commit, &revealed));
        assert!(!b.check_commit(Side::Answerer, 0b10, 1, &commit, &revealed));
        assert!(!b.check_commit(Side::Caller, 0b110, 2, &commit, &revealed));
        // Someone in between has another secret with each side, so can't pass it on.
        assert!(!secrets().0.check_commit(Side::Caller, 0b10, 1, &commit, &revealed));
    }

    #[test]
    fn frames_only_open_in_order() {
        let (a, b) = secrets();
        let (mut seal, mut open) = (a.cipher(Side::Caller, b"key"), b.cipher(Side::Caller, b"key"));
        let (first, second) = (seal.seal(b"first"), seal.seal(b"second"));
        assert_ne!(first, b"first");
        assert_eq!(open.open(&first).unwrap(), b"first");
        assert!(open.open(&first).is_none());
        assert!(open.open(&second).is_none());
    }

    /// CoreTest.kt in `companion/core` has the same test, so that computers and phones keep understanding each other.
    #[test]
    fn phones_get_the_same_results() {
        let secret = Secret(std::array::from_fn(|i| i as u8));
        let key = [7; 32];
        assert_eq!(
            secret.proof(Side::Caller, &key),
            "fe0795c3117e404485faadf0e7b6319b494fc7bec672dc1e4323eadc6938f4e9"
        );
        assert_eq!(
            hex::encode(secret.new_pairing_key()),
            "f962664528f77802ca5d6dbe6d5c16c85d82d3811ee53a97f6384328c8384584"
        );
        assert_eq!(
            secret.commit(Side::Answerer, 1 << 19, 19, &[9; 32]),
            "ed34288a1ca4713911190314c57d2829a31f8e365d5360e36ccde4ab18559067"
        );
        let mut cipher = secret.cipher(Side::Caller, &key);
        let sealed = [&b"one"[..], b"two"].map(|text| hex::encode(cipher.seal(text)));
        assert_eq!(sealed, ["5f903907583f8e1d298dfe19e36dc5aa52284b", "ef6b307e5d447cedccab839c2104726e847b0b"]);
    }

    #[test]
    fn pins_fit() {
        assert!((0..1000).all(|_| new_pin() < 1_000_000));
        assert!(1_000_000 <= 1 << PIN_BITS);
    }
}
