//! Tunnels through the `ssh` client of the system, so the user's keys, agent, `known_hosts` and
//! configuration keep working.

mod command;
mod manager;
mod processes;
mod tunnel;

pub use manager::SshTunnels;

#[cfg(test)]
mod tests;
