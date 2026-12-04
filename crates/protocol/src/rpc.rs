//! JSON-RPC 2.0 messages, one per line.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Error object of a failed request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
    pub fn parse_error(detail: impl Into<String>) -> Self {
        Self::new(-32700, "Parse error").with_data(json!({ "details": detail.into() }))
    }
    pub fn invalid_request(detail: impl Into<String>) -> Self {
        Self::new(-32600, "Invalid request").with_data(json!({ "details": detail.into() }))
    }
    pub fn method_not_found(method: &str) -> Self {
        Self::new(-32601, format!("Method not found: {method}"))
    }
    pub fn invalid_params(detail: impl Into<String>) -> Self {
        Self::new(-32602, "Invalid params").with_data(json!({ "details": detail.into() }))
    }
    pub fn internal(detail: impl Into<String>) -> Self {
        Self::new(-32603, "Internal error").with_data(json!({ "details": detail.into() }))
    }
    /// ACP's code for "authentication required". `data.reason` tells a rejected provider key apart from a
    /// missing login, which the bare code cannot.
    pub fn auth_required(reason: &str, detail: impl Into<String>) -> Self {
        Self::new(-32000, "Authentication required")
            .with_data(json!({ "reason": reason, "details": detail.into() }))
    }
    pub fn resource_not_found(detail: impl Into<String>) -> Self {
        Self::new(-32002, "Resource not found").with_data(json!({ "details": detail.into() }))
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)?;
        if let Some(d) = &self.data {
            write!(f, ": {d}")?;
        }
        Ok(())
    }
}

impl std::error::Error for RpcError {}

/// A parsed incoming line.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Response {
        id: Value,
        result: Result<Value, RpcError>,
    },
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Option<Value>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<RpcError>,
}

impl Message {
    /// Parses one line. A line that is JSON but not a JSON-RPC message is an invalid request.
    pub fn parse(line: &str) -> Result<Message, RpcError> {
        let raw: Raw =
            serde_json::from_str(line).map_err(|e| RpcError::parse_error(e.to_string()))?;
        let params = raw.params.unwrap_or(Value::Null);
        match (raw.id, raw.method) {
            (Some(id), Some(method)) => Ok(Message::Request { id, method, params }),
            (None, Some(method)) => Ok(Message::Notification { method, params }),
            (Some(id), None) => {
                let result = match (raw.result, raw.error) {
                    (_, Some(err)) => Err(err),
                    (Some(v), None) => Ok(v),
                    (None, None) => Ok(Value::Null),
                };
                Ok(Message::Response { id, result })
            }
            (None, None) => Err(RpcError::invalid_request("neither id nor method")),
        }
    }

    pub fn to_line(&self) -> String {
        let v = match self {
            Message::Request { id, method, params } => {
                json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
            }
            Message::Notification { method, params } => {
                json!({ "jsonrpc": "2.0", "method": method, "params": params })
            }
            Message::Response { id, result: Ok(v) } => {
                json!({ "jsonrpc": "2.0", "id": id, "result": v })
            }
            Message::Response { id, result: Err(e) } => {
                json!({ "jsonrpc": "2.0", "id": id, "error": e })
            }
        };
        v.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_messages() {
        let r = Message::parse(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
            .unwrap();
        assert!(matches!(r, Message::Request { .. }));
        let n = Message::parse(
            r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"a"}}"#,
        )
        .unwrap();
        assert!(matches!(n, Message::Notification { .. }));
        let e = Message::parse(r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32601,"message":"x"}}"#)
            .unwrap();
        assert!(matches!(e, Message::Response { result: Err(_), .. }));
        assert!(Message::parse("not json").is_err());
        assert!(Message::parse("{}").is_err());
    }

    #[test]
    fn round_trips_a_response() {
        let m = Message::Response {
            id: json!(3),
            result: Ok(json!({"stopReason":"end_turn"})),
        };
        assert_eq!(Message::parse(&m.to_line()).unwrap(), m);
    }
}
