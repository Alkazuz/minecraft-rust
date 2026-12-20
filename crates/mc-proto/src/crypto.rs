//! Cryptography for the 1.8 login handshake.
//!
//! Server sends an RSA-2048 X.509 public key plus a verify token; the client
//! answers with the AES-128 shared secret and the token, both RSA/PKCS#1 v1.5
//! encrypted. Everything after that is AES-128/CFB8 on the raw byte stream.

use crate::{ProtoError, Result};
use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes128;
use rsa::pkcs8::DecodePublicKey;
use rsa::{Pkcs1v15Encrypt, RsaPublicKey};

/// AES-128/CFB8 in the outgoing direction.
///
/// CFB8 is a byte-oriented feedback mode: one keystream byte per plaintext
/// byte, and the cipher text is fed back into a 16-byte shift register. Doing
/// it by hand keeps the cipher state explicit across the many small writes the
/// packet framing performs.
pub struct StreamEncryptor {
    cipher: Aes128,
    register: [u8; 16],
}

/// AES-128/CFB8 in the incoming direction.
pub struct StreamDecryptor {
    cipher: Aes128,
    register: [u8; 16],
}

#[inline]
fn keystream_byte(cipher: &Aes128, register: &[u8; 16]) -> u8 {
    let mut block = aes::Block::clone_from_slice(register);
    cipher.encrypt_block(&mut block);
    block[0]
}

impl StreamEncryptor {
    pub fn new(key: &[u8; 16], iv: &[u8; 16]) -> Self {
        Self { cipher: Aes128::new(key.into()), register: *iv }
    }

    /// Encrypts `data` in place, advancing the cipher state.
    pub fn apply(&mut self, data: &mut [u8]) {
        for byte in data.iter_mut() {
            let ks = keystream_byte(&self.cipher, &self.register);
            let c = *byte ^ ks;
            *byte = c;
            self.register.copy_within(1.., 0);
            self.register[15] = c;
        }
    }
}

impl StreamDecryptor {
    pub fn new(key: &[u8; 16], iv: &[u8; 16]) -> Self {
        Self { cipher: Aes128::new(key.into()), register: *iv }
    }

    pub fn apply(&mut self, data: &mut [u8]) {
        for byte in data.iter_mut() {
            let ks = keystream_byte(&self.cipher, &self.register);
            let c = *byte;
            *byte ^= ks;
            self.register.copy_within(1.., 0);
            self.register[15] = c;
        }
    }
}

/// Both directions share the same key and IV, as in vanilla.
pub fn new_ciphers(secret: &[u8; 16]) -> (StreamEncryptor, StreamDecryptor) {
    (StreamEncryptor::new(secret, secret), StreamDecryptor::new(secret, secret))
}

/// Generates the 16-byte shared secret sent to the server.
pub fn generate_secret() -> [u8; 16] {
    use rand::RngCore;
    let mut secret = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut secret);
    secret
}

/// Encrypts `data` with the server's DER-encoded RSA public key.
pub fn rsa_encrypt(public_key_der: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let key = RsaPublicKey::from_public_key_der(public_key_der)
        .map_err(|e| ProtoError::Crypto(format!("bad server public key: {e}")))?;
    let mut rng = rand::thread_rng();
    key.encrypt(&mut rng, Pkcs1v15Encrypt, data)
        .map_err(|e| ProtoError::Crypto(format!("rsa encrypt: {e}")))
}

/// The `serverId` hash Minecraft uses for session authentication.
pub fn server_hash(server_id: &str, secret: &[u8], public_key_der: &[u8]) -> String {
    use sha1::{Digest, Sha1};

    let mut hasher = Sha1::new();
    hasher.update(server_id.as_bytes());
    hasher.update(secret);
    hasher.update(public_key_der);
    let digest = hasher.finalize();

    // Minecraft wants a signed big-endian hex string of the digest.
    let negative = digest[0] & 0x80 != 0;
    let mut hex = String::with_capacity(40);
    if negative {
        // Two's complement of the magnitude.
        let mut carry = 1u16;
        let mut magnitude = [0u8; 20];
        for i in (0..20).rev() {
            let v = (!digest[i]) as u16 + carry;
            magnitude[i] = (v & 0xFF) as u8;
            carry = v >> 8;
        }
        for byte in magnitude {
            hex.push_str(&format!("{byte:02x}"));
        }
        format!("-{}", hex.trim_start_matches('0'))
    } else {
        for byte in digest {
            hex.push_str(&format!("{byte:02x}"));
        }
        hex.trim_start_matches('0').to_string()
    }
}
