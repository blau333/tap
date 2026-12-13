use base32::Alphabet;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha1 = Hmac<Sha1>;

pub fn generate_secret() -> String {
    let mut secret = [0_u8; 20];
    rand::thread_rng().fill_bytes(&mut secret);
    base32::encode(Alphabet::RFC4648 { padding: false }, &secret)
}

pub fn matching_step(secret: &str, code: &str, now: i64, last_step: Option<i64>) -> Option<i64> {
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let secret = base32::decode(Alphabet::RFC4648 { padding: false }, secret)?;
    let current_step = now.div_euclid(30);
    (current_step.saturating_sub(1)..=current_step.saturating_add(1)).find(|step| {
        last_step.map_or(true, |last| *step > last)
            && code_at_step(&secret, *step)
                .as_deref()
                .map_or(false, |candidate| {
                    candidate.as_bytes().ct_eq(code.as_bytes()).unwrap_u8() == 1
                })
    })
}

fn code_at_step(secret: &[u8], step: i64) -> Option<String> {
    let mut mac = HmacSha1::new_from_slice(secret).ok()?;
    mac.update(&(step as u64).to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 0x0f);
    let binary = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    Some(format!("{:06}", binary % 1_000_000))
}

pub fn encrypt_secret(secret: &str) -> Result<String, String> {
    let key = encryption_key()?;
    encrypt_secret_with_key(secret.as_bytes(), &key)
}

pub fn decrypt_secret(encoded: &str) -> Result<String, String> {
    let key = encryption_key()?;
    decrypt_secret_with_key(encoded, &key)
}

fn encryption_key() -> Result<[u8; 32], String> {
    let encoded = std::env::var("TOTP_ENCRYPTION_KEY")
        .map_err(|_| "TOTP_ENCRYPTION_KEY is not configured".to_string())?;
    let decoded = STANDARD
        .decode(encoded.trim())
        .map_err(|_| "TOTP_ENCRYPTION_KEY must be base64-encoded".to_string())?;
    decoded
        .try_into()
        .map_err(|_| "TOTP_ENCRYPTION_KEY must decode to exactly 32 bytes".to_string())
}

fn encrypt_secret_with_key(secret: &[u8], key: &[u8; 32]) -> Result<String, String> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};

    let unbound =
        UnboundKey::new(&AES_256_GCM, key).map_err(|_| "invalid encryption key".to_string())?;
    let cipher = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0_u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut ciphertext = secret.to_vec();
    cipher
        .seal_in_place_append_tag(nonce, Aad::empty(), &mut ciphertext)
        .map_err(|_| "failed to encrypt TOTP secret".to_string())?;

    let mut envelope = nonce_bytes.to_vec();
    envelope.extend_from_slice(&ciphertext);
    Ok(STANDARD.encode(envelope))
}

fn decrypt_secret_with_key(encoded: &str, key: &[u8; 32]) -> Result<String, String> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};

    let mut envelope = STANDARD
        .decode(encoded)
        .map_err(|_| "stored TOTP secret is malformed".to_string())?;
    if envelope.len() < 12 + 16 {
        return Err("stored TOTP secret is truncated".to_string());
    }
    let ciphertext = envelope.split_off(12);
    let nonce_bytes: [u8; 12] = envelope
        .try_into()
        .map_err(|_| "stored TOTP secret is malformed".to_string())?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let unbound =
        UnboundKey::new(&AES_256_GCM, key).map_err(|_| "invalid encryption key".to_string())?;
    let cipher = LessSafeKey::new(unbound);
    let mut plaintext = ciphertext;
    let decrypted = cipher
        .open_in_place(nonce, Aad::empty(), &mut plaintext)
        .map_err(|_| "failed to decrypt TOTP secret".to_string())?;
    String::from_utf8(decrypted.to_vec()).map_err(|_| "stored TOTP secret is invalid".to_string())
}

pub fn generate_recovery_codes() -> Vec<(String, String)> {
    (0..10)
        .map(|_| {
            let mut bytes = [0_u8; 10];
            rand::thread_rng().fill_bytes(&mut bytes);
            let raw = base32::encode(Alphabet::RFC4648 { padding: false }, &bytes);
            let mut code = String::with_capacity(raw.len() + 3);
            for (index, character) in raw.chars().enumerate() {
                if index > 0 && index % 4 == 0 {
                    code.push('-');
                }
                code.push(character);
            }
            (code.clone(), hash_recovery_code(&code))
        })
        .collect()
}

pub fn hash_recovery_code(code: &str) -> String {
    let normalized: String = code
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_uppercase())
        .collect();
    format!("{:x}", Sha256::digest(normalized.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_six_digit_totp_with_one_step_clock_skew_and_rejects_reuse() {
        for (step, expected) in [
            (1, "287082"),
            (37_037_036, "081804"),
            (37_037_037, "050471"),
            (41_152_263, "005924"),
            (66_666_666, "279037"),
            (666_666_666, "353130"),
        ] {
            assert_eq!(
                code_at_step(b"12345678901234567890", step).as_deref(),
                Some(expected)
            );
        }
        let secret = base32::encode(
            Alphabet::RFC4648 { padding: false },
            b"12345678901234567890",
        );
        let step = 1_111_111;
        let code = code_at_step(b"12345678901234567890", step).unwrap();

        assert_eq!(matching_step(&secret, &code, step * 30, None), Some(step));
        assert_eq!(
            matching_step(&secret, &code, (step + 1) * 30, Some(step)),
            None
        );
        assert_eq!(matching_step(&secret, "12345x", step * 30, None), None);
    }

    #[test]
    fn encrypts_secrets_with_authenticated_encryption() {
        let key = [7_u8; 32];
        let encrypted = encrypt_secret_with_key(b"totp-secret", &key).unwrap();
        assert_eq!(
            decrypt_secret_with_key(&encrypted, &key).unwrap(),
            "totp-secret"
        );

        let mut tampered = STANDARD.decode(encrypted).unwrap();
        tampered[12] ^= 1;
        assert!(decrypt_secret_with_key(&STANDARD.encode(tampered), &key).is_err());
    }

    #[test]
    fn recovery_code_hash_ignores_case_and_separators() {
        assert_eq!(
            hash_recovery_code("abcd-1234"),
            hash_recovery_code("ABCD 1234")
        );
    }
}
