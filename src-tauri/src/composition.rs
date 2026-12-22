//! Joins the adapters to the use cases.

use query_pass_application::connections::Connections;
use query_pass_infrastructure::{
    keyring::Keyring,
    mysql::MySql,
    sqlite::{OpenError, Storage, data_dir},
    ssh::SshTunnels,
};

pub struct Services {
    pub connections: Connections<Storage, Keyring, MySql<SshTunnels>, SshTunnels>,
}

impl Services {
    pub fn open() -> Result<Self, OpenError> {
        let store = Storage::open(&data_dir()?)?;
        let tunnels = SshTunnels::default();
        Ok(Self {
            connections: Connections {
                store,
                secrets: Keyring,
                rights: MySql::new(tunnels.clone()),
                tunnels,
            },
        })
    }

    /// Nothing may keep running after the app.
    pub fn close(&self) {
        self.connections.tunnels.close_all();
    }
}
