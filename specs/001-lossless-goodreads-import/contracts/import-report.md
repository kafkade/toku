# Contract: Goodreads import report

The `ImportReport` returned by `import_goodreads` (and serialized by `toku_import_goodreads_op` as JSON) keeps its shape. Only the meaning of some fields and the warnings change.

| Field | Meaning after this feature |
| --- | --- |
| `imported`, `imported_samples`, `status_counts` | Unchanged: new books. |
| `skipped` | Rows whose book was already in the library and gained nothing, plus rows skipped as today. |
| `linked` | Unchanged: rows matched by ISBN that got the Goodreads id. |
| `updated`, `updated_samples` | **New use**: books already in the library (by Goodreads id or linked by ISBN) that gained at least one item under the fill-only rules. A row counts once in `updated` and not in `skipped`. |
| `errors`, `error_details` | Unchanged. |
| `warnings` | The six "`<field>` on N books isn't imported yet" warnings are removed. Added: "Date Read on N books couldn't be read" and "Date Added on N books couldn't be read" when non-zero. Existing invalid-rating and invalid-ISBN warnings are unchanged. |

Rules:

- A preview (dry run) returns the same report as a commit of the same file into the same library (today's rolled-back transaction).
- A second commit of the same file reports `imported = 0`, `updated = 0`, no new warnings beyond unreadable dates, and emits no sync ops.
- Reviews and notes never appear in any report field or sample (privacy); samples carry title, author, and status only.

The Goodreads preview in `GoodreadsImportView` shows one line for `updated` when it is non-zero. No other app surface changes, apart from session start display (see the plan).
