use std::{fmt, str::FromStr};

use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::error::DocumentIdError;

/// Identifier of a Vespa document: `id:<namespace>:<document type>:<group>:<user id>`.
///
/// The group part is optional and places documents together for streaming search: `n=` with
/// a number or `g=` with a name. See the [Vespa documentation](https://docs.vespa.ai/en/documents.html#document-ids).
///
/// ```
/// use nespra::document::{DocumentId, Group};
///
/// let id: DocumentId = "id:music:song:n=42:love-me-tender".parse()?;
/// assert_eq!(id.doctype(), "song");
/// assert_eq!(id.group(), Some(&Group::Number(42)));
/// assert_eq!(id.user_id(), "love-me-tender");
///
/// let id = DocumentId::new("music", "song", "love-me-tender")?;
/// assert_eq!(id.to_string(), "id:music:song::love-me-tender");
/// # Ok::<(), nespra::error::DocumentIdError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DocumentId {
    namespace: String,
    doctype: String,
    group: Option<Group>,
    user_id: String,
}

/// Group of a [`DocumentId`], to store its documents together.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Group {
    /// Numeric group, `n=<number>`.
    Number(u64),
    /// Named group, `g=<name>`.
    Name(String),
}

impl DocumentId {
    /// Identifier of a document without group.
    ///
    /// # Errors
    ///
    /// Fails if a part is empty, or the namespace or the document type contain `:`.
    pub fn new(
        namespace: impl Into<String>,
        doctype: impl Into<String>,
        user_id: impl Into<String>,
    ) -> Result<Self, DocumentIdError> {
        Self::build(namespace.into(), doctype.into(), None, user_id.into())
    }

    /// Identifier of a document in a numeric group, `n=<number>`.
    ///
    /// # Errors
    ///
    /// Same as [`DocumentId::new`].
    pub fn with_number(
        namespace: impl Into<String>,
        doctype: impl Into<String>,
        number: u64,
        user_id: impl Into<String>,
    ) -> Result<Self, DocumentIdError> {
        let group = Some(Group::Number(number));
        Self::build(namespace.into(), doctype.into(), group, user_id.into())
    }

    /// Identifier of a document in a named group, `g=<name>`.
    ///
    /// # Errors
    ///
    /// Same as [`DocumentId::new`], also when the group is empty or contains `:`.
    pub fn with_group(
        namespace: impl Into<String>,
        doctype: impl Into<String>,
        group: impl Into<String>,
        user_id: impl Into<String>,
    ) -> Result<Self, DocumentIdError> {
        let group = Some(Group::Name(group.into()));
        Self::build(namespace.into(), doctype.into(), group, user_id.into())
    }

    fn build(
        namespace: String,
        doctype: String,
        group: Option<Group>,
        user_id: String,
    ) -> Result<Self, DocumentIdError> {
        let id = DocumentId {
            namespace,
            doctype,
            group,
            user_id,
        };
        let invalid = |reason| Err(DocumentIdError::new(&id.to_string(), reason));
        let group_name = match &id.group {
            Some(Group::Name(name)) => Some(name.as_str()),
            _ => None,
        };
        for (part, value) in [
            ("namespace", Some(id.namespace.as_str())),
            ("document type", Some(id.doctype.as_str())),
            ("group", group_name),
        ] {
            match value {
                Some("") => return invalid(format!("the {part} is empty")),
                Some(value) if value.contains(':') => {
                    return invalid(format!("the {part} contains ':'"));
                }
                _ => {}
            }
        }
        if id.user_id.is_empty() {
            return invalid("the user specified id is empty".to_string());
        }
        Ok(id)
    }

    /// Namespace of the document.
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Document type, the name of its schema.
    pub fn doctype(&self) -> &str {
        &self.doctype
    }

    /// Group of the document, if any.
    pub fn group(&self) -> Option<&Group> {
        self.group.as_ref()
    }

    /// Part of the identifier chosen by the user, the last one.
    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    /// URL of the document in the `/document/v1` API, under the base URL of the client.
    /// Each part is a path segment of its own, so characters like `/` are escaped.
    pub(crate) fn url(&self, base: &Url) -> Url {
        let mut url = base.clone();
        let number;

        let group: &[&str] = match &self.group {
            None => &["docid"],
            Some(Group::Number(n)) => {
                number = n.to_string();
                &["number", &number]
            }
            Some(Group::Name(name)) => &["group", name],
        };

        if let Ok(mut segments) = url.path_segments_mut() {
            segments
                .pop_if_empty()
                .extend(["document", "v1", &self.namespace, &self.doctype])
                .extend(group)
                .push(&self.user_id);
        }

        url
    }
}

impl fmt::Display for DocumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "id:{}:{}:", self.namespace, self.doctype)?;
        match &self.group {
            None => {}
            Some(Group::Number(number)) => write!(f, "n={number}")?,
            Some(Group::Name(name)) => write!(f, "g={name}")?,
        }
        write!(f, ":{}", self.user_id)
    }
}

impl FromStr for DocumentId {
    type Err = DocumentIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = |reason: &str| DocumentIdError::new(s, reason.to_string());
        let rest = s
            .strip_prefix("id:")
            .ok_or_else(|| invalid("it must start with 'id:'"))?;

        // The user specified id is the rest, it may contain ':'
        let [namespace, doctype, group, user_id] = rest
            .splitn(4, ':')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| {
                invalid("expected id:<namespace>:<document type>:<group>:<user specified id>")
            })?;

        let group = match group.split_once('=') {
            None if group.is_empty() => None,
            Some(("n", number)) => Some(Group::Number(
                number
                    .parse()
                    .map_err(|_| invalid("the n= group must be a number"))?,
            )),
            Some(("g", name)) => Some(Group::Name(name.to_string())),
            _ => return Err(invalid("the group must be empty, n=<number> or g=<name>")),
        };

        Self::build(
            namespace.to_string(),
            doctype.to_string(),
            group,
            user_id.to_string(),
        )
    }
}

impl TryFrom<String> for DocumentId {
    type Error = DocumentIdError;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        id.parse()
    }
}

impl From<DocumentId> for String {
    fn from(id: DocumentId) -> Self {
        id.to_string()
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn parse(id: &str) -> DocumentId {
        id.parse().unwrap()
    }

    #[test]
    fn test_parse() {
        let id = parse("id:music:song::love-me-tender");
        assert_eq!(id.namespace(), "music");
        assert_eq!(id.doctype(), "song");
        assert_eq!(id.group(), None);
        assert_eq!(id.user_id(), "love-me-tender");
    }

    #[test]
    fn test_parse_groups() {
        assert_eq!(
            parse("id:music:song:n=42:a").group(),
            Some(&Group::Number(42))
        );
        assert_eq!(
            parse("id:music:song:g=elvis:a").group(),
            Some(&Group::Name("elvis".to_string()))
        );
    }

    #[test]
    fn test_the_user_id_can_contain_colons() {
        assert_eq!(parse("id:ns:doc::a:b:c").user_id(), "a:b:c");
    }

    #[test]
    fn test_display_is_the_parsed_id() {
        for id in [
            "id:music:song::love-me-tender",
            "id:music:song:n=42:a",
            "id:music:song:g=elvis:a:b",
        ] {
            assert_eq!(parse(id).to_string(), id);
        }
    }

    #[test]
    fn test_invalid_ids() {
        for id in [
            "",
            "music:song::a",
            "id:music:song",
            "id:music:song::",
            "id::song::a",
            "id:music:::a",
            "id:music:song:n=elvis:a",
            "id:music:song:g=:a",
            "id:music:song:x=1:a",
            "id:music:song:elvis:a",
        ] {
            assert!(id.parse::<DocumentId>().is_err(), "{id}");
        }
    }

    #[test]
    fn test_constructors() {
        assert_eq!(
            DocumentId::new("music", "song", "a").unwrap(),
            parse("id:music:song::a")
        );
        assert_eq!(
            DocumentId::with_number("music", "song", 42, "a").unwrap(),
            parse("id:music:song:n=42:a")
        );
        assert_eq!(
            DocumentId::with_group("music", "song", "elvis", "a").unwrap(),
            parse("id:music:song:g=elvis:a")
        );
        assert!(DocumentId::new("mu:sic", "song", "a").is_err());
        assert!(DocumentId::new("music", "", "a").is_err());
        assert!(DocumentId::with_group("music", "song", "a:b", "a").is_err());
    }

    #[test]
    fn test_error_message() {
        let error = "id:music:song::".parse::<DocumentId>().unwrap_err();
        assert_eq!(
            error.to_string(),
            r#"Invalid document id "id:music:song::": the user specified id is empty"#
        );
    }

    #[test]
    fn test_serde_as_a_string() {
        let id = parse("id:music:song:n=42:a");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, r#""id:music:song:n=42:a""#);
        assert_eq!(serde_json::from_str::<DocumentId>(&json).unwrap(), id);
        assert!(serde_json::from_str::<DocumentId>(r#""nope""#).is_err());
    }

    fn url(base: &str, id: &str) -> String {
        parse(id).url(&Url::parse(base).unwrap()).to_string()
    }

    #[test]
    fn test_url() {
        let base = "http://localhost:8080";
        assert_eq!(
            url(base, "id:music:song::a"),
            "http://localhost:8080/document/v1/music/song/docid/a"
        );
        assert_eq!(
            url(base, "id:music:song:n=42:a"),
            "http://localhost:8080/document/v1/music/song/number/42/a"
        );
        assert_eq!(
            url(base, "id:music:song:g=elvis:a"),
            "http://localhost:8080/document/v1/music/song/group/elvis/a"
        );
    }

    #[test]
    fn test_url_escapes_each_part() {
        assert_eq!(
            url("http://localhost:8080", "id:music:song::a/b?c#d e%"),
            "http://localhost:8080/document/v1/music/song/docid/a%2Fb%3Fc%23d%20e%25"
        );
    }

    #[test]
    fn test_url_under_a_path() {
        for base in ["http://proxy/vespa", "http://proxy/vespa/"] {
            assert_eq!(
                url(base, "id:music:song::a"),
                "http://proxy/vespa/document/v1/music/song/docid/a"
            );
        }
    }
}
