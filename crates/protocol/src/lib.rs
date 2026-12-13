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

/// The port an MCP server's sign-in comes back to when it is done with an OAuth app of the person's own: such an
/// app is registered with that exact address, `http://127.0.0.1:<port>/callback` (or `localhost` in place of the
/// address, for a service that allows plain `http` only there). One fixed port, as most services match the
/// address whole.
pub const MCP_CALLBACK_PORT: u16 = 33418;
