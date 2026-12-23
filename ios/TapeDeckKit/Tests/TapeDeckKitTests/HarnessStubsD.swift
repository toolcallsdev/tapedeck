import Foundation
@testable import TapeDeckKit

enum DownloadEvent: Equatable {
    case progress(id: String, received: Int64, expected: Int64)
    case landed(id: String, file: String, bytes: Int64)
    case failed(id: String)
}
/// Starts nothing; a download lands when the test says so.
@MainActor final class BackgroundDownloader {
    let folder: OfflineFolder
    let report: @MainActor (DownloadEvent) -> Void
    var started: [String] = []
    init(folder: OfflineFolder, report: @escaping @MainActor (DownloadEvent) -> Void) { self.folder = folder; self.report = report }
    func start(id: String, url: URL) { started.append(id) }
    func cancel(id: String) {}
    func activeIDs() async -> Set<String> { [] }
    func land(_ id: String) {
        try! Data(count: 10).write(to: folder.root.appendingPathComponent("\(id).m4a"))
        report(.landed(id: id, file: "\(id).m4a", bytes: 10))
    }
}
