import Foundation
import TapeDeckKit
import UIKit

/// What the downloader tells the store, always on the main thread and in the order it happened.
enum DownloadEvent: Equatable {
    case progress(id: String, received: Int64, expected: Int64)
    case landed(id: String, file: String, bytes: Int64)
    case failed(id: String)
}

/// Downloads songs in a background URLSession: iOS carries each download on with the app in the background or
/// closed, and wakes the app to hand over the file. Each task's description is the song's video id.
final class BackgroundDownloader: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    static let identifier = (Bundle.main.bundleIdentifier ?? "com.tapedeck.player") + ".downloads"

    private let folder: OfflineFolder
    private let report: @MainActor (DownloadEvent) -> Void
    private var session: URLSession!
    /// The handler iOS passes when it wakes the app for this session; called once every event has been delivered.
    @MainActor var eventsDelivered: (() -> Void)?

    /// Creating it reconnects to downloads started before the app was closed. Make only one (`DownloadStore.shared`).
    init(folder: OfflineFolder, report: @escaping @MainActor (DownloadEvent) -> Void) {
        self.folder = folder
        self.report = report
        super.init()
        let config = URLSessionConfiguration.background(withIdentifier: Self.identifier)
        config.isDiscretionary = false          // the listener asked for it now, not when iOS finds it convenient
        config.sessionSendsLaunchEvents = true  // wake the app when a download finishes
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    func start(id: String, url: URL) {
        guard OfflineID.isValid(id) else { return }
        let task = session.downloadTask(with: url)
        task.taskDescription = id
        task.resume()
    }

    func cancel(_ ids: Set<String>) {
        session.getAllTasks { tasks in
            for task in tasks where ids.contains(task.taskDescription ?? "") { task.cancel() }
        }
    }

    /// Video ids with a download still on its way.
    func activeIDs() async -> Set<String> {
        let tasks = await session.allTasks
        return Set(tasks.filter { $0.state == .running || $0.state == .suspended }.compactMap(\.taskDescription))
    }

    private func send(_ event: DownloadEvent) {
        let report = report
        DispatchQueue.main.async { MainActor.assumeIsolated { report(event) } }
    }

    // MARK: URLSessionDownloadDelegate (on the session's own queue)

    /// The file at `location` is gone when this returns, so it is moved into the downloads folder here.
    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        guard let id = downloadTask.taskDescription, OfflineID.isValid(id) else { return }
        let response = downloadTask.response
        let ok = (response as? HTTPURLResponse).map { (200..<300).contains($0.statusCode) } ?? false
        guard ok, let ext = OfflineSize.fileExtension(mimeType: response?.mimeType),
              let landed = folder.adopt(location, id: id, ext: ext) else {
            send(.failed(id: id))
            return
        }
        send(.landed(id: id, file: landed.file, bytes: landed.bytes))
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData bytesWritten: Int64,
                    totalBytesWritten: Int64, totalBytesExpectedToWrite: Int64) {
        guard let id = downloadTask.taskDescription else { return }
        send(.progress(id: id, received: totalBytesWritten, expected: totalBytesExpectedToWrite))
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let error, let id = task.taskDescription else { return }
        if (error as? URLError)?.code == .cancelled { return }   // removed by the listener
        send(.failed(id: id))
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                let done = self.eventsDelivered
                self.eventsDelivered = nil
                done?()
            }
        }
    }
}

/// The app delegate, only for background downloads: it reconnects the download session at launch and keeps the
/// handler iOS passes when it wakes the app to finish one.
@MainActor
final class TapedeckAppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        _ = DownloadStore.shared
        return true
    }

    func application(_ application: UIApplication, handleEventsForBackgroundURLSession identifier: String,
                     completionHandler: @escaping () -> Void) {
        guard identifier == BackgroundDownloader.identifier else { completionHandler(); return }
        DownloadStore.shared.downloader.eventsDelivered = completionHandler
    }
}
