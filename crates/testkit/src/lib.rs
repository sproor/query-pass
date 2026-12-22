//! Disposable MySQL servers for tests.
//!
//! Every server has its own directory in `/tmp`, its own port on `127.0.0.1` and sample data. The
//! machine's own MySQL is never touched.

pub mod fixtures;
mod server;

pub use server::{MySql, TestkitError};
