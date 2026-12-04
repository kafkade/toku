//! Book metadata from Open Library: edition lookup by ISBN or key, edition-level search, and
//! covers. Google Books is not used (deferred past the alpha).

mod error;
mod openlibrary;

pub use error::MetaError;
pub use openlibrary::{
    COVERS, Edition, EditionHit, IsbnLookup, IsbnMatch, MAX_AUTHOR_LOOKUPS, OPEN_LIBRARY,
    OpenLibrary, OpenLibraryBook, Pacer, SearchResult, USER_AGENT, cover_url, edition_key,
    fetch_by_isbn, fetch_cover, search_books,
};
