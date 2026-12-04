//! Book metadata from Open Library: edition lookup by ISBN or key, edition-level search, and
//! covers. Google Books is not used (deferred past the alpha).

mod backoff;
mod covers;
mod error;
mod openlibrary;
mod pacer;

pub use backoff::{PauseScope, ProviderBackoff, parse_retry_after};
pub use covers::{
    CoverKey, CoverOutcome, CoverSize, MAX_COVER_BYTES, MAX_COVER_PIXELS, validate_image,
};
pub use error::MetaError;
pub use openlibrary::{
    COVERS, Edition, EditionHit, IsbnLookup, IsbnMatch, MAX_AUTHOR_LOOKUPS, OPEN_LIBRARY,
    OpenLibrary, OpenLibraryBook, SearchResult, USER_AGENT, cover_url, edition_key, fetch_by_isbn,
    fetch_cover, search_books,
};
pub use pacer::{ISBN_COVER_INTERVAL, Lane, Pacer};
