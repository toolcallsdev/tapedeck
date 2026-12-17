import SwiftUI
import UIKit

/// The Mac app's one theme (`player/ui/src/theme.rs`). Names match the Rust constants so a change there is easy to
/// copy here. Values are copied, not approximated.
enum Th {
    // MARK: colours
    /// iPhone: Spotify's near-black page (`#121212`), not the Mac's blue-black (ios-parity design, `Design/DS.swift`).
    static let base = hex(0x121212)
    /// Window tint with no cover art.
    static let fallbackA = hex(0x121212)
    static let fallbackB = hex(0x121212)
    static let panel = Color(.sRGB, red: 8 / 255, green: 10 / 255, blue: 11 / 255, opacity: 0.62)
    static let solid = hex(0x17191A)
    static let solid2 = hex(0x1F2223)
    static let fill1 = white(0.06)
    static let fill2 = white(0.10)
    static let fill3 = white(0.15)
    static let line = white(0.07)
    static let line2 = white(0.12)
    static let scrim = Color(.sRGB, red: 4 / 255, green: 6 / 255, blue: 7 / 255, opacity: 0.56)
    static let text = hex(0xF5F6F6)
    static let text2 = hex(0xA7A7A7)
    /// Only inside a panel, pane or capsule (about 4.5:1 there).
    static let text3 = text.opacity(0.50)
    static let inverse = base
    static let accent = hex(0x5FD4A8)
    static let accentInk = hex(0x06241A)
    static let danger = hex(0xF0766E)
    static let warn = hex(0xE8B45A)
    static let rail = white(0.16)
    static let lyricFar = text.opacity(0.34)
    static let coverMissing = white(0.05)
    static let skeleton = [white(0.05), white(0.11), white(0.05)]
    static let chipAlpha = 0.13
    /// Offline banner fill and border (`.banner`).
    static let bannerBg = Color(.sRGB, red: 232 / 255, green: 180 / 255, blue: 90 / 255, opacity: 0.12)
    static let bannerLine = Color(.sRGB, red: 232 / 255, green: 180 / 255, blue: 90 / 255, opacity: 0.25)
    /// How far a pressed white button moves toward `base`.
    static let pressedMix = 0.12
    /// Lowest point of the skeleton pulse (1 → 0.6 → 1), and how long it takes each way.
    static let skeletonLow = 0.6
    static let motionSkeleton = 0.2
    /// Opacity of a disabled control.
    static let disabled = 0.4
    /// iPhone only: a control with no surface of its own, while a finger is on it.
    static let pressed = 0.6
    /// `SHADOW_TOAST` (menus and toasts): 18 down, 44 of blur, black at 55%.
    static let shadowToast: (y: CGFloat, blur: CGFloat, a: Double) = (18, 44, 0.55)

    /// The window background: `linear-gradient(150deg, a 0%, b 46%, base 100%)`.
    static func window(_ a: Color = fallbackA, _ b: Color = fallbackB) -> LinearGradient {
        // 150deg in CSS points down and to the left; start top-right, end bottom-left... CSS angles run clockwise from
        // "to top", so 150deg ends at bottom, a little left of centre.
        let r = 150.0 * .pi / 180
        let dx = sin(r) / 2, dy = -cos(r) / 2
        return LinearGradient(stops: [.init(color: a, location: 0), .init(color: b, location: 0.46), .init(color: base, location: 1)],
                               startPoint: UnitPoint(x: 0.5 - dx, y: 0.5 - dy), endPoint: UnitPoint(x: 0.5 + dx, y: 0.5 + dy))
    }

    // MARK: type (size, line height) as in the Rust type table
    enum Cut: String { case regular = "Geist-Regular", medium = "Geist-Medium", semibold = "Geist-SemiBold", mono = "GeistMono-Regular", monoMedium = "GeistMono-Medium" }
    struct TypeStyle { let size: CGFloat; let line: CGFloat; let cut: Cut }
    static let pageTitle390 = TypeStyle(size: 28, line: 31, cut: .semibold)
    static let loginTitle = TypeStyle(size: 24, line: 27, cut: .semibold)
    static let loginBrand = TypeStyle(size: 18, line: 24, cut: .semibold)
    static let section = TypeStyle(size: 17, line: 24, cut: .semibold)
    static let emptyTitle = TypeStyle(size: 16, line: 22, cut: .semibold)
    static let brand = TypeStyle(size: 15, line: 21, cut: .semibold)
    static let body = TypeStyle(size: 14, line: 20, cut: .regular)
    static let title = TypeStyle(size: 14, line: 20, cut: .medium)
    static let button = TypeStyle(size: 13.5, line: 20, cut: .medium)
    static let bodySm = TypeStyle(size: 13.5, line: 19, cut: .regular)
    static let titleSm = TypeStyle(size: 13.5, line: 19, cut: .medium)
    static let secondary = TypeStyle(size: 13, line: 18, cut: .regular)
    static let buttonSm = TypeStyle(size: 13, line: 18, cut: .medium)
    static let label = TypeStyle(size: 12.5, line: 17, cut: .medium)
    static let secondarySm = TypeStyle(size: 12.5, line: 17, cut: .regular)
    static let labelSm = TypeStyle(size: 12, line: 17, cut: .medium)
    static let num = TypeStyle(size: 12, line: 12, cut: .mono)
    static let monoField = TypeStyle(size: 13.5, line: 20, cut: .mono)
    static let caption = TypeStyle(size: 12, line: 17, cut: .regular)
    /// The web player's tab label (`.p-tabs a`: 500 11px/13px).
    static let pTab = TypeStyle(size: 11, line: 13, cut: .medium)
    /// iPhone only: text typed into a field. 16 pt, the size iOS expects for input; the Mac types at `body` (14).
    static let input = TypeStyle(size: 16, line: 22, cut: .regular)
    static let monoInput = TypeStyle(size: 16, line: 22, cut: .mono)

    // MARK: spacing and radii
    static let s2: CGFloat = 2, s4: CGFloat = 4, s6: CGFloat = 6, s8: CGFloat = 8, s12: CGFloat = 12, s14: CGFloat = 14
    static let s16: CGFloat = 16, s18: CGFloat = 18, s20: CGFloat = 20, s24: CGFloat = 24, s28: CGFloat = 28
    static let sectionGap: CGFloat = 28, shelfGap: CGFloat = 18
    static let rCoverSm: CGFloat = 6, rCoverMd: CGFloat = 7, rIconButton: CGFloat = 9, rRow: CGFloat = 10, rField: CGFloat = 10
    static let rShelfCover: CGFloat = 12, rBanner: CGFloat = 12
    static let rCmdRow: CGFloat = 8
    static let rBox: CGFloat = 14, rPanel: CGFloat = 16, rCapsule: CGFloat = 20, rFullCover: CGFloat = 20, rPill: CGFloat = 999
    static let fieldH: CGFloat = 40, buttonH: CGFloat = 32, buttonSmH: CGFloat = 28, coverShelf: CGFloat = 160
    static let lineW: CGFloat = 1
    static let iconLogo: CGFloat = 21, icon: CGFloat = 18, iconSm: CGFloat = 16, iconXs: CGFloat = 14

    // Component metrics, as the Mac app sets them.
    static let brandGap: CGFloat = 9, hintGap: CGFloat = 7, pillPad: CGFloat = 14, pillPadSm: CGFloat = 11
    static let captionGap: CGFloat = 10, captionLineGap: CGFloat = 1
    static let chipH: CGFloat = 22, chipGap: CGFloat = 5, iconChip: CGFloat = 13
    static let bannerH: CGFloat = 44, bannerPadL: CGFloat = 16, bannerPadR: CGFloat = 10, bannerGap: CGFloat = 10
    /// Menus (`menu_box`, `menu_row`) and settings rows (`.set`).
    static let menuW: CGFloat = 220, menuRow: CGFloat = 34, rowPadX: CGFloat = 10, paneRowGap: CGFloat = 11, lineGap: CGFloat = 3
    static let settingsRow: CGFloat = 56, settingsPadY: CGFloat = 9, settingsPadX: CGFloat = 16, settingsIconW: CGFloat = 20
    static let sectLineGap: CGFloat = 4
    /// Login card.
    static let loginW: CGFloat = 400, loginPad: CGFloat = 26, loginPadBottom: CGFloat = 24, loginBrandGap: CGFloat = 22
    static let labelTop: CGFloat = 14, labelGap: CGFloat = 6, loginButtonGap: CGFloat = 20, loginHintGap: CGFloat = 16
    /// Empty state: icon, space under it, title to its line, widest line, space before the button, lift off centre.
    static let iconEmpty: CGFloat = 34, emptyIconGap: CGFloat = 14, emptyGap: CGFloat = 6, emptyLineW: CGFloat = 320
    static let emptyButtonGap: CGFloat = 18, emptyLift: CGFloat = 30
    /// Skeleton blocks: title bar, the two text lines of a row, the two caption lines of a card.
    static let skelTitleW: CGFloat = 150, skelTitleH: CGFloat = 18, skelLine1: CGFloat = 220, skelLineStep: CGFloat = 30
    static let skelLine1H: CGFloat = 12, skelLine2: CGFloat = 120, skelLine2H: CGFloat = 11
    static let skelCard1: CGFloat = 120, skelCard2: CGFloat = 90
    /// The note glyph in a missing cover, as a share of the cover's size.
    static let coverNote: CGFloat = 0.25

    // The 390 px layout (`player/ui/src/view/narrow.rs`).
    static let coverShelf390: CGFloat = 148, coverRow390: CGFloat = 44, quickRow390: CGFloat = 56
    static let quickRows390 = 4
    static let header390: CGFloat = 52, headerPadL390: CGFloat = 16, headerPadR390: CGFloat = 12
    static let touch: CGFloat = 40, icon390: CGFloat = 20, iconCapsule390: CGFloat = 22
    /// The round white play / pause of the Mac's capsule (`PLAY_CAPSULE`) and its glyph (`ICON_PLAY_SMALL`).
    static let playCapsule: CGFloat = 38, iconPlaySmall: CGFloat = 17
    static let capsuleH390: CGFloat = 60, capsuleBottom390: CGFloat = 12, capsuleSide390: CGFloat = 10
    static let navPill390: CGFloat = 36, navPillPad: CGFloat = 13
    static let coverCapsule390: CGFloat = 42, capsuleLine390: CGFloat = 2
    /// The cover in the iOS 26 tab bar's accessory, which the system makes about 48 pt tall.
    static let accessoryCover: CGFloat = 32
    static let shelfGap390: CGFloat = 14, pageInset390: CGFloat = 16
    static let titleTop390: CGFloat = 18, titleGap390: CGFloat = 16, quickGap390: CGFloat = 22, shelfGapY390: CGFloat = 24

    // The web player's phone dock (`src/tapedeck/web/style.css`, `.p-dock` and the rules after it): a glass pill of tabs
    // with a round Search button beside it, and the mini-player capsule above them.
    /// `.p-glass`: `solid-2` at 90% over a 12 px blur, a `line-2` border and two shadows.
    static let pGlass = Color(.sRGB, red: 31 / 255, green: 34 / 255, blue: 35 / 255, opacity: 0.90)
    static let pGlassShadows: [(y: CGFloat, blur: CGFloat, a: Double)] = [(10, 24, 0.45), (2, 6, 0.35)]
    /// `.p-dock`: 16 from each side, 28 of fade above, and `max(safe area - 12, 12)` under the bar.
    static let pDockSide: CGFloat = 16, pDockTop: CGFloat = 28, pDockLift: CGFloat = 12
    /// The fade behind the dock: `base` at 0, 80, 98 and 100% opacity.
    static let pDockFade: [(a: Double, at: CGFloat)] = [(0, 0), (0.80, 0.30), (0.98, 0.62), (1, 1)]
    /// `.p-bar`, `.p-tabs`, `.p-round`.
    static let pBarGap: CGFloat = 10, pTabsH: CGFloat = 56, pTabsPad: CGFloat = 4, pTabGap: CGFloat = 2, pTabIcon: CGFloat = 22
    static let pRound: CGFloat = 56, pRoundIcon: CGFloat = 23
    /// `.p-capsule`: 58 high, radius 20, a 42 cover with radius 12, 44 pt buttons, a 2 px line 20 from each end.
    static let pCapsuleH: CGFloat = 58, pCapsuleGap: CGFloat = 8, pCapsulePadL: CGFloat = 8, pCapsulePadR: CGFloat = 6
    static let pCapsuleItemGap: CGFloat = 4, pCapsuleTextGap: CGFloat = 11, pProgInset: CGFloat = 20
    /// A sheet from the bottom (`.p-acct`: radius 24) and the song at its top (`.p-mh`: a 48 cover).
    static let rSheet: CGFloat = 24, sheetCover: CGFloat = 48
    /// iPhone only: the height of a song's "more" sheet with one row.
    /// The song sheet: the song, a rule, then three rows (Play next, Add to queue, Copy link).
    static let sheetH: CGFloat = s28 + sheetCover + 2 * s12 + lineW + 3 * minTap + s24
    /// `.p-rb`: the round back button of a page behind another (36, on `fill-2` with a `line-2` border, a 17 icon).
    static let pNavH: CGFloat = 44, pRoundButton: CGFloat = 36, pRoundButtonIcon: CGFloat = 17

    /// iPhone only: a text field and the Sign in button are 48 pt high (the Mac's `FIELD_H` is 40, for a pointer).
    static let field390: CGFloat = 48
    /// iPhone only: the least distance of the sign-in wordmark below the safe area: centred in the 52 pt band where
    /// the signed-in header draws the logo. The form sits lower on a tall screen (`LoginView.top`), at a distance
    /// fixed from the empty form, so a line that appears under a field never moves the wordmark or the fields above it.
    static let loginTop390: CGFloat = (header390 - loginBrand.line) / 2
    /// iPhone only: the smallest tap target. The Mac's `touch` (40) is the drawn box; the hit area is this.
    static let minTap: CGFloat = 44
    /// The font of a row of the type table. It grows with the Dynamic Type setting; at the default setting it is
    /// the Mac app's size.
    /// iPhone: SF Pro (SF Mono for numbers) at the type table's size, grown with Dynamic Type. The phone follows
    /// Spotify's and Apple Music's system type now, not the Mac app's Geist (owner, 2026-12-17).
    static func font(_ t: TypeStyle) -> Font {
        let size = UIFontMetrics(forTextStyle: .body).scaledValue(for: t.size)
        switch t.cut {
        case .regular: return .system(size: size, weight: .regular)
        case .medium: return .system(size: size, weight: .medium)
        case .semibold: return .system(size: size, weight: .bold)
        case .mono: return .system(size: size, weight: .regular).monospacedDigit()
        case .monoMedium: return .system(size: size, weight: .medium).monospacedDigit()
        }
    }
    /// How much taller one line of `t` draws here than the Mac's line height, on each side. Geist's own line is 1.3
    /// of its size (ascender 1005, descender 295 per 1000), so a 28 pt title draws 36.4 pt high where the Mac's line
    /// is 31. Padding less this much puts the text where the Mac puts it.
    static func lineTrim(_ t: TypeStyle) -> CGFloat {
        let f = UIFont.systemFont(ofSize: t.size)
        return max(0, (f.lineHeight - t.line) / 2)
    }

    private static func hex(_ v: UInt32) -> Color {
        Color(.sRGB, red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }
    private static func white(_ a: Double) -> Color { Color(.sRGB, white: 1, opacity: a) }
}

/// Phosphor icon code points, as in the Mac app's `theme::icon`.
enum Icon: Character {
    case vinyl = "\u{ecac}", heart = "\u{e2a8}", play = "\u{e3d0}", pause = "\u{e39e}"
    case skipBack = "\u{e5a4}", skipForward = "\u{e5a6}", search = "\u{e30c}", user = "\u{e4c2}"
    case refresh = "\u{e036}", download = "\u{e20c}", more = "\u{e1fe}", queue = "\u{e6ac}"
    case plus = "\u{e3d4}", radio = "\u{e77e}", disc = "\u{e564}", close = "\u{e4f6}"
    case note = "\u{e33c}", warning = "\u{e4e0}", check = "\u{e182}", signOut = "\u{e42a}"
    case caretLeft = "\u{e138}", caretRight = "\u{e13a}", caretDown = "\u{e136}"
    case musicNotes = "\u{e340}", sparkle = "\u{e6a2}", listChecks = "\u{eadc}", link = "\u{e2e2}"
    case userCircle = "\u{e4c4}", shieldCheck = "\u{e40c}", clockBack = "\u{e1a0}", hardDrives = "\u{e2a0}"
    case export = "\u{eaf0}", eyeSlash = "\u{e224}"
    case speakerNone = "\u{e44e}", speakerHigh = "\u{e44a}", moon = "\u{e330}", list = "\u{e2f0}"
    case shuffle = "\u{e422}", infinity = "\u{e634}", quotes = "\u{e660}", timer = "\u{e492}"
    /// repeat and repeat-once (Phosphor 2: `ph-repeat` U+E3F6, `ph-repeat-once` U+E3F8, as in the web player's CSS).
    case repeatAll = "\u{e3f6}", repeatOnce = "\u{e3f8}"
    /// identification-card (Phosphor 2: `ph-identification-card`, U+E2C8).
    case idCard = "\u{e2c8}"
}

extension Text {
    /// Text in a row of the Mac app's type table.
    func style(_ t: Th.TypeStyle, _ c: Color = Th.text) -> some View {
        font(Th.font(t)).foregroundStyle(c).lineSpacing(max(0, t.line - t.size * 1.2))
    }
}

/// A Phosphor icon at `size` points.
struct Glyph: View {
    let icon: Icon
    var size: CGFloat = 18
    var fill = false
    var color: Color = Th.text
    var body: some View {
        Text(String(icon.rawValue)).font(.custom(fill ? "Phosphor-Fill" : "Phosphor", fixedSize: size)).foregroundStyle(color)
            .accessibilityHidden(true)
    }
}
