mod backup;
mod csv_export;
mod error;
mod json_export;
mod markdown_export;
pub mod restore;

pub use backup::{
    BackupSummary, export_backup, export_backup_with_kdf, import_backup, read_backup_manifest,
};
pub use csv_export::export_csv;
pub use error::ExportError;
pub use json_export::export_json;
pub use markdown_export::export_markdown;

use serde::{Deserialize, Serialize};

/// Full library export with metadata envelope.
#[derive(Debug, Serialize, Deserialize)]
pub struct LibraryExport {
    pub version: String,
    pub exported_at: String,
    pub book_count: usize,
    pub books: Vec<BookExport>,
}

/// A single book with all related data flattened for export.
#[derive(Debug, Serialize, Deserialize)]
pub struct BookExport {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub authors: Vec<AuthorExport>,
    pub isbn_13: Option<String>,
    pub isbn_10: Option<String>,
    pub page_count: Option<i32>,
    pub pub_date: Option<String>,
    pub language: Option<String>,
    pub format: String,
    pub status: String,
    pub rating: Option<i32>,
    pub shelves: Vec<String>,
    pub tags: Vec<String>,
    pub cover_hash: Option<String>,
    #[serde(default)]
    pub publisher: Option<String>,
    /// Times read, as another app recorded it (Goodreads' Read Count).
    #[serde(default)]
    pub read_count: Option<i32>,
    /// When the book was added to the library (its Date Added).
    pub created_at: String,
    pub updated_at: String,
}

/// An author/contributor entry for export.
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthorExport {
    pub name: String,
    pub role: String,
}

use toku_db::{BookRepository, Database};

/// Build a full `LibraryExport` from the database.
pub fn build_library_export(db: &Database) -> Result<LibraryExport, ExportError> {
    let repo = BookRepository::new(db);
    let books = repo.list_books()?;

    let mut book_exports = Vec::with_capacity(books.len());
    for book in &books {
        let authors_raw = repo.get_book_authors(&book.id)?;
        let authors: Vec<AuthorExport> = authors_raw
            .into_iter()
            .map(|(a, ba)| AuthorExport {
                name: a.name,
                role: ba.role.as_str().to_string(),
            })
            .collect();

        let shelves: Vec<String> = repo
            .get_book_shelves(&book.id)?
            .into_iter()
            .map(|s| s.name)
            .collect();

        let tags: Vec<String> = repo
            .get_book_tags(&book.id)?
            .into_iter()
            .map(|t| t.name)
            .collect();

        let isbns = repo.get_book_isbns(&book.id)?;
        let isbn_13 = isbns.iter().find(|i| i.len() == 13).cloned();
        let isbn_10 = isbns.iter().find(|i| i.len() == 10).cloned();

        book_exports.push(BookExport {
            id: book.id.to_string(),
            title: book.title.clone(),
            subtitle: book.subtitle.clone(),
            description: book.description.clone(),
            authors,
            isbn_13,
            isbn_10,
            page_count: book.page_count,
            pub_date: book.pub_date.clone(),
            language: book.language.clone(),
            format: book.format.as_str().to_string(),
            status: book.status.as_str().to_string(),
            rating: book.rating,
            shelves,
            tags,
            cover_hash: book.cover_hash.clone(),
            publisher: book.publisher.clone(),
            read_count: book.read_count,
            created_at: book.created_at.to_rfc3339(),
            updated_at: book.updated_at.to_rfc3339(),
        });
    }

    Ok(LibraryExport {
        version: "1".to_string(),
        exported_at: chrono::Utc::now().to_rfc3339(),
        book_count: book_exports.len(),
        books: book_exports,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use toku_core::Book;

    /// The open exports carry what a Goodreads import keeps (#293, FR-016): publisher, read
    /// count, and date added.
    #[test]
    fn json_and_csv_include_publisher_read_count_and_date_added() {
        let db = Database::open_in_memory().unwrap();
        let mut book = Book::new("Dune");
        book.publisher = Some("Ace".into());
        book.read_count = Some(2);
        book.created_at = DateTime::parse_from_rfc3339("2022-06-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        BookRepository::new(&db).create_book(&book).unwrap();
        BookRepository::new(&db)
            .create_book(&Book::new("Plain"))
            .unwrap();

        let mut json = Vec::new();
        export_json(&db, &mut json).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
        let dune = json["books"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["title"] == "Dune")
            .unwrap();
        assert_eq!(dune["publisher"], "Ace");
        assert_eq!(dune["read_count"], 2);
        assert_eq!(dune["created_at"], "2022-06-15T12:00:00+00:00");

        let mut csv_out = Vec::new();
        export_csv(&db, &mut csv_out).unwrap();
        let mut rdr = csv::Reader::from_reader(csv_out.as_slice());
        let headers = rdr.headers().unwrap().clone();
        let col = |name: &str| headers.iter().position(|h| h == name).unwrap();
        let rows: Vec<csv::StringRecord> = rdr.records().map(Result::unwrap).collect();
        let dune = rows.iter().find(|r| &r[col("title")] == "Dune").unwrap();
        assert_eq!(&dune[col("publisher")], "Ace");
        assert_eq!(&dune[col("read_count")], "2");
        assert_eq!(&dune[col("date_added")], "2022-06-15T12:00:00+00:00");
        let plain = rows.iter().find(|r| &r[col("title")] == "Plain").unwrap();
        assert_eq!(
            (&plain[col("publisher")], &plain[col("read_count")]),
            ("", "")
        );
    }
}
