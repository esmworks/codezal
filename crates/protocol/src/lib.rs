//! Wire types for the Agent Client Protocol (ACP) v1 and the JSON-RPC 2.0 framing it runs on.
//!
//! The types cover what Codezal sends and reads. Everything else stays `serde_json::Value`, so messages
//! from newer peers with fields or variants this crate does not know still parse.

pub mod acp;
pub mod rpc;

pub use acp::*;
pub use rpc::*;

/// Protocol version spoken on the wire.
pub const PROTOCOL_VERSION: u32 = 1;
