use serde::Serialize;
use serde_json::{Map, Value};

/// Helper model to build the operations of a partial update, to send with
/// [`Vespa::update_document`](crate::Vespa::update_document).
///
/// Each method adds an [update operation](https://docs.vespa.ai/en/reference/document-json-format.html#update)
/// on a field. The field can also be a field path, like `contact{home}` for an entry of a
/// map or `address.city` for a field of a struct. Operations without a method, like
/// `match` or the tensor ones, can be added with [`Update::operation`].
///
/// ```
/// use nespra::document::Update;
/// use serde_json::json;
///
/// let update = Update::new()
///     .assign("title", "Love Me Tender")
///     .add("tags", ["ballad", "fifties"])
///     .increment("plays", 1)
///     .clear("lyrics");
///
/// assert_eq!(
///     serde_json::to_value(&update).unwrap(),
///     json!({
///         "title": {"assign": "Love Me Tender"},
///         "tags": {"add": ["ballad", "fifties"]},
///         "plays": {"increment": 1},
///         "lyrics": {"assign": null},
///     })
/// );
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Update {
    fields: Map<String, Value>,
}

impl Update {
    /// Creates an update without operations.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an operation on the field. Several operations on the same field are sent
    /// together, and the same operation on a field replaces the previous one.
    pub fn operation(
        mut self,
        field: impl Into<String>,
        operation: impl Into<String>,
        value: impl Into<Value>,
    ) -> Self {
        let operations = self
            .fields
            .entry(field)
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(operations) = operations {
            operations.insert(operation.into(), value.into());
        }
        self
    }

    /// Sets the value of the field.
    pub fn assign(self, field: impl Into<String>, value: impl Into<Value>) -> Self {
        self.operation(field, "assign", value)
    }

    /// Removes the value of the field, assigning `null`.
    pub fn clear(self, field: impl Into<String>) -> Self {
        self.assign(field, Value::Null)
    }

    /// Adds elements to an array, or entries with their weights to a weighted set.
    pub fn add(self, field: impl Into<String>, values: impl Into<Value>) -> Self {
        self.operation(field, "add", values)
    }

    /// Removes elements from an array, or keys from a weighted set.
    pub fn remove(self, field: impl Into<String>, values: impl Into<Value>) -> Self {
        self.operation(field, "remove", values)
    }

    /// Increments a numeric field.
    pub fn increment(self, field: impl Into<String>, by: impl Into<Value>) -> Self {
        self.operation(field, "increment", by)
    }

    /// Decrements a numeric field.
    pub fn decrement(self, field: impl Into<String>, by: impl Into<Value>) -> Self {
        self.operation(field, "decrement", by)
    }

    /// Multiplies a numeric field.
    pub fn multiply(self, field: impl Into<String>, by: impl Into<Value>) -> Self {
        self.operation(field, "multiply", by)
    }

    /// Divides a numeric field.
    pub fn divide(self, field: impl Into<String>, by: impl Into<Value>) -> Self {
        self.operation(field, "divide", by)
    }

    /// Whether the update has no operations.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

#[cfg(test)]
mod test {
    use serde_json::json;

    use super::*;

    fn json(update: &Update) -> Value {
        serde_json::to_value(update).unwrap()
    }

    #[test]
    fn test_empty() {
        let update = Update::new();
        assert!(update.is_empty());
        assert_eq!(json(&update), json!({}));
    }

    #[test]
    fn test_operations() {
        let update = Update::new()
            .assign("title", "Love Me Tender")
            .clear("lyrics")
            .add("tags", vec!["ballad"])
            .remove("genres", json!({"rock": 0}))
            .increment("plays", 1)
            .decrement("stock", 2)
            .multiply("score", 1.5)
            .divide("rank", 2);
        assert!(!update.is_empty());
        assert_eq!(
            json(&update),
            json!({
                "title": {"assign": "Love Me Tender"},
                "lyrics": {"assign": null},
                "tags": {"add": ["ballad"]},
                "genres": {"remove": {"rock": 0}},
                "plays": {"increment": 1},
                "stock": {"decrement": 2},
                "score": {"multiply": 1.5},
                "rank": {"divide": 2},
            })
        );
    }

    #[test]
    fn test_operations_on_the_same_field() {
        let update = Update::new()
            .add("tags", ["new"])
            .remove("tags", ["old"])
            .add("tags", ["newer"]);
        assert_eq!(
            json(&update),
            json!({"tags": {"add": ["newer"], "remove": ["old"]}})
        );
    }

    #[test]
    fn test_other_operations_and_field_paths() {
        let update = Update::new()
            .operation(
                "ratings",
                "match",
                json!({"element": "elvis", "increment": 1}),
            )
            .assign("contact{home}", "Graceland");
        assert_eq!(
            json(&update),
            json!({
                "ratings": {"match": {"element": "elvis", "increment": 1}},
                "contact{home}": {"assign": "Graceland"},
            })
        );
    }
}
