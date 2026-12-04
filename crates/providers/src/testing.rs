//! A provider endpoint on this machine for tests: it answers requests with given responses in turn and keeps the
//! headers and bodies it was sent.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub struct Endpoint {
    pub base: String,
    pub bodies: Arc<Mutex<Vec<Value>>>,
    /// Each request's header lines, in lower case.
    pub heads: Arc<Mutex<Vec<String>>>,
}

/// Serves `responses` (status and JSON body) one per request, in order.
pub async fn endpoint(responses: Vec<(u16, Value)>) -> Endpoint {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let kept = bodies.clone();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let kept_heads = heads.clone();
    tokio::spawn(async move {
        for (status, reply) in responses {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            let head_end = loop {
                if let Some(i) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                match socket.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            };
            let head = String::from_utf8_lossy(&request[..head_end]).to_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            while request.len() < head_end + length {
                match socket.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let body = serde_json::from_slice(&request[head_end..head_end + length])
                .unwrap_or(Value::Null);
            kept.lock().unwrap().push(body);
            kept_heads.lock().unwrap().push(head);
            let text = reply.to_string();
            let answer = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
            let _ = socket.write_all(answer.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    Endpoint {
        base,
        bodies,
        heads,
    }
}
