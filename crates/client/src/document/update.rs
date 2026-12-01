use std::time::Duration;

use reqwest::header::CONTENT_TYPE;
use serde::Serialize;

use super::{DocumentId, with_query, write};
use crate::{RetryPolicy, Vespa, error::DocumentError, format::encode_request, retry::Failure};

/// Options for a single partial update of a document, see [`Vespa::update_document_with`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct UpdateOptions {
    /// Test-and-set condition: the document is only updated if the one stored matches it.
    pub condition: Option<String>,
    /// Whether to create the document when it does not exist, an upsert.
    pub create: bool,
    /// Route of the message in Vespa, the default one if not set.
    pub route: Option<String>,
    /// Overrides the client timeout for this call only.
    pub timeout: Option<Duration>,
    /// Overrides the retry policy for this call only.
    pub retry: Option<RetryPolicy>,
}

impl UpdateOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Only updates the document if the one stored matches the
    /// [selection](https://docs.vespa.ai/en/reference/document-select-language.html), like
    /// `music.year > 1950`. When it does not match, or the document does not exist, the
    /// update fails with [`DocumentError::ConditionNotMet`].
    pub fn condition(mut self, condition: impl Into<String>) -> Self {
        self.condition = Some(condition.into());
        self
    }

    /// Creates the document when it does not exist, with the fields of the update applied
    /// to an empty document.
    pub fn create(mut self, create: bool) -> Self {
        self.create = create;
        self
    }

    /// Route of the message in Vespa, the default one if not set.
    pub fn route(mut self, route: impl Into<String>) -> Self {
        self.route = Some(route.into());
        self
    }

    /// Overrides the client timeout for this call only.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Overrides the retry policy for this call only.
    pub fn retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = Some(retry);
        self
    }
}

/// Body of an update request.
#[derive(Serialize)]
struct UpdateBody<'a, T: ?Sized> {
    fields: &'a T,
}

impl Vespa {
    /// Updates some fields of a document, leaving the others as they are.
    ///
    /// The fields hold the [update operations](https://docs.vespa.ai/en/reference/document-json-format.html#update)
    /// by field name, like `{"title": {"assign": "Love Me Tender"}, "plays": {"increment": 1}}`.
    /// Any serializable value with that shape is accepted, like a `json!` object or the
    /// `Update` builder of the `request-models` feature.
    ///
    /// ```no_run
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// use nespra::{Vespa, document::DocumentId};
    /// use serde_json::json;
    ///
    /// let vespa = Vespa::new("http://localhost:8080")?;
    /// let id: DocumentId = "id:music:song::love-me-tender".parse()?;
    /// let operations = json!({"title": {"assign": "Love Me Tender"}, "plays": {"increment": 1}});
    /// vespa.update_document(&id, &operations).await?;
    ///
    /// // The same with the builder of the `request-models` feature
    /// # #[cfg(feature = "request-models")]
    /// # {
    /// use nespra::document::Update;
    ///
    /// let update = Update::new()
    ///     .assign("title", "Love Me Tender")
    ///     .increment("plays", 1);
    /// vespa.update_document(&id, &update).await?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # A missing document
    ///
    /// Vespa answers the update of a document that does not exist as a success, without
    /// changing anything. To know it, set a [condition](UpdateOptions::condition), which
    /// fails with [`DocumentError::ConditionNotMet`] when there is no document, or
    /// [create](UpdateOptions::create) it.
    ///
    /// # Retries
    ///
    /// Transient failures are retried following the retry policy, see
    /// [`DocumentError::is_retryable`]. Operations that are not idempotent, like
    /// `increment`, can then be applied twice when an attempt reached Vespa but its answer
    /// was lost, for example on a timeout of a proxy (HTTP 504). Disable the retries for
    /// them with [`RetryPolicy::none`] if that matters.
    ///
    /// # Errors
    ///
    /// Any of [`DocumentError`]. A failure explained by Vespa, like an unknown operation or
    /// field, is reported as [`DocumentError::Vespa`].
    pub async fn update_document<T: Serialize + ?Sized>(
        &self,
        id: &DocumentId,
        fields: &T,
    ) -> Result<(), DocumentError> {
        self.update_document_with(id, fields, &UpdateOptions::default())
            .await
    }

    /// Same as [`Vespa::update_document`] with options that apply to this call only.
    pub async fn update_document_with<T: Serialize + ?Sized>(
        &self,
        id: &DocumentId,
        fields: &T,
        options: &UpdateOptions,
    ) -> Result<(), DocumentError> {
        let body = encode_request(&UpdateBody { fields })?;
        let policy = options.retry.unwrap_or(self.retry);
        policy
            .run(DocumentError::is_retryable, || {
                self.update_once(id, &body, options)
            })
            .await
    }

    async fn update_once(
        &self,
        id: &DocumentId,
        body: &[u8],
        options: &UpdateOptions,
    ) -> Result<(), Failure<DocumentError>> {
        let url = with_query(
            id.url(&self.url),
            [
                ("condition", options.condition.as_deref()),
                ("create", options.create.then_some("true")),
                ("route", options.route.as_deref()),
            ],
        );
        let request = self
            .client
            .put(url)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_vec());
        write(request, options.timeout).await
    }
}
