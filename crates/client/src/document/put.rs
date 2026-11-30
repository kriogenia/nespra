use std::time::Duration;

use reqwest::header::CONTENT_TYPE;
use serde::Serialize;

use super::{DocumentId, error, send, with_query};
use crate::{RetryPolicy, Vespa, error::DocumentError, format::encode_request, retry::Failure};

/// Options for a single write of a whole document, see [`Vespa::put_document_with`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct PutOptions {
    /// Test-and-set condition: the document is only written if the one stored matches it.
    pub condition: Option<String>,
    /// Route of the message in Vespa, the default one if not set.
    pub route: Option<String>,
    /// Overrides the client timeout for this call only.
    pub timeout: Option<Duration>,
    /// Overrides the retry policy for this call only.
    pub retry: Option<RetryPolicy>,
}

impl PutOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Only writes the document if the one stored matches the
    /// [selection](https://docs.vespa.ai/en/reference/document-select-language.html), like
    /// `music.year > 1950`. When it does not match, the put fails with
    /// [`DocumentError::ConditionNotMet`].
    pub fn condition(mut self, condition: impl Into<String>) -> Self {
        self.condition = Some(condition.into());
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

/// Body of a put request.
#[derive(Serialize)]
struct PutBody<'a, T: ?Sized> {
    fields: &'a T,
}

impl Vespa {
    /// Writes a document, replacing it if it already exists.
    ///
    /// The fields can be any serializable value, like a struct of the schema or a `json!`
    /// object, and are sent as the `fields` of the document. Transient failures are
    /// retried following the retry policy, see [`DocumentError::is_retryable`].
    ///
    /// ```no_run
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// use nespra::{Vespa, document::DocumentId};
    /// use serde_json::json;
    ///
    /// let vespa = Vespa::new("http://localhost:8080")?;
    /// let id: DocumentId = "id:music:song::love-me-tender".parse()?;
    /// vespa
    ///     .put_document(&id, &json!({"title": "Love Me Tender", "year": 1956}))
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Any of [`DocumentError`]. A failure explained by Vespa, like a field that is not
    /// in the schema, is reported as [`DocumentError::Vespa`].
    pub async fn put_document<T: Serialize + ?Sized>(
        &self,
        id: &DocumentId,
        fields: &T,
    ) -> Result<(), DocumentError> {
        self.put_document_with(id, fields, &PutOptions::default())
            .await
    }

    /// Same as [`Vespa::put_document`] with options that apply to this call only.
    pub async fn put_document_with<T: Serialize + ?Sized>(
        &self,
        id: &DocumentId,
        fields: &T,
        options: &PutOptions,
    ) -> Result<(), DocumentError> {
        let body = encode_request(&PutBody { fields })?;
        let policy = options.retry.unwrap_or(self.retry);
        policy
            .run(DocumentError::is_retryable, || {
                self.put_once(id, &body, options)
            })
            .await
    }

    async fn put_once(
        &self,
        id: &DocumentId,
        body: &[u8],
        options: &PutOptions,
    ) -> Result<(), Failure<DocumentError>> {
        let url = with_query(
            id.url(&self.url),
            [
                ("condition", options.condition.as_deref()),
                ("route", options.route.as_deref()),
            ],
        );
        let mut request = self
            .client
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_vec());
        if let Some(timeout) = options.timeout {
            request = request.timeout(timeout);
        }

        let (status, retry_after, body) = send(request).await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(Failure {
                error: error(status, &body),
                retry_after,
            })
        }
    }
}
