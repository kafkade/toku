//! Editing a book (R-09): its metadata, author list, general tags, and shelves.
//!
//! Every edit is one atomic write. Each field the edit changes is recorded as the user's
//! (`user` provenance with the override flag), which importers and lookups never overwrite:
//! they skip books already in the library. With sync set up, the edit emits a Book Update with
//! the changed fields, author link Create/Delete ops, and tag and shelf membership ops.

use chrono::Utc;
use serde::{Deserialize, Deserializer};
use toku_core::{Author, BookFormat, ContributorRole, EntityType, OpType, Shelf, TagType};
use uuid::Uuid;

use crate::add_book::{clean, upsert_provenance};
use crate::reading::SavepointGuard;
use crate::{BookRepository, Database, DbError, SyncRepository};

/// A field present in the edit (`Some`), possibly as `null` to clear it (`Some(None)`).
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// Changes to a book's metadata. A missing field is left as it is; for optional fields, `null`
/// (or an empty string) clears it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BookEdit {
    pub title: Option<String>,
    #[serde(deserialize_with = "present")]
    pub subtitle: Option<Option<String>>,
    /// The full author list in order, replacing the current one.
    pub authors: Option<Vec<ContributorEdit>>,
    #[serde(deserialize_with = "present")]
    pub page_count: Option<Option<i32>>,
    #[serde(deserialize_with = "present")]
    pub duration_minutes: Option<Option<i32>>,
    /// `physical`, `ebook`, or `audiobook`.
    pub format: Option<String>,
    #[serde(deserialize_with = "present")]
    pub pub_date: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    pub language: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    pub description: Option<Option<String>>,
}

/// One entry of a book's author list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContributorEdit {
    pub name: String,
    /// `author` (default), `editor`, `translator`, `illustrator`, or `narrator`.
    #[serde(default)]
    pub role: Option<String>,
}

fn invalid(message: impl Into<String>) -> DbError {
    DbError::InvalidInput(message.into())
}

/// A trimmed optional text field: `None` when cleared or blank.
fn text(value: &Option<String>) -> Option<String> {
    clean(value)
}

fn positive(value: Option<i32>, message: &str) -> Result<Option<i32>, DbError> {
    match value {
        Some(n) if n <= 0 => Err(invalid(message)),
        other => Ok(other),
    }
}

/// Apply `edit` to the book. Returns the names of the fields that changed (`authors` for the
/// author list), empty when the edit matched the book as it is.
pub fn update_book_metadata(
    db: &Database,
    book_id: &Uuid,
    edit: &BookEdit,
) -> Result<Vec<String>, DbError> {
    let repo = BookRepository::new(db);
    let book = live_book(&repo, book_id)?;

    // Validate everything before writing anything.
    let mut fields: Vec<(&'static str, serde_json::Value)> = Vec::new();
    if let Some(title) = &edit.title {
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid("A book needs a title."));
        }
        if title != book.title {
            fields.push(("title", title.into()));
        }
    }
    let mut text_field =
        |name: &'static str, new: &Option<Option<String>>, old: &Option<String>| {
            if let Some(new) = new {
                let new = text(new);
                if new != *old {
                    fields.push((name, new.into()));
                }
            }
        };
    text_field("subtitle", &edit.subtitle, &book.subtitle);
    text_field("pub_date", &edit.pub_date, &book.pub_date);
    text_field("language", &edit.language, &book.language);
    text_field("description", &edit.description, &book.description);
    if let Some(pages) = edit.page_count {
        let pages = positive(pages, "The page count must be more than 0.")?;
        if pages != book.page_count {
            fields.push(("page_count", pages.into()));
        }
    }
    if let Some(minutes) = edit.duration_minutes {
        let minutes = positive(minutes, "The length must be more than 0 minutes.")?;
        if minutes != book.duration_minutes {
            fields.push(("duration_minutes", minutes.into()));
        }
    }
    if let Some(format) = &edit.format {
        let format = format
            .trim()
            .parse::<BookFormat>()
            .map_err(|_| invalid(format!("\"{}\" isn't a book format.", format.trim())))?;
        if format != book.format {
            fields.push(("format", format.as_str().into()));
        }
    }
    let authors = edit.authors.as_deref().map(contributors).transpose()?;

    let guard = SavepointGuard::begin(&db.conn)?;
    let now = Utc::now().to_rfc3339();
    let mut changed: Vec<String> = Vec::new();
    for (field, value) in &fields {
        // `field` comes from the fixed list above.
        db.conn.execute(
            &format!("UPDATE books SET {field} = ?1, updated_at = ?2 WHERE id = ?3"),
            rusqlite::params![json_to_sql(value), now, book_id.to_string()],
        )?;
        upsert_provenance(db, book_id, field, "user", &now, true)?;
        changed.push(field.to_string());
    }
    if !fields.is_empty() {
        let update: serde_json::Map<String, serde_json::Value> = fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        SyncRepository::new(db).emit_local_op(
            EntityType::Book,
            *book_id,
            OpType::Update,
            Some(serde_json::Value::Object(update)),
        )?;
    }
    if let Some(authors) = authors
        && replace_authors(&repo, book_id, &authors)?
    {
        upsert_provenance(db, book_id, "authors", "user", &now, true)?;
        db.conn.execute(
            "UPDATE books SET updated_at = ?1 WHERE id = ?2",
            rusqlite::params![now, book_id.to_string()],
        )?;
        changed.push("authors".to_string());
    }
    if !changed.is_empty() {
        repo.update_search_text(book_id)?;
    }
    guard.release()?;
    Ok(changed)
}

fn json_to_sql(value: &serde_json::Value) -> rusqlite::types::Value {
    match value {
        serde_json::Value::Null => rusqlite::types::Value::Null,
        serde_json::Value::Number(n) => n.as_i64().map_or(
            rusqlite::types::Value::Null,
            rusqlite::types::Value::Integer,
        ),
        serde_json::Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        other => rusqlite::types::Value::Text(other.to_string()),
    }
}

fn live_book(repo: &BookRepository, book_id: &Uuid) -> Result<toku_core::Book, DbError> {
    repo.get_book(book_id).map_err(|e| match e {
        DbError::NotFound(_) | DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
            DbError::NotFound("This book isn't in your library.".to_string())
        }
        e => e,
    })
}

/// The cleaned author list: trimmed, blank names dropped, each name and role once.
fn contributors(list: &[ContributorEdit]) -> Result<Vec<(String, ContributorRole)>, DbError> {
    let mut out: Vec<(String, ContributorRole)> = Vec::new();
    for entry in list {
        let name = entry.name.trim();
        if name.is_empty() {
            continue;
        }
        let role = match entry.role.as_deref().map(str::trim) {
            None | Some("") => ContributorRole::Author,
            Some(role) => role
                .parse::<ContributorRole>()
                .map_err(|_| invalid(format!("\"{role}\" isn't a contributor role.")))?,
        };
        if !out.iter().any(|(n, r)| n == name && *r == role) {
            out.push((name.to_string(), role));
        }
    }
    Ok(out)
}

/// Make the book's author list `authors`, in order. Returns whether it changed.
fn replace_authors(
    repo: &BookRepository,
    book_id: &Uuid,
    authors: &[(String, ContributorRole)],
) -> Result<bool, DbError> {
    let current: Vec<(String, ContributorRole)> = repo
        .get_book_authors(book_id)?
        .into_iter()
        .map(|(author, link)| (author.name, link.role))
        .collect();
    if current == authors {
        return Ok(false);
    }
    for (name, role) in &current {
        if !authors.contains(&(name.clone(), *role)) {
            repo.remove_book_author(book_id, name, *role)?;
        }
    }
    for (position, (name, role)) in authors.iter().enumerate() {
        repo.add_book_author(&Author::new(name.as_str()), book_id, *role, position as i32)?;
    }
    Ok(true)
}

/// Make the book's general tags exactly `names` (case-insensitive, like tags themselves: a name
/// differing only in case keeps the existing tag). Mood, pace, and content-warning tags are
/// left alone. Returns whether anything changed.
pub fn set_book_tags(db: &Database, book_id: &Uuid, names: &[String]) -> Result<bool, DbError> {
    let repo = BookRepository::new(db);
    live_book(&repo, book_id)?;
    let mut wanted: Vec<&str> = Vec::new();
    for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        if !wanted.iter().any(|w| w.eq_ignore_ascii_case(name)) {
            wanted.push(name);
        }
    }
    let guard = SavepointGuard::begin(&db.conn)?;
    let current = repo.get_book_tags_by_type(book_id, TagType::General)?;
    let mut changed = false;
    for tag in &current {
        if !wanted.iter().any(|w| w.eq_ignore_ascii_case(&tag.name)) {
            repo.remove_tag_from_book(book_id, &tag.name)?;
            changed = true;
        }
    }
    for name in wanted {
        if !current.iter().any(|t| t.name.eq_ignore_ascii_case(name)) {
            repo.add_tag_to_book(book_id, name)?;
            changed = true;
        }
    }
    guard.release()?;
    Ok(changed)
}

/// Make the book's (regular) shelves exactly `names`. A name matching an existing shelf except
/// for letter case is that shelf; a new name makes a shelf. Smart shelves can't be chosen:
/// books join them by their rules. Returns whether anything changed.
pub fn set_book_shelves(db: &Database, book_id: &Uuid, names: &[String]) -> Result<bool, DbError> {
    let repo = BookRepository::new(db);
    live_book(&repo, book_id)?;
    let shelves = repo.list_shelves()?;
    let mut wanted: Vec<String> = Vec::new();
    for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        let existing = shelves.iter().find(|s| s.name.eq_ignore_ascii_case(name));
        if let Some(shelf) = existing.filter(|s| s.is_smart) {
            return Err(invalid(format!(
                "\"{}\" is a smart shelf: books join it by its rules.",
                shelf.name
            )));
        }
        let name = existing.map_or(name.to_string(), |s| s.name.clone());
        if !wanted.contains(&name) {
            wanted.push(name);
        }
    }
    let guard = SavepointGuard::begin(&db.conn)?;
    let current: Vec<Shelf> = repo
        .get_book_shelves(book_id)?
        .into_iter()
        .filter(|s| !s.is_smart)
        .collect();
    let mut changed = false;
    for shelf in &current {
        if !wanted.contains(&shelf.name) {
            repo.remove_book_from_shelf(book_id, &shelf.name)?;
            changed = true;
        }
    }
    for name in &wanted {
        if !current.iter().any(|s| &s.name == name) {
            repo.add_book_to_shelf(book_id, name)?;
            changed = true;
        }
    }
    guard.release()?;
    Ok(changed)
}

/// Make an empty regular shelf. The name is trimmed and must not match an existing shelf, in
/// any letter case.
pub fn create_shelf(db: &Database, name: &str) -> Result<Shelf, DbError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("A shelf needs a name."));
    }
    let repo = BookRepository::new(db);
    if let Some(existing) = repo
        .list_shelves()?
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
    {
        return Err(invalid(format!(
            "You already have a shelf named \"{}\".",
            existing.name
        )));
    }
    repo.create_shelf(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewBook, add_book_full};

    fn db() -> Database {
        Database::open_in_memory().unwrap()
    }

    fn dune(db: &Database) -> Uuid {
        add_book_full(
            db,
            &NewBook {
                title: "Dune".to_string(),
                authors: vec!["Frank Herbert".to_string()],
                page_count: Some(412),
                language: Some("en".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .book_id
    }

    fn edit(json: serde_json::Value) -> BookEdit {
        serde_json::from_value(json).unwrap()
    }

    fn provenance(db: &Database, id: &Uuid, field: &str) -> Option<(String, bool)> {
        db.conn
            .query_row(
                "SELECT source, is_user_override FROM metadata_provenance
                 WHERE book_id = ?1 AND field_name = ?2",
                [id.to_string(), field.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    }

    #[test]
    fn changed_fields_are_saved_as_the_users_and_others_are_left_alone() {
        let db = db();
        let id = dune(&db);
        let changed = update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({
                "title": "  Dune (Deluxe)  ",
                "subtitle": "Book One",
                "page_count": 412,
                "language": null,
                "format": "ebook",
                "authors": [
                    {"name": "Frank Herbert"},
                    {"name": "Brian Herbert", "role": "editor"},
                ],
            })),
        )
        .unwrap();
        assert_eq!(
            changed,
            ["title", "subtitle", "language", "format", "authors"],
            "the unchanged page count isn't listed"
        );
        let repo = BookRepository::new(&db);
        let book = repo.get_book(&id).unwrap();
        assert_eq!(book.title, "Dune (Deluxe)");
        assert_eq!(book.subtitle.as_deref(), Some("Book One"));
        assert_eq!(book.language, None);
        assert_eq!(book.format, BookFormat::Ebook);
        let authors: Vec<(String, ContributorRole)> = repo
            .get_book_authors(&id)
            .unwrap()
            .into_iter()
            .map(|(a, l)| (a.name, l.role))
            .collect();
        assert_eq!(
            authors,
            [
                ("Frank Herbert".to_string(), ContributorRole::Author),
                ("Brian Herbert".to_string(), ContributorRole::Editor)
            ]
        );
        for field in ["title", "subtitle", "language", "format", "authors"] {
            assert_eq!(
                provenance(&db, &id, field),
                Some(("user".to_string(), true)),
                "{field}"
            );
        }
        assert_eq!(
            provenance(&db, &id, "page_count"),
            Some(("user".to_string(), false))
        );
        let search: String = db
            .conn
            .query_row("SELECT search_text FROM books", [], |r| r.get(0))
            .unwrap();
        assert!(
            search.contains("Deluxe") && search.contains("Brian Herbert"),
            "{search}"
        );

        // The same edit again changes nothing.
        let again = update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({"title": "Dune (Deluxe)", "language": ""})),
        )
        .unwrap();
        assert!(again.is_empty());
    }

    #[test]
    fn removing_an_author_and_reordering_the_rest() {
        let db = db();
        let id = dune(&db);
        update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({"authors": [{"name": "A"}, {"name": "B"}, {"name": "C"}]})),
        )
        .unwrap();
        update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({"authors": [{"name": "C"}, {"name": "A"}, {"name": " "}]})),
        )
        .unwrap();
        let names: Vec<String> = BookRepository::new(&db)
            .get_book_authors(&id)
            .unwrap()
            .into_iter()
            .map(|(a, _)| a.name)
            .collect();
        assert_eq!(names, ["C", "A"]);
    }

    #[test]
    fn bad_edits_write_nothing() {
        let db = db();
        let id = dune(&db);
        for bad in [
            serde_json::json!({"title": " "}),
            serde_json::json!({"page_count": 0}),
            serde_json::json!({"duration_minutes": -5}),
            serde_json::json!({"format": "scroll"}),
            serde_json::json!({"subtitle": "Ok", "authors": [{"name": "X", "role": "muse"}]}),
        ] {
            let err = update_book_metadata(&db, &id, &edit(bad.clone())).unwrap_err();
            assert!(matches!(err, DbError::InvalidInput(_)), "{bad}: {err}");
        }
        assert!(serde_json::from_value::<BookEdit>(serde_json::json!({"rating": 5})).is_err());
        let book = BookRepository::new(&db).get_book(&id).unwrap();
        assert_eq!(book.subtitle, None);
        assert_eq!(provenance(&db, &id, "subtitle"), None);

        BookRepository::new(&db).delete_book(&id).unwrap();
        let gone = update_book_metadata(&db, &id, &edit(serde_json::json!({"title": "X"})));
        assert!(matches!(gone, Err(DbError::NotFound(_))));
    }

    #[test]
    fn tags_are_set_ignoring_case_and_typed_tags_stay() {
        let db = db();
        let id = dune(&db);
        let repo = BookRepository::new(&db);
        repo.add_tag_to_book(&id, "SciFi").unwrap();
        repo.add_tag_to_book(&id, "desert").unwrap();
        repo.add_typed_tag_to_book(&id, "dark", TagType::Mood)
            .unwrap();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(set_book_tags(&db, &id, &names(&["scifi", "classic", " ", "Classic"])).unwrap());
        let mut tags: Vec<(String, TagType)> = repo
            .get_book_tags(&id)
            .unwrap()
            .into_iter()
            .map(|t| (t.name, t.tag_type))
            .collect();
        tags.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            tags,
            [
                ("SciFi".to_string(), TagType::General),
                ("classic".to_string(), TagType::General),
                ("dark".to_string(), TagType::Mood),
            ]
        );
        assert!(!set_book_tags(&db, &id, &names(&["CLASSIC", "scifi"])).unwrap());
    }

    #[test]
    fn shelves_are_set_and_smart_shelves_refused() {
        let db = db();
        let id = dune(&db);
        create_shelf(&db, "Favorites").unwrap();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(set_book_shelves(&db, &id, &names(&["favorites", "Later"])).unwrap());
        let shelves: Vec<String> = BookRepository::new(&db)
            .get_book_shelves(&id)
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(shelves, ["Favorites", "Later"]);
        assert!(set_book_shelves(&db, &id, &names(&["Later"])).unwrap());
        assert_eq!(
            BookRepository::new(&db)
                .get_book_shelves(&id)
                .unwrap()
                .len(),
            1
        );

        BookRepository::new(&db)
            .create_smart_shelf(
                "Long",
                &toku_core::SmartFilter::parse("pages:>400").unwrap(),
            )
            .unwrap();
        let err = set_book_shelves(&db, &id, &names(&["long"])).unwrap_err();
        assert!(matches!(err, DbError::InvalidInput(_)));
        assert!(matches!(
            create_shelf(&db, "FAVORITES"),
            Err(DbError::InvalidInput(_))
        ));
        assert!(matches!(
            create_shelf(&db, "  "),
            Err(DbError::InvalidInput(_))
        ));
        assert_eq!(create_shelf(&db, " Next ").unwrap().name, "Next");
    }

    #[test]
    fn edits_emit_sync_ops_for_the_book_its_authors_tags_and_shelves() {
        let db = db();
        let sync = SyncRepository::new(&db);
        sync.get_or_create_device("test").unwrap();
        let id = dune(&db);
        let before = sync.count_unpushed_ops().unwrap() as usize;
        update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({
                "title": "Dune (Deluxe)",
                "authors": [{"name": "Brian Herbert"}],
            })),
        )
        .unwrap();
        set_book_tags(&db, &id, &["classic".to_string()]).unwrap();
        set_book_shelves(&db, &id, &["Favorites".to_string()]).unwrap();
        let ops: Vec<(String, OpType)> = sync
            .get_unpushed_ops()
            .unwrap()
            .into_iter()
            .skip(before)
            .map(|o| (o.entity_type.as_str().to_string(), o.op_type))
            .collect();
        let has = |kind: &str, op: OpType| ops.iter().any(|(k, o)| k == kind && *o == op);
        assert!(has("book", OpType::Update));
        assert!(has("book_author", OpType::Delete), "Frank Herbert removed");
        assert!(has("book_author", OpType::Create));
        assert!(has("tag", OpType::Create));
        assert!(has("shelf", OpType::Create));
        assert!(has("shelf_book", OpType::Create));
        let update = sync
            .get_unpushed_ops()
            .unwrap()
            .into_iter()
            .find(|o| o.entity_type == EntityType::Book && o.op_type == OpType::Update)
            .unwrap();
        let fields = update.fields.unwrap();
        assert_eq!(fields["title"], "Dune (Deluxe)");
        assert!(fields.get("_base").is_some());
    }
}
