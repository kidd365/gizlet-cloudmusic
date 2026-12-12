#[cfg(test)]
use aes::cipher::BlockDecryptMut;
use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyInit, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use md5::{Digest, Md5};
use num_bigint::BigUint;
use serde_json::Value;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128EcbEnc = ecb::Encryptor<aes::Aes128>;
#[cfg(test)]
type Aes128EcbDec = ecb::Decryptor<aes::Aes128>;

const WEAPI_IV: &[u8] = b"0102030405060708";
const WEAPI_PRESET_KEY: &[u8] = b"0CoJUm6Qyw8W8jud";
const EAPI_KEY: &[u8] = b"e82ckenh8dichen8";
const BASE62: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const ANON_XOR_KEY: &[u8] = b"3go8&$8*3*3h0k(2)2";

const RSA_MODULUS_HEX: &str = "e0b509f6259df8642dbc35662901477df22677ec152b5ff68ace615bb7b725152b3ab17a876aea8a5aa76d2e417629ec4ee341f56135fccf695280104e0312ecbda92557c93870114af6c9d05c4f7f0c3685b7a46bee255932575cce10b424d813cfe4875d3e82047b97ddef52741d546b8e289dc6935b3ece0462db0a22b8e7";
const RSA_EXPONENT: u32 = 65537;

fn aes_cbc_encrypt_b64(plaintext: &[u8], key: &[u8], iv: &[u8]) -> String {
    let cipher = Aes128CbcEnc::new(key.into(), iv.into());
    let ct = cipher.encrypt_padded_vec_mut::<Pkcs7>(plaintext);
    B64.encode(ct)
}

fn aes_ecb_encrypt_hex(plaintext: &[u8], key: &[u8]) -> String {
    let cipher = Aes128EcbEnc::new(key.into());
    let ct = cipher.encrypt_padded_vec_mut::<Pkcs7>(plaintext);
    hex::encode_upper(ct)
}

#[cfg(test)]
pub fn aes_ecb_decrypt_hex(ciphertext_hex: &str, key: &[u8]) -> Result<Vec<u8>, String> {
    let ct = hex::decode(ciphertext_hex).map_err(|e| e.to_string())?;
    let cipher = Aes128EcbDec::new(key.into());
    cipher
        .decrypt_padded_vec_mut::<Pkcs7>(&ct)
        .map_err(|e| e.to_string())
}

fn rsa_encrypt_no_padding(plaintext: &[u8]) -> String {
    let n_bytes = hex::decode(RSA_MODULUS_HEX).expect("valid RSA modulus");
    let n = BigUint::from_bytes_be(&n_bytes);
    let e = BigUint::from(RSA_EXPONENT);
    let m = BigUint::from_bytes_be(plaintext);
    let c = m.modpow(&e, &n);
    let c_bytes = c.to_bytes_be();
    let mut padded = vec![0u8; n_bytes.len().saturating_sub(c_bytes.len())];
    padded.extend_from_slice(&c_bytes);
    hex::encode(padded)
}

pub fn random_bytes(len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    let _ = getrandom::fill(&mut buf);
    buf
}

pub fn random_hex(bytes: usize) -> String {
    hex::encode(random_bytes(bytes))
}

pub fn generate_device_id() -> String {
    const HEX_UPPER: &[u8] = b"0123456789ABCDEF";
    random_bytes(52)
        .into_iter()
        .map(|b| HEX_UPPER[(b as usize) % 16] as char)
        .collect()
}

pub fn weapi_encrypt(payload: &Value) -> (String, String) {
    let text = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let rnd = random_bytes(16);
    let secret_key: Vec<u8> = rnd.into_iter().map(|b| BASE62[(b as usize) % BASE62.len()]).collect();
    let first = aes_cbc_encrypt_b64(text.as_bytes(), WEAPI_PRESET_KEY, WEAPI_IV);
    let params = aes_cbc_encrypt_b64(first.as_bytes(), &secret_key, WEAPI_IV);
    let reversed: Vec<u8> = secret_key.into_iter().rev().collect();
    let enc_sec_key = rsa_encrypt_no_padding(&reversed);
    (params, enc_sec_key)
}

pub fn eapi_encrypt(uri: &str, payload: &Value) -> String {
    let text = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let message = format!("nobody{uri}use{text}md5forencrypt");
    let digest = format!("{:x}", Md5::digest(message.as_bytes()));
    let data = format!("{uri}-36cd479b6b5-{text}-36cd479b6b5-{digest}");
    aes_ecb_encrypt_hex(data.as_bytes(), EAPI_KEY)
}

#[cfg(test)]
pub fn eapi_req_decrypt(encrypted_hex: &str) -> Option<(String, Value)> {
    let decrypted = aes_ecb_decrypt_hex(encrypted_hex, EAPI_KEY).ok()?;
    let text = String::from_utf8(decrypted).ok()?;
    let mut parts = text.splitn(3, "-36cd479b6b5-");
    let uri = parts.next()?.to_string();
    let body: Value = serde_json::from_str(parts.next()?).ok()?;
    Some((uri, body))
}

pub fn cloudmusic_anon_encode_id(device_id: &str) -> String {
    let xored: Vec<u8> = device_id
        .bytes()
        .enumerate()
        .map(|(i, b)| b ^ ANON_XOR_KEY[i % ANON_XOR_KEY.len()])
        .collect();
    let digest = Md5::digest(&xored);
    let hash_b64 = B64.encode(digest);
    let combined = format!("{device_id} {hash_b64}");
    B64.encode(combined.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn eapi_roundtrip() {
        let uri = "/api/song/enhance/player/url/v1";
        let payload = json!({"ids": "[12345]", "level": "lossless"});
        let encrypted = eapi_encrypt(uri, &payload);
        let (dec_uri, dec_body) = eapi_req_decrypt(&encrypted).expect("eapi decrypt");
        assert_eq!(dec_uri, uri);
        assert_eq!(dec_body, payload);
    }

    #[test]
    fn weapi_produces_valid_rsa_block() {
        let payload = json!({"username": "anon"});
        let (params, enc_sec_key) = weapi_encrypt(&payload);
        assert!(!params.is_empty());
        assert_eq!(enc_sec_key.len(), 256);
        assert!(enc_sec_key.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn anon_encode_deterministic() {
        let encoded = cloudmusic_anon_encode_id("TEST_DEVICE_ID_1234");
        let decoded = String::from_utf8(B64.decode(encoded).unwrap()).unwrap();
        assert!(decoded.starts_with("TEST_DEVICE_ID_1234 "));
    }
}
