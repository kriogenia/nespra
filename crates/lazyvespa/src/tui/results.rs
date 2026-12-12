//! Results of the last search: the hits with the detail of the selected one, or the whole
//! response.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Paragraph, Row, Table, TableState, Wrap},
};
use serde_json::Value;

use super::model::SearchState;
use crate::core::{
    ranking::{self, FeatureOrder},
    search::SearchOutcome,
};

/// Widest name of a feature kept in its column, longer ones push their value.
const FEATURE_NAME_WIDTH: usize = 48;

/// Lines scrolled at once in the detail.
const SCROLL_STEP: u16 = 10;

/// State of the results view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResultsView {
    selected: usize,
    scroll: u16,
    raw: bool,
    features: bool,
    zeros: bool,
    order: FeatureOrder,
}

/// Messages of the [`ResultsView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultsMsg {
    /// Select the next hit, wrapping around.
    Next,
    /// Select the previous hit, wrapping around.
    Previous,
    /// Scroll the detail down.
    ScrollDown,
    /// Scroll the detail up.
    ScrollUp,
    /// Switch between the hits and the whole response.
    ToggleRaw,
    /// Switch between the fields of the hit and its ranking features.
    ToggleFeatures,
    /// Show or hide the features with a value of zero.
    ToggleZeros,
    /// Sort the features by name or by value.
    ToggleOrder,
}

impl ResultsView {
    /// View of the features of the hit at the index.
    pub fn features_of(selected: usize) -> Self {
        ResultsView {
            selected,
            features: true,
            ..ResultsView::default()
        }
    }

    /// The same view of other results, like another page: from their first hit, showing
    /// the same, fields, features or the whole response.
    pub fn for_other_results(&self) -> Self {
        ResultsView {
            selected: 0,
            scroll: 0,
            ..*self
        }
    }

    /// Whether the features of the hit are shown instead of its fields.
    pub fn shows_features(&self) -> bool {
        self.features
    }

    /// Index of the selected hit.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Whether the whole response is shown instead of the hits.
    pub fn is_raw(&self) -> bool {
        self.raw
    }

    /// Applies a message to the view of the outcome.
    pub fn update(&mut self, message: ResultsMsg, outcome: Option<&SearchOutcome>) {
        let hits = outcome.map_or(0, |outcome| outcome.response.hits().len());
        match message {
            ResultsMsg::Next | ResultsMsg::Previous if hits == 0 => {}
            ResultsMsg::Next => self.select((self.selected + 1) % hits),
            ResultsMsg::Previous => self.select((self.selected + hits - 1) % hits),
            ResultsMsg::ScrollDown => {
                let lines = outcome.map_or(0, |outcome| self.detail(outcome).lines().count());
                let last = u16::try_from(lines.saturating_sub(1)).unwrap_or(u16::MAX);
                self.scroll = self.scroll.saturating_add(SCROLL_STEP).min(last);
            }
            ResultsMsg::ScrollUp => self.scroll = self.scroll.saturating_sub(SCROLL_STEP),
            ResultsMsg::ToggleRaw => {
                self.raw = !self.raw;
                self.features = false;
                self.scroll = 0;
            }
            ResultsMsg::ToggleFeatures => {
                self.features = !self.features;
                self.raw = false;
                self.scroll = 0;
            }
            ResultsMsg::ToggleZeros if self.features && !self.raw => {
                self.zeros = !self.zeros;
                self.scroll = 0;
            }
            ResultsMsg::ToggleOrder if self.features && !self.raw => {
                self.order = self.order.toggled();
                self.scroll = 0;
            }
            ResultsMsg::ToggleZeros | ResultsMsg::ToggleOrder => {}
        }
    }

    /// Selects a hit, showing its detail from the start.
    fn select(&mut self, index: usize) {
        self.selected = index;
        self.scroll = 0;
    }

    /// Text of the detail: the selected hit or its features, or the whole response when
    /// raw.
    fn detail(&self, outcome: &SearchOutcome) -> String {
        let hit = outcome.response.hits().get(self.selected);
        let pretty = match hit {
            _ if self.raw => serde_json::to_string_pretty(&outcome.response),
            Some(hit) if self.features => return features_text(hit, self.zeros, self.order),
            hit => serde_json::to_string_pretty(&hit),
        };
        pretty.unwrap_or_else(|e| format!("Unable to show the JSON: {e}"))
    }
}

/// Renders the state of the last search in the area, highlighted when focused.
pub(super) fn render(
    search: &SearchState,
    view: &ResultsView,
    frame: &mut Frame,
    area: Rect,
    focused: bool,
) {
    let mut block = Block::bordered().title(" Results ");
    if focused {
        block = block.border_style(Style::new().fg(Color::Cyan));
    }
    match search {
        SearchState::Idle => {
            let hint = Paragraph::new(Line::from(" Ctrl+R to run the query").dim());
            frame.render_widget(hint.block(block), area);
        }
        SearchState::Running(_) => {
            let running = Paragraph::new(Line::from(" Searching…").dim());
            frame.render_widget(running.block(block), area);
        }
        SearchState::Failed(error) => {
            let error = Paragraph::new(error.as_str())
                .red()
                .wrap(Wrap { trim: false });
            frame.render_widget(error.block(block), area);
        }
        SearchState::Done(outcome) => {
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let [header, body] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);
            frame.render_widget(summary(outcome), header);
            let detail = Paragraph::new(view.detail(outcome)).scroll((view.scroll, 0));
            if view.raw {
                frame.render_widget(detail, body);
                return;
            }
            let [hits, detail_area] =
                Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(body);
            let highlight = if focused {
                Style::new().reversed()
            } else {
                Style::new().bold()
            };
            let table =
                hits_table(outcome.response.hits(), outcome.offset).row_highlight_style(highlight);
            let mut state = TableState::default().with_selected(Some(view.selected));
            frame.render_stateful_widget(table, hits, &mut state);
            let border = Block::new()
                .borders(ratatui::widgets::Borders::LEFT)
                .border_style(Style::new().dim());
            frame.render_widget(detail.block(border), detail_area);
        }
    }
}

/// Line with the hits shown, the totals and the times of the search.
fn summary(outcome: &SearchOutcome) -> Line<'static> {
    let response = &outcome.response;
    let total = response.total_count();
    let shown = match response.hits().len() {
        0 => format!("{total} hits"),
        hits => {
            let first = u64::from(outcome.offset) + 1;
            let last = u64::from(outcome.offset) + hits as u64;
            if first == last {
                format!("{first} of {total} hits")
            } else {
                format!("{first}–{last} of {total} hits")
            }
        }
    };
    let mut spans = vec![Span::from(shown).bold()];
    if let Some(coverage) = &response.root.coverage {
        spans.push(Span::from(format!(" · coverage {}%", coverage.coverage)));
        if coverage.degraded.is_some() {
            spans.push(Span::from(" · degraded").yellow());
        }
    }
    if let Some(search_time) = response.timing.as_ref().and_then(|t| t.search_time) {
        let millis = search_time * 1000.0;
        spans.push(Span::from(format!(" · {millis:.0} ms in Vespa")));
    }
    spans.push(Span::from(format!(
        " · {} ms round trip",
        outcome.elapsed.as_millis()
    )));
    Line::from(spans)
}

/// Table with the position, relevance, id and source of the hits, the first one at the
/// offset in all the results.
fn hits_table(hits: &[Value], offset: u32) -> Table<'_> {
    let rows = (u64::from(offset) + 1..).zip(hits).map(|(position, hit)| {
        let relevance = hit["relevance"]
            .as_f64()
            .map(|relevance| format!("{relevance:.4}"))
            .unwrap_or_default();
        Row::new([
            position.to_string(),
            relevance,
            text(&hit["id"]),
            text(&hit["source"]),
        ])
    });
    Table::new(
        rows,
        [
            Constraint::Length(5),
            Constraint::Length(10),
            Constraint::Fill(3),
            Constraint::Fill(1),
        ],
    )
    .header(Row::new(["#", "relevance", "id", "source"]).style(Style::new().dim()))
}

/// Features of the hit as a list of names and values for each kind, in the order. The ones
/// with a value of zero are only counted, unless asked for.
fn features_text(hit: &Value, zeros: bool, order: FeatureOrder) -> String {
    let mut features = ranking::features(hit);
    for features in &mut features {
        order.sort(&mut features.values);
    }
    if features.is_empty() {
        return "The hit has no features.\nAdd ranking.listFeatures=true to the parameters, or \
                match-features or summary-features to the rank profile."
            .to_string();
    }
    let shown = |value: &Value| zeros || !ranking::is_zero(value);
    let width = features
        .iter()
        .flat_map(|features| features.values.iter())
        .filter(|(_, value)| shown(value))
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0)
        .min(FEATURE_NAME_WIDTH);
    let sections: Vec<String> = features
        .iter()
        .map(|features| {
            let by = match order {
                FeatureOrder::Name => "",
                FeatureOrder::Value => ", by value",
            };
            let title = features.kind.title();
            let mut lines = vec![format!("{title} ({}{by})", features.values.len())];
            lines.extend(
                features
                    .values
                    .iter()
                    .filter(|(_, value)| shown(value))
                    .map(|(name, value)| format!("  {name:<width$}  {value}")),
            );
            let hidden = features.values.len() + 1 - lines.len();
            if hidden > 0 {
                lines.push(format!("  … {hidden} at 0, z to show them"));
            }
            lines.join("\n")
        })
        .collect();
    sections.join("\n\n")
}

/// Text of a JSON value, without quotes for strings.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod test {
    use std::{sync::Arc, time::Duration};

    use insta::assert_snapshot;
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::json;

    use super::*;

    fn render_state(search: &SearchState) -> String {
        let mut terminal = Terminal::new(TestBackend::new(80, 7)).unwrap();
        terminal
            .draw(|frame| render(search, &ResultsView::default(), frame, frame.area(), false))
            .unwrap();
        terminal.backend().to_string()
    }

    fn done(response: Value) -> SearchState {
        SearchState::Done(Arc::new(SearchOutcome {
            response: serde_json::from_value(response).unwrap(),
            elapsed: Duration::from_millis(23),
            offset: 0,
        }))
    }

    #[test]
    fn test_results() {
        let search = done(json!({
            "timing": {"searchtime": 0.0081},
            "root": {
                "relevance": 1.0,
                "fields": {"totalCount": 120},
                "coverage": {
                    "coverage": 100, "documents": 500, "full": true,
                    "nodes": 1, "results": 1, "resultsFull": 1
                },
                "children": [
                    {"id": "id:doc:doc::1", "relevance": 0.91234, "source": "content"},
                    {"id": "index:content/0/abc", "relevance": 0.5, "source": "content"}
                ]
            }
        }));
        assert_snapshot!(render_state(&search));
    }

    #[test]
    fn test_degraded_results_without_timing() {
        let search = done(json!({
            "root": {
                "relevance": 1.0,
                "fields": {"totalCount": 0},
                "coverage": {
                    "coverage": 50, "documents": 10, "full": false,
                    "nodes": 1, "results": 1, "resultsFull": 0,
                    "degraded": {
                        "match-phase": false, "timeout": true, "adaptive-timeout": false,
                        "anntimeout": false, "non-ideal-state": false
                    }
                }
            }
        }));
        assert_snapshot!(render_state(&search));
    }

    fn outcome() -> SearchOutcome {
        let hits: Vec<_> = (1..=3)
            .map(|i| json!({"id": format!("id:doc:doc::{i}"), "relevance": 1.0 / f64::from(i)}))
            .collect();
        SearchOutcome {
            response: serde_json::from_value(json!({
                "root": {"relevance": 1.0, "fields": {"totalCount": 3}, "children": hits}
            }))
            .unwrap(),
            elapsed: Duration::from_millis(5),
            offset: 0,
        }
    }

    #[test]
    fn test_render_a_page() {
        let response = json!({
            "root": {
                "relevance": 1.0,
                "fields": {"totalCount": 122},
                "children": [
                    {"id": "id:doc:doc::121", "relevance": 0.2},
                    {"id": "id:doc:doc::122", "relevance": 0.1}
                ]
            }
        });
        let search = SearchState::Done(Arc::new(SearchOutcome {
            response: serde_json::from_value(response).unwrap(),
            elapsed: Duration::from_millis(23),
            offset: 120,
        }));
        assert_snapshot!(render_state(&search));
    }

    #[test]
    fn test_selection_wraps_around_and_resets_the_scroll() {
        let outcome = outcome();
        let mut view = ResultsView::default();
        view.update(ResultsMsg::ScrollDown, Some(&outcome));
        assert!(view.scroll > 0);
        view.update(ResultsMsg::Previous, Some(&outcome));
        assert_eq!((view.selected(), view.scroll), (2, 0));
        view.update(ResultsMsg::Next, Some(&outcome));
        assert_eq!(view.selected(), 0);
    }

    #[test]
    fn test_scroll_stays_in_the_detail() {
        let outcome = outcome();
        let mut view = ResultsView::default();
        let lines = view.detail(&outcome).lines().count();
        (0..10).for_each(|_| view.update(ResultsMsg::ScrollDown, Some(&outcome)));
        assert_eq!(usize::from(view.scroll), lines - 1);
        view.update(ResultsMsg::ScrollUp, Some(&outcome));
        assert_eq!(usize::from(view.scroll), (lines - 1).saturating_sub(10));
    }

    #[test]
    fn test_raw_shows_the_whole_response() {
        let outcome = outcome();
        let mut view = ResultsView::default();
        assert!(view.detail(&outcome).contains("id:doc:doc::1"));
        assert!(!view.detail(&outcome).contains("totalCount"));
        view.update(ResultsMsg::ToggleRaw, Some(&outcome));
        assert!(view.is_raw());
        assert!(view.detail(&outcome).contains("totalCount"));
    }

    fn with_features() -> SearchOutcome {
        let response = json!({
            "root": {
                "relevance": 1.0,
                "fields": {"totalCount": 1},
                "children": [{
                    "id": "id:doc:doc::1",
                    "relevance": 1.5,
                    "fields": {
                        "title": "Vespa",
                        "rankfeatures": {
                            "nativeRank": 0.25, "bm25(title)": 1.5,
                            "fieldMatch(body)": 0.0, "bm25(body)": 0
                        },
                        "summaryfeatures": {"firstPhase": 1.5}
                    }
                }]
            }
        });
        SearchOutcome {
            response: serde_json::from_value(response).unwrap(),
            elapsed: Duration::from_millis(5),
            offset: 0,
        }
    }

    #[test]
    fn test_features_of_the_hit() {
        let outcome = with_features();
        let mut view = ResultsView::default();
        view.update(ResultsMsg::ToggleFeatures, Some(&outcome));
        assert!(view.shows_features());
        assert_eq!(
            view.detail(&outcome),
            "Summary features (1)\n  firstPhase   1.5\n\n\
             Rank features (4)\n  bm25(title)  1.5\n  nativeRank   0.25\n  … 2 at 0, z to show them"
        );
        // The ones at zero can be shown, they are not hidden without features
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        assert_eq!(
            view.detail(&outcome),
            "Summary features (1)\n  firstPhase        1.5\n\n\
             Rank features (4)\n  bm25(body)        0\n  bm25(title)       1.5\n  \
             fieldMatch(body)  0.0\n  nativeRank        0.25"
        );
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        // Sorted by value, the highest first
        view.update(ResultsMsg::ToggleOrder, Some(&outcome));
        assert_eq!(
            view.detail(&outcome),
            "Summary features (1, by value)\n  firstPhase   1.5\n\n\
             Rank features (4, by value)\n  bm25(title)  1.5\n  nativeRank   0.25\n  \
             … 2 at 0, z to show them"
        );
        view.update(ResultsMsg::ToggleOrder, Some(&outcome));
        // The raw response replaces the features, and the other way around
        view.update(ResultsMsg::ToggleRaw, Some(&outcome));
        assert!(!view.shows_features() && view.is_raw());
        view.update(ResultsMsg::ToggleFeatures, Some(&outcome));
        assert!(view.shows_features() && !view.is_raw());
        view.update(ResultsMsg::ToggleFeatures, Some(&outcome));
        assert!(view.detail(&outcome).contains("\"title\": \"Vespa\""));
    }

    #[test]
    fn test_zeros_only_with_the_features() {
        let outcome = with_features();
        let mut view = ResultsView::default();
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        view.update(ResultsMsg::ToggleOrder, Some(&outcome));
        assert_eq!(view, ResultsView::default());
    }

    #[test]
    fn test_the_view_of_other_results() {
        let outcome = with_features();
        let mut view = ResultsView::features_of(0);
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        view.update(ResultsMsg::ToggleOrder, Some(&outcome));
        view.update(ResultsMsg::ScrollDown, Some(&outcome));
        let other = ResultsView {
            selected: 2,
            ..view
        }
        .for_other_results();
        assert_eq!((other.selected(), other.scroll), (0, 0));
        assert!(other.shows_features() && other.zeros);
        assert_eq!(other.order, FeatureOrder::Value);

        let mut raw = ResultsView::default();
        raw.update(ResultsMsg::ToggleRaw, Some(&outcome));
        assert!(raw.for_other_results().is_raw());
    }

    #[test]
    fn test_hit_without_features() {
        let view = ResultsView::features_of(1);
        assert_eq!(view.selected(), 1);
        assert!(
            view.detail(&outcome())
                .starts_with("The hit has no features.")
        );
    }

    #[test]
    fn test_render_the_features() {
        let search = SearchState::Done(Arc::new(with_features()));
        let mut terminal = Terminal::new(TestBackend::new(80, 9)).unwrap();
        terminal
            .draw(|frame| {
                let view = ResultsView::features_of(0);
                render(&search, &view, frame, frame.area(), true);
            })
            .unwrap();
        assert_snapshot!(terminal.backend());
    }

    #[test]
    fn test_without_hits() {
        let mut view = ResultsView::default();
        view.update(ResultsMsg::Next, None);
        view.update(ResultsMsg::ScrollDown, None);
        assert_eq!(view, ResultsView::default());
    }

    #[test]
    fn test_render_the_selected_hit() {
        let search = SearchState::Done(Arc::new(outcome()));
        let mut view = ResultsView::default();
        view.update(ResultsMsg::Next, Some(&outcome()));
        let mut terminal = Terminal::new(TestBackend::new(80, 9)).unwrap();
        terminal
            .draw(|frame| render(&search, &view, frame, frame.area(), true))
            .unwrap();
        assert_snapshot!(terminal.backend());
    }

    #[test]
    fn test_other_states() {
        let states = [
            SearchState::Idle,
            SearchState::Running(1),
            SearchState::Failed("Search failed: Unexpected HTTP status 502".to_string()),
        ];
        let rendered: Vec<_> = states.iter().map(render_state).collect();
        assert_snapshot!(rendered.join("\n"));
    }
}
