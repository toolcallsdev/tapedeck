//! Search results (`search-results.png`): the query as the title with a kind filter;
//! "Top result" (the first artist) beside the first four songs, then Albums and
//! Artists shelves. A kind filter shows that kind only: songs as a virtual list,
//! albums or artists as a grid of covers.

use super::El;
use super::parts::{Cols, empty, list_header, page, page_head, section_head};
use crate::app::{App, Load, Message, open_route};
use crate::covers::PX_SHELF;
use crate::palette::{Filter, SearchSource};
use crate::theme::{self as th, icon};
use crate::widgets as w;
use iced::widget::{Space, button, column, container, row, scrollable};
use iced::{Length, Padding};
use tapedeck_core::{Kind, SearchAll, Track};

/// Songs next to the top result.
const TOP_SONGS: usize = 4;

impl App {
    pub(crate) fn search_view(&self) -> El<'_> {
        let q = self.search_q.trim();
        let filter = self.palette.filter;
        let source_seg = w::seg(
            SearchSource::ALL.iter().map(|&s| (s.label(), Some(Message::SearchSource(s)))).collect(),
            SearchSource::ALL.iter().position(|&s| s == self.search_source).unwrap_or(0),
        );
        let seg = w::seg(
            Filter::ALL.iter().map(|&f| (f.label(), Some(Message::PaletteFilter(f)))).collect(),
            Filter::ALL.iter().position(|&f| f == filter).unwrap_or(0),
        );
        let controls = row![source_seg, seg].spacing(th::S8).align_y(iced::Center).into();
        let subtitle = match self.search_source {
            SearchSource::YouTube => "Results from YouTube Music",
            SearchSource::Spotify => "Results from Spotify (played via YouTube Music)",
        };
        let head = page_head(q, subtitle, controls);
        let body = match &self.search {
            Load::Ready(s) if s.songs.is_empty() && s.albums.is_empty() && s.artists.is_empty() && s.playlists.is_empty() => {
                empty(icon::SEARCH, format!("No results for {q}"), "Check the spelling, or paste a link", None)
            }
            Load::Ready(s) => match filter {
                Filter::All => self.search_all(s),
                Filter::Songs => {
                    let c = Cols::LIST;
                    self.vlist(list_header(c, None), th::LIST_HEAD, s.songs.len(), th::ROW, |i| self.track_row(i, &s.songs[i], c, true, None))
                }
                Filter::Albums => self.cover_grid(&s.albums),
                Filter::Artists => self.cover_grid(&s.artists),
                Filter::Playlists => self.cover_grid(&s.playlists),
            },
            Load::Failed(e) => self.failure(e, Message::SearchInput(q.to_owned())),
            _ => column![self.skeleton_rows(TOP_SONGS), Space::new().height(th::SECTION_GAP), self.skeleton_shelf()].into(),
        };
        page(head, body)
    }

    fn search_all<'a>(&'a self, s: &'a SearchAll) -> El<'a> {
        let c = Cols::LIST;
        let songs = column![
            section_head(
                "Songs",
                button(w::t("Show all", th::LABEL, th::TEXT_2))
                    .padding(0)
                    .style(|_, _| button::Style::default())
                    .on_press(Message::PaletteFilter(Filter::Songs))
                    .into(),
            ),
            column(s.songs.iter().take(TOP_SONGS).enumerate().map(|(i, t)| self.track_row(i, t, c, true, None))),
        ]
        .width(Length::Fill);
        let mut top_row = row![].spacing(th::S28 - th::S8);
        if let Some(top) = s.artists.first().or_else(|| s.albums.first()) {
            top_row = top_row.push(column![section_head("Top result", Space::new().into()), self.top_result(top)].width(th::TOP_RESULT_W + th::S8));
        }
        let top_row = top_row.push(songs);
        let mut page = column![container(top_row).padding(Padding { right: th::S16, ..Padding::ZERO }), Space::new().height(th::SEARCH_BLOCK_GAP)];
        if !s.albums.is_empty() {
            page = page.push(self.strip("search-albums", "Albums", &s.albums, None));
        }
        if !s.artists.is_empty() {
            page = page.push(self.strip("search-artists", "Artists", &s.artists, None));
        }
        if !s.playlists.is_empty() {
            page = page.push(self.strip("search-playlists", "Playlists", &s.playlists, None));
        }
        self.list_scroll(page.push(Space::new().height(self.list_bottom())).into())
    }

    /// The first artist in a 300 x 192 box: round photo 84, name 22 / 600, kind.
    fn top_result<'a>(&'a self, t: &'a Track) -> El<'a> {
        let round = t.kind == Kind::Artist;
        let kind = if round { "Artist" } else { "Album" };
        let photo = self.cover_of(t, PX_SHELF, th::TOP_RESULT_PHOTO, if round { th::R_PILL } else { th::R_SHELF_COVER });
        let body = column![photo, Space::new().height(th::S12), w::one(&t.title, th::TOP_RESULT, th::TEXT), w::t(kind, th::SECONDARY, th::TEXT_2)];
        let b = button(container(body).padding(th::S20).width(th::TOP_RESULT_W).height(th::TOP_RESULT_H))
            .padding(0)
            .style(|_, st| button::Style {
                background: Some(if matches!(st, button::Status::Hovered) { th::FILL_2 } else { th::FILL_1 }.into()),
                border: th::border(th::LINE, th::R_BOX),
                ..Default::default()
            })
            .on_press_maybe(open_route(t).map(Message::Go));
        container(b).padding(Padding { left: th::S8, ..Padding::ZERO }).into()
    }

    /// Albums or artists only: rows of 160 px cards.
    fn cover_grid<'a>(&'a self, items: &'a [Track]) -> El<'a> {
        let per = self.cards_per_page().max(1);
        let rows = items.chunks(per).map(|chunk| {
            container(row(chunk.iter().map(|t| self.page_card(t, None))).spacing(th::SHELF_GAP))
                .padding(Padding { left: th::S8, bottom: th::SECTION_GAP, ..Padding::ZERO })
                .into()
        });
        scrollable(column(rows).push(Space::new().height(self.list_bottom())))
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill)
            .into()
    }
}
