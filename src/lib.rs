//! # alps_api
//!
//! Load, inspect, edit and save **subject-oriented process models** in the PASS standard: the
//! [Standard PASS ontology](https://github.com/I2PM/Standard-PASS-Ontology), extended by the
//! [Abstract Layered PASS ontology (ALPS_ONT)](https://github.com/MatthesElstermann/ALPS_ONT). The Rust counterpart of
//! alps.java.api (the reference), alps.python.api, alps.typescript.api and alps.net.api: it reads models exactly as
//! they do.
//!
//! ```no_run
//! use alps_api::{PassDocument, StateKind, LayerKind, SubjectKind};
//! # fn main() -> alps_api::Result<()> {
//! let doc = PassDocument::load("order-process.owl")?; // RDF/XML, JSON-LD, Turtle, N-Triples
//! for m in doc.process_models() {
//!     for s in m.subjects() {
//!         println!("{} {:?}", s.label(), s.kind());
//!         for st in s.base_behavior().map(|b| b.states()).unwrap_or_default() {
//!             for t in st.outgoing_transitions() {
//!                 println!("  {} {:?} -> {}", st.label(), t.kind(), t.target().map(|x| x.label()).unwrap_or_default());
//!             }
//!         }
//!     }
//! }
//!
//! // editing: elements are created by what contains them
//! let layer = doc.process_models()[0].create_layer("Extra", LayerKind::Standard)?;
//! let clerk = layer.create_subject("Clerk", SubjectKind::FullySpecified)?;
//! let sbd = clerk.create_base_behavior("SBD_Clerk")?;
//! let work = sbd.create_state("Work", StateKind::Do)?; // the first state becomes the initial state
//! work.set_end_state(true)?;
//! doc.save("out.owl")?;
//! # Ok(())
//! # }
//! ```
//!
//! Documents and element views are cheap handles (clone them freely); documents are `Send` and `Sync`.
//! Logging goes through the [`log`](https://docs.rs/log) facade: loading with issues gives a warning.

#![warn(missing_docs)]

mod document;
mod element;
mod error;
mod graph;
mod issues;
mod kinds;
mod state;
mod term;
mod validation;

/// Written by tools/generate.mjs from the ontologies and shapes in resources/, and left as written.
mod generated {
    #[rustfmt::skip]
    pub mod vocabulary;

    #[rustfmt::skip]
    pub(crate) mod schema;

    #[rustfmt::skip]
    pub(crate) mod shapes;
}

mod internal {
    pub(crate) mod inference;
    pub(crate) mod iri_repair;
    pub(crate) mod json;
    pub(crate) mod literal_check;
    pub(crate) mod parsers;
    pub(crate) mod text;
    pub(crate) mod turtle_scan;
    pub(crate) mod validator;
    pub(crate) mod writers;
    pub(crate) mod xml_literal;
}

pub(crate) use generated::vocabulary;

pub use document::PassDocument;
pub use element::{
    ElementView, InteractionContainer, MessageExchange, MessageSpecification, ModelLayer, PassElement, ProcessModel,
    State, Subject, SubjectBehavior, Transition, TransitionCondition,
};
pub use error::{Error, Result};
pub use generated::vocabulary::{alps, standard_pass};
pub use graph::PassGraph;
pub use issues::{
    IriHandling, IssueListener, Links, LoadIssue, LoadIssueKind, LoadOptions, ParseOptions, RdfFormat, SaveOptions,
};
pub use kinds::{AlpsTransitionType, BehaviorKind, ConditionKind, LayerKind, StateKind, SubjectKind, TransitionKind};
pub use state::ViewType;
pub use term::{RDF_LANG_STRING, RdfTerm, RdfTriple, TermKind, XSD_STRING};
pub use validation::{Check, ReportListener, Severity, ValidationIssue, ValidationOptions, ValidationReport};

#[cfg(test)]
mod tests;

/// The README's examples compile.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
