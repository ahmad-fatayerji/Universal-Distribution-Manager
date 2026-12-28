//! Typed repositories: methods on [`crate::Database`], one topic per module.

pub(crate) mod builds;
pub(crate) mod checkpoints;
pub(crate) mod collections;
pub(crate) mod devices;
pub(crate) mod groups;
pub(crate) mod jobs;
pub(crate) mod peers;
pub(crate) mod releases;
pub(crate) mod relink;
pub(crate) mod settings;
pub(crate) mod sharing;
pub(crate) mod versions;

use rusqlite::types::Type;
use rusqlite::{Connection, Params, Row};
use serde::Serialize;
use serde::de::DeserializeOwned;
use udm_core::{Error, Result};

use crate::db::sql;

/// Runs a cached statement and collects its rows.
pub(crate) fn rows<T>(
    connection: &Connection,
    query: &str,
    params: impl Params,
    map: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut statement = connection.prepare_cached(query).map_err(sql)?;
    let found = statement.query_map(params, map).map_err(sql)?;
    found.collect::<rusqlite::Result<_>>().map_err(sql)
}

/// The first row of a cached statement, if there is one.
pub(crate) fn optional<T>(
    connection: &Connection,
    query: &str,
    params: impl Params,
    map: impl FnOnce(&Row) -> rusqlite::Result<T>,
) -> Result<Option<T>> {
    let mut statement = connection.prepare_cached(query).map_err(sql)?;
    let mut found = statement.query(params).map_err(sql)?;
    match found.next().map_err(sql)? {
        Some(row) => map(row).map(Some).map_err(sql),
        None => Ok(None),
    }
}

/// Runs a cached statement that returns nothing; gives the number of rows changed.
pub(crate) fn execute(connection: &Connection, query: &str, params: impl Params) -> Result<usize> {
    connection.prepare_cached(query).map_err(sql)?.execute(params).map_err(sql)
}

pub(crate) fn to_json(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::internal(format!("could not encode: {e}")))
}

fn invalid(column: usize, kind: Type, cause: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, kind, Box::new(cause))
}

/// A JSON column.
pub(crate) fn json<T: DeserializeOwned>(row: &Row, column: usize) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).map_err(|e| invalid(column, Type::Text, e))
}

pub(crate) fn optional_json<T: DeserializeOwned>(row: &Row, column: usize) -> rusqlite::Result<Option<T>> {
    let text: Option<String> = row.get(column)?;
    text.map(|t| serde_json::from_str(&t).map_err(|e| invalid(column, Type::Text, e))).transpose()
}

/// A 32-byte hash or device key.
pub(crate) fn bytes32(row: &Row, column: usize) -> rusqlite::Result<[u8; 32]> {
    row.get(column)
}

/// A 16-byte identifier, wrapped by `make`.
pub(crate) fn id<T>(row: &Row, column: usize, make: fn(uuid::Uuid) -> T) -> rusqlite::Result<T> {
    Ok(make(uuid::Uuid::from_bytes(row.get(column)?)))
}

#[cfg(test)]
mod tests;
