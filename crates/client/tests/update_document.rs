mod common;

use std::time::Duration;

use common::{Mock, Reply};
use nespra::{
    RetryPolicy, Vespa,
    document::{Document, DocumentId, PutOptions, UpdateOptions},
    error::DocumentError,
};
use serde_json::{Value, json};

const UPDATED: &str = r#"{"pathId": "/document/v1/music/song/docid/a", "id": "id:music:song::a"}"#;

fn id(id: &str) -> DocumentId {
    id.parse().unwrap()
}

fn operations() -> Value {
    json!({"title": {"assign": "Love Me Tender"}, "plays": {"increment": 1}})
}

async fn update(mock: &Mock, options: &UpdateOptions) -> Result<(), DocumentError> {
    let vespa = mock.builder().build().unwrap();
    vespa
        .update_document_with(&id("id:music:song::a"), &operations(), options)
        .await
}

#[tokio::test]
async fn test_update_a_document() {
    let mock = Mock::start(vec![Reply::json(200, UPDATED)]).await;

    update(&mock, &UpdateOptions::new()).await.unwrap();

    let request = &mock.received()[0];
    assert!(
        request
            .head
            .starts_with("put /document/v1/music/song/docid/a http/1.1")
    );
    assert!(request.has_header("content-type: application/json"));
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({"fields": operations()})
    );
}

#[tokio::test]
async fn test_update_with_options() {
    let mock = Mock::start(vec![Reply::json(200, UPDATED)]).await;

    let options = UpdateOptions::new()
        .condition("song.year > 1950")
        .create(true)
        .route("default")
        .timeout(Duration::from_secs(1));
    update(&mock, &options).await.unwrap();

    let head = &mock.received()[0].head;
    assert!(
        head.starts_with(
            "put /document/v1/music/song/docid/a?condition=song.year+%3e+1950&create=true&route=default "
        ),
        "{head}"
    );
}

#[tokio::test]
async fn test_create_is_only_sent_when_set() {
    let mock = Mock::start(vec![Reply::json(200, UPDATED)]).await;

    update(&mock, &UpdateOptions::new().create(false))
        .await
        .unwrap();

    assert!(
        mock.received()[0]
            .head
            .starts_with("put /document/v1/music/song/docid/a ")
    );
}

#[tokio::test]
async fn test_a_condition_not_met() {
    let mock = Mock::start(vec![Reply::json(
        412,
        r#"{"id": "id:music:song::a",
            "message": "ReturnCode(TEST_AND_SET_CONDITION_FAILED, Document does not exist)"}"#,
    )])
    .await;

    let error = update(&mock, &UpdateOptions::new().condition("true"))
        .await
        .unwrap_err();

    assert!(
        matches!(&error, DocumentError::ConditionNotMet { message }
            if message.contains("Document does not exist")),
        "{error:?}"
    );
}

#[tokio::test]
async fn test_vespa_rejects_the_update() {
    let mock = Mock::start(vec![Reply::json(
        400,
        r#"{"message": "Error in 'title': Operation 'nope' not implemented."}"#,
    )])
    .await;

    let error = update(&mock, &UpdateOptions::new()).await.unwrap_err();

    assert!(
        matches!(&error, DocumentError::Vespa { status, message }
            if *status == 400 && message.contains("'nope'")),
        "{error:?}"
    );
}

#[tokio::test]
async fn test_transient_failures_are_retried() {
    let mock = Mock::start(vec![Reply::new(503, ""), Reply::json(200, UPDATED)]).await;
    let retries = RetryPolicy::new(3).initial_backoff(Duration::from_millis(5));

    update(&mock, &UpdateOptions::new().retry(retries))
        .await
        .unwrap();

    let received = mock.received();
    assert_eq!(received.len(), 2);
    assert_eq!(received[0].body, received[1].body);
}

#[tokio::test]
async fn test_retries_can_be_disabled_for_one_update() {
    let mock = Mock::start(vec![Reply::new(504, ""), Reply::json(200, UPDATED)]).await;
    let vespa = mock
        .builder()
        .retry(RetryPolicy::new(3).initial_backoff(Duration::from_millis(5)))
        .build()
        .unwrap();

    let options = UpdateOptions::new().retry(RetryPolicy::none());
    let result = vespa
        .update_document_with(&id("id:music:song::a"), &operations(), &options)
        .await;

    assert!(matches!(result, Err(DocumentError::Status { status, .. }) if status == 504));
    assert_eq!(mock.count(), 1);
}

// Against the Vespa of `just start`

// Each test writes its own document, as tests run in parallel
const PROBE: &str = "nespra-update-probe";
const MISSING_PROBE: &str = "nespra-update-missing-probe";

fn probe(name: &str) -> DocumentId {
    id(&format!("id:tutorial:doc::{name}"))
}

fn local() -> Vespa {
    Vespa::new("http://localhost:8080").unwrap()
}

async fn title(vespa: &Vespa, name: &str) -> Option<Value> {
    let document: Option<Document<Value>> = vespa.get_document(&probe(name)).await.unwrap();
    document.map(|document| document.fields["title"].clone())
}

/// Removes the document written by the test, the client does not remove documents yet.
async fn remove_probe(name: &str) {
    nespra::reqwest::Client::new()
        .delete(format!(
            "http://localhost:8080/document/v1/tutorial/doc/docid/{name}"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
}

fn assign(title: &str) -> Value {
    json!({"title": {"assign": title}})
}

#[ignore]
#[tokio::test]
async fn test_update_in_vespa() {
    let vespa = local();
    let probe = probe(PROBE);
    vespa
        .put_document_with(
            &probe,
            &json!({"id": "nespra-update-probe", "title": "First"}),
            &PutOptions::new(),
        )
        .await
        .unwrap();

    let updated = vespa.update_document(&probe, &assign("Second")).await;
    let after_update = title(&vespa, PROBE).await;
    let not_met = UpdateOptions::new().condition(r#"doc.title == "First""#);
    let not_updated = vespa
        .update_document_with(&probe, &assign("Never"), &not_met)
        .await;
    let document: Option<Document<Value>> = vespa.get_document(&probe).await.unwrap();
    remove_probe(PROBE).await;

    updated.unwrap();
    assert_eq!(after_update, Some(json!("Second")));
    assert!(matches!(
        not_updated,
        Err(DocumentError::ConditionNotMet { .. })
    ));
    // An update keeps the other fields
    assert_eq!(
        document.unwrap().fields,
        json!({"id": "nespra-update-probe", "title": "Second"})
    );
}

#[ignore]
#[tokio::test]
async fn test_update_a_missing_document_in_vespa() {
    let vespa = local();
    let probe = probe(MISSING_PROBE);

    // Vespa reports it as a success, without creating it
    vespa
        .update_document(&probe, &assign("Nothing"))
        .await
        .unwrap();
    assert_eq!(title(&vespa, MISSING_PROBE).await, None);

    // A condition tells it apart
    let any = UpdateOptions::new().condition("true");
    let error = vespa
        .update_document_with(&probe, &assign("Nothing"), &any)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, DocumentError::ConditionNotMet { message }
            if message.contains("Document does not exist")),
        "{error:?}"
    );

    // And create makes it an upsert
    let upsert = UpdateOptions::new().create(true);
    let created = vespa
        .update_document_with(&probe, &assign("Created"), &upsert)
        .await;
    let created_title = title(&vespa, MISSING_PROBE).await;
    remove_probe(MISSING_PROBE).await;
    created.unwrap();
    assert_eq!(created_title, Some(json!("Created")));
}

#[cfg(feature = "request-models")]
mod builder {
    use nespra::document::Update;

    use super::*;

    #[tokio::test]
    async fn test_update_with_the_builder() {
        let mock = Mock::start(vec![Reply::json(200, UPDATED)]).await;
        let vespa = mock.builder().build().unwrap();

        let update = Update::new()
            .assign("title", "Love Me Tender")
            .increment("plays", 1);
        vespa
            .update_document(&id("id:music:song::a"), &update)
            .await
            .unwrap();

        assert_eq!(
            serde_json::from_slice::<Value>(&mock.received()[0].body).unwrap(),
            json!({"fields": operations()})
        );
    }

    const BUILDER_PROBE: &str = "nespra-update-builder-probe";

    #[ignore]
    #[tokio::test]
    async fn test_update_with_the_builder_in_vespa() {
        let vespa = local();
        let upsert = UpdateOptions::new().create(true);
        let update = Update::new()
            .assign("title", "Built")
            .assign("id", BUILDER_PROBE);

        let created = vespa
            .update_document_with(&probe(BUILDER_PROBE), &update, &upsert)
            .await;
        let cleared = vespa
            .update_document(&probe(BUILDER_PROBE), &Update::new().clear("title"))
            .await;
        let document: Option<Document<Value>> =
            vespa.get_document(&probe(BUILDER_PROBE)).await.unwrap();
        remove_probe(BUILDER_PROBE).await;

        created.unwrap();
        cleared.unwrap();
        assert_eq!(document.unwrap().fields, json!({"id": BUILDER_PROBE}));
    }
}
