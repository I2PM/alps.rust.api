//! RDF terms and statements, kept exactly as written.

use std::fmt;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::Arc;

/// xsd:string, the datatype of plain literals.
pub const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";

/// rdf:langString, the datatype of language-tagged literals.
pub const RDF_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";

/// What an [`RdfTerm`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TermKind {
    /// A named node: an IRI.
    Iri,
    /// A blank node.
    BlankNode,
    /// A literal: a lexical form with a datatype and, for language-tagged strings, a language.
    Literal,
}

struct TermData {
    kind: TermKind,
    value: Box<str>,
    datatype: Box<str>,
    language: Box<str>,
    hash: u64,
}

/// An RDF term: an IRI, a blank node or a literal.
///
/// Terms are immutable values and cheap to clone (they share their text). Two terms are equal when kind, value,
/// datatype and language are equal, compared exactly as written. The library keeps IRIs as plain strings and never
/// normalizes them: a model reads, and is written back, with exactly the IRIs of its file.
#[derive(Clone)]
pub struct RdfTerm(Arc<TermData>);

impl RdfTerm {
    fn new(kind: TermKind, value: &str, datatype: &str, language: &str) -> Self {
        let mut h = FxHasher::default();
        (kind as u8).hash(&mut h);
        value.hash(&mut h);
        datatype.hash(&mut h);
        language.hash(&mut h);
        RdfTerm(Arc::new(TermData {
            kind,
            value: value.into(),
            datatype: datatype.into(),
            language: language.into(),
            hash: h.finish(),
        }))
    }

    /// A named node.
    pub fn iri(iri: &str) -> Self {
        Self::new(TermKind::Iri, iri, "", "")
    }

    /// A blank node with a label (unique within its graph).
    pub fn blank_node(label: &str) -> Self {
        Self::new(TermKind::BlankNode, label, "", "")
    }

    /// A literal; without a datatype (`None` or empty) a plain string (xsd:string).
    pub fn literal(value: &str, datatype_iri: Option<&str>) -> Self {
        let datatype = match datatype_iri {
            Some(d) if !d.is_empty() => d,
            _ => XSD_STRING,
        };
        Self::new(TermKind::Literal, value, datatype, "")
    }

    /// A plain string literal (xsd:string).
    pub fn string(value: &str) -> Self {
        Self::literal(value, None)
    }

    /// A language-tagged string (rdf:langString); an empty language gives a plain string.
    pub fn lang_literal(value: &str, language: &str) -> Self {
        if language.is_empty() {
            Self::literal(value, None)
        } else {
            Self::new(TermKind::Literal, value, RDF_LANG_STRING, language)
        }
    }

    /// Whether this is an IRI, a blank node or a literal.
    pub fn kind(&self) -> TermKind {
        self.0.kind
    }

    /// The IRI, the blank node's label, or the literal's lexical form.
    pub fn value(&self) -> &str {
        &self.0.value
    }

    /// A literal's datatype IRI (xsd:string for plain literals, rdf:langString with a language); empty for other
    /// terms.
    pub fn datatype(&self) -> &str {
        &self.0.datatype
    }

    /// A literal's language tag; empty if it has none (and for other terms).
    pub fn language(&self) -> &str {
        &self.0.language
    }

    /// Whether this is an IRI.
    pub fn is_iri(&self) -> bool {
        self.0.kind == TermKind::Iri
    }

    /// Whether this is a blank node.
    pub fn is_blank_node(&self) -> bool {
        self.0.kind == TermKind::BlankNode
    }

    /// Whether this is a literal.
    pub fn is_literal(&self) -> bool {
        self.0.kind == TermKind::Literal
    }
}

impl PartialEq for RdfTerm {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.0.hash == other.0.hash
                && self.0.kind == other.0.kind
                && self.0.value == other.0.value
                && self.0.datatype == other.0.datatype
                && self.0.language == other.0.language)
    }
}

impl Eq for RdfTerm {}

impl Hash for RdfTerm {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.hash);
    }
}

/// The term in N-Triples syntax.
impl fmt::Display for RdfTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::internal::writers::term(self))
    }
}

impl fmt::Debug for RdfTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// An RDF statement: subject, predicate, object.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RdfTriple {
    /// The subject (an IRI or a blank node).
    pub subject: RdfTerm,
    /// The predicate (an IRI).
    pub predicate: RdfTerm,
    /// The object.
    pub object: RdfTerm,
}

impl RdfTriple {
    /// A statement.
    pub fn new(subject: RdfTerm, predicate: RdfTerm, object: RdfTerm) -> Self {
        RdfTriple { subject, predicate, object }
    }
}

/// The statement as an N-Triples line (without the line break).
impl fmt::Display for RdfTriple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {} .", self.subject, self.predicate, self.object)
    }
}

impl fmt::Debug for RdfTriple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A fast, non-cryptographic hash (FxHash) for the hash a term computes once.
#[derive(Default)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        for chunk in bytes.chunks(8) {
            let mut b = [0u8; 8];
            b[..chunk.len()].copy_from_slice(chunk);
            self.hash = (self.hash.rotate_left(5) ^ u64::from_le_bytes(b)).wrapping_mul(K);
        }
    }

    fn write_u8(&mut self, i: u8) {
        self.write(&[i]);
    }

    fn finish(&self) -> u64 {
        self.hash
    }
}

/// A hasher that passes the precomputed hash of a term through.
#[derive(Default)]
pub(crate) struct TermHasher(u64);

impl Hasher for TermHasher {
    fn write(&mut self, bytes: &[u8]) {
        // only terms are hashed with it, which write one u64; anything else still works
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }

    fn write_u64(&mut self, i: u64) {
        self.0 ^= i;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// The hasher of the graph's indexes.
pub(crate) type TermBuild = BuildHasherDefault<TermHasher>;
