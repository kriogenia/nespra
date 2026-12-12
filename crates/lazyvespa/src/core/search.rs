//! Searches of the queries written by the user.

use std::time::{Duration, Instant};

use nespra::{
    Format, Vespa,
    error::SearchError,
    search::{Response, SearchOptions},
};
use serde_json::Value;

use super::query::QueryRequest;

/// Response of a search with how long it took.
#[derive(Debug)]
pub struct SearchOutcome {
    /// Response of Vespa, with the hits as they came.
    pub response: Response<Value>,
    /// Time from sending the request to reading the whole response.
    pub elapsed: Duration,
    /// Position of the first hit in all the results, the `offset` of the request.
    pub offset: u32,
}

/// Hits of a page when the request does not set them, the default of Vespa.
pub const DEFAULT_HITS: u32 = 10;

/// A page of the results next to the one shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// The page after the one shown.
    Next,
    /// The page before the one shown.
    Previous,
}

/// Request of the page next to the one of the request, `None` if there is no such page.
/// Pages have the `hits` of the request, `total` is the number of hits of all the pages.
pub fn page(request: &QueryRequest, total: u64, page: Page) -> Option<QueryRequest> {
    let hits = request.hits.unwrap_or(DEFAULT_HITS);
    let offset = request.offset.unwrap_or(0);
    let offset = match page {
        _ if hits == 0 => return None,
        Page::Next => offset
            .checked_add(hits)
            .filter(|&next| u64::from(next) < total)?,
        Page::Previous if offset == 0 => return None,
        Page::Previous => offset.saturating_sub(hits),
    };
    let mut request = request.clone();
    request.offset = Some(offset);
    Some(request)
}

/// Runs the search. The response is requested in JSON so it is shown as Vespa wrote it.
///
/// # Errors
///
/// Same as [`Vespa::search`].
pub async fn search(vespa: &Vespa, request: &QueryRequest) -> Result<SearchOutcome, SearchError> {
    let options = SearchOptions::new().format(Format::Json);
    let start = Instant::now();
    let response = vespa.search_with(request, &options).await?;
    Ok(SearchOutcome {
        response,
        elapsed: start.elapsed(),
        offset: request.offset.unwrap_or(0),
    })
}

#[cfg(test)]
mod test {
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    use super::*;
    use crate::core::query::QueryDraft;

    #[tokio::test]
    async fn test_search_in_json() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/search/"))
            .and(header("accept", "application/json"))
            .and(body_json(
                json!({"yql": "select * from doc where true", "hits": 1}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "root": {
                    "id": "toplevel",
                    "relevance": 1.0,
                    "fields": {"totalCount": 42},
                    "children": [{"id": "id:doc:doc::1", "relevance": 0.5}]
                }
            })))
            .mount(&server)
            .await;
        let vespa = Vespa::with_client(server.uri(), nespra::reqwest::Client::new()).unwrap();
        let request = QueryDraft::new("select * from doc where true")
            .param("hits", "1")
            .request()
            .unwrap();

        let outcome = search(&vespa, &request).await.unwrap();
        assert_eq!(outcome.response.total_count(), 42);
        assert_eq!(outcome.response.hits()[0]["id"], "id:doc:doc::1");
        assert_eq!(outcome.offset, 0);
    }

    fn request(hits: Option<u32>, offset: Option<u32>) -> QueryRequest {
        let mut request = QueryRequest::new("select * from doc where true");
        request.hits = hits;
        request.offset = offset;
        request
    }

    fn offset(request: Option<QueryRequest>) -> Option<u32> {
        request.map(|request| request.offset.unwrap())
    }

    #[test]
    fn test_next_page() {
        assert_eq!(offset(page(&request(None, None), 25, Page::Next)), Some(10));
        assert_eq!(
            offset(page(&request(Some(5), Some(10)), 25, Page::Next)),
            Some(15)
        );
        // The last page
        assert_eq!(
            offset(page(&request(Some(5), Some(20)), 25, Page::Next)),
            None
        );
        assert_eq!(offset(page(&request(None, None), 10, Page::Next)), None);
        assert_eq!(offset(page(&request(None, None), 0, Page::Next)), None);
    }

    #[test]
    fn test_previous_page() {
        assert_eq!(
            offset(page(&request(Some(5), Some(10)), 25, Page::Previous)),
            Some(5)
        );
        // An offset that is not a multiple of the hits goes back to the first hit
        assert_eq!(
            offset(page(&request(None, Some(4)), 25, Page::Previous)),
            Some(0)
        );
        assert_eq!(offset(page(&request(None, None), 25, Page::Previous)), None);
        assert_eq!(
            offset(page(&request(None, Some(0)), 25, Page::Previous)),
            None
        );
    }

    #[test]
    fn test_pages_keep_the_request() {
        let mut first = request(Some(0), None);
        assert_eq!(page(&first, 25, Page::Next), None);
        first.hits = Some(3);
        first.extra_fields.insert("query".into(), json!("vespa"));
        let next = page(&first, 25, Page::Next).unwrap();
        assert_eq!(next.extra_fields, first.extra_fields);
        assert_eq!((next.yql, next.hits), (first.yql, first.hits));
    }
}
