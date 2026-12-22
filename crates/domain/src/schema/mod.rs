//! The remembered structure of a server and the meaning of table names in it.

mod catalog;
mod resolve;

pub use catalog::{Catalog, Column, Database, Holds, ServerInfo, Table, TableNames, View};
pub use resolve::{Resolved, resolve};
