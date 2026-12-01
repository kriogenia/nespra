use std::time::Duration;

use super::{DocumentId, with_query, write};
use crate::{RetryPolicy, Vespa, error::DocumentError, retry::Failure};

/// Options for a single removal of a document, see [`Vespa::remove_document_with`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct RemoveOptions {
    /// Test-and-set condition: the document is only removed if the one stored matches it.
    pub condition: Option<String>,
    /// Route of the message in Vespa, the default one if not set.
    pub route: Option<String>,
    /// Overrides the client timeout for this call only.
    pub timeout: Option<Duration>,
    /// Overrides the retry policy for this call only.
    pub retry: Option<RetryPolicy>,
}

impl RemoveOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Only removes the document if the one stored matches the
    /// [selection](https://docs.vespa.ai/en/reference/document-select-language.html), like
    /// `music.year > 1950`. When it does not match, the removal fails with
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

impl Vespa {
    /// Removes a document.
    ///
    /// Transient failures are retried following the retry policy, see
    /// [`DocumentError::is_retryable`], which is safe as removing a document twice leaves
    /// it removed.
    ///
    /// ```no_run
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// use nespra::{Vespa, document::DocumentId};
    ///
    /// let vespa = Vespa::new("http://localhost:8080")?;
    /// let id: DocumentId = "id:music:song::love-me-tender".parse()?;
    /// vespa.remove_document(&id).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # A missing document
    ///
    /// Vespa answers the removal of a document that does not exist as a success. With a
    /// [condition](RemoveOptions::condition) it can either succeed or fail with
    /// [`DocumentError::ConditionNotMet`], depending on what the content nodes still hold of
    /// it, like a document removed earlier. To know whether it exists, read it with
    /// [`Vespa::get_document`].
    ///
    /// # Errors
    ///
    /// Any of [`DocumentError`].
    pub async fn remove_document(&self, id: &DocumentId) -> Result<(), DocumentError> {
        self.remove_document_with(id, &RemoveOptions::default())
            .await
    }

    /// Same as [`Vespa::remove_document`] with options that apply to this call only.
    pub async fn remove_document_with(
        &self,
        id: &DocumentId,
        options: &RemoveOptions,
    ) -> Result<(), DocumentError> {
        let policy = options.retry.unwrap_or(self.retry);
        policy
            .run(DocumentError::is_retryable, || {
                self.remove_once(id, options)
            })
            .await
    }

    async fn remove_once(
        &self,
        id: &DocumentId,
        options: &RemoveOptions,
    ) -> Result<(), Failure<DocumentError>> {
        let url = with_query(
            id.url(&self.url),
            [
                ("condition", options.condition.as_deref()),
                ("route", options.route.as_deref()),
            ],
        );
        write(self.client.delete(url), options.timeout).await
    }
}
