use std::{fs, path::PathBuf};

use query_pass_application::connections::{
    Access, Listed, Overview, SaveError, SaveRequest, overview,
};
use query_pass_domain::{
    profile::{ConnectionSettings, Environment, ProfileId, Secret, Tls},
    schema::Catalog,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use super::{CommandError, ErrorKind};
use crate::{composition::Services, tray};

/// The settings of a connection, as the form shows them. The password only goes to Rust, in an
/// argument of its own, and never comes back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionForm {
    /// Empty for a new connection.
    pub id: String,
    pub name: String,
    pub environment: Environment,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub tunnel: Option<String>,
    pub tls: TlsForm,
    pub available_to_agents: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum TlsForm {
    Off,
    Required,
    #[serde(rename_all = "camelCase")]
    RequiredWithCa {
        ca_file: PathBuf,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub settings: ConnectionForm,
    /// `None` if the server was never reached.
    pub rights: Option<RightsView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RightsView {
    server_version: String,
    server_is_read_only: bool,
    tables: Vec<TableView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TableView {
    database: String,
    name: String,
    is_view: bool,
    definition_is_hidden: bool,
    read: &'static str,
    change: &'static str,
}

#[tauri::command]
pub async fn list_connections(
    services: State<'_, Services>,
) -> Result<Vec<ConnectionView>, CommandError> {
    let listed = services.connections.list().await;
    let listed = listed.map_err(CommandError::other)?;
    Ok(listed.into_iter().map(ConnectionView::from).collect())
}

/// What the user has allowed was for the connection as it was.
fn forget_permits(app: &AppHandle, services: &Services, id: &ProfileId) {
    if services.desk.forget_connection(id) {
        tray::refresh(app);
    }
}

#[tauri::command]
pub async fn save_connection(
    app: AppHandle,
    services: State<'_, Services>,
    settings: ConnectionForm,
    password: Option<String>,
    without_check: bool,
) -> Result<(), CommandError> {
    let mut settings = ConnectionSettings::from(settings);
    if settings.id.0.is_empty() {
        settings.id = new_id()?;
    }
    let id = settings.id.clone();
    let request = SaveRequest {
        settings,
        password: password.map(Secret::new),
        without_check,
    };
    services.connections.save(request).await?;
    forget_permits(&app, &services, &id);
    Ok(())
}

#[tauri::command]
pub async fn check_connection(
    services: State<'_, Services>,
    id: String,
) -> Result<RightsView, CommandError> {
    let catalog = services.connections.check(&ProfileId(id)).await;
    Ok(catalog.map_err(CommandError::other)?.into())
}

#[tauri::command]
pub async fn delete_connection(
    app: AppHandle,
    services: State<'_, Services>,
    id: String,
) -> Result<(), CommandError> {
    let id = ProfileId(id);
    let deleted = services.connections.delete(&id).await;
    deleted.map_err(CommandError::other)?;
    forget_permits(&app, &services, &id);
    Ok(())
}

#[tauri::command]
pub async fn reorder_connections(
    services: State<'_, Services>,
    order: Vec<String>,
) -> Result<(), CommandError> {
    let order: Vec<_> = order.into_iter().map(ProfileId).collect();
    let reordered = services.connections.reorder(&order).await;
    reordered.map_err(CommandError::other)
}

fn new_id() -> Result<ProfileId, CommandError> {
    let id = fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(CommandError::other)?;
    Ok(ProfileId(id.trim().to_owned()))
}

impl From<SaveError> for CommandError {
    fn from(error: SaveError) -> Self {
        let kind = match error {
            SaveError::CheckFailed(_) => ErrorKind::CheckFailed,
            _ => ErrorKind::Other,
        };
        Self {
            kind,
            message: error.to_string(),
        }
    }
}

impl From<ConnectionForm> for ConnectionSettings {
    fn from(form: ConnectionForm) -> Self {
        Self {
            id: ProfileId(form.id),
            name: form.name.trim().to_owned(),
            environment: form.environment,
            host: form.host.trim().to_owned(),
            port: form.port,
            user: form.user,
            tunnel: form.tunnel.map(|tunnel| tunnel.trim().to_owned()),
            tls: match form.tls {
                TlsForm::Off => Tls::Off,
                TlsForm::Required => Tls::Required,
                TlsForm::RequiredWithCa { ca_file } => Tls::RequiredWithCa(ca_file),
            },
            available_to_agents: form.available_to_agents,
        }
    }
}

impl From<ConnectionSettings> for ConnectionForm {
    fn from(settings: ConnectionSettings) -> Self {
        Self {
            id: settings.id.0,
            name: settings.name,
            environment: settings.environment,
            host: settings.host,
            port: settings.port,
            user: settings.user,
            tunnel: settings.tunnel,
            tls: match settings.tls {
                Tls::Off => TlsForm::Off,
                Tls::Required => TlsForm::Required,
                Tls::RequiredWithCa(ca_file) => TlsForm::RequiredWithCa { ca_file },
            },
            available_to_agents: settings.available_to_agents,
        }
    }
}

impl From<Listed> for ConnectionView {
    fn from(listed: Listed) -> Self {
        Self {
            settings: ConnectionSettings::from(listed.connection).into(),
            rights: listed.catalog.map(RightsView::from),
        }
    }
}

impl From<Catalog> for RightsView {
    fn from(catalog: Catalog) -> Self {
        let Overview {
            server_version,
            server_is_read_only,
            tables,
        } = overview(&catalog);
        let access = |access| match access {
            Access::No => "no",
            Access::Partly => "partly",
            Access::Yes => "yes",
        };
        let tables = tables.into_iter().map(|table| TableView {
            database: table.database,
            name: table.name,
            is_view: table.is_view,
            definition_is_hidden: table.definition_is_hidden,
            read: access(table.read),
            change: access(table.change),
        });
        Self {
            server_version,
            server_is_read_only,
            tables: tables.collect(),
        }
    }
}
