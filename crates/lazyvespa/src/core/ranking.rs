//! Features computed by the ranking of the hits, to see why a hit ranks where it does.

use serde_json::Value;

use super::query::QueryRequest;

/// Parameter asking Vespa to return all the rank features of each hit.
pub const LIST_FEATURES: &str = "ranking.listFeatures";

/// Whether the request asks for all the rank features of the hits.
pub fn lists_features(request: &QueryRequest) -> bool {
    match request.extra_fields.get(LIST_FEATURES) {
        Some(Value::Bool(list)) => *list,
        Some(Value::String(list)) => list.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// The request asking also for all the rank features of the hits.
pub fn with_features(request: &QueryRequest) -> QueryRequest {
    let mut request = request.clone();
    request
        .extra_fields
        .insert(LIST_FEATURES.to_string(), Value::Bool(true));
    request
}

/// Kind of features of a hit, by the field of the hit holding them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureKind {
    /// Features of the `match-features` of the rank profile.
    Match,
    /// Features of the `summary-features` of the rank profile.
    Summary,
    /// All the rank features, returned with [`LIST_FEATURES`].
    Rank,
}

impl FeatureKind {
    /// All the kinds, the ones chosen in the rank profile first.
    pub const ALL: [FeatureKind; 3] = [FeatureKind::Match, FeatureKind::Summary, FeatureKind::Rank];

    /// Field of the hit holding the features.
    pub fn field(self) -> &'static str {
        match self {
            FeatureKind::Match => "matchfeatures",
            FeatureKind::Summary => "summaryfeatures",
            FeatureKind::Rank => "rankfeatures",
        }
    }

    /// Name of the kind, for the user.
    pub fn title(self) -> &'static str {
        match self {
            FeatureKind::Match => "Match features",
            FeatureKind::Summary => "Summary features",
            FeatureKind::Rank => "Rank features",
        }
    }
}

/// Features of a hit of one kind, sorted by name.
#[derive(Debug, Clone, PartialEq)]
pub struct Features<'a> {
    /// Kind of the features.
    pub kind: FeatureKind,
    /// Name and value of each feature. A value is a number, or an object for a tensor.
    pub values: Vec<(&'a str, &'a Value)>,
}

/// Order of the features of a kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FeatureOrder {
    /// By name, alphabetically.
    #[default]
    Name,
    /// By value, the highest first. Values that are not numbers, like tensors, go last.
    Value,
}

impl FeatureOrder {
    /// The other order.
    pub fn toggled(self) -> Self {
        match self {
            FeatureOrder::Name => FeatureOrder::Value,
            FeatureOrder::Value => FeatureOrder::Name,
        }
    }

    /// Sorts the features, which are sorted by name, in this order. Features with the same
    /// value stay sorted by name.
    pub fn sort(self, values: &mut [(&str, &Value)]) {
        if self == FeatureOrder::Value {
            values.sort_by(|(_, a), (_, b)| match (a.as_f64(), b.as_f64()) {
                (Some(a), Some(b)) => b.total_cmp(&a),
                (a, b) => b.is_some().cmp(&a.is_some()),
            });
        }
    }
}

/// Whether the value of a feature is zero, the value of most of the rank features of a
/// hit, like the ones of the fields the query did not match.
pub fn is_zero(value: &Value) -> bool {
    value.as_f64() == Some(0.0)
}

/// Features of the hit, of the kinds it has.
pub fn features(hit: &Value) -> Vec<Features<'_>> {
    FeatureKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let fields = hit.get("fields")?.get(kind.field())?.as_object()?;
            let mut values: Vec<_> = fields.iter().map(|(n, v)| (n.as_str(), v)).collect();
            values.sort_by_key(|(name, _)| *name);
            Some(Features { kind, values })
        })
        .collect()
}

#[cfg(test)]
mod test {
    use serde_json::{Map, json};

    use super::*;

    #[test]
    fn test_lists_features() {
        let mut request = QueryRequest::new("select * from doc where true");
        assert!(!lists_features(&request));
        let with = with_features(&request);
        assert!(lists_features(&with));
        assert_eq!(with.yql, request.yql);

        for (value, lists) in [
            (json!("TRUE"), true),
            (json!(false), false),
            (json!(1), false),
        ] {
            request.extra_fields = Map::from_iter([(LIST_FEATURES.to_string(), value)]);
            assert_eq!(lists_features(&request), lists);
        }
    }

    #[test]
    fn test_features_of_a_hit() {
        let hit = json!({
            "id": "id:doc:doc::1",
            "fields": {
                "title": "Vespa",
                "rankfeatures": {"nativeRank": 0.2, "bm25(title)": 1.5},
                "matchfeatures": {"closeness(embedding)": 0.9, "tensor": {"type": "tensor(x[1])"}},
            }
        });
        let features = features(&hit);
        let kinds: Vec<_> = features.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FeatureKind::Match, FeatureKind::Rank]);
        let names: Vec<_> = features[1].values.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["bm25(title)", "nativeRank"]);
        assert_eq!(
            features[0].values[1],
            ("tensor", &json!({"type": "tensor(x[1])"}))
        );
    }

    #[test]
    fn test_order_by_value() {
        let (low, high, tensor, also_high) = (json!(-1), json!(2.5), json!({}), json!(2.5));
        let mut values = vec![("a", &tensor), ("b", &high), ("c", &low), ("d", &also_high)];
        FeatureOrder::Name.sort(&mut values);
        assert_eq!(values.iter().map(|(n, _)| *n).collect::<String>(), "abcd");
        FeatureOrder::Value.sort(&mut values);
        assert_eq!(values.iter().map(|(n, _)| *n).collect::<String>(), "bdca");
        assert_eq!(FeatureOrder::Value.toggled(), FeatureOrder::Name);
    }

    #[test]
    fn test_zero_values() {
        for zero in [json!(0), json!(0.0), json!(-0.0)] {
            assert!(is_zero(&zero), "{zero}");
        }
        for value in [json!(1e-9), json!("0"), json!({"cells": []}), json!(null)] {
            assert!(!is_zero(&value), "{value}");
        }
    }

    #[test]
    fn test_hits_without_features() {
        assert!(features(&json!({"id": "a"})).is_empty());
        assert!(features(&json!({"fields": {"rankfeatures": 1}})).is_empty());
    }
}
