//! Class and property hierarchies and inverses, closed transitively, and the inference over them (port of
//! alps.java.api's PassInference through alps.typescript.api and alps.net.api): as in RDFS without domain and range,
//! plus the inverse of every owl:inverseOf pair.
//!
//! The hierarchies are closed, so every conclusion follows from a single statement: adding a statement adds its
//! conclusions, and removing one withdraws each of its conclusions that no remaining statement supports. What is above
//! a class or property is worked out when it is first needed: for all of them at once, a file with a chain of some
//! thousand classes would use up the memory.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use crate::generated::schema;
use crate::graph::PassGraph;
use crate::term::{RdfTerm, RdfTriple, TermBuild};

pub(crate) const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
pub(crate) const SUB_CLASS: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
pub(crate) const SUB_PROPERTY: &str = "http://www.w3.org/2000/01/rdf-schema#subPropertyOf";
pub(crate) const INVERSE: &str = "http://www.w3.org/2002/07/owl#inverseOf";
pub(crate) const HIERARCHY_PROPERTIES: [&str; 3] = [SUB_CLASS, SUB_PROPERTY, INVERSE];

/// Whether a property is one of the hierarchy properties (subClassOf, subPropertyOf, inverseOf).
pub(crate) fn is_hierarchy_property(p: &str) -> bool {
    HIERARCHY_PROPERTIES.contains(&p)
}

/// A way a statement of a property holds: with `property`, in the same (`inverse` false) or the opposite direction.
#[derive(Debug, Clone)]
pub(crate) struct Entailment {
    pub property: RdfTerm,
    pub inverse: bool,
}

type Terms = HashSet<RdfTerm, TermBuild>;

/// What the statements say about one class.
#[derive(Default)]
struct Class {
    direct: Vec<RdfTerm>,
    /// All its super-classes, without itself.
    all: OnceLock<Terms>,
}

/// What the statements say about one property.
#[derive(Default)]
struct Property {
    super_properties: Vec<RdfTerm>,
    inverses: Vec<RdfTerm>,
    /// Everything a statement of it makes true.
    entailed: OnceLock<Arc<[Entailment]>>,
}

/// The closed hierarchies of one set of hierarchy statements.
pub(crate) struct Hierarchy {
    /// The classes that have super-classes.
    classes: HashMap<String, Class>,
    /// The properties that have super-properties or inverses.
    properties: HashMap<String, Property>,
    rdf_type: RdfTerm,
}

impl Hierarchy {
    pub(crate) fn new<'a>(statements: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>) -> Self {
        let mut terms: HashMap<&str, RdfTerm> = HashMap::new();
        let mut term = |iri: &'a str| terms.entry(iri).or_insert_with(|| RdfTerm::iri(iri)).clone();
        let mut classes: HashMap<String, Class> = HashMap::new();
        let mut properties: HashMap<String, Property> = HashMap::new();
        for (s, p, o) in statements {
            if p == SUB_CLASS {
                classes.entry(s.to_string()).or_default().direct.push(term(o));
            } else if p == SUB_PROPERTY {
                properties.entry(s.to_string()).or_default().super_properties.push(term(o));
            } else if p == INVERSE {
                properties.entry(s.to_string()).or_default().inverses.push(term(o));
                properties.entry(o.to_string()).or_default().inverses.push(term(s));
            }
        }
        Hierarchy { classes, properties, rdf_type: RdfTerm::iri(RDF_TYPE) }
    }

    /// The hierarchy of the bundled ontologies alone (shared).
    pub(crate) fn schema() -> Arc<Hierarchy> {
        static SCHEMA: OnceLock<Arc<Hierarchy>> = OnceLock::new();
        SCHEMA.get_or_init(|| Arc::new(Hierarchy::new(schema_statements()))).clone()
    }

    /// The hierarchy of the ontologies plus the hierarchy statements of a document (if it has any).
    pub(crate) fn for_graph(raw: &PassGraph) -> Arc<Hierarchy> {
        let mut own: Vec<(String, &'static str, String)> = Vec::new();
        for p in HIERARCHY_PROPERTIES {
            for q in raw.find(None, Some(&RdfTerm::iri(p)), None) {
                if q.subject.is_iri() && q.object.is_iri() {
                    own.push((q.subject.value().to_string(), p, q.object.value().to_string()));
                }
            }
        }
        if own.is_empty() {
            return Self::schema();
        }
        let mut all: Vec<(&str, &str, &str)> = schema_statements().collect();
        all.extend(own.iter().map(|(s, p, o)| (s.as_str(), *p, o.as_str())));
        Arc::new(Hierarchy::new(all))
    }

    pub(crate) fn is_sub_class_of(&self, sub: &str, sup: &RdfTerm) -> bool {
        sub == sup.value() || self.super_classes(sub).is_some_and(|s| s.contains(sup))
    }

    pub(crate) fn has_inverse(&self, property: &str) -> bool {
        self.properties.get(property).is_some_and(|p| !p.inverses.is_empty())
    }

    /// Everything `a prop b` makes true: (q, false) for `a q b`, (q, true) for `b q a`; includes prop itself.
    pub(crate) fn entailed(&self, prop: &RdfTerm) -> Arc<[Entailment]> {
        match self.properties.get(prop.value()) {
            Some(p) => p.entailed.get_or_init(|| self.compute_entailed(prop)).clone(),
            None => Arc::from(vec![Entailment { property: prop.clone(), inverse: false }]),
        }
    }

    fn super_classes(&self, class: &str) -> Option<&Terms> {
        let stated = self.classes.get(class)?;
        Some(stated.all.get_or_init(|| {
            let mut all = Terms::default();
            let mut todo: Vec<&RdfTerm> = stated.direct.iter().collect();
            while let Some(next) = todo.pop() {
                if next.value() != class
                    && all.insert(next.clone())
                    && let Some(more) = self.classes.get(next.value())
                {
                    todo.extend(&more.direct);
                }
            }
            all
        }))
    }

    fn compute_entailed(&self, prop: &RdfTerm) -> Arc<[Entailment]> {
        let mut seen: HashSet<(RdfTerm, bool)> = HashSet::new();
        let mut result = Vec::new();
        let mut todo = vec![(prop, false)];
        while let Some((p, inverse)) = todo.pop() {
            if !seen.insert((p.clone(), inverse)) {
                continue;
            }
            if let Some(stated) = self.properties.get(p.value()) {
                todo.extend(stated.super_properties.iter().map(|s| (s, inverse)));
                todo.extend(stated.inverses.iter().map(|i| (i, !inverse)));
            }
            result.push(Entailment { property: p.clone(), inverse });
        }
        Arc::from(result)
    }

    /// The document's statements plus types from the class hierarchy, super-properties and inverses.
    pub(crate) fn materialize(&self, raw: &PassGraph) -> PassGraph {
        let mut inferred = PassGraph::new();
        for q in raw.triples() {
            self.infer_from(&q, &mut inferred);
        }
        inferred.freeze()
    }

    /// Adds one statement and everything it entails to an inferred graph (also a read-only one). As the hierarchies
    /// are closed in advance, what a statement entails does not depend on the other statements: materializing is
    /// this for every statement, and adding a statement to a document only needs this for it. Not for hierarchy
    /// statements (subClassOf, subPropertyOf, inverseOf), which change the hierarchy itself.
    pub(crate) fn infer_from(&self, q: &RdfTriple, inferred: &mut PassGraph) {
        for c in self.conclusions(q) {
            inferred.add_unchecked(c.subject, c.predicate, c.object);
        }
    }

    /// A statement and everything it entails by itself (the statement included).
    pub(crate) fn conclusions(&self, q: &RdfTriple) -> Vec<RdfTriple> {
        let mut result = vec![q.clone()];
        if q.predicate.value() == RDF_TYPE {
            if q.object.is_iri()
                && let Some(sups) = self.super_classes(q.object.value())
            {
                for sup in sups {
                    result.push(RdfTriple::new(q.subject.clone(), self.rdf_type.clone(), sup.clone()));
                }
            }
            return result;
        }
        for e in self.entailed(&q.predicate).iter() {
            if !e.inverse {
                result.push(RdfTriple::new(q.subject.clone(), e.property.clone(), q.object.clone()));
            } else if !q.object.is_literal() {
                result.push(RdfTriple::new(q.object.clone(), e.property.clone(), q.subject.clone()));
            }
        }
        result
    }

    /// Takes statements that were removed from the document out of an inferred graph (also a read-only one), with
    /// what they entailed, but keeps every conclusion that a remaining statement still entails (a receive state that
    /// stops being the initial state is still a state). As each conclusion follows from a single statement, the
    /// statements that could still support it are few and found by index: the other types of the same element, or
    /// the links stated between the same two elements in either direction. `raw` is the document after the removal.
    /// Not for hierarchy statements.
    pub(crate) fn withdraw(&self, removed: &[RdfTriple], raw: &PassGraph, inferred: &mut PassGraph) {
        for q in removed {
            for c in self.conclusions(q) {
                if !self.supported(&c, raw) {
                    inferred.remove_unchecked(&c.subject, &c.predicate, &c.object);
                }
            }
        }
    }

    /// Whether a statement of the document entails `c`.
    fn supported(&self, c: &RdfTriple, raw: &PassGraph) -> bool {
        if c.predicate.value() == RDF_TYPE {
            if !c.object.is_iri() {
                return raw.contains_triple(c);
            }
            return raw
                .objects_iter(&c.subject, &c.predicate)
                .any(|t| t.is_iri() && self.is_sub_class_of(t.value(), &c.object));
        }
        // the links the document states between the two elements (usually one or two), in either direction
        let p = c.predicate.value();
        for q in raw.predicates_between(&c.subject, &c.object) {
            if self.entailed(q).iter().any(|e| !e.inverse && e.property.value() == p) {
                return true;
            }
        }
        if c.object.is_literal() {
            return false;
        }
        for q in raw.predicates_between(&c.object, &c.subject) {
            if self.entailed(q).iter().any(|e| e.inverse && e.property.value() == p) {
                return true;
            }
        }
        false
    }

    /// A copy of the statements with the reverse direction of links added: for each link, every reverse form it
    /// entails whose property has an inverse of its own (for `s containsBehavior b` that is `b belongsTo s`).
    /// Iterated to a fixpoint, so saving is stable. Neither types nor generic super-properties are added. The rule
    /// of alps.java.api.
    pub(crate) fn with_inverse_links(&self, raw: &PassGraph) -> PassGraph {
        let mut result = raw.clone();
        let mut todo = raw.triples();
        while let Some(q) = todo.pop() {
            if q.object.is_literal() {
                continue;
            }
            for e in self.entailed(&q.predicate).iter() {
                if !e.inverse || !self.has_inverse(e.property.value()) {
                    continue;
                }
                let reverse = RdfTriple::new(q.object.clone(), e.property.clone(), q.subject.clone());
                if result.add_unchecked(reverse.subject.clone(), reverse.predicate.clone(), reverse.object.clone()) {
                    todo.push(reverse);
                }
            }
        }
        result
    }
}

fn schema_statements() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    schema::SUB_CLASS_OF
        .iter()
        .map(|&(a, b)| (a, SUB_CLASS, b))
        .chain(schema::SUB_PROPERTY_OF.iter().map(|&(a, b)| (a, SUB_PROPERTY, b)))
        .chain(schema::INVERSE_OF.iter().map(|&(a, b)| (a, INVERSE, b)))
}
