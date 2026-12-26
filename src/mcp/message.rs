//! JSON-RPC messages.

use crate::gojson;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol is spoken in several versions: see [`super::VERSIONS`].
pub mod code {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const HEADER_MISMATCH: i64 = -32020;
    pub const UNSUPPORTED_VERSION: i64 = -32022;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Id {
    Number(i64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<ErrorData>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ErrorData {
    Resource { uri: String },
    Versions { supported: &'static [&'static str], requested: String },
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(code::METHOD_NOT_FOUND, format!("method not found: {method:?}"))
    }

    /// The status of an answer that is only this error. Older versions have it in a stream.
    pub fn status(&self) -> StatusCode {
        if self.code == code::METHOD_NOT_FOUND { StatusCode::NOT_FOUND } else { StatusCode::BAD_REQUEST }
    }
}

/// A call if it has an id, otherwise a notification.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: Option<Id>,
    pub method: String,
    pub params: Option<Value>,
}

impl Message {
    pub fn param(&self, name: &str) -> Option<&Value> {
        self.params.as_ref()?.get(name)
    }
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    jsonrpc: String,
    id: Option<Value>,
    #[serde(default)]
    method: String,
    params: Option<Value>,
}

/// Reads one message or a batch of them, and tells which it was. Answers of the client are left
/// out: this server asks nothing.
pub fn parse(body: &[u8]) -> Result<(Vec<Message>, bool), String> {
    let invalid = |err: serde_json::Error| format!("unmarshaling jsonrpc message: {err}");
    let is_batch = body.trim_ascii_start().starts_with(b"[");
    let mut values = serde_json::Deserializer::from_slice(body).into_iter::<Value>();
    let value = values.next().ok_or("unmarshaling jsonrpc message: EOF")?.map_err(invalid)?;
    let raw: Vec<Raw> = if is_batch { serde_json::from_value(value) } else { serde_json::from_value(value).map(|raw| vec![raw]) }.map_err(invalid)?;
    if raw.is_empty() {
        return Err("empty batch".to_owned());
    }
    let messages = raw.into_iter().map(|raw| {
        if raw.jsonrpc != "2.0" {
            return Err(format!("invalid message version tag {:?}; expected \"2.0\"", raw.jsonrpc));
        }
        let id = match raw.id {
            None => None,
            Some(Value::String(id)) => Some(Id::Text(id)),
            Some(Value::Number(id)) => id.as_i64().or_else(|| id.as_f64().map(|id| id as i64)).map(Id::Number),
            Some(id) => return Err(format!("invalid ID: {id}")),
        };
        Ok(Message { id, method: raw.method, params: raw.params })
    });
    let messages = messages.filter(|message| !matches!(message, Ok(message) if message.method.is_empty()));
    Ok((messages.collect::<Result<_, _>>()?, is_batch))
}

#[derive(Serialize)]
struct Answer<'a, T> {
    jsonrpc: &'static str,
    id: &'a Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'a T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a RpcError>,
}

pub fn result<T: Serialize>(id: &Id, result: &T) -> Vec<u8> {
    encode(&Answer { jsonrpc: "2.0", id, result: Some(result), error: None })
}

pub fn error(id: &Id, error: &RpcError) -> Vec<u8> {
    encode(&Answer::<()> { jsonrpc: "2.0", id, result: None, error: Some(error) })
}

pub fn notification<T: Serialize>(method: &str, params: &T) -> Vec<u8> {
    #[derive(Serialize)]
    struct Notification<'a, T> {
        jsonrpc: &'static str,
        method: &'a str,
        params: &'a T,
    }
    encode(&Notification { jsonrpc: "2.0", method, params })
}

fn encode<T: Serialize>(message: &T) -> Vec<u8> {
    gojson::to_vec(message).unwrap_or_else(|err| {
        tracing::error!("mcp: encoding an answer: {err}");
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_read() {
        let (messages, is_batch) = parse(br#" {"jsonrpc":"2.0","id":1.5,"method":"a","params":{"x":[]}} junk"#).unwrap();
        assert!(!is_batch);
        assert_eq!(messages, [Message { id: Some(Id::Number(1)), method: "a".into(), params: Some(serde_json::json!({"x": []})) }]);
        let batch = br#"[{"jsonrpc":"2.0","id":"q","method":"a"},{"jsonrpc":"2.0","method":"b","id":null},{"jsonrpc":"2.0","id":2,"result":{}}]"#;
        let (messages, is_batch) = parse(batch).unwrap();
        let ids: Vec<_> = messages.into_iter().map(|message| message.id).collect();
        assert_eq!((ids, is_batch), (vec![Some(Id::Text("q".into())), None], true));
        for (body, want) in [
            ("[]", "empty batch"),
            ("{}", "invalid message version tag \"\"; expected \"2.0\""),
            (r#"{"jsonrpc":"2.0","id":true,"method":"a"}"#, "invalid ID: true"),
            (" ", "unmarshaling jsonrpc message: EOF"),
        ] {
            assert_eq!(parse(body.as_bytes()).unwrap_err(), want);
        }
        assert!(parse(b"{").is_err() && parse(b"5").is_err());
    }
}
