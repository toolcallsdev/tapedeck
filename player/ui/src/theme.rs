//! The design system from `design/final/tokens.md` (rendered by `design/final/src/app.css`):
//! colour, type, spacing, radii, borders, shadows, motion, fonts and icons.
//! Screens take every colour and size from here, never from raw numbers.

use iced::font::Weight;
use iced::gradient::Linear;
use iced::{Background, Border, Color, Font, Gradient, Radians, Shadow, Vector, border};

// ---------------------------------------------------------------- colour

const fn hex(v: u32) -> Color {
    Color::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
const fn white(a: f32) -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, a)
}
const fn text_a(a: f32) -> Color {
    Color::from_rgba8(245, 246, 246, a)
}

/// The window behind the panels (Spotify desktop: black, with `#121212` panels on it).
pub const BASE: Color = hex(0x000000);
/// Window tint when there is no cover (nothing playing, login, greyscale art).
pub const FALLBACK_A: Color = hex(0x1B2427);
pub const FALLBACK_B: Color = hex(0x0F1416);

pub const PANEL: Color = hex(0x121212);
/// Menus, the command pane, raised boxes; and a hovered or raised control on them.
pub const SOLID: Color = hex(0x242424);
pub const SOLID_2: Color = hex(0x2A2A2A);
pub const SOLID_3: Color = hex(0x3A3A3A);
/// The top bar's search field and Home button.
pub const FIELD: Color = hex(0x1F1F1F);
pub const FIELD_HOVER: Color = hex(0x2A2A2A);
/// A shelf card under the pointer, and pressed.
pub const CARD_HOVER: Color = white(0.07);
pub const CARD_HELD: Color = white(0.03);
pub const FILL_1: Color = white(0.06);
pub const FILL_2: Color = white(0.10);
pub const FILL_3: Color = white(0.15);
pub const LINE: Color = white(0.07);
pub const LINE_2: Color = white(0.12);
pub const SCRIM: Color = Color::from_rgba8(4, 6, 7, 0.56);

pub const TEXT: Color = hex(0xFFFFFF);
pub const TEXT_2: Color = text_a(0.70);
/// Only inside a panel, pane or capsule (about 4.5:1 there).
pub const TEXT_3: Color = text_a(0.55);
pub const INVERSE: Color = hex(0x0A0A0A);

pub const ACCENT: Color = hex(0x5FD4A8);
/// The accent under the pointer.
pub const ACCENT_BRIGHT: Color = hex(0x74E3BA);
/// A liked song's heart (React Bits' PulseHeart).
pub const HEART: Color = hex(0xFF4D6D);
pub const ACCENT_INK: Color = hex(0x06241A);
pub const DANGER: Color = hex(0xF0766E);
pub const WARN: Color = hex(0xE8B45A);

/// Seek and volume rail behind the played part (`.track` in app.css).
pub const RAIL: Color = white(0.16);
/// Command pane footer strip.
pub const FOOTER: Color = white(0.025);
/// Keycap fill and label.
pub const KEYCAP: Color = FILL_2;
/// Keycap on a white (primary) button.
pub const KEYCAP_ON_PRIMARY: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.12);
/// Keycap label on a white (primary) button: `inverse` at 70 %.
pub const KEYCAP_INK_ON_PRIMARY: Color = Color::from_rgba8(12, 14, 15, 0.7);
/// Switch knob when on (`#fff`).
pub const KNOB_ON: Color = white(1.0);
/// Selected text in fields: `accent` at 35 %.
pub const SELECTION: Color = Color::from_rgba8(0x5F, 0xD4, 0xA8, 0.35);
/// How far a pressed white button moves toward `base`.
pub const PRESSED_MIX: f32 = 0.12;
/// Cover loading shimmer stops and the missing-cover box.
pub const SKELETON: [Color; 3] = [white(0.05), white(0.11), white(0.05)];
pub const COVER_MISSING: Color = white(0.05);
/// Chip fills: the state colour at 13% (`.chip.ok / .bad / .warn`).
pub const CHIP_ALPHA: f32 = 0.13;
/// A row whose song failed (`rgba(240,118,110,.08)`).
pub const ERROR_ROW: Color = Color::from_rgba8(240, 118, 110, 0.08);
/// Cover opacity on a failed row.
pub const ERROR_COVER: f32 = 0.5;
/// Offline banner fill and border (`.banner`).
pub const BANNER_BG: Color = Color::from_rgba8(232, 180, 90, 0.12);
pub const BANNER_LINE: Color = Color::from_rgba8(232, 180, 90, 0.25);
/// Opacity of the last feed while the server is unreachable.
pub const OFFLINE_DIM: f32 = 0.4;
/// Lowest point of the skeleton pulse (1 → 0.6 → 1).
pub const SKELETON_LOW: f32 = 0.6;
/// Opacity of a disabled control, and of Autoplay rows on the Queue page.
pub const DISABLED: f32 = 0.4;
pub const AUTOPLAY_ROW: f32 = 0.6;

/// `c` with its alpha multiplied by `a` (fades whole groups of widgets).
pub fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

/// The window background: `linear-gradient(150deg, a 0%, b 46%, base 100%)`.
pub fn window(a: Color, b: Color) -> Background {
    Background::Gradient(Gradient::Linear(
        Linear::new(Radians(150f32.to_radians())).add_stop(0.0, a).add_stop(0.46, b).add_stop(1.0, BASE),
    ))
}

/// `c` made `k` times brighter (a page header is a lifted version of its cover's colour).
pub fn lift(c: Color, k: f32) -> Color {
    Color { r: (c.r * k).min(1.0), g: (c.g * k).min(1.0), b: (c.b * k).min(1.0), a: c.a }
}

/// Top to bottom, from `a` to `b`.
pub fn down(a: Color, b: Color) -> Background {
    Background::Gradient(Gradient::Linear(Linear::new(Radians(180f32.to_radians())).add_stop(0.0, a).add_stop(1.0, b)))
}

fn tile(a: u32, b: u32) -> Background {
    Background::Gradient(Gradient::Linear(Linear::new(Radians(135f32.to_radians())).add_stop(0.0, hex(a)).add_stop(1.0, hex(b))))
}
/// Liked Songs and Downloads: a colour of their own in the library and on their pages.
pub fn liked_tile() -> Background {
    tile(0x5B2BE0, 0xC9A7F5)
}
pub fn downloads_tile() -> Background {
    tile(0x0E6B4E, 0x5FD4A8)
}
/// The row that leads back to a signed-out Audiobookshelf.
pub fn books_tile() -> Background {
    tile(0x8A4B12, 0xF2B84B)
}
pub const LIKED_HUE: Color = hex(0x4F3A94);
pub const DOWNLOADS_HUE: Color = hex(0x1D5C48);
/// A header whose cover is grey, or not loaded yet.
pub const GREY_HUE: Color = hex(0x4A4A4A);

/// Cover loading: 3-stop horizontal shimmer.
pub fn skeleton() -> Background {
    Background::Gradient(Gradient::Linear(
        Linear::new(Radians(90f32.to_radians()))
            .add_stop(0.0, SKELETON[0])
            .add_stop(0.5, SKELETON[1])
            .add_stop(1.0, SKELETON[2]),
    ))
}

// ---------------------------------------------------------------- fonts and type

pub const SANS: Font = Font::with_name("Geist");
pub const SANS_MEDIUM: Font = Font { weight: Weight::Medium, ..SANS };
pub const SANS_SEMIBOLD: Font = Font { weight: Weight::Semibold, ..SANS };
pub const SANS_BOLD: Font = Font { weight: Weight::Bold, ..SANS };
pub const SANS_BLACK: Font = Font { weight: Weight::Black, ..SANS };
/// Wrapped's wide, heavy numbers and titles.
pub const WIDE: Font = Font { weight: Weight::Black, stretch: iced::font::Stretch::Expanded, ..Font::with_name("Archivo Expanded") };
pub const MONO: Font = Font::with_name("Geist Mono");
pub const ICONS: Font = Font::with_name("Phosphor");
pub const ICONS_FILL: Font = Font::with_name("Phosphor-Fill");

/// Every font file the app draws with (OFL / MIT; licences sit next to them).
pub const FONTS: [&[u8]; 10] = [
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../assets/fonts/Geist-Black.ttf"),
    include_bytes!("../assets/fonts/Archivo-ExpandedBlack.ttf"),
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../assets/fonts/Phosphor.ttf"),
    include_bytes!("../assets/fonts/Phosphor-Fill.ttf"),
];

/// One row of the type table: size, line height (px) and cut.
#[derive(Debug, Clone, Copy)]
pub struct Type {
    pub size: f32,
    pub line: f32,
    pub font: Font,
}

const fn ty(size: f32, line: f32, font: Font) -> Type {
    Type { size, line, font }
}

pub const HERO: Type = ty(44.0, 48.0, SANS_BLACK);
/// A page's huge title (playlist, album, artist, profile), largest first: the first that fits one line is used.
pub const TITLES: [Type; 4] = [ty(88.0, 96.0, SANS_BLACK), ty(68.0, 76.0, SANS_BLACK), ty(52.0, 58.0, SANS_BLACK), ty(38.0, 44.0, SANS_BLACK)];
pub const LYRIC_CURRENT: Type = ty(34.0, 42.0, SANS_BOLD);
pub const LYRIC: Type = ty(28.0, 35.0, SANS_BOLD);
pub const PAGE_TITLE: Type = ty(30.0, 34.0, SANS_BOLD);
pub const FULL_TITLE: Type = ty(26.0, 31.0, SANS_SEMIBOLD);
pub const COLUMN_TITLE: Type = ty(20.0, 24.0, SANS_SEMIBOLD);
/// Command pane detail title (19 / 1.2, from app.css `.cmd .det .h b`).
pub const DETAIL_TITLE: Type = ty(19.0, 23.0, SANS_SEMIBOLD);
pub const COMMAND_FIELD: Type = ty(18.0, 25.0, SANS);
pub const SECTION: Type = ty(22.0, 28.0, SANS_BOLD);
/// Panel titles (Your Library, Queue) and home's shortcut tiles.
pub const PANEL_TITLE: Type = ty(16.0, 22.0, SANS_BOLD);
/// The song's name in the Now playing panel.
pub const TOP_LINE: Type = ty(22.0, 28.0, SANS_BOLD);
pub const TILE: Type = ty(14.0, 19.0, SANS_SEMIBOLD);
/// Full-screen artist line (16 px in app.css `.fs .meta .t span`).
pub const FULL_SUB: Type = ty(16.0, 22.0, SANS);
/// Wordmark next to the logo.
pub const BRAND: Type = ty(15.0, 21.0, SANS_SEMIBOLD);
pub const BODY: Type = ty(14.0, 20.0, SANS);
pub const TITLE: Type = ty(15.0, 21.0, SANS_MEDIUM);
pub const BUTTON: Type = ty(13.5, 20.0, SANS_MEDIUM);
pub const BODY_SM: Type = ty(13.5, 19.0, SANS);
/// Row title in the Now Playing column's Up next list.
pub const TITLE_SM: Type = ty(13.5, 19.0, SANS_MEDIUM);
pub const SECONDARY: Type = ty(13.0, 18.0, SANS);
pub const BUTTON_SM: Type = ty(13.0, 18.0, SANS_MEDIUM);
pub const LABEL: Type = ty(12.5, 17.0, SANS_MEDIUM);
pub const SECONDARY_SM: Type = ty(12.5, 17.0, SANS);
pub const LABEL_SM: Type = ty(12.0, 17.0, SANS_MEDIUM);
pub const NUM: Type = ty(12.5, 16.0, SANS);
pub const KEYCAP_T: Type = ty(11.0, 11.0, SANS_MEDIUM);
/// Search page top result name (22 / 600, −0.025em).
pub const TOP_RESULT: Type = ty(30.0, 36.0, SANS_BOLD);
/// Login card title (24 px h1) and the wordmark above the card (18 px).
pub const LOGIN_TITLE: Type = ty(24.0, 27.0, SANS_SEMIBOLD);
pub const LOGIN_BRAND: Type = ty(18.0, 24.0, SANS_SEMIBOLD);
/// Empty-state title (16 / 600).
pub const EMPTY_TITLE: Type = ty(16.0, 22.0, SANS_SEMIBOLD);
/// Narrow layout: page title (28), now-playing title (22), lyric lines (20 / 1.25), artist line (15).
pub const PAGE_TITLE_390: Type = ty(28.0, 31.0, SANS_SEMIBOLD);
pub const NP_TITLE_390: Type = ty(22.0, 26.0, SANS_SEMIBOLD);
pub const LYRIC_390: Type = ty(20.0, 25.0, SANS_SEMIBOLD);
pub const NP_SUB_390: Type = ty(15.0, 21.0, SANS);
/// Mono addresses and commands in body text (13 to 13.5 px).
pub const MONO_BODY: Type = ty(13.0, 18.0, MONO);
/// Small regular text: the "2 of 6" next to the onboarding dots.
pub const CAPTION: Type = ty(12.0, 17.0, SANS);

// ---------------------------------------------------------------- spacing, radii, sizes

pub const S2: f32 = 2.0;
pub const S4: f32 = 4.0;
pub const S6: f32 = 6.0;
pub const S8: f32 = 8.0;
pub const S12: f32 = 12.0;
pub const S14: f32 = 14.0;
pub const S16: f32 = 16.0;
pub const S18: f32 = 18.0;
pub const S20: f32 = 20.0;
pub const S24: f32 = 24.0;
pub const S28: f32 = 28.0;

pub const PANEL_INSET_L: f32 = 24.0;
pub const PANEL_INSET_R: f32 = 24.0;
/// Space between two covers of a shelf (the cards' own padding makes it; the cards touch).
pub const SHELF_GAP: f32 = 2.0 * CARD_PAD;
pub const SECTION_GAP: f32 = 24.0;

// The shell, measured from Spotify's desktop app.
/// Panel corners and the black gaps between them.
pub const R_SHELL: f32 = 8.0;
pub const SHELL_GAP: f32 = 8.0;
/// Top bar: its controls are centred on the traffic lights of a 52 pt macOS titlebar.
pub const BAR_ROW: f32 = 52.0;
pub const BAR_FIELD_H: f32 = 44.0;
pub const BAR_FIELD_W: f32 = 440.0;
pub const BAR_FIELD_MIN: f32 = 200.0;
/// Room for the traffic lights.
pub const LIGHTS_W: f32 = 84.0;
/// Your Library: open, and folded to its covers.
pub const SIDEBAR_W: f32 = 296.0;
pub const RAIL_W: f32 = 72.0;
/// The library folds to its covers in a window narrower than this.
pub const RAIL_BELOW: f32 = 1060.0;
pub const SIDE_ITEM: f32 = 64.0;
pub const SIDE_COVER: f32 = 48.0;
/// Queue / Now playing on the right.
pub const RIGHT_W: f32 = 320.0;
/// The player along the bottom.
pub const PLAYER_H: f32 = 80.0;
pub const PLAYER_COVER: f32 = 56.0;
pub const PLAYER_SIDE: f32 = 0.30;
pub const PLAYER_SEEK_MAX: f32 = 620.0;
pub const PLAYER_PLAY: f32 = 36.0;
pub const PLAYER_VOLUME: f32 = 112.0;
/// The volume slider leaves the bar in a window narrower than this.
pub const PLAYER_VOLUME_FROM: f32 = 960.0;
/// Home's shortcut tiles.
pub const TILE_H: f32 = 56.0;
pub const HOME_TILES: usize = 8;
/// A tile glyph's share of its square.
pub const TILE_GLYPH: f32 = 0.42;
/// Songs the right panel's queue lists (Edit opens the whole queue).
pub const RIGHT_ROWS: usize = 40;
/// An artist page's photo header.
pub const ARTIST_BAND_H: f32 = 360.0;
pub const TITLES_FIT: usize = TITLES.len();
pub const TILE_COLS_WIDE: f32 = 820.0;
pub const HOME_HELLO: f32 = 64.0;
/// Shelf cards.
pub const CARD_PAD: f32 = 12.0;
pub const R_CARD: f32 = 8.0;
pub const PLAY_ON_CARD: f32 = 48.0;
pub const PLAY_GLYPH: f32 = 0.42;
pub const SHELF_ARROW: f32 = 40.0;
pub const SHELF_FADE: f32 = 44.0;
/// One notch of a mouse wheel.
pub const WHEEL_LINE: f32 = 60.0;
/// Page headers: the tinted band behind the cover and title, its cover, and the row of round controls under it.
pub const BAND_H: f32 = 296.0;
pub const BAND_COVER: f32 = 208.0;
pub const BAND_PLAY: f32 = 56.0;
pub const BAND_CONTROLS: f32 = 100.0;
/// The bar that stays at the top once the header has scrolled away.
pub const STICKY_H: f32 = 64.0;
pub const STICKY_PLAY: f32 = 48.0;
// animate-ui's slider: thumb 16, 19 while held, stretched by 3/16 as it is thrown.
pub const THUMB: f32 = 16.0;
pub const THUMB_HELD: f32 = 19.0;
pub const THUMB_STRETCH: f32 = 3.0 / 16.0;
pub const SLIDER_H: f32 = 24.0;
pub const TRACK_H: f32 = 4.0;
/// A change larger than this share of the bar glides; smaller ones (playback) follow exactly.
pub const SLIDER_JUMP: f32 = 0.02;
pub const SEGMENT_H: f32 = 34.0;
pub const CHIP_TAB_H: f32 = 32.0;
/// PulseHeart shrinks to 30% before it bursts.
pub const HEART_DOT: f32 = 0.3;
/// The sung line sits this far down the lyrics (Apple Music).
pub const LYRIC_AT: f32 = 0.32;

pub const R_KEYCAP: f32 = 5.0;
pub const R_COVER_XS: f32 = 5.0;
pub const R_COVER_SM: f32 = 4.0;
pub const R_COVER_MD: f32 = 4.0;
pub const R_CMD_ROW: f32 = 4.0;
pub const R_ICON_BUTTON: f32 = 9.0;
pub const R_ROW: f32 = 6.0;
pub const R_FIELD: f32 = 10.0;
pub const R_SHELF_COVER: f32 = 6.0;
pub const R_BOX: f32 = 10.0;
pub const R_MENU: f32 = 6.0;
pub const R_PANEL: f32 = 16.0;
pub const R_CAPSULE: f32 = 20.0;
pub const R_PILL: f32 = 999.0;

pub const TOP_BAR: f32 = 56.0;
pub const R_TILE: f32 = 4.0;
/// The "Share playlist" card.
pub const SHEET_W: f32 = 480.0;
// Admin: four numbers across from this page width, one line of activity, a disk bar and when it warns.
pub const ADMIN_WIDE: f32 = 860.0;
pub const ADMIN_LINE: f32 = 40.0;
pub const METER_W: f32 = 120.0;
pub const DISK_HIGH: f32 = 0.85;
pub const DISK_FULL: f32 = 0.95;
// The full-screen player: the left side's share of the window and its inset, the cover's largest size, the height of
// everything under the cover, the lyrics' right margin (a share of the left side), and the veil over the blur.
pub const FULL_SIDE: f32 = 0.46;
pub const FULL_INSET: f32 = 48.0;
pub const FULL_MAX: f32 = 560.0;
pub const FULL_CONTROLS: f32 = 268.0;
pub const FULL_RIGHT: f32 = 0.10;
pub const FULL_VEIL: f32 = 0.42;
/// Lyrics take their large size from this window width.
pub const FULL_LYRIC_FROM: f32 = 1240.0;
/// Opacity of lines not being sung, and of lyrics without times.
pub const LYRIC_REST: f32 = 0.38;
pub const LYRIC_PLAIN: f32 = 0.85;
// Wrapped: Spotify Wrapped 2025's papers and inks, and its type in the cards' own units.
pub const WRAP_DARK: Color = hex(0x282729);
pub const WRAP_LIGHT: Color = hex(0xF0EFEB);
pub const WRAP_VIOLET: Color = hex(0x9A8CFF);
pub const WRAP_GOLD: Color = hex(0xE0B400);
pub const WRAP_RED: Color = hex(0xFF4B33);
pub const WRAP_KICKER: Type = ty(15.0, 20.0, SANS_BOLD);
pub const WRAP_BODY: Type = ty(17.0, 23.0, SANS_MEDIUM);
pub const WRAP_SMALL: Type = ty(12.5, 17.0, SANS_MEDIUM);
pub const WRAP_LIST: Type = ty(13.5, 18.0, SANS_BOLD);
pub const WRAP_ROW: Type = ty(16.0, 21.0, WIDE);
pub const WRAP_TITLE: Type = ty(20.0, 26.0, WIDE);
pub const WRAP_COVER: Type = ty(23.0, 27.0, WIDE);
pub const WRAP_NAME: Type = ty(27.0, 34.0, WIDE);
pub const STORY_CARD: f32 = 232.0;
pub const STORY_MARGIN: f32 = 64.0;
pub const STORY_MAX: f32 = 860.0;
/// A card stays this long before the story moves on.
pub const STORY_SECS: f32 = 7.0;
pub const NAV_PILL: f32 = 32.0;
pub const ICON_BUTTON: f32 = 32.0;
pub const SEARCH_H: f32 = 34.0;
pub const BUTTON_H: f32 = 32.0;
pub const BUTTON_SM_H: f32 = 28.0;
pub const KEYCAP_SIZE: f32 = 20.0;
pub const SEEK_H: f32 = 4.0;

// Component metrics off the spacing scale, as app.css sets them.
/// A subtitle beside a title sits this much lower, so both share a baseline.
pub const BASELINE_NUDGE: f32 = 3.0;
/// Gap between a title line and the line under it.
pub const LINE_GAP: f32 = 3.0;
/// Space above the first row of a page's scrolled list.
pub const LIST_TOP: f32 = 10.0;
/// Side padding inside pane rows and pane section labels (`.cmd .r`).
pub const ROW_PAD_X: f32 = 10.0;
/// Gap between glyph or cover, title and meta in a pane row.
pub const PANE_ROW_GAP: f32 = 11.0;
/// Widest a pane row title grows before it truncates.
pub const PANE_TITLE_MAX: f32 = 250.0;
/// Gap between a label and its keycaps, and inside pill buttons.
pub const HINT_GAP: f32 = 7.0;
pub const KEYCAP_GAP: f32 = 3.0;
/// Pill button side padding: regular and small.
pub const PILL_PAD: f32 = 14.0;
pub const PILL_PAD_SM: f32 = 11.0;
/// Top-bar nav pill side padding.
pub const NAV_PILL_PAD: f32 = 13.0;
/// Segmented control (pane kind filter, Lyrics / Up next): button padding and radius.
pub const SEGMENT_PAD_Y: f32 = 5.0;
pub const R_SEGMENT: f32 = 7.0;
/// Top-bar search pill: left and right padding, gap after the glyph.
pub const SEARCH_PAD_L: f32 = 13.0;
pub const SEARCH_PAD_R: f32 = 7.0;
pub const SEARCH_GAP: f32 = 9.0;
/// Logo to wordmark.
pub const BRAND_GAP: f32 = 9.0;
/// Dividers are 1 px lines; the top-bar one is 18 high.
pub const LINE_W: f32 = 1.0;
/// Keyboard focus outline: width, and its offset around a shelf cover.
pub const FOCUS_W: f32 = 2.0;
/// Shelf card: cover to caption, and between the caption's two lines.
pub const CAPTION_GAP: f32 = 10.0;
pub const CAPTION_LINE_GAP: f32 = 1.0;
/// Shelf title to its subtitle.
pub const SHELF_TITLE_GAP: f32 = 10.0;
/// Right padding of a Quick picks row.
pub const QUICK_PAD_R: f32 = 10.0;
/// Empty-state title to its line.
pub const EMPTY_GAP: f32 = 6.0;
pub const CAPSULE_GAP: f32 = 10.0;
/// Up next rows the empty command pane lists under Now playing.
pub const PANE_UPNEXT_ROWS: usize = 3;
pub const LYRIC_PAD: f32 = 96.0;
/// Queue page: "Now playing" label, Autoplay header, how far a lifted row shifts right,
/// the drop line, the drag handle and the number column.
pub const QUEUE_NOW_LABEL: f32 = 28.0;
pub const QUEUE_AUTOPLAY_HEAD: f32 = 44.0;
pub const DRAG_LIFT_X: f32 = 10.0;
pub const DROP_LINE: f32 = 2.0;
pub const HANDLE_W: f32 = 20.0;
pub const NUM_COL: f32 = 24.0;
/// Duration column in list and queue rows.
pub const TIME_COL: f32 = 44.0;
/// The same with hours in it, beside a book's seek rail.
pub const TIME_COL_BOOK: f32 = 56.0;
/// A book's jump buttons: the round arrow, as a share of a song's skip icon. The seconds in it, as shares of the arrow:
/// their size, and how far they stand from its middle, away from the arrowhead and down.
pub const JUMP: f32 = 1.6;
pub const JUMP_NUM: f32 = 0.32;
pub const JUMP_X: f32 = 0.02;
pub const JUMP_Y: f32 = 0.08;
/// The names under a book's title keep at least this share of their line.
pub const NAMES_MIN: f32 = 0.2;
/// What a book or a show is about: its type, and the longest line that reads well. A show without episodes says so in this height.
pub const ABOUT: Type = ty(14.5, 22.0, SANS);
pub const ABOUT_W: f32 = 640.0;
pub const EMPTY_H: f32 = 240.0;
/// Switch (Autoplay): track and knob.
pub const TOGGLE_W: f32 = 36.0;
pub const TOGGLE_H: f32 = 22.0;
pub const TOGGLE_KNOB: f32 = 18.0;
/// Below this volume the speaker shows its low glyph.
pub const VOLUME_LOW: f32 = 0.5;
/// Account menu: width and row height.
pub const MENU_W: f32 = 232.0;
pub const MENU_ROW: f32 = 38.0;
/// Login card width and padding; field vertical padding.
pub const LOGIN_W: f32 = 400.0;
pub const LOGIN_PAD: f32 = 26.0;
pub const FIELD_PAD_Y: f32 = 10.0;
/// Login: wordmark to card, title to explainer, label above a field (`label` margins 14 / 6),
/// last field to the button, button to the recovery hint.
pub const LOGIN_BRAND_GAP: f32 = 22.0;
pub const LABEL_TOP: f32 = 14.0;
pub const LABEL_GAP: f32 = 6.0;
pub const LOGIN_BUTTON_GAP: f32 = 20.0;
pub const LOGIN_HINT_GAP: f32 = 16.0;
/// Login: address text size (13.5 mono) and the card's bottom padding.
pub const MONO_FIELD: Type = ty(13.5, 20.0, MONO);
pub const LOGIN_PAD_BOTTOM: f32 = 24.0;

// Phase-2 pages (`app.css` `.row`, `.hero`, `.set`, `.box`, `.chip`, `.empty`, `.banner`).
pub const ACTIVITY_ROW: f32 = 60.0;
pub const SETTINGS_ROW: f32 = 56.0;
/// Settings row padding (`.set`: 9 px 16 px) and its icon column.
pub const SETTINGS_PAD_Y: f32 = 9.0;
pub const SETTINGS_ICON_W: f32 = 20.0;
/// Columns inside rows: the 20 px state slot, the History event chip, the Activity status,
/// time and Undo columns, and the progress bar of a running job.
pub const STATE_SLOT: f32 = 20.0;
pub const EVENT_COL: f32 = 120.0;
pub const ACTIVITY_TIME_COL: f32 = 150.0;
pub const UNDO_COL: f32 = 84.0;
pub const PROGRESS_W: f32 = 180.0;
/// List header (30) and the 4 px under its divider.
pub const LIST_HEAD: f32 = 34.0;
pub const TOP_RESULT_H: f32 = 4.0 * ROW;
pub const TOP_RESULT_PHOTO: f32 = 92.0;
/// Songs stand beside the top result from this page width on; in a narrower one there is too little room for their titles.
pub const TOP_RESULT_BESIDE: f32 = 700.0;
/// Library filter field, settings fields and chips.
pub const FILTER_W: f32 = 220.0;
pub const FIELD_H: f32 = 40.0;
pub const CHIP_H: f32 = 22.0;
pub const CHIP_GAP: f32 = 5.0;
pub const ICON_CHIP: f32 = 13.0;
/// Activity: how often the list reloads while a job is queued or running.
pub const JOBS_POLL_MS: u64 = 2000;
/// How often the Import page asks for progress while an import runs.
pub const IMPORT_POLL_MS: u64 = 1500;
/// Offline: seconds between checks of `/api/health`.
pub const OFFLINE_RETRY_S: u64 = 5;
/// Error toast: left and right padding, gap between its parts.
pub const TOAST_PAD_L: f32 = 14.0;
pub const TOAST_PAD_R: f32 = 8.0;
pub const TOAST_GAP: f32 = 12.0;
/// Offline / YouTube banner: height, left and right padding, gap after the icon.
pub const BANNER_H: f32 = 44.0;
pub const BANNER_PAD_L: f32 = 16.0;
pub const BANNER_PAD_R: f32 = 10.0;
pub const BANNER_GAP: f32 = 10.0;
pub const R_BANNER: f32 = 12.0;
/// Two columns of settings boxes (Privacy, System) and the gap between them.
pub const SETTINGS_GAP: f32 = 24.0;
/// Settings is one calm column in the middle of the page, as Spotify's is.
pub const SETTINGS_W: f32 = 720.0;
pub const ADMIN_FIELD_W: f32 = 260.0;
/// Settings row side padding (`.set` 16), section title to its line (4), line to the box (12).
pub const SETTINGS_PAD_X: f32 = 16.0;
pub const SECT_LINE_GAP: f32 = 4.0;
/// How many jobs the Activity page (and the Library undo lookup) reads, and history rows.
pub const JOBS_LIMIT: u32 = 50;
pub const HISTORY_LIMIT: u32 = 200;
/// Empty state: icon, space under it, widest line, space before the button, lift off centre.
pub const ICON_EMPTY: f32 = 34.0;
pub const EMPTY_ICON_GAP: f32 = 14.0;
pub const EMPTY_LINE_W: f32 = 320.0;
pub const EMPTY_BUTTON_GAP: f32 = 18.0;
pub const EMPTY_LIFT: f32 = 30.0;
/// Skeleton blocks (states.png): title bar, the two text lines of a row, the time.
pub const SKEL_TITLE_W: f32 = 150.0;
pub const SKEL_TITLE_H: f32 = 18.0;
pub const SKEL_LINE_1: f32 = 220.0;
pub const SKEL_LINE_STEP: f32 = 30.0;
pub const SKEL_LINE_1_H: f32 = 12.0;
pub const SKEL_LINE_2: f32 = 120.0;
pub const SKEL_LINE_2_H: f32 = 11.0;
pub const SKEL_TIME_W: f32 = 30.0;
pub const SKEL_CARD_1: f32 = 120.0;
pub const SKEL_CARD_2: f32 = 90.0;
/// Rows a skeleton list draws while a page loads.
pub const SKEL_ROWS: usize = 6;

// Playlists: the sidebar section in the Now Playing column, and the lines under a playlist's hero.
/// A line under a playlist's hero (importing, failed, missed songs), and one missed song's line.
pub const NOTE_H: f32 = 28.0;
pub const NOTE_LINE: f32 = 20.0;
/// Playlists the "Add to playlist" menu shows at once, under "New playlist"; the rest scroll.
pub const ADD_MENU_ROWS: usize = 8;
/// How often a playlist reloads while its import runs.
pub const PLAYLIST_POLL_MS: u64 = 1500;
/// Longest wait between polls after failed ones (they back off 3 s, 6, 12, 24, then this).
pub const PLAYLIST_POLL_MAX_MS: u64 = 30_000;

// Icon glyph sizes (Phosphor), by role.
/// Icon buttons (`.ib`).
pub const ICON: f32 = 18.0;
/// Row actions and pane glyph boxes.
pub const ICON_SM: f32 = 16.0;
/// Inside pill buttons.
pub const ICON_XS: f32 = 14.0;
pub const ICON_PAGER: f32 = 13.0;
/// Speaker on the playing Queue row.
pub const ICON_NOW: f32 = 12.0;
pub const ICON_LOGO: f32 = 21.0;
/// Top-bar search pill and the pane's field.
pub const ICON_SEARCH: f32 = 15.0;
pub const ICON_PANE_SEARCH: f32 = 19.0;
/// Pane detail when the item has no cover.
pub const ICON_DETAIL: f32 = 36.0;
/// Missing-cover note glyph, as a share of the cover's side.
pub const COVER_NOTE: f32 = 0.25;

/// Below this window width the column hides and the capsule shows.
pub const COLLAPSE_BELOW: f32 = 1100.0;
pub const CAPSULE_H: f32 = 64.0;
pub const CAPSULE_BOTTOM: f32 = 14.0;
/// Extra bottom padding for lists while the capsule shows.
pub const CAPSULE_CLEARANCE: f32 = 92.0;

pub const PANE_W: f32 = 920.0;
pub const PANE_H: f32 = 592.0;
pub const PANE_TOP: f32 = 118.0;
pub const PANE_FIELD: f32 = 58.0;
pub const PANE_FOOT: f32 = 46.0;
pub const PANE_RESULTS_W: f32 = 500.0;
pub const PANE_ROW: f32 = 40.0;
pub const PANE_ACTION_ROW: f32 = 34.0;
pub const PANE_LABEL: f32 = 30.0;

pub const ROW: f32 = 56.0;
pub const QUEUE_ROW: f32 = 52.0;
pub const QUICK_ROW: f32 = 52.0;
pub const LIST_HEADER: f32 = 30.0;
pub const DAY_LABEL: f32 = 36.0;
/// One shelf of cards: header, covers and caption.
pub const SHELF: f32 = SHELF_HEAD + 2.0 * CARD_PAD + COVER_SHELF + S8 + TITLE.line + CAPTION_LINE_GAP + SECONDARY.line;
/// Shelf header: the title line (27 with the baseline-aligned subtitle, as rendered) plus 12 below.
pub const SHELF_HEAD: f32 = 36.0;
pub const ACTION_SLOT: f32 = 88.0;
pub const TOAST_H: f32 = 48.0;

pub const COVER_PANE: f32 = 26.0;
pub const COVER_ROW: f32 = 40.0;
pub const COVER_QUICK: f32 = 40.0;
pub const COVER_DETAIL: f32 = 92.0;
pub const COVER_SHELF: f32 = 160.0;
/// Hero art radius (`.hero>img`).
pub const R_HERO: f32 = 14.0;

/// Narrow (390) layout.
pub const NARROW_BELOW: f32 = 760.0;
pub const COVER_SHELF_390: f32 = 148.0;
pub const COVER_ROW_390: f32 = 44.0;
pub const COVER_NP_390: f32 = 342.0;
pub const COVER_CAPSULE_390: f32 = 42.0;
pub const QUICK_ROW_390: f32 = 56.0;
pub const QUICK_ROWS_390: usize = 4;
pub const HEADER_390: f32 = 52.0;
pub const NP_HEADER_390: f32 = 56.0;
pub const NAV_PILL_390: f32 = 36.0;
pub const TOUCH: f32 = 40.0;
pub const TOUCH_NP: f32 = 44.0;
pub const TOUCH_TRANSPORT: f32 = 56.0;
pub const PLAY_390: f32 = 68.0;
pub const ICON_390: f32 = 20.0;
pub const ICON_CAPSULE_390: f32 = 22.0;
pub const ICON_NP_390: f32 = 24.0;
pub const ICON_TRANSPORT_390: f32 = 30.0;
pub const ICON_PLAY_390: f32 = 28.0;
pub const CAPSULE_H_390: f32 = 60.0;
pub const CAPSULE_BOTTOM_390: f32 = 12.0;
pub const CAPSULE_SIDE_390: f32 = 10.0;
pub const CAPSULE_LINE_390: f32 = 2.0;
pub const CAPSULE_LINE_INSET_390: f32 = 18.0;
pub const R_CAPSULE_390: f32 = 18.0;
pub const R_CAPSULE_COVER_390: f32 = 10.0;
pub const R_NP_COVER_390: f32 = 18.0;
pub const SHELF_GAP_390: f32 = 14.0;
pub const PAGE_INSET_390: f32 = 16.0;
/// Narrow Discover: header and pill row side padding, page title top and the gap under it,
/// the gap after the Quick picks rows, and between shelves.
pub const HEADER_PAD_L_390: f32 = 16.0;
pub const HEADER_PAD_R_390: f32 = 12.0;
pub const TITLE_TOP_390: f32 = 18.0;
pub const TITLE_GAP_390: f32 = 16.0;
pub const QUICK_GAP_390: f32 = 22.0;
pub const SHELF_GAP_Y_390: f32 = 24.0;
/// Narrow now playing: cover top margin, meta top margin, seek top margin, the bottom panel's
/// top margin, how far it reaches past the side inset, and its padding.
pub const NP_COVER_TOP_390: f32 = 6.0;
pub const NP_META_TOP_390: f32 = 24.0;
pub const NP_SEEK_TOP_390: f32 = 18.0;
pub const NP_PANEL_TOP_390: f32 = 22.0;
pub const NP_PANEL_OUT_390: f32 = 12.0;
pub const NP_PANEL_PAD_TOP_390: f32 = 16.0;
pub const NP_PANEL_PAD_X_390: f32 = 20.0;
/// Narrow now playing: side inset, lyric lines shown in the bottom panel, their gap.
pub const NP_INSET_390: f32 = 24.0;
pub const NP_LYRIC_LINES_390: usize = 3;
pub const NP_LYRIC_GAP_390: f32 = 10.0;
/// Bottom-panel lyric lines after the current one (`rgba(245,246,246,.4)`).
pub const LYRIC_NEXT_390: Color = text_a(0.4);
/// Capsule progress rail (`rgba(255,255,255,.14)`).
pub const RAIL_390: Color = white(0.14);

// Onboarding (mockups-2026-12-07: direction-1 two-pane for steps 2-6, direction-2 cover wall for step 1).
/// The onboarding window, and the left pane of a two-pane step with its side padding.
pub const ONBOARD_W: f32 = 980.0;
pub const ONBOARD_H: f32 = 660.0;
pub const ONBOARD_LEFT_W: f32 = 500.0;
pub const ONBOARD_PAD_X: f32 = 56.0;
/// Back / Skip row: its top and height.
pub const ONBOARD_BAR_TOP: f32 = 48.0;
pub const ONBOARD_BAR_H: f32 = 20.0;
/// The large white Continue button (40 high, 18 side padding).
pub const BUTTON_LG_H: f32 = 40.0;
pub const PILL_PAD_LG: f32 = 18.0;
/// Progress capsules: a dot, the current one's width, gaps, and the strip under Continue.
pub const DOT: f32 = 10.0;
pub const DOT_CURRENT_W: f32 = 28.0;
pub const DOT_GAP: f32 = 8.0;
pub const DOTS_PAD_Y: f32 = 20.0;
/// Welcome (direction-2): the cover wall's tiles, gap and origin, the copy block, and the step capsule.
pub const WALL_TILE: f32 = 150.0;
pub const WALL_GAP: f32 = 10.0;
pub const WALL_X: f32 = 420.0;
pub const WALL_Y: f32 = -46.0;
pub const WELCOME_LOGO_TOP: f32 = 64.0;
pub const WELCOME_COPY_TOP: f32 = 176.0;
pub const WELCOME_COPY_W: f32 = 470.0;
pub const WELCOME_SUB_W: f32 = 340.0;
pub const WELCOME_FACT_H: f32 = 30.0;
pub const STEP_CAPSULE_W: f32 = 660.0;
pub const STEP_DOT: f32 = 8.0;
pub const STEP_DOT_CURRENT_W: f32 = 22.0;
pub const STEP_DOT_GAP: f32 = 6.0;
pub const STEP_BUTTON_H: f32 = 38.0;
/// The welcome's left-to-right fade over the wall, and the fade above the capsule.
pub const WALL_FADE: [(f32, f32); 4] = [(0.0, 1.0), (0.36, 0.96), (0.58, 0.55), (1.0, 0.12)];
pub const WALL_FADE_BOTTOM: f32 = 0.85;
/// Account: the avatar circle (and its letter), the devices card.
pub const AVATAR_XL: f32 = 112.0;
pub const AVATAR_XL_T: Type = ty(48.0, 48.0, SANS_SEMIBOLD);
pub const ACCOUNT_CARD_W: f32 = 340.0;
/// Account: the server progress line's rail.
pub const RAIL_THIN: f32 = 2.0;
/// Taste: one artist tile, its photo, the rings round a picked one, the check badge, grid gaps and columns.
pub const PICK_TILE_W: f32 = 104.0;
pub const PICK_PHOTO: f32 = 84.0;
pub const PICK_RING: f32 = 2.0;
pub const PICK_HALO: f32 = 5.0;
pub const PICK_CHECK: f32 = 22.0;
pub const PICK_COL_GAP: f32 = 8.0;
pub const PICK_ROW_GAP: f32 = 22.0;
pub const PICK_COLS: usize = 4;
pub const PICK_ROWS: usize = 3;
/// An unpicked tile while others are picked.
pub const PICK_DIM: f32 = 0.78;
/// Accent at 18% (the halo round a picked artist) and 13% (accent chips).
pub const ACCENT_HALO: Color = Color::from_rgba8(0x5F, 0xD4, 0xA8, 0.18);
/// Ring round the check badge (the right pane's colour under it).
pub const CHECK_RING: Color = hex(0x121718);
/// Playlists: the preview card, its cover, rows.
pub const IMPORT_CARD_W: f32 = 400.0;
pub const IMPORT_ROW: f32 = 46.0;
pub const IMPORT_ROWS: usize = 6;
/// Phone: the white QR box, the code inside it, and the numbered step boxes.
pub const QR_BOX: f32 = 252.0;
pub const QR_CODE: f32 = 208.0;
pub const STEP_NUM: f32 = 24.0;
pub const R_STEP_NUM: f32 = 7.0;
pub const STEP_NUM_T: Type = ty(12.0, 17.0, SANS_SEMIBOLD);
/// Done: content width, top space, cover size, tip cards.
pub const DONE_W: f32 = 772.0;
pub const DONE_TOP: f32 = 84.0;
pub const DONE_COVER: f32 = 140.0;
pub const DONE_COVERS: usize = 5;
pub const R_TIP: f32 = 12.0;
pub const OPEN_W: f32 = 220.0;
/// Profile: avatar, stat number type, top artist photo, playlist cover, column gap.
pub const AVATAR_LG: f32 = 96.0;
pub const AVATAR_HUGE_T: Type = ty(92.0, 92.0, SANS_BLACK);
pub const PROFILE_CONTROLS: f32 = 64.0;
pub const AVATAR_LG_T: Type = ty(40.0, 40.0, SANS_SEMIBOLD);
/// Account button with the person's initial.
pub const AVATAR_T: Type = ty(13.0, 13.0, SANS_SEMIBOLD);
/// The hold-to-delete pill: fixed width, so its fill line has a length to grow to.
pub const HOLD_PILL_W: f32 = 132.0;
/// Rows in each ranked list (Wrapped shows five).
pub const RANK_ROWS: usize = 5;
/// The "Add to playlist" picker's title row.
pub const MENU_HEAD: f32 = 26.0;

pub const PAIR_CODE_W: f32 = 148.0;

// ---------------------------------------------------------------- borders and shadows

pub fn border(color: Color, radius: f32) -> Border {
    Border { color, width: 1.0, radius: radius.into() }
}
pub fn radius(r: f32) -> Border {
    Border { radius: r.into(), ..Border::default() }
}
pub fn radius_top(r: f32) -> border::Radius {
    border::Radius { top_left: r, top_right: r, bottom_right: 0.0, bottom_left: 0.0 }
}

const fn shadow(y: f32, blur: f32, a: f32) -> Shadow {
    Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, a), offset: Vector::new(0.0, y), blur_radius: blur }
}

/// Each CSS shadow has two layers; iced draws one per quad, so callers nest two containers.
pub const SHADOW_COVER: [Shadow; 2] = [shadow(24.0, 48.0, 0.45), shadow(2.0, 8.0, 0.30)];
pub const SHADOW_FULL_COVER: [Shadow; 2] = [shadow(36.0, 80.0, 0.50), shadow(2.0, 8.0, 0.30)];
pub const SHADOW_CAPSULE: [Shadow; 2] = [shadow(18.0, 44.0, 0.55), shadow(2.0, 6.0, 0.40)];
pub const SHADOW_PANE: [Shadow; 2] = [shadow(40.0, 90.0, 0.60), shadow(4.0, 14.0, 0.40)];
pub const SHADOW_DETAIL_COVER: Shadow = shadow(12.0, 28.0, 0.45);
pub const SHADOW_PLAY: Shadow = shadow(8.0, 16.0, 0.40);
pub const SHADOW_THUMB: Shadow = shadow(1.0, 4.0, 0.35);
pub const SHADOW_DRAG: Shadow = shadow(16.0, 36.0, 0.50);
pub const SHADOW_TOAST: Shadow = shadow(18.0, 44.0, 0.55);
/// Album / playlist / artist hero art (`.hero>img`).
pub const SHADOW_HERO: Shadow = shadow(6.0, 22.0, 0.40);
/// Narrow layout: capsule and the 342 cover.
pub const SHADOW_CAPSULE_390: Shadow = shadow(14.0, 34.0, 0.55);
pub const SHADOW_NP_COVER_390: Shadow = shadow(28.0, 60.0, 0.50);
/// Subtle beat-reactive ambient halo behind the Now Playing artwork.
pub const GLOW_LIFT: f32 = 2.4;
pub const GLOW_ALPHA_MIN: f32 = 0.14;
pub const GLOW_ALPHA_SPAN: f32 = 0.26;
pub const GLOW_BLUR_MIN: f32 = 32.0;
pub const GLOW_BLUR_SPAN: f32 = 44.0;
/// Subtle codec/bitrate badge on Now Playing (`AAC 128 kbps`).
pub const CODEC_BADGE_H: f32 = 20.0;
pub const CODEC_BADGE_T: Type = ty(11.0, 14.0, SANS_MEDIUM);

// ---------------------------------------------------------------- motion

pub mod motion {
    use std::time::Duration;

    const fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }
    pub const HOVER: Duration = ms(100);
    pub const PANE_OPEN: Duration = ms(140);
    pub const PANE_CLOSE: Duration = ms(100);
    pub const TRACK_OUT: Duration = ms(80);
    pub const TRACK_IN: Duration = ms(120);
    pub const TINT: Duration = ms(200);
    pub const LYRIC: Duration = ms(180);
    pub const FULL_OPEN: Duration = ms(180);
    pub const TOAST_IN: Duration = ms(160);
    pub const TOAST_OUT: Duration = ms(120);
    /// Skeleton pulse, each way.
    pub const SKELETON: Duration = ms(200);
    /// An unliked row on Likes fades out over this long, then leaves the list.
    pub const ROW_OUT: Duration = ms(120);
    /// An error toast (with Retry) stays this long.
    pub const ERROR_TOAST_STAY: Duration = ms(6000);
    /// How long a toast stays.
    pub const TOAST_STAY: Duration = ms(2400);
    /// Hold the red Delete this long to delete a playlist; Undo stays this long after.
    pub const HOLD_DELETE: Duration = ms(1000);
    pub const UNDO_STAY: Duration = ms(5000);

    // Controls that animate themselves (`crate::fx`), in seconds.
    pub const PRESS_SCALE: f32 = 0.97;
    pub const PRESS_IN: f32 = 0.08;
    pub const PRESS: f32 = 0.16;
    pub const HOVER_FADE: f32 = 0.12;
    pub const CARD_HOVER: f32 = 0.2;
    pub const MORPH: f32 = 0.16;
    pub const MENU: f32 = 0.14;
    /// A new page: fades in and rises this many px.
    pub const PAGE: f32 = 0.24;
    pub const PAGE_RISE: f32 = 10.0;
    /// One step of the playing song's bars.
    pub const BARS: Duration = ms(80);
    /// PulseHeart, start to end.
    pub const HEART: f32 = 0.56;
    /// Lyrics scrolled by hand go back to the song after this.
    pub const LYRIC_LOOK: Duration = ms(3500);

    pub const PANE_SCALE_FROM: f32 = 0.98;
    pub const TOAST_RISE: f32 = 8.0;
    pub const FULL_RISE: f32 = 12.0;

    /// `cubic-bezier(0.33, 1, 0.68, 1)`: the ease-out cubic curve.
    pub fn out(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }
    /// `cubic-bezier(0.25, 1, 0.5, 1)`: ease-out quart.
    pub fn out_quart(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(4)
    }
    /// Progress 0..1 of an animation that started at `start`, as of `now`.
    pub fn progress(start: std::time::Instant, now: std::time::Instant, d: Duration) -> f32 {
        (now.saturating_duration_since(start).as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// RGB interpolation (window tint cross-fade).
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgba(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t)
}

// ---------------------------------------------------------------- icons (Phosphor code points)

pub mod icon {
    pub const VINYL: char = '\u{ecac}';
    pub const SIDEBAR: char = '\u{ec24}';
    pub const HEART: char = '\u{e2a8}';
    pub const MIC: char = '\u{e75c}';
    pub const SKIP_BACK: char = '\u{e5a4}';
    pub const PLAY: char = '\u{e3d0}';
    pub const PAUSE: char = '\u{e39e}';
    pub const SKIP_FORWARD: char = '\u{e5a6}';
    pub const SPEAKER: char = '\u{e44a}';
    pub const SPEAKER_LOW: char = '\u{e44c}';
    pub const SPEAKER_MUTE: char = '\u{e45c}';
    pub const CARET_LEFT: char = '\u{e138}';
    pub const CARET_RIGHT: char = '\u{e13a}';
    pub const CARET_DOWN: char = '\u{e136}';
    pub const SEARCH: char = '\u{e30c}';
    pub const USER: char = '\u{e4c2}';
    pub const COMMAND: char = '\u{e1c4}';
    pub const RETURN: char = '\u{e044}';
    pub const SHIFT: char = '\u{e52e}';
    pub const UP: char = '\u{e08e}';
    pub const DOWN: char = '\u{e03e}';
    pub const LEFT: char = '\u{e058}';
    pub const RIGHT: char = '\u{e06c}';
    pub const REFRESH: char = '\u{e036}';
    pub const DOWNLOAD: char = '\u{e20c}';
    pub const MORE: char = '\u{e1fe}';
    pub const QUEUE: char = '\u{e6ac}';
    pub const PLUS: char = '\u{e3d4}';
    pub const RADIO: char = '\u{e77e}';
    pub const DISC: char = '\u{e564}';
    pub const EYE_SLASH: char = '\u{e224}';
    pub const SPOTIFY: char = '\u{e66e}';
    pub const HANDLE: char = '\u{eae2}';
    pub const CLOSE: char = '\u{e4f6}';
    pub const NOTE: char = '\u{e33c}';
    pub const CHECK_CIRCLE: char = '\u{e184}';
    pub const WARNING: char = '\u{e4e0}';
    pub const CHECK: char = '\u{e182}';
    pub const SIGN_OUT: char = '\u{e42a}';
    pub const TRASH: char = '\u{e4a6}';
    pub const ROBOT: char = '\u{e762}';
    pub const MUSIC_NOTES: char = '\u{e340}';
    pub const SPARKLE: char = '\u{e6a2}';
    pub const LIST_CHECKS: char = '\u{eadc}';
    pub const LINK: char = '\u{e2e2}';
    pub const USER_CIRCLE: char = '\u{e4c4}';
    pub const SHIELD_CHECK: char = '\u{e40c}';
    pub const CLOCK_BACK: char = '\u{e1a0}';
    pub const UNDO: char = '\u{e038}';
    pub const PROHIBIT: char = '\u{e3de}';
    pub const HARD_DRIVES: char = '\u{e2a0}';
    pub const LAPTOP: char = '\u{e586}';
    pub const DEVICE_MOBILE: char = '\u{e1e0}';
    pub const CIRCLE_NOTCH: char = '\u{eb44}';
    pub const COPY: char = '\u{e1ca}';
    pub const WIFI: char = '\u{e4ea}';
    pub const YOUTUBE: char = '\u{e4fc}';
    pub const APPLE: char = '\u{e516}';
    pub const SPEAKER_HIFI: char = '\u{ea08}';
    pub const TIMER: char = '\u{e492}';
    pub const EXPORT: char = '\u{eaf0}';
    pub const PLAYLIST: char = '\u{e6aa}';
    pub const SHUFFLE: char = '\u{e422}';
    pub const REPEAT: char = '\u{e3f6}';
    pub const REPEAT_ONCE: char = '\u{e3f8}';
    pub const PENCIL: char = '\u{e3b4}';
    pub const HOUSE: char = '\u{e2c2}';
    pub const LIBRARY: char = '\u{e758}';
    pub const EXPAND: char = '\u{e0a6}';
    pub const CAMERA: char = '\u{e10e}';
    pub const SHARE: char = '\u{e408}';
    pub const USERS: char = '\u{e4d6}';
    pub const CHART: char = '\u{e150}';
    pub const BROADCAST: char = '\u{e0f2}';
    pub const CLOCK: char = '\u{e19a}';
    pub const GEAR: char = '\u{e270}';
    pub const GAUGE: char = '\u{e628}';
    pub const IMAGE: char = '\u{e2ca}';
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_ends_and_monotonic() {
        assert_eq!(motion::out(0.0), 0.0);
        assert_eq!(motion::out(1.0), 1.0);
        assert!(motion::out(0.5) > 0.5 && motion::out_quart(0.5) > motion::out(0.5));
        assert!(motion::out(2.0) == 1.0 && motion::out(-1.0) == 0.0);
    }

    /// Screens take sizes from this module: no size call or icon size in the views is a raw
    /// number (`padding(0)` is allowed), and no colour bypasses the palette.
    #[test]
    fn views_use_tokens_only() {
        let files = [
            ("view/mod.rs", include_str!("view/mod.rs")),
            ("view/books.rs", include_str!("view/books.rs")),
            ("view/detail.rs", include_str!("view/detail.rs")),
            ("view/shell.rs", include_str!("view/shell.rs")),
            ("view/admin.rs", include_str!("view/admin.rs")),
            ("view/social.rs", include_str!("view/social.rs")),
            ("view/wrapped.rs", include_str!("view/wrapped.rs")),
            ("fx.rs", include_str!("fx.rs")),
            ("view/activity.rs", include_str!("view/activity.rs")),
            ("view/discover.rs", include_str!("view/discover.rs")),
            ("view/history.rs", include_str!("view/history.rs")),
            ("view/library.rs", include_str!("view/library.rs")),
            ("view/login.rs", include_str!("view/login.rs")),
            ("view/narrow.rs", include_str!("view/narrow.rs")),
            ("view/now_playing.rs", include_str!("view/now_playing.rs")),
            ("view/palette.rs", include_str!("view/palette.rs")),
            ("view/parts.rs", include_str!("view/parts.rs")),
            ("view/playlists.rs", include_str!("view/playlists.rs")),
            ("view/queue.rs", include_str!("view/queue.rs")),
            ("view/search.rs", include_str!("view/search.rs")),
            ("view/settings.rs", include_str!("view/settings.rs")),
            ("view/system.rs", include_str!("view/system.rs")),
            ("view/onboarding.rs", include_str!("view/onboarding.rs")),
            ("view/profile.rs", include_str!("view/profile.rs")),
            ("onboard.rs", include_str!("onboard.rs")),
            ("widgets.rs", include_str!("widgets.rs")),
        ];
        let calls = ["width(", "height(", "spacing(", "padding(", "radius(", "center(", "align_right(", "take(", "center_x(", "center_y("];
        let mut bad = Vec::new();
        for (name, src) in files {
            let src = src.split("#[cfg(test)]").next().unwrap_or(src);
            for (n, line) in src.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                let digit_after = |at: usize| line[at..].chars().next().is_some_and(|c| c.is_ascii_digit());
                for c in calls {
                    for (i, _) in line.match_indices(c) {
                        let at = i + c.len();
                        let zero = line[at..].starts_with("0)");
                        let preceded = line[..i].ends_with(|ch: char| ch.is_alphanumeric() || ch == '_');
                        if digit_after(at) && !zero && !preceded {
                            bad.push(format!("{name}:{}: {}", n + 1, line.trim()));
                        }
                    }
                }
                // Icon size right after the glyph: `ico(icon::X, 18.0, ...)`.
                for (i, _) in line.match_indices("icon::") {
                    let rest = &line[i + 6..];
                    let id_end = rest.find(|ch: char| !(ch.is_alphanumeric() || ch == '_')).unwrap_or(rest.len());
                    if rest[id_end..].starts_with(", ") && digit_after(i + 6 + id_end + 2) {
                        bad.push(format!("{name}:{}: {}", n + 1, line.trim()));
                    }
                }
                if line.contains("Color::WHITE") || line.contains("Color::BLACK") {
                    bad.push(format!("{name}:{}: {}", n + 1, line.trim()));
                }
            }
        }
        assert!(bad.is_empty(), "literal sizes or colours in views:\n{}", bad.join("\n"));
    }

    #[test]
    fn colours_match_tokens() {
        assert_eq!(PANEL.into_rgba8(), [0x12, 0x12, 0x12, 255]);
        assert_eq!(ACCENT.into_rgba8(), [0x5F, 0xD4, 0xA8, 255]);
        assert!((TEXT_2.a - 0.70).abs() < 1e-6);
        assert_eq!(mix(BASE, TEXT, 0.0), BASE);
        assert_eq!(mix(BASE, TEXT, 1.0), TEXT);
    }
}
