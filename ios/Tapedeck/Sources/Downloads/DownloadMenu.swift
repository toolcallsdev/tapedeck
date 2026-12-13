import SwiftUI
import TapeDeckKit

extension View {
    /// Touch and hold a song, album or playlist to download it to this iPhone (or, for a downloaded song, to remove
    /// it). Artists and items without an id get no menu.
    @ViewBuilder func downloadMenu(_ item: Track) -> some View {
        if DownloadMenu.offers(item) { modifier(DownloadMenu(item: item)) } else { self }
    }

    /// The Downloads page as a sheet, for the account menu.
    func downloadsSheet(isPresented: Binding<Bool>) -> some View { modifier(DownloadsSheet(isPresented: isPresented)) }
}

struct DownloadMenu: ViewModifier {
    @Environment(Session.self) private var session
    let item: Track

    static func offers(_ item: Track) -> Bool {
        switch item.kind {
        case .song: OfflineID.isValid(item.videoId ?? "")
        case .album: !(item.albumId ?? "").isEmpty
        case .playlist: !(item.playlistId ?? "").isEmpty
        case .artist: false
        }
    }

    func body(content: Content) -> some View {
        content.contextMenu {
            let store = DownloadStore.shared
            switch item.kind {
            case .song:
                switch store.state(of: item.videoId ?? "") {
                case .some(.done):
                    Button("Remove download", role: .destructive) { store.remove(item.videoId ?? "") }
                case .some(.waiting):
                    Button("Downloading to iPhone") {}.disabled(true)
                case .some(.failed), .none:
                    Button("Download to iPhone") { start() }
                }
            case .album:
                Button("Download album to iPhone") { start() }
            case .playlist:
                Button("Download playlist to iPhone") { start() }
            case .artist:
                EmptyView()
            }
        }
    }

    private func start() {
        guard let client = session.client else { return }
        Task { await DownloadStore.shared.download(item, client: client) }
    }
}

struct DownloadsSheet: ViewModifier {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Binding var isPresented: Bool

    func body(content: Content) -> some View {
        content.sheet(isPresented: $isPresented) {
            DownloadsPage()
                .environment(session)
                .environment(player)
                .presentationDragIndicator(.visible)
                .presentationBackground { Th.window().ignoresSafeArea() }
        }
    }
}
