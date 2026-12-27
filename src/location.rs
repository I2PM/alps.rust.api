//! Where a model is stored: the trait [`ModelLocation`], and files. (Servers: `http.rs`.)

use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::document::file_uri;
use crate::error::{Error, Result};
use crate::internal::{iri_repair, parsers, sha256};
use crate::issues::RdfFormat;

/// Where a model is stored: the place [`PassDocument::open_at`](crate::PassDocument::open_at) reads it from and
/// [`PassDocument::save_back`](crate::PassDocument::save_back) writes it back to. A program that uses locations does
/// not depend on the kind of storage; [`location_of`] chooses it from a text, for example from a configuration file.
///
/// The library brings files ([`FileLocation`]) and, with the cargo feature `http`, models on a server
/// (`HttpLocation`). Other storages, such as a database, are added by implementing this trait: methods that read and
/// write a whole model as bytes, with a revision that tells whether it has changed.
/// An `Arc` of a location is a location too, so a program can keep a handle to its own.
///
/// ```
/// use std::sync::Mutex;
/// use alps_api::{Error, ModelLocation, RdfFormat, Result, StoredModel};
///
/// /// A model in memory, with a counter as its revision.
/// struct Memory(Mutex<(Vec<u8>, u32)>);
///
/// impl ModelLocation for Memory {
///     fn name(&self) -> String {
///         "memory".to_string()
///     }
///     fn format(&self) -> Result<RdfFormat> {
///         Ok(RdfFormat::JsonLd)
///     }
///     fn read(&self) -> Result<StoredModel> {
///         let stored = self.0.lock().unwrap();
///         Ok(StoredModel::new(
///             stored.0.clone(),
///             RdfFormat::JsonLd,
///             "http://example.org/m",
///             stored.1.to_string(),
///         ))
///     }
///     fn write(&self, content: &[u8], expected_revision: Option<&str>) -> Result<String> {
///         let mut stored = self.0.lock().unwrap();
///         if expected_revision.is_some_and(|expected| expected != stored.1.to_string()) {
///             return Err(Error::ConcurrentChange { location: self.name() });
///         }
///         *stored = (content.to_vec(), stored.1 + 1);
///         Ok(stored.1.to_string())
///     }
/// }
/// ```
///
/// The library never locks the document's content while it calls these methods, so other threads can read and edit
/// the document meanwhile. Saves of one document wait for each other, though: `write` must not save that document.
pub trait ModelLocation: Send + Sync {
    /// A name for messages, such as the file's path.
    fn name(&self) -> String;

    /// The format [`write`](Self::write) gets the model in.
    fn format(&self) -> Result<RdfFormat>;

    /// Reads the stored model. If there is none, a file fails with [`Error::Io`] of the kind
    /// [`NotFound`](std::io::ErrorKind::NotFound); other locations should do the same.
    fn read(&self) -> Result<StoredModel>;

    /// Stores a model, given in [`format`](Self::format), replacing the stored one, and returns the new revision
    /// (never empty: the document refuses that with [`Error::InvalidOperation`]).
    ///
    /// `expected_revision` is the revision the stored model must still have; `None` stores in any case. If the stored
    /// model has another revision or no longer exists, this writes nothing and fails with
    /// [`Error::ConcurrentChange`].
    fn write(&self, content: &[u8], expected_revision: Option<&str>) -> Result<String>;
}

impl<T: ModelLocation + ?Sized> ModelLocation for Arc<T> {
    fn name(&self) -> String {
        (**self).name()
    }

    fn format(&self) -> Result<RdfFormat> {
        (**self).format()
    }

    fn read(&self) -> Result<StoredModel> {
        (**self).read()
    }

    fn write(&self, content: &[u8], expected_revision: Option<&str>) -> Result<String> {
        (**self).write(content, expected_revision)
    }
}

/// A stored model as [`ModelLocation::read`] gives it; own locations create it with [`new`](Self::new).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredModel {
    /// The model's bytes.
    pub content: Vec<u8>,
    /// Their format.
    pub format: RdfFormat,
    /// Resolves relative IRIs in the content.
    pub base_iri: String,
    /// Identifies this stored state: a different state has a different revision. Never empty.
    pub revision: String,
}

impl StoredModel {
    /// The model's bytes, their format, the IRI that resolves relative IRIs in them, and the revision, which
    /// identifies this stored state (never empty).
    pub fn new(
        content: impl Into<Vec<u8>>,
        format: RdfFormat,
        base_iri: impl Into<String>,
        revision: impl Into<String>,
    ) -> Self {
        StoredModel { content: content.into(), format, base_iri: base_iri.into(), revision: revision.into() }
    }
}

/// The location a text names, for example from a configuration file: a file path or a `file:` URI (see
/// [`FileLocation`]), or, with the cargo feature `http`, the `http:` or `https:` address of a model on a server (see
/// `HttpLocation`, also for servers that want a login).
///
/// Fails with [`Error::InvalidArgument`] for a `file:` URI that names no file, and for an `http:` or `https:` address
/// that is not valid, contains a user name or password, or is used without the feature `http`.
pub fn location_of(location: &str) -> Result<Arc<dyn ModelLocation>> {
    let starts_with = |scheme: &str| location.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme));
    if starts_with("http:") || starts_with("https:") {
        #[cfg(feature = "http")]
        return Ok(Arc::new(crate::http::HttpLocation::at(location)?));
        // without the address: it may contain a password
        #[cfg(not(feature = "http"))]
        return Err(Error::InvalidArgument(
            "Models on a server need the cargo feature \"http\" of the crate alps-api".to_string(),
        ));
    }
    let path = if starts_with("file:") {
        path_of_uri(&location["file:".len()..])
            .map_err(|problem| Error::InvalidArgument(format!("Not a usable file URI ({problem}): {location}")))?
    } else {
        PathBuf::from(location)
    };
    Ok(Arc::new(FileLocation::new(path)))
}

/// A model in a file; its revision is the SHA-256 of the file's bytes.
///
/// It is written in the format of its extension, where `.ttl` means [`RdfFormat::CanonicalTurtle`], the form made for
/// git, and read as [`PassDocument::load`](crate::PassDocument::load) does; or it is read and written in the format
/// chosen with [`with_format`](Self::with_format). Saving compares the revision and writes in
/// two steps: a change by another program in the moment between them is not noticed.
///
/// A relative path is resolved when the location is created, so it stays the same file if the program changes its
/// current directory; the name stays as given.
///
/// ```no_run
/// use alps_api::{FileLocation, PassDocument, RdfFormat};
/// # fn main() -> alps_api::Result<()> {
/// let doc = PassDocument::load("order.owl")?;
/// doc.save_as(FileLocation::new("order.ttl"))?; // canonical Turtle
/// doc.save_as(FileLocation::new("order").with_format(RdfFormat::NTriples))?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileLocation {
    /// As given.
    path: PathBuf,
    absolute: PathBuf,
    chosen_format: Option<RdfFormat>,
}

impl FileLocation {
    /// A file, written in the format of its extension.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        // Only an empty path or a missing current directory has no absolute form; reading and writing then fail.
        let absolute = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
        FileLocation { path, absolute, chosen_format: None }
    }

    /// In this format, whatever the file's extension: it is read and written in it. (For RDF/XML and JSON-LD, the
    /// content decides between these two when reading.)
    pub fn with_format(mut self, format: RdfFormat) -> Self {
        self.chosen_format = Some(format);
        self
    }

    /// The file's path, as given.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn format_by_name(&self) -> Option<RdfFormat> {
        RdfFormat::from_file_name(&self.path.to_string_lossy())
    }
}

impl ModelLocation for FileLocation {
    fn name(&self) -> String {
        self.path.display().to_string()
    }

    fn format(&self) -> Result<RdfFormat> {
        match self.chosen_format.or_else(|| self.format_by_name()) {
            Some(RdfFormat::Turtle) if self.chosen_format.is_none() => Ok(RdfFormat::CanonicalTurtle),
            Some(format) => Ok(format),
            None => Err(Error::InvalidArgument(format!("Cannot tell the format from the file name: {self}"))),
        }
    }

    fn read(&self) -> Result<StoredModel> {
        let content = std::fs::read(&self.absolute)?;
        // A chosen format is the file's format, whatever its name; only RDF/XML and JSON-LD are told apart by content.
        let format = match self.chosen_format {
            Some(chosen) if !matches!(chosen, RdfFormat::RdfXml | RdfFormat::JsonLd) => Some(chosen),
            chosen => parsers::detect_format(&iri_repair::decode(&content), chosen.or_else(|| self.format_by_name())),
        };
        let format = format.ok_or_else(|| Error::unreadable(format!("Unknown RDF format: {self}")))?;
        let base_iri = file_uri(&self.absolute);
        let revision = sha256::hex_of_bytes(&content);
        Ok(StoredModel { content, format, base_iri, revision })
    }

    fn write(&self, content: &[u8], expected_revision: Option<&str>) -> Result<String> {
        if let Some(expected) = expected_revision {
            let current = match std::fs::read(&self.absolute) {
                Ok(stored) => Some(sha256::hex_of_bytes(&stored)),
                Err(e) if e.kind() == ErrorKind::NotFound => None, // deleted
                Err(e) => return Err(e.into()),
            };
            if current.as_deref() != Some(expected) {
                return Err(Error::ConcurrentChange { location: self.name() });
            }
        }
        std::fs::write(&self.absolute, content)?;
        Ok(sha256::hex_of_bytes(content))
    }
}

/// The file's path, as given.
impl fmt::Display for FileLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.display().fmt(f)
    }
}

/// The path of a `file:` URI, given without its scheme, as Java's `Path.of(URI)` reads it; else what is wrong.
fn path_of_uri(rest: &str) -> std::result::Result<PathBuf, &'static str> {
    if rest.contains('?') || rest.contains('#') {
        return Err("it has a query or a fragment");
    }
    if rest.contains(|c: char| c.is_whitespace() || c.is_control() || "\"<>[\\]^`{|}".contains(c)) {
        return Err("it has a character that must be percent-encoded");
    }
    let (authority, path) = match rest.strip_prefix("//") {
        Some(r) => r.split_at(r.find('/').unwrap_or(r.len())),
        None => ("", rest),
    };
    if !path.starts_with('/') {
        return Err("it has no absolute path");
    }
    let path = percent_decoded(path)?;
    if !cfg!(windows) {
        return if authority.is_empty() { Ok(PathBuf::from(path)) } else { Err("it names a host") };
    }
    if !authority.is_empty() {
        return Ok(PathBuf::from(format!("//{authority}{path}").replace('/', "\\"))); // a network share
    }
    // "/C:/x" is C:\x
    let path = if path.as_bytes().get(2) == Some(&b':') { &path[1..] } else { &path };
    Ok(PathBuf::from(path.replace('/', "\\")))
}

fn percent_decoded(text: &str) -> std::result::Result<String, &'static str> {
    const PROBLEM: &str = "it has an invalid percent-encoding";
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let mut digit = || bytes.next().and_then(|d| (d as char).to_digit(16)).ok_or(PROBLEM);
        let decoded = (digit()? * 16 + digit()?) as u8;
        if decoded == 0 {
            return Err(PROBLEM);
        }
        out.push(decoded);
    }
    String::from_utf8(out).map_err(|_| PROBLEM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_file_uris() {
        let name = |uri: &str| location_of(uri).map(|l| l.name()).map_err(|e| e.to_string());
        if cfg!(windows) {
            assert_eq!(name("file:///C:/a%20b/%C3%A4.ttl").unwrap(), "C:\\a b\\ä.ttl");
            assert_eq!(name("FILE:/C:/x.ttl").unwrap(), "C:\\x.ttl");
            assert_eq!(name("file://server/share/x.ttl").unwrap(), "\\\\server\\share\\x.ttl");
        } else {
            assert_eq!(name("file:///a%20b/%C3%A4.ttl").unwrap(), "/a b/ä.ttl");
            assert_eq!(name("FILE:/x.ttl").unwrap(), "/x.ttl");
            assert!(name("file://server/x.ttl").is_err());
        }
        for bad in ["file:x.ttl", "file:", "file:///x%2", "file:///x%zz", "file:///x%00", "file:///a b", "file:///x#y"]
        {
            assert!(name(bad).is_err(), "{bad}");
        }
        assert_eq!(name("files/x.ttl").unwrap(), "files/x.ttl");
        for server in ["https://example.org/m", "HTTP://example.org/m"] {
            if cfg!(feature = "http") {
                assert_eq!(name(server).unwrap(), server);
            } else {
                assert!(name(server).unwrap_err().contains("feature \"http\""), "{server}");
            }
        }
        // never taken as a file name, never shown
        for refused in ["https://user:geheim@example.org/m", "Https:/user:geheim@example.org/m", "http:geheim@x"] {
            let message = name(refused).unwrap_err();
            assert!(!message.contains("geheim"), "{message}");
        }
    }
}
