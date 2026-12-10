use serde::{Deserialize, Serialize};

/// Asks the talk server for an upload slot (SHIP). The reply says which media server to connect to.
#[derive(Debug, Clone, Serialize)]
pub struct Request<'a> {
    #[serde(rename = "c")]
    pub channel_id: i64,

    /// Chat type of the message the upload becomes (2 photo, 3 video, 5 audio, 18 file).
    #[serde(rename = "t")]
    pub chat_type: i32,

    #[serde(rename = "s")]
    pub size: i64,

    /// Extra fields some servers expect; omitted when None.
    #[serde(rename = "cs", skip_serializing_if = "Option::is_none")]
    pub checksum: Option<&'a str>,

    #[serde(rename = "e", skip_serializing_if = "Option::is_none")]
    pub extension: Option<&'a str>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Response {
    /// Upload key; goes into the media POST and the attachment.
    #[serde(rename = "k")]
    pub key: String,

    #[serde(rename = "vh")]
    pub vhost: String,

    #[serde(rename = "vh6", default)]
    pub vhost6: Option<String>,

    #[serde(rename = "p")]
    pub port: i32,
}
