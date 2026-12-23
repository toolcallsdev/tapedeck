//! Search results, laid out as Spotify's: filter chips, the top result beside the first songs, then shelves. A chip
//! shows its kind only: songs as a list, the others as a grid of covers.

use super::El;
use super::detail::{SONG_COLS, plain_scroll};
use super::parts::{Cols, empty, list_header, section_head};
use crate::app::{App, Load, Message, open_route};
use crate::covers::PX_SHELF;
use crate::fx::{self, TabsLook};
use crate::palette::{Filter, SearchSource};
use crate::theme::{self as th, icon};
use crate::widgets as w;
use iced::widget::{Space, column, container, row};
use iced::{Length, Padding};
use tapedeck_core::{Kind, SearchAll, Track};

fn inset(e: El<'_>) -> El<'_> {
    container(e).padding([0.0, th::S16]).height(Length::Fill).into()
}

/// Songs next to the top result.
const TOP_SONGS: usize = 4;
/// Rows beside the top result: no number, no album (half the page's width).
const TOP_COLS: Cols = Cols { num: false, album: false, ..SONG_COLS };

impl App {
    pub(crate) fn search_view(&self) -> El<'_> {
        let q = self.search_q.trim();
        // Idle with text in the field: a link was pasted, which the pane takes care of, and nothing is being searched for.
        if q.is_empty() || matches!(self.search, Load::Idle) {
            return empty(icon::SEARCH, "Search for music", "Songs, albums, artists and playlists. You can paste a link too.", None);
        }
        let filter = self.palette.filter;
        let filters = self.search_filters();
        let chips = fx::tabs(
            filters.iter().map(|&f| (f.label(), Some(Message::PaletteFilter(f)))),
            filters.iter().position(|&f| f == filter).unwrap_or(0),
            TabsLook::Chips,
        );
        let source = self.full_search.then(|| -> El<'_> {
            w::seg(
                SearchSource::ALL.iter().map(|&s| (s.label(), Some(Message::SearchSource(s)))).collect(),
                SearchSource::ALL.iter().position(|&s| s == self.search_source).unwrap_or(0),
            )
        });
        let head = container(row![chips, Space::new().width(Length::Fill), source].align_y(iced::Center))
            .padding(Padding { top: th::S16, right: th::PANEL_INSET_R, bottom: th::S16, left: th::PANEL_INSET_L });
        let body = match &self.search {
            Load::Ready(s) if s.songs.is_empty() && s.albums.is_empty() && s.artists.is_empty() && s.playlists.is_empty() => {
                empty(icon::SEARCH, format!("No results found for \u{201c}{q}\u{201d}"), "Check the spelling, or use fewer or different words.", None)
            }
            Load::Ready(s) => match filter {
                Filter::All => self.search_all(s),
                Filter::Songs => {
                    let c = SONG_COLS;
                    inset(self.vlist(list_header(c, None), th::LIST_HEAD, s.songs.len(), th::ROW, |i| self.track_row(i, &s.songs[i], c, true, None)))
                }
                Filter::Albums => self.cover_grid(&s.albums),
                Filter::Artists => self.cover_grid(&s.artists),
                Filter::Playlists => self.cover_grid(&s.playlists),
            },
            Load::Failed(e) => self.failure(e, Message::SearchInput(q.to_owned())),
            _ => inset(column![self.skeleton_rows(TOP_SONGS), Space::new().height(th::SECTION_GAP), self.skeleton_shelf()].into()),
        };
        column![head, body].into()
    }

    fn search_all<'a>(&'a self, s: &'a SearchAll) -> El<'a> {
        let songs = column![
            section_head("Songs", super::discover::show_all(Some(Message::PaletteFilter(Filter::Songs)))),
            column(s.songs.iter().take(TOP_SONGS).enumerate().map(|(i, t)| self.track_row(i, t, TOP_COLS, true, None))),
        ]
        .width(Length::FillPortion(3));
        let first: El<'a> = match s.artists.first().or_else(|| s.albums.first()) {
            Some(top) => {
                let top = column![section_head("Top result", Space::new().into()), self.top_result(top)].width(Length::FillPortion(2));
                if self.panel_width() < th::TOP_RESULT_BESIDE {
                    column![top, songs].spacing(th::SECTION_GAP).into()
                } else {
                    row![top, songs].spacing(th::S16).into()
                }
            }
            None => songs.into(),
        };
        let mut page = column![first, Space::new().height(th::SECTION_GAP)];
        for (title, items) in [("Artists", &s.artists), ("Albums", &s.albums), ("Playlists", &s.playlists)] {
            if !items.is_empty() {
                page = page.push(self.strip(title, items, None));
            }
        }
        self.list_scroll(container(page.push(Space::new().height(self.list_bottom()))).padding([0.0, th::S16]).into())
    }

    /// The best match in a box as tall as the songs beside it: a large picture, a large name, its kind.
    fn top_result<'a>(&'a self, t: &'a Track) -> El<'a> {
        let round = t.kind == Kind::Artist;
        let kind = if round { "Artist".to_owned() } else { format!("Album \u{b7} {}", t.artist_line()) };
        let photo = self.cover_of(t, PX_SHELF, th::TOP_RESULT_PHOTO, if round { th::TOP_RESULT_PHOTO / 2.0 } else { th::R_SHELF_COVER });
        let body = column![photo, Space::new().height(th::S20), w::one(&t.title, th::TOP_RESULT, th::TEXT), Space::new().height(th::S4), w::one(kind, th::BODY, th::TEXT_2)];
        let card = fx::press(container(body).padding(th::S20).height(th::TOP_RESULT_H).width(Length::Fill), open_route(t).map(Message::Go))
            .fills(th::FILL_1, th::FILL_2, th::FILL_1, th::R_CARD)
            .dip(0.985)
            .width(Length::Fill);
        container(card).padding(Padding { left: th::S8, ..Padding::ZERO }).into()
    }

    /// Albums, artists or playlists only: rows of cards.
    fn cover_grid<'a>(&'a self, items: &'a [Track]) -> El<'a> {
        let per = self.cards_per_page().max(1);
        let rows = items.chunks(per).map(|chunk| row(chunk.iter().map(|t| self.page_card(t, None))).into());
        plain_scroll(container(column(rows).push(Space::new().height(self.list_bottom()))).padding([0.0, th::PANEL_INSET_L - th::CARD_PAD]))
    }
}
