//! The library's error type.

use std::fmt;

use crate::issues::LoadIssue;
use crate::validation::ValidationReport;

/// What can go wrong when loading, editing or saving a document.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The file or text is not a readable RDF document (wrong format, malformed XML or JSON, ...).
    Unreadable {
        /// What is wrong, as in the other PASS libraries (e.g. `Not a readable TURTLE document: x.ttl: ...`).
        message: String,
    },
    /// In strict mode ([`IriHandling::Strict`](crate::IriHandling::Strict)): the document has invalid IRIs. Like
    /// [`Error::Unreadable`], the document was not loaded.
    InvalidIris {
        /// The invalid IRIs, as [`LoadIssueKind::IriInvalid`](crate::LoadIssueKind::IriInvalid) issues.
        issues: Vec<LoadIssue>,
    },
    /// The document cannot be written in the format, where the reference cannot write it either: in RDF/XML, a
    /// property whose IRI cannot be split into a namespace and an XML name (such as `http://example.org/props/9`,
    /// or `urn:x-props:limit-5`, whose namespace `urn:x-props:` is no IRI Jena accepts), or with a character XML 1.0
    /// does not allow in an IRI or a literal. Also: the document's blank nodes do not form trees, or it has a language
    /// tag Turtle cannot write, so it has no [canonical form](crate::RdfFormat::CanonicalTurtle) and no
    /// [content hash](crate::PassDocument::content_hash). Nothing was written.
    Unwritable {
        /// What is wrong, as in the other PASS libraries (`Could not write the document as RDF_XML: ...`; for the
        /// content hash `Cannot write canonical Turtle: ...`).
        message: String,
    },
    /// Reading or writing a file, or a model on a server, failed. The kind
    /// [`NotFound`](std::io::ErrorKind::NotFound) means that there is no file or model at that place.
    Io(std::io::Error),
    /// The operation is not possible in the model's current state (an element that already exists, a state that
    /// belongs to no behavior, a transition kind that carries no message, ...).
    InvalidOperation(String),
    /// An argument is not acceptable (an element of another document, a kind that cannot be created, a file name
    /// without a known format, ...).
    InvalidArgument(String),
    /// A read-only graph (a copy of a document's inferred graph) was to be changed.
    ReadOnly,
    /// Saving was refused: validation before saving found errors, and the document's
    /// [`ValidationOptions`](crate::ValidationOptions) reject saving with errors. Nothing was written.
    ValidationFailed {
        /// The report of the validation before saving.
        report: ValidationReport,
    },
    /// The stored model was changed (or deleted) by someone else since the document was opened or last saved, so
    /// [`PassDocument::save_back`](crate::PassDocument::save_back) wrote nothing.
    /// [`PassDocument::merge_with_stored`](crate::PassDocument::merge_with_stored) combines both versions;
    /// [`PassDocument::save_as`](crate::PassDocument::save_as) overwrites the stored one or saves elsewhere.
    ConcurrentChange {
        /// The name of the location.
        location: String,
    },
}

impl Error {
    /// Whether the document could not be read as RDF: [`Error::Unreadable`] or [`Error::InvalidIris`].
    pub fn is_unreadable(&self) -> bool {
        matches!(self, Error::Unreadable { .. } | Error::InvalidIris { .. })
    }

    pub(crate) fn unreadable(message: impl Into<String>) -> Self {
        Error::Unreadable { message: message.into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unreadable { message } | Error::Unwritable { message } => f.write_str(message),
            Error::InvalidIris { issues } => {
                f.write_str("Invalid IRIs (strict mode):")?;
                for issue in issues {
                    write!(f, "\n{}", issue.message())?;
                }
                Ok(())
            }
            Error::Io(e) => write!(f, "{e}"),
            Error::InvalidOperation(m) | Error::InvalidArgument(m) => f.write_str(m),
            Error::ReadOnly => f.write_str("This graph is read only"),
            Error::ValidationFailed { report } => {
                write!(f, "Not saved: validation found {} error(s)\n{report}", report.errors().len())
            }
            Error::ConcurrentChange { location } => {
                write!(f, "Not saved: {location} was changed by someone else since it was opened or last saved")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// The library's result type.
pub type Result<T> = std::result::Result<T, Error>;
