//! Trace of a search: the messages of the components of Vespa it went through, to see how
//! the query was understood and run.

use serde_json::Value;

use super::query::QueryRequest;

/// Parameter setting how detailed the trace is, from 1 to 9. No trace when not set or 0.
pub const TRACE_LEVEL: &str = "trace.level";

/// Parameter adding to each message of the trace when it was written, in milliseconds
/// since the search started, which the [timeline](super::timeline) needs.
pub const TRACE_TIMESTAMPS: &str = "trace.timestamps";

/// Level asked for when the request has no trace: how the query was parsed and
/// transformed, and the times of the content nodes, without every searcher invoked.
pub const DEFAULT_LEVEL: u8 = 3;

/// Whether the request asks for a trace.
pub fn traces(request: &QueryRequest) -> bool {
    match request.extra_fields.get(TRACE_LEVEL) {
        Some(Value::Number(level)) => level.as_f64().is_some_and(|level| level > 0.0),
        Some(Value::String(level)) => level.trim().parse::<u8>().is_ok_and(|level| level > 0),
        _ => false,
    }
}

/// The request asking also for a trace of the [default level](DEFAULT_LEVEL), with the
/// timestamps of its messages.
pub fn with_trace(request: &QueryRequest) -> QueryRequest {
    let mut request = request.clone();
    request
        .extra_fields
        .insert(TRACE_LEVEL.to_string(), Value::from(DEFAULT_LEVEL));
    request
        .extra_fields
        .entry(TRACE_TIMESTAMPS.to_string())
        .or_insert(Value::Bool(true));
    request
}

/// A message of the trace.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceLine {
    /// How deep in the tree of the trace the message is, from 0.
    pub depth: usize,
    /// Text of the message, or its JSON when it is data, like the times of the content
    /// nodes. It can have several lines.
    pub message: String,
    /// When it was written, in milliseconds since the search started, if the trace has
    /// [timestamps](TRACE_TIMESTAMPS).
    pub timestamp: Option<f64>,
}

/// Messages of the trace in the order they were written, with their depth in its tree.
pub fn lines(trace: &Value) -> Vec<TraceLine> {
    let mut lines = Vec::new();
    collect(trace, 0, &mut lines);
    lines
}

/// Adds the messages of a node of the trace and of its children.
fn collect(node: &Value, depth: usize, lines: &mut Vec<TraceLine>) {
    if let Some(message) = node.get("message") {
        let message = match message {
            Value::String(text) => text.trim_end().to_string(),
            data => data.to_string(),
        };
        let timestamp = node.get("timestamp").and_then(Value::as_f64);
        lines.push(TraceLine {
            depth,
            message,
            timestamp,
        });
    }
    for child in node
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        // Nodes only grouping children do not add a level
        let depth = if child.get("message").is_some() {
            depth
        } else {
            depth + 1
        };
        collect(child, depth, lines);
    }
}

#[cfg(test)]
mod test {
    use serde_json::{Map, json};

    use super::*;

    #[test]
    fn test_traces() {
        let mut request = QueryRequest::new("select * from doc where true");
        assert!(!traces(&request));
        let with = with_trace(&request);
        assert!(traces(&with));
        assert_eq!(with.extra_fields[TRACE_LEVEL], json!(3));
        assert_eq!(with.extra_fields[TRACE_TIMESTAMPS], json!(true));

        for (level, traced) in [
            (json!(5), true),
            (json!(" 2 "), true),
            (json!(0), false),
            (json!("0"), false),
            (json!("all"), false),
            (json!(true), false),
        ] {
            request.extra_fields = Map::from_iter([(TRACE_LEVEL.to_string(), level.clone())]);
            assert_eq!(traces(&request), traced, "{level}");
        }
    }

    #[test]
    fn test_lines_of_the_trace() {
        let trace = json!({
            "children": [
                {"message": "Using query profile 'default'"},
                {"children": [
                    {"message": "Query parsed to: select *\n"},
                    {"children": [
                        {"message": [{"distribution-key": 0, "duration_ms": 0.28}]}
                    ]}
                ]},
                {"message": "Query time: 8 ms", "timestamp": 9}
            ]
        });
        let lines: Vec<_> = lines(&trace)
            .into_iter()
            .map(|line| (line.depth, line.message, line.timestamp))
            .collect();
        assert_eq!(
            lines,
            [
                (0, "Using query profile 'default'".to_string(), None),
                (1, "Query parsed to: select *".to_string(), None),
                (
                    2,
                    r#"[{"distribution-key":0,"duration_ms":0.28}]"#.to_string(),
                    None
                ),
                (0, "Query time: 8 ms".to_string(), Some(9.0)),
            ]
        );
    }

    #[test]
    fn test_empty_traces() {
        assert!(lines(&json!({})).is_empty());
        assert!(lines(&json!({"children": "none"})).is_empty());
        assert!(lines(&json!(null)).is_empty());
    }
}
