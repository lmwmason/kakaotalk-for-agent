pub mod account;
pub mod agent;
pub mod auth;
pub mod client;
pub mod config;
pub mod credential;
pub mod friend;
pub mod profile;

use std::ops::Deref;

use reqwest::RequestBuilder;
use serde::{de::DeserializeOwned, Deserialize};
use thiserror::Error;

#[derive(Debug, Error)]
#[error(transparent)]
#[non_exhaustive]
pub enum RequestError {
    Reqwest(#[from] reqwest::Error),
    Json(#[from] serde_json::Error),
    Url(#[from] url::ParseError),
}

pub type RequestResult<T> = Result<T, RequestError>;

#[derive(Debug, Error)]
pub enum ApiError {
    #[error(transparent)]
    Request(RequestError),

    #[error("api responded with error. status: {0}")]
    Status(i32),
}

impl<T: Into<RequestError>> From<T> for ApiError {
    fn from(value: T) -> Self {
        Self::Request(value.into())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub(crate) async fn read_response(request: RequestBuilder) -> ApiResult<impl Deref<Target = [u8]>> {
    #[derive(Debug, Clone, Copy, Deserialize)]
    struct ApiStatus {
        pub status: i32,
    }

    let response = request.send().await?;
    let http_status = response.status();
    let data = response.bytes().await?;

    match serde_json::from_slice::<ApiStatus>(&data) {
        Ok(ApiStatus { status: 0 }) => Ok(data),
        Ok(ApiStatus { status }) => Err(ApiError::Status(status)),
        Err(err) => {
            // Diagnostic for server logs: Kakao answered with something that is not the JSON we expect.
            eprintln!(
                "kakao api: unparseable response (HTTP {http_status}, {} bytes): {:?}",
                data.len(),
                String::from_utf8_lossy(&data[..data.len().min(120)])
            );

            Err(err.into())
        }
    }
}

pub(crate) async fn read_structured_response<T: DeserializeOwned>(
    request: RequestBuilder,
) -> ApiResult<T> {
    let data = read_response(request).await?;

    serde_json::from_slice(&data).map_err(|err| {
        // Diagnostic for server logs: the reply had status 0 but not the fields we expect.
        // Only key names are logged; values may be secrets (access tokens).
        let keys: Vec<String> = serde_json::from_slice::<serde_json::Value>(&data)
            .ok()
            .and_then(|value| value.as_object().map(|map| map.keys().cloned().collect()))
            .unwrap_or_default();
        eprintln!("kakao api: unexpected response shape: {err}; reply has keys {keys:?}");

        err.into()
    })
}
