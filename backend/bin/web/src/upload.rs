//! Image / file upload: SHIP (ask the talk server for an upload slot) -> POST to the media server
//! -> COMPLETE -> WRITE (post the message) if the media server did not already post it.
//!
//! The wire format follows the LOCO media flow as documented by open-source clients; it has not been
//! verified against the current Kakao servers, so every failure is reported back with its stage.

use std::{collections::HashMap, sync::Arc};

use anyhow::{anyhow, bail, Context};
use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use futures::AsyncWriteExt;
use serde_json::json;
use sha1::{Digest, Sha1};
use talk_loco_client::{
    client::media::{MediaClient, PostReq},
    futures_loco_protocol::LocoClient,
    talk::{
        chat::{Chat, ChatContent, ChatType},
        session::{ship, TalkSession},
    },
};

use crate::{client, conn::create_secure_stream, constants::TALK_OS, App, BrowserId};

pub const UPLOAD_MAX_BYTES: usize = 100 * 1024 * 1024;

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|ext| {
            !ext.is_empty() && ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .unwrap_or("bin")
        .to_ascii_lowercase()
}

fn image_mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

pub async fn upload(
    State(app): State<Arc<App>>,
    Extension(BrowserId(browser)): Extension<BrowserId>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let slot = headers
        .get("x-kakaotalk-web-slot")
        .and_then(|slot| slot.to_str().ok())
        .unwrap_or("default");

    let agent = headers
        .get("x-kakaotalk-web-agent")
        .and_then(|v| v.to_str().ok());
    let result = async {
        let session = app.session(&browser, slot, agent).await?;
        let talk = client::talk(&session)?;
        send_file(&talk, &query, &body).await
    }
    .await;

    eprintln!(
        "upload ({} bytes) -> {}",
        body.len(),
        match &result {
            Ok(_) => "ok".to_owned(),
            Err(err) => format!("error: {err:#}"),
        }
    );

    match result {
        Ok(value) => Json(value).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!(format!("{err:#}"))),
        )
            .into_response(),
    }
}

async fn send_file(
    talk: &headless_talk::HeadlessTalk,
    query: &HashMap<String, String>,
    data: &[u8],
) -> anyhow::Result<serde_json::Value> {
    let channel_id: i64 = query
        .get("channel")
        .and_then(|id| id.parse().ok())
        .context("invalid channel")?;
    let name = query.get("name").map(String::as_str).unwrap_or("file");
    let ext = extension(name);
    let mime = image_mime(&ext);
    let (width, height) = (
        query.get("w").and_then(|v| v.parse::<i32>().ok()),
        query.get("h").and_then(|v| v.parse::<i32>().ok()),
    );

    if data.is_empty() {
        bail!("empty file");
    }
    if data.len() > UPLOAD_MAX_BYTES {
        bail!(
            "file too large (limit {} MB)",
            UPLOAD_MAX_BYTES / 1024 / 1024
        );
    }

    let chat_type = if mime.is_some() {
        ChatType::PHOTO
    } else {
        ChatType::FILE
    };
    let checksum = hex::encode(Sha1::digest(data));
    let size = data.len() as i64;
    let session = &talk.conn.session;

    let slot = TalkSession(session)
        .ship(&ship::Request {
            channel_id,
            chat_type: chat_type.0,
            size,
            checksum: None,
            extension: None,
        })
        .await
        .context("SHIP (upload slot) failed")?;

    eprintln!(
        "upload: media server {}:{} (chat type {})",
        slot.vhost, slot.port, chat_type.0
    );

    let stream = create_secure_stream((slot.vhost.as_str(), slot.port as u16))
        .await
        .context("cannot connect to the media server")?;

    let message_id = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64)
        & 0x7fff_ffff_ffff;

    let mut sink = MediaClient::new(LocoClient::new(stream))
        .post(&PostReq {
            key: &slot.key,
            size,
            name: mime.is_none().then_some(name),
            ty: chat_type.0,
            width,
            height,
            channel_id,
            mid: None,
            ns: false,
            rt: None,
            client: talk_loco_client::client::media::MediaClientInfo {
                user_id: talk.user_id(),
                agent: TALK_OS,
                app_version: None,
                net_type: None,
                mccmnc: None,
            },
        })
        .await
        .context("media POST rejected")?;

    let offset = sink.offset().clamp(0, size) as usize;
    sink.write_all(&data[offset..])
        .await
        .context("media upload interrupted")?;
    sink.flush().await.context("media upload flush failed")?;

    let complete = tokio::time::timeout(std::time::Duration::from_secs(60), sink.complete())
        .await
        .map_err(|_| anyhow!("media server did not confirm the upload in time"))?
        .context("media upload not confirmed")?;

    if let Some(log) = complete.chatlog {
        return Ok(serde_json::to_value(crate::channel::Chatlog::from(log))?);
    }

    // The media server did not post the message itself: post it with the uploaded key.
    let attachment = match mime {
        Some(mime) => json!({ "k": slot.key, "w": width.unwrap_or(0), "h": height.unwrap_or(0),
            "s": size, "cs": checksum, "mt": mime }),
        None => json!({ "k": slot.key, "name": name, "size": size, "s": size, "cs": checksum }),
    };
    let log = talk
        .channel(channel_id)
        .send_chat(
            Chat {
                chat_type,
                content: ChatContent {
                    message: Some(String::new()),
                    attachment: Some(attachment.to_string()),
                    ..Default::default()
                },
                message_id,
            },
            false,
        )
        .await
        .context("posting the uploaded file to the chat failed")?;

    Ok(serde_json::to_value(crate::channel::Chatlog::from(log))?)
}
