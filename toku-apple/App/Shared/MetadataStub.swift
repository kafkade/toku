#if DEBUG
import CoreGraphics
import Foundation
import ImageIO
@_spi(Testing) import TokuKit
import UniformTypeIdentifiers

/// Canned Open Library answers for UI tests (Debug builds only): `TOKU_METADATA_STUB=fixture`
/// or `offline`, honored only for a throwaway `toku-uitest-…` library (see `AppState`). The
/// library's own checks still run: an ISBN already in the library opens it without asking the
/// stub.
enum UITestMetadataStub {
    static let environmentKey = "TOKU_METADATA_STUB"

    static func make(_ value: String?) -> MetadataStub? {
        switch value {
        case "fixture": return fixture
        case "offline": return offline
        default: return nil
        }
    }

    private static let offline = MetadataStub(
        lookupISBN: { _ in throw TokuError.network("offline (UI test)") },
        lookupEdition: { _ in throw TokuError.network("offline (UI test)") },
        search: { _ in throw TokuError.network("offline (UI test)") },
        cover: { _ in throw TokuError.network("offline (UI test)") })

    private static let fixture = MetadataStub(
        lookupISBN: { isbn in
            switch isbn.uppercased().filter({ $0.isNumber || $0 == "X" }) {
            case "9780002235730", "0002235730": return try preview(cabal)
            case "9780804429573", "080442957X": return try preview(tenDigits)
            default: throw TokuError.notFound
            }
        },
        lookupEdition: { key in
            guard key.hasSuffix("OL7255645M") else { throw TokuError.notFound }
            return try preview(cabal)
        },
        search: { query in
            let q = query.lowercased()
            guard q.contains("cabal") || q.contains("barker") else { return [] }
            return try JSONDecoder().decode([MetadataSearchHit].self, from: Data(cabalHit.utf8))
        },
        cover: { key in
            // Dune, Cabal, and the large library's books have covers; other books don't.
            let withCovers = [
                "isbn:9780441172719", "olid:OL22597282M", "isbn:9780002235730", "olid:OL7255645M",
                "isbn:9780804429573",
            ]
            return withCovers.contains(key) || key.hasPrefix("isbn:978000") ? coverImage : nil
        })

    /// A plain generated PNG cover.
    private static let coverImage: Data = {
        let (width, height) = (60, 90)
        guard
            let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return Data() }
        context.setFillColor(CGColor(red: 0.55, green: 0.25, blue: 0.2, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let data = NSMutableData()
        guard let image = context.makeImage(),
            let destination = CGImageDestinationCreateWithData(
                data, UTType.png.identifier as CFString, 1, nil)
        else { return Data() }
        CGImageDestinationAddImage(destination, image, nil)
        CGImageDestinationFinalize(destination)
        return data as Data
    }()

    private static func preview(_ json: String) throws -> MetadataPreview {
        try JSONDecoder().decode(MetadataPreview.self, from: Data(json.utf8))
    }

    private static let cabal = """
        {"source":"open_library","edition_key":"/books/OL7255645M","work_key":"/works/OL257788W",
         "title":"Cabal","subtitle":null,"authors":["Clive Barker"],"authors_from_work":false,
         "page_count":377,"publishers":["Collins"],"publish_date":"1988","language":"eng",
         "isbns":["9780002235730","0002235730"],"isbn_matched_by":"edition",
         "cover_id":null,"cover_url":null,"description":null,
         "new_book":{"title":"Cabal","subtitle":null,"authors":["Clive Barker"],
           "authors_from_work":false,"page_count":377,"duration_minutes":null,"format":null,
           "pub_date":"1988","language":"eng","description":null,
           "isbns":["9780002235730","0002235730"],"status":null,"source":"open_library",
           "user_edited":[],"openlibrary_edition_key":"/books/OL7255645M",
           "openlibrary_work_key":"/works/OL257788W"}}
        """

    /// A made-up edition for an ISBN-10 ending in X.
    private static let tenDigits = """
        {"source":"open_library","edition_key":"/books/OL1000001M","work_key":null,
         "title":"A Test of Ten Digits","subtitle":null,"authors":["Test Author"],
         "authors_from_work":false,"page_count":120,"publishers":[],"publish_date":"2001",
         "language":"eng","isbns":["9780804429573","080442957X"],"isbn_matched_by":"edition",
         "cover_id":null,"cover_url":null,"description":null,
         "new_book":{"title":"A Test of Ten Digits","subtitle":null,"authors":["Test Author"],
           "authors_from_work":false,"page_count":120,"duration_minutes":null,"format":null,
           "pub_date":"2001","language":"eng","description":null,
           "isbns":["9780804429573","080442957X"],"status":null,"source":"open_library",
           "user_edited":[],"openlibrary_edition_key":"/books/OL1000001M",
           "openlibrary_work_key":null}}
        """

    private static let cabalHit = """
        [{"edition_key":"/books/OL7255645M","work_key":"/works/OL257788W","title":"Cabal",
          "subtitle":null,"authors":["Clive Barker"],"language":"eng",
          "isbns":["9780002235730","0002235730"],"publishers":["Collins"],"publish_date":"1988",
          "first_publish_year":1988,"edition_count":20,"cover_id":null,"cover_url":null}]
        """
}
#endif
