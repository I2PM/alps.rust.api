//! A set of RDF statements with indexes for every pattern.

use std::collections::{HashMap, HashSet};

use crate::error::{Error, Result};
use crate::term::{RdfTerm, RdfTriple, TermBuild};

type Set = HashSet<RdfTerm, TermBuild>;
type Level = HashMap<RdfTerm, Set, TermBuild>;
type Index = HashMap<RdfTerm, Level, TermBuild>;

/// A set of RDF statements with indexes for every pattern of subject, predicate and object. A document's raw graph
/// ([`PassDocument::raw_graph`](crate::PassDocument::raw_graph)) and its inferred graph
/// ([`PassDocument::graph`](crate::PassDocument::graph)) are `PassGraph`s.
///
/// Terms are kept exactly as written (see [`RdfTerm`]). Lookups return new lists, in no particular order.
#[derive(Clone, Default)]
pub struct PassGraph {
    spo: Index,
    pos: Index,
    osp: Index,
    count: usize,
    version: u64,
    read_only: bool,
}

impl PassGraph {
    /// An empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// A graph holding the statements.
    pub fn from_triples<I: IntoIterator<Item = RdfTriple>>(triples: I) -> Self {
        let mut g = Self::new();
        for t in triples {
            g.add_unchecked(t.subject, t.predicate, t.object);
        }
        g
    }

    /// The number of statements.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether the graph has no statements.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// A number that grows with every change (each added or removed statement); equal numbers mean an unchanged
    /// graph.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Whether the graph refuses changes (true for a copy of a document's inferred graph).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn freeze(mut self) -> Self {
        self.read_only = true;
        self
    }

    fn check_writable(&self) -> Result<()> {
        if self.read_only { Err(Error::ReadOnly) } else { Ok(()) }
    }

    /// Adds a statement; `Ok(false)` if the graph already has it. Fails only for a read-only graph.
    pub fn add(&mut self, subject: &RdfTerm, predicate: &RdfTerm, object: &RdfTerm) -> Result<bool> {
        self.check_writable()?;
        Ok(self.add_unchecked(subject.clone(), predicate.clone(), object.clone()))
    }

    /// Adds a statement; `Ok(false)` if the graph already has it. Fails only for a read-only graph.
    pub fn add_triple(&mut self, triple: &RdfTriple) -> Result<bool> {
        self.add(&triple.subject, &triple.predicate, &triple.object)
    }

    /// Removes a statement; `Ok(false)` if the graph does not have it. Fails only for a read-only graph.
    pub fn remove(&mut self, subject: &RdfTerm, predicate: &RdfTerm, object: &RdfTerm) -> Result<bool> {
        self.check_writable()?;
        Ok(self.remove_unchecked(subject, predicate, object))
    }

    /// Removes a statement; `Ok(false)` if the graph does not have it. Fails only for a read-only graph.
    pub fn remove_triple(&mut self, triple: &RdfTriple) -> Result<bool> {
        self.remove(&triple.subject, &triple.predicate, &triple.object)
    }

    /// Removes all statements that match a pattern (`None`: any); returns how many were removed.
    pub fn remove_matching(
        &mut self,
        subject: Option<&RdfTerm>,
        predicate: Option<&RdfTerm>,
        object: Option<&RdfTerm>,
    ) -> Result<usize> {
        self.check_writable()?;
        let mut n = 0;
        for t in self.find(subject, predicate, object) {
            if self.remove_unchecked(&t.subject, &t.predicate, &t.object) {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Adds a statement even to a read-only graph: for the document, which keeps its inferred graph up to date.
    pub(crate) fn add_unchecked(&mut self, s: RdfTerm, p: RdfTerm, o: RdfTerm) -> bool {
        if !insert(&mut self.spo, &s, &p, &o) {
            return false;
        }
        insert(&mut self.pos, &p, &o, &s);
        insert(&mut self.osp, &o, &s, &p);
        self.count += 1;
        self.version += 1;
        true
    }

    /// Removes a statement even from a read-only graph.
    pub(crate) fn remove_unchecked(&mut self, s: &RdfTerm, p: &RdfTerm, o: &RdfTerm) -> bool {
        if !delete(&mut self.spo, s, p, o) {
            return false;
        }
        delete(&mut self.pos, p, o, s);
        delete(&mut self.osp, o, s, p);
        self.count -= 1;
        self.version += 1;
        true
    }

    /// Whether the graph has the statement.
    pub fn contains(&self, subject: &RdfTerm, predicate: &RdfTerm, object: &RdfTerm) -> bool {
        self.spo.get(subject).and_then(|ps| ps.get(predicate)).is_some_and(|os| os.contains(object))
    }

    /// Whether the graph has the statement.
    pub fn contains_triple(&self, triple: &RdfTriple) -> bool {
        self.contains(&triple.subject, &triple.predicate, &triple.object)
    }

    /// All statements.
    pub fn triples(&self) -> Vec<RdfTriple> {
        self.find(None, None, None)
    }

    /// The statements that match a pattern; `None` matches any term.
    pub fn find(
        &self,
        subject: Option<&RdfTerm>,
        predicate: Option<&RdfTerm>,
        object: Option<&RdfTerm>,
    ) -> Vec<RdfTriple> {
        let mut result = Vec::new();
        let t = |s: &RdfTerm, p: &RdfTerm, o: &RdfTerm| RdfTriple::new(s.clone(), p.clone(), o.clone());
        match (subject, predicate, object) {
            (Some(s), Some(p), Some(o)) => {
                if self.contains(s, p, o) {
                    result.push(t(s, p, o));
                }
            }
            (Some(s), Some(p), None) => {
                if let Some(os) = self.spo.get(s).and_then(|ps| ps.get(p)) {
                    result.extend(os.iter().map(|o| t(s, p, o)));
                }
            }
            (Some(s), None, Some(o)) => {
                if let Some(ps) = self.osp.get(o).and_then(|ss| ss.get(s)) {
                    result.extend(ps.iter().map(|p| t(s, p, o)));
                }
            }
            (Some(s), None, None) => {
                if let Some(ps) = self.spo.get(s) {
                    for (p, os) in ps {
                        result.extend(os.iter().map(|o| t(s, p, o)));
                    }
                }
            }
            (None, Some(p), Some(o)) => {
                if let Some(ss) = self.pos.get(p).and_then(|os| os.get(o)) {
                    result.extend(ss.iter().map(|s| t(s, p, o)));
                }
            }
            (None, Some(p), None) => {
                if let Some(os) = self.pos.get(p) {
                    for (o, ss) in os {
                        result.extend(ss.iter().map(|s| t(s, p, o)));
                    }
                }
            }
            (None, None, Some(o)) => {
                if let Some(ss) = self.osp.get(o) {
                    for (s, ps) in ss {
                        result.extend(ps.iter().map(|p| t(s, p, o)));
                    }
                }
            }
            (None, None, None) => {
                result.reserve(self.count);
                for (s, ps) in &self.spo {
                    for (p, os) in ps {
                        result.extend(os.iter().map(|o| t(s, p, o)));
                    }
                }
            }
        }
        result
    }

    /// The number of statements that match a pattern; `None` matches any term.
    pub fn count_matches(
        &self,
        subject: Option<&RdfTerm>,
        predicate: Option<&RdfTerm>,
        object: Option<&RdfTerm>,
    ) -> usize {
        match (subject, predicate, object) {
            (None, None, None) => self.count,
            (Some(s), None, None) => self.spo.get(s).map_or(0, |ps| ps.values().map(HashSet::len).sum()),
            (None, None, Some(o)) => self.osp.get(o).map_or(0, |ss| ss.values().map(HashSet::len).sum()),
            (None, Some(p), None) => self.pos.get(p).map_or(0, |os| os.values().map(HashSet::len).sum()),
            _ => self.find(subject, predicate, object).len(),
        }
    }

    /// The objects of the statements with this subject and predicate.
    pub fn objects(&self, subject: &RdfTerm, predicate: &RdfTerm) -> Vec<RdfTerm> {
        self.objects_iter(subject, predicate).cloned().collect()
    }

    /// The subjects of the statements with this predicate and object.
    pub fn subjects(&self, predicate: &RdfTerm, object: &RdfTerm) -> Vec<RdfTerm> {
        self.subjects_iter(predicate, object).cloned().collect()
    }

    pub(crate) fn objects_iter<'a>(
        &'a self,
        subject: &RdfTerm,
        predicate: &RdfTerm,
    ) -> impl Iterator<Item = &'a RdfTerm> + 'a {
        self.spo.get(subject).and_then(|ps| ps.get(predicate)).into_iter().flatten()
    }

    pub(crate) fn subjects_iter<'a>(
        &'a self,
        predicate: &RdfTerm,
        object: &RdfTerm,
    ) -> impl Iterator<Item = &'a RdfTerm> + 'a {
        self.pos.get(predicate).and_then(|os| os.get(object)).into_iter().flatten()
    }

    /// The properties of the statements from `subject` to `object`.
    pub(crate) fn predicates_between<'a>(
        &'a self,
        subject: &RdfTerm,
        object: &'a RdfTerm,
    ) -> impl Iterator<Item = &'a RdfTerm> + 'a {
        self.spo
            .get(subject)
            .into_iter()
            .flat_map(move |ps| ps.iter().filter(move |(_, os)| os.contains(object)).map(|(p, _)| p))
    }

    /// All predicates used in the graph.
    pub fn predicates(&self) -> Vec<RdfTerm> {
        self.pos.keys().cloned().collect()
    }

    /// All subjects of the graph.
    pub fn all_subjects(&self) -> Vec<RdfTerm> {
        self.spo.keys().cloned().collect()
    }

    /// Whether a term occurs as subject, predicate or object.
    pub fn mentions(&self, term: &RdfTerm) -> bool {
        self.spo.contains_key(term) || self.pos.contains_key(term) || self.osp.contains_key(term)
    }

    /// Whether a term is the subject of a statement.
    pub(crate) fn has_subject(&self, term: &RdfTerm) -> bool {
        self.spo.contains_key(term)
    }
}

impl std::fmt::Debug for PassGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PassGraph")
            .field("len", &self.count)
            .field("version", &self.version)
            .field("read_only", &self.read_only)
            .finish()
    }
}

fn insert(index: &mut Index, a: &RdfTerm, b: &RdfTerm, c: &RdfTerm) -> bool {
    index.entry(a.clone()).or_default().entry(b.clone()).or_default().insert(c.clone())
}

fn delete(index: &mut Index, a: &RdfTerm, b: &RdfTerm, c: &RdfTerm) -> bool {
    let Some(level) = index.get_mut(a) else { return false };
    let Some(set) = level.get_mut(b) else { return false };
    if !set.remove(c) {
        return false;
    }
    if set.is_empty() {
        level.remove(b);
        if level.is_empty() {
            index.remove(a);
        }
    }
    true
}
