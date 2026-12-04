import Foundation
import XCTest
@testable import TokuKit

/// Metadata answers shared by the metadata and add-book tests.
enum MetadataFixtures {
    /// A preview as `toku_meta_lookup_*` writes it.
    static let previewJSON = """
        {"source":"open_library","edition_key":"/books/OL22597282M","work_key":"/works/OL893414W",
         "title":"Dune","subtitle":null,"authors":["Frank Herbert"],"authors_from_work":false,
         "page_count":535,"publishers":["Ace Books"],"publish_date":"1990","language":"eng",
         "isbns":["9780441172719","0441172660","0441172717"],"isbn_matched_by":"edition",
         "cover_id":8231856,"cover_url":"https://covers.openlibrary.org/b/id/8231856-M.jpg",
         "description":null,
         "new_book":{"title":"Dune","subtitle":null,"authors":["Frank Herbert"],
           "authors_from_work":false,"page_count":535,"duration_minutes":null,"format":null,
           "pub_date":"1990","language":"eng","description":null,
           "isbns":["9780441172719","0441172660","0441172717"],"status":null,
           "source":"open_library","user_edited":[],
           "openlibrary_edition_key":"/books/OL22597282M",
           "openlibrary_work_key":"/works/OL893414W"}}
        """

    static func preview(isbns: [String]? = nil) throws -> MetadataPreview {
        var object = try JSONSerialization.jsonObject(with: Data(previewJSON.utf8)) as! [String: Any]
        if let isbns {
            object["isbns"] = isbns
            var newBook = object["new_book"] as! [String: Any]
            newBook["isbns"] = isbns
            object["new_book"] = newBook
        }
        return try JSONDecoder().decode(
            MetadataPreview.self, from: JSONSerialization.data(withJSONObject: object))
    }
}

extension MetadataSource {
    /// Fails any network call a test didn't expect.
    static let failing = MetadataSource(
        lookupISBN: { _, _ in
            XCTFail("unexpected ISBN lookup")
            throw TokuError.network("unexpected")
        },
        lookupEdition: { _, _ in
            XCTFail("unexpected edition lookup")
            throw TokuError.network("unexpected")
        },
        search: { _, _, _, _ in
            XCTFail("unexpected search")
            throw TokuError.network("unexpected")
        }
    )
}
