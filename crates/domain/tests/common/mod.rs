//! Short ways to describe servers and connections.

#![allow(dead_code, reason = "every test file uses its own part")]
#![allow(clippy::unwrap_used, reason = "helpers of tests")]

use query_pass_domain::{
    profile::{Connection, ConnectionSettings, Environment, Profile, ProfileId, Tls},
    schema::{Catalog, Column, Database, ServerInfo, Table, TableNames, View},
    statement::Right,
};

pub fn catalog(databases: Vec<Database>) -> Catalog {
    Catalog {
        table_names: TableNames::CaseSensitive,
        read_only: false,
        server: ServerInfo::default(),
        databases,
    }
}

pub fn database(name: &str, tables: Vec<Table>) -> Database {
    Database {
        name: name.to_owned(),
        rights: [].into(),
        tables,
    }
}

/// A table whose columns can be read.
pub fn table(name: &str, columns: &str) -> Table {
    Table {
        name: name.to_owned(),
        view: None,
        rights: [].into(),
        has_hidden_columns: false,
        columns: columns
            .split_whitespace()
            .map(|column| Column {
                name: column.to_owned(),
                invisible: false,
                generated: None,
                data_type: "varchar(100)".to_owned(),
                rights: [Right::Select].into(),
                ..Column::default()
            })
            .collect(),
    }
}

pub fn view(name: &str, columns: &str, definition: Option<&str>) -> Table {
    Table {
        view: Some(View {
            definition: definition.map(str::to_owned),
        }),
        ..table(name, columns)
    }
}

/// The same table, also with every right to change it.
pub fn writable(mut table: Table) -> Table {
    table.rights = [Right::Delete, Right::Drop, Right::Alter, Right::Index].into();
    for column in &mut table.columns {
        column.rights = [Right::Select, Right::Insert, Right::Update].into();
    }
    table
}

pub fn settings(name: &str, environment: Environment) -> ConnectionSettings {
    ConnectionSettings {
        id: ProfileId(name.to_owned()),
        name: name.to_owned(),
        environment,
        host: match environment {
            Environment::Prod => "db.example.com".to_owned(),
            Environment::Local => "127.0.0.1".to_owned(),
        },
        port: 3306,
        user: "app_user".to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: true,
    }
}

pub fn profile(name: &str, environment: Environment, catalog: Catalog) -> Profile {
    Profile {
        connection: Connection::new(settings(name, environment)).unwrap(),
        catalog,
    }
}

pub fn read_only(mut profile: Profile) -> Profile {
    profile.catalog.read_only = true;
    profile
}
