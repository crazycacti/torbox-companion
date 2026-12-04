use aes_gcm::{
    aead::{Aead, Generate, Key, KeyInit},
    Aes256Gcm, Nonce,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::RwLock;

const NONCE_LEN: usize = 12;

pub struct EncryptionService {
    encryption_key: Arc<RwLock<Option<[u8; 32]>>>,
}

impl EncryptionService {
    pub fn new() -> Self {
        Self {
            encryption_key: Arc::new(RwLock::new(None)),
        }
    }

    pub async fn initialize(&self, key: [u8; 32]) {
        let mut enc_key = self.encryption_key.write().await;
        *enc_key = Some(key);
    }

    pub async fn generate_key() -> [u8; 32] {
        let key = Key::<Aes256Gcm>::generate();
        let mut out = [0u8; 32];
        out.copy_from_slice(key.as_slice());
        out
    }

    fn cipher(key: &[u8; 32]) -> Result<Aes256Gcm, String> {
        Aes256Gcm::new_from_slice(key).map_err(|e| format!("Invalid encryption key: {}", e))
    }

    pub async fn encrypt_api_key(&self, api_key: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
        let enc_key = self.encryption_key.read().await;
        let key = enc_key.ok_or("Encryption key not initialized")?;
        let cipher = Self::cipher(&key)?;
        let nonce = Nonce::generate();

        let ciphertext = cipher
            .encrypt(&nonce, api_key.as_bytes())
            .map_err(|e| format!("Encryption failed: {}", e))?;

        Ok((ciphertext, nonce.to_vec()))
    }

    pub async fn decrypt_api_key(
        &self,
        encrypted: &[u8],
        nonce: &[u8],
    ) -> Result<String, String> {
        let enc_key = self.encryption_key.read().await;
        let key = enc_key.ok_or("Encryption key not initialized")?;
        let cipher = Self::cipher(&key)?;
        if nonce.len() != NONCE_LEN {
            return Err(format!("Invalid nonce length: {}", nonce.len()));
        }
        let nonce = Nonce::try_from(nonce).map_err(|_| "Invalid nonce".to_string())?;

        let plaintext = cipher
            .decrypt(&nonce, encrypted)
            .map_err(|e| format!("Decryption failed: {}", e))?;

        String::from_utf8(plaintext).map_err(|e| format!("Invalid UTF-8: {}", e))
    }

    pub fn hash_api_key(api_key: &str) -> String {
        Sha256::digest(api_key.as_bytes())
            .iter()
            .map(|byte| format!("{:02x}", byte))
            .collect()
    }
}

impl Default for EncryptionService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn round_trips_an_api_key() {
        let service = EncryptionService::new();
        service.initialize(EncryptionService::generate_key().await).await;
        let (ciphertext, nonce) = service.encrypt_api_key("abc-123").await.unwrap();
        assert_eq!(nonce.len(), NONCE_LEN);
        assert_eq!(service.decrypt_api_key(&ciphertext, &nonce).await.unwrap(), "abc-123");
    }

    #[tokio::test]
    async fn decrypts_nist_aes_256_gcm_vector_stored_by_older_versions() {
        let service = EncryptionService::new();
        service.initialize([0u8; 32]).await;
        let mut stored = Vec::new();
        for hex in ["cea7403d4d606b6e074ec5d3baf39d18", "d0d1c8a799996bf0265b98b5d48ab919"] {
            for i in (0..hex.len()).step_by(2) {
                stored.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
            }
        }
        let plaintext = service.decrypt_api_key(&stored, &[0u8; NONCE_LEN]).await.unwrap();
        assert_eq!(plaintext.as_bytes(), &[0u8; 16]);
    }

    #[tokio::test]
    async fn rejects_short_nonce() {
        let service = EncryptionService::new();
        service.initialize([0u8; 32]).await;
        assert!(service.decrypt_api_key(&[0u8; 32], &[0u8; 4]).await.is_err());
    }

    #[test]
    fn hash_matches_sha256_hex() {
        assert_eq!(
            EncryptionService::hash_api_key("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
