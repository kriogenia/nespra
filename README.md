# nespra

[![CI](https://github.com/kriogenia/nespra/actions/workflows/ci.yml/badge.svg)](https://github.com/kriogenia/nespra/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/nespra.svg)](https://crates.io/crates/nespra)
[![Docs.rs](https://img.shields.io/docsrs/nespra)](https://docs.rs/nespra)
[![License](https://img.shields.io/crates/l/nespra.svg)](#license)

Unofficial async Rust client for [Vespa](https://vespa.ai), the open-source search and big data serving engine. It supports the search API, with responses in CBOR (default) or JSON, and the document API to read, write and visit documents.

> **Disclaimer:** nespra is an independent community project. It is not affiliated with, endorsed by, or sponsored by Vespa.ai. Vespa and related names are the property of their respective owners.

## Usage

```rust
use nespra::{Vespa, search::Response};
use serde_json::{Value, json};

let vespa = Vespa::new("http://localhost:8080")?;
let response: Response<Value> = vespa
    .search(&json!({
        "yql": "select title, body from doc where userQuery()",
        "query": "Is statin use connected to breast cancer?",
    }))
    .await?;
```

### Documents

```rust
use futures::TryStreamExt;
use nespra::document::{DocumentId, Update, VisitOptions};

let id: DocumentId = "id:tutorial:doc::nespra".parse()?;
vespa.put_document(&id, &json!({"title": "nespra"})).await?;

// Partial updates, with a condition or as upserts through the options
let update = Update::new().assign("body", "An async client for Vespa");
vespa.update_document(&id, &update).await?;

let document = vespa.get_document::<Value>(&id).await?; // None if it does not exist
vespa.remove_document(&id).await?;

// Visit all the documents of a type, a page or a document at a time
let mut documents = vespa
    .document_visitor::<Value>("tutorial", "doc", VisitOptions::new().selection("doc.title"))
    .documents();
while let Some(document) = documents.try_next().await? {
    println!("{}", document.id);
}
```

## Operational APIs

The [`nespra_admin`](crates/admin) crate covers the operational APIs of Vespa, like the health of the nodes. Use it on its own or enable the `admin` feature to get it as `nespra::admin`. Both clients accept the same `reqwest::Client`, so they can share connections and TLS configuration.

## Python

The [`pynespra`](crates/pynespra) crate packages the client as a Python library, published to PyPI as `pynespra` and imported as `nespra`. See its [README](crates/pynespra/README.md).

## lazyvespa

[`lazyvespa`](crates/lazyvespa) is a terminal UI built on these crates to query and operate Vespa, self-hosted or on Vespa Cloud: run queries and browse their hits, keep a history and saved queries, switch between targets and watch their health. Run `just try` to start a local Vespa with sample documents and open lazyvespa on it. See its [README](crates/lazyvespa/README.md).

## Releasing

Releases are automated with [release-plz](https://release-plz.dev):

1. Merge PRs into `main` using [Conventional Commit](https://www.conventionalcommits.org) titles (`feat:`, `fix:`, `perf:`...). The title of a squash-merged PR becomes the commit message, and CI enforces its format.
2. After commits land on `main`, release-plz opens or updates a release PR that bumps the versions of the changed crates (`nespra`, `nespra_admin` and `lazyvespa`) and updates their `CHANGELOG.md`. When a crate depends on another one released in the same PR, like `lazyvespa` on `nespra`, the version it requires is updated too and they are published in order.
3. Review and merge that PR. release-plz then tags the commit, creates the GitHub release and publishes the crate to crates.io.

The commit types drive the version bump: `feat` is a minor bump (also below 1.0, set with `features_always_increment_minor` in `release-plz.toml`), `fix` and other changes are a patch bump, and a `!` after the type or a `BREAKING CHANGE:` footer is a major bump (minor while below 1.0).

## Python package

The Python package is released separately, release-plz ignores it:

1. Bump the `version` in `crates/pynespra/Cargo.toml` (and make sure it depends on a published `nespra` version) and merge it into `main`.
2. Tag the merge commit and push the tag: `git tag pynespra-v0.1.0 && git push origin pynespra-v0.1.0`.
3. The [Release pynespra](.github/workflows/pynespra-release.yml) workflow builds the wheels (Linux, macOS and Windows) and the source distribution, smoke-tests the wheels, publishes them to PyPI with trusted publishing and creates the GitHub release.

Before the first release, create the `pypi` and `testpypi` environments in the repository settings and add a pending trusted publisher on PyPI and TestPyPI (owner `kriogenia`, repository `nespra`, workflow `pynespra-release.yml`, environment `pypi`/`testpypi`). Running the workflow manually builds everything and publishes to TestPyPI.

Run `just ci` to execute the same quality checks as CI locally.

## Git hooks

The repository uses [prek](https://prek.j178.dev) (compatible with pre-commit) for its git hooks. Install it with `uv tool install prek` or `cargo install prek`, then run `just hooks` once. On commit they fix whitespace and run `cargo fmt` and `ruff`, and check the commit message follows the Conventional Commits format. On push they run `cargo clippy`, `cargo test` and `mypy`. Run them on everything with `prek run --all-files`.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/kriogenia/nespra/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/kriogenia/nespra/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
