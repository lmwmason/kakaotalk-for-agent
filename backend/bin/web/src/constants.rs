use headless_talk::init::config::NetworkType;

pub const TALK_OS: &str = "win32";
pub const TALK_MCCMNC: &str = "999";
pub const TALK_NET_TYPE: NetworkType = NetworkType::Wired;
pub const TALK_USE_SUB: bool = true;

pub const CHECKIN_SERVER: (&str, u16) = ("ticket-loco.kakao.com", 443);

// Values required by the Kakao REST API; carried over from the upstream KiwiTalk crate.
use talk_api_internal::{agent::TalkApiAgent, auth::xvc::default::Win32XVCHasher};

pub const TALK_AGENT: TalkApiAgent = TalkApiAgent::Win32("10.0");
pub const XVC_HASHER: Win32XVCHasher = Win32XVCHasher("ARTHUR", "RUZ");
pub const AUTO_LOGIN_KEY: (&str, &str) = ("PITT", "INORAN");

/// Client version reported to Kakao (REST user agent and LOCO). Kakao rejects old values with
/// "Client version is too low". The default is the version in the official installer's metadata
/// (26.10.0.492); override with KAKAOTALK_WEB_CLIENT_VERSION when Kakao raises the minimum again.
pub static TALK_VERSION: once_cell::sync::Lazy<String> = once_cell::sync::Lazy::new(|| {
    std::env::var("KAKAOTALK_WEB_CLIENT_VERSION").unwrap_or_else(|_| "26.10.0".into())
});
