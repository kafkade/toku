# Open Library fixtures

Responses recorded from the [Open Library API](https://openlibrary.org/developers/api) and served by a local HTTP
server in `tests/openlibrary_fixtures.rs`, so the tests never touch the network.

They are Open Library's catalogue data: bibliographic records that libraries dedicated to the public domain, with
contributions under CC0 ([Open Library](https://openlibrary.org/help/faq/using)).

The files are trimmed: `author_OL79034A.json` has no `bio`, a prose biography that may come from another source and
that the client doesn't read (specs/003-licence-migration-runner, plan decision P2).
