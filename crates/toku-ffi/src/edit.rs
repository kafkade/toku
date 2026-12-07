//! Editing a book from the apps (R-09): metadata and author list, general tags, and shelves.
//!
//! Each call is one atomic write that records the user as the source of what changed and, with
//! sync set up, emits the matching ops. Bad input returns `ERROR_INVALID_ARGUMENT` with a
//! user-facing message; a book that isn't in the library (or was deleted) `ERROR_NOT_FOUND`.

use std::ffi::c_char;
use std::panic::AssertUnwindSafe;

use serde::Serialize;
use toku_db::{BookEdit, Database};
use uuid::Uuid;

use crate::metadata::db_status;
use crate::{
    TokuDb, TokuStatus, clear_last_error, cstr_to_str, ffi_guard, lock, lookup, set_last_error,
    write_json,
};

#[derive(Serialize)]
struct EditResult {
    /// Fields that changed (`authors` for the author list).
    changed: Vec<String>,
}

#[derive(Serialize)]
struct SetResult {
    changed: bool,
}

fn book_id(id: *const c_char) -> Result<Uuid, TokuStatus> {
    let id = unsafe { cstr_to_str(id) }?;
    Uuid::parse_str(id).map_err(|_| {
        set_last_error("invalid book id");
        TokuStatus::ErrorInvalidArgument
    })
}

fn json_arg<T: serde::de::DeserializeOwned>(
    json: *const c_char,
    what: &str,
) -> Result<T, TokuStatus> {
    let json = unsafe { cstr_to_str(json) }?;
    serde_json::from_str(json).map_err(|e| {
        set_last_error(&format!("invalid {what}: {e}"));
        TokuStatus::ErrorInvalidArgument
    })
}

/// Run `f` on the handle's database and write its result as JSON.
fn with_db<T: Serialize>(
    db: *mut TokuDb,
    out_json: *mut *mut c_char,
    context: &str,
    f: impl FnOnce(&Database) -> Result<T, toku_db::DbError>,
) -> TokuStatus {
    if out_json.is_null() {
        set_last_error("null out_json pointer");
        return TokuStatus::ErrorNullPointer;
    }
    acquire_db!(db => handle);
    match f(handle) {
        Ok(value) => write_json(&value, out_json),
        Err(e) => db_status(e, context),
    }
}

/// Edit a book's metadata. `edit_json` names the fields to change: `title`, `subtitle`,
/// `authors` (the full list in order, each `{"name", "role"}`; role defaults to `author`),
/// `page_count`, `duration_minutes`, `format`, `pub_date`, `language`, `description`. A missing
/// field is left alone; `null` clears an optional field. Writes `{"changed": [<field>, …]}`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` and `edit_json` must be valid NUL-terminated UTF-8 strings.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_update_book(
    db: *mut TokuDb,
    id: *const c_char,
    edit_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let id = match book_id(id) {
            Ok(id) => id,
            Err(st) => return st,
        };
        let edit: BookEdit = match json_arg(edit_json, "book edit") {
            Ok(edit) => edit,
            Err(st) => return st,
        };
        with_db(db, out_json, "failed to edit book", |handle| {
            toku_db::update_book_metadata(handle, &id, &edit).map(|changed| EditResult { changed })
        })
    }))
}

/// Save an edit from the edit screen in one transaction. `request_json` is
/// `{"edit": {...}, "expected": {...}, "add_tags": [...], "remove_tags": [...],
/// "join_shelves": [...], "new_shelves": [...], "remove_shelves": [...]}`: `edit` as for
/// `toku_update_book`; `expected` the stored values the user saw for exactly the fields `edit`
/// changes; tag and shelf changes applied to the book's current ones (`join_shelves` are
/// existing shelves by exact name, `new_shelves` typed names). If the book changed since
/// (another device, through sync), nothing is written and `ERROR_CONFLICT` is returned with a
/// user-facing message. Writes `{"changed": [...], "tags_changed": bool,
/// "shelves_changed": bool}`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` and `request_json` must be valid NUL-terminated UTF-8 strings.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_edit_book(
    db: *mut TokuDb,
    id: *const c_char,
    request_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let id = match book_id(id) {
            Ok(id) => id,
            Err(st) => return st,
        };
        let request: toku_db::BookEditRequest = match json_arg(request_json, "edit request") {
            Ok(request) => request,
            Err(st) => return st,
        };
        with_db(db, out_json, "failed to save book", |handle| {
            toku_db::edit_book(handle, &id, &request)
        })
    }))
}

/// Set a book's general tags to `names_json` (a JSON array of names; letter case doesn't make a
/// tag different). Mood, pace, and content-warning tags are left alone. Writes
/// `{"changed": bool}`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` and `names_json` must be valid NUL-terminated UTF-8 strings.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_set_book_tags(
    db: *mut TokuDb,
    id: *const c_char,
    names_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let id = match book_id(id) {
            Ok(id) => id,
            Err(st) => return st,
        };
        let names: Vec<String> = match json_arg(names_json, "tag names") {
            Ok(names) => names,
            Err(st) => return st,
        };
        with_db(db, out_json, "failed to set tags", |handle| {
            toku_db::set_book_tags(handle, &id, &names).map(|changed| SetResult { changed })
        })
    }))
}

/// Set a book's shelves to `names_json` (a JSON array of shelf names). A name matching an
/// existing shelf except for letter case is that shelf; a new name makes a shelf; a smart shelf
/// is refused. Writes `{"changed": bool}`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` and `names_json` must be valid NUL-terminated UTF-8 strings.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_set_book_shelves(
    db: *mut TokuDb,
    id: *const c_char,
    names_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let id = match book_id(id) {
            Ok(id) => id,
            Err(st) => return st,
        };
        let names: Vec<String> = match json_arg(names_json, "shelf names") {
            Ok(names) => names,
            Err(st) => return st,
        };
        with_db(db, out_json, "failed to set shelves", |handle| {
            toku_db::set_book_shelves(handle, &id, &names).map(|changed| SetResult { changed })
        })
    }))
}

/// Make an empty shelf named `name` (trimmed; refused if a shelf has that name in any letter
/// case). Writes the shelf as `toku_list_shelves` lists it.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `name` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_create_shelf(
    db: *mut TokuDb,
    name: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let name = match unsafe { cstr_to_str(name) } {
            Ok(name) => name,
            Err(st) => return st,
        };
        with_db(db, out_json, "failed to create shelf", |handle| {
            let shelf = toku_db::create_shelf(handle, name)?;
            toku_db::list_shelves_with_counts(handle)?
                .into_iter()
                .find(|s| s.name == shelf.name)
                .ok_or_else(|| toku_db::DbError::NotFound(shelf.name))
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{register, toku_close, toku_free_string, toku_get_book_detail};
    use std::ffi::{CStr, CString};

    fn take(out: *mut c_char) -> serde_json::Value {
        assert!(!out.is_null());
        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap().to_string();
        unsafe { toku_free_string(out) };
        serde_json::from_str(&json).unwrap()
    }

    fn call(
        f: impl FnOnce(*mut *mut c_char) -> TokuStatus,
    ) -> Result<serde_json::Value, (i32, String)> {
        let mut out = std::ptr::null_mut();
        let status = f(&mut out);
        if matches!(status, TokuStatus::Ok) {
            Ok(take(out))
        } else {
            let p = unsafe { crate::toku_last_error() };
            let msg = if p.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
            };
            Err((status as i32, msg))
        }
    }

    fn library() -> (*mut TokuDb, String) {
        let db = Database::open_in_memory().unwrap();
        let id = toku_db::add_book_full(
            &db,
            &toku_db::NewBook {
                title: "Dune".to_string(),
                authors: vec!["Frank Herbert".to_string()],
                ..Default::default()
            },
        )
        .unwrap()
        .book_id
        .to_string();
        (register(db), id)
    }

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    #[test]
    fn a_book_is_edited_and_its_tags_and_shelves_set() {
        let (db, id) = library();
        let id_c = c(&id);
        let edit = c(
            r#"{"title":"Dune (Deluxe)","subtitle":null,"page_count":896,
                "authors":[{"name":"Frank Herbert"},{"name":"John Schoenherr","role":"illustrator"}]}"#,
        );
        let out =
            call(|o| unsafe { toku_update_book(db, id_c.as_ptr(), edit.as_ptr(), o) }).unwrap();
        assert_eq!(
            out["changed"],
            serde_json::json!(["title", "page_count", "authors"])
        );

        let tags = c(r#"["classic", "desert"]"#);
        let out =
            call(|o| unsafe { toku_set_book_tags(db, id_c.as_ptr(), tags.as_ptr(), o) }).unwrap();
        assert_eq!(out["changed"], true);

        let shelf = c(" Favorites ");
        let out = call(|o| unsafe { toku_create_shelf(db, shelf.as_ptr(), o) }).unwrap();
        assert_eq!(out["name"], "Favorites");
        let shelves = c(r#"["favorites"]"#);
        let out =
            call(|o| unsafe { toku_set_book_shelves(db, id_c.as_ptr(), shelves.as_ptr(), o) })
                .unwrap();
        assert_eq!(out["changed"], true);

        let detail = call(|o| unsafe { toku_get_book_detail(db, id_c.as_ptr(), o) }).unwrap();
        assert_eq!(detail["title"], "Dune (Deluxe)");
        assert_eq!(detail["contributors"].as_array().unwrap().len(), 2);
        assert_eq!(detail["tags"].as_array().unwrap().len(), 2);
        assert_eq!(detail["shelves"], serde_json::json!(["Favorites"]));
        unsafe { toku_close(db) };
    }

    #[test]
    fn a_save_is_checked_against_what_the_user_saw() {
        let (db, id) = library();
        let id_c = c(&id);
        let stale = c(r#"{"edit":{"title":"Mine"},"expected":{"title":"Not Dune"}}"#);
        let (status, msg) =
            call(|o| unsafe { toku_edit_book(db, id_c.as_ptr(), stale.as_ptr(), o) }).unwrap_err();
        assert_eq!(status, TokuStatus::ErrorConflict as i32);
        assert!(msg.contains("changed on another device"), "{msg}");

        let ok = c(r#"{"edit":{"title":"Mine"},"expected":{"title":"Dune"},
                       "add_tags":["classic"],"new_shelves":["Favorites"]}"#);
        let out = call(|o| unsafe { toku_edit_book(db, id_c.as_ptr(), ok.as_ptr(), o) }).unwrap();
        assert_eq!(
            out,
            serde_json::json!({"changed": ["title"], "tags_changed": true, "shelves_changed": true})
        );
        unsafe { toku_close(db) };
    }

    #[test]
    fn bad_input_and_missing_books_map_to_statuses() {
        let (db, id) = library();
        let id_c = c(&id);
        for (edit, expected) in [
            (r#"{"title":""}"#, "A book needs a title."),
            (r#"{"rating":4}"#, "invalid book edit"),
            ("not json", "invalid book edit"),
        ] {
            let edit = c(edit);
            let (status, msg) =
                call(|o| unsafe { toku_update_book(db, id_c.as_ptr(), edit.as_ptr(), o) })
                    .unwrap_err();
            assert_eq!(status, TokuStatus::ErrorInvalidArgument as i32);
            assert!(msg.starts_with(expected), "{msg}");
        }
        let dup = c("favorites");
        call(|o| unsafe { toku_create_shelf(db, c("Favorites").as_ptr(), o) }).unwrap();
        let (status, _) = call(|o| unsafe { toku_create_shelf(db, dup.as_ptr(), o) }).unwrap_err();
        assert_eq!(status, TokuStatus::ErrorInvalidArgument as i32);

        let missing = c(&Uuid::now_v7().to_string());
        let edit = c(r#"{"title":"X"}"#);
        let (status, _) =
            call(|o| unsafe { toku_update_book(db, missing.as_ptr(), edit.as_ptr(), o) })
                .unwrap_err();
        assert_eq!(status, TokuStatus::ErrorNotFound as i32);
        let bad_id = c("nope");
        let (status, _) =
            call(|o| unsafe { toku_set_book_tags(db, bad_id.as_ptr(), c("[]").as_ptr(), o) })
                .unwrap_err();
        assert_eq!(status, TokuStatus::ErrorInvalidArgument as i32);
        let status =
            unsafe { toku_update_book(db, id_c.as_ptr(), edit.as_ptr(), std::ptr::null_mut()) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));
        unsafe { toku_close(db) };
        let (status, _) =
            call(|o| unsafe { toku_update_book(db, id_c.as_ptr(), edit.as_ptr(), o) }).unwrap_err();
        assert_eq!(status, TokuStatus::ErrorClosed as i32);
    }
}
