//! Models on a server: [`HttpLocation`] and [`Credentials`] (cargo feature `http`).

use std::borrow::Cow;
use std::fmt;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ureq::http::header::{
    ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, ETAG, HeaderMap, HeaderValue, IF_MATCH,
    LOCATION,
};
use ureq::http::{Method, Request, StatusCode};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::document::PassDocument;
use crate::error::{Error, Result};
use crate::graph::PassGraph;
use crate::internal::{canonical, iri_repair, parsers, sha256};
use crate::issues::{ParseOptions, RdfFormat};
use crate::location::{ModelLocation, StoredModel};
use crate::term::{RdfTerm, XSD_STRING};

const ACCEPTED: &str = "text/turtle, application/n-triples;q=0.9, application/rdf+xml;q=0.8, \
                        application/ld+json;q=0.7, */*;q=0.1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 5;
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

// ---------------------------------------------------------------- credentials

/// How a program identifies itself to a server: [`Login`], or an implementation of its own.
///
/// The library asks for the credentials once per operation (a read, or a write with its checks), so an own
/// implementation can fetch them from a key store, ask the user, or renew a token. A closure will do. They are never
/// stored in a model or shown in messages.
///
/// ```no_run
/// use alps_api::{HttpLocation, LoadOptions, PassDocument};
/// # fn token_from_key_store() -> alps_api::Result<String> { Ok(String::new()) }
/// # fn main() -> alps_api::Result<()> {
/// let order = HttpLocation::at("https://example.org/models/order.ttl")?
///     .with_credentials(|| Ok(Some(format!("Bearer {}", token_from_key_store()?))));
/// let doc = PassDocument::open_at(order, &LoadOptions::default())?;
/// # Ok(())
/// # }
/// ```
pub trait Credentials: Send + Sync {
    /// The value of the `Authorization` header, or `None` to send none.
    fn authorization(&self) -> Result<Option<String>>;
}

impl<F: Fn() -> Result<Option<String>> + Send + Sync> Credentials for F {
    fn authorization(&self) -> Result<Option<String>> {
        self()
    }
}

/// Fixed [`Credentials`]: a user name and password, or a token. `Debug` does not show them.
#[derive(Clone)]
pub struct Login {
    scheme: &'static str,
    secret: String,
}

impl Login {
    /// A user name and a password (HTTP basic authentication). Fails with [`Error::InvalidArgument`] for a user name
    /// with a colon.
    pub fn basic(user: &str, password: &str) -> Result<Login> {
        if user.contains(':') {
            return Err(Error::InvalidArgument("A user name cannot contain a colon".to_string()));
        }
        Ok(Login { scheme: "Basic", secret: base64(format!("{user}:{password}").as_bytes()) })
    }

    /// A token, for example from a single sign-on (HTTP bearer authentication).
    pub fn bearer(token: &str) -> Login {
        Login { scheme: "Bearer", secret: token.to_string() }
    }
}

impl Credentials for Login {
    fn authorization(&self) -> Result<Option<String>> {
        Ok(Some(format!("{} {}", self.scheme, self.secret)))
    }
}

/// The kind of login, without its secret.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Login({} ...)", self.scheme)
    }
}

fn base64(data: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bits = (0..3).fold(0u32, |bits, i| bits << 8 | u32::from(*chunk.get(i).unwrap_or(&0)));
        for i in 0..4 {
            let digit = DIGITS[(bits >> (18 - 6 * i) & 63) as usize] as char;
            out.push(if i <= chunk.len() { digit } else { '=' });
        }
    }
    out
}

// ---------------------------------------------------------------- the location

/// A model on a server, read with HTTP GET and written with HTTP PUT (cargo feature `http`). This is
///
/// - a named graph of a triple store that speaks the SPARQL 1.1 Graph Store Protocol, such as Apache Jena Fuseki or
///   Oxigraph: `https://server/dataset/data?graph=<the graph's IRI, percent-encoded>` (see [`graph`](Self::graph)), or
/// - any address at which a server offers a model file; saving needs a server that accepts PUT there.
///
/// **Changes of others.** The revision is the model's [content hash](PassDocument::content_hash), so it does not matter
/// in which order or format the server sends the statements. Before writing, the location reads the stored model again
/// and compares. If the server sends an `ETag`, the write is bound to exactly that state with `If-Match`; otherwise a
/// change in the moment between checking and writing goes unnoticed. (Fuseki 6.4 and Oxigraph 0.5 send none.) After
/// writing, it reads the model back, because some triple stores rewrite values, such as `"007"` to `"7"`: that does not
/// count as a change by someone else.
///
/// **Credentials** are sent over HTTPS, and over plain HTTP only to this computer or after
/// [`allow_plain_http`](Self::allow_plain_http). With credentials, redirects are not followed, so they never reach
/// another address. The HTTP client, `ureq`, logs whole requests at the `log` level Trace, credentials included: leave
/// that level off for it.
///
/// **Connections.** Certificates are checked against the operating system's store. A proxy is taken from the usual
/// environment variables (`HTTPS_PROXY`, `NO_PROXY`, ...), but never used for an address on this computer. A server has
/// 20 seconds to accept a connection and 60 seconds to answer a request.
///
/// ```no_run
/// use alps_api::{HttpLocation, LoadOptions, Login, PassDocument};
/// # fn main() -> alps_api::Result<()> {
/// # let (user, password) = ("", "");
/// let order = HttpLocation::graph("https://example.org/dataset/data", "http://example.org/order")?
///     .with_credentials(Login::basic(user, password)?);
/// let doc = PassDocument::open_at(order, &LoadOptions::default())?;
/// // ... edit ...
/// doc.save_back()?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct HttpLocation {
    address: Address,
    credentials: Option<Arc<dyn Credentials>>,
    chosen_format: Option<RdfFormat>,
    plain_http_allowed: bool,
}

impl HttpLocation {
    /// The model at an `http:` or `https:` address.
    ///
    /// Fails with [`Error::InvalidArgument`] if it is not a valid address, or contains a user name or password (use
    /// [`with_credentials`](Self::with_credentials) instead).
    pub fn at(address: &str) -> Result<HttpLocation> {
        let address = Address::parse(address)?;
        Ok(HttpLocation { address, credentials: None, chosen_format: None, plain_http_allowed: false })
    }

    /// A named graph of a triple store.
    ///
    /// `graph_store` is the address of the store's Graph Store Protocol service, for example
    /// `https://server/dataset/data` (Fuseki) or `https://server/store` (Oxigraph); `graph_iri` is the graph's IRI,
    /// usually the model's. Fails as [`at`](Self::at).
    pub fn graph(graph_store: &str, graph_iri: &str) -> Result<HttpLocation> {
        let store = Address::parse(graph_store)?;
        let separator = if store.query.is_none() { '?' } else { '&' };
        // as the other PASS libraries write it, so that the same graph has the same name everywhere
        let encoded =
            percent_encoded(graph_iri, |b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'*' | b'_'));
        Self::at(&format!("{graph_store}{separator}graph={encoded}"))
    }

    /// This location with credentials: a [`Login`], a closure, or an own implementation of [`Credentials`].
    pub fn with_credentials(mut self, credentials: impl Credentials + 'static) -> Self {
        self.credentials = Some(Arc::new(credentials));
        self
    }

    /// This location, writing the given format. Without it, an address that ends in a file name with a known extension
    /// is written in that format; everything else, such as a graph, in [`RdfFormat::CanonicalTurtle`].
    pub fn with_format(mut self, format: RdfFormat) -> Self {
        self.chosen_format = Some(format);
        self
    }

    /// This location, sending credentials over plain HTTP too. Anyone on the way can then read them.
    pub fn allow_plain_http(mut self) -> Self {
        self.plain_http_allowed = true;
        self
    }

    /// The format to write: the chosen one, that of the address's file name, else canonical Turtle.
    fn format_to_write(&self) -> RdfFormat {
        self.chosen_format.unwrap_or_else(|| match self.address.format_by_name() {
            None | Some(RdfFormat::Turtle) => RdfFormat::CanonicalTurtle,
            Some(format) => format,
        })
    }

    /// For one operation: asks for the credentials.
    fn session(&self) -> Result<Session<'_>> {
        let authorization = match &self.credentials {
            None => None,
            Some(credentials) => {
                if !self.address.https && !self.plain_http_allowed && !self.address.is_this_computer() {
                    return Err(io_error(
                        ErrorKind::PermissionDenied,
                        format!(
                            "Credentials are not sent over plain HTTP to {}: use https, or allow_plain_http()",
                            self.address.host
                        ),
                    ));
                }
                credentials.authorization()?.map(|value| header_of_secret(&value)).transpose()?
            }
        };
        Ok(Session { address: &self.address, authorization, agent: agent(&self.address, true) })
    }
}

impl ModelLocation for HttpLocation {
    fn name(&self) -> String {
        self.address.text.clone()
    }

    fn format(&self) -> Result<RdfFormat> {
        Ok(self.format_to_write())
    }

    fn read(&self) -> Result<StoredModel> {
        Ok(self.session()?.get()?.0)
    }

    fn write(&self, content: &[u8], expected_revision: Option<&str>) -> Result<String> {
        self.session()?.write(content, self.format_to_write(), expected_revision)
    }
}

/// The address.
impl fmt::Display for HttpLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.address.text)
    }
}

/// Without the credentials.
impl fmt::Debug for HttpLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpLocation")
            .field("address", &self.address.text)
            .field("format", &self.format_to_write())
            .field("has_credentials", &self.credentials.is_some())
            .field("plain_http_allowed", &self.plain_http_allowed)
            .finish()
    }
}

// ---------------------------------------------------------------- reading and writing

/// One read, or one write with its checks: the credentials are asked for once, and the connection is kept in between.
struct Session<'a> {
    address: &'a Address,
    authorization: Option<HeaderValue>,
    agent: ureq::Agent,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Session<'_> {
    /// The stored model and its strong `ETag`.
    fn get(&self) -> Result<(StoredModel, Option<HeaderValue>)> {
        let answer = self.get_following_redirects()?;
        if matches!(answer.status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return Err(io_error(
                ErrorKind::NotFound,
                format!("There is no model at this address: {}", self.address.text),
            ));
        }
        if answer.status != StatusCode::OK {
            return Err(self.failure("read", &answer));
        }
        let content_type = answer.header(CONTENT_TYPE);
        let format = format_of(content_type.as_deref().unwrap_or(""), self.address, &answer.body).ok_or_else(|| {
            io_error(
                ErrorKind::InvalidData,
                format!(
                    "The server did not send a model from {} (content type {})",
                    self.address.text,
                    content_type.as_deref().unwrap_or("missing")
                ),
            )
        })?;
        // Only a strong ETag identifies the exact state (RFC 9110, If-Match).
        let etag = answer.headers.get(ETAG).filter(|e| e.as_bytes().starts_with(b"\"")).cloned();
        let revision = self.revision(&answer.body, format);
        Ok((StoredModel { content: answer.body, format, base_iri: self.address.base_iri(), revision }, etag))
    }

    fn write(&self, content: &[u8], format: RdfFormat, expected_revision: Option<&str>) -> Result<String> {
        let concurrent_change = || Error::ConcurrentChange { location: self.address.text.clone() };
        let written = self.revision(content, format); // first: nothing may fail once the model is stored
        let mut etag = None;
        if let Some(expected) = expected_revision {
            let (current, current_etag) = match self.get() {
                Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound => return Err(concurrent_change()), // deleted
                other => other?,
            };
            if current.revision != expected {
                return Err(concurrent_change());
            }
            etag = current_etag;
        }
        let mut headers = vec![(CONTENT_TYPE, HeaderValue::from_static(media_type(format)))];
        headers.extend(etag.map(|etag| (IF_MATCH, etag)));
        let answer = self.send(Method::PUT, self.address, headers, Some(content), TIMEOUT)?;
        if answer.status == StatusCode::PRECONDITION_FAILED && expected_revision.is_some() {
            return Err(concurrent_change());
        }
        if !answer.status.is_success() {
            return Err(self.failure("save", &answer));
        }
        Ok(self.revision_after_writing(content, format, written))
    }

    /// Triple stores may rewrite values: Oxigraph and Fuseki's database turn `"007"` into `"7"`, Oxigraph also
    /// `"PT0H30M"` into `"PT30M"`. So the stored model is read back: if it differs from the written one in nothing but
    /// such values, its revision counts. With any other difference someone else was faster; the revision of the written
    /// model then makes the next save notice it.
    fn revision_after_writing(&self, content: &[u8], format: RdfFormat, written: String) -> String {
        let now = match self.get() {
            Ok((now, _)) if now.revision != written => now,
            // The model is stored; that it cannot be read back must not look like a failed save.
            _ => return written,
        };
        let stored_values = hash_without_values(&now.content, now.format, &now.base_iri);
        let written_values = hash_without_values(content, format, &self.address.base_iri());
        match (stored_values, written_values) {
            (Ok(a), Ok(b)) if a == b => now.revision,
            _ => written,
        }
    }

    /// The content hash; the hash of the bytes for a model that has none (see [`PassDocument::content_hash`]), and for
    /// one that cannot be read: reading it then reports why.
    fn revision(&self, content: &[u8], format: RdfFormat) -> String {
        let options = ParseOptions::new().format(format).base_iri(self.address.base_iri()).name(&self.address.text);
        PassDocument::parse_quietly(content, &options)
            .and_then(|doc| doc.content_hash())
            .unwrap_or_else(|_| format!("bytes:{}", sha256::hex_of_bytes(content)))
    }

    /// Follows redirects only without credentials, and never from https to http; an answer that points further is
    /// returned as it is.
    fn get_following_redirects(&self) -> Result<Answer> {
        let deadline = Instant::now() + TIMEOUT;
        let mut target = Cow::Borrowed(self.address);
        let mut redirects = 0;
        loop {
            let headers = vec![
                (ACCEPT, HeaderValue::from_static(ACCEPTED)),
                // a compressed answer can have an ETag of its own, with which If-Match would fail
                (ACCEPT_ENCODING, HeaderValue::from_static("identity")),
                (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            ];
            let left = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            let answer = self.send(Method::GET, &target, headers, None, left)?;
            if self.authorization.is_some() || redirects == MAX_REDIRECTS || !is_redirect(answer.status) {
                return Ok(answer);
            }
            let next = answer.header(LOCATION).and_then(|location| target.resolve(&location));
            match next {
                Some(next) if next.https || !target.https => target = Cow::Owned(next),
                _ => return Ok(answer),
            }
            redirects += 1;
        }
    }

    fn send(
        &self,
        method: Method,
        to: &Address,
        headers: Vec<(ureq::http::HeaderName, HeaderValue)>,
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<Answer> {
        let no_answer = |e: ureq::Error| {
            let (kind, message) = match &e {
                ureq::Error::Timeout(_) => (ErrorKind::TimedOut, e.to_string()),
                // NotFound is for a missing model
                ureq::Error::Io(io) if io.kind() != ErrorKind::NotFound => (io.kind(), io.to_string()),
                _ => (ErrorKind::Other, e.to_string()),
            };
            io_error(kind, format!("No answer from {}: {message}", to.text))
        };
        let send_with = |agent: &ureq::Agent| {
            let mut request = Request::builder().method(&method).uri(to.on_the_wire());
            for (name, value) in &headers {
                request = request.header(name, value);
            }
            if let Some(authorization) = &self.authorization {
                request = request.header(AUTHORIZATION, authorization);
            }
            match body {
                None => run(agent, request.body(()), timeout),
                Some(body) => run(agent, request.body(body), timeout),
            }
        };
        let mut sent = send_with(&self.agent);
        let is_nobody_there = match &sent {
            Err(ureq::Error::Io(e)) => e.kind() == ErrorKind::ConnectionRefused,
            Err(ureq::Error::HostNotFound) => true,
            _ => false,
        };
        if to.has_local_name() && is_nobody_there {
            sent = send_with(&agent(to, false)); // nothing was sent; perhaps the server listens on IPv6 only
        }
        let (parts, body) = sent.map_err(no_answer)?.into_parts();
        let body = body.into_with_config().limit(u64::MAX).read_to_vec().map_err(no_answer)?;
        Ok(Answer { status: parts.status, headers: parts.headers, body })
    }

    fn failure(&self, what: &str, answer: &Answer) -> Error {
        let status = answer.status.as_u16();
        let (kind, reason) = match status {
            401 => (ErrorKind::PermissionDenied, "the server wants a login, or refused the credentials".into()),
            403 => (ErrorKind::PermissionDenied, "the server does not allow it".into()),
            405 | 501 => (ErrorKind::Unsupported, "the server does not support it at this address".into()),
            _ if is_redirect(answer.status) => {
                // an address with an @ may contain a password
                let location = answer.header(LOCATION).filter(|l| !l.contains('@'));
                let location = location.unwrap_or_else(|| "(none given)".to_string());
                (ErrorKind::Other, format!("the server points to another address: {location}"))
            }
            _ => (ErrorKind::Other, "the server answered with an error".to_string()),
        };
        let start = String::from_utf8_lossy(&answer.body[..answer.body.len().min(300)]);
        let words = start.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty());
        let detail = words.collect::<Vec<_>>().join(" ");
        let is_text = !detail.is_empty() && !detail.starts_with('<');
        let detail = if is_text { format!(": {detail}") } else { String::new() };
        io_error(kind, format!("Could not {what} {}: {reason} (HTTP {status}){detail}", self.address.text))
    }
}

impl Answer {
    fn header(&self, name: ureq::http::HeaderName) -> Option<String> {
        self.headers.get(name).map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
    }
}

fn run<B: ureq::AsSendBody>(
    agent: &ureq::Agent,
    request: ureq::http::Result<Request<B>>,
    timeout: Duration,
) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    agent.run(agent.configure_request(request?).timeout_global(Some(timeout)).build())
}

/// A client without cookies (ureq's feature for them is off), automatic redirects and automatic logins.
///
/// Names of this computer usually have an IPv6 and an IPv4 address. Most servers for tests listen on the latter only, and
/// Windows takes two seconds to notice that nobody answers on the former; so with `ipv4_first` only IPv4 is tried.
fn agent(address: &Address, ipv4_first: bool) -> ureq::Agent {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let mut config = ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(concat!("alps-api/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(CONNECT_TIMEOUT));
    if address.is_this_computer() {
        config = config.proxy(None); // the credentials must not leave this computer
        if ipv4_first && address.has_local_name() {
            config = config.ip_family(ureq::config::IpFamily::Ipv4Only);
        }
    }
    config.build().new_agent()
}

fn is_redirect(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// The header with the credentials; the message for a value that cannot be one does not show it.
fn header_of_secret(value: &str) -> Result<HeaderValue> {
    let mut header = HeaderValue::from_str(value).map_err(|_| {
        Error::InvalidArgument(
            "The credentials contain a character that cannot be sent, such as a line break at the end".to_string(),
        )
    })?;
    header.set_sensitive(true);
    Ok(header)
}

fn io_error(kind: ErrorKind, message: String) -> Error {
    Error::Io(std::io::Error::new(kind, message))
}

/// A hash of a model's statements that ignores how values are written: every literal of an XSD type other than string
/// counts as the same.
fn hash_without_values(content: &[u8], format: RdfFormat, base_iri: &str) -> Result<String> {
    let doc = PassDocument::parse_quietly(content, &ParseOptions::new().format(format).base_iri(base_iri))?;
    let value = RdfTerm::literal("", Some("urn:value"));
    let triples = doc.raw_graph().triples().into_iter().map(|mut t| {
        if t.object.is_literal() && t.object.datatype().starts_with(XSD) && t.object.datatype() != XSD_STRING {
            t.object = value.clone();
        }
        t
    });
    let text = canonical::write(&PassGraph::from_triples(triples), &[]);
    text.map(|text| sha256::hex(&text)).map_err(|message| Error::Unwritable { message })
}

/// By content type; servers of plain files often send a general one, then by name and content as for a file.
fn format_of(content_type: &str, address: &Address, content: &[u8]) -> Option<RdfFormat> {
    let media_type = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match media_type.as_str() {
        "text/turtle" | "application/x-turtle" | "application/turtle" => Some(RdfFormat::Turtle),
        "application/n-triples" => Some(RdfFormat::NTriples),
        "application/rdf+xml" => Some(RdfFormat::RdfXml),
        "application/ld+json" => Some(RdfFormat::JsonLd),
        "text/html" | "application/xhtml+xml" => None, // a login or error page, not a model
        _ => parsers::detect_format(&iri_repair::decode(content), address.format_by_name()),
    }
}

fn media_type(format: RdfFormat) -> &'static str {
    match format {
        RdfFormat::RdfXml => "application/rdf+xml",
        RdfFormat::Turtle | RdfFormat::CanonicalTurtle => "text/turtle; charset=utf-8",
        RdfFormat::NTriples => "application/n-triples",
        RdfFormat::JsonLd => "application/ld+json",
    }
}

// ---------------------------------------------------------------- addresses

/// A checked `http:` or `https:` address without user info and fragment.
#[derive(Clone)]
struct Address {
    /// As given.
    text: String,
    https: bool,
    /// In lower case, an IPv6 address with its brackets.
    host: String,
    /// Where the path starts in the text.
    path_start: usize,
    /// Where the query starts, after its `?`.
    query: Option<usize>,
}

impl Address {
    fn parse(text: &str) -> Result<Address> {
        let error = |message: &str| Err(Error::InvalidArgument(message.to_string()));
        // Without the address: it may contain a password.
        const INVALID: &str = "Not a valid http(s) address (are special characters percent-encoded?)";
        if text.contains(|c: char| c.is_whitespace() || c.is_control() || "\"<>\\^`{|}".contains(c))
            || !has_valid_escapes(text)
        {
            return error(INVALID);
        }
        let (scheme, rest) = text.split_once(':').unwrap_or(("", text));
        let authority = rest.strip_prefix("//").unwrap_or("");
        let authority = &authority[..authority.find(['/', '?', '#']).unwrap_or(authority.len())];
        if authority.contains('@') {
            return error("An address must not contain a user name or password; use credentials");
        }
        let https = scheme.eq_ignore_ascii_case("https");
        let path_start = scheme.len() + "://".len() + authority.len();
        let host = host_of(authority);
        let (Some(host), true, false) = (host, https || scheme.eq_ignore_ascii_case("http"), text.contains('#')) else {
            if text.contains('@') {
                return error(INVALID);
            }
            return error(&format!("Not a valid http(s) address of a model: {text}"));
        };
        let query = text.find('?').map(|at| at + 1);
        if text[path_start..query.unwrap_or(text.len())].contains(['[', ']']) {
            return error(INVALID);
        }
        Ok(Address { text: text.to_string(), https, host: host.to_ascii_lowercase(), path_start, query })
    }

    fn path(&self) -> &str {
        &self.text[self.path_start..self.query.map_or(self.text.len(), |q| q - 1)]
    }

    fn has_local_name(&self) -> bool {
        self.host == "localhost" || self.host.ends_with(".localhost")
    }

    /// Whether the host is this computer, by its name or literal address; names are not looked up.
    fn is_this_computer(&self) -> bool {
        self.has_local_name() || self.host == "[::1]" || self.host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
    }

    /// The address as it is sent: characters beyond ASCII are percent-encoded.
    fn on_the_wire(&self) -> String {
        percent_encoded(&self.text, |b| b.is_ascii())
    }

    /// The graph a Graph Store Protocol address names.
    fn graph(&self) -> Option<String> {
        let query = &self.text[self.query?..];
        let graph = query.split('&').find_map(|part| part.strip_prefix("graph="))?;
        Some(percent_decoded(&graph.replace('+', " ")))
    }

    /// The base IRI of a stored model: its graph's IRI, else its address.
    fn base_iri(&self) -> String {
        match self.graph() {
            Some(graph) if is_iri(&graph) => graph,
            _ => self.text[..self.query.map_or(self.text.len(), |q| q - 1)].to_string(),
        }
    }

    fn format_by_name(&self) -> Option<RdfFormat> {
        let path = percent_decoded(self.path());
        let name = path.rsplit('/').next().filter(|name| !name.is_empty())?;
        if self.graph().is_some() { None } else { RdfFormat::from_file_name(name) }
    }

    /// The address a `Location` header names, seen from this one (RFC 3986, section 5).
    fn resolve(&self, location: &str) -> Option<Address> {
        let location = location.split('#').next().unwrap_or("");
        let scheme_end = location.find(':').filter(|&at| !location[..at].contains(['/', '?']));
        let origin = &self.text[..self.path_start];
        let absolute = if scheme_end.is_some() {
            location.to_string()
        } else if location.starts_with("//") {
            format!("{}:{location}", if self.https { "https" } else { "http" })
        } else if location.is_empty() || location.starts_with('?') {
            format!("{origin}{}{location}", self.path())
        } else {
            let (path, query) = location.split_at(location.find('?').unwrap_or(location.len()));
            let folder = self.path().rfind('/').map_or("/", |at| &self.path()[..=at]);
            let path = if path.starts_with('/') { path.to_string() } else { format!("{folder}{path}") };
            format!("{origin}{}{query}", without_dot_segments(&path))
        };
        Address::parse(&absolute).ok()
    }
}

/// The host of an authority without user info, if both the host and the port are valid.
fn host_of(authority: &str) -> Option<&str> {
    let port_at = authority.rfind(':').filter(|&at| !authority[at..].contains(']'));
    let (host, port) = authority.split_at(port_at.unwrap_or(authority.len()));
    if !port.is_empty() && !(port[1..].bytes().all(|b| b.is_ascii_digit()) && port[1..].parse::<u16>().is_ok()) {
        return None;
    }
    if let Some(ip) = host.strip_prefix('[') {
        return ip.strip_suffix(']')?.parse::<Ipv6Addr>().is_ok().then_some(host);
    }
    let labels = host.strip_suffix('.').unwrap_or(host);
    let is_label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let last = labels.rsplit('.').next().unwrap_or("");
    let is_name = labels.split('.').all(is_label) && last.starts_with(|c: char| c.is_ascii_alphabetic());
    (is_name || host.parse::<Ipv4Addr>().is_ok()).then_some(host)
}

fn without_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    for (i, &segment) in segments.iter().enumerate() {
        match segment {
            "." | ".." => {
                if segment == ".." {
                    out.pop();
                }
                if i + 1 == segments.len() {
                    out.push("");
                }
            }
            _ => out.push(segment),
        }
    }
    format!("/{}", out.join("/"))
}

/// `[A-Za-z][A-Za-z0-9+.-]*:` and no character that is never allowed in an IRI
fn is_iri(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once(':') else { return false };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
        && !text.contains(|c: char| c.is_ascii_whitespace() || c.is_ascii_control() || "<>\"{}|\\^`".contains(c))
}

fn has_valid_escapes(text: &str) -> bool {
    text.split('%').skip(1).all(|s| s.len() >= 2 && s.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit))
}

fn percent_encoded(text: &str, keep: impl Fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if keep(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes valid percent-encoding; bytes that are not UTF-8 become U+FFFD.
fn percent_decoded(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        let mut digit = || bytes.next().and_then(|d| (d as char).to_digit(16)).unwrap_or(0);
        out.push(if b == b'%' { (digit() * 16 + digit()) as u8 } else { b });
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_base64() {
        for (text, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")] {
            assert_eq!(base64(text.as_bytes()), encoded);
        }
        assert_eq!(base64(&[0xFB, 0xFF, 0xBF]), "+/+/");
    }

    #[test]
    fn checks_addresses() {
        for good in [
            "https://example.org",
            "HTTPS://Example.org:8443/a%20b/ä.ttl?x=[1]&y",
            "http://127.0.0.1/m",
            "http://[::1]:80/m",
            "http://a-b.example.org./m?q=a@b",
        ] {
            assert_eq!(Address::parse(good).expect(good).text, good);
        }
        for bad in [
            "",
            "example.org/m",
            "https:/example.org/m",
            "https://example.org:/m",
            "https://example.org:99999/m",
            "https://example.org:+80/m",
            "https://exa_mple.org/m",
            "https://-a.org/m",
            "https://a..org/m",
            "https://1.2.3/m",
            "https://[::1/m",
            "https://[x]/m",
            "https://example.org/%2",
            "https://example.org/%zz",
            "https://example.org/%ää",
            "https://example.org/a[1]",
            "https://ä.org/m",
        ] {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
        for secret in [
            "https://user:geheim@example.org/m",
            "https:user:geheim@example.org/m",
            "https:/user:geheim@example.org/m",
            "https://user:pa/geheim@example.org/m",
            "https://user:pa#geheim@example.org/m",
            "https://user:pa?geheim@example.org/m",
            "https:///user:geheim@example.org/m",
            "https://user:geheim@example.org/ m",
            "https://example.org#user:geheim@example.org/m",
            "ftp://user:geheim@example.org/m",
        ] {
            let message = Address::parse(secret).err().expect(secret).to_string();
            assert!(!message.contains("geheim"), "{message}");
        }
    }

    #[test]
    fn knows_this_computer() {
        let here = |host: &str| Address::parse(&format!("http://{host}/m")).expect(host).is_this_computer();
        for host in ["localhost", "LocalHost:80", "a.localhost", "127.0.0.1", "127.1.2.3:8080", "[::1]:1"] {
            assert!(here(host), "{host}");
        }
        for host in ["localhost.example.org", "mylocalhost", "128.0.0.1", "[::2]", "example.org"] {
            assert!(!here(host), "{host}");
        }
    }

    #[test]
    fn resolves_redirects() {
        let from = Address::parse("https://example.org/a/b/c.ttl?x=1").unwrap();
        for (location, expected) in [
            ("http://other.org/m", "http://other.org/m"),
            ("//other.org/m#part", "https://other.org/m"),
            ("/m?y=a:b", "https://example.org/m?y=a:b"),
            ("d.ttl", "https://example.org/a/b/d.ttl"),
            ("../d.ttl?y=../2", "https://example.org/a/d.ttl?y=../2"),
            ("../../../d/.", "https://example.org/d/"),
            ("?y=2", "https://example.org/a/b/c.ttl?y=2"),
        ] {
            assert_eq!(from.resolve(location).expect(location).text, expected);
        }
        for bad in ["ftp://example.org/m", "https://user:x@example.org/m", "https://"] {
            assert!(from.resolve(bad).is_none(), "{bad}");
        }
        let short = Address::parse("http://example.org").unwrap();
        assert_eq!(short.resolve("m.ttl").unwrap().text, "http://example.org/m.ttl");
    }

    #[test]
    fn names_graphs_and_bases() {
        let base = |address: &str| Address::parse(address).unwrap().base_iri();
        assert_eq!(base("https://example.org/data?x=1&graph=urn%3Ax%3A1"), "urn:x:1");
        assert_eq!(base("https://example.org/data?graph=a+b"), "https://example.org/data");
        assert_eq!(base("https://example.org/ä.ttl?raw=1"), "https://example.org/ä.ttl");
        assert_eq!(
            Address::parse("https://example.org/ä.ttl").unwrap().on_the_wire(),
            "https://example.org/%C3%A4.ttl"
        );
        let tilde = HttpLocation::graph("https://example.org/data", "http://x/~ä+*").unwrap();
        assert_eq!(tilde.name(), "https://example.org/data?graph=http%3A%2F%2Fx%2F%7E%C3%A4%2B*");
    }

    #[test]
    fn values_do_not_count_for_the_hash_without_values() {
        let hash = |object: &str| {
            let text = format!("<urn:a> <urn:b> {object} .");
            hash_without_values(text.as_bytes(), RdfFormat::Turtle, "urn:base").unwrap()
        };
        let integer = hash("\"007\"^^<http://www.w3.org/2001/XMLSchema#integer>");
        assert_eq!(integer, hash("7"));
        assert_eq!(integer, hash("true"));
        assert_ne!(integer, hash("\"7\""));
        assert_ne!(hash("\"7\""), hash("\"8\""));
        assert_ne!(hash("\"7\"@en"), hash("\"7\"@de"));
    }
}
