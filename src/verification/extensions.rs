//! Combines subjects with their extensions (rules E1 to E5): the result is a copy of the document in which every
//! extended subject has one behavior, with everything its extensions add and replace. The original is not changed.

use std::collections::{HashMap, HashSet};

use super::behavior_check::{is_flow, states};
use super::context::{implemented, is_provided};
use super::exchange::element;
use super::linked_set::LinkedSet;
use super::names::{quoted, strip};
use super::subject_check::{is_provider, main_behavior};
use crate::document::PassDocument;
use crate::element::{
    ElementView, MessageExchange, ModelLayer, PassElement, ProcessModel, State, Subject, SubjectBehavior, Transition,
};
use crate::internal::inference::RDF_TYPE;
use crate::internal::text::cmp_ordinal;
use crate::kinds::{AlpsTransitionType, LayerKind, StateKind, SubjectKind, TransitionKind};
use crate::sisi::java::OrderedMap;
use crate::term::{RdfTerm, RdfTriple};
use crate::vocabulary::{alps, standard_pass as sp};

/// The combined models.
pub(super) struct Combined {
    pub(super) document: PassDocument,
    /// Leads from elements that are gone to those that stand for them.
    pub(super) names: HashMap<String, String>,
    pub(super) remarks: Vec<Remark>,
}

/// Something to report about one of the models itself.
pub(super) struct Remark {
    pub(super) rule: &'static str,
    pub(super) kind: RemarkKind,
    pub(super) element: PassElement,
    pub(super) message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RemarkKind {
    Error,
    NotChecked,
    Note,
}

/// The statements of a document. Their order does not matter.
type Triples = HashSet<RdfTriple>;

/// A transition that leaves a state in the combined behavior, and how deep the extension is that it comes from
/// (base: 0).
#[derive(Clone, PartialEq)]
struct Exit {
    transition: Transition,
    from: Option<Subject>,
    depth: usize,
}

/// What an extension hands over to the subject it extends.
const SUBJECT_KEEPS: &[&str] = &[
    alps::implements,
    sp::contains,
    sp::containsBehavior,
    sp::hasMessageExchange,
    sp::hasIncomingMessageExchange,
    sp::hasOutgoingMessageExchange,
];
const REFERENCE_KEEPS: &[&str] = &[alps::implements, sp::hasOutgoingTransition, sp::hasIncomingTransition];
const BEHAVIOR_KEEPS: &[&str] = &[sp::contains, sp::hasEndState];
const BEHAVIOR_ENDS: &[&str] = &[sp::hasInitialState, sp::hasEndState];

pub(super) struct Extensions {
    document: PassDocument,
    models: Vec<ProcessModel>,
    names: HashMap<String, String>,
    remarks: Vec<Remark>,
    exits: HashMap<String, Vec<Exit>>,
    /// Changes, applied to the statements one after the other.
    triples: Triples,
}

/// Whether an element is meant by one of these IRIs, IDs or labels.
pub(super) fn is_named<'n>(e: &PassElement, names: impl IntoIterator<Item = &'n str>) -> bool {
    let (id, labels) = (e.id(), e.labels());
    names.into_iter().any(|n| n == e.iri() || id.as_deref() == Some(n) || labels.iter().any(|(_, label)| label == n))
}

/// Whether a subject extends another one with normal behavior or messages, not only with macros and guards.
fn is_extension(s: &Subject) -> bool {
    s.kind() == SubjectKind::Extension && !is_provider(s)
}

/// The same models in a copy of their document. A copy always holds them.
pub(super) fn same(document: &PassDocument, models: &[ProcessModel]) -> Vec<ProcessModel> {
    let all = document.process_models();
    let find = |m: &ProcessModel| all.iter().find(|n| n.iri() == m.iri()).cloned();
    models.iter().map(|m| find(m).expect("a copy of a document holds the same models")).collect()
}

/// Combines the subjects of these models with their extensions. `without` are layers to leave out, by IRI, ID or label;
/// `targets` says for the targets of `implements` what stands for elements of the specification that are gone.
pub(super) fn combine(
    document: &PassDocument,
    models: &[ProcessModel],
    without: &[&str],
    targets: &HashMap<String, String>,
) -> Combined {
    let mut left: Vec<ModelLayer> = models.iter().flat_map(|m| m.layers()).collect();
    left.retain(|l| is_named(l, without.iter().copied()));
    let document = if left.is_empty() { document.clone() } else { without_layers(document, &left) };
    let current = same(&document, models);
    let extended = current.iter().flat_map(|m| m.subjects()).any(|s| is_extension(&s));
    let renamed = !targets.is_empty()
        && current.iter().flat_map(|m| m.elements()).any(|x| implemented(&x).iter().any(|t| targets.contains_key(t)));
    if !extended && !renamed {
        return Combined { document, names: HashMap::new(), remarks: Vec::new() };
    }
    let mut e = Extensions {
        triples: read(&document),
        document,
        models: current,
        names: HashMap::new(),
        remarks: Vec::new(),
        exits: HashMap::new(),
    };
    if extended {
        e.run();
    }
    e.triples = rename_implemented(e.triples, targets);
    // In one document, Y may link to what the extensions of X replaced.
    e.triples = rename_implemented(e.triples, &e.names);
    Combined { document: e.document.with_statements(e.triples), names: e.names, remarks: e.remarks }
}

/// A copy of a document with additional `implements` links, by the IRI of the element that gets them.
pub(super) fn with_links(document: &PassDocument, links: &[(&String, &LinkedSet<String>)]) -> PassDocument {
    let mut triples = read(document);
    for (from, targets) in links {
        triples.extend(targets.iter().map(|to| link(from, alps::implements, to)));
    }
    document.with_statements(triples)
}

/// A copy of a document in which every transition without a target leads to a placeholder of its own: where it leads is
/// open (rule B28). This holds for all behaviors of a specification, and for those of abstract subjects in other models.
/// A flow restrictor needs its target, and a target that is named but not there is a mistake.
pub(super) fn with_open_targets(
    document: &PassDocument,
    models: &[ProcessModel],
    specifications: &[ProcessModel],
) -> PassDocument {
    let mut open: OrderedMap<Transition, SubjectBehavior> = OrderedMap::new();
    for m in same(document, models) {
        let specification = specifications.iter().any(|s| s.iri() == m.iri());
        for b in m.subjects().iter().filter(|s| specification || s.is_abstract()).flat_map(|s| s.behaviors()) {
            for t in b.transitions() {
                if t.source().is_some() && t.target().is_none() && t.alps_type() != AlpsTransitionType::FlowRestrictor {
                    open.set(t, b.clone());
                }
            }
        }
    }
    if open.is_empty() {
        return document.clone();
    }
    let mut triples = read(document);
    let (target, incoming) = (RdfTerm::iri(sp::hasTargetState), RdfTerm::iri(sp::hasIncomingTransition));
    let named: HashSet<RdfTerm> = triples
        .iter()
        .filter_map(|x| {
            if x.predicate == target {
                Some(x.subject.clone())
            } else {
                (x.predicate == incoming).then(|| x.object.clone())
            }
        })
        .collect();
    for (t, b) in open.entries().filter(|(t, _)| !named.contains(t.node())) {
        let placeholder = format!("{}-open-target", t.iri());
        triples.insert(link(&placeholder, RDF_TYPE, alps::StatePlaceHolder));
        triples.insert(RdfTriple::new(
            RdfTerm::iri(&placeholder),
            RdfTerm::iri(sp::hasModelComponentLabel),
            RdfTerm::string("anywhere"),
        ));
        triples.insert(link(t.iri(), sp::hasTargetState, &placeholder));
        triples.insert(link(b.iri(), sp::contains, &placeholder));
        // Inside a path of a choice segment, it leads anywhere in this path.
        let source = t.source();
        for p in states(b) {
            if p.kind() == StateKind::ChoiceSegmentPath && p.inner_states().iter().any(|s| Some(s) == source.as_ref()) {
                triples.insert(link(p.iri(), sp::contains, &placeholder));
            }
        }
    }
    document.with_statements(triples)
}

// ---------------------------------------------------------------- statements

fn read(document: &PassDocument) -> Triples {
    document.statements_both_ways().into_iter().collect()
}

fn link(from: &str, property: &str, to: &str) -> RdfTriple {
    RdfTriple::new(RdfTerm::iri(from), RdfTerm::iri(property), RdfTerm::iri(to))
}

/// Replaces the targets of `implements`.
fn rename_implemented(triples: Triples, map: &HashMap<String, String>) -> Triples {
    if map.is_empty() {
        return triples;
    }
    let implements = RdfTerm::iri(alps::implements);
    let rename = |t: RdfTriple| {
        if t.predicate == implements && t.object.is_iri() && map.contains_key(t.object.value()) {
            let to = RdfTerm::iri(&resolve(map, &map[t.object.value()]));
            RdfTriple { object: to, ..t }
        } else {
            t
        }
    };
    triples.into_iter().map(rename).collect()
}

fn resolve(map: &HashMap<String, String>, iri: &str) -> String {
    let mut now = iri;
    for _ in 0..=map.len() {
        let Some(next) = map.get(now) else { break };
        now = next;
    }
    now.to_string()
}

/// Leaves out layers with everything that only they contain.
fn without_layers(document: &PassDocument, left: &[ModelLayer]) -> PassDocument {
    let mut triples = read(document);
    let mut inside: HashMap<RdfTerm, Vec<RdfTerm>> = HashMap::new();
    for t in &triples {
        if [sp::contains, sp::containsBehavior, sp::containsBaseBehavior].contains(&t.predicate.value()) {
            inside.entry(t.subject.clone()).or_default().push(t.object.clone());
        }
    }
    let models = document.process_models();
    let mut kept = HashSet::new();
    for l in models.iter().flat_map(|m| m.layers()) {
        if !left.iter().any(|gone| gone.iri() == l.iri()) {
            collect(l.node(), &inside, &mut kept);
        }
    }
    let mut gone = HashSet::new();
    for l in left {
        collect(l.node(), &inside, &mut gone);
    }
    // The base subject of an extension also has its behavior; what the layer holds itself goes with it.
    let mut extensions = HashSet::new();
    for s in models.iter().flat_map(|m| m.subjects()) {
        if s.extended_subject().is_some() && gone.contains(s.node()) {
            collect(s.node(), &inside, &mut extensions);
        }
    }
    gone.retain(|t| (extensions.contains(t) || !kept.contains(t)) && !models.iter().any(|m| m.node() == t));
    triples.retain(|t| !gone.contains(&t.subject) && !gone.contains(&t.object));
    document.with_statements(triples)
}

fn collect(start: &RdfTerm, inside: &HashMap<RdfTerm, Vec<RdfTerm>>, result: &mut HashSet<RdfTerm>) {
    let mut todo = vec![start];
    while let Some(t) = todo.pop() {
        if result.insert(t.clone()) {
            todo.extend(inside.get(t).into_iter().flatten());
        }
    }
}

fn depth(s: &Subject) -> usize {
    let mut seen = LinkedSet::new();
    let mut now = Some(s.clone());
    while let Some(s) = now.filter(|s| is_extension(s) && seen.insert(s.clone())) {
        now = s.extended_subject();
    }
    seen.len()
}

impl Extensions {
    /// Puts one element in the place of another: of its own statements only `keeps` remain.
    fn replace(&mut self, old: &str, by: &str, keeps: &[&str]) {
        let (old_term, by_term) = (RdfTerm::iri(old), RdfTerm::iri(by));
        let changed = |t: RdfTriple| {
            let is_old = t.object == old_term;
            if t.subject == old_term {
                keeps.contains(&t.predicate.value()).then(|| RdfTriple {
                    subject: by_term.clone(),
                    object: if is_old { by_term.clone() } else { t.object.clone() },
                    predicate: t.predicate.clone(),
                })
            } else if is_old {
                (!BEHAVIOR_ENDS.contains(&t.predicate.value()))
                    .then(|| RdfTriple { object: by_term.clone(), ..t.clone() })
            } else {
                Some(t)
            }
        };
        self.triples = std::mem::take(&mut self.triples).into_iter().filter_map(changed).collect();
        self.names.insert(old.to_string(), by.to_string());
    }

    fn remove(&mut self, iri: &str) {
        let term = RdfTerm::iri(iri);
        self.triples.retain(|t| t.subject != term && t.object != term);
    }

    // ---------------------------------------------------------------- combining

    fn run(&mut self) {
        let mut all: LinkedSet<Subject> = LinkedSet::new();
        let mut priority: HashMap<Subject, i32> = HashMap::new();
        for m in &self.models {
            all.extend(m.subjects().into_iter().filter(is_extension));
            for l in m.layers() {
                let own = l.priority().unwrap_or(i32::MAX);
                for s in l.subjects() {
                    priority.entry(s).and_modify(|p| *p = own.min(*p)).or_insert(own);
                }
            }
        }
        // First what others extend; of two for the same subject, the one with the smaller number is more important.
        let mut all = all.into_vec();
        all.sort_by(|a, b| {
            let key = |s: &Subject| (depth(s), priority.get(s).copied().unwrap_or(i32::MAX));
            key(a).cmp(&key(b)).then_with(|| cmp_ordinal(a.iri(), b.iri()))
        });
        self.check_new_messages(&all);
        for s in &all {
            self.combine(s);
        }
    }

    fn combine(&mut self, extension: &Subject) {
        let who = format!("The extension {}", quoted(extension));
        let not_combined = format!("{who} could not be combined with the subject it extends: ");
        let base = extension
            .extended_subject()
            .and_then(|b| self.subject(&resolve(&self.names, b.iri())))
            .filter(|b| !is_extension(b) && self.models.iter().any(|m| m.subjects().contains(b)));
        let Some(base) = base else {
            let message = format!("{not_combined}that one is not available.");
            return self.remark("E1", RemarkKind::NotChecked, extension, message);
        };
        let mut own = extension.behaviors();
        own.retain(|b| !is_provided(b) && !states(b).is_empty());
        let target = main_behavior(&base).filter(|b| !own.contains(b));
        if target.is_none() && !own.is_empty() {
            let message = format!("{not_combined}{} has no behavior.", quoted(&base));
            return self.remark("E1", RemarkKind::NotChecked, extension, message);
        }
        let mut references: OrderedMap<State, State> = OrderedMap::new();
        for s in own.iter().flat_map(states).filter(|s| s.kind() == StateKind::Reference) {
            let to = s
                .referenced_state()
                .map(|r| element(&r))
                .or_else(|| s.related(alps::extends).into_iter().next())
                .and_then(|r| self.document.element(&resolve(&self.names, r.iri())))
                .and_then(|r| r.cast::<State>());
            let Some(to) = to else {
                let message = format!("{not_combined}the state that {} refers to is not available.", quoted(&s));
                return self.remark("E1", RemarkKind::NotChecked, extension, message);
            };
            references.set(s, to);
        }
        for (s, to) in references.entries() {
            self.connect(extension, s, to);
        }
        for (s, to) in references.entries() {
            self.replace(s.iri(), to.iri(), REFERENCE_KEEPS);
        }
        for (b, target) in own.iter().zip(target.iter().cycle()) {
            self.replace(b.iri(), target.iri(), BEHAVIOR_KEEPS);
        }
        self.replace(extension.iri(), base.iri(), SUBJECT_KEEPS);
        self.remark("E1", RemarkKind::Note, extension, format!("{who} was combined with {}.", quoted(&base)));
    }

    fn subject(&self, iri: &str) -> Option<Subject> {
        self.document.element(iri)?.cast()
    }

    fn remark(&mut self, rule: &'static str, kind: RemarkKind, e: &PassElement, message: String) {
        self.remarks.push(Remark { rule, kind, element: e.clone(), message });
    }

    fn exits(&mut self, s: &State) -> &mut Vec<Exit> {
        let read = || {
            let own = s.outgoing_transitions().into_iter();
            own.map(|transition| Exit { transition, from: None, depth: 0 }).collect()
        };
        self.exits.entry(s.iri().to_string()).or_insert_with(read)
    }

    /// Rules E2, E3 and E5: what the transitions at a reference do to the state it refers to.
    fn connect(&mut self, extension: &Subject, reference: &State, state: &State) {
        let mut added = reference.outgoing_transitions();
        added.retain(is_flow);
        if added.is_empty() {
            return;
        }
        let who = format!("The extension {}", quoted(extension));
        if state.is_finalized() {
            let message = format!("{who} changes the exits of {}, which is finalized.", quoted(state));
            self.remark("E5", RemarkKind::Error, reference, message);
        }
        let before = self.exits(state).clone();
        let sends = state.kind() == StateKind::Send;
        if sends && added.iter().filter(|t| t.kind() == TransitionKind::Send).count() > 1 {
            let message = format!(
                "{who} gives the send state {} several send transitions, but only one is allowed.",
                quoted(state)
            );
            self.remark("E2", RemarkKind::Error, reference, message);
        }
        let depth = depth(extension);
        for t in &added {
            // A send state has only one send transition, so a new one always replaces it.
            let replaces = |old: &Transition| {
                sends && t.kind() == TransitionKind::Send && old.kind() == TransitionKind::Send
                    || self.same_condition(t, old)
            };
            let old = before
                .iter()
                .find(|e| is_flow(&e.transition) && replaces(&e.transition) && e.from.as_ref() != Some(extension));
            if let Some(Exit { from: Some(from), .. }) = old.filter(|o| o.depth == depth) {
                let message = format!(
                    "{} of {} has no effect, because {} replaces the same transition and has the higher priority.",
                    quoted(t),
                    quoted(extension),
                    quoted(from)
                );
                self.remark("E3", RemarkKind::Note, t, message);
                self.remove(t.iri());
                continue;
            }
            self.exits(state).push(Exit { transition: t.clone(), from: Some(extension.clone()), depth });
            let Some(old) = old else { continue };
            if old.transition.alps_type() == AlpsTransitionType::Finalized {
                let message = format!("{who} replaces {}, which is a final transition.", quoted(&old.transition));
                self.remark("E5", RemarkKind::Error, t, message);
            }
            let exits = self.exits(state);
            if let Some(i) = exits.iter().position(|e| e == old) {
                exits.remove(i);
            }
            if self.same_condition(t, &old.transition) {
                self.take_over(&old.transition, t);
            } else {
                self.remove(old.transition.iri());
            }
        }
    }

    /// A transition stands for an old one, so it also implements what that one did.
    fn take_over(&mut self, old: &Transition, by: &Transition) {
        let implements = RdfTerm::iri(alps::implements);
        let gone = old.node();
        let links: Vec<RdfTriple> = self
            .triples
            .iter()
            .filter(|l| l.subject == *gone && l.predicate == implements)
            .map(|l| RdfTriple { subject: by.node().clone(), ..l.clone() })
            .collect();
        self.triples.extend(links);
        self.names.insert(old.iri().to_string(), by.iri().to_string());
        self.triples.retain(|l| l.subject != *gone && (l.object != *gone || l.predicate == implements));
    }

    fn same_condition(&self, t: &Transition, old: &Transition) -> bool {
        if t.kind() != old.kind() {
            return false;
        }
        match t.kind() {
            TransitionKind::Send | TransitionKind::Receive => {
                self.now(t.message_type()) == self.now(old.message_type())
                    && self.now(t.partner()) == self.now(old.partner())
            }
            TransitionKind::Time | TransitionKind::UserCancel | TransitionKind::SendingFailed => true,
            _ => {
                let label = |t: &Transition| (!t.labels().is_empty()).then(|| strip(&t.label()).to_string());
                label(t) == label(old)
            }
        }
    }

    /// The IRI that stands for an element so far.
    fn now(&self, e: Option<impl ElementView>) -> Option<String> {
        e.map(|e| resolve(&self.names, e.as_element().iri()))
    }

    // ---------------------------------------------------------------- messages

    /// Rule E5 for messages: nothing new for finalized subjects and exchanges.
    fn check_new_messages(&mut self, extensions: &[Subject]) {
        let bases: HashMap<String, String> = extensions
            .iter()
            .filter_map(|e| Some((e.iri().to_string(), e.extended_subject()?.iri().to_string())))
            .collect();
        for m in self.models.clone() {
            let (mut on_extension_layers, mut on_others) = (HashSet::new(), HashSet::new());
            for l in m.layers() {
                let extends = l.kind() == LayerKind::Extension || l.subjects().iter().any(|s| extensions.contains(s));
                let layers = if extends { &mut on_extension_layers } else { &mut on_others };
                layers.extend(l.related(sp::contains));
            }
            let is_extension = |s: Option<Subject>| s.is_some_and(|s| extensions.contains(&s));
            let (added, others): (Vec<_>, Vec<_>) = m.elements_of::<MessageExchange>().into_iter().partition(|e| {
                is_extension(e.sender())
                    || is_extension(e.receiver())
                    || on_extension_layers.contains(e.as_element()) && !on_others.contains(e.as_element())
            });
            let end = |s: Option<Subject>| s.and_then(|s| self.subject(&resolve(&bases, s.iri())));
            let mut remarks = Vec::new();
            for e in &added {
                let (Some(from), Some(to)) = (end(e.sender()), end(e.receiver())) else { continue };
                let old: Vec<&MessageExchange> = others
                    .iter()
                    .filter(|o| o.sender().as_ref() == Some(&from) && o.receiver().as_ref() == Some(&to))
                    .collect();
                if old.iter().any(|o| o.message_type() == e.message_type()) {
                    continue;
                }
                let closed = if from.is_finalized() {
                    Some(element(&from))
                } else if to.is_finalized() {
                    Some(element(&to))
                } else {
                    old.iter().find(|o| o.has_type(alps::FinalizedMessageExchange)).map(|o| element(*o))
                };
                let Some(closed) = closed else { continue };
                let message = format!(
                    "An extension layer adds the message {} from {} to {}, but {} is finalized.",
                    e.message_type().map_or("without a name".to_string(), |m| quoted(&m)),
                    quoted(&from),
                    quoted(&to),
                    quoted(&closed)
                );
                remarks.push((e.clone(), message));
            }
            for (e, message) in remarks {
                self.remark("E5", RemarkKind::Error, &e, message);
            }
        }
    }
}
