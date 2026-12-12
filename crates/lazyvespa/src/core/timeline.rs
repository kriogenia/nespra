//! Timeline of a search, from a trace with timestamps: the steps it went through as spans
//! of time, and how much of each was its own and not of the steps it called.
//!
//! The steps are the searchers of the container, from their invocation to their return,
//! and the content nodes with the phases and match threads they report.

use serde_json::Value;

/// Prefix of the message of the container when it calls a searcher.
const INVOKE: &str = "Invoke searcher '";

/// Prefix of the message of the container when a searcher returns.
const RETURN: &str = "Return searcher '";

/// A step of the search, with its times in milliseconds since the search started.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Name of the searcher, content node, phase or event.
    pub name: String,
    /// How deep the step is, from 0: searchers by chain, and the content nodes and their
    /// phases under the searcher that dispatched to them.
    pub depth: usize,
    /// When it started.
    pub start: f64,
    /// When it ended.
    pub end: f64,
    /// Parts of the step not spent in the steps it called, in order.
    pub own: Vec<(f64, f64)>,
    /// Whether it is a content node or one of its phases or events, rather than a
    /// searcher of the container.
    pub content: bool,
}

impl Step {
    /// Time spent in the step and not in the steps it called.
    pub fn own_time(&self) -> f64 {
        // Not sum, which gives -0 without parts
        self.own
            .iter()
            .fold(0.0, |time, (start, end)| time + end - start)
    }
}

/// Steps of a search in the order they started, in a span of time.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    /// The steps, each followed by the steps it called.
    pub steps: Vec<Step>,
    /// When the span starts, in milliseconds since the search started: 0 for the whole
    /// search.
    pub start: f64,
    /// When the span ends, when the last of the steps ended.
    pub end: f64,
}

impl Timeline {
    /// Timeline of only the content nodes with their phases, from when the first one
    /// started to when the last one ended, as they take a fraction of the search. None if
    /// there are no times of content nodes.
    pub fn content_nodes(&self) -> Option<Timeline> {
        let steps: Vec<Step> = self
            .steps
            .iter()
            .filter(|step| step.content)
            .cloned()
            .collect();
        let start = steps.iter().map(|step| step.start).reduce(f64::min)?;
        let end = steps.iter().map(|step| step.end).fold(start, f64::max);
        let top = steps.iter().map(|step| step.depth).min().unwrap_or(0);
        let steps = steps
            .into_iter()
            .map(|step| Step {
                depth: step.depth - top,
                ..step
            })
            .collect();
        Some(Timeline { steps, start, end })
    }
}

/// Timeline of the trace, if its messages have timestamps (`trace.timestamps=true`) and
/// there are steps in it.
pub fn timeline(trace: &Value) -> Option<Timeline> {
    let mut builder = Builder::default();
    builder.visit(trace, 0);
    builder.finish()
}

/// Whether the message is the call or the return of a searcher, which the timeline shows.
pub fn is_searcher_call(message: &str) -> bool {
    message.starts_with(INVOKE) || message.starts_with(RETURN)
}

/// A step while the timeline is built, with the steps it called.
#[derive(Debug)]
struct Node {
    name: String,
    /// Searcher of the step, to match its return.
    searcher: Option<String>,
    depth: usize,
    start: f64,
    end: Option<f64>,
    children: Vec<usize>,
    content: bool,
}

impl Node {
    /// A content node, or one of its phases or events.
    fn content(name: impl Into<String>, depth: usize, start: f64, end: f64) -> Self {
        Node {
            name: name.into(),
            searcher: None,
            depth,
            start,
            end: Some(end),
            children: Vec::new(),
            content: true,
        }
    }
}

/// Builds the timeline from the messages of the trace in order.
#[derive(Debug, Default)]
struct Builder {
    nodes: Vec<Node>,
    roots: Vec<usize>,
    /// Searchers invoked and not returned yet, the last one called the most recently.
    open: Vec<usize>,
    /// Timestamp of the last message.
    last: Option<f64>,
}

impl Builder {
    /// Takes the message of a node of the trace, and of its children.
    fn visit(&mut self, node: &Value, depth: usize) {
        let timestamp = node.get("timestamp").and_then(Value::as_f64);
        if let (Some(message), Some(time)) = (node.get("message"), timestamp) {
            self.last = Some(self.last.map_or(time, |last| last.max(time)));
            self.message(message, depth, time);
        }
        for child in node
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // Nodes only grouping children add a level, like the messages
            let depth = if child.get("message").is_some() {
                depth
            } else {
                depth + 1
            };
            self.visit(child, depth);
        }
    }

    fn message(&mut self, message: &Value, depth: usize, time: f64) {
        match message {
            Value::String(text) => {
                if let Some(searcher) = searcher(text, INVOKE) {
                    let parent = self.open.last().copied();
                    let index = self.add(
                        parent,
                        Node {
                            name: short_name(searcher).to_string(),
                            searcher: Some(searcher.to_string()),
                            depth,
                            start: time,
                            end: None,
                            children: Vec::new(),
                            content: false,
                        },
                    );
                    self.open.push(index);
                } else if let Some(searcher) = searcher(text, RETURN) {
                    self.close(searcher, time);
                }
            }
            // The times the content nodes report to the searcher dispatching to them
            Value::Array(nodes) => {
                for node in nodes {
                    self.content_node(node, depth, time);
                }
            }
            _ => {}
        }
    }

    /// Adds a step called by the parent, or one at the top.
    fn add(&mut self, parent: Option<usize>, node: Node) -> usize {
        let index = self.nodes.len();
        self.nodes.push(node);
        match parent {
            Some(parent) => self.nodes[parent].children.push(index),
            None => self.roots.push(index),
        }
        index
    }

    /// Ends the searcher, and the ones it called that did not return.
    fn close(&mut self, searcher: &str, time: f64) {
        let Some(position) = self
            .open
            .iter()
            .rposition(|&index| self.nodes[index].searcher.as_deref() == Some(searcher))
        else {
            return;
        };
        for index in self.open.drain(position..) {
            self.nodes[index].end.get_or_insert(time);
        }
    }

    /// Adds a content node, with its phases, ending when its times were traced.
    fn content_node(&mut self, node: &Value, depth: usize, time: f64) {
        let Some(duration) = node.get("duration_ms").and_then(Value::as_f64) else {
            return;
        };
        let start = (time - duration).max(0.0);
        let mut name = "content node".to_string();
        if let Some(key) = node.get("distribution-key") {
            name.push_str(&format!(" {key}"));
        }
        if let Some(document_type) = node.get("document-type").and_then(Value::as_str) {
            name.push_str(&format!(" ({document_type})"));
        }
        let parent = self.open.last().copied();
        let depth = parent.map_or(depth, |parent| self.nodes[parent].depth + 1);
        let index = self.add(parent, Node::content(name, depth, start, time));
        if let Some(traces) = node.get("traces").and_then(Value::as_array) {
            self.events(traces, start, time, depth + 1, index);
        }
    }

    /// Adds the events of a content node from its base time, each one lasting until the
    /// next, and the last one until the end.
    fn events(&mut self, events: &[Value], base: f64, end: f64, depth: usize, parent: usize) {
        let starts: Vec<Option<f64>> = events
            .iter()
            .map(|event| first_time(event).map(|time| base + time))
            .collect();
        for (position, event) in events.iter().enumerate() {
            let Some(start) = starts[position] else {
                continue;
            };
            let next = starts[position + 1..]
                .iter()
                .flatten()
                .next()
                .copied()
                .unwrap_or(end)
                .max(start);
            // A phase reports its time when it ends
            let stamp = event
                .get("timestamp_ms")
                .and_then(Value::as_f64)
                .map(|time| base + time)
                .filter(|&time| time >= start);
            let name = event_name(event);
            if let Some(nested) = event.get("traces").and_then(Value::as_array) {
                let phase_end = stamp.unwrap_or(next);
                let index = self.add(Some(parent), Node::content(name, depth, start, phase_end));
                self.events(nested, base, phase_end, depth + 1, index);
            } else if let Some(threads) = event.get("threads").and_then(Value::as_array) {
                let phase_end = stamp.unwrap_or(next);
                let index = self.add(Some(parent), Node::content(name, depth, start, phase_end));
                for (number, thread) in threads.iter().enumerate() {
                    let Some(traces) = thread.get("traces").and_then(Value::as_array) else {
                        continue;
                    };
                    let times = traces.iter().filter_map(first_time);
                    let Some((first, last)) = times.fold(None, |range, time| match range {
                        None => Some((time, time)),
                        Some((first, last)) => Some((f64::min(first, time), f64::max(last, time))),
                    }) else {
                        continue;
                    };
                    let thread = Node::content(
                        format!("thread {number}"),
                        depth + 1,
                        base + first,
                        base + last,
                    );
                    let thread = self.add(Some(index), thread);
                    self.events(traces, base, base + last, depth + 2, thread);
                }
            } else {
                self.add(Some(parent), Node::content(name, depth, start, next));
            }
        }
    }

    fn finish(mut self) -> Option<Timeline> {
        let last = self.last?;
        for index in std::mem::take(&mut self.open) {
            self.nodes[index].end.get_or_insert(last);
        }
        if self.nodes.is_empty() {
            return None;
        }
        let top = self.nodes.iter().map(|node| node.depth).min().unwrap_or(0);
        let mut steps = Vec::with_capacity(self.nodes.len());
        for &root in &self.roots {
            self.flatten(root, top, &mut steps);
        }
        let end = steps.iter().map(|step| step.end).fold(last, f64::max);
        Some(Timeline {
            steps,
            start: 0.0,
            end,
        })
    }

    /// Adds the step and the steps it called, with its depth from the top one.
    fn flatten(&self, index: usize, top: usize, steps: &mut Vec<Step>) {
        let node = &self.nodes[index];
        let end = node.end.unwrap_or(node.start).max(node.start);
        let mut called: Vec<(f64, f64)> = node
            .children
            .iter()
            .map(|&child| {
                let child = &self.nodes[child];
                let child_end = child.end.unwrap_or(child.start);
                (child.start.max(node.start), child_end.min(end))
            })
            .collect();
        called.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut own = Vec::new();
        let mut cursor = node.start;
        for (start, end) in called {
            if start > cursor {
                own.push((cursor, start));
            }
            cursor = cursor.max(end);
        }
        if end > cursor {
            own.push((cursor, end));
        }
        steps.push(Step {
            name: node.name.clone(),
            depth: node.depth - top,
            start: node.start,
            end,
            own,
            content: node.content,
        });
        for &child in &node.children {
            self.flatten(child, top, steps);
        }
    }
}

/// The searcher in the message with the prefix, like `com.example.MySearcher in chain`.
fn searcher<'a>(message: &'a str, prefix: &str) -> Option<&'a str> {
    message.strip_prefix(prefix)?.strip_suffix('\'')
}

/// Name of the searcher without its package or the bundle it comes from.
fn short_name(searcher: &str) -> &str {
    let class = searcher.split(" in ").next().unwrap_or(searcher);
    class.rsplit('.').next().unwrap_or(class)
}

/// When an event of a content node started: its first event for a phase, or its time.
fn first_time(event: &Value) -> Option<f64> {
    if let Some(nested) = event.get("traces").and_then(Value::as_array)
        && let Some(time) = nested.iter().find_map(first_time)
    {
        return Some(time);
    }
    if let Some(threads) = event.get("threads").and_then(Value::as_array) {
        let first = threads
            .iter()
            .filter_map(|thread| {
                thread
                    .get("traces")?
                    .as_array()?
                    .iter()
                    .find_map(first_time)
            })
            .reduce(f64::min);
        if first.is_some() {
            return first;
        }
    }
    event.get("timestamp_ms").and_then(Value::as_f64)
}

/// Name of an event of a content node: what it says, or the phase it tags.
fn event_name(event: &Value) -> String {
    if let Some(text) = event.get("event").and_then(Value::as_str) {
        return text.to_string();
    }
    match event.get("tag").and_then(Value::as_str) {
        Some(tag) => tag.replace('_', " "),
        None => "step".to_string(),
    }
}

#[cfg(test)]
mod test {
    use serde_json::json;

    use super::*;

    fn message(message: impl Into<Value>, timestamp: f64) -> Value {
        json!({"message": message.into(), "timestamp": timestamp})
    }

    fn invoke(searcher: &str, timestamp: f64) -> Value {
        message(
            format!("{INVOKE}com.example.{searcher} in vespa'"),
            timestamp,
        )
    }

    fn back(searcher: &str, timestamp: f64) -> Value {
        message(
            format!("{RETURN}com.example.{searcher} in vespa'"),
            timestamp,
        )
    }

    fn summary(timeline: &Timeline) -> Vec<(String, usize, f64, f64, f64)> {
        timeline
            .steps
            .iter()
            .map(|step| {
                let round = |time: f64| (time * 1000.0).round() / 1000.0;
                (
                    step.name.clone(),
                    step.depth,
                    round(step.start),
                    round(step.end),
                    round(step.own_time()),
                )
            })
            .collect()
    }

    #[test]
    fn test_searchers_and_content_nodes() {
        let trace = json!({"children": [
            {"message": "Using query profile 'default'"},
            {"children": [
                invoke("Statistics", 0.0),
                invoke("Parser", 0.0),
                message("Query parsed", 4.0),
                invoke("Federation", 4.0),
                {"children": [
                    invoke("Cluster", 5.0),
                    message(json!([{
                        "distribution-key": 0,
                        "document-type": "doc",
                        "duration_ms": 2.0,
                        "traces": [
                            {"timestamp_ms": 0.0, "event": "searching", "tag": "query_start"},
                            {"tag": "query_setup", "timestamp_ms": 1.0, "traces": [
                                {"timestamp_ms": 0.2, "event": "Start query setup"},
                                {"timestamp_ms": 0.5, "event": "Build plan"}
                            ]},
                            {"tag": "query_execution", "timestamp_ms": 1.8, "threads": [
                                {"traces": [
                                    {"timestamp_ms": 1.0, "event": "Start match"},
                                    {"timestamp_ms": 1.6, "event": "Done"}
                                ]}
                            ]},
                            {"timestamp_ms": 1.9, "event": "returning", "tag": "query_reply"}
                        ]
                    }]), 9.0),
                    back("Cluster", 10.0)
                ]},
                back("Federation", 10.0),
                back("Parser", 10.0),
                back("Statistics", 15.0)
            ]}
        ]});
        let timeline = timeline(&trace).unwrap();
        assert_eq!(timeline.end, 15.0);
        let steps = |entries: &[(&str, usize, f64, f64, f64)]| {
            entries
                .iter()
                .map(|&(name, depth, start, end, own)| (name.to_string(), depth, start, end, own))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            summary(&timeline),
            steps(&[
                ("Statistics", 0, 0.0, 15.0, 5.0),
                ("Parser", 0, 0.0, 10.0, 4.0),
                ("Federation", 0, 4.0, 10.0, 1.0),
                ("Cluster", 1, 5.0, 10.0, 3.0),
                ("content node 0 (doc)", 2, 7.0, 9.0, 0.1),
                ("searching", 3, 7.0, 7.2, 0.2),
                ("query setup", 3, 7.2, 8.0, 0.0),
                ("Start query setup", 4, 7.2, 7.5, 0.3),
                ("Build plan", 4, 7.5, 8.0, 0.5),
                ("query execution", 3, 8.0, 8.8, 0.2),
                ("thread 0", 4, 8.0, 8.6, 0.0),
                ("Start match", 5, 8.0, 8.6, 0.6),
                ("Done", 5, 8.6, 8.6, 0.0),
                ("returning", 3, 8.9, 9.0, 0.1),
            ])
        );
        let parser = &timeline.steps[1];
        assert_eq!(parser.own, [(0.0, 4.0)]);
        let cluster = &timeline.steps[3];
        assert_eq!(cluster.own, [(5.0, 7.0), (9.0, 10.0)]);
    }

    #[test]
    fn test_content_nodes() {
        let node = |key: u32, duration: f64| {
            json!({"distribution-key": key, "duration_ms": duration, "traces": [
                {"timestamp_ms": 0.0, "event": "searching"}
            ]})
        };
        let trace = json!({"children": [
            invoke("Cluster", 2.0),
            {"children": [message(json!([node(0, 1.5), node(1, 0.5)]), 6.0)]},
            back("Cluster", 8.0)
        ]});
        let whole = timeline(&trace).unwrap();
        assert_eq!((whole.start, whole.end), (0.0, 8.0));
        assert!(!whole.steps[0].content);

        let zoomed = whole.content_nodes().unwrap();
        assert_eq!((zoomed.start, zoomed.end), (4.5, 6.0));
        let steps: Vec<_> = zoomed
            .steps
            .iter()
            .map(|step| (step.name.as_str(), step.depth, step.start, step.end))
            .collect();
        assert_eq!(
            steps,
            [
                ("content node 0", 0, 4.5, 6.0),
                ("searching", 1, 4.5, 6.0),
                ("content node 1", 0, 5.5, 6.0),
                ("searching", 1, 5.5, 6.0),
            ]
        );
        assert!(zoomed.steps.iter().all(|step| step.content));

        let searchers = json!({"children": [invoke("Cluster", 2.0), back("Cluster", 8.0)]});
        assert_eq!(timeline(&searchers).unwrap().content_nodes(), None);
    }

    #[test]
    fn test_searchers_without_return() {
        let trace = json!({"children": [
            invoke("Outer", 1.0),
            invoke("Inner", 2.0),
            back("Outer", 6.0),
            invoke("Unfinished", 7.0),
            message("Last", 9.0),
            back("Unknown", 9.0)
        ]});
        let timeline = timeline(&trace).unwrap();
        let ends: Vec<_> = timeline
            .steps
            .iter()
            .map(|step| (step.name.as_str(), step.start, step.end))
            .collect();
        assert_eq!(
            ends,
            [
                ("Outer", 1.0, 6.0),
                ("Inner", 2.0, 6.0),
                ("Unfinished", 7.0, 9.0)
            ]
        );
    }

    #[test]
    fn test_without_timeline() {
        // Without timestamps, as without trace.timestamps=true
        let trace = json!({"children": [
            {"message": format!("{INVOKE}com.example.Searcher in vespa'")},
            {"message": format!("{RETURN}com.example.Searcher in vespa'")}
        ]});
        assert_eq!(timeline(&trace), None);
        // Timestamps without steps
        assert_eq!(
            timeline(&json!({"children": [message("Query", 1.0)]})),
            None
        );
        assert_eq!(timeline(&json!(null)), None);
    }

    #[test]
    fn test_names() {
        assert!(is_searcher_call(&format!("{INVOKE}a in b'")));
        assert!(is_searcher_call(&format!("{RETURN}a in b'")));
        assert!(!is_searcher_call("Query parsed"));
        assert_eq!(
            short_name("com.yahoo.prelude.statistics.StatisticsSearcher in native"),
            "StatisticsSearcher"
        );
        assert_eq!(short_name("federation in native"), "federation");
    }
}
