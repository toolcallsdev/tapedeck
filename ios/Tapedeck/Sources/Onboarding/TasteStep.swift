import SwiftUI
import TapeDeckKit

/// "What do you listen to?" (`ob_taste` and `ob_artist_grid` in `player/ui/src/view/onboarding.rs`). The Mac's two
/// panes are one column here: the title, the picks as chips, the search field, then the artist grid, with Continue
/// and the dots fixed at the bottom.
struct TasteStep: View {
    let model: OnboardingModel
    @FocusState private var typing: Bool

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Spacer(minLength: 0)
                    Button {
                        Task { await model.advance(skip: true) }
                    } label: {
                        Text("Skip for now").font(Th.font(Th.secondary))
                    }
                    .buttonStyle(OnboardQuiet())
                    .accessibilityIdentifier("onboarding-skip")
                }
                AccentTitle([("What do you ", false), ("listen", true), (" to?", false)], Th.pageTitle390)
                    .padding(.top, Th.s8)
                Text("Pick a few artists. Genius uses them to build your first Discover page.")
                    .style(Th.body, Th.text2)
                    .padding(.top, Th.s8)
                if !model.taste.picks.isEmpty {
                    chips.padding(.top, Th.s24)
                }
                field.padding(.top, model.taste.picks.isEmpty ? Th.s24 : Th.s18)
                Text(model.taste.picksLine).style(Th.secondary, Th.text2).padding(.top, Th.s14)
                grid.padding(.top, Th.s24).padding(.bottom, Th.s24)
            }
            .padding(.horizontal, Th.pageInset390)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            OnboardFooter(label: "Continue", step: .taste) {
                typing = false
                Task { await model.advance(skip: false) }
            }
        }
    }

    /// The picks as white pills; a tap takes one out.
    private var chips: some View {
        let reach = (Th.minTap - Th.navPill) / 2
        return WrapRows(spacing: Th.s8) {
            ForEach(model.taste.picks, id: \.artistId) { p in
                Button {
                    model.taste.unpick(p.artistId)
                } label: {
                    HStack(spacing: Th.s6) {
                        Text(p.name).style(Th.button, Th.inverse).lineLimit(1)
                        Glyph(icon: .close, size: Th.iconXs, color: Th.inverse.opacity(Th.autoplayRow))
                    }
                    .padding(.horizontal, Th.navPillPad)
                    .frame(minHeight: Th.navPill)
                    .background(Th.text, in: Capsule())
                    .padding(.vertical, reach)
                    .contentShape(Rectangle())
                    .padding(.vertical, -reach)
                }
                .buttonStyle(BareButton())
                .accessibilityLabel("Remove \(p.name)")
            }
        }
    }

    /// "Find another artist": `fill-1`, a `line-2` border that turns `fill-3` with the keyboard in it.
    private var field: some View {
        HStack(spacing: Th.searchGap) {
            Glyph(icon: .search, size: Th.iconSearch, color: Th.text3)
            TextField("", text: Binding(get: { model.taste.query }, set: { model.query($0) }),
                      prompt: Text("Find another artist").foregroundStyle(Th.text3))
                .font(Th.font(Th.body))
                .foregroundStyle(Th.text)
                .textInputAutocapitalization(.words)
                .autocorrectionDisabled()
                .submitLabel(.search)
                .focused($typing)
                .onSubmit { typing = false }
                .accessibilityLabel("Find another artist")
                .accessibilityIdentifier("onboarding-find-artist")
        }
        .padding(.horizontal, Th.s12)
        .frame(minHeight: Th.minTap)
        .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rField))
        .overlay(RoundedRectangle(cornerRadius: Th.rField).strokeBorder(typing ? Th.fill3 : Th.line2, lineWidth: Th.lineW))
        .contentShape(Rectangle())
        .onTapGesture { typing = true }
    }

    @ViewBuilder private var grid: some View {
        switch model.taste.grid {
        case .failed: note("Tapedeck couldn't load artists. Search for one above.")
        case .noneFound(let q): note("No artists found for “\(q)”.")
        case .empty: note("Search for an artist above.")
        case .loading: tiles((0..<TastePicks.cardLimit).map { Card(id: "loading-\($0)", artist: nil) })
        case .cards(let cards):
            tiles(cards.enumerated().map { Card(id: $0.element.artistId ?? "card-\($0.offset)", artist: $0.element) })
        }
    }

    private struct Card: Identifiable {
        let id: String
        let artist: Track?
    }

    private func note(_ s: String) -> some View {
        Text(s).style(Th.secondary, Th.text2).multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.vertical, Th.s24)
    }

    /// Three columns of 104 pt tiles: the Mac's twelve cards, four rows of three.
    private func tiles(_ cards: [Card]) -> some View {
        let columns = Array(repeating: GridItem(.flexible(), spacing: Th.pickColGap), count: Th.pickCols390)
        let somePicked = !model.taste.picks.isEmpty
        return LazyVGrid(columns: columns, spacing: Th.pickRowGap) {
            ForEach(cards) { card in
                if let a = card.artist {
                    let on = a.artistId.map { model.taste.picked($0) } ?? false
                    ArtistTile(artist: a, on: on, dim: !on && somePicked) { model.taste.toggle(a) }
                } else {
                    ArtistTileSkeleton()
                }
            }
        }
        .animation(.easeOut(duration: Th.motionSkeleton), value: cards.map(\.id))
    }
}

/// An artist to pick: a round 84 pt photo and the name. Picked, it has an accent ring in a soft halo and a check.
/// Once something is picked, the others dim.
private struct ArtistTile: View {
    let artist: Track
    let on: Bool
    let dim: Bool
    let tap: () -> Void

    var body: some View {
        let box = Th.pickPhoto + 2 * Th.pickHalo
        let ring = Th.pickPhoto + 2 * Th.pickRing
        Button(action: tap) {
            VStack(spacing: Th.s4) {
                ZStack {
                    if on {
                        Circle().fill(Th.accentHalo).frame(width: box, height: box)
                        Circle().fill(Th.accent).frame(width: ring, height: ring)
                    }
                    Cover(url: artist.cover, px: 320, size: Th.pickPhoto, radius: Th.pickPhoto / 2)
                        .opacity(dim ? Th.pickDim : 1)
                }
                .frame(width: box, height: box)
                .overlay(alignment: .bottomTrailing) {
                    if on {
                        Glyph(icon: .check, size: Th.iconPager, color: Th.accentInk)
                            .frame(width: Th.pickCheck, height: Th.pickCheck)
                            .background(Th.accent, in: Circle())
                            .overlay(Circle().strokeBorder(Th.checkRing, lineWidth: Th.lineW))
                            .padding(Th.pickHalo - Th.pickRing)
                    }
                }
                Text(artist.title).style(Th.label, dim ? Th.text2 : Th.text).lineLimit(1)
            }
            .frame(width: Th.pickTileW)
            .contentShape(Rectangle())
        }
        .buttonStyle(BareButton())
        .accessibilityLabel(artist.title)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// A tile that is still loading: the photo's circle and the name's bar.
private struct ArtistTileSkeleton: View {
    var body: some View {
        let box = Th.pickPhoto + 2 * Th.pickHalo
        VStack(spacing: Th.s4) {
            Skel(w: Th.pickPhoto, h: Th.pickPhoto, r: Th.pickPhoto / 2).frame(width: box, height: box)
            Skel(w: Th.skelCard2 / 2, h: Th.skelLine2H, r: Th.rCoverXs).frame(height: Th.label.line)
        }
        .frame(width: Th.pickTileW)
        .accessibilityHidden(true)
    }
}
