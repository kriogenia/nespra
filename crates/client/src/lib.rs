//! Unofficial async client for [Vespa](https://vespa.ai).
//!
//! This is an independent community project, not affiliated with or endorsed by Vespa.ai.
//!
//! The [`Vespa`] client covers the [`search`] API and the [`document`] API to read, write
//! and visit documents.
//!
//! # Features
//!
//! - `request-models` (default): helper models to build search requests and document
//!   updates.
//! - `gzip` (default): asks Vespa for gzip compressed responses and decompresses them.
//! - `admin`: re-exports [`nespra_admin`](https://docs.rs/nespra_admin) as `nespra::admin`, the
//!   client of the operational APIs (health, application status...).
#![cfg_attr(docsrs, feature(doc_cfg))]

use std::{str::FromStr, time::Duration};

use http::{HeaderMap, HeaderName, HeaderValue, header::AUTHORIZATION};
use reqwest::{Client, ClientBuilder, Identity, Url};

use crate::error::{BuildError, ParseError};

pub mod document;
pub mod error;
mod format;
mod retry;
pub mod search;

pub use format::Format;
pub use retry::RetryPolicy;

/// The HTTP client library used by nespra. Re-exported so the `Client`, `Identity` and
/// other types accepted by the builders are always the ones of the version nespra uses.
pub use reqwest;

/// Client of the operational APIs of Vespa, see [`nespra_admin`](https://docs.rs/nespra_admin).
#[cfg(feature = "admin")]
#[cfg_attr(docsrs, doc(cfg(feature = "admin")))]
pub use nespra_admin as admin;

/// Default time to establish a connection.
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default time for a whole request, from connecting to reading the full response.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Client to run requests to Vespa
#[derive(Debug, Clone)]
pub struct Vespa {
    client: Client,
    url: Url,
    search_url: String,
    format: Format,
    retry: RetryPolicy,
}

impl Vespa {
    /// Creates a client with the default configuration.
    ///
    /// # Errors
    ///
    /// Fails if the URL is not a valid `http` or `https` URL.
    pub fn new(url: impl Into<String>) -> Result<Self, BuildError> {
        Vespa::builder(url).build()
    }

    /// Creates a client that sends the requests with the provided HTTP client, which
    /// keeps its own configuration (timeouts, identity, headers, HTTP version...).
    ///
    /// # Errors
    ///
    /// Fails if the URL is not a valid `http` or `https` URL.
    pub fn with_client(url: impl Into<String>, client: Client) -> Result<Self, BuildError> {
        let (url, search_url) = urls(url.into())?;
        Ok(Vespa {
            client,
            url,
            search_url,
            format: Format::default(),
            retry: RetryPolicy::default(),
        })
    }

    /// Provides a builder to create a tailored client.
    pub fn builder(url: impl Into<String>) -> VespaBuilder {
        VespaBuilder::new(url)
    }
}

/// Validates the base URL and returns it parsed, with the URL of the search endpoint.
fn urls(url: String) -> Result<(Url, String), BuildError> {
    let invalid = |reason: &str| BuildError::InvalidUrl {
        url: url.clone(),
        reason: reason.to_string(),
    };
    let parsed = Url::parse(&url).map_err(|e| invalid(&e.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(invalid("the scheme must be http or https"));
    }
    if parsed.host_str().is_none() {
        return Err(invalid("the URL has no host"));
    }
    let search_url = format!("{}/search/", url.trim_end_matches('/'));
    Ok((parsed, search_url))
}

/// Builder of [`Vespa`] clients. The errors of its methods are reported by [`build`](Self::build).
#[derive(Debug)]
pub struct VespaBuilder {
    url: String,
    error: Option<BuildError>,
    client: ClientBuilder,
    format: Format,
    headers: HeaderMap,
    user_agent: HeaderValue,
    connect_timeout: Duration,
    timeout: Duration,
    retry: RetryPolicy,
}

impl VespaBuilder {
    /// Creates a new builder for a client pointing to the specified URL, same as
    /// [`Vespa::builder`].
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            error: None,
            client: Client::builder(),
            format: Format::default(),
            headers: HeaderMap::new(),
            user_agent: HeaderValue::from_static(concat!("nespra/", env!("CARGO_PKG_VERSION"))),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            timeout: DEFAULT_TIMEOUT,
            retry: RetryPolicy::default(),
        }
    }

    /// Keeps the first error to report it when building.
    fn record(&mut self, error: impl Into<BuildError>) {
        self.error.get_or_insert(error.into());
    }

    /// Sets the identity using a custom [`reqwest::Identity`].
    pub fn identity(mut self, identity: Identity) -> Self {
        self.client = self.client.identity(identity);
        self
    }

    /// Sets the mTLS identity from PEM encoded certificate and private key, for example
    /// when they are read from environment variables instead of files.
    pub fn client_pem(mut self, cert: &[u8], key: &[u8]) -> Self {
        let mut pem = Vec::with_capacity(cert.len() + key.len() + 1);
        pem.extend_from_slice(cert);
        if !cert.ends_with(b"\n") {
            pem.push(b'\n');
        }
        pem.extend_from_slice(key);
        match Identity::from_pem(&pem) {
            Ok(identity) => self.client = self.client.identity(identity),
            Err(e) => self.record(BuildError::Identity(e)),
        }
        self
    }

    /// Authenticates every request with a bearer token, such as a Vespa Cloud data plane
    /// token. The header is marked as sensitive so it is left out of debug output.
    pub fn bearer_token(mut self, token: &str) -> Self {
        match HeaderValue::from_str(&format!("Bearer {token}")) {
            Ok(mut value) => {
                value.set_sensitive(true);
                self.headers.insert(AUTHORIZATION, value);
            }
            Err(e) => self.record(e),
        }
        self
    }

    /// Adds a header sent with every request, replacing any previous value for that name.
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.insert(name, value);
        self
    }

    /// Adds the headers sent with every request, replacing any previous value for the same names.
    pub fn default_headers(mut self, headers: HeaderMap) -> Self {
        self.headers.extend(headers);
        self
    }

    /// Sets the `User-Agent` of the requests, `nespra/<version>` by default.
    pub fn user_agent(mut self, user_agent: HeaderValue) -> Self {
        self.user_agent = user_agent;
        self
    }

    /// Sets the time allowed to establish a connection, 10 seconds by default.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Sets the time allowed for a whole request, from connecting to reading the full
    /// response, 30 seconds by default. It can be overridden per request with
    /// the extended functions like [`Vespa::search_with`].
    ///
    /// This is independent of the `timeout` parameter of the search request, which is
    /// the time Vespa spends on the query. Keep this one above it.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets how failed searches are retried, up to 3 attempts by default. Use
    /// [`RetryPolicy::none`] to disable it. It can be overridden per request with
    /// [`Vespa::search_with`].
    pub fn retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Specifies the format request with the `Accept` header. It defaults to
    /// `application/cbor` as it is faster, but `application/json` is also supported.
    pub fn format(mut self, format: Format) -> Self {
        self.format = format;
        self
    }

    /// Sets the HTTP version, HTTP/2 by default.
    pub fn http_version(mut self, http_version: HttpVersion) -> Self {
        self.client = match http_version {
            HttpVersion::Http1 => self.client.http1_only(),
            HttpVersion::Http2 if self.url.starts_with("http://") => {
                self.client.http2_prior_knowledge()
            }
            HttpVersion::Http2 => self.client,
        };
        self
    }

    /// Builds the client.
    ///
    /// # Errors
    ///
    /// Fails with the first error found in the configuration, such as an invalid URL,
    /// token or identity.
    pub fn build(self) -> Result<Vespa, BuildError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let (url, search_url) = urls(self.url)?;

        let client = self
            .client
            .user_agent(self.user_agent)
            .default_headers(self.headers)
            .connect_timeout(self.connect_timeout)
            .timeout(self.timeout)
            .build()
            .map_err(BuildError::Client)?;

        Ok(Vespa {
            client,
            url,
            search_url,
            format: self.format,
            retry: self.retry,
        })
    }
}

/// HTTP version used to talk with Vespa.
///
/// HTTP/2 is the default. Plain `http://` URLs use it with prior knowledge, as there is no
/// negotiation without TLS, so a server or proxy that only speaks HTTP/1.1 requires
/// [`HttpVersion::Http1`]. On `https://` URLs the version is negotiated with ALPN and
/// falls back to HTTP/1.1 on its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HttpVersion {
    /// HTTP/2, with prior knowledge on plain `http://` URLs and ALPN on `https://`.
    #[default]
    Http2,
    /// HTTP/1.1 only.
    Http1,
}

impl FromStr for HttpVersion {
    type Err = ParseError;

    /// Parses `1.1` or `2`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "HTTP/1.1" => Ok(HttpVersion::Http1),
            "HTTP/2" => Ok(HttpVersion::Http2),
            _ => Err(ParseError::new("HTTP version", s, "HTTP/1.1, HTTP/2")),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_http_version_from_str() {
        assert_eq!("HTTP/1.1".parse(), Ok(HttpVersion::Http1));
        assert_eq!("HTTP/2".parse(), Ok(HttpVersion::Http2));
        assert!("HTTP/3".parse::<HttpVersion>().is_err());
        assert!("".parse::<HttpVersion>().is_err());
    }
}
