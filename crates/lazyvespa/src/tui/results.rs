//! Results of the last search: the hits with the detail of the selected one, or the whole
//! response or its trace.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph, Row, Table, TableState, Wrap},
};
use serde_json::Value;

use super::model::SearchState;
use crate::core::{
    ranking::{self, FeatureOrder},
    search::SearchOutcome,
    timeline::{self, Step, Timeline},
    trace,
};

/// Widest name of a feature kept in its column, longer ones push their value.
const FEATURE_NAME_WIDTH: usize = 48;

/// Widest name of a step of the timeline kept in its column, longer ones are cut.
const STEP_NAME_WIDTH: usize = 40;

/// Own time under which a step of the timeline is taken as without time of its own, as
/// it shows as 0.000 ms.
const MIN_OWN_TIME: f64 = 0.0005;

/// Narrowest bar of the timeline, on narrow panes it is cut instead.
const MIN_BAR_WIDTH: usize = 10;

/// Colors of the own time of the steps of the timeline, by their depth.
const STEP_COLORS: [Color; 5] = [
    Color::Cyan,
    Color::Magenta,
    Color::Yellow,
    Color::Green,
    Color::Blue,
];

/// Width the detail is laid out for when only its lines are counted, which do not depend
/// on it.
const COUNTING_WIDTH: u16 = 80;

/// Lines scrolled at once in the detail.
const SCROLL_STEP: u16 = 10;

/// What the results view shows next to the hits, or instead of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Detail {
    /// The selected hit as it came, with its fields.
    #[default]
    Fields,
    /// The ranking features of the selected hit.
    Features,
    /// The whole response, instead of the hits.
    Raw,
    /// The trace of the search, instead of the hits.
    Trace,
}

impl Detail {
    /// Whether it is about the whole response, so the hits are not shown.
    fn is_whole_response(self) -> bool {
        matches!(self, Detail::Raw | Detail::Trace)
    }
}

/// State of the results view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResultsView {
    selected: usize,
    scroll: u16,
    detail: Detail,
    zeros: bool,
    order: FeatureOrder,
    messages: bool,
    zoomed: bool,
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
    /// Switch between the hits and the trace of the search.
    ToggleTrace,
    /// Show or hide the features with a value of zero, or the steps of the trace that took
    /// no time of their own.
    ToggleZeros,
    /// Sort the features by name or by value.
    ToggleOrder,
    /// Switch between the timeline of the trace and its messages.
    ToggleMessages,
    /// Zoom the timeline of the trace on the content nodes, or back to the whole search.
    ToggleZoom,
}

impl ResultsView {
    /// View showing the detail, with the hit at the index selected.
    pub fn showing(detail: Detail, selected: usize) -> Self {
        ResultsView {
            selected,
            detail,
            ..ResultsView::default()
        }
    }

    /// What is shown.
    pub fn detail_shown(&self) -> Detail {
        self.detail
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
        self.detail == Detail::Features
    }

    /// Whether the timeline of the trace is shown, rather than its messages.
    fn shows_timeline(&self) -> bool {
        self.detail == Detail::Trace && !self.messages
    }

    /// Index of the selected hit.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Whether the whole response is shown instead of the hits.
    pub fn is_raw(&self) -> bool {
        self.detail == Detail::Raw
    }

    /// Applies a message to the view of the outcome.
    pub fn update(&mut self, message: ResultsMsg, outcome: Option<&SearchOutcome>) {
        let hits = outcome.map_or(0, |outcome| outcome.response.hits().len());
        match message {
            ResultsMsg::Next | ResultsMsg::Previous if hits == 0 => {}
            ResultsMsg::Next => self.select((self.selected + 1) % hits),
            ResultsMsg::Previous => self.select((self.selected + hits - 1) % hits),
            ResultsMsg::ScrollDown => {
                let lines = outcome.map_or(0, |outcome| {
                    self.detail(outcome, COUNTING_WIDTH).lines.len()
                });
                let last = u16::try_from(lines.saturating_sub(1)).unwrap_or(u16::MAX);
                self.scroll = self.scroll.saturating_add(SCROLL_STEP).min(last);
            }
            ResultsMsg::ScrollUp => self.scroll = self.scroll.saturating_sub(SCROLL_STEP),
            ResultsMsg::ToggleRaw => self.toggle(Detail::Raw),
            ResultsMsg::ToggleFeatures => self.toggle(Detail::Features),
            ResultsMsg::ToggleTrace => self.toggle(Detail::Trace),
            ResultsMsg::ToggleZeros if self.shows_features() || self.shows_timeline() => {
                self.zeros = !self.zeros;
                self.scroll = 0;
            }
            ResultsMsg::ToggleOrder if self.shows_features() => {
                self.order = self.order.toggled();
                self.scroll = 0;
            }
            ResultsMsg::ToggleMessages if self.detail == Detail::Trace => {
                self.messages = !self.messages;
                self.scroll = 0;
            }
            ResultsMsg::ToggleZoom if self.shows_timeline() => {
                self.zoomed = !self.zoomed;
                self.scroll = 0;
            }
            ResultsMsg::ToggleZeros
            | ResultsMsg::ToggleOrder
            | ResultsMsg::ToggleMessages
            | ResultsMsg::ToggleZoom => {}
        }
    }

    /// Shows the detail, or the fields of the hit if it is already shown.
    fn toggle(&mut self, detail: Detail) {
        self.detail = if self.detail == detail {
            Detail::Fields
        } else {
            detail
        };
        self.scroll = 0;
    }

    /// Selects a hit, showing its detail from the start.
    fn select(&mut self, index: usize) {
        self.selected = index;
        self.scroll = 0;
    }

    /// Text of the detail laid out for the width: the selected hit or its features, or the
    /// whole response or its trace.
    fn detail(&self, outcome: &SearchOutcome, width: u16) -> Text<'static> {
        let hit = outcome.response.hits().get(self.selected);
        let pretty = match (self.detail, hit) {
            (Detail::Raw, _) => serde_json::to_string_pretty(&outcome.response),
            (Detail::Trace, _) => {
                return self.trace_detail(outcome.response.trace.as_ref(), width);
            }
            (Detail::Features, Some(hit)) => {
                return Text::from(features_text(hit, self.zeros, self.order));
            }
            (_, hit) => serde_json::to_string_pretty(&hit),
        };
        Text::from(pretty.unwrap_or_else(|e| format!("Unable to show the JSON: {e}")))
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
            if view.detail.is_whole_response() {
                let detail = Paragraph::new(view.detail(outcome, body.width));
                frame.render_widget(detail.scroll((view.scroll, 0)), body);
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
            let width = border.inner(detail_area).width;
            let detail = Paragraph::new(view.detail(outcome, width)).scroll((view.scroll, 0));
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

impl ResultsView {
    /// The trace laid out for the width: the timeline of its steps, of the whole search or
    /// zoomed on its content nodes, or its messages if asked for or if it has no timestamps.
    fn trace_detail(&self, trace: Option<&Value>, width: u16) -> Text<'static> {
        let lines = trace.map(trace::lines).unwrap_or_default();
        if lines.is_empty() {
            return Text::from(format!(
                "The response has no trace.\nAdd {}={} and {}=true to the parameters, \
             up to 9 for more details.",
                trace::TRACE_LEVEL,
                trace::DEFAULT_LEVEL,
                trace::TRACE_TIMESTAMPS,
            ));
        }
        let timeline = trace.and_then(timeline::timeline);
        match timeline {
            Some(timeline) if !self.messages && self.zoomed => match timeline.content_nodes() {
                Some(zoomed) => timeline_text(&zoomed, self.zeros, ZOOM_OUT, width),
                None => Text::from(vec![
                    Line::from("The trace has no times of content nodes."),
                    Line::from(ZOOM_OUT).dim(),
                ]),
            },
            Some(timeline) if !self.messages => {
                timeline_text(&timeline, self.zeros, ZOOM_IN, width)
            }
            Some(_) => {
                let mut text = Text::from(Line::from("m to see the timeline").dim());
                // The calls of the searchers are in the timeline
                let lines = lines
                    .into_iter()
                    .filter(|line| !timeline::is_searcher_call(&line.message));
                text.extend(Text::from(messages_text(lines)));
                text
            }
            None => {
                let mut text = Text::from(
                    Line::from(format!(
                        "Add {}=true to the parameters to see how long each step took.",
                        trace::TRACE_TIMESTAMPS
                    ))
                    .dim(),
                );
                text.extend(Text::from(messages_text(lines)));
                text
            }
        }
    }
}

/// Messages of the trace, indented by their depth in it, after their times if they have.
fn messages_text(lines: impl IntoIterator<Item = trace::TraceLine>) -> String {
    let lines: Vec<_> = lines.into_iter().collect();
    let timed = lines.iter().any(|line| line.timestamp.is_some());
    let lines: Vec<String> = lines
        .iter()
        .map(|line| {
            let time = match line.timestamp {
                Some(time) => format!("{:>8}  ", millis(time)),
                None if timed => " ".repeat(10),
                None => String::new(),
            };
            let indent = format!("{}{}", " ".repeat(time.len()), "  ".repeat(line.depth));
            // The lines of a message stay under its first one
            let message = line.message.replace('\n', &format!("\n{indent}  "));
            format!("{time}{}{message}", "  ".repeat(line.depth))
        })
        .collect();
    lines.join("\n")
}

/// Hint of the timeline of the whole search to zoom on the content nodes.
const ZOOM_IN: &str = "c to zoom on the content nodes";

/// Hint of the timeline zoomed on the content nodes to see the whole search.
const ZOOM_OUT: &str = "c to see the whole search";

/// Timeline of the steps laid out for the width: a row for each step with its name, its own
/// time and a bar of when it ran, filled when the time was its own. The steps without own
/// time are only counted, unless asked for. The footer ends with the hint about the zoom.
fn timeline_text(timeline: &Timeline, zeros: bool, zoom: &str, width: u16) -> Text<'static> {
    let shown: Vec<&Step> = timeline
        .steps
        .iter()
        .filter(|step| zeros || step.own_time() >= MIN_OWN_TIME)
        .collect();
    let label = |step: &Step| format!("{}{}", "  ".repeat(step.depth), step.name);
    let name_width = shown
        .iter()
        .map(|step| label(step).chars().count())
        .max()
        .unwrap_or(0)
        .clamp(4, STEP_NAME_WIDTH);
    let time_width = shown
        .iter()
        .map(|step| millis(step.own_time()).len())
        .max()
        .unwrap_or(0)
        .max(3);
    let bar_width = usize::from(width)
        .saturating_sub(name_width + time_width + 4)
        .max(MIN_BAR_WIDTH);
    // From the start of the span, which is the start of the search unless zoomed
    let mut lines = vec![
        Line::from(format!(
            "{:<name_width$}  {:>time_width$}  0{:>width$}",
            "step",
            "own",
            millis(timeline.end - timeline.start),
            width = bar_width - 1
        ))
        .dim(),
    ];
    for step in shown.iter().copied() {
        let mut spans = vec![Span::from(format!(
            "{:<name_width$}  {:>time_width$}  ",
            cut(&label(step), name_width),
            millis(step.own_time())
        ))];
        spans.extend(bar(step, timeline, bar_width));
        lines.push(Line::from(spans));
    }
    let hidden = timeline.steps.len() - shown.len();
    if hidden > 0 {
        let steps = if hidden == 1 { "step" } else { "steps" };
        lines.push(
            Line::from(format!(
                "… {hidden} {steps} without time of their own, z to show them"
            ))
            .dim(),
        );
    }
    lines.push(Line::from(format!("m to see the messages · {zoom}")).dim());
    Text::from(lines)
}

/// What a cell of the bar of a step shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    /// Before or after the step.
    Outside,
    /// While the step waited for the steps it called.
    Calling,
    /// While the time was its own.
    Own,
}

/// Bar of when the step ran, in cells of the width for the span of the timeline.
fn bar(step: &Step, timeline: &Timeline, width: usize) -> Vec<Span<'static>> {
    let span = timeline.end - timeline.start;
    let scale = width as f64 / if span > 0.0 { span } else { 1.0 };
    // Cells of a time span, at least one even if it took no time
    let cells = |start: f64, end: f64| {
        let offset = |time: f64| (time - timeline.start).max(0.0) * scale;
        let first = (offset(start).floor() as usize).min(width - 1);
        let last = (offset(end).ceil() as usize).clamp(first + 1, width);
        first..last
    };
    let mut row = vec![Cell::Outside; width];
    row[cells(step.start, step.end)].fill(Cell::Calling);
    for &(start, end) in &step.own {
        if end > start {
            row[cells(start, end)].fill(Cell::Own);
        }
    }
    let color = STEP_COLORS[step.depth % STEP_COLORS.len()];
    let used = row
        .iter()
        .rposition(|&cell| cell != Cell::Outside)
        .map_or(0, |last| last + 1);
    row[..used]
        .chunk_by(|a, b| a == b)
        .map(|cells| match cells[0] {
            Cell::Outside => Span::from(" ".repeat(cells.len())),
            Cell::Calling => Span::from("─".repeat(cells.len())).fg(color).dim(),
            Cell::Own => Span::from("█".repeat(cells.len())).fg(color),
        })
        .collect()
}

/// Time in milliseconds, with decimals only when it is short.
fn millis(time: f64) -> String {
    if time.fract() == 0.0 || time >= 100.0 {
        format!("{time:.0} ms")
    } else if time >= 1.0 {
        format!("{time:.1} ms")
    } else {
        format!("{time:.3} ms")
    }
}

/// The text up to the width, with an ellipsis when it is cut.
fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
    cut.push('…');
    cut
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

    /// Text of the detail of the view, as laid out for a pane of 80 columns.
    fn detail(view: &ResultsView, outcome: &SearchOutcome) -> String {
        let text = view.detail(outcome, 80);
        let lines: Vec<String> = text.lines.iter().map(ToString::to_string).collect();
        lines.join("\n")
    }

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
        let lines = detail(&view, &outcome).lines().count();
        (0..10).for_each(|_| view.update(ResultsMsg::ScrollDown, Some(&outcome)));
        assert_eq!(usize::from(view.scroll), lines - 1);
        view.update(ResultsMsg::ScrollUp, Some(&outcome));
        assert_eq!(usize::from(view.scroll), (lines - 1).saturating_sub(10));
    }

    #[test]
    fn test_raw_shows_the_whole_response() {
        let outcome = outcome();
        let mut view = ResultsView::default();
        assert!(detail(&view, &outcome).contains("id:doc:doc::1"));
        assert!(!detail(&view, &outcome).contains("totalCount"));
        view.update(ResultsMsg::ToggleRaw, Some(&outcome));
        assert!(view.is_raw());
        assert!(detail(&view, &outcome).contains("totalCount"));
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
            detail(&view, &outcome),
            "Summary features (1)\n  firstPhase   1.5\n\n\
             Rank features (4)\n  bm25(title)  1.5\n  nativeRank   0.25\n  … 2 at 0, z to show them"
        );
        // The ones at zero can be shown, they are not hidden without features
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        assert_eq!(
            detail(&view, &outcome),
            "Summary features (1)\n  firstPhase        1.5\n\n\
             Rank features (4)\n  bm25(body)        0\n  bm25(title)       1.5\n  \
             fieldMatch(body)  0.0\n  nativeRank        0.25"
        );
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        // Sorted by value, the highest first
        view.update(ResultsMsg::ToggleOrder, Some(&outcome));
        assert_eq!(
            detail(&view, &outcome),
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
        assert!(detail(&view, &outcome).contains("\"title\": \"Vespa\""));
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
        let mut view = ResultsView::showing(Detail::Features, 0);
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

    fn traced() -> SearchOutcome {
        let response = json!({
            "trace": {"children": [
                {"message": "Using query profile 'default'"},
                {"children": [
                    {"message": "Query tree: WEAKAND{\n  WORD{\"vespa\"}\n}\n"},
                    {"message": [{"distribution-key": 0, "duration_ms": 0.3}]}
                ]},
                {"message": "Query time: 3 ms"}
            ]},
            "root": {
                "relevance": 1.0,
                "fields": {"totalCount": 1},
                "children": [{"id": "id:doc:doc::1", "relevance": 1.0}]
            }
        });
        SearchOutcome {
            response: serde_json::from_value(response).unwrap(),
            elapsed: Duration::from_millis(5),
            offset: 0,
        }
    }

    /// Search with a trace with timestamps, through searchers and a content node.
    fn timed() -> SearchOutcome {
        let invoke = |searcher: &str, timestamp: u32| {
            json!({
                "message": format!("Invoke searcher 'com.example.{searcher} in vespa'"),
                "timestamp": timestamp
            })
        };
        let back = |searcher: &str, timestamp: u32| {
            json!({
                "message": format!("Return searcher 'com.example.{searcher} in vespa'"),
                "timestamp": timestamp
            })
        };
        let response = json!({
            "trace": {"children": [
                {"message": "Using query profile 'default'"},
                {"children": [
                    invoke("StatisticsSearcher", 0),
                    invoke("ParsingSearcher", 0),
                    {"message": "Query parsed", "timestamp": 4},
                    invoke("IdleSearcher", 4),
                    invoke("ClusterSearcher", 4),
                    {"message": [{
                        "distribution-key": 0, "document-type": "doc", "duration_ms": 2.0
                    }], "timestamp": 8},
                    back("ClusterSearcher", 10),
                    back("IdleSearcher", 10),
                    back("ParsingSearcher", 10),
                    back("StatisticsSearcher", 16)
                ]}
            ]},
            "root": {"relevance": 1.0, "fields": {"totalCount": 0}}
        });
        SearchOutcome {
            response: serde_json::from_value(response).unwrap(),
            elapsed: Duration::from_millis(20),
            offset: 0,
        }
    }

    #[test]
    fn test_the_timeline() {
        let outcome = timed();
        let mut view = ResultsView::showing(Detail::Trace, 0);
        let timeline = detail(&view, &outcome);
        let names: Vec<_> = timeline
            .lines()
            .map(|line| line.split("  ").next().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "step",
                "StatisticsSearcher",
                "ParsingSearcher",
                "ClusterSearcher",
                "",
                "… 1 step without time of their own, z to show them",
                "m to see the messages · c to zoom on the content nodes"
            ]
        );
        assert!(timeline.contains("  content node 0 (doc)  2 ms"));

        // With the steps without own time
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        let timeline = detail(&view, &outcome);
        assert!(
            timeline
                .lines()
                .any(|line| line.starts_with("IdleSearcher ") && line.contains(" 0 ms "))
        );
        assert!(timeline.ends_with("c to zoom on the content nodes"));

        // The messages, without the calls to the searchers that are in the timeline
        view.update(ResultsMsg::ToggleMessages, Some(&outcome));
        assert_eq!(
            detail(&view, &outcome),
            "m to see the timeline\n          \
             Using query profile 'default'\n    \
             4 ms    Query parsed\n    \
             8 ms    [{\"distribution-key\":0,\"document-type\":\"doc\",\"duration_ms\":2.0}]"
        );
        view.update(ResultsMsg::ToggleMessages, Some(&outcome));
        assert!(detail(&view, &outcome).starts_with("step"));

        // Only in the trace
        let mut view = ResultsView::default();
        view.update(ResultsMsg::ToggleMessages, Some(&outcome));
        view.update(ResultsMsg::ToggleZeros, Some(&outcome));
        assert_eq!(view, ResultsView::default());
    }

    #[test]
    fn test_zoom_on_the_content_nodes() {
        let outcome = timed();
        let mut view = ResultsView::showing(Detail::Trace, 0);
        view.update(ResultsMsg::ToggleZoom, Some(&outcome));
        let zoomed = detail(&view, &outcome);
        let lines: Vec<_> = zoomed.lines().collect();
        assert_eq!(lines.len(), 3);
        // From when the content node started to when it ended
        assert!(lines[0].starts_with("step") && lines[0].ends_with(" 2 ms"));
        assert!(lines[1].starts_with("content node 0 (doc)  2 ms  █"));
        assert_eq!(
            lines[2],
            "m to see the messages · c to see the whole search"
        );

        view.update(ResultsMsg::ToggleZoom, Some(&outcome));
        assert!(detail(&view, &outcome).contains("StatisticsSearcher"));

        // Without content nodes
        let mut view = ResultsView::showing(Detail::Trace, 0);
        let mut outcome = timed();
        if let Some(trace) = &mut outcome.response.trace {
            trace["children"][1]["children"][5]["message"] = json!("No content nodes");
        }
        view.update(ResultsMsg::ToggleZoom, Some(&outcome));
        assert_eq!(
            detail(&view, &outcome),
            "The trace has no times of content nodes.\nc to see the whole search"
        );
    }

    #[test]
    fn test_render_the_timeline() {
        let search = SearchState::Done(Arc::new(timed()));
        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        terminal
            .draw(|frame| {
                let view = ResultsView::showing(Detail::Trace, 0);
                render(&search, &view, frame, frame.area(), true);
            })
            .unwrap();
        assert_snapshot!(terminal.backend());
    }

    #[test]
    fn test_the_trace() {
        let outcome = traced();
        let mut view = ResultsView::default();
        view.update(ResultsMsg::ToggleTrace, Some(&outcome));
        assert_eq!(view.detail_shown(), Detail::Trace);
        // Without timestamps there is no timeline
        assert_eq!(
            detail(&view, &outcome),
            "Add trace.timestamps=true to the parameters to see how long each step took.\n\
             Using query profile 'default'\n  \
             Query tree: WEAKAND{\n      WORD{\"vespa\"}\n    }\n  \
             [{\"distribution-key\":0,\"duration_ms\":0.3}]\n\
             Query time: 3 ms"
        );
        // The features replace it, and the trace toggles back to the fields
        view.update(ResultsMsg::ToggleFeatures, Some(&outcome));
        assert!(view.shows_features());
        view.update(ResultsMsg::ToggleTrace, Some(&outcome));
        view.update(ResultsMsg::ToggleTrace, Some(&outcome));
        assert_eq!(view.detail_shown(), Detail::Fields);
    }

    #[test]
    fn test_response_without_trace() {
        let view = ResultsView::showing(Detail::Trace, 0);
        assert!(detail(&view, &outcome()).starts_with("The response has no trace."));
    }

    #[test]
    fn test_render_the_trace() {
        let search = SearchState::Done(Arc::new(traced()));
        let mut terminal = Terminal::new(TestBackend::new(60, 9)).unwrap();
        terminal
            .draw(|frame| {
                let view = ResultsView::showing(Detail::Trace, 0);
                render(&search, &view, frame, frame.area(), true);
            })
            .unwrap();
        assert_snapshot!(terminal.backend());
    }

    #[test]
    fn test_hit_without_features() {
        let view = ResultsView::showing(Detail::Features, 1);
        assert_eq!(view.selected(), 1);
        assert!(detail(&view, &outcome()).starts_with("The hit has no features."));
    }

    #[test]
    fn test_render_the_features() {
        let search = SearchState::Done(Arc::new(with_features()));
        let mut terminal = Terminal::new(TestBackend::new(80, 9)).unwrap();
        terminal
            .draw(|frame| {
                let view = ResultsView::showing(Detail::Features, 0);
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
