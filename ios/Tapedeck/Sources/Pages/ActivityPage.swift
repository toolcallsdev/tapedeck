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
        LibraryScroll(refresh: { await load(quiet: false) }) {
            LibraryTitle(title: "Activity", sub: "Downloads into your Navidrome library")
            list
        }
        .libraryToast($toast)
        // The Mac undoes at once. On a phone a tap is easy to make by accident and this deletes files, so it asks
        // first, in the web player's words.
        .confirmationDialog("Delete the \(undoJob?.done ?? 0) file(s) download #\(undoJob?.id ?? 0) added to your library?",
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
                LibraryEmpty(glyph: Icon.download.rawValue, title: "No downloads yet", line: "Downloads you or an agent start show up here.")
            } else {
                let now = Date().timeIntervalSince1970
                LazyVStack(spacing: 0) {
                    ForEach(jobs) { job in row(job, now: now) }
                }
                .padding(.top, Th.s12)
                Color.clear.frame(height: Th.capsuleClearance390)
            }
        } else if let failure {
            LibraryFailure(error: failure) {
                self.failure = nil
                Task { await load(quiet: false) }
            }
        } else {
            LibrarySkeleton().padding(.top, Th.s12)
        }
    }

    /// One job (`job_row`): the glyph, then the label, who started it and how many songs, then the status and time.
    private func row(_ job: Job, now: Double) -> some View {
        HStack(spacing: Th.s12) {
            glyph(job.status).frame(width: Th.stateSlot)
            VStack(alignment: .leading, spacing: 0) {
                Text(job.title).style(Th.title).lineLimit(1)
                HStack(spacing: Th.chipGap) {
                    if job.byAgent { LibraryGlyph(code: LibraryIcon.robot, size: Th.iconChip, color: Th.text2) }
                    Text(job.startedLine).style(Th.secondary, Th.text2).lineLimit(1)
                }
                // The time sits at the end of the status line; at a text size where it doesn't fit, under it.
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Th.s8) {
                        status(job).layoutPriority(1)
                        Spacer(minLength: 0)
                        time(job, now)
                    }
                    VStack(alignment: .leading, spacing: Th.s4) {
                        status(job)
                        time(job, now)
                    }
                }
                .padding(.top, Th.s6)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            // Undo for finished jobs; the server refuses it (409) while a job runs.
            if job.canUndo {
                LibraryPill(title: "Undo", kind: .ghost, small: true) {
                    undoJob = job
                    askUndo = true
                }
                .accessibilityIdentifier("job-undo-\(job.id)")
            }
        }
        .frame(minHeight: Th.activityRow)
        .padding(.vertical, Th.s6)
        .padding(.horizontal, Th.pageInset390)
    }

    /// The status glyph and its colour (`status_glyph`).
    @ViewBuilder private func glyph(_ status: String) -> some View {
        switch status {
        case "running": Glyph(icon: .refresh, size: Th.iconSm, color: Th.text3)
        case "done": LibraryGlyph(code: LibraryIcon.checkCircle, size: Th.iconSm, color: Th.accent)
        case "failed": Glyph(icon: .warning, size: Th.iconSm, color: Th.danger)
        case "undone": LibraryGlyph(code: LibraryIcon.undo, size: Th.iconSm, color: Th.text3)
        default: LibraryGlyph(code: LibraryIcon.clockBack, size: Th.iconSm, color: Th.text3)
        }
    }

    /// A running job: the progress bar and "7 / 20". Any other: its status chip, and "2 failed" when some failed.
    @ViewBuilder private func status(_ job: Job) -> some View {
        if let chip = job.chip {
            HStack(spacing: Th.s6) {
                LibraryChip(label: chip.label, tone: chip.tone)
                if let failed = job.failedChip { LibraryChip(label: failed, tone: .bad) }
            }
        } else {
            HStack(spacing: Th.capsuleGap) {
                ZStack(alignment: .leading) {
                    Capsule().fill(Th.rail)
                    GeometryReader { bar in
                        Capsule().fill(Th.accent).frame(width: bar.size.width * job.progress)
                    }
                }
                .frame(height: Th.seekH)
                .frame(minWidth: Th.s24, maxWidth: Th.progressW)
                .accessibilityHidden(true)
                Text(job.countLine).style(Th.num, Th.text3).lineLimit(1).fixedSize()
            }
        }
    }

    private func time(_ job: Job, _ now: Double) -> some View {
        Text(job.timeLine(now: now)).style(Th.secondary, Th.text3).lineLimit(1).fixedSize()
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
