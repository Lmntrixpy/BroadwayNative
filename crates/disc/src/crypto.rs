//! AES-128-CBC as used by Wii discs (keys are always user supplied).

use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::Aes128;

/// Decrypts `data` (a multiple of 16 bytes) in place.
pub fn cbc_decrypt(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    assert!(
        data.len().is_multiple_of(16),
        "CBC data must be block aligned"
    );
    let cipher = Aes128::new_from_slice(key).expect("16-byte key");
    let mut prev = *iv;
    for chunk in data.chunks_exact_mut(16) {
        let mut ct = [0u8; 16];
        ct.copy_from_slice(chunk);
        let mut block = Array::from(ct);
        cipher.decrypt_block(&mut block);
        for (i, b) in chunk.iter_mut().enumerate() {
            *b = block[i] ^ prev[i];
        }
        prev = ct;
    }
}

/// Encrypts `data` (a multiple of 16 bytes) in place.
pub fn cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    assert!(
        data.len().is_multiple_of(16),
        "CBC data must be block aligned"
    );
    let cipher = Aes128::new_from_slice(key).expect("16-byte key");
    let mut prev = *iv;
    for chunk in data.chunks_exact_mut(16) {
        let mut pt = [0u8; 16];
        for i in 0..16 {
            pt[i] = chunk[i] ^ prev[i];
        }
        let mut block = Array::from(pt);
        cipher.encrypt_block(&mut block);
        chunk.copy_from_slice(&block);
        prev.copy_from_slice(chunk);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fips197_vector_and_roundtrip() {
        // FIPS-197 C.1: AES-128, single block (CBC with zero IV == ECB).
        let key: [u8; 16] = core::array::from_fn(|i| i as u8);
        let mut block: [u8; 16] = core::array::from_fn(|i| (i as u8) * 0x11);
        cbc_encrypt(&key, &[0; 16], &mut block);
        assert_eq!(
            block,
            [
                0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4,
                0xc5, 0x5a
            ]
        );
        let iv = [7u8; 16];
        let orig: Vec<u8> = (0..64).collect();
        let mut d = orig.clone();
        cbc_encrypt(&key, &iv, &mut d);
        assert_ne!(d, orig);
        cbc_decrypt(&key, &iv, &mut d);
        assert_eq!(d, orig);
    }
}
