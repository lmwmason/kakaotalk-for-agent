//! REST-side commands (login, profile, friends). Logic is ported from the upstream
//! `kiwi-talk-api` crate with the Tauri `State` plumbing replaced by `&Session`.

use anyhow::{anyhow, Context};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use talk_api_internal::{
    account::MoreSettings,
    auth::{
        self as auth_api,
        client::{AuthClient, Device},
        xvc::XvcHasher,
        AccountForm, Login,
    },
    client::{ApiClient, TalkHttpClient},
    config::Config,
    credential::Credential as ApiCredential,
    friend::FriendsDiff,
    profile::{FriendInfo, Me as APIMeProfile},
    ApiError, ApiResult, RequestResult,
};

use crate::{
    constants::{TALK_AGENT, TALK_VERSION, XVC_HASHER},
    sys, Cred, Session,
};

#[derive(Debug, Serialize)]
#[serde(tag = "type", content = "content")]
pub enum Response<T> {
    Success(T),
    Failure(i32),
}

fn result_to_response<T>(result: ApiResult<T>) -> RequestResult<Response<T>> {
    match result {
        Ok(res) => Ok(Response::Success(res)),
        Err(ApiError::Status(status)) => Ok(Response::Failure(status)),
        Err(ApiError::Request(request)) => Err(request),
    }
}

fn http_client(app: &Session) -> TalkHttpClient<'static> {
    TalkHttpClient::new(
        Config {
            language: sys().language(),
            version: TALK_VERSION.as_str(),
            agent: TALK_AGENT,
        },
        Url::parse("https://katalk.kakao.com").unwrap(),
        app.http.clone(),
    )
}

fn api_client<'a>(app: &'a Session, access_token: &'a str) -> ApiClient<'a> {
    ApiClient::new(
        ApiCredential {
            device_uuid: &app.device_uuid,
            access_token,
        },
        http_client(app),
    )
}

fn auth_client(app: &Session) -> AuthClient<'_, impl XvcHasher> {
    AuthClient::new(
        Device {
            name: &sys().device_name,
            model: None,
            uuid: &app.device_uuid,
        },
        XVC_HASHER,
        http_client(app),
    )
}

fn access_token(app: &Session) -> anyhow::Result<String> {
    app.cred
        .read()
        .as_ref()
        .map(|cred| cred.access_token.clone())
        .ok_or_else(|| anyhow!("not logon"))
}

// ---- forms ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginDetailForm {
    profile: String,
    name: String,
    email: String,
    password: String,
    save_email: bool,
    auto_login: bool,
}

impl Default for LoginDetailForm {
    fn default() -> Self {
        Self {
            profile: Default::default(),
            name: Default::default(),
            email: Default::default(),
            password: Default::default(),
            save_email: true,
            auto_login: false,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginForm {
    email: String,
    password: String,
    save_email: bool,
    auto_login: bool,
}

/// Kakao credentials are never stored on the server, so the form always starts empty.
pub fn default_login_form() -> LoginDetailForm {
    LoginDetailForm::default()
}

// ---- auth ----

pub async fn login(app: &Session, form: LoginForm, forced: bool) -> anyhow::Result<Response<()>> {
    let login = match result_to_response(
        Login::request_with_account(
            auth_client(app),
            AccountForm {
                email: &form.email,
                password: &form.password,
            },
            forced,
        )
        .await,
    )
    .context("login request failed")?
    {
        Response::Success(value) => value,
        Response::Failure(status) => return Ok(Response::Failure(status)),
    };

    *app.cred.write() = Some(Cred {
        user_id: login.user_id,
        access_token: login.access_token.clone(),
    });
    app.save_cred().await.context("cannot save login")?;

    Ok(Response::Success(()))
}

/// Sessions live in memory only, so there is never a saved login to resume.
pub fn auto_login() -> Response<bool> {
    Response::Success(false)
}

/// What the browser shows during new-device registration.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasscodeTicket {
    passcode: String,
    remaining_seconds: i64,
}

/// Each poll re-sends the Kakao credentials, and repeated unregistered-device logins can get an
/// account's sub-device login blocked. So the server allows only this many polls per passcode
/// (about 3.5 minutes at the 3 s interval the UI uses) and then requires a fresh passcode.
const MAX_REGISTER_POLLS: u32 = 70;

/// Step 1: ask Kakao for a passcode. The user types it into KakaoTalk on their phone.
pub async fn request_passcode(
    app: &Session,
    email: String,
    password: String,
    permanent: bool,
) -> anyhow::Result<Response<PasscodeTicket>> {
    let response = result_to_response(
        auth_api::generate_passcode(
            auth_client(app),
            AccountForm {
                email: &email,
                password: &password,
            },
            permanent,
        )
        .await,
    )
    .context("request_passcode request failed")?;

    Ok(match response {
        Response::Success(info) => {
            app.register_polls
                .store(MAX_REGISTER_POLLS, Ordering::Relaxed);

            Response::Success(PasscodeTicket {
                passcode: info.passcode,
                remaining_seconds: info.remaining_seconds,
            })
        }
        Response::Failure(status) => Response::Failure(status),
    })
}

/// Step 2: one check whether the user has approved on the phone. `Failure(-100)` = not yet.
pub async fn register_device(
    app: &Session,
    email: String,
    password: String,
) -> anyhow::Result<Response<()>> {
    if app
        .register_polls
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
            left.checked_sub(1)
        })
        .is_err()
    {
        return Err(anyhow!(
            "the passcode window has closed; request a new passcode to continue"
        ));
    }

    Ok(result_to_response(
        auth_api::poll_register_device(
            auth_client(app),
            AccountForm {
                email: &email,
                password: &password,
            },
        )
        .await,
    )
    .context("register_device request failed")?)
}

// ---- profile / friends ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    id: String,
    status_message: String,
    profile_url: String,
    background_url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeProfile {
    nickname: String,
    uuid: Option<String>,
    uuid_searchable: bool,
    email: String,
    email_verified: bool,
    pstn_number: String,
    profile: Profile,
}

pub async fn me_profile(app: &Session) -> anyhow::Result<MeProfile> {
    let token = access_token(app)?;
    let api = api_client(app, &token);

    let more = MoreSettings::request(api.clone())
        .await
        .context("more_settings api call failed")?;

    // Kakao now answers profile3/me.json with status -500. more_settings already carries the same
    // display fields, so treat me.json as optional and fall back instead of failing the whole call.
    let me = match APIMeProfile::request(api).await {
        Ok(me) => Some(me.profile),
        Err(err) => {
            eprintln!("kakao api: profile3/me.json failed ({err}); using more_settings instead");
            None
        }
    };

    let user_id = app.cred.read().as_ref().map_or(0, |cred| cred.user_id);

    Ok(match me {
        Some(me) => MeProfile {
            nickname: me.nickname,
            uuid: more.uuid,
            uuid_searchable: more.uuid_serachable,
            email: more.email_address,
            email_verified: more.email_verified,
            pstn_number: more.pstn_number,
            profile: Profile {
                id: me.user_id.to_string(),
                status_message: me.status_message,
                profile_url: me.profile_image_url,
                background_url: me.background_image_url,
            },
        },
        None => MeProfile {
            nickname: more.nickname,
            uuid: more.uuid,
            uuid_searchable: more.uuid_serachable,
            email: more.email_address,
            email_verified: more.email_verified,
            pstn_number: more.pstn_number,
            profile: Profile {
                id: user_id.to_string(),
                status_message: more.status_message,
                profile_url: more.profile_image_url,
                background_url: String::new(),
            },
        },
    })
}

pub async fn friend_profile(app: &Session, id: String) -> anyhow::Result<Profile> {
    let token = access_token(app)?;

    let res = FriendInfo::request(api_client(app, &token), id.parse().context("invalid id")?)
        .await
        .context("friend_info api call failed")?;

    Ok(Profile {
        id: res.profile.user_id.to_string(),
        status_message: res.profile.status_message,
        profile_url: res.profile.original_profile_image_url,
        background_url: res.profile.original_background_image_url,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListFriend {
    user_id: String,
    nickname: String,
    user_type: i32,
    user_category: i32,
    status_message: String,
    profile_image_url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FriendsUpdate {
    added: Vec<ListFriend>,
    removed_ids: Vec<String>,
}

pub async fn update_friends(
    app: &Session,
    friend_ids: Vec<String>,
) -> anyhow::Result<FriendsUpdate> {
    let token = access_token(app)?;

    let ids = friend_ids
        .into_iter()
        .map(|id| id.parse())
        .collect::<Result<Vec<u64>, _>>()
        .context("invalid friend ids")?;

    let res = FriendsDiff::request(api_client(app, &token), &ids)
        .await
        .context("diff api call failed")?;

    Ok(FriendsUpdate {
        added: res
            .added_friends
            .into_iter()
            .map(|friend| ListFriend {
                user_id: friend.user_id.to_string(),
                nickname: friend.nickname,
                user_type: friend.user_type,
                user_category: friend.user_category,
                status_message: friend.status_message,
                profile_image_url: friend.profile_image_url,
            })
            .collect(),
        removed_ids: res
            .deleted_ids
            .into_iter()
            .map(|id| id.to_string())
            .collect(),
    })
}
