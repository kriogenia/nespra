mod common;

use std::time::Duration;

use common::{Mock, Reply};
use nespra::{
    RetryPolicy, Vespa,
    document::{Document, DocumentId, RemoveOptions},
    error::DocumentError,
};
use serde_json::{Value, json};

const REMOVED: &str = r#"{"pathId": "/document/v1/music/song/docid/a", "id": "id:music:song::a"}"#;

fn id(id: &str) -> DocumentId {
    id.parse().unwrap()
}

async fn remove(mock: &Mock, options: &RemoveOptions) -> Result<(), DocumentError> {
    let vespa = mock.builder().build().unwrap();
    vespa
        .remove_document_with(&id("id:music:song::a"), options)
        .await
}

#[tokio::test]
async fn test_remove_a_document() {
    let mock = Mock::start(vec![Reply::json(200, REMOVED)]).await;
    let vespa = mock.builder().build().unwrap();

    vespa
        .remove_document(&id("id:music:song:n=7:a"))
        .await
        .unwrap();

    let request = &mock.received()[0];
    assert!(
        request
            .head
            .starts_with("delete /document/v1/music/song/number/7/a http/1.1")
    );
    assert!(request.has_header("accept: application/json"));
    assert!(request.body.is_empty());
}

#[tokio::test]
async fn test_remove_with_options() {
    let mock = Mock::start(vec![Reply::json(200, REMOVED)]).await;

    let options = RemoveOptions::new()
        .condition("song.year > 1950")
        .route("default")
        .timeout(Duration::from_secs(1));
    remove(&mock, &options).await.unwrap();

    let head = &mock.received()[0].head;
    assert!(
        head.starts_with(
            "delete /document/v1/music/song/docid/a?condition=song.year+%3e+1950&route=default "
        ),
        "{head}"
    );
}

#[tokio::test]
async fn test_a_condition_not_met() {
    let mock = Mock::start(vec![Reply::json(
        412,
        r#"{"id": "id:music:song::a",
            "message": "ReturnCode(TEST_AND_SET_CONDITION_FAILED, Condition did not match document)"}"#,
    )])
    .await;
    let options = RemoveOptions::new()
        .condition("song.year > 2000")
        .retry(RetryPolicy::new(3).initial_backoff(Duration::from_millis(5)));

    let error = remove(&mock, &options).await.unwrap_err();

    assert!(
        matches!(&error, DocumentError::ConditionNotMet { message }
            if message.contains("TEST_AND_SET_CONDITION_FAILED")),
        "{error:?}"
    );
    assert_eq!(mock.count(), 1);
}

#[tokio::test]
async fn test_vespa_rejects_the_removal() {
    let mock = Mock::start(vec![Reply::json(
        400,
        r#"{"message": "Failed parsing selection 'song.year >'"}"#,
    )])
    .await;

    let error = remove(&mock, &RemoveOptions::new().condition("song.year >"))
        .await
        .unwrap_err();

    assert!(
        matches!(&error, DocumentError::Vespa { status, message }
            if *status == 400 && message.contains("selection")),
        "{error:?}"
    );
}

#[tokio::test]
async fn test_transient_failures_are_retried() {
    let mock = Mock::start(vec![Reply::new(504, ""), Reply::json(200, REMOVED)]).await;
    let options =
        RemoveOptions::new().retry(RetryPolicy::new(3).initial_backoff(Duration::from_millis(5)));

    remove(&mock, &options).await.unwrap();

    let received = mock.received();
    assert_eq!(received.len(), 2);
    assert_eq!(received[0].head, received[1].head);
}

// Against the Vespa of `just start`

// Each test writes its own document, as tests run in parallel
const PROBE: &str = "nespra-remove-probe";
const CONDITION_PROBE: &str = "nespra-remove-condition-probe";

fn probe(name: &str) -> DocumentId {
    id(&format!("id:tutorial:doc::{name}"))
}

fn local() -> Vespa {
    Vespa::new("http://localhost:8080").unwrap()
}

async fn exists(vespa: &Vespa, name: &str) -> bool {
    let document: Option<Document<Value>> = vespa.get_document(&probe(name)).await.unwrap();
    document.is_some()
}

#[ignore]
#[tokio::test]
async fn test_remove_in_vespa() {
    let vespa = local();
    vespa
        .put_document(&probe(PROBE), &json!({"title": "Removed"}))
        .await
        .unwrap();
    assert!(exists(&vespa, PROBE).await);

    vespa.remove_document(&probe(PROBE)).await.unwrap();
    assert!(!exists(&vespa, PROBE).await);

    // Removing it again is not an error
    vespa.remove_document(&probe(PROBE)).await.unwrap();
}

#[ignore]
#[tokio::test]
async fn test_remove_with_a_condition_in_vespa() {
    let vespa = local();
    let probe = probe(CONDITION_PROBE);
    vespa
        .put_document(&probe, &json!({"title": "Kept"}))
        .await
        .unwrap();

    let not_met = RemoveOptions::new().condition(r#"doc.title == "Other""#);
    let not_removed = vespa.remove_document_with(&probe, &not_met).await;
    let kept = exists(&vespa, CONDITION_PROBE).await;
    let met = RemoveOptions::new().condition(r#"doc.title == "Kept""#);
    let removed = vespa.remove_document_with(&probe, &met).await;
    let gone = !exists(&vespa, CONDITION_PROBE).await;
    if !gone {
        vespa.remove_document(&probe).await.unwrap();
    }

    assert!(
        matches!(not_removed, Err(DocumentError::ConditionNotMet { .. })),
        "{not_removed:?}"
    );
    assert!(kept);
    removed.unwrap();
    assert!(gone);
}
