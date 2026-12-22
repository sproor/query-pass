//! Messages exchanged by the app and `query-pass-mcp`: one JSON text per line on a Unix socket.
//!
//! There is no message for approving a query or for switching masking off, and there must never
//! be one: agents can write to this socket.

mod codec;
mod message;
mod path;

pub use codec::{Broken, Lines, TooLong, encode, read_reply, read_request};
pub use message::{Call, Environment, Reply, ReplyBody, Request, RequestBody, WireError};
pub use path::{NoRuntimeDir, quit_mark, socket_path};

/// Both programs come in one package, so they have the same version. After an update the old one
/// can still run, with the old rules.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The longest line the app reads.
pub const MAX_REQUEST: usize = 1024 * 1024;
/// The longest line the MCP binary reads. An answer holds up to 1 MiB of values, and a character
/// can take up to seven bytes after it was written as JSON twice.
pub const MAX_REPLY: usize = 16 * 1024 * 1024;
