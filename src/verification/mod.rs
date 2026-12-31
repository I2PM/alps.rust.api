//! Verification: checks whether a PASS model keeps the rules of the abstract model (specification) it implements.
//! Experimental, like the Java module `alps-verification` it follows; its results are identical to that one's.
//!
//! What implements what is taken only from `abstract-pass-ont:implements`, messages from `rdfs:subClassOf`. The models
//! may come from several documents or from the same one. None is changed.
//!
//! ```no_run
//! use alps_api::PassDocument;
//! use alps_api::verification::{self, Mode, VerificationResult};
//! # fn main() -> alps_api::Result<()> {
//! let specification = PassDocument::open("specification.owl")?;
//! let implementation = PassDocument::open("implementation.owl")?;
//! let report = verification::verify(
//!     &verification::choose(&specification, None)?, // or Some("IRI, ID or label")
//!     &verification::choose(&implementation, None)?,
//!     Mode::OpenWorld,
//! )?;
//! println!("{report}"); // or report.to_json()
//! if report.result() == VerificationResult::NotValid {
//!     for finding in report.findings() {
//!         println!("{}: {}", finding.rule(), finding.message());
//!     }
//! }
//! # Ok(())
//! # }
//! ```

// The elements of a document are compared by it and their node, which never change.
#![allow(clippy::mutable_key_type)]

mod additional_guards;
mod behavior_check;
mod context;
mod exchange;
mod extensions;
mod finding;
mod flow;
mod groups;
mod guard;
mod joint_check;
mod joint_runs;
mod linked_set;
mod messages;
mod model_verifier;
mod names;
mod report;
mod segments;
mod situations;
mod subject_check;

pub use finding::{Finding, FindingElement, Mode, Severity};
pub use model_verifier::{choose, verify, verify_all};
pub use report::{VerificationReport, VerificationResult};
