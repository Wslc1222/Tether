use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncWrite, AsyncWriteExt};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum Id {
    Number(i64),
    String(String),
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Frame {
    Request {
        id: Id,
        method: String,
        #[serde(default)]
        params: Value,
    },
    Response {
        id: Id,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<Error>,
    },
    Event {
        event: String,
        #[serde(default)]
        params: Value,
    },
}

impl Frame {
    pub(crate) fn event(event: &str, params: Value) -> Self {
        Self::Event {
            event: event.into(),
            params,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Error {
    pub code: String,
    pub message: String,
}

impl Error {
    pub(crate) fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

pub(crate) async fn write(writer: &mut (impl AsyncWrite + Unpin), frame: &Frame) -> io::Result<()> {
    let mut data = serde_json::to_vec(frame)?;
    data.push(b'\n');
    writer.write_all(&data).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn ndjson_round_trips_all_host_frame_types_and_id_variants() {
        let frames = [
            json!({"id":-17,"method":"core.list_sessions","params":{}}),
            json!({"id":"req","ok":false,"error":{"code":"not_found","message":"未找到"}}),
            json!({"id":7,"ok":true,"result":{"ok":true}}),
            json!({"event":"core.session_event","params":{"text":"第一行\n第二行"}}),
        ];
        let mut written = Vec::new();
        for value in &frames {
            let frame = serde_json::from_value(value.clone()).unwrap();
            write(&mut written, &frame).await.unwrap();
        }
        let read: Vec<Value> = std::str::from_utf8(&written)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(read, frames);
        assert!(serde_json::from_value::<Frame>(json!({
            "id": 1, "method": "core.list_sessions", "event": "host.shutdown"
        }))
        .is_err());
    }
}
