//! Which message counts as which (rules N1 and N2): the same one, one that implements it, or a sub-class of such a
//! message. Sub-classes are stated on the message itself or on its payload definition.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

use super::context::{Context, implemented, sided};
use super::finding::Severity;
use super::linked_set::LinkedSet;
use super::names;
use crate::element::{MessageSpecification, PassElement, ProcessModel};
use crate::sisi::java::OrderedMap;
use crate::vocabulary::{alps, standard_pass as sp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Match {
    Yes,
    No,
    Unknown,
}

const SUB_CLASS_OF: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";

pub(super) struct Messages {
    /// All models that can say what a message is derived from: X, Y and the further specifications.
    models: Vec<ProcessModel>,
    /// Payload IRI to the IRI of the message it describes.
    payload_owner: OrderedMap<String, String>,
    /// For every model the IRIs of its messages and their payloads.
    described: Vec<HashSet<String>>,
    matches: RefCell<HashMap<(PassElement, PassElement), Match>>,
}

impl Messages {
    pub(super) fn new(x: &ProcessModel, y: &ProcessModel, others: &[ProcessModel]) -> Self {
        let models: Vec<ProcessModel> = [x, y].into_iter().chain(others).cloned().collect();
        let mut payload_owner = OrderedMap::new();
        let mut described = Vec::new();
        for model in &models {
            // also the stubs of messages of other models
            for m in model.document().elements_of::<MessageSpecification>() {
                for p in m.payloads() {
                    payload_owner.get_or_add(p.iri().to_string(), || m.iri().to_string());
                }
            }
            described.push(model.message_specifications().iter().flat_map(|m| with_payloads(m)).collect());
        }
        Messages { models, payload_owner, described, matches: RefCell::default() }
    }

    /// Whether a message of Y counts as a message of X. If X names no message, every message does.
    pub(super) fn matches(&self, in_y: Option<&PassElement>, in_x: Option<&PassElement>) -> Match {
        let Some(in_x) = in_x else { return Match::Yes };
        let Some(in_y) = in_y else { return Match::No };
        let pair = (in_y.clone(), in_x.clone());
        if let Some(&known) = self.matches.borrow().get(&pair) {
            return known;
        }
        let result = self.find_match(in_y, in_x);
        self.matches.borrow_mut().insert(pair, result);
        result
    }

    fn find_match(&self, in_y: &PassElement, in_x: &PassElement) -> Match {
        let wanted = with_payloads(in_x);
        let mut unknown = false;
        let mut seen = HashSet::new();
        let mut todo: VecDeque<String> = with_payloads(in_y).into_iter().collect();
        while let Some(iri) = todo.pop_front() {
            if !seen.insert(iri.clone()) {
                continue;
            }
            if wanted.contains(&iri) {
                return Match::Yes;
            }
            todo.extend(self.parents(&iri));
            // A link to a specification that is not available says nothing about this one, but M5 reports it.
            todo.extend(self.implemented(&iri).into_iter().filter(|i| self.is_described(i)));
            unknown |= !self.is_described(&iri);
        }
        if unknown { Match::Unknown } else { Match::No }
    }

    /// Rule N2: at most one parent message.
    pub(super) fn check_parents(&self, context: &Context) {
        for (model, spec) in [(&context.x, true), (&context.y, false)] {
            for m in model.message_specifications() {
                let mut parents: LinkedSet<String> = LinkedSet::new();
                // The relation between the messages leads; a payload that belongs to no known message adds nothing to it.
                let stated = !self.parents(m.iri()).is_empty();
                for iri in with_payloads(&m) {
                    for p in self.parents(&iri) {
                        if !stated || iri == m.iri() || self.payload_owner.contains_key(&p) {
                            parents.insert(self.owner(p));
                        }
                    }
                }
                parents.retain(|p| p != m.iri());
                // A parent that another parent already has is only a repetition.
                let ancestors: HashMap<&String, HashSet<String>> =
                    parents.iter().map(|p| (p, self.ancestors(p))).collect();
                let left: Vec<&str> = parents
                    .iter()
                    .filter(|p| !ancestors.values().any(|a| a.contains(*p)) || ancestors[p].contains(*p))
                    .map(|p| names::local(p))
                    .collect();
                if left.len() > 1 {
                    let (in_x, in_y) = sided(spec, &m);
                    let message =
                        format!("Message {} has several parent messages: {}.", names::quoted(&m), left.join(", "));
                    context.add("N2", Severity::of_model(spec), in_x, in_y, message);
                }
            }
        }
    }

    /// The message a payload belongs to, else the IRI itself.
    fn owner(&self, iri: String) -> String {
        self.payload_owner.get(&iri).cloned().unwrap_or(iri)
    }

    fn implemented(&self, iri: &str) -> LinkedSet<String> {
        self.models.iter().filter_map(|m| m.document().element(iri)).flat_map(|e| implemented(&e)).collect()
    }

    fn ancestors(&self, message: &str) -> HashSet<String> {
        let mut result = HashSet::new();
        let mut todo = vec![message.to_string()];
        while let Some(iri) = todo.pop() {
            let payloads = self.payload_owner.entries().filter(|(_, owner)| **owner == iri).map(|(p, _)| p.clone());
            let own: LinkedSet<String> = [iri.clone()].into_iter().chain(payloads).collect();
            for p in own.iter().flat_map(|o| self.parents(o)) {
                let parent = self.owner(p);
                if result.insert(parent.clone()) {
                    todo.push(parent);
                }
            }
        }
        result
    }

    /// The direct parent classes in either model, without the classes of the ontologies and class expressions.
    fn parents(&self, iri: &str) -> LinkedSet<String> {
        self.models
            .iter()
            .filter_map(|m| m.document().element(iri))
            .flat_map(|e| e.related(SUB_CLASS_OF))
            .filter(|p| !p.node().is_blank_node())
            .map(|p| p.iri().to_string())
            .filter(|p| {
                p != iri && ![sp::NS, alps::NS, "http://www.w3.org/", "_:"].iter().any(|start| p.starts_with(start))
            })
            .collect()
    }

    /// Whether one of the models describes a message, so that all its parents are known. An element of another
    /// namespace that no model contains is only a stub, the way Visio writes messages of other models.
    fn is_described(&self, iri: &str) -> bool {
        self.models.iter().zip(&self.described).any(|(model, own)| {
            model.document().element(iri).is_some()
                && (names::namespace(iri) == names::namespace(model.iri()) || own.contains(iri))
        })
    }
}

fn with_payloads(message: &PassElement) -> LinkedSet<String> {
    let mut result = LinkedSet::from_iter([message.iri().to_string()]);
    result.extend(message.related(sp::containsPayloadDescription).iter().map(names::iri_of));
    result
}
