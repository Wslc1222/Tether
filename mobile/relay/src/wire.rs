use axum::extract::ws::Utf8Bytes;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use uuid::Uuid;

#[derive(Deserialize)]
pub(crate) enum FrameType {
    #[serde(rename = "relay.ping")]
    Ping,
    #[serde(rename = "relay.forward")]
    Forward,
    #[serde(rename = "relay.broadcast")]
    Broadcast,
}

#[derive(Deserialize)]
pub(crate) struct Incoming<'a> {
    #[serde(rename = "type")]
    pub(crate) kind: FrameType,
    pub(crate) ts: Option<u64>,
    #[serde(borrow)]
    pub(crate) conn_id: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "present_raw")]
    pub(crate) conn_ids: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "present_raw")]
    pub(crate) payload: Option<&'a RawValue>,
}

// Keep JSON null distinct from a missing field so null cannot request a full broadcast.
fn present_raw<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(deserializer).map(Some)
}

#[derive(Serialize)]
#[serde(tag = "type")]
pub(crate) enum Outgoing<'a> {
    #[serde(rename = "relay.host_ready")]
    HostReady { host_id: &'a str },
    #[serde(rename = "relay.host_status")]
    HostStatus { host_id: &'a str, online: bool },
    #[serde(rename = "relay.client_connected")]
    ClientConnected { conn_id: Uuid },
    #[serde(rename = "relay.client_disconnected")]
    ClientDisconnected { conn_id: Uuid },
    #[serde(rename = "relay.pong")]
    Pong { ts: u64, relay_ts: u128 },
    #[serde(rename = "relay.forward")]
    Forward {
        #[serde(skip_serializing_if = "Option::is_none")]
        conn_id: Option<Uuid>,
        payload: &'a RawValue,
    },
}

impl Outgoing<'_> {
    pub(crate) fn text(self) -> Utf8Bytes {
        serde_json::to_string(&self)
            .expect("relay frame is JSON serializable")
            .into()
    }
}
