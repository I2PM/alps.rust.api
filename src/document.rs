//! A PASS document: loading, reading, editing and saving.

use std::any::Any;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::element::{ElementView, PassElement, ProcessModel};
use crate::error::{Error, Result};
use crate::graph::PassGraph;
use crate::internal::text::{js_trim_start, without_bom};
use crate::internal::{canonical, iri_repair, limits, literal_check, parsers, sha256, validator, writers};
use crate::issues::{IriHandling, Links, LoadIssue, LoadOptions, ParseOptions, RdfFormat, SaveOptions};
use crate::location::{FileLocation, ModelLocation, location_of};
use crate::merge::{self, MergeResult};
use crate::state::{State, any};
use crate::term::{RdfTerm, RdfTriple};
use crate::validation::{ValidationOptions, ValidationReport};
use crate::vocabulary::{alps, standard_pass as sp};

const OWL: &str = "http://www.w3.org/2002/07/owl#";
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const DEFAULT_BASE: &str = "urn:alps:document";

struct Shared {
    base_iri: String,
    load_issues: Vec<LoadIssue>,
    prefixes: Vec<(String, String)>,
    state: Mutex<State>,
    /// The validation options and the last validation. Locked after `state` when both are needed, never before.
    validation: Mutex<Validation>,
    /// Where the document is stored. Locked after `state` when both are needed, never before.
    storage: Mutex<Storage>,
    /// Held during a save to a location, also while the location writes, so that two saves of the document at the same
    /// time do not look like changes by someone else. Taken before all other locks; reading and editing never take it.
    saving: Mutex<()>,
}

#[derive(Default)]
struct Storage {
    origin: Option<Origin>,
    /// The [`revision`](PassDocument::revision) that is stored at the origin; `None` if the document differs from it
    /// from the start.
    stored_revision: Option<u64>,
    /// Whether the document was read with [`IriHandling::Strict`], from a location or not.
    strict_iris: bool,
}

/// The stored state a document started from: where, its revision, and its content as the base of a merge.
#[derive(Clone)]
struct Origin {
    location: Arc<dyn ModelLocation>,
    revision: String,
    content: Arc<[u8]>,
    format: RdfFormat,
    base_iri: String,
}

impl Origin {
    /// Fails if the location gave no revision: the next save could not tell the changes of others then.
    fn new(
        location: Arc<dyn ModelLocation>,
        revision: String,
        content: Vec<u8>,
        format: RdfFormat,
        base_iri: String,
    ) -> Result<Origin> {
        if revision.is_empty() {
            return Err(Error::InvalidOperation(format!("The location gave no revision: {}", location.name())));
        }
        Ok(Origin { location, revision, content: content.into(), format, base_iri })
    }
}

/// The document's validation options, and its last validation with the revision it was made at and its options.
struct Validation {
    options: ValidationOptions,
    last: Option<(ValidationReport, u64, ValidationOptions)>,
}

/// A PASS document: an RDF graph holding process models and their elements.
///
/// The raw graph ([`raw_graph`](Self::raw_graph)) holds exactly the document's statements; the inferred graph
/// ([`graph`](Self::graph)) adds what they entail over the bundled ontologies (class and property hierarchies,
/// inverse properties). Element views read the inferred graph; changes go to the raw graph, and the inferred graph
/// follows them at once.
///
/// A `PassDocument` is a cheap handle: cloning it gives another handle to the same document. Documents are `Send`
/// and `Sync`; every operation locks the document for its duration, so a document can be shared between threads.
///
/// ```no_run
/// use alps_api::{PassDocument, StateKind};
/// # fn main() -> alps_api::Result<()> {
/// let doc = PassDocument::load("order-process.owl")?;
/// for m in doc.process_models() {
///     for s in m.subjects() {
///         println!("{} {:?}", s.label(), s.kind());
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct PassDocument {
    shared: Arc<Shared>,
}

impl PassDocument {
    fn new(
        raw: PassGraph,
        base_iri: String,
        load_issues: Vec<LoadIssue>,
        extra_prefixes: Vec<(String, String)>,
    ) -> Self {
        let mut prefixes = vec![
            ("pass".to_string(), sp::NS.to_string()),
            ("alps".to_string(), alps::NS.to_string()),
            ("owl".to_string(), OWL.to_string()),
        ];
        prefixes.extend(extra_prefixes);
        let state = State::new(raw, base_iri.clone());
        let validation = Mutex::new(Validation { options: ValidationOptions::defaults(), last: None });
        PassDocument {
            shared: Arc::new(Shared {
                base_iri,
                load_issues,
                prefixes,
                state: Mutex::new(state),
                validation,
                storage: Mutex::default(),
                saving: Mutex::default(),
            }),
        }
    }

    /// Locks the document for one operation of the library (never for user code).
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn validation(&self) -> MutexGuard<'_, Validation> {
        self.shared.validation.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn storage(&self) -> MutexGuard<'_, Storage> {
        self.shared.storage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether two handles are of the same document.
    pub fn same_document(&self, other: &PassDocument) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    // ---------------------------------------------------------------- creating and loading

    /// An empty document whose new elements get IRIs `<base>#<id>`. It declares the two ontologies as imports.
    pub fn create(base_iri: &str) -> PassDocument {
        let b = base_iri.strip_suffix('#').unwrap_or(base_iri);
        let mut raw = PassGraph::new();
        let node = RdfTerm::iri(b);
        let ty = RdfTerm::iri(RDF_TYPE);
        raw.add_unchecked(node.clone(), ty, RdfTerm::iri(&format!("{OWL}Ontology")));
        for imported in crate::generated::schema::ONTOLOGY_IRIS {
            raw.add_unchecked(node.clone(), RdfTerm::iri(&format!("{OWL}imports")), RdfTerm::iri(imported));
        }
        PassDocument::new(raw, b.to_string(), Vec::new(), vec![(String::new(), format!("{b}#"))])
    }

    /// Loads a document from a file with the default options. The format is taken from the content and the file
    /// name; relative IRIs are resolved against the file's URL.
    ///
    /// Fails with [`Error::Unreadable`] if the file is not a readable RDF document, and with [`Error::Io`] if it
    /// cannot be read.
    pub fn load(path: impl AsRef<Path>) -> Result<PassDocument> {
        Self::load_with(path, &LoadOptions::default())
    }

    /// Loads a document from a file. See [`load`](Self::load); in strict mode
    /// ([`IriHandling::Strict`]) a document with invalid IRIs fails with [`Error::InvalidIris`].
    pub fn load_with(path: impl AsRef<Path>, options: &LoadOptions) -> Result<PassDocument> {
        let path = path.as_ref();
        let data = std::fs::read(path)?;
        let full = std::path::absolute(path)?;
        let parse = ParseOptions {
            name: Some(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            base_iri: Some(file_uri(&full)),
            format: None,
            iri_handling: options.iri_handling,
            on_issue: options.on_issue.clone(),
            validation: options.validation.clone(),
        };
        Self::parse_any(Some(&data), None, &parse, true)
    }

    /// Opens a model from where it is stored: a file, given as a path or as text, or, as text, a `file:` URI or (with
    /// the cargo feature `http`) the address of a model on a server (see [`location_of`]).
    /// [`save_back`](Self::save_back) writes it back there. Fails as [`load`](Self::load), and with
    /// [`Error::InvalidArgument`] if the text names no supported location.
    pub fn open(location: impl AsRef<Path>) -> Result<PassDocument> {
        let path = location.as_ref();
        let location = match path.to_str() {
            Some(text) => location_of(text)?,
            None => Arc::new(FileLocation::new(path)), // not Unicode: only a file can have such a name
        };
        Self::open_at(location, &LoadOptions::default())
    }

    /// Opens the model stored at a location; [`save_back`](Self::save_back) writes it back there. The options are
    /// those of [`load_with`](Self::load_with).
    pub fn open_at(location: impl ModelLocation + 'static, options: &LoadOptions) -> Result<PassDocument> {
        let location = shared_location(location);
        let stored = location.read()?;
        let parse = ParseOptions {
            name: Some(location.name()),
            base_iri: Some(stored.base_iri.clone()),
            format: Some(stored.format),
            iri_handling: options.iri_handling,
            on_issue: options.on_issue.clone(),
            validation: options.validation.clone(),
        };
        let doc = Self::parse_bytes(&stored.content, &parse)?;
        let origin = Origin::new(location, stored.revision, stored.content, stored.format, stored.base_iri)?;
        let revision = doc.revision();
        {
            let mut storage = doc.storage();
            storage.origin = Some(origin);
            storage.stored_revision = Some(revision);
        }
        Ok(doc)
    }

    /// Parses a document from bytes (RDF/XML in the encoding its XML declaration names, other formats as UTF-8).
    /// See [`parse`](Self::parse).
    pub fn parse_bytes(data: &[u8], options: &ParseOptions) -> Result<PassDocument> {
        Self::parse_any(Some(data), None, options, true)
    }

    /// Parses statements whose issues were logged before, such as a stored state for a comparison: logs nothing.
    pub(crate) fn parse_quietly(data: &[u8], options: &ParseOptions) -> Result<PassDocument> {
        Self::parse_any(Some(data), None, options, false)
    }

    /// Parses a document from text. Without a format, it is taken from the content (and the name, if given): Turtle
    /// and N-Triples by name, RDF/XML and JSON-LD by content, so an .owl file that Protégé saved as JSON-LD is read
    /// correctly. Invalid IRIs are repaired and reported ([`load_issues`](Self::load_issues)), or refused with
    /// [`IriHandling::Strict`].
    ///
    /// Reading opens no address: JSON-LD that refers to an external context (`"@context": "https://..."`) is refused,
    /// and so are documents beyond the limits of the repository's SECURITY.md ([`Error::Unreadable`]).
    pub fn parse(text: &str, options: &ParseOptions) -> Result<PassDocument> {
        Self::parse_any(None, Some(text), options, true)
    }

    fn parse_any(
        data: Option<&[u8]>,
        text_data: Option<&str>,
        options: &ParseOptions,
        logged: bool,
    ) -> Result<PassDocument> {
        let name = options.name.clone().unwrap_or_default();
        let base_iri = options.base_iri.clone().unwrap_or_else(|| DEFAULT_BASE.to_string());
        // as the reference: every format is decoded honoring a byte order mark and an XML declaration's encoding
        let text = match (text_data, data) {
            (Some(t), _) => t.to_string(),
            (None, Some(d)) => iri_repair::decode(d),
            (None, None) => String::new(),
        };
        let format = options.format.or_else(|| parsers::detect_format(&text, RdfFormat::from_file_name(&name)));
        let Some(format) = format else {
            let shown = if name.is_empty() { "(text)" } else { &name };
            return Err(Error::unreadable(format!("Unknown RDF format: {shown}")));
        };
        let format_name = format.constant_name();
        let unreadable = |m: &str| Error::unreadable(format!("Not a readable {format_name} document: {name}: {m}"));
        let repair = options.iri_handling == IriHandling::Repair;
        let text = without_bom(&text);
        // the limits first: nothing below may run out of stack (or memory) for a file made to do harm
        match format {
            RdfFormat::RdfXml => Ok(()), // once its entities are replaced
            RdfFormat::JsonLd => limits::check_json_nesting(text),
            RdfFormat::Turtle | RdfFormat::CanonicalTurtle | RdfFormat::NTriples => limits::check_turtle_nesting(text),
        }
        .map_err(|m| unreadable(&m))?;
        let scan = match format {
            RdfFormat::RdfXml => Some(iri_repair::scan_rdf_xml(text, repair)),
            RdfFormat::JsonLd => Some(iri_repair::scan_json_ld(text, repair)),
            _ => None,
        }
        .transpose()
        .map_err(|m| unreadable(&m))?;
        let (mut source, mut issues) = match scan {
            Some(s) => (s.text, s.issues),
            None => (text.to_string(), Vec::new()),
        };
        if !repair && !issues.is_empty() {
            return Err(Error::InvalidIris { issues });
        }
        if format == RdfFormat::RdfXml {
            source = limits::expand_entities(source).map_err(|m| unreadable(&m))?;
            limits::check_xml_structure(&source).map_err(|m| unreadable(&m))?;
            require_qualified_root(&source, &name)?;
        }
        let parsed = parsers::parse(&source, format, &base_iri).map_err(|m| unreadable(&m))?;
        // as the reference: the lines of invalid literals from the parser, else from the text as it was read
        issues.extend(literal_check::check(&parsed.triples, &parsed.literal_lines, Some(text)));
        let triples = parsed.triples;
        let raw = PassGraph::from_triples(triples);
        if let Some(listener) = &options.on_issue {
            for issue in &issues {
                listener(issue);
            }
        }
        if let Some(first) = issues.first().filter(|_| logged) {
            let shown = if name.is_empty() { "a document" } else { &name };
            log::warn!("Loaded {shown} with {} issue(s); first: {}", issues.len(), first.message());
        }
        let doc_base = declared_base(&raw).unwrap_or(base_iri);
        let doc = PassDocument::new(raw, doc_base, issues, Vec::new());
        doc.storage().strict_iris = !repair;
        if let Some(validation) = &options.validation {
            doc.set_validation_options(validation.clone());
            if validation.validate_on_load() && validation.enabled() {
                let report = doc.validate();
                if let Some(on_report) = validation.on_report() {
                    on_report(&report);
                }
            }
        }
        Ok(doc)
    }

    // ---------------------------------------------------------------- reading

    /// The document's IRI: the first declared owl:Ontology, else the base IRI it was loaded with.
    pub fn base_iri(&self) -> &str {
        &self.shared.base_iri
    }

    /// What loading found (repaired IRIs, invalid literals), in the order of the other libraries.
    pub fn load_issues(&self) -> &[LoadIssue] {
        &self.shared.load_issues
    }

    /// A copy of the document's own statements, without inferences. To change them directly, use
    /// [`add_statement`](Self::add_statement) and [`remove_statement`](Self::remove_statement), or better the
    /// element views.
    pub fn raw_graph(&self) -> PassGraph {
        self.lock().raw().clone()
    }

    /// A read-only copy of the document's statements plus the inferences over the bundled ontologies.
    pub fn graph(&self) -> PassGraph {
        self.lock().inferred().clone().freeze()
    }

    /// The number of the document's own statements.
    pub fn len(&self) -> usize {
        self.lock().raw().len()
    }

    /// Whether the document has no statements at all.
    pub fn is_empty(&self) -> bool {
        self.lock().raw().is_empty()
    }

    /// Whether the document states this statement itself.
    pub fn contains_statement(&self, subject: &RdfTerm, predicate: &RdfTerm, object: &RdfTerm) -> bool {
        self.lock().raw().contains(subject, predicate, object)
    }

    /// Adds a statement directly, not through the element views; `false` if the document has it already. The
    /// inferences and the views follow it.
    pub fn add_statement(&self, subject: &RdfTerm, predicate: &RdfTerm, object: &RdfTerm) -> bool {
        self.lock().add_direct(subject, predicate, object)
    }

    /// Removes a statement directly, not through the element views; `false` if the document does not have it. The
    /// inferences and the views follow it.
    pub fn remove_statement(&self, subject: &RdfTerm, predicate: &RdfTerm, object: &RdfTerm) -> bool {
        self.lock().remove_direct(subject, predicate, object)
    }

    /// All statements, with every link of the hierarchy in both directions.
    pub(crate) fn statements_both_ways(&self) -> Vec<RdfTriple> {
        self.lock().with_inverse_links().triples()
    }

    /// A new document with these statements, like one saved and read again: its base IRI is the ontology's, if they
    /// declare one.
    pub(crate) fn with_statements(&self, statements: impl IntoIterator<Item = RdfTriple>) -> PassDocument {
        let raw = PassGraph::from_triples(statements);
        let base = declared_base(&raw).unwrap_or_else(|| self.base_iri().to_string());
        PassDocument::new(raw, base, Vec::new(), Vec::new())
    }

    /// A number that grows with every change of the document's statements; equal numbers mean an unchanged
    /// document.
    pub fn revision(&self) -> u64 {
        self.lock().raw().version()
    }

    /// The process models of the document, sorted by IRI.
    pub fn process_models(&self) -> Vec<ProcessModel> {
        self.elements_of::<ProcessModel>()
    }

    /// All PASS elements described in this document, sorted by IRI.
    pub fn elements(&self) -> Vec<PassElement> {
        let nodes = self.lock().elements(any);
        nodes.into_iter().map(|n| PassElement::new(self.clone(), n)).collect()
    }

    /// All PASS elements of a kind described in this document, e.g. `doc.elements_of::<Subject>()`, sorted by IRI.
    pub fn elements_of<T: ElementView>(&self) -> Vec<T> {
        let nodes = self.lock().elements(T::accepts);
        nodes.into_iter().map(|n| T::wrap(PassElement::new(self.clone(), n))).collect()
    }

    /// The element with this IRI, if the document has a PASS element there.
    pub fn element(&self, iri: &str) -> Option<PassElement> {
        let node = self.lock().element(iri);
        node.map(|n| PassElement::new(self.clone(), n))
    }

    /// The element whose hasModelComponentID equals the id; with several, the one with the smallest IRI.
    pub fn element_by_id(&self, id: &str) -> Option<PassElement> {
        self.element_by_id_of::<PassElement>(id)
    }

    /// The element of a kind whose hasModelComponentID equals the id, e.g.
    /// `doc.element_by_id_of::<Subject>("Customer")`; if several have it, the one with the smallest IRI. `None` if
    /// no element of that kind has the ID.
    pub fn element_by_id_of<T: ElementView>(&self, id: &str) -> Option<T> {
        let node = self.lock().element_by_id(id, T::accepts);
        node.map(|n| T::wrap(PassElement::new(self.clone(), n)))
    }

    /// The label of any resource, e.g. a class the model defines (rdfs:label, else hasModelComponentLabel).
    pub fn label_of(&self, iri: &str) -> Option<String> {
        self.lock().label_of(iri)
    }

    // ---------------------------------------------------------------- editing

    /// Adds a new, empty process model. New elements get the IRI `<base IRI>#<id>`.
    pub fn create_process_model(&self, id: &str) -> Result<ProcessModel> {
        let node = self.lock().create_process_model(id)?;
        Ok(ProcessModel::wrap(PassElement::new(self.clone(), node)))
    }

    // ---------------------------------------------------------------- validation

    /// Which checks [`validate`](Self::validate) runs, and whether validation runs on load and save.
    pub fn validation_options(&self) -> ValidationOptions {
        self.validation().options.clone()
    }

    /// Sets which checks [`validate`](Self::validate) runs, and whether validation runs on load and save.
    pub fn set_validation_options(&self, options: ValidationOptions) {
        self.validation().options = options;
    }

    /// Checks the document with its [`validation_options`](Self::validation_options) and returns what was found;
    /// never changes it. See [`validate_with`](Self::validate_with).
    pub fn validate(&self) -> ValidationReport {
        let options = self.validation_options();
        self.validate_with(&options)
    }

    /// Checks the document with the given options and returns what was found; never changes it. While the document
    /// is unchanged (see [`revision`](Self::revision)), validating again with options that run the same checks, rules
    /// and minimum severity returns the previous report.
    pub fn validate_with(&self, options: &ValidationOptions) -> ValidationReport {
        let state = self.lock();
        let revision = state.raw().version();
        let reused = {
            let validation = self.validation();
            validation
                .last
                .as_ref()
                .filter(|(_, at, with)| *at == revision && options.same_checks(with))
                .map(|(report, _, _)| report.clone())
        };
        if let Some(report) = reused {
            drop(state);
            log::debug!("Validation reused: the document has not changed since it was validated with these checks");
            return report;
        }
        let started = std::time::Instant::now();
        let report = validator::validate(&state, options);
        self.validation().last = Some((report.clone(), revision, options.clone()));
        drop(state);
        log::debug!(
            "Validated in {} ms: {} error(s), {} warning(s), {} finding(s) in all",
            started.elapsed().as_millis(),
            report.errors().len(),
            report.warnings().len(),
            report.issues().len()
        );
        report
    }

    /// The report of the last validation, if the document has not changed since (see [`revision`](Self::revision));
    /// `None` if it was never validated or has changed. Lets a later step (such as a model check) skip validating
    /// again.
    pub fn current_validation(&self) -> Option<ValidationReport> {
        let state = self.lock();
        let revision = state.raw().version();
        let validation = self.validation();
        validation.last.as_ref().filter(|(_, at, _)| *at == revision).map(|(report, _, _)| report.clone())
    }

    // ---------------------------------------------------------------- saving

    /// The document in a format. [`Links::BothDirections`] writes links in both directions, [`Links::AsStated`]
    /// exactly the document's statements. Fails with [`Error::Unwritable`] where the reference cannot write the
    /// document either: RDF/XML with a property IRI that has no XML name or with a character XML 1.0 does not allow,
    /// and [`RdfFormat::CanonicalTurtle`] for a document whose blank nodes do not form trees or with a language tag
    /// Turtle cannot write (see there); the other formats never fail.
    pub fn serialize(&self, format: RdfFormat, links: Links) -> Result<String> {
        self.serialize_revision(format, links).map(|(text, _)| text)
    }

    /// The document in a format, and the [`revision`](Self::revision) the text holds: another thread may change the
    /// document while the text is written.
    fn serialize_revision(&self, format: RdfFormat, links: Links) -> Result<(String, u64)> {
        let (graph, models, revision) = {
            let state = self.lock();
            let graph = match links {
                Links::BothDirections => state.with_inverse_links(),
                Links::AsStated => state.raw().clone(),
            };
            (graph, process_model_iris(&state), state.raw().version())
        };
        let written = if format == RdfFormat::CanonicalTurtle {
            canonical::write(&graph, &models)
        } else {
            writers::write(&graph, format, &self.shared.prefixes)
        };
        let text = written.map_err(|m| Error::Unwritable {
            message: format!("Could not write the document as {}: {m}", format.constant_name()),
        })?;
        Ok((text, revision))
    }

    /// The content hash: the lowercase hexadecimal SHA-256 of the document in [`RdfFormat::CanonicalTurtle`] with
    /// links in both directions (the default of saving). Equal documents have equal hashes, in every PASS library,
    /// whatever file format and statement order they were loaded from; any change of a statement changes it.
    ///
    /// Fails with [`Error::Unwritable`] if the document has no canonical form: blank nodes that do not form trees,
    /// or a language tag Turtle cannot write (see [`RdfFormat::CanonicalTurtle`]).
    pub fn content_hash(&self) -> Result<String> {
        let (graph, models) = {
            let state = self.lock();
            (state.with_inverse_links(), process_model_iris(&state))
        };
        let text = canonical::write(&graph, &models).map_err(|message| Error::Unwritable { message })?;
        Ok(sha256::hex(&text))
    }

    /// The statements of the canonical form (the default save statements) as canonical terms; for the merge. Fails
    /// as [`content_hash`](Self::content_hash).
    pub(crate) fn canonical_terms(&self) -> Result<Vec<canonical::Terms>> {
        let graph = self.lock().with_inverse_links();
        canonical::terms(&graph).map_err(|message| Error::Unwritable { message })
    }

    /// Saves the document as UTF-8, in the format the file name suggests, with links in both directions. The text
    /// is produced first, so a failure leaves an existing file intact.
    ///
    /// This writes a copy: the document's [`location`](Self::location) stays as it is, and so do its
    /// [unsaved changes](Self::has_unsaved_changes). [`save_back`](Self::save_back) saves an
    /// [opened](Self::open) document where it is stored.
    ///
    /// With the document's [`validation_options`](Self::validation_options), it is validated first and, with
    /// [`ValidationOptions::reject_save_with_errors`], not saved if it has errors ([`Error::ValidationFailed`]).
    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        self.save_with(path, &SaveOptions::default())
    }

    /// Saves the document as UTF-8 in a format, for example [`RdfFormat::CanonicalTurtle`], whatever the file name
    /// suggests, with links in both directions. See [`save`](Self::save) and [`save_with`](Self::save_with).
    pub fn save_in(&self, path: impl AsRef<Path>, format: RdfFormat) -> Result<()> {
        self.save_with(path, &SaveOptions::new().format(format))
    }

    /// Saves the document as UTF-8 with options (format, directions of links). See [`save`](Self::save); fails with
    /// [`Error::ValidationFailed`] if validation before saving found errors and the validation options reject them.
    pub fn save_with(&self, path: impl AsRef<Path>, options: &SaveOptions) -> Result<()> {
        let path = path.as_ref();
        let format = match options.format {
            Some(f) => f,
            None => RdfFormat::from_file_name(&path.to_string_lossy()).ok_or_else(|| {
                Error::InvalidArgument(format!("Cannot tell the format from the file name: {}", path.display()))
            })?,
        };
        self.validate_for_saving()?;
        let text = self.serialize(format, options.links)?;
        std::fs::write(path, text)?;
        Ok(())
    }

    /// Validates the document if its options say so before saving; an error if they reject the result.
    fn validate_for_saving(&self) -> Result<()> {
        let validation = self.validation_options();
        if validation.validate_on_save() && validation.enabled() {
            let report = self.validate();
            if let Some(on_report) = validation.on_report() {
                on_report(&report);
            }
            if validation.reject_save_with_errors() && !report.conforms() {
                return Err(Error::ValidationFailed { report });
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------------- location

    /// Where the document was [opened](Self::open) or last saved with [`save_as`](Self::save_as); `None` for documents
    /// that were created, parsed or loaded with [`load`](Self::load).
    pub fn location(&self) -> Option<Arc<dyn ModelLocation>> {
        self.storage().origin.as_ref().map(|o| o.location.clone())
    }

    /// Whether the document has changes that are not stored at its [`location`](Self::location). True for a document
    /// without a location.
    pub fn has_unsaved_changes(&self) -> bool {
        let state = self.lock();
        let storage = self.storage();
        storage.origin.is_none() || storage.stored_revision != Some(state.raw().version())
    }

    /// Saves the document back to its [`location`](Self::location), with links in both directions. Does nothing
    /// without [unsaved changes](Self::has_unsaved_changes). Validates first if the
    /// [`validation_options`](Self::validation_options) say so, as [`save`](Self::save).
    ///
    /// Fails with [`Error::ConcurrentChange`] if someone else changed the stored model since the document was opened
    /// or last saved; nothing is written then, and [`merge_with_stored`](Self::merge_with_stored) helps. Fails with
    /// [`Error::InvalidOperation`] if the document has no location; use [`save_as`](Self::save_as).
    ///
    /// Changes another thread makes to the document during the save may not be in it; they then count as unsaved.
    pub fn save_back(&self) -> Result<()> {
        self.origin()?;
        if !self.has_unsaved_changes() {
            return Ok(());
        }
        self.validate_for_saving()?;
        let _saving = self.shared.saving.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.has_unsaved_changes() {
            return Ok(()); // another thread has just saved them
        }
        let from = self.origin()?;
        let format = from.location.format()?;
        self.store(from.location, format, Some(&from.revision))
    }

    /// Saves the document to a location, replacing what is stored there, and makes it the document's
    /// [`location`](Self::location). With the document's own location it overwrites the changes of others. A failure
    /// leaves the document's location as it was. Validates first, as [`save_back`](Self::save_back).
    ///
    /// To write a copy to a file in a named format, see [`save_in`](Self::save_in).
    pub fn save_as(&self, location: impl ModelLocation + 'static) -> Result<()> {
        let location = shared_location(location);
        let format = location.format()?;
        self.validate_for_saving()?;
        let _saving = self.shared.saving.lock().unwrap_or_else(PoisonError::into_inner);
        self.store(location, format, None)
    }

    /// Writes the document to a location, which then is its origin. Called with `saving` locked.
    fn store(
        &self,
        location: Arc<dyn ModelLocation>,
        format: RdfFormat,
        expected_revision: Option<&str>,
    ) -> Result<()> {
        let (text, stored_revision) = self.serialize_revision(format, Links::default())?;
        let revision = location.write(text.as_bytes(), expected_revision)?;
        let origin = Origin::new(location, revision, text.into_bytes(), format, self.base_iri().to_string())?;
        let mut storage = self.storage();
        storage.origin = Some(origin);
        storage.stored_revision = Some(stored_revision);
        Ok(())
    }

    /// Merges this document with the model stored at its [`location`](Self::location) now, after
    /// [`save_back`](Self::save_back) failed with [`Error::ConcurrentChange`]: `base` is the state that was opened or
    /// last saved, `ours` this document, `theirs` the stored one (see [`merge::three_way`]). This document and the
    /// stored model are not changed. The merged document has the same location and this document's validation options:
    /// look at the conflicts, then `save_back` it.
    ///
    /// Fails with [`Error::InvalidOperation`] if the document has no location, as reading the location if that fails,
    /// and with [`Error::Unwritable`] if one of the documents cannot be merged.
    pub fn merge_with_stored(&self) -> Result<MergeResult> {
        let from = self.origin()?;
        let strict_iris = self.storage().strict_iris;
        let now = from.location.read()?;
        let name = from.location.name();
        // as the document was read, but without telling listeners, logging or validating
        let reload = |content: &[u8], format: RdfFormat, base_iri: &str| {
            let handling = if strict_iris { IriHandling::Strict } else { IriHandling::Repair };
            let options = ParseOptions::new().format(format).base_iri(base_iri).name(&name).iri_handling(handling);
            Self::parse_quietly(content, &options)
        };
        let base = reload(&from.content, from.format, &from.base_iri)?;
        let theirs = reload(&now.content, now.format, &now.base_iri)?;
        let result = merge::three_way(&base, self, &theirs)?;
        let origin = Origin::new(from.location, now.revision, now.content, now.format, now.base_iri)?;
        let merged = result.merged();
        merged.set_validation_options(self.validation_options());
        *merged.storage() = Storage { origin: Some(origin), stored_revision: None, strict_iris };
        Ok(result)
    }

    fn origin(&self) -> Result<Origin> {
        self.storage()
            .origin
            .clone()
            .ok_or_else(|| Error::InvalidOperation("The document has no location; use save_as".to_string()))
    }
}

/// The location behind an `Arc`; one that is an `Arc` already, as from [`PassDocument::location`], is not wrapped again.
fn shared_location(location: impl ModelLocation + 'static) -> Arc<dyn ModelLocation> {
    match (&location as &dyn Any).downcast_ref::<Arc<dyn ModelLocation>>() {
        Some(shared) => shared.clone(),
        None => Arc::new(location),
    }
}

/// The IRI of the first ontology the statements declare.
fn declared_base(raw: &PassGraph) -> Option<String> {
    let mut declared: Vec<&str> = raw
        .subjects_iter(&RdfTerm::iri(RDF_TYPE), &RdfTerm::iri(&format!("{OWL}Ontology")))
        .filter(|s| s.is_iri())
        .map(RdfTerm::value)
        .collect();
    crate::internal::text::sort_ordinal(&mut declared);
    declared.first().map(|s| s.to_string())
}

/// The IRIs of the process models, which decide the default prefix of the canonical form.
fn process_model_iris(state: &State) -> Vec<String> {
    state.elements(ProcessModel::accepts).iter().map(|n| n.value().to_string()).collect()
}

impl std::fmt::Debug for PassDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PassDocument")
            .field("base_iri", &self.shared.base_iri)
            .field("load_issues", &self.shared.load_issues.len())
            .finish()
    }
}

/// The file URL of an absolute path, as Java's `Path.toUri()` writes it (the reference resolves relative IRIs
/// against it): `file:///C:/a%20b/x.owl`.
pub(crate) fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for c in text.chars() {
        let keep = c.is_ascii_alphanumeric()
            || "_-!.~'()*,;:$&+=/@".contains(c)
            || (!c.is_ascii() && !c.is_whitespace() && !c.is_control());
        if keep {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// RDF/XML needs a namespaced root element (rdf:RDF or a typed node); a parser could otherwise read any other XML
/// file, such as an HTML export, as an empty model.
fn require_qualified_root(text: &str, name: &str) -> Result<()> {
    let mut rest = without_bom(text);
    loop {
        rest = js_trim_start(rest);
        let before = rest.len();
        if rest.starts_with("<?") {
            rest = slice_after(rest, "?>");
        } else if rest.starts_with("<!--") {
            rest = slice_after(rest, "-->");
        } else {
            break;
        }
        if rest.len() == before {
            break; // nothing more to skip
        }
    }
    // ^<([^\s/>]+)([^>]*)>
    if let Some(tag) = rest.strip_prefix('<') {
        let n = tag.find(|c: char| c.is_whitespace() || c == '/' || c == '>').unwrap_or(tag.len());
        let tag_name = &tag[..n];
        if !tag_name.is_empty()
            && let Some(close) = tag[n..].find('>')
        {
            let attributes = &tag[n..n + close];
            if !tag_name.contains(':') && !declares_default_namespace(attributes) {
                return Err(Error::unreadable(format!(
                    "Not a readable RDF_XML document: {name}: the root element <{tag_name}> has no namespace"
                )));
            }
        }
    }
    Ok(())
}

/// `\sxmlns\s*=`
fn declares_default_namespace(attributes: &str) -> bool {
    let mut from = 0;
    while let Some(k) = attributes[from..].find("xmlns") {
        let at = from + k;
        from = at + 1;
        let before_ws = attributes[..at].chars().next_back().is_some_and(char::is_whitespace);
        let after = attributes[at + 5..].trim_start();
        if before_ws && after.starts_with('=') {
            return true;
        }
    }
    false
}

/// JavaScript's `slice(indexOf(s) + s.length)`: a missing s gives an index of -1.
fn slice_after<'a>(text: &'a str, s: &str) -> &'a str {
    let at = text.find(s).map_or(-1, |i| i as isize);
    slice(text, at + s.len() as isize)
}

fn slice(text: &str, start: isize) -> &str {
    if start <= 0 {
        text
    } else if start as usize >= text.len() {
        ""
    } else {
        let mut s = start as usize;
        while !text.is_char_boundary(s) {
            s += 1;
        }
        &text[s..]
    }
}
