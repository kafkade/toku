use std::collections::HashMap;

use chrono::Utc;
use rusqlite::params;
use uuid::Uuid;

use crate::ImportError;

/// The outcome of processing a single row.
#[derive(Debug, Clone, serde::Serialize)]
pub enum RowOutcome {
    Imported,
    Skipped,
    Updated,
    Error(String),
}

/// Progress event emitted for each row during import.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ImportEvent {
    pub row: usize,
    pub total: usize,
    pub title: String,
    pub author: String,
    pub status: String,
    pub outcome: RowOutcome,
}

/// Trait for observing import progress. Implement this to receive per-row
/// events during an import (e.g. to drive a progress bar).
pub trait ImportObserver {
    fn on_event(&mut self, event: &ImportEvent) -> Result<(), ImportError>;

    /// Polled before counting rows, before every row, and right before commit.
    /// Returning `true` stops the import with [`ImportError::Cancelled`] and
    /// rolls back everything it wrote.
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// Return [`ImportError::Cancelled`] if the observer asked to stop.
pub(crate) fn check_cancelled(
    observer: &Option<&mut dyn ImportObserver>,
) -> Result<(), ImportError> {
    match observer {
        Some(o) if o.is_cancelled() => Err(ImportError::Cancelled),
        _ => Ok(()),
    }
}

/// A short summary of a skipped or imported row, kept for the final report.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RowSummary {
    pub title: String,
    pub author: String,
    pub status: String,
}

pub const MAX_REPORT_SAMPLES: usize = 20;

/// Summary report of an import operation.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ImportReport {
    pub total_rows: usize,
    pub imported: usize,
    pub skipped: usize,
    /// Rows recognized by ISBN as a book already in the library that had no Goodreads id: the
    /// import records the row's id on that book, so later imports recognize it by id. Counted in
    /// `skipped`, or in `updated` when the row also filled in details the book was missing.
    pub linked: usize,
    /// Rows for books already in the library that gained details they were missing (a
    /// Goodreads re-import fills in read dates and the like without changing existing values).
    pub updated: usize,
    pub errors: usize,
    pub error_details: Vec<String>,
    pub import_id: Option<String>,
    /// Bounded sample of imported books (capped at 20).
    pub imported_samples: Vec<RowSummary>,
    /// Bounded sample of skipped (duplicate) books (capped at 20).
    pub skipped_samples: Vec<RowSummary>,
    /// Bounded sample of updated books (capped at 20).
    pub updated_samples: Vec<RowSummary>,
    /// Counts of imported books by reading status.
    pub status_counts: HashMap<String, usize>,
    /// Warnings about data that could not be imported (e.g. reviews skipped).
    pub warnings: Vec<String>,
}

impl ImportReport {
    /// Count a row for a book already in the library: updated when it gained something,
    /// skipped otherwise.
    pub(crate) fn matched(
        &mut self,
        gained: bool,
        title: &str,
        author: &str,
        status: &str,
    ) -> RowOutcome {
        if !gained {
            self.skip(title, author, status);
            return RowOutcome::Skipped;
        }
        self.updated += 1;
        if self.updated_samples.len() < MAX_REPORT_SAMPLES {
            self.updated_samples.push(RowSummary {
                title: title.to_string(),
                author: author.to_string(),
                status: status.to_string(),
            });
        }
        RowOutcome::Updated
    }

    /// Count a row for a book already in the library (and sample it).
    pub(crate) fn skip(&mut self, title: &str, author: &str, status: &str) {
        self.skipped += 1;
        if self.skipped_samples.len() < MAX_REPORT_SAMPLES {
            self.skipped_samples.push(RowSummary {
                title: title.to_string(),
                author: author.to_string(),
                status: status.to_string(),
            });
        }
    }
}

impl std::fmt::Display for ImportReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Import summary:")?;
        writeln!(f, "  Total rows:  {}", self.total_rows)?;
        writeln!(f, "  Imported:    {}", self.imported)?;
        writeln!(
            f,
            "  Updated:     {} (missing details added to books already in the library)",
            self.updated
        )?;
        writeln!(f, "  Skipped:     {} (already in library)", self.skipped)?;
        if self.linked > 0 {
            writeln!(
                f,
                "  Recognized:  {} of those by ISBN (Goodreads id recorded)",
                self.linked
            )?;
        }
        writeln!(f, "  Errors:      {}", self.errors)?;
        if !self.error_details.is_empty() {
            writeln!(f, "  Error details:")?;
            for (i, e) in self.error_details.iter().enumerate().take(10) {
                writeln!(f, "    {}: {e}", i + 1)?;
            }
            if self.error_details.len() > 10 {
                writeln!(f, "    ... and {} more", self.error_details.len() - 10)?;
            }
        }
        if !self.warnings.is_empty() {
            writeln!(f, "  Warnings:    {}", self.warnings.len())?;
            for w in self.warnings.iter().take(5) {
                writeln!(f, "    • {w}")?;
            }
            if self.warnings.len() > 5 {
                writeln!(f, "    ... and {} more", self.warnings.len() - 5)?;
            }
        }
        Ok(())
    }
}

/// Emit a progress event to the observer (if present).
pub fn emit_event(
    observer: &mut Option<&mut dyn ImportObserver>,
    row: usize,
    total: usize,
    title: &str,
    author: &str,
    status: &str,
    outcome: RowOutcome,
) -> Result<(), ImportError> {
    if let Some(obs) = observer {
        obs.on_event(&ImportEvent {
            row,
            total,
            title: title.to_string(),
            author: author.to_string(),
            status: status.to_string(),
            outcome,
        })?;
    }
    Ok(())
}

/// Count the number of data rows in a CSV file (excludes the header).
pub fn count_csv_rows(csv_path: &std::path::Path) -> Result<usize, ImportError> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_path(csv_path)?;
    Ok(rdr.records().count())
}

/// Record provenance for a field on a book.
pub fn set_provenance(
    conn: &rusqlite::Connection,
    book_id: &Uuid,
    field: &str,
    source: &str,
) -> Result<(), ImportError> {
    conn.execute(
        "INSERT OR IGNORE INTO metadata_provenance (book_id, field_name, source, source_date)
         VALUES (?1, ?2, ?3, ?4)",
        params![book_id.to_string(), field, source, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// A stable id for a row an import adds to a book (a read, review, or note), derived from the
/// book's id, the kind of row, and an optional discriminator such as a date (research R4 in
/// `specs/001-lossless-goodreads-import`). A re-import computes the same id, so it recognizes
/// the row even after the reader edits or deletes it. Version-8 (custom) UUID over SHA-256.
pub fn goodreads_child_id(book_id: &Uuid, kind: &str, discriminator: Option<&str>) -> Uuid {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"toku-goodreads:");
    hasher.update(book_id.as_bytes());
    hasher.update(b":");
    hasher.update(kind.as_bytes());
    if let Some(d) = discriminator {
        hasher.update(b":");
        hasher.update(d.as_bytes());
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goodreads_child_ids_are_stable_and_distinct() {
        let book = Uuid::now_v7();
        let other = Uuid::now_v7();
        let read = goodreads_child_id(&book, "read", Some("2024-03-15"));
        assert_eq!(read, goodreads_child_id(&book, "read", Some("2024-03-15")));
        assert_ne!(read, goodreads_child_id(&book, "read", Some("2024-03-16")));
        assert_ne!(read, goodreads_child_id(&other, "read", Some("2024-03-15")));
        assert_ne!(
            goodreads_child_id(&book, "note", None),
            goodreads_child_id(&book, "review", None)
        );
        assert_eq!(read.get_version_num(), 8);
        assert_eq!(read.get_variant(), uuid::Variant::RFC4122);
    }
}
