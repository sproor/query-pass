use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{Reply, Request, VERSION, WireError};

/// A line that is longer than its limit. Its rest is skipped and the next one is read again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooLong;

/// Cuts a stream of bytes into lines without ever keeping more than the limit.
#[derive(Debug)]
pub struct Lines {
    limit: usize,
    kept: Vec<u8>,
    is_skipping: bool,
}

impl Lines {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            kept: Vec::new(),
            is_skipping: false,
        }
    }

    /// Takes the next bytes and returns the lines that end in them, without their line breaks.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Vec<u8>, TooLong>> {
        let mut lines = Vec::new();
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            let (text, is_end) = match piece.strip_suffix(b"\n") {
                Some(text) => (text, true),
                None => (piece, false),
            };
            if self.is_skipping {
                self.is_skipping = !is_end;
                continue;
            }
            if self.kept.len() + text.len() > self.limit {
                self.kept = Vec::new();
                self.is_skipping = !is_end;
                lines.push(Err(TooLong));
                continue;
            }
            self.kept.extend_from_slice(text);
            if is_end {
                lines.push(Ok(std::mem::take(&mut self.kept)));
            }
        }
        lines
    }
}

/// One line with its line break. JSON never holds a real line break.
pub fn encode(message: &impl Serialize) -> Result<Vec<u8>, serde_json::Error> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    Ok(line)
}

/// A line that is not a message, with its id if there is one, so that the reply finds its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Broken {
    pub id: Option<u64>,
    pub reason: WireError,
}

pub fn read_request(line: &[u8]) -> Result<Request, Broken> {
    read(line)
}

pub fn read_reply(line: &[u8]) -> Result<Reply, Broken> {
    read(line)
}

fn read<T: DeserializeOwned>(line: &[u8]) -> Result<T, Broken> {
    /// What every version must keep.
    #[derive(Deserialize)]
    struct Head {
        version: Option<Value>,
        id: Option<u64>,
    }

    let head = serde_json::from_slice::<Head>(line).map_err(|_| Broken {
        id: None,
        reason: WireError::Unreadable,
    })?;
    let broken = |reason| Broken {
        id: head.id,
        reason,
    };
    // Looked at first: a message of another version may have another form.
    match head.version {
        Some(version) if version == VERSION => {}
        Some(_) => return Err(broken(WireError::Version)),
        None => return Err(broken(WireError::Unreadable)),
    }
    // The text of the error can hold parts of the message, so it goes nowhere.
    serde_json::from_slice(line).map_err(|_| broken(WireError::Unreadable))
}
