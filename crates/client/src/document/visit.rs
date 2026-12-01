use std::{
    fmt,
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll, ready},
    time::Duration,
    vec,
};

use futures_core::{FusedStream, Stream};
use reqwest::Url;
use serde::{Deserialize, de::DeserializeOwned};

use super::{Document, Group, error, send, with_query};
use crate::{Format, RetryPolicy, Vespa, error::DocumentError, retry::Failure};

/// Options of a visit, see [`Vespa::visit_documents_with`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct VisitOptions {
    /// Only visits the documents that match this
    /// [selection](https://docs.vespa.ai/en/reference/document-select-language.html).
    pub selection: Option<String>,
    /// Only visits the documents of this group.
    pub group: Option<Group>,
    /// Fields to return, like `doc:title,body` or `[id]`. All the fields by default.
    pub field_set: Option<String>,
    /// Content cluster to visit, needed when there are several.
    pub cluster: Option<String>,
    /// Number of documents wanted in each page.
    pub wanted_document_count: Option<u32>,
    /// Number of buckets Vespa visits in parallel for each page.
    pub concurrency: Option<u32>,
    /// Token where the visit continues, from the previous page.
    pub continuation: Option<String>,
    /// Overrides the client timeout for each page.
    pub timeout: Option<Duration>,
    /// Overrides the retry policy for each page.
    pub retry: Option<RetryPolicy>,
}

impl VisitOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Only visits the documents that match the
    /// [selection](https://docs.vespa.ai/en/reference/document-select-language.html), like
    /// `music.year > 1950`.
    pub fn selection(mut self, selection: impl Into<String>) -> Self {
        self.selection = Some(selection.into());
        self
    }

    /// Only visits the documents of the group, which is faster than a selection as they
    /// are stored together.
    pub fn group(mut self, group: Group) -> Self {
        self.group = Some(group);
        self
    }

    /// Fields to return, see the
    /// [field sets](https://docs.vespa.ai/en/reference/document-field-sets.html) of Vespa.
    pub fn field_set(mut self, field_set: impl Into<String>) -> Self {
        self.field_set = Some(field_set.into());
        self
    }

    /// Content cluster to visit, needed when there are several.
    pub fn cluster(mut self, cluster: impl Into<String>) -> Self {
        self.cluster = Some(cluster.into());
        self
    }

    /// Number of documents wanted in each page. It is a hint, a page can have more or
    /// fewer documents, even none while there are more pages.
    pub fn wanted_document_count(mut self, count: u32) -> Self {
        self.wanted_document_count = Some(count);
        self
    }

    /// Number of buckets Vespa visits in parallel for each page.
    pub fn concurrency(mut self, concurrency: u32) -> Self {
        self.concurrency = Some(concurrency);
        self
    }

    /// Continues a visit from the [continuation](VisitPage::continuation) of a page.
    pub fn continuation(mut self, continuation: impl Into<String>) -> Self {
        self.continuation = Some(continuation.into());
        self
    }

    /// Overrides the client timeout for each page.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Overrides the retry policy for each page.
    pub fn retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = Some(retry);
        self
    }
}

/// A page of a visit.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct VisitPage<T> {
    /// Documents of the page, with their fields decoded as `T`.
    pub documents: Vec<Document<T>>,
    /// Token to get the next page, `None` when the visit is complete.
    pub continuation: Option<String>,
}

impl Vespa {
    /// Reads the first page of the documents of a type, see [`Vespa::visit_documents_with`]
    /// to filter them or get the next pages, or [`Vespa::document_visitor`] to go through
    /// all of them as a stream.
    ///
    /// # Errors
    ///
    /// Any of [`DocumentError`].
    pub async fn visit_documents<T: DeserializeOwned>(
        &self,
        namespace: &str,
        doctype: &str,
    ) -> Result<VisitPage<T>, DocumentError> {
        self.visit_documents_with(namespace, doctype, &VisitOptions::default())
            .await
    }

    /// Reads a page of the documents of a type, the first one or the one of the
    /// [continuation](VisitOptions::continuation).
    ///
    /// The fields are decoded as `T`, which can be a struct of the schema or a generic
    /// `serde_json::Value`. Transient failures are retried following the retry policy, see
    /// [`DocumentError::is_retryable`].
    ///
    /// ```no_run
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// use nespra::{Vespa, document::VisitOptions};
    /// use serde_json::Value;
    ///
    /// let vespa = Vespa::new("http://localhost:8080")?;
    /// let mut options = VisitOptions::new().selection("song.year < 1960");
    /// loop {
    ///     let page = vespa.visit_documents_with::<Value>("music", "song", &options).await?;
    ///     for song in page.documents {
    ///         println!("{}", song.id);
    ///     }
    ///     match page.continuation {
    ///         Some(continuation) => options = options.continuation(continuation),
    ///         None => break,
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Any of [`DocumentError`]. A failure explained by Vespa, like an unknown document
    /// type or an invalid selection, is reported as [`DocumentError::Vespa`].
    pub async fn visit_documents_with<T: DeserializeOwned>(
        &self,
        namespace: &str,
        doctype: &str,
        options: &VisitOptions,
    ) -> Result<VisitPage<T>, DocumentError> {
        let url = visit_url(&self.url, namespace, doctype, options);
        self.visit_page(url, options.timeout, options.retry).await
    }

    /// Goes through all the documents of a type following the continuations, see
    /// [`Visitor`].
    ///
    /// ```no_run
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// use futures::TryStreamExt;
    /// use nespra::{Vespa, document::VisitOptions};
    /// use serde_json::Value;
    ///
    /// let vespa = Vespa::new("http://localhost:8080")?;
    /// let options = VisitOptions::new().field_set("[id]");
    ///
    /// // A page at a time
    /// let mut visitor = vespa.document_visitor::<Value>("music", "song", options.clone());
    /// while let Some(page) = visitor.try_next().await? {
    ///     println!("{} songs", page.documents.len());
    /// }
    ///
    /// // A document at a time
    /// let mut songs = vespa
    ///     .document_visitor::<Value>("music", "song", options)
    ///     .documents();
    /// while let Some(song) = songs.try_next().await? {
    ///     println!("{}", song.id);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn document_visitor<T: DeserializeOwned + Send + 'static>(
        &self,
        namespace: impl Into<String>,
        doctype: impl Into<String>,
        options: VisitOptions,
    ) -> Visitor<T> {
        Visitor {
            vespa: self.clone(),
            namespace: namespace.into(),
            doctype: doctype.into(),
            options,
            done: false,
            pending: None,
        }
    }

    async fn visit_page<T: DeserializeOwned>(
        &self,
        url: Url,
        timeout: Option<Duration>,
        retry: Option<RetryPolicy>,
    ) -> Result<VisitPage<T>, DocumentError> {
        let policy = retry.unwrap_or(self.retry);
        policy
            .run(DocumentError::is_retryable, || {
                self.visit_once(url.clone(), timeout)
            })
            .await
    }

    async fn visit_once<T: DeserializeOwned>(
        &self,
        url: Url,
        timeout: Option<Duration>,
    ) -> Result<VisitPage<T>, Failure<DocumentError>> {
        let mut request = self.client.get(url);
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        let (status, retry_after, body) = send(request).await?;
        let result = if status.is_success() {
            Format::Json.decode(&body).map_err(DocumentError::from)
        } else {
            Err(error(status, &body))
        };
        result.map_err(|error| Failure { error, retry_after })
    }
}

/// Request of a page in flight.
type PageFuture<T> = Pin<Box<dyn Future<Output = Result<VisitPage<T>, DocumentError>> + Send>>;

/// Goes through all the documents of a visit a page at a time, following the
/// continuations, see [`Vespa::document_visitor`].
///
/// It is a [`Stream`] of pages, to use with the adapters of
/// [`futures`](https://docs.rs/futures) like `try_next` or `try_collect`, and
/// [`Visitor::documents`] turns it into a stream of documents.
///
/// A failed page does not end the visit: the next poll asks for the same page again,
/// following the retry policy of each page. The visit can also be resumed later, from
/// [`Visitor::continuation`].
pub struct Visitor<T> {
    vespa: Vespa,
    namespace: String,
    doctype: String,
    options: VisitOptions,
    done: bool,
    pending: Option<PageFuture<T>>,
}

impl<T: DeserializeOwned + Send + 'static> Visitor<T> {
    /// Reads the next page, `None` when the visit is complete. The same as `try_next` of
    /// the stream, without importing its trait.
    ///
    /// # Errors
    ///
    /// Any of [`DocumentError`], the visit stays where it was.
    pub async fn next_page(&mut self) -> Result<Option<VisitPage<T>>, DocumentError> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx))
            .await
            .transpose()
    }

    /// Turns the visitor into a stream of documents, from the remaining pages.
    pub fn documents(self) -> Documents<T> {
        Documents {
            visitor: self,
            page: Vec::new().into_iter(),
        }
    }

    fn request(&self) -> PageFuture<T> {
        let vespa = self.vespa.clone();
        let url = visit_url(&vespa.url, &self.namespace, &self.doctype, &self.options);
        let (timeout, retry) = (self.options.timeout, self.options.retry);
        Box::pin(async move { vespa.visit_page(url, timeout, retry).await })
    }
}

impl<T> Visitor<T> {
    /// Token where the visit continues, to resume it later with
    /// [`VisitOptions::continuation`]. The one of the options before the first page, and
    /// `None` once complete.
    pub fn continuation(&self) -> Option<&str> {
        if self.done {
            None
        } else {
            self.options.continuation.as_deref()
        }
    }

    /// Whether the visit is complete.
    pub fn is_done(&self) -> bool {
        self.done
    }
}

// The page in flight is boxed, nothing is pinned in place
impl<T> Unpin for Visitor<T> {}

impl<T: DeserializeOwned + Send + 'static> Stream for Visitor<T> {
    type Item = Result<VisitPage<T>, DocumentError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        if this.pending.is_none() {
            this.pending = Some(this.request());
        }
        let Some(pending) = &mut this.pending else {
            unreachable!("a page is requested above");
        };
        let result = ready!(pending.as_mut().poll(cx));
        this.pending = None;

        if let Ok(page) = &result {
            match &page.continuation {
                Some(continuation) => this.options.continuation = Some(continuation.clone()),
                None => this.done = true,
            }
        }
        Poll::Ready(Some(result))
    }
}

impl<T: DeserializeOwned + Send + 'static> FusedStream for Visitor<T> {
    fn is_terminated(&self) -> bool {
        self.done
    }
}

impl<T> fmt::Debug for Visitor<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Visitor")
            .field("namespace", &self.namespace)
            .field("doctype", &self.doctype)
            .field("options", &self.options)
            .field("done", &self.done)
            .field("pending", &self.pending.is_some())
            .finish_non_exhaustive()
    }
}

/// Stream of the documents of a visit, see [`Visitor::documents`].
///
/// A failed page does not end the stream, the next poll asks for the same page again.
pub struct Documents<T> {
    visitor: Visitor<T>,
    page: vec::IntoIter<Document<T>>,
}

impl<T> Documents<T> {
    /// Whether the visit is complete, there can still be documents of the last page.
    pub fn is_done(&self) -> bool {
        self.visitor.is_done()
    }
}

// Nothing is pinned in place
impl<T> Unpin for Documents<T> {}

impl<T: DeserializeOwned + Send + 'static> Stream for Documents<T> {
    type Item = Result<Document<T>, DocumentError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(document) = this.page.next() {
                return Poll::Ready(Some(Ok(document)));
            }
            match ready!(Pin::new(&mut this.visitor).poll_next(cx)) {
                Some(Ok(page)) => this.page = page.documents.into_iter(),
                Some(Err(error)) => return Poll::Ready(Some(Err(error))),
                None => return Poll::Ready(None),
            }
        }
    }
}

impl<T: DeserializeOwned + Send + 'static> FusedStream for Documents<T> {
    fn is_terminated(&self) -> bool {
        self.visitor.is_done() && self.page.len() == 0
    }
}

impl<T> fmt::Debug for Documents<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Documents")
            .field("visitor", &self.visitor)
            .field("buffered", &self.page.len())
            .finish()
    }
}

/// URL to visit the documents of a type, or of one of its groups.
fn visit_url(base: &Url, namespace: &str, doctype: &str, options: &VisitOptions) -> Url {
    let mut url = base.clone();
    let number;
    let group: &[&str] = match &options.group {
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
            .extend(["document", "v1", namespace, doctype])
            .extend(group);
    }

    let wanted = options.wanted_document_count.map(|n| n.to_string());
    let concurrency = options.concurrency.map(|n| n.to_string());
    with_query(
        url,
        [
            ("selection", options.selection.as_deref()),
            ("fieldSet", options.field_set.as_deref()),
            ("cluster", options.cluster.as_deref()),
            ("wantedDocumentCount", wanted.as_deref()),
            ("concurrency", concurrency.as_deref()),
            ("continuation", options.continuation.as_deref()),
        ],
    )
}

#[cfg(test)]
mod test {
    use super::*;

    fn url(options: &VisitOptions) -> String {
        let base = Url::parse("http://localhost:8080/vespa").unwrap();
        visit_url(&base, "music", "song", options).to_string()
    }

    #[test]
    fn test_url() {
        assert_eq!(
            url(&VisitOptions::new()),
            "http://localhost:8080/vespa/document/v1/music/song/docid"
        );
        assert_eq!(
            url(&VisitOptions::new().group(Group::Number(7))),
            "http://localhost:8080/vespa/document/v1/music/song/number/7"
        );
        assert_eq!(
            url(&VisitOptions::new().group(Group::Name("el/vis".into()))),
            "http://localhost:8080/vespa/document/v1/music/song/group/el%2Fvis"
        );
    }

    #[test]
    fn test_url_with_options() {
        let options = VisitOptions::new()
            .selection("song.year > 1950")
            .field_set("[id]")
            .cluster("music")
            .wanted_document_count(10)
            .concurrency(2)
            .continuation("AAA=");
        assert_eq!(
            url(&options),
            "http://localhost:8080/vespa/document/v1/music/song/docid?selection=song.year+%3E+1950\
             &fieldSet=%5Bid%5D&cluster=music&wantedDocumentCount=10&concurrency=2\
             &continuation=AAA%3D"
        );
    }
}
