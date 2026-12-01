//! Set of functions and models to read and write documents using the
//! [`/document/v1`](https://docs.vespa.ai/en/reference/document-v1-api-reference.html) API.
//!
//! Documents are identified by a [`DocumentId`], like `id:music:song::love-me-tender`, and
//! their fields can be any type that serializes or deserializes with serde, like a struct
//! of the schema or a `serde_json::Value`.
//!
//! | Operation | Method | Options |
//! |---|---|---|
//! | Read a document | [`Vespa::get_document`] | [`GetOptions`] |
//! | Write a whole document | [`Vespa::put_document`] | [`PutOptions`] |
//! | Update some fields | [`Vespa::update_document`], with the `Update` builder of the `request-models` feature | [`UpdateOptions`] |
//! | Remove a document | [`Vespa::remove_document`] | [`RemoveOptions`] |
//! | Read a page of documents | [`Vespa::visit_documents`] | [`VisitOptions`] |
//! | Go through all the documents | [`Vespa::document_visitor`], a stream of pages or documents | [`VisitOptions`] |
//!
//! Each method has a `_with` version that takes its options, like test-and-set
//! conditions, and overrides of the timeout and the retry policy of the client for that
//! call. Transient failures are retried following the retry policy, see
//! [`DocumentError::is_retryable`](crate::error::DocumentError::is_retryable).
//!
//! ```no_run
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use nespra::{Vespa, document::DocumentId};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct Song {
//!     title: String,
//!     year: u16,
//! }
//!
//! let vespa = Vespa::new("http://localhost:8080")?;
//! let id: DocumentId = "id:music:song::love-me-tender".parse()?;
//! let song = Song { title: "Love Me Tender".into(), year: 1956 };
//!
//! vespa.put_document(&id, &song).await?;
//! if let Some(stored) = vespa.get_document::<Song>(&id).await? {
//!     println!("{} ({})", stored.fields.title, stored.fields.year);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! The document API always answers in JSON, whatever the [`Format`] of the
//! client.

mod id;
#[cfg(feature = "request-models")]
mod operations;
mod put;
mod remove;
mod update;
mod visit;

pub use id::*;
#[cfg(feature = "request-models")]
#[cfg_attr(docsrs, doc(cfg(feature = "request-models")))]
pub use operations::*;
pub use put::*;
pub use remove::*;
pub use update::*;
pub use visit::*;

use std::time::Duration;

use bytes::Bytes;
use reqwest::{RequestBuilder, StatusCode, Url, header::ACCEPT};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    Format, RetryPolicy, Vespa,
    error::DocumentError,
    retry::{Failure, retry_after},
};

/// A document read from Vespa, with its fields decoded as `T`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct Document<T> {
    /// Identifier of the document.
    pub id: DocumentId,
    /// Fields of the document, only the ones of the field set when one is requested.
    pub fields: T,
}

/// Options for a single read, see [`Vespa::get_document_with`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct GetOptions {
    /// Fields to return, like `doc:title,body`, `[document]` or `[id]`. All the fields of
    /// the document by default.
    pub field_set: Option<String>,
    /// Content cluster to read from, needed when there are several.
    pub cluster: Option<String>,
    /// Overrides the client timeout for this call only.
    pub timeout: Option<Duration>,
    /// Overrides the retry policy for this call only.
    pub retry: Option<RetryPolicy>,
}

impl GetOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fields to return, see the
    /// [field sets](https://docs.vespa.ai/en/reference/document-field-sets.html) of Vespa.
    pub fn field_set(mut self, field_set: impl Into<String>) -> Self {
        self.field_set = Some(field_set.into());
        self
    }

    /// Content cluster to read from, needed when there are several.
    pub fn cluster(mut self, cluster: impl Into<String>) -> Self {
        self.cluster = Some(cluster.into());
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
    /// Reads a document, `None` if it does not exist.
    ///
    /// The fields are decoded as `T`, which can be a struct of the schema or a generic
    /// `serde_json::Value`. Transient failures are retried following the retry policy, see
    /// [`DocumentError::is_retryable`].
    ///
    /// ```no_run
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// use nespra::{Vespa, document::DocumentId};
    /// use serde_json::Value;
    ///
    /// let vespa = Vespa::new("http://localhost:8080")?;
    /// let id: DocumentId = "id:music:song::love-me-tender".parse()?;
    /// if let Some(song) = vespa.get_document::<Value>(&id).await? {
    ///     println!("{}", song.fields["title"]);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Any of [`DocumentError`]. A failure explained by Vespa, like an unknown document
    /// type, is reported as [`DocumentError::Vespa`].
    pub async fn get_document<T: DeserializeOwned>(
        &self,
        id: &DocumentId,
    ) -> Result<Option<Document<T>>, DocumentError> {
        self.get_document_with(id, &GetOptions::default()).await
    }

    /// Same as [`Vespa::get_document`] with options that apply to this call only.
    pub async fn get_document_with<T: DeserializeOwned>(
        &self,
        id: &DocumentId,
        options: &GetOptions,
    ) -> Result<Option<Document<T>>, DocumentError> {
        let policy = options.retry.unwrap_or(self.retry);
        policy
            .run(DocumentError::is_retryable, || self.get_once(id, options))
            .await
    }

    async fn get_once<T: DeserializeOwned>(
        &self,
        id: &DocumentId,
        options: &GetOptions,
    ) -> Result<Option<Document<T>>, Failure<DocumentError>> {
        let url = with_query(
            id.url(&self.url),
            [
                ("fieldSet", options.field_set.as_deref()),
                ("cluster", options.cluster.as_deref()),
            ],
        );
        let mut request = self.client.get(url);
        if let Some(timeout) = options.timeout {
            request = request.timeout(timeout);
        }

        let (status, retry_after, body) = send(request).await?;
        let failure = |error| Failure { error, retry_after };

        if status.is_success() {
            return Format::Json
                .decode(&body)
                .map(Some)
                .map_err(|e| failure(e.into()));
        }

        // Vespa answers a missing document with its id and no message
        if status == StatusCode::NOT_FOUND
            && let Ok(ErrorBody {
                id: Some(_),
                message: None,
            }) = serde_json::from_slice(&body)
        {
            return Ok(None);
        }

        Err(failure(error(status, &body)))
    }
}

/// Sends a write request, like a put, an update or a removal, failing if Vespa does not
/// accept it.
async fn write(
    request: RequestBuilder,
    timeout: Option<Duration>,
) -> Result<(), Failure<DocumentError>> {
    let request = match timeout {
        Some(timeout) => request.timeout(timeout),
        None => request,
    };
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

/// Adds the parameters with a value to the query of the URL.
fn with_query<'a>(
    mut url: Url,
    parameters: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> Url {
    let mut parameters = parameters
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .peekable();
    if parameters.peek().is_some() {
        url.query_pairs_mut().extend_pairs(parameters);
    }
    url
}

/// Error of an unsuccessful response.
fn error(status: StatusCode, body: &[u8]) -> DocumentError {
    match serde_json::from_slice::<ErrorBody>(body) {
        Ok(ErrorBody {
            message: Some(message),
            ..
        }) if status == StatusCode::PRECONDITION_FAILED => {
            DocumentError::ConditionNotMet { message }
        }
        Ok(ErrorBody {
            message: Some(message),
            ..
        }) => DocumentError::Vespa { status, message },
        _ => DocumentError::Status {
            status,
            body: body.to_vec(),
        },
    }
}

/// Body of an unsuccessful response, only with the fields of interest.
#[derive(Deserialize)]
struct ErrorBody {
    id: Option<String>,
    message: Option<String>,
}

/// Sends the request once asking for JSON and reads the whole body, whatever the status.
async fn send(
    request: RequestBuilder,
) -> Result<(StatusCode, Option<Duration>, Bytes), DocumentError> {
    let response = request
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(DocumentError::Request)?;

    let status = response.status();
    let retry_after = retry_after(response.headers());
    let body = response.bytes().await.map_err(DocumentError::Response)?;
    Ok((status, retry_after, body))
}
