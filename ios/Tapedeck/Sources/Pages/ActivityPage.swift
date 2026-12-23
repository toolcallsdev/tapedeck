import SwiftUI
import TapeDeckKit

/// Activity: the download jobs (the Mac app's `activity_view`). Each row has a status glyph, the label and who
/// started it, a progress bar or status chips, the time, and Undo for a finished job. The Mac's columns are
/// stacked in three lines to fit a phone. The list reloads every 2 s while a job is queued or running.
struct ActivityPage: View {
    @Environment(Session.self) private var session
    @State private var jobs: [Job]?
    @State private var failure: ClientError?
    @State private var toast: String?
    /// The job whose Undo waits for the confirmation.
    @State private var undoJob: Job?
    @State private var askUndo = false

    var body: some View {
        ScrollView {
            VStack(spacing: 0) { list }
                .frame(maxWidth: .infinity, alignment: .top)
        }
        .refreshable { await load(quiet: false) }
        .libraryToast($toast)
        // The Mac undoes at once. On a phone a tap is easy to make by accident and this deletes files, so it asks
        // first, in the web player's words.
        .confirmationDialog("Delete the \(undoJob.map { $0.added ?? $0.done } ?? 0) file(s) download #\(undoJob?.id ?? 0) added to your library?",
                            isPresented: $askUndo, titleVisibility: .visible) {
            Button("Undo", role: .destructive) {
                if let job = undoJob { Task { await undo(job) } }
            }
        }
        .task {
            await load(quiet: false)
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(2))
                if Task.isCancelled { break }
                if jobs?.contains(where: \.isActive) == true { await load(quiet: true) }
            }
        }
    }

    @ViewBuilder private var list: some View {
        if let jobs {
            if jobs.isEmpty {
                DSEmpty(symbol: "arrow.down.circle", title: "No downloads yet", message: "Downloads you or an agent start show up here.")
                    .padding(.top, 80)
            } else {
                let now = Date().timeIntervalSince1970
                LazyVStack(spacing: 0) {
                    ForEach(jobs) { job in row(job, now: now) }
                }
                .padding(.top, 8)
                Color.clear.frame(height: 24)
            }
        } else if let failure {
            LibraryFailure(error: failure) {
                self.failure = nil
                Task { await load(quiet: false) }
            }
        } else {
            LoadingDots().padding(.top, 48)
        }
    }

    /// One job: a 48 pt tile with its state, the label, then "N songs" and when, and a progress ring or state mark.
    /// Undo is in the "..." menu.
    private func row(_ job: Job, now: Double) -> some View {
        HStack(spacing: 12) {
            SymbolTile(symbol: symbol(job.status), size: DS.rowArt, tint: tint(job.status))
            VStack(alignment: .leading, spacing: 2) {
                Text(job.title).font(DS.rowTitle).foregroundStyle(DS.text).lineLimit(1)
                Text(subtitle(job, now: now)).font(DS.rowSubtitle).foregroundStyle(job.status == "failed" ? DS.danger : DS.text2).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if job.status == "running" { ring(job) }
            if job.canUndo {
                Menu {
                    Button("Undo this download", systemImage: "arrow.uturn.backward", role: .destructive) { undoJob = job; askUndo = true }
                } label: { MoreDots() }
                .accessibilityIdentifier("job-undo-\(job.id)")
            }
        }
        .padding(.leading, DS.inset)
        .padding(.trailing, job.canUndo ? DS.inset - (DS.minTap - 22) / 2 : DS.inset)
        .frame(minHeight: DS.rowPitch)
    }

    private func subtitle(_ job: Job, now: Double) -> String {
        var parts = ["\(job.total) \(job.total == 1 ? "song" : "songs")"]
        switch job.status {
        case "running": parts = ["\(job.done) of \(job.total)"]
        case "queued": parts.append("Waiting")
        case "failed": parts.append(job.failed > 0 ? "\(job.failed) not found" : "Failed")
        case "undone": parts.append("Undone")
        default: if job.failed > 0 { parts.append("\(job.failed) not found") }
        }
        if let at = job.created.flatMap(LibraryText.parseISO) {
            parts.append(Date(timeIntervalSince1970: at).formatted(.relative(presentation: .named, unitsStyle: .abbreviated)))
        }
        return parts.joined(separator: " \u{2022} ")
    }

    private func symbol(_ status: String) -> String {
        switch status {
        case "running": "arrow.triangle.2.circlepath"
        case "done": "checkmark.circle.fill"
        case "failed": "exclamationmark.triangle.fill"
        case "undone": "arrow.uturn.backward"
        default: "clock"
        }
    }

    private func tint(_ status: String) -> Color {
        switch status {
        case "failed": DS.danger
        case "undone", "queued": DS.text2
        default: DS.accent
        }
    }

    /// A running job: a 28 pt mint ring that fills.
    private func ring(_ job: Job) -> some View {
        ZStack {
            Circle().stroke(DS.track, lineWidth: 3)
            Circle().trim(from: 0, to: max(0.02, job.progress)).stroke(DS.accent, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .frame(width: 24, height: 24)
        .accessibilityLabel("\(Int(job.progress * 100)) percent")
    }

    private func load(quiet: Bool) async {
        #if DEBUG
        if session.demoFeed != nil {
            jobs = LibraryDemo.jobs
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            jobs = try await client.jobs()
            failure = nil
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            guard !Task.isCancelled else { return }
            // A list already on screen stays. A reload the person asked for says why it failed; the 2 s one doesn't.
            let e = libraryError(error)
            if jobs == nil { failure = e } else if !quiet { toast = e.errorDescription }
        }
    }

    /// Removes the files a finished job added, then reloads. The words are the Mac app's.
    private func undo(_ job: Job) async {
        guard let client = session.client else { return }
        do {
            let removed = try await client.undoJob(job.id)
            toast = LibraryText.removed(removed)
            await load(quiet: true)
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch ClientError.status(409) {
            toast = "That download is still running. Undo it when it ends."
        } catch {
            toast = "Undo failed: \(libraryError(error).errorDescription ?? "")"
        }
    }
}
