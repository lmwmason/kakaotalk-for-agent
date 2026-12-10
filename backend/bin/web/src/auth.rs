//! Access gate for a small group of friends.
//!
//! The server owner sets `KAKAOTALK_WEB_ACCESS_KEY` and shares the link `https://host/?key=<key>`.
//! Opening it sets a signed cookie holding a random browser id; that id is what separates one
//! friend's Kakao sessions from another's. There are no site accounts: the Kakao login is the
//! login. Kakao passwords and tokens are never written to disk (sessions live in memory).

use axum::http::{header, HeaderMap};
use rand::Rng;
use sha2::{Digest, Sha256};

pub const COOKIE: &str = "kakaotalk_web_browser";

pub struct Gate {
    key_hash: [u8; 32],
    secret: [u8; 32],
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Gate {
    pub fn new(access_key: &str, secret: [u8; 32]) -> Self {
        Self {
            key_hash: Sha256::digest(access_key.as_bytes()).into(),
            secret,
        }
    }

    pub fn key_ok(&self, key: &str) -> bool {
        ct_eq(&Sha256::digest(key.as_bytes()), &self.key_hash)
    }

    fn sign(&self, id: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.secret);
        hasher.update(id.as_bytes());
        hex::encode(hasher.finalize())
    }

    /// New cookie value: `<random id>.<signature>`.
    pub fn issue(&self) -> String {
        let mut bytes = [0_u8; 16];
        rand::thread_rng().fill(&mut bytes);
        let id = hex::encode(bytes);

        format!("{id}.{}", self.sign(&id))
    }

    /// Returns the browser id if the cookie value carries a valid signature.
    pub fn verify(&self, cookie: &str) -> Option<String> {
        let (id, sig) = cookie.split_once('.')?;

        let well_formed = id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit());
        (well_formed && ct_eq(self.sign(id).as_bytes(), sig.as_bytes())).then(|| id.to_owned())
    }
}

pub fn cookie_value(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value.to_owned())
}

pub fn set_cookie(value: &str) -> String {
    let secure = if std::env::var("KAKAOTALK_WEB_COOKIE_INSECURE").is_ok() {
        ""
    } else {
        "; Secure"
    };

    // 180 days; the id only isolates sessions, Kakao login is still required.
    format!("{COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age=15552000{secure}")
}

/// Shown to anyone without a valid cookie or key.
pub const ENTER_PAGE: &str = r#"<!doctype html><html lang="ko"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex,nofollow">
<title>접속 코드</title>
<style>body{font:16px system-ui;max-width:26rem;margin:15vh auto;padding:0 1rem}input,button{font:inherit;padding:.6rem;width:100%;box-sizing:border-box;margin:.3rem 0}p{color:#555;font-size:.9rem}</style>
<h3>접속 코드를 입력하세요</h3>
<form method="get" action="/"><input name="key" type="password" autocomplete="off" required autofocus><button>입장</button></form>
<p>이 서버는 비공식 카카오톡 웹 클라이언트입니다. 비공식 클라이언트 사용은 카카오 약관에 어긋날 수 있고
계정이 제한될 수 있습니다. 서버 운영자는 로그인 중인 세션 내용에 접근할 수 있는 위치에 있습니다.
카카오 비밀번호는 저장되지 않습니다. 대신 로그인 토큰이 서버 디스크에 저장되어 서버를 재시작해도 로그인이 유지되며, 로그아웃하면 삭제됩니다.</p></html>"#;
