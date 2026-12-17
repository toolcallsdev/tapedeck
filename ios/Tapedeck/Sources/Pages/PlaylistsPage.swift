import SwiftUI
import TapeDeckKit

// The Playlists screens now live in Your Library (`LibraryPage`): the list is its Playlists filter, a row opens
// `PlaylistDetailView`, and "+" opens `PlaylistImportView`. What is left here is what those screens share.

// MARK: parts the three playlist screens share

/// Play and Shuffle under a hero (`.p-btns`): two wide pills 10 apart, 16 under the hero and 20 from each side. The
/// person's own playlists and the album, artist and playlist pages share it.
struct PlayShufflePair: View {
    /// Off when there is nothing to play.
    let enabled: Bool
    let play: () -> Void
    let shuffle: () -> Void

    var body: some View {
        HStack(spacing: Th.heroButtonGap390) {
            Button(action: play) { PlaylistPillLabel(glyph: Icon.play.rawValue, text: "Play", kind: .primary) }
                .buttonStyle(PlaylistPill(kind: .primary, wide: true))
                .accessibilityIdentifier("playlist-play")
            Button(action: shuffle) { PlaylistPillLabel(glyph: PlaylistIcon.shuffle, text: "Shuffle") }
                .buttonStyle(PlaylistPill(kind: .secondary, wide: true))
                .accessibilityIdentifier("playlist-shuffle")
        }
        .disabled(!enabled)
        .padding(.top, Th.s16)
        .padding(.horizontal, Th.s20)
    }
}

/// The round button of a pushed screen's top row (`.p-rb`, as the shell's `BackRow`): 36 pt across, in a 44 pt tap
/// target.
struct PlaylistRound: View {
    let glyph: Character

    var body: some View {
        PhGlyph(glyph, size: Th.pRoundButtonIcon)
            .frame(width: Th.pRoundButton, height: Th.pRoundButton)
            .background(Th.fill2, in: Circle())
            .overlay(Circle().strokeBorder(Th.line2, lineWidth: Th.lineW))
            .frame(width: Th.minTap, height: Th.minTap)
            .contentShape(Rectangle())
    }
}

/// The top row of a pushed screen (`.p-nav`): Back on the left, the screen's own button on the right.
struct PlaylistNav<Trailing: View>: View {
    let back: () -> Void
    let trailing: Trailing

    init(back: @escaping () -> Void, @ViewBuilder trailing: () -> Trailing) {
        self.back = back
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: Th.s8) {
            Button(action: back) { PlaylistRound(glyph: Icon.caretLeft.rawValue) }
                .buttonStyle(PressFade())
                .accessibilityLabel("Back")
                .accessibilityIdentifier("playlist-back")
            Spacer(minLength: 0)
            trailing
        }
        .frame(minHeight: Th.pNavH)
        // The drawn button sits at the page inset; its tap target reaches 4 pt past it.
        .padding(.horizontal, Th.pageInset390 - (Th.minTap - Th.pRoundButton) / 2)
    }
}

/// The Mac app's toast (`toast_view`): one line on `solid-2`, above where the capsule floats.
private struct PlaylistToast: ViewModifier {
    let text: String?

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let text {
                    Text(text).style(Th.bodySm).multilineTextAlignment(.center)
                        .padding(.horizontal, Th.toastPadL)
                        .padding(.vertical, Th.s8)
                        .frame(minHeight: Th.toastH)
                        .glass(RoundedRectangle(cornerRadius: Th.rBox))
                        .padding(.horizontal, Th.pageInset390)
                        // The shell keeps the page clear of the dock, so the page's bottom edge is just above it.
                        .padding(.bottom, Th.s12)
                        .transition(.opacity.combined(with: .offset(y: Th.toastRise)))
                        .accessibilityIdentifier("playlist-toast")
                }
            }
            .animation(.easeOut(duration: Th.motionToastIn), value: text)
            .onChange(of: text) { _, new in
                if let new { AccessibilityNotification.Announcement(new).post() }
            }
    }
}

extension View {
    /// Shows the playlist model's toast over this view. The Playlists page has it; a page that offers
    /// "Add to playlist" adds `.playlistToast(PlaylistsModel.shared.toast)` to say where the song went.
    func playlistToast(_ text: String?) -> some View { modifier(PlaylistToast(text: text)) }
}
