mod common;

use std::time::Duration;

use common::{Mock, Reply};
use nespra::{
    RetryPolicy, Vespa,
    document::{Document, DocumentId, GetOptions},
    error::DocumentError,
};
use serde::Deserialize;
use serde_json::{Value, json};

const SONG: &str = r#"{
    "pathId": "/document/v1/music/song/docid/a",
    "id": "id:music:song::a",
    "fields": {"title": "Love Me Tender", "year": 1956}
}"#;

fn id(id: &str) -> DocumentId {
    id.parse().unwrap()
}

async fn get(mock: &Mock, document: &str) -> Result<Option<Document<Value>>, DocumentError> {
    let vespa = mock.builder().build().unwrap();
    vespa.get_document(&id(document)).await
}

#[tokio::test]
async fn test_get_a_document() {
    let mock = Mock::start(vec![Reply::json(200, SONG)]).await;

    let document = get(&mock, "id:music:song::a").await.unwrap().unwrap();

    assert_eq!(document.id, id("id:music:song::a"));
    assert_eq!(
        document.fields,
        json!({"title": "Love Me Tender", "year": 1956})
    );
    let request = &mock.received()[0];
    assert!(
        request
            .head
            .starts_with("get /document/v1/music/song/docid/a http/1.1")
    );
    assert!(request.has_header("accept: application/json"));
}

#[tokio::test]
async fn test_get_into_a_struct() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Song {
        title: String,
        year: u16,
    }

    let mock = Mock::start(vec![Reply::json(200, SONG)]).await;
    let vespa = mock.builder().build().unwrap();

    let song: Document<Song> = vespa
        .get_document(&id("id:music:song::a"))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        song.fields,
        Song {
            title: "Love Me Tender".to_string(),
            year: 1956
        }
    );
}

#[tokio::test]
async fn test_get_in_a_group() {
    let mock = Mock::start(vec![Reply::json(200, SONG)]).await;

    let _ = get(&mock, "id:music:song:n=42:a").await;
    let _ = get(&mock, "id:music:song:g=elvis:a/b").await;

    let received = mock.received();
    assert!(
        received[0]
            .head
            .starts_with("get /document/v1/music/song/number/42/a ")
    );
    assert!(
        received[1]
            .head
            .starts_with("get /document/v1/music/song/group/elvis/a%2fb ")
    );
}

#[tokio::test]
async fn test_get_with_options() {
    let mock = Mock::start(vec![Reply::json(200, SONG)]).await;
    let vespa = mock.builder().build().unwrap();

    let options = GetOptions::new()
        .field_set("song:title")
        .cluster("music")
        .timeout(Duration::from_secs(1));
    let _: Option<Document<Value>> = vespa
        .get_document_with(&id("id:music:song::a"), &options)
        .await
        .unwrap();

    let request = &mock.received()[0];
    assert!(
        request.head.starts_with(
            "get /document/v1/music/song/docid/a?fieldset=song%3atitle&cluster=music "
        ),
        "{}",
        request.head
    );
}

#[tokio::test]
async fn test_a_missing_document_is_none() {
    let mock = Mock::start(vec![Reply::json(
        404,
        r#"{"pathId": "/document/v1/music/song/docid/a", "id": "id:music:song::a"}"#,
    )])
    .await;

    assert!(get(&mock, "id:music:song::a").await.unwrap().is_none());
}

#[tokio::test]
async fn test_a_not_found_with_a_message_is_an_error() {
    // Vespa answers an unknown document type with 404 and the reason
    let mock = Mock::start(vec![Reply::json(
        404,
        r#"{"pathId": "/document/v1/music/nope/docid/a", "id": "id:music:nope::a",
            "message": "Unknown bucket space mapping for document type 'nope'"}"#,
    )])
    .await;

    let error = get(&mock, "id:music:nope::a").await.unwrap_err();

    assert!(
        matches!(&error, DocumentError::Vespa { status, message }
            if *status == 404 && message.contains("Unknown bucket space")),
        "{error:?}"
    );
}

#[tokio::test]
async fn test_vespa_errors() {
    let mock = Mock::start(vec![Reply::json(
        400,
        r#"{"pathId": "/document/v1/music/song/docid/a",
            "message": "Your Vespa deployment has no content cluster 'nope'"}"#,
    )])
    .await;

    let error = get(&mock, "id:music:song::a").await.unwrap_err();

    assert_eq!(
        error.to_string(),
        "Vespa failed with 400 Bad Request: Your Vespa deployment has no content cluster 'nope'"
    );
}

#[tokio::test]
async fn test_unexpected_responses() {
    for reply in [Reply::new(404, "Not found"), Reply::json(502, "{}")] {
        let mock = Mock::start(vec![reply]).await;
        let error = get(&mock, "id:music:song::a").await.unwrap_err();
        assert!(matches!(error, DocumentError::Status { .. }), "{error:?}");
    }
}

#[tokio::test]
async fn test_an_invalid_document_is_a_codec_error() {
    let mock = Mock::start(vec![Reply::json(200, r#"{"id": "id:music:song::a"}"#)]).await;
    let error = get(&mock, "id:music:song::a").await.unwrap_err();
    assert!(matches!(error, DocumentError::Codec(_)), "{error:?}");
}

#[tokio::test]
async fn test_transient_failures_are_retried() {
    let overloaded = Reply::json(429, r#"{"message": "Rejecting execution due to overload"}"#);
    let mock = Mock::start(vec![
        overloaded,
        Reply::new(503, ""),
        Reply::json(200, SONG),
    ])
    .await;
    let vespa = mock
        .builder()
        .retry(RetryPolicy::new(3).initial_backoff(Duration::from_millis(5)))
        .build()
        .unwrap();

    let document: Option<Document<Value>> =
        vespa.get_document(&id("id:music:song::a")).await.unwrap();

    assert!(document.is_some());
    assert_eq!(mock.count(), 3);
}

#[tokio::test]
async fn test_the_base_url_can_have_a_path() {
    let mock = Mock::start(vec![Reply::json(200, SONG)]).await;
    let vespa = Vespa::builder(format!("{}/vespa/", mock.url))
        .http_version(nespra::HttpVersion::Http1)
        .build()
        .unwrap();

    let _: Option<Document<Value>> = vespa.get_document(&id("id:music:song::a")).await.unwrap();

    assert!(
        mock.received()[0]
            .head
            .starts_with("get /vespa/document/v1/music/song/docid/a ")
    );
}

// Against the Vespa of `just start`, fed with `just feed`

fn local() -> Vespa {
    Vespa::new("http://localhost:8080").unwrap()
}

#[ignore]
#[tokio::test]
async fn test_get_from_vespa() {
    let options = GetOptions::new().field_set("doc:title");
    let document: Document<Value> = local()
        .get_document_with(&id("id:tutorial:doc::MED-10"), &options)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(document.id, id("id:tutorial:doc::MED-10"));
    assert!(document.fields["title"].is_string());
    assert!(document.fields.get("body").is_none());
}

#[ignore]
#[tokio::test]
async fn test_get_missing_from_vespa() {
    let vespa = local();
    let missing = vespa
        .get_document::<Value>(&id("id:tutorial:doc::missing"))
        .await;
    assert!(missing.unwrap().is_none());

    let unknown_type = vespa
        .get_document::<Value>(&id("id:tutorial:nope::a"))
        .await;
    assert!(matches!(
        unknown_type,
        Err(DocumentError::Vespa { status, .. }) if status == 404
    ));
}
