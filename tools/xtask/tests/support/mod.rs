use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signer, SigningKey};

// Ephemeral test keys are deterministic fixtures unrelated to release keys.
pub struct TestSigner {
    signing_key: SigningKey,
    key_id: [u8; 8],
    public_key: String,
}

pub fn create_test_signer() -> TestSigner {
    TestSigner::new(7, [1, 2, 3, 4, 5, 6, 7, 8])
}

pub fn another_test_signer() -> TestSigner {
    TestSigner::new(9, [9, 10, 11, 12, 13, 14, 15, 16])
}

impl TestSigner {
    pub fn new(seed: u8, key_id: [u8; 8]) -> Self {
        let signing_key = SigningKey::from_bytes(&[seed; 32]);
        let public = signing_key.verifying_key().to_bytes();
        let mut key_blob = Vec::with_capacity(42);
        key_blob.extend_from_slice(b"Ed");
        key_blob.extend_from_slice(&key_id);
        key_blob.extend_from_slice(&public);
        let text = format!(
            "untrusted comment: test key\n{}\n",
            STANDARD.encode(key_blob)
        );
        let public_key = STANDARD.encode(text.as_bytes());
        Self {
            signing_key,
            key_id,
            public_key,
        }
    }

    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    pub fn sign(&self, bytes: &[u8]) -> String {
        let prehashed = Blake2b512::digest(bytes);
        let signature = self.signing_key.sign(&prehashed).to_bytes();
        let comment = "timestamp:1\tfile:test\tprehashed";
        let mut global_message = Vec::with_capacity(signature.len() + comment.len());
        global_message.extend_from_slice(&signature);
        global_message.extend_from_slice(comment.as_bytes());
        let global = self.signing_key.sign(&global_message).to_bytes();
        let mut signature_blob = Vec::with_capacity(74);
        signature_blob.extend_from_slice(b"ED");
        signature_blob.extend_from_slice(&self.key_id);
        signature_blob.extend_from_slice(&signature);
        let text = format!(
            "untrusted comment: test signature\n{}\ntrusted comment: {comment}\n{}\n",
            STANDARD.encode(signature_blob),
            STANDARD.encode(global)
        );
        STANDARD.encode(text.as_bytes())
    }
}
