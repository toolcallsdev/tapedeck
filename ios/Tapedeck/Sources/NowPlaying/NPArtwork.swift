import SwiftUI
import TapeDeckKit

/// The playing song's cover at any size: it fills the frame it is given, so the big cover and the 72 pt header cover
/// can morph into each other. It asks `CoverLoader` for the same 600 px URL the mini player shows, so the image is
/// normally in memory before the page opens. On a song change the old cover stays until the new one is ready, then
/// cross-fades: no skeleton.
struct NPArtwork: View {
    @Environment(Session.self) private var session
    let cover: String?
    var radius: CGFloat = NP.artRadius
    var note: CGFloat = 44
    @State private var shown: (url: URL, image: UIImage?)?

    var body: some View {
        let url = cover.flatMap { c in
            session.demoFeed != nil ? URL(string: c) : session.client?.coverURL(c, px: NowPlayingModel.coverPx)
        }
        let image = url.flatMap { CoverLoader.shared.cached($0) } ?? (shown?.url == url ? shown?.image : nil)
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        Color.white.opacity(0.08)
            .overlay {
                if let image {
                    Image(uiImage: image).resizable().scaledToFill()
                        .id(ObjectIdentifier(image))
                        .transition(.opacity)
                } else {
                    Image(systemName: "music.note").font(.system(size: note, weight: .medium))
                        .foregroundStyle(.white.opacity(0.35))
                }
            }
            .clipShape(shape)
            .accessibilityHidden(true)
            .task(id: url) {
                guard let url else { shown = nil; return }
                if let hit = CoverLoader.shared.cached(url) { shown = (url, hit); return }
                let loaded = await CoverLoader.shared.load(url)
                guard !Task.isCancelled else { return }
                // A cover that can't load shows the note, never the previous song's cover.
                withAnimation(.easeInOut(duration: 0.35)) { shown = (url, loaded) }
            }
    }
}

/// The big cover's soft shadow, cast by a plain shape behind it (cheaper than shadowing the image).
extension View {
    func npArtShadow(radius: CGFloat, strength: Double = 1) -> some View {
        background {
            RoundedRectangle(cornerRadius: radius, style: .continuous)
                .fill(Color.black.opacity(0.6))
                .shadow(color: .black.opacity(NP.artShadow.opacity * strength), radius: NP.artShadow.radius * strength,
                        y: NP.artShadow.y * strength)
        }
    }
}
