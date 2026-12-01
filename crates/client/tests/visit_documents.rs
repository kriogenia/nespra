mod common;

use std::time::Duration;

use common::{Mock, Reply};
use futures::{StreamExt, TryStreamExt, stream::FusedStream};
use nespra::{
    RetryPolicy, Vespa,
    document::{Group, VisitOptions},
    error::DocumentError,
};
use serde_json::{Value, json};

fn page(ids: &[&str], continuation: Option<&str>) -> Reply {
    let documents: Vec<Value> = ids
        .iter()
        .map(|id| json!({"id": format!("id:music:song::{id}"), "fields": {"title": id}}))
        .collect();
    let mut body = json!({
        "pathId": "/document/v1/music/song/docid",
        "documents": documents,
        "documentCount": ids.len(),
    });
    if let Some(continuation) = continuation {
        body["continuation"] = json!(continuation);
    }
    Reply::json(200, &body.to_string())
}

fn no_retries(mock: &Mock) -> Vespa {
    mock.builder().retry(RetryPolicy::none()).build().unwrap()
}

#[tokio::test]
async fn test_visit_a_page() {
    let mock = Mock::start(vec![page(&["a", "b"], Some("AAA="))]).await;
    let vespa = mock.builder().build().unwrap();

    let page = vespa
        .visit_documents::<Value>("music", "song")
        .await
        .unwrap();

    let request = &mock.received()[0];
    assert!(
        request
            .head
            .starts_with("get /document/v1/music/song/docid http/1.1")
    );
    assert!(request.has_header("accept: application/json"));
    let ids: Vec<String> = page.documents.iter().map(|d| d.id.to_string()).collect();
    assert_eq!(ids, ["id:music:song::a", "id:music:song::b"]);
    assert_eq!(page.documents[1].fields, json!({"title": "b"}));
    assert_eq!(page.continuation.as_deref(), Some("AAA="));
}

#[tokio::test]
async fn test_visit_with_options() {
    let mock = Mock::start(vec![page(&[], None)]).await;
    let vespa = mock.builder().build().unwrap();

    let options = VisitOptions::new()
        .group(Group::Name("elvis".into()))
        .selection("song.year > 1950")
        .field_set("[id]")
        .wanted_document_count(10)
        .continuation("AAA=")
        .timeout(Duration::from_secs(1));
    let page = vespa
        .visit_documents_with::<Value>("music", "song", &options)
        .await
        .unwrap();

    let head = &mock.received()[0].head;
    assert!(
        head.starts_with(
            "get /document/v1/music/song/group/elvis?selection=song.year+%3e+1950\
             &fieldset=%5bid%5d&wanteddocumentcount=10&continuation=aaa%3d "
        ),
        "{head}"
    );
    assert!(page.documents.is_empty());
    assert_eq!(page.continuation, None);
}

#[tokio::test]
async fn test_the_visitor_follows_the_continuations() {
    let mock = Mock::start(vec![
        page(&["a", "b"], Some("first")),
        // A page can be empty while there are more
        page(&[], Some("second")),
        page(&["c"], None),
    ])
    .await;
    let vespa = mock.builder().build().unwrap();

    let options = VisitOptions::new().selection("true");
    let documents = vespa
        .document_visitor::<Value>("music", "song", options)
        .documents()
        .try_collect::<Vec<_>>()
        .await
        .unwrap();

    let ids: Vec<String> = documents.iter().map(|d| d.id.to_string()).collect();
    assert_eq!(
        ids,
        ["id:music:song::a", "id:music:song::b", "id:music:song::c"]
    );
    let heads: Vec<String> = mock.received().into_iter().map(|r| r.head).collect();
    assert!(heads[0].starts_with("get /document/v1/music/song/docid?selection=true "));
    assert!(
        heads[1]
            .starts_with("get /document/v1/music/song/docid?selection=true&continuation=first ")
    );
    assert!(
        heads[2]
            .starts_with("get /document/v1/music/song/docid?selection=true&continuation=second ")
    );
}

#[tokio::test]
async fn test_the_visitor_ends() {
    let mock = Mock::start(vec![page(&["a"], None)]).await;
    let vespa = mock.builder().build().unwrap();
    let mut visitor = vespa.document_visitor::<Value>("music", "song", VisitOptions::new());

    assert!(!visitor.is_done());
    assert!(visitor.next_page().await.unwrap().is_some());
    assert!(visitor.is_done());
    assert_eq!(visitor.continuation(), None);
    assert!(visitor.next_page().await.unwrap().is_none());
    assert_eq!(mock.count(), 1);
}

#[tokio::test]
async fn test_a_failed_page_can_be_asked_again() {
    let mock = Mock::start(vec![
        page(&["a"], Some("first")),
        Reply::new(503, ""),
        page(&["b"], None),
    ])
    .await;
    let vespa = no_retries(&mock);
    let mut visitor = vespa.document_visitor::<Value>("music", "song", VisitOptions::new());

    visitor.next_page().await.unwrap();
    assert_eq!(visitor.continuation(), Some("first"));
    let error = visitor.next_page().await.unwrap_err();
    assert!(error.is_retryable(), "{error:?}");
    assert_eq!(visitor.continuation(), Some("first"));
    let page = visitor.next_page().await.unwrap().unwrap();

    assert_eq!(page.documents[0].id.to_string(), "id:music:song::b");
    let received = mock.received();
    assert_eq!(received[1].head, received[2].head);
    assert!(visitor.is_done());
}

#[tokio::test]
async fn test_the_visitor_is_a_stream_of_pages() {
    let mock = Mock::start(vec![page(&["a", "b"], Some("first")), page(&["c"], None)]).await;
    let vespa = mock.builder().build().unwrap();

    let visitor = vespa.document_visitor::<Value>("music", "song", VisitOptions::new());
    let sizes: Vec<usize> = visitor
        .map_ok(|page| page.documents.len())
        .try_collect()
        .await
        .unwrap();

    assert_eq!(sizes, [2, 1]);
}

#[tokio::test]
async fn test_a_failed_page_does_not_end_the_streams() {
    let mock = Mock::start(vec![
        page(&["a"], Some("first")),
        Reply::new(503, ""),
        page(&["b"], None),
    ])
    .await;
    let vespa = no_retries(&mock);
    let mut documents = vespa
        .document_visitor::<Value>("music", "song", VisitOptions::new())
        .documents();

    let mut results = Vec::new();
    while let Some(result) = documents.next().await {
        results.push(result.map(|document| document.id.to_string()));
    }

    assert!(matches!(&results[0], Ok(id) if id == "id:music:song::a"));
    assert!(matches!(&results[1], Err(error) if error.is_retryable()));
    assert!(matches!(&results[2], Ok(id) if id == "id:music:song::b"));
    assert_eq!(results.len(), 3);
    assert!(documents.is_terminated());
    let received = mock.received();
    assert_eq!(received[1].head, received[2].head);
}

#[tokio::test]
async fn test_a_cancelled_page_is_not_requested_again() {
    let mock = Mock::start(vec![page(&["a"], None)]).await;
    let vespa = mock.builder().build().unwrap();
    let mut visitor = vespa.document_visitor::<Value>("music", "song", VisitOptions::new());

    // The first poll sends the request, the page in flight is kept for the next one
    let first = tokio::time::timeout(Duration::from_nanos(1), visitor.next_page()).await;
    let page = match first {
        Ok(page) => page.unwrap(),
        Err(_) => visitor.next_page().await.unwrap(),
    };

    assert_eq!(page.unwrap().documents.len(), 1);
    assert!(visitor.is_terminated());
    assert_eq!(mock.count(), 1);
}

#[tokio::test]
async fn test_vespa_rejects_the_visit() {
    let mock = Mock::start(vec![Reply::json(
        400,
        r#"{"pathId": "/document/v1/music/nope/docid",
            "message": "There is no document type 'nope' in cluster 'music', only 'song'"}"#,
    )])
    .await;
    let vespa = mock.builder().build().unwrap();

    let error = vespa
        .visit_documents::<Value>("music", "nope")
        .await
        .unwrap_err();

    assert!(
        matches!(&error, DocumentError::Vespa { status, message }
            if *status == 400 && message.contains("'nope'")),
        "{error:?}"
    );
}

#[tokio::test]
async fn test_transient_failures_are_retried() {
    let mock = Mock::start(vec![Reply::new(503, ""), page(&["a"], None)]).await;
    let options =
        VisitOptions::new().retry(RetryPolicy::new(3).initial_backoff(Duration::from_millis(5)));
    let vespa = no_retries(&mock);

    let page = vespa
        .visit_documents_with::<Value>("music", "song", &options)
        .await
        .unwrap();

    assert_eq!(page.documents.len(), 1);
    assert_eq!(mock.count(), 2);
}

// Against the Vespa of `just start` fed with `just feed`

fn local() -> Vespa {
    Vespa::new("http://localhost:8080").unwrap()
}

async fn ids(wanted: u32) -> Vec<String> {
    let options = VisitOptions::new()
        .field_set("[id]")
        .wanted_document_count(wanted);
    let mut ids: Vec<String> = local()
        .document_visitor::<Value>("tutorial", "doc", options)
        .documents()
        .try_collect::<Vec<_>>()
        .await
        .unwrap()
        .into_iter()
        .map(|document| document.id.to_string())
        .collect();
    ids.sort();
    ids
}

#[ignore]
#[tokio::test]
async fn test_visit_all_in_vespa() {
    let in_pages = ids(10).await;
    let at_once = ids(1000).await;

    assert!(in_pages.len() >= 100, "{}", in_pages.len());
    assert_eq!(in_pages, at_once);
    let mut unique = in_pages.clone();
    unique.dedup();
    assert_eq!(unique, in_pages);
}

#[ignore]
#[tokio::test]
async fn test_visit_in_vespa() {
    let vespa = local();

    let options = VisitOptions::new()
        .field_set("doc:title")
        .wanted_document_count(2);
    let page = vespa
        .visit_documents_with::<Value>("tutorial", "doc", &options)
        .await
        .unwrap();
    assert!(!page.documents.is_empty());
    assert!(page.documents[0].fields["title"].is_string());
    assert!(page.documents[0].fields.get("body").is_none());
    assert!(page.continuation.is_some());

    let nothing = VisitOptions::new().selection(r#"doc.title == "nespra-nothing""#);
    let page = vespa
        .visit_documents_with::<Value>("tutorial", "doc", &nothing)
        .await
        .unwrap();
    assert!(page.documents.is_empty());
    assert_eq!(page.continuation, None);

    let error = vespa
        .visit_documents::<Value>("tutorial", "nope")
        .await
        .unwrap_err();
    assert!(
        matches!(&error, DocumentError::Vespa { status, message }
            if *status == 400 && message.contains("'nope'")),
        "{error:?}"
    );
}
