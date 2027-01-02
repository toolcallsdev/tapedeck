import Foundation
import os
import TapeDeckKit
import UIKit

/// What the downloader tells the store, always on the main thread and in the order it happened.
enum DownloadEvent: Equatable {
    case progress(id: String, received: Int64, expected: Int64)
    case revision(id: String, revision: String)
    case landed(id: String, file: String, bytes: Int64, revision: String?)
    case failed(id: String)
}

/// Downloads songs in a background URLSession: iOS carries each download on with the app in the background or
/// closed, and wakes the app to hand over the file. Supports revision-guarded range resumes (`If-Match` + `Range`)
/// and automatic fresh restart on `412 Precondition Failed`.
final class BackgroundDownloader: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    static let identifier = (Bundle.main.bundleIdentifier ?? "com.tapedeck.player") + ".downloads"

    private struct TaskMeta {
        let url: URL
        var revision: String?
        var resumeOffset: Int64
        var retriedAfterMismatch: Bool
        var reportedRevision: String?
    }

    private let folder: OfflineFolder
    private let partialsRoot: URL
    private let report: @MainActor (DownloadEvent) -> Void
    private let lock = OSAllocatedUnfairLock(initialState: [String: TaskMeta]())
    private var session: URLSession!
    /// The handler iOS passes when it wakes the app for this session; called once every event has been delivered.
    @MainActor var eventsDelivered: (() -> Void)?

    /// Creating it reconnects to downloads started before the app was closed. Make only one (`DownloadStore.shared`).
    init(folder: OfflineFolder, report: @escaping @MainActor (DownloadEvent) -> Void) {
        self.folder = folder
        self.partialsRoot = URL.cachesDirectory.appending(path: "TapedeckDownloadPartials", directoryHint: .isDirectory)
        self.report = report
        super.init()
        let config = URLSessionConfiguration.background(withIdentifier: Self.identifier)
        config.isDiscretionary = false          // the listener asked for it now, not when iOS finds it convenient
        config.sessionSendsLaunchEvents = true  // wake the app when a download finishes
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    /// Builds a download request. When resuming from `resumeOffset > 0`, attaches `Range` and, if `revision` is known,
    /// `If-Match` so a changed server file returns `412 Precondition Failed` instead of splicing mismatched bytes.
    static func makeRequest(url: URL, revision: String?, resumeOffset: Int64) -> URLRequest {
        var request = URLRequest(url: url)
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        if resumeOffset > 0 {
            request.setValue("bytes=\(resumeOffset)-", forHTTPHeaderField: "Range")
            if let revision = revision?.trimmingCharacters(in: .whitespacesAndNewlines), !revision.isEmpty {
                request.setValue(revision, forHTTPHeaderField: "If-Match")
            }
        }
        return request
    }

    /// Extracts the server revision validator (`X-Tapedeck-Revision` preferred, else `ETag`) from an HTTP response.
    static func revision(from response: HTTPURLResponse?) -> String? {
        guard let response else { return nil }
        for header in ["X-Tapedeck-Revision", "ETag"] {
            if let value = response.value(forHTTPHeaderField: header)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !value.isEmpty {
                return value
            }
        }
        return nil
    }

    /// Starts (or resumes with `Range` + `If-Match`) downloading `id` from `url`.
    func start(id: String, url: URL, revision: String? = nil, resumeOffset: Int64? = nil) {
        guard OfflineID.isValid(id) else { return }
        let normalizedRevision = revision?.trimmingCharacters(in: .whitespacesAndNewlines)
        let validRevision = (normalizedRevision?.isEmpty == false) ? normalizedRevision : nil
        let existingPartialSize = partialSize(for: id)
        // Only issue a range resume if we have partial bytes on disk AND a known revision validator (or an explicit caller offset).
        let effectiveOffset: Int64
        if let explicit = resumeOffset {
            effectiveOffset = max(0, explicit)
        } else if existingPartialSize > 0, validRevision != nil {
            effectiveOffset = existingPartialSize
        } else {
            if existingPartialSize > 0 { deletePartial(for: id) }
            effectiveOffset = 0
        }
        let meta = TaskMeta(
            url: url,
            revision: validRevision,
            resumeOffset: effectiveOffset,
            retriedAfterMismatch: false,
            reportedRevision: validRevision
        )
        lock.withLock { $0[id] = meta }
        let request = Self.makeRequest(url: url, revision: validRevision, resumeOffset: effectiveOffset)
        let task = session.downloadTask(with: request)
        task.taskDescription = id
        task.resume()
    }

    func cancel(_ ids: Set<String>) {
        lock.withLock { state in
            for id in ids { state[id] = nil }
        }
        for id in ids { deletePartial(for: id) }
        session.getAllTasks { tasks in
            for task in tasks where ids.contains(task.taskDescription ?? "") { task.cancel() }
        }
    }

    /// Deletes all staged partial files (e.g. on sign-out / `removeAll`).
    func clearPartials() {
        try? FileManager.default.removeItem(at: partialsRoot)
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

    private func partialURL(for id: String) -> URL? {
        guard OfflineID.isValid(id) else { return nil }
        return partialsRoot.appendingPathComponent("\(id).part", isDirectory: false)
    }

    private func partialSize(for id: String) -> Int64 {
        guard let url = partialURL(for: id),
              let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize else { return 0 }
        return Int64(size)
    }

    private func deletePartial(for id: String) {
        guard let url = partialURL(for: id) else { return }
        try? FileManager.default.removeItem(at: url)
    }

    private func restartFresh(id: String, url: URL) {
        deletePartial(for: id)
        lock.withLock { state in
            state[id] = TaskMeta(url: url, revision: nil, resumeOffset: 0, retriedAfterMismatch: true, reportedRevision: nil)
        }
        let request = Self.makeRequest(url: url, revision: nil, resumeOffset: 0)
        let task = session.downloadTask(with: request)
        task.taskDescription = id
        task.resume()
    }

    /// Appends `sliceURL` onto the existing partial file for `id`, returning the combined file URL ready for `folder.adopt`.
    private func splicePartial(id: String, appending sliceURL: URL) -> URL? {
        guard let partial = partialURL(for: id), FileManager.default.fileExists(atPath: partial.path) else { return nil }
        do {
            let writer = try FileHandle(forWritingTo: partial)
            defer { try? writer.close() }
            try writer.seekToEnd()
            let reader = try FileHandle(forReadingFrom: sliceURL)
            defer { try? reader.close() }
            while let chunk = try reader.read(upToCount: 65_536), !chunk.isEmpty {
                try writer.write(contentsOf: chunk)
            }
            try? FileManager.default.removeItem(at: sliceURL)
            return partial
        } catch {
            return nil
        }
    }

    /// Preserves partial bytes from URLSession's `NSURLSessionDownloadTaskResumeData` when a transfer interrupts mid-flight.
    private func preservePartialFromResumeData(_ resumeData: Data, id: String) {
        guard let partial = partialURL(for: id),
              let plist = try? PropertyListSerialization.propertyList(from: resumeData, format: nil) as? [String: Any] else { return }
        let tempName = (plist["NSURLSessionResumeInfoTempFileName"] as? String)
            ?? (plist["NSURLSessionResumeInfoLocalPath"] as? String)
        guard let tempName, !tempName.isEmpty else { return }
        let sourceURL: URL
        if tempName.hasPrefix("/") {
            sourceURL = URL(fileURLWithPath: tempName)
        } else {
            sourceURL = FileManager.default.temporaryDirectory.appendingPathComponent(tempName)
        }
        guard FileManager.default.fileExists(atPath: sourceURL.path) else { return }
        try? FileManager.default.createDirectory(at: partialsRoot, withIntermediateDirectories: true)
        if FileManager.default.fileExists(atPath: partial.path) {
            _ = splicePartial(id: id, appending: sourceURL)
        } else {
            try? FileManager.default.copyItem(at: sourceURL, to: partial)
        }
    }

    // MARK: URLSessionDownloadDelegate (on the session's own queue)

    /// The file at `location` is gone when this returns, so it is moved into the downloads folder here.
    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        guard let id = downloadTask.taskDescription, OfflineID.isValid(id) else { return }
        let http = downloadTask.response as? HTTPURLResponse
        let status = http?.statusCode ?? 0
        let responseRevision = Self.revision(from: http)
        let meta = lock.withLock { $0[id] }

        // Revision changed on the server while resuming a range request: discard partial bytes and restart cleanly from 0.
        if status == 412, let meta, !meta.retriedAfterMismatch {
            restartFresh(id: id, url: meta.url)
            return
        }

        let ok = (200..<300).contains(status)
        guard ok, let ext = OfflineSize.fileExtension(mimeType: downloadTask.response?.mimeType) else {
            lock.withLock { $0[id] = nil }
            send(.failed(id: id))
            return
        }

        let fileToAdopt: URL
        if status == 206, let meta, meta.resumeOffset > 0 {
            // Reject mismatched server revision on 206 Partial Content.
            if let expectedRev = meta.revision, let actualRev = responseRevision, expectedRev != actualRev {
                if !meta.retriedAfterMismatch {
                    restartFresh(id: id, url: meta.url)
                    return
                }
                lock.withLock { $0[id] = nil }
                deletePartial(for: id)
                send(.failed(id: id))
                return
            }
            guard let combined = splicePartial(id: id, appending: location) else {
                lock.withLock { $0[id] = nil }
                deletePartial(for: id)
                send(.failed(id: id))
                return
            }
            fileToAdopt = combined
        } else {
            deletePartial(for: id)
            fileToAdopt = location
        }

        lock.withLock { $0[id] = nil }
        guard let landed = folder.adopt(fileToAdopt, id: id, ext: ext) else {
            deletePartial(for: id)
            send(.failed(id: id))
            return
        }
        deletePartial(for: id)
        send(.landed(id: id, file: landed.file, bytes: landed.bytes, revision: responseRevision ?? meta?.revision))
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData bytesWritten: Int64,
                    totalBytesWritten: Int64, totalBytesExpectedToWrite: Int64) {
        guard let id = downloadTask.taskDescription else { return }
        let http = downloadTask.response as? HTTPURLResponse
        let responseRevision = Self.revision(from: http)
        let (offset, newlyDiscoveredRevision): (Int64, String?) = lock.withLock { state in
            var meta = state[id]
            let off = (http?.statusCode == 206) ? (meta?.resumeOffset ?? 0) : 0
            var newly: String?
            if let rev = responseRevision, meta?.reportedRevision != rev {
                meta?.revision = rev
                meta?.reportedRevision = rev
                newly = rev
                if let meta { state[id] = meta }
            }
            return (off, newly)
        }
        if let rev = newlyDiscoveredRevision {
            send(.revision(id: id, revision: rev))
        }
        let expectedTotal = totalBytesExpectedToWrite > 0 ? (offset + totalBytesExpectedToWrite) : totalBytesExpectedToWrite
        send(.progress(id: id, received: offset + totalBytesWritten, expected: expectedTotal))
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let error, let id = task.taskDescription else { return }
        if (error as? URLError)?.code == .cancelled { return }   // removed by the listener
        let nsError = error as NSError
        let http = task.response as? HTTPURLResponse
        let rev = Self.revision(from: http) ?? lock.withLock { $0[id]?.revision }
        if let rev {
            send(.revision(id: id, revision: rev))
            if let resumeData = nsError.userInfo[NSURLSessionDownloadTaskResumeData] as? Data {
                preservePartialFromResumeData(resumeData, id: id)
            }
        }
        lock.withLock { $0[id] = nil }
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
