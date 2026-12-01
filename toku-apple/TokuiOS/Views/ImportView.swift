import SwiftUI
import TokuKit
import TokuKitUI

/// Goodreads import screen (shared flow in TokuKitUI).
struct ImportView: View {
    @ObservedObject var viewModel: ImportViewModel

    var body: some View {
        GoodreadsImportView(viewModel: viewModel)
    }
}
