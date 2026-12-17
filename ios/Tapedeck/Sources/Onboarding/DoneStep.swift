import SwiftUI
import TapeDeckKit

/// "You're all set" (`ob_done` in `player/ui/src/view/onboarding.rs`): the title with the person's name, the first
/// Discover shelf built from the picks, and Open Tapedeck.
struct DoneStep: View {
    let model: OnboardingModel
    let finish: () -> Void

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                title
                    .multilineTextAlignment(.center)
                    .lineLimit(3)
                    .minimumScaleFactor(0.7)
                    .padding(.horizontal, Th.pageInset390)
                Text("Your first Home shelf is ready. It changes as you play.")
                    .font(DS.rowSubtitle).foregroundStyle(DS.text2)
                    .multilineTextAlignment(.center)
                    .padding(.top, Th.captionGap)
                    .padding(.horizontal, Th.pageInset390)
                middle.padding(.top, Th.s28)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, Th.s24)
            // As tall as the room under the top: the title, the line and the shelf sit in the middle of it.
            .containerRelativeFrame(.vertical, alignment: .center)
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            OnboardFooter(label: "Open Tapedeck", step: .done, action: finish)
        }
    }

    /// "all set" stays on one line where the title wraps.
    private var title: AccentTitle {
        let end = model.username.map { ", \($0)." } ?? "."
        return AccentTitle([("You're ", false), ("all\u{00A0}set", true), (end, false)], Th.hero)
    }

    /// The first shelf, or why there isn't one yet.
    @ViewBuilder private var middle: some View {
        VStack(alignment: .leading, spacing: Th.s12) {
            if model.seedFailed {
                Text("Your picks didn't save. Home starts from YouTube Music's recommendations until you play a few songs.")
                    .style(Th.secondary, Th.warn)
                    .padding(.horizontal, Th.pageInset390)
            }
            if let first = model.firstShelf {
                shelfHead(first.shelf.title, first.shelf.subtitle ?? "")
                strip {
                    ForEach(Array(first.items.enumerated()), id: \.offset) { _, t in CoverTile(track: t) }
                }
            } else if model.feedFailed || model.feed != nil {
                Text("Home fills in as soon as Tapedeck reaches YouTube Music.")
                    .style(Th.secondary, Th.text2)
                    .padding(.horizontal, Th.pageInset390)
            } else {
                shelfHead("Your first shelf", "Building it from your picks…")
                strip {
                    ForEach(0..<Th.doneCovers, id: \.self) { _ in
                        VStack(alignment: .leading, spacing: 0) {
                            Skel(w: Th.coverShelf390, h: Th.coverShelf390, r: Th.rShelfCover)
                            Skel(w: Th.skelCard1, h: Th.skelLine1H, r: Th.rCoverXs).padding(.top, Th.captionGap)
                            Skel(w: Th.skelCard2, h: Th.skelLine2H, r: Th.rCoverXs).padding(.top, Th.s6)
                        }
                    }
                }
                .accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// The shelf's title with its line beside it, or under it when the two don't fit.
    private func shelfHead(_ title: String, _ sub: String) -> some View {
        let name = Text(title).font(DS.sectionTitle).foregroundStyle(DS.text).lineLimit(1)
        let line = Text(sub).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: Th.shelfTitleGap) {
                name.fixedSize()
                line.fixedSize()
                Spacer(minLength: 0)
            }
            VStack(alignment: .leading, spacing: Th.s4) {
                name
                line
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, Th.pageInset390)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    /// Covers in one row that scrolls sideways to the screen edge, as a Discover shelf does.
    private func strip<Cards: View>(@ViewBuilder _ cards: () -> Cards) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(alignment: .top, spacing: Th.shelfGap390) { cards() }
        }
        .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
    }
}
