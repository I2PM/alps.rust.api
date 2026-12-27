//! What loading finds, and the formats and options of loading and saving.

use std::fmt;
use std::sync::Arc;

use crate::validation::ValidationOptions;

/// RDF serializations the library reads and writes. Later versions may add formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RdfFormat {
    /// RDF/XML, the format of OWL files written by Protégé and the PASS tools (.owl, .rdf, .xml).
    RdfXml,
    /// Turtle (.ttl).
    Turtle,
    /// N-Triples (.nt).
    NTriples,
    /// JSON-LD (.jsonld, .json); Protégé can also write it into .owl files.
    JsonLd,
    /// Turtle in the canonical form shared by all PASS libraries: one statement per line, sorted, with fixed prefixes
    /// and blank node names computed from their content, so that every library writes the same text for the same
    /// model and git can diff and merge it line by line. Reading it is reading Turtle. Saving
    /// to a path never selects it by the extension; name it ([`SaveOptions::format`],
    /// [`PassDocument::save_in`](crate::PassDocument::save_in)). A [`FileLocation`](crate::FileLocation) writes `.ttl`
    /// files in it.
    ///
    /// The blank nodes must form trees (each is the object of at most one statement, and none can reach itself), as
    /// the blank nodes of OWL restrictions, data ranges and lists do, and language tags must be ones Turtle can write
    /// (`[a-zA-Z]+(-[a-zA-Z0-9]+)*`; not `en_US`, which RDF/XML can hold); other documents cannot be written in this
    /// form ([`Error::Unwritable`](crate::Error::Unwritable)).
    CanonicalTurtle,
}

impl RdfFormat {
    /// Guesses the format from a file name's extension alone (`None` if unknown). Loading also looks at the content.
    pub fn from_file_name(name: &str) -> Option<RdfFormat> {
        let n = name.to_lowercase();
        if n.ends_with(".owl") || n.ends_with(".rdf") || n.ends_with(".xml") {
            Some(RdfFormat::RdfXml)
        } else if n.ends_with(".ttl") {
            Some(RdfFormat::Turtle)
        } else if n.ends_with(".nt") {
            Some(RdfFormat::NTriples)
        } else if n.ends_with(".jsonld") || n.ends_with(".json") {
            Some(RdfFormat::JsonLd)
        } else {
            None
        }
    }

    /// The name the other PASS libraries use (`RDF_XML`, `TURTLE`, `N_TRIPLES`, `JSON_LD`, `CANONICAL_TURTLE`).
    pub fn constant_name(self) -> &'static str {
        match self {
            RdfFormat::RdfXml => "RDF_XML",
            RdfFormat::Turtle => "TURTLE",
            RdfFormat::NTriples => "N_TRIPLES",
            RdfFormat::JsonLd => "JSON_LD",
            RdfFormat::CanonicalTurtle => "CANONICAL_TURTLE",
        }
    }
}

/// What to do with IRIs that are not valid, such as `...#[Test]_Model` or `.../SID 18`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IriHandling {
    /// Percent-encode the characters that make an IRI invalid (' ' becomes %20, '\[' becomes %5B, ...). Valid IRIs
    /// are never changed, and the same invalid IRI is always repaired the same way. Each repair is reported.
    #[default]
    Repair,
    /// Refuse to load a document with invalid IRIs; the error lists all of them with their line numbers.
    Strict,
}

/// Which directions of a link are written, for links whose property has an inverse in the ontologies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Links {
    /// Both directions: for `t hasSourceState s` the file also gets `s hasOutgoingTransition t`, and so on for every
    /// owl:inverseOf pair (including inverses of super-properties). Tools that do not apply the ontology then find
    /// every link from either end.
    #[default]
    BothDirections,
    /// Exactly the statements the document holds: a loaded file saved unchanged is written back unchanged.
    AsStated,
}

/// What kind of issue a [`LoadIssue`] is. Later versions may add kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoadIssueKind {
    /// An invalid IRI was replaced by a valid, percent-encoded one.
    IriRepaired,
    /// An invalid IRI was found (reported in strict mode, where nothing is repaired).
    IriInvalid,
    /// A literal does not match its datatype, e.g. `"P1DT"^^xsd:dayTimeDuration`. It is kept unchanged.
    LiteralInvalid,
}

impl LoadIssueKind {
    /// The name the other PASS libraries use (`IRI_REPAIRED`, `IRI_INVALID`, `LITERAL_INVALID`).
    pub fn constant_name(self) -> &'static str {
        match self {
            LoadIssueKind::IriRepaired => "IRI_REPAIRED",
            LoadIssueKind::IriInvalid => "IRI_INVALID",
            LoadIssueKind::LiteralInvalid => "LITERAL_INVALID",
        }
    }
}

/// Something found while loading a document. Created by the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadIssue {
    kind: LoadIssueKind,
    line: usize,
    original: String,
    replacement: String,
    occurrences: usize,
    detail: String,
}

impl LoadIssue {
    pub(crate) fn new(
        kind: LoadIssueKind,
        line: usize,
        original: String,
        replacement: String,
        occurrences: usize,
        detail: String,
    ) -> Self {
        LoadIssue { kind, line, original, replacement, occurrences, detail }
    }

    /// What kind of issue this is.
    pub fn kind(&self) -> LoadIssueKind {
        self.kind
    }

    /// The line of the first occurrence in the source (1-based), or 0 if unknown.
    pub fn line(&self) -> usize {
        self.line
    }

    /// The text as it was in the source: the IRI, or the literal's lexical form.
    pub fn original(&self) -> &str {
        &self.original
    }

    /// For [`LoadIssueKind::IriRepaired`] the IRI used instead, for [`LoadIssueKind::IriInvalid`] the IRI a repair
    /// would produce; empty for literals.
    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    /// How many times the same issue occurred in the source.
    pub fn occurrences(&self) -> usize {
        self.occurrences
    }

    /// Where the issue is, e.g. the datatype, property and element of an invalid literal; may be empty.
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// A one-line description for logs and user messages (the same text as in Java, Python, TypeScript and C#).
    pub fn message(&self) -> String {
        let place = if self.line > 0 { format!("line {}: ", self.line) } else { String::new() };
        let times = if self.occurrences > 1 { format!(" ({} occurrences)", self.occurrences) } else { String::new() };
        match self.kind {
            LoadIssueKind::IriRepaired => {
                format!("{place}invalid IRI <{}> repaired to <{}>{times}", self.original, self.replacement)
            }
            LoadIssueKind::IriInvalid => format!("{place}invalid IRI <{}>{times}", self.original),
            LoadIssueKind::LiteralInvalid => {
                let about = if self.detail.is_empty() { String::new() } else { format!(" {}", self.detail) };
                format!("{place}invalid value \"{}\"{about}{times}", self.original)
            }
        }
    }
}

/// `KIND: message`, with the kind's constant name (e.g. `IRI_REPAIRED`).
impl fmt::Display for LoadIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.constant_name(), self.message())
    }
}

/// A function told about every load issue as it is found.
pub type IssueListener = Arc<dyn Fn(&LoadIssue) + Send + Sync>;

/// Options for loading a document from a file.
///
/// ```
/// use alps_api::{IriHandling, LoadOptions};
/// let options = LoadOptions::new().iri_handling(IriHandling::Strict).on_issue(|i| eprintln!("{i}"));
/// # let _ = options;
/// ```
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct LoadOptions {
    /// What to do with invalid IRIs; default [`IriHandling::Repair`].
    pub iri_handling: IriHandling,
    /// Told about every load issue as it is found.
    pub on_issue: Option<IssueListener>,
    /// The document's validation options (`None`: [`ValidationOptions::defaults`]); with
    /// [`ValidationOptions::validate_on_load`] the document is validated right after loading and the report goes to
    /// [`ValidationOptions::on_report`].
    pub validation: Option<ValidationOptions>,
}

impl LoadOptions {
    /// The default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// With this handling of invalid IRIs.
    pub fn iri_handling(mut self, handling: IriHandling) -> Self {
        self.iri_handling = handling;
        self
    }

    /// With a function told about every load issue.
    pub fn on_issue(mut self, listener: impl Fn(&LoadIssue) + Send + Sync + 'static) -> Self {
        self.on_issue = Some(Arc::new(listener));
        self
    }

    /// With these validation options for the document (see [`ValidationOptions::validate_on_load`]).
    pub fn validation(mut self, options: ValidationOptions) -> Self {
        self.validation = Some(options);
        self
    }
}

impl fmt::Debug for LoadOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadOptions")
            .field("iri_handling", &self.iri_handling)
            .field("on_issue", &self.on_issue.is_some())
            .field("validation", &self.validation)
            .finish()
    }
}

/// Options for parsing a document from text or bytes.
///
/// ```
/// use alps_api::{ParseOptions, RdfFormat};
/// let options = ParseOptions::new().format(RdfFormat::Turtle).base_iri("http://example.org/m");
/// # let _ = options;
/// ```
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ParseOptions {
    /// The format; `None` takes it from the content and the name (see
    /// [`PassDocument::parse`](crate::PassDocument::parse)).
    pub format: Option<RdfFormat>,
    /// The IRI relative IRIs are resolved against; default `urn:alps:document`.
    pub base_iri: Option<String>,
    /// The document's name (a file name), for the format and for messages.
    pub name: Option<String>,
    /// What to do with invalid IRIs; default [`IriHandling::Repair`].
    pub iri_handling: IriHandling,
    /// Told about every load issue as it is found.
    pub on_issue: Option<IssueListener>,
    /// The document's validation options (`None`: [`ValidationOptions::defaults`]); with
    /// [`ValidationOptions::validate_on_load`] the document is validated right after loading and the report goes to
    /// [`ValidationOptions::on_report`].
    pub validation: Option<ValidationOptions>,
}

impl ParseOptions {
    /// The default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// With a format (instead of detecting it).
    pub fn format(mut self, format: RdfFormat) -> Self {
        self.format = Some(format);
        self
    }

    /// With the IRI that relative IRIs are resolved against.
    pub fn base_iri(mut self, iri: impl Into<String>) -> Self {
        self.base_iri = Some(iri.into());
        self
    }

    /// With the document's name (a file name), for the format and for messages.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// With this handling of invalid IRIs.
    pub fn iri_handling(mut self, handling: IriHandling) -> Self {
        self.iri_handling = handling;
        self
    }

    /// With a function told about every load issue.
    pub fn on_issue(mut self, listener: impl Fn(&LoadIssue) + Send + Sync + 'static) -> Self {
        self.on_issue = Some(Arc::new(listener));
        self
    }

    /// With these validation options for the document (see [`ValidationOptions::validate_on_load`]).
    pub fn validation(mut self, options: ValidationOptions) -> Self {
        self.validation = Some(options);
        self
    }
}

impl fmt::Debug for ParseOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParseOptions")
            .field("format", &self.format)
            .field("base_iri", &self.base_iri)
            .field("name", &self.name)
            .field("iri_handling", &self.iri_handling)
            .field("on_issue", &self.on_issue.is_some())
            .field("validation", &self.validation)
            .finish()
    }
}

/// Options for saving a document.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct SaveOptions {
    /// The format; `None` takes it from the file name's extension.
    pub format: Option<RdfFormat>,
    /// Which directions of links are written; default [`Links::BothDirections`].
    pub links: Links,
}

impl SaveOptions {
    /// The default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// In this format (instead of the one the file name suggests).
    pub fn format(mut self, format: RdfFormat) -> Self {
        self.format = Some(format);
        self
    }

    /// Writing links in these directions.
    pub fn links(mut self, links: Links) -> Self {
        self.links = links;
        self
    }
}
