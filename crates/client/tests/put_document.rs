mod common;

use std::time::Duration;

use common::{Mock, Reply};
use nespra::{
    RetryPolicy, Vespa,
    document::{Document, DocumentId, PutOptions},
    error::DocumentError,
};
use serde::Serialize;
use serde_json::{Value, json};

const PUT: &str = r#"{"pathId": "/document/v1/music/song/docid/a", "id": "id:music:song::a"}"#;

fn id(id: &str) -> DocumentId {
    id.parse().unwrap()
}

fn received_json(mock: &Mock) -> Value {
    serde_json::from_slice(&mock.received()[0].body).unwrap()
}

async fn put(mock: &Mock, options: &PutOptions) -> Result<(), DocumentError> {
    let vespa = mock.builder().build().unwrap();
    let fields = json!({"title": "Love Me Tender"});
    vespa
        .put_document_with(&id("id:music:song::a"), &fields, options)
        .await
}

#[tokio::test]
async fn test_put_a_document() {
    let mock = Mock::start(vec![Reply::json(200, PUT)]).await;

    put(&mock, &PutOptions::new()).await.unwrap();

    let request = &mock.received()[0];
    assert!(
        request
            .head
            .starts_with("post /document/v1/music/song/docid/a http/1.1")
    );
    assert!(request.has_header("content-type: application/json"));
    assert!(request.has_header("accept: application/json"));
    assert_eq!(
        received_json(&mock),
        json!({"fields": {"title": "Love Me Tender"}})
    );
}

#[tokio::test]
async fn test_put_a_struct() {
    #[derive(Serialize)]
    struct Song {
        title: &'static str,
        year: u16,
    }

    let mock = Mock::start(vec![Reply::json(200, PUT)]).await;
    let vespa = mock.builder().build().unwrap();
    let song = Song {
        title: "Love Me Tender",
        year: 1956,
    };

    vespa
        .put_document(&id("id:music:song:g=elvis:a"), &song)
        .await
        .unwrap();

    let request = &mock.received()[0];
    assert!(
        request
            .head
            .starts_with("post /document/v1/music/song/group/elvis/a ")
    );
    assert_eq!(
        received_json(&mock),
        json!({"fields": {"title": "Love Me Tender", "year": 1956}})
    );
}

#[tokio::test]
async fn test_put_with_options() {
    let mock = Mock::start(vec![Reply::json(200, PUT)]).await;

    let options = PutOptions::new()
        .condition("song.year > 1950")
        .create(true)
        .route("default")
        .timeout(Duration::from_secs(1));
    put(&mock, &options).await.unwrap();

    let head = &mock.received()[0].head;
    assert!(
        head.starts_with(
            "post /document/v1/music/song/docid/a?condition=song.year+%3e+1950&create=true&route=default "
        ),
        "{head}"
    );
}

#[tokio::test]
async fn test_create_is_only_sent_when_set() {
    let mock = Mock::start(vec![Reply::json(200, PUT)]).await;

    put(&mock, &PutOptions::new().create(false)).await.unwrap();

    assert!(
        mock.received()[0]
            .head
            .starts_with("post /document/v1/music/song/docid/a ")
    );
}

#[tokio::test]
async fn test_a_condition_not_met() {
    let mock = Mock::start(vec![Reply::json(
        412,
        r#"{"pathId": "/document/v1/music/song/docid/a", "id": "id:music:song::a",
            "message": "ReturnCode(TEST_AND_SET_CONDITION_FAILED, Condition did not match document)"}"#,
    )])
    .await;
    let options = PutOptions::new()
        .condition("song.year > 2000")
        .retry(RetryPolicy::new(3).initial_backoff(Duration::from_millis(5)));

    let error = put(&mock, &options).await.unwrap_err();

    assert!(
        matches!(&error, DocumentError::ConditionNotMet { message }
            if message.contains("TEST_AND_SET_CONDITION_FAILED")),
        "{error:?}"
    );
    // Repeating it would fail the same
    assert_eq!(mock.count(), 1);
}

#[tokio::test]
async fn test_vespa_rejects_the_document() {
    let mock = Mock::start(vec![Reply::json(
        400,
        r#"{"pathId": "/document/v1/music/song/docid/a",
            "message": "Field 'nope' is not defined in document type 'song'"}"#,
    )])
    .await;

    let error = put(&mock, &PutOptions::new()).await.unwrap_err();

    assert!(
        matches!(&error, DocumentError::Vespa { status, message }
            if *status == 400 && message.contains("'nope'")),
        "{error:?}"
    );
}

#[tokio::test]
async fn test_transient_failures_are_retried() {
    let mock = Mock::start(vec![
        Reply::json(429, r#"{"message": "Rejecting execution due to overload"}"#),
        Reply::json(200, PUT),
    ])
    .await;
    let options =
        PutOptions::new().retry(RetryPolicy::new(3).initial_backoff(Duration::from_millis(5)));

    put(&mock, &options).await.unwrap();

    assert_eq!(mock.count(), 2);
    // Every attempt sends the whole document
    let received = mock.received();
    assert_eq!(received[0].body, received[1].body);
}

// Against the Vespa of `just start`

const PROBE: &str = "id:tutorial:doc::nespra-put-probe";

#[ignore]
#[tokio::test]
async fn test_put_in_vespa() {
    let vespa = Vespa::new("http://localhost:8080").unwrap();
    let probe = id(PROBE);

    vespa
        .put_document(&probe, &json!({"id": "nespra-put-probe", "title": "First"}))
        .await
        .unwrap();
    let not_met = PutOptions::new().condition(r#"doc.title == "Other""#);
    let error = vespa
        .put_document_with(&probe, &json!({"title": "Never"}), &not_met)
        .await
        .unwrap_err();
    let met = PutOptions::new().condition(r#"doc.title == "First""#);
    let replaced = vespa
        .put_document_with(&probe, &json!({"title": "Second"}), &met)
        .await;
    let document: Option<Document<Value>> = vespa.get_document(&probe).await.unwrap();
    vespa.remove_document(&probe).await.unwrap();

    assert!(
        matches!(error, DocumentError::ConditionNotMet { .. }),
        "{error:?}"
    );
    replaced.unwrap();
    // A put replaces the whole document, the id field is gone
    assert_eq!(document.unwrap().fields, json!({"title": "Second"}));
}

#[ignore]
#[tokio::test]
async fn test_put_an_unknown_field_in_vespa() {
    let vespa = Vespa::new("http://localhost:8080").unwrap();
    let error = vespa
        .put_document(&id(PROBE), &json!({"nope": 1}))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, DocumentError::Vespa { status, message }
            if *status == 400 && message.contains("'nope'")),
        "{error:?}"
    );
}

const CREATE_PROBE: &str = "id:tutorial:doc::nespra-put-create-probe";

#[ignore]
#[tokio::test]
async fn test_put_only_if_missing_in_vespa() {
    let vespa = Vespa::new("http://localhost:8080").unwrap();
    let probe = id(CREATE_PROBE);

    // A condition fails on a missing document
    let not_created = vespa
        .put_document_with(
            &probe,
            &json!({"title": "Never"}),
            &PutOptions::new().condition("true"),
        )
        .await;
    let missing: Option<Document<Value>> = vespa.get_document(&probe).await.unwrap();
    // Unless it is created, here only when missing
    let only_if_missing = PutOptions::new().condition("false").create(true);
    let created = vespa
        .put_document_with(&probe, &json!({"title": "First"}), &only_if_missing)
        .await;
    let not_replaced = vespa
        .put_document_with(&probe, &json!({"title": "Second"}), &only_if_missing)
        .await;
    let document: Option<Document<Value>> = vespa.get_document(&probe).await.unwrap();
    vespa.remove_document(&probe).await.unwrap();

    assert!(
        matches!(not_created, Err(DocumentError::ConditionNotMet { .. })),
        "{not_created:?}"
    );
    assert!(missing.is_none());
    created.unwrap();
    assert!(
        matches!(not_replaced, Err(DocumentError::ConditionNotMet { .. })),
        "{not_replaced:?}"
    );
    assert_eq!(document.unwrap().fields, json!({"title": "First"}));
}
