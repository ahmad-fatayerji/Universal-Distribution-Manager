//! Wording and JSON shapes that several commands share. The names of the JSON
//! fields are a contract with scripts.

use serde_json::{Value, json};
use udm_api::{DateKind, DateLabel, Relationship, VersionLabel};

use crate::find;

fn date_kind(kind: DateKind) -> &'static str {
    match kind {
        DateKind::Released => "released",
        DateKind::Shared => "shared",
        DateKind::FirstSeen => "firstSeen",
        DateKind::Installed => "installed",
        DateKind::Scanned => "scanned",
    }
}

fn date_json(date: DateLabel) -> Value {
    json!({ "kind": date_kind(date.kind), "date": date.date.iso() })
}

pub fn label_json(label: &VersionLabel) -> Value {
    json!({ "build": label.build.to_string(), "title": label.title, "date": date_json(label.date) })
}

/// `1.4.2 [9f3a...], Released: December 28, 2026`
pub fn label_text(label: &VersionLabel) -> String {
    format!("{} [{}], {}", label.title(), find::short(label.build), label.date)
}

/// How the second compares with the first, never guessed.
pub fn relationship(relationship: Relationship) -> (&'static str, &'static str) {
    match relationship {
        Relationship::Same => ("same", "the same content"),
        Relationship::Newer(_) => ("newer", "newer"),
        Relationship::Older(_) => ("older", "older"),
        Relationship::Alternative => ("alternative", "an alternative build"),
        Relationship::Divergent => ("different", "a different line of versions"),
        Relationship::Unknown => ("unknown", "in an unknown order"),
    }
}

/// Lines of a table with columns as wide as their widest entry.
pub fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|column| rows.iter().filter_map(|row| row.get(column)).map(|cell| cell.chars().count()).max().unwrap_or(0))
        .collect();
    let mut text = String::new();
    for row in rows {
        let line: Vec<String> = row.iter().zip(&widths).map(|(cell, width)| format!("{cell:<width$}")).collect();
        text.push_str(line.join("  ").trim_end());
        text.push('\n');
    }
    text
}
