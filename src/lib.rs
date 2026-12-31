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
//! let doc = PassDocument::open("order-process.owl")?; // RDF/XML, JSON-LD, Turtle, N-Triples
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
//! doc.save_back()?; // to the file it was opened from; doc.save("copy.ttl") writes another one
//! # Ok(())
//! # }
//! ```
//!
//! Three [tutorials](https://github.com/I2PM/alps.rust.api/blob/main/docs/GETTING_STARTED.md) introduce the library step
//! by step.
//!
//! Documents and element views are cheap handles (clone them freely); documents are `Send` and `Sync`.
//! [`PassDocument::validate`] checks a document against the rules of PASS and ALPS; [`ProcessModel::snapshot`]
//! copies a model into plain immutable data; [`sisi`] simulates a model and runs the model check of the Visio add-in.
//! [`verification`] (experimental) checks whether a model keeps the rules of the specification it implements.
//! [`PassDocument::open`] opens a model from where it is stored and [`PassDocument::save_back`] writes it back, but
//! never over a change by someone else; [`ModelLocation`] stands for the place: a file, a server, or a storage of your
//! own. Models on a server (`HttpLocation`: triple stores such as Fuseki and Oxigraph, or any web address) need the
//! cargo feature `http`, which is off by default and adds the HTTP client `ureq` with the operating system's TLS.
//!
//! Logging goes through the [`log`](https://docs.rs/log) facade: loading with issues gives a warning.
//!
//! [`RdfFormat::CanonicalTurtle`] writes the Turtle form that every PASS library writes byte for byte the same, for
//! git; [`PassDocument::content_hash`] is its SHA-256. The crate's `alps` program converts between the formats and
//! prints content hashes. [`merge::three_way`] merges two edits of a model, with conflicts, and serves as git's merge
//! driver through `alps merge`.

#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

/// An enum with constant names (`LINK_TYPES`), Display and FromStr, as the other libraries write them.
macro_rules! named_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $constant:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
        }

        impl $name {
            /// All values, in their order.
            pub const ALL: &'static [$name] = &[$($name::$variant),*];

            /// The name the other PASS libraries and the conformance suite use (e.g. `LINK_TYPES`).
            pub fn constant_name(self) -> &'static str {
                match self { $($name::$variant => $constant,)* }
            }
        }

        /// The constant name (e.g. `LINK_TYPES`).
        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.constant_name())
            }
        }

        /// Parses a constant name (e.g. `LINK_TYPES`) or a Rust name (e.g. `LinkTypes`).
        impl ::std::str::FromStr for $name {
            type Err = $crate::Error;

            fn from_str(s: &str) -> ::std::result::Result<Self, $crate::Error> {
                $(
                    if s == $constant || s == stringify!($variant) {
                        return Ok($name::$variant);
                    }
                )*
                Err($crate::Error::InvalidArgument(format!("No {} named {}", stringify!($name), s)))
            }
        }
    };
}

mod document;
mod element;
mod error;
mod graph;
#[cfg(feature = "http")]
mod http;
mod issues;
mod kinds;
mod location;
pub mod merge;
pub mod sisi;
mod snapshot;
mod state;
mod term;
mod validation;
pub mod verification;

/// Written by tools/generate.mjs from the ontologies and shapes in resources/, and by tools/CharsetTables.java from
/// Java's charsets, and left as written.
mod generated {
    #[rustfmt::skip]
    pub(crate) mod charsets;

    #[rustfmt::skip]
    pub mod vocabulary;

    #[rustfmt::skip]
    pub(crate) mod schema;

    #[rustfmt::skip]
    pub(crate) mod shapes;
}

mod internal {
    pub(crate) mod canonical;
    pub(crate) mod inference;
    pub(crate) mod iri_repair;
    pub(crate) mod json;
    pub(crate) mod limits;
    pub(crate) mod literal_check;
    pub(crate) mod parsers;
    pub(crate) mod sha256;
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
#[cfg(feature = "http")]
#[cfg_attr(docsrs, doc(cfg(feature = "http")))]
pub use http::{Credentials, HttpLocation, Login};
pub use issues::{
    IriHandling, IssueListener, Links, LoadIssue, LoadIssueKind, LoadOptions, ParseOptions, RdfFormat, SaveOptions,
};
pub use kinds::{AlpsTransitionType, BehaviorKind, ConditionKind, LayerKind, StateKind, SubjectKind, TransitionKind};
pub use location::{FileLocation, ModelLocation, StoredModel, location_of};
pub use snapshot::{
    DayTimeDuration, ElementSnapshot, MessageExchangeSnapshot, MessageSpecificationSnapshot, ProcessSnapshot,
    StateSnapshot, SubjectBehaviorSnapshot, SubjectSnapshot, TransitionSnapshot,
};
pub use state::ViewType;
pub use term::{RDF_LANG_STRING, RdfTerm, RdfTriple, TermKind, XSD_STRING};
pub use validation::{Check, ReportListener, Severity, ValidationIssue, ValidationOptions, ValidationReport};

#[cfg(test)]
mod tests;

/// The README's examples compile (one of them needs the feature `http`).
#[cfg(all(doctest, feature = "http"))]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
