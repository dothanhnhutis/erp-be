use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ctutils::CtEq;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::errors::AppError;

/// Số byte ngẫu nhiên trước khi base64url-encode. 32 byte = 256-bit entropy.
const TOKEN_BYTES: usize = 32;

/// Token session vừa được sinh.
/// - `raw`: giá trị THÔ trả cho client (cookie + JSON), 43 ký tự base64url (an toàn cho cookie/URL).
/// - `hash`: `hex(sha256(raw))` — 64 ký tự, vừa khít cột `CHAR(64)`; chỉ giá trị này được lưu DB.
pub struct SessionToken {
    pub raw: String,
    pub hash: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: Uuid, // user id
    pub sid: Uuid, // session id -> biết "phiên hiện tại"
    pub iat: i64,
    pub exp: i64,
}

pub fn issue_access(key: &EncodingKey, claims: Claims) -> Result<String, AppError> {
    encode(&Header::new(Algorithm::HS256), &claims, key)
        .map_err(|e| AppError::Internal(e.to_string()))
}

pub fn verify_access(key: &DecodingKey, token: &str) -> Result<Claims, AppError> {
    let mut v = Validation::new(Algorithm::HS256);
    v.leeway = 30;
    decode::<Claims>(token, key, &v)
        .map(|d| d.claims)
        .map_err(|e| AppError::Unauthorized(e.to_string()))
}

/// Refresh token có dạng "<session_id>.<32 byte ngẫu nhiên base64url>".
/// Tiền tố session_id cho phép tra đúng dòng trong DB bằng primary key,
/// còn phần bí mật chỉ được lưu dưới dạng hash.
pub fn new_refresh() -> SessionToken {
    new_secret_token()
}

/// Token bí mật dùng một lần (refresh, kích hoạt tài khoản, đặt lại mật khẩu...):
/// 32 byte ngẫu nhiên base64url (an toàn cho URL/cookie) + hash sha256 hex để lưu DB.
pub fn new_secret_token() -> SessionToken {
    let mut bytes = [0u8; TOKEN_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    let secret = URL_SAFE_NO_PAD.encode(bytes);
    let hash = hash_secret(&secret);
    SessionToken { raw: secret, hash }
}

pub fn parse_refresh(token: &str) -> Option<(Uuid, &str)> {
    let (sid, secret) = token.split_once('.')?;
    if secret.len() < 40 {
        return None;
    }
    Some((Uuid::parse_str(sid).ok()?, secret))
}

pub fn hash_secret(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

pub fn hashes_equal(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}
