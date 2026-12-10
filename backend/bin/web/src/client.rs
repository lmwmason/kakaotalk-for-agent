//! LOCO session management, ported from the upstream `kiwi-talk-client` crate.
//! Events are serialized to JSON and fanned out to every connected browser via `Session::events`.

use std::sync::Arc;

use anyhow::{anyhow, Context};
use headless_talk::{
    event::{channel::ChannelEvent as TalkChannelEvent, ClientEvent as TalkClientEvent},
    init::{config::ClientEnv, Credential, TalkInitializer},
    ClientStatus, HeadlessTalk,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use talk_loco_client::futures_loco_protocol::LocoClient;

use crate::{
    conn::{checkin, create_secure_stream},
    constants::{TALK_MCCMNC, TALK_NET_TYPE, TALK_OS, TALK_VERSION},
    event::{ChannelEvent, ClientEvent},
    sys, Session,
};

#[derive(Clone, Copy, Deserialize)]
pub enum Status {
    Unlocked,
    Locked,
}

impl From<Status> for ClientStatus {
    fn from(val: Status) -> Self {
        match val {
            Status::Unlocked => ClientStatus::Unlocked,
            Status::Locked => ClientStatus::Locked,
        }
    }
}

pub fn talk(app: &Session) -> anyhow::Result<Arc<HeadlessTalk>> {
    app.talk
        .read()
        .clone()
        .ok_or_else(|| anyhow!("client is not created"))
}

pub async fn create(app: &Session, status: Status) -> anyhow::Result<()> {
    let _guard = app.create_lock.lock().await;
    if app.talk.read().is_some() {
        return Ok(());
    }

    let (user_id, access_token) = app
        .cred
        .read()
        .as_ref()
        .map(|cred| (cred.user_id as i64, cred.access_token.clone()))
        .ok_or_else(|| anyhow!("not logon"))?;

    let user_dir = app.dir.join("userdata").join({
        let mut digest = Sha256::new();
        digest.update("user_");
        digest.update(format!("{user_id}"));
        hex::encode(digest.finalize())
    });

    tokio::fs::create_dir_all(&user_dir)
        .await
        .context("cannot create user directory")?;

    let checkin = checkin(user_id).await?;

    let client = LocoClient::new(
        create_secure_stream((checkin.host.as_str(), checkin.port as u16))
            .await
            .context("failed to create secure stream")?,
    );

    let initializer = TalkInitializer::new(
        client,
        ClientEnv {
            os: TALK_OS,
            net_type: TALK_NET_TYPE,
            app_version: TALK_VERSION.as_str(),
            mccmnc: TALK_MCCMNC,
            language: sys().language(),
        },
        user_dir.join("client.db").to_string_lossy(),
    )
    .await
    .context("failed to login")?;

    let tx = app.events.clone();

    let talk = initializer
        .login(
            Credential {
                access_token: &access_token,
                device_uuid: &app.device_uuid,
            },
            status.into(),
            move |res| {
                let tx = tx.clone();

                async move {
                    match res {
                        Ok(event) => {
                            if let Some(json) =
                                convert(event).and_then(|event| serde_json::to_string(&event).ok())
                            {
                                // Err only means no browser is connected right now.
                                let _ = tx.send(json);
                            }
                        }
                        Err(err) => eprintln!("loco event error: {err:?}"),
                    }
                }
            },
        )
        .await
        .context("failed to initialize client")?;

    *app.talk.write() = Some(Arc::new(talk));

    Ok(())
}

fn convert(event: TalkClientEvent) -> Option<ClientEvent> {
    Some(match event {
        TalkClientEvent::Channel { id, event } => ClientEvent::Channel {
            id: id.to_string(),
            event: match event {
                TalkChannelEvent::Chat { chat, .. } => ChannelEvent::Chat(chat.into()),
                TalkChannelEvent::ChatRead { user_id, log_id } => ChannelEvent::ChatRead {
                    user_id: user_id.to_string(),
                    log_id: log_id.to_string(),
                },
                TalkChannelEvent::MetaChanged(meta) => ChannelEvent::MetaChanged(meta.into()),
                TalkChannelEvent::ChatDeleted(chatlog) => ChannelEvent::ChatDeleted(chatlog.into()),
                TalkChannelEvent::Added { chatlog } => ChannelEvent::Added(chatlog.map(Into::into)),
                TalkChannelEvent::Left => ChannelEvent::Left,
                _ => return None,
            },
        },
        TalkClientEvent::SwitchServer => ClientEvent::SwitchServer,
        TalkClientEvent::Kickout(reason) => ClientEvent::Kickout { reason },
        _ => return None,
    })
}
