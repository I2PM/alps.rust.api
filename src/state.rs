//! The state of a document behind its lock: the raw and the inferred graph, the hierarchy, and every operation of the
//! element views, done on IRIs. The public handles ([`crate::PassDocument`], [`crate::PassElement`], ...) lock the
//! document, call one of these operations and wrap the result; nothing here calls user code.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::graph::PassGraph;
use crate::internal::inference::{Hierarchy, RDF_TYPE, is_hierarchy_property};
use crate::internal::text::{cmp_ordinal, js_trim, local_name};
use crate::kinds::{
    AlpsTransitionType, BehaviorKind, ConditionKind, LayerKind, StateKind, SubjectKind, TransitionKind, kind_of,
};
use crate::term::{RdfTerm, RdfTriple, TermBuild};
use crate::vocabulary::{alps, standard_pass as sp};

const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const OWL_NAMED_INDIVIDUAL: &str = "http://www.w3.org/2002/07/owl#NamedIndividual";

/// Which view an element gets: the one registered for its most specific type. Later versions may add views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ViewType {
    /// A [`ProcessModel`](crate::ProcessModel) (pass:PASSProcessModel).
    ProcessModel,
    /// A [`ModelLayer`](crate::ModelLayer) (alps:ModelLayer).
    ModelLayer,
    /// A [`Subject`](crate::Subject) (pass:Subject).
    Subject,
    /// A [`SubjectBehavior`](crate::SubjectBehavior) (pass:SubjectBehavior).
    SubjectBehavior,
    /// A [`State`](crate::State) (pass:State).
    State,
    /// A [`Transition`](crate::Transition) (pass:Transition).
    Transition,
    /// A [`TransitionCondition`](crate::TransitionCondition) (pass:TransitionCondition).
    TransitionCondition,
    /// A [`MessageExchange`](crate::MessageExchange) (pass:MessageExchange).
    MessageExchange,
    /// A [`MessageSpecification`](crate::MessageSpecification) (pass:MessageSpecification).
    MessageSpecification,
    /// Any other element: only the generic [`PassElement`](crate::PassElement).
    Element,
}

impl ViewType {
    /// The name of the view's Rust type.
    pub fn name(self) -> &'static str {
        match self {
            ViewType::ProcessModel => "ProcessModel",
            ViewType::ModelLayer => "ModelLayer",
            ViewType::Subject => "Subject",
            ViewType::SubjectBehavior => "SubjectBehavior",
            ViewType::State => "State",
            ViewType::Transition => "Transition",
            ViewType::TransitionCondition => "TransitionCondition",
            ViewType::MessageExchange => "MessageExchange",
            ViewType::MessageSpecification => "MessageSpecification",
            ViewType::Element => "PassElement",
        }
    }
}

const VIEW_TYPES: [(&str, ViewType); 9] = [
    (sp::PASSProcessModel, ViewType::ProcessModel),
    (alps::ModelLayer, ViewType::ModelLayer),
    (sp::Subject, ViewType::Subject),
    (sp::SubjectBehavior, ViewType::SubjectBehavior),
    (sp::State, ViewType::State),
    (sp::Transition, ViewType::Transition),
    (sp::TransitionCondition, ViewType::TransitionCondition),
    (sp::MessageExchange, ViewType::MessageExchange),
    (sp::MessageSpecification, ViewType::MessageSpecification),
];

/// Which views a lookup keeps (C#'s `OfType<T>`).
pub(crate) type Filter = fn(ViewType) -> bool;

pub(crate) fn any(_: ViewType) -> bool {
    true
}

pub(crate) fn is_container(v: ViewType) -> bool {
    matches!(v, ViewType::ProcessModel | ViewType::ModelLayer)
}

macro_rules! only {
    ($v:ident) => {
        (|v| v == ViewType::$v) as Filter
    };
}

thread_local! {
    static TERMS: RefCell<HashMap<&'static str, RdfTerm>> = RefCell::new(HashMap::new());
}

/// The term of a vocabulary IRI, shared.
pub(crate) fn t(iri: &'static str) -> RdfTerm {
    TERMS.with(|m| m.borrow_mut().entry(iri).or_insert_with(|| RdfTerm::iri(iri)).clone())
}

const CONTAINMENT: [&str; 3] = [sp::contains, sp::containsBehavior, sp::containsBaseBehavior];

/// Sorts by IRI (ordinal) and removes duplicates.
fn unique(mut list: Vec<RdfTerm>) -> Vec<RdfTerm> {
    list.sort_by(|a, b| cmp_ordinal(a.value(), b.value()));
    list.dedup();
    list
}

pub(crate) struct State {
    raw: PassGraph,
    inferred: PassGraph,
    hierarchy: Arc<Hierarchy>,
    views: RefCell<HashMap<RdfTerm, ViewType, TermBuild>>,
    base_iri: String,
}

impl State {
    pub(crate) fn new(raw: PassGraph, base_iri: String) -> Self {
        let hierarchy = Hierarchy::for_graph(&raw);
        let inferred = hierarchy.materialize(&raw);
        State { raw, inferred, hierarchy, views: RefCell::new(HashMap::default()), base_iri }
    }

    pub(crate) fn raw(&self) -> &PassGraph {
        &self.raw
    }

    pub(crate) fn inferred(&self) -> &PassGraph {
        &self.inferred
    }

    /// The class and property hierarchies of the ontologies and the document.
    pub(crate) fn hierarchy(&self) -> &Hierarchy {
        &self.hierarchy
    }

    // ---------------------------------------------------------------- changes

    /// Everything is computed again: after hierarchy statements, and after direct changes of the raw graph.
    fn recompute(&mut self) {
        self.hierarchy = Hierarchy::for_graph(&self.raw);
        self.inferred = self.hierarchy.materialize(&self.raw);
        self.views.get_mut().clear();
    }

    /// A statement added directly (not through the views): the inferences, hierarchy and views are recomputed.
    pub(crate) fn add_direct(&mut self, s: &RdfTerm, p: &RdfTerm, o: &RdfTerm) -> bool {
        let added = self.raw.add_unchecked(s.clone(), p.clone(), o.clone());
        if added {
            self.recompute();
        }
        added
    }

    /// A statement removed directly (not through the views): the inferences, hierarchy and views are recomputed.
    pub(crate) fn remove_direct(&mut self, s: &RdfTerm, p: &RdfTerm, o: &RdfTerm) -> bool {
        let removed = self.raw.remove_unchecked(s, p, o);
        if removed {
            self.recompute();
        }
        removed
    }

    /// Adds a statement. It only adds what it entails itself, so the inferences are extended instead of recomputed;
    /// hierarchy statements change the hierarchy itself and need the full recomputation.
    pub(crate) fn add(&mut self, s: &RdfTerm, p: &RdfTerm, o: &RdfTerm) {
        if !self.raw.add_unchecked(s.clone(), p.clone(), o.clone()) {
            return;
        }
        if is_hierarchy_property(p.value()) {
            self.recompute();
            return;
        }
        self.hierarchy.infer_from(&RdfTriple::new(s.clone(), p.clone(), o.clone()), &mut self.inferred);
        // a new type changes the view of that element only
        if p.value() == RDF_TYPE {
            self.views.get_mut().remove(s);
        }
    }

    /// Removes a statement; what it entailed is withdrawn unless another statement still entails it.
    pub(crate) fn remove(&mut self, s: &RdfTerm, p: &RdfTerm, o: &RdfTerm) {
        if self.raw.remove_unchecked(s, p, o) {
            self.withdrawn(&[RdfTriple::new(s.clone(), p.clone(), o.clone())]);
        }
    }

    /// Every removal of raw statements ends here: the inferences lose what only the removed statements entailed;
    /// hierarchy statements change the hierarchy itself and recompute everything.
    fn withdrawn(&mut self, removed: &[RdfTriple]) {
        if removed.is_empty() {
            return;
        }
        if removed.iter().any(|q| is_hierarchy_property(q.predicate.value())) {
            self.recompute();
            return;
        }
        self.hierarchy.withdraw(removed, &self.raw, &mut self.inferred);
        let views = self.views.get_mut();
        for q in removed {
            if q.predicate.value() == RDF_TYPE {
                views.remove(&q.subject);
            }
        }
    }

    /// Removes `subject prop object` (`None`: any) in every form the document states it: directly, with a
    /// sub-property, or in the inverse direction. Otherwise the inference would bring it back.
    pub(crate) fn remove_links(&mut self, subject: Option<&RdfTerm>, prop: &str, obj: Option<&RdfTerm>) {
        let mut removed = Vec::new();
        for stated in self.raw.predicates() {
            for e in self.hierarchy.entailed(&stated).iter() {
                if e.property.value() != prop {
                    continue;
                }
                if !e.inverse {
                    removed.extend(self.raw.find(subject, Some(&stated), obj));
                } else if obj.is_none_or(|o| !o.is_literal()) {
                    removed.extend(self.raw.find(obj, Some(&stated), subject));
                }
            }
        }
        for q in &removed {
            self.raw.remove_unchecked(&q.subject, &q.predicate, &q.object);
        }
        // nothing removed (such as clearing the source of a new transition): the inferences stay valid
        self.withdrawn(&removed);
    }

    fn new_iri(&self, id: &str) -> String {
        let local: String =
            id.chars().map(|c| if c == '_' || c == '.' || c == '-' || c.is_alphanumeric() { c } else { '_' }).collect();
        let b = &self.base_iri;
        if b.ends_with('#') || b.ends_with('/') { format!("{b}{local}") } else { format!("{b}#{local}") }
    }

    /// `base_id` itself if no element has its IRI yet, else `base_id_2`, `base_id_3` and so on.
    fn fresh_id(&self, base_id: &str) -> String {
        let mut id = base_id.to_string();
        let mut n = 2;
        while self.raw.mentions(&RdfTerm::iri(&self.new_iri(&id))) {
            id = format!("{base_id}_{n}");
            n += 1;
        }
        id
    }

    /// A new element with the given type and hasModelComponentID.
    pub(crate) fn create_element(&mut self, id: &str, type_iri: &str) -> Result<RdfTerm> {
        let node = RdfTerm::iri(&self.new_iri(id));
        if self.raw.has_subject(&node) {
            return Err(Error::InvalidOperation(format!("An element with IRI {} already exists", node.value())));
        }
        self.add(&node, &t(RDF_TYPE), &t(OWL_NAMED_INDIVIDUAL));
        self.add(&node, &t(RDF_TYPE), &RdfTerm::iri(type_iri));
        self.add(&node, &t(sp::hasModelComponentID), &RdfTerm::string(id));
        Ok(node)
    }

    fn link(&mut self, from: &RdfTerm, prop: &'static str, to: &RdfTerm) {
        self.add(from, &t(prop), to);
    }

    /// Replaces all links of prop with one to target; `None` only removes them.
    fn set_link(&mut self, node: &RdfTerm, prop: &'static str, target: Option<&RdfTerm>) {
        self.remove_links(Some(node), prop, None);
        if let Some(target) = target {
            self.link(node, prop, target);
        }
    }

    pub(crate) fn set_string(&mut self, node: &RdfTerm, prop: &'static str, value: Option<&str>) {
        self.remove_links(Some(node), prop, None);
        if let Some(v) = value {
            self.add(node, &t(prop), &RdfTerm::string(v));
        }
    }

    pub(crate) fn set_integer(&mut self, node: &RdfTerm, prop: &'static str, value: Option<i32>, datatype: &str) {
        self.remove_links(Some(node), prop, None);
        if let Some(v) = value {
            self.add(node, &t(prop), &RdfTerm::literal(&v.to_string(), Some(&format!("{XSD}{datatype}"))));
        }
    }

    /// Replaces all values of a property with one literal; `None` removes the values.
    pub(crate) fn set_value(&mut self, node: &RdfTerm, prop: &str, value: Option<&str>, datatype: Option<&str>) {
        self.remove_links(Some(node), prop, None);
        if let Some(v) = value {
            self.add(node, &RdfTerm::iri(prop), &RdfTerm::literal(v, datatype));
        }
    }

    /// Sets the label for one language ("" for untagged), replacing any previous label in that language.
    pub(crate) fn set_label(&mut self, node: &RdfTerm, text: Option<&str>, language: &str) {
        let p = t(sp::hasModelComponentLabel);
        let old: Vec<RdfTerm> = self
            .raw
            .objects_iter(node, &p)
            .filter(|l| l.is_literal() && l.language().eq_ignore_ascii_case(language))
            .cloned()
            .collect();
        for l in old {
            self.remove(node, &p, &l);
        }
        if let Some(text) = text {
            self.add(node, &p, &RdfTerm::lang_literal(text, language));
        }
    }

    // ---------------------------------------------------------------- reading

    /// The view an element gets: the one registered for its most specific type.
    pub(crate) fn view(&self, node: &RdfTerm) -> ViewType {
        if let Some(&v) = self.views.borrow().get(node) {
            return v;
        }
        let ty = t(RDF_TYPE);
        let matching: Vec<(&str, ViewType)> =
            VIEW_TYPES.iter().copied().filter(|(class, _)| self.inferred.contains(node, &ty, &t(class))).collect();
        let mut view = ViewType::Element;
        for &(class, v) in &matching {
            if !matching.iter().any(|&(o, _)| o != class && self.hierarchy.is_sub_class_of(o, &t(class))) {
                view = v;
                break;
            }
        }
        self.views.borrow_mut().insert(node.clone(), view);
        view
    }

    /// Whether the element has this type, directly or through the class hierarchy.
    pub(crate) fn is(&self, node: &RdfTerm, class: &str) -> bool {
        self.inferred.contains(node, &t(RDF_TYPE), &RdfTerm::iri(class))
    }

    fn is_v(&self, node: &RdfTerm, class: &'static str) -> bool {
        self.inferred.contains(node, &t(RDF_TYPE), &t(class))
    }

    /// The elements this one points to with a property (from either stated end), sorted by IRI.
    pub(crate) fn objects_of(&self, node: &RdfTerm, prop: &RdfTerm, f: Filter) -> Vec<RdfTerm> {
        unique(self.inferred.objects_iter(node, prop).filter(|o| o.is_iri() && f(self.view(o))).cloned().collect())
    }

    fn objects(&self, node: &RdfTerm, prop: &'static str, f: Filter) -> Vec<RdfTerm> {
        self.objects_of(node, &t(prop), f)
    }

    fn object(&self, node: &RdfTerm, prop: &'static str, f: Filter) -> Option<RdfTerm> {
        self.objects(node, prop, f).into_iter().next()
    }

    fn subjects(&self, node: &RdfTerm, prop: &'static str, f: Filter) -> Vec<RdfTerm> {
        unique(self.inferred.subjects_iter(&t(prop), node).filter(|s| s.is_iri() && f(self.view(s))).cloned().collect())
    }

    fn union(lists: impl IntoIterator<Item = Vec<RdfTerm>>) -> Vec<RdfTerm> {
        unique(lists.into_iter().flatten().collect())
    }

    fn literals_of<'a>(&'a self, node: &RdfTerm, prop: &RdfTerm) -> impl Iterator<Item = &'a RdfTerm> + 'a {
        self.inferred.objects_iter(node, prop).filter(|o| o.is_literal())
    }

    /// The lexical forms of all literal values of a property, sorted.
    pub(crate) fn values(&self, node: &RdfTerm, prop: &RdfTerm) -> Vec<String> {
        let mut v: Vec<String> = self.literals_of(node, prop).map(|l| l.value().to_string()).collect();
        v.sort_by(|a, b| cmp_ordinal(a, b));
        v
    }

    pub(crate) fn string_of(&self, node: &RdfTerm, prop: &'static str) -> Option<String> {
        self.literals_of(node, &t(prop)).map(RdfTerm::value).min_by(|a, b| cmp_ordinal(a, b)).map(str::to_string)
    }

    pub(crate) fn integer_of(&self, node: &RdfTerm, prop: &'static str) -> Option<i32> {
        let text = self.string_of(node, prop)?;
        let trimmed = js_trim(&text);
        let body = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        trimmed.strip_prefix('+').unwrap_or(trimmed).parse::<i32>().ok()
    }

    /// Whether the value is `*`, with white space around it as for a number.
    pub(crate) fn is_unlimited(&self, node: &RdfTerm, prop: &'static str) -> bool {
        self.string_of(node, prop).is_some_and(|text| js_trim(&text) == "*")
    }

    /// All labels (hasModelComponentLabel) by language tag ("" for none); per language the smallest text.
    pub(crate) fn labels(&self, node: &RdfTerm) -> Vec<(String, String)> {
        let mut all: Vec<&RdfTerm> = self.literals_of(node, &t(sp::hasModelComponentLabel)).collect();
        all.sort_by(|a, b| cmp_ordinal(a.value(), b.value()));
        let mut result: Vec<(String, String)> = Vec::new();
        for l in all {
            if !result.iter().any(|(lang, _)| lang == l.language()) {
                result.push((l.language().to_string(), l.value().to_string()));
            }
        }
        result.sort_by(|a, b| cmp_ordinal(&a.0, &b.0));
        result
    }

    /// The label to show: English if present, else untagged, else any.
    pub(crate) fn label(&self, node: &RdfTerm) -> Option<String> {
        let labels = self.labels(node);
        if let Some((_, v)) = labels.iter().find(|(k, _)| k == "en" || k.starts_with("en-")) {
            return Some(v.clone());
        }
        if let Some((_, v)) = labels.iter().find(|(k, _)| k.is_empty()) {
            return Some(v.clone());
        }
        labels.into_iter().next().map(|(_, v)| v)
    }

    /// The IRIs of the types stated for this element in the document, sorted.
    pub(crate) fn type_iris(&self, node: &RdfTerm) -> Vec<String> {
        let mut v: Vec<String> =
            self.raw.objects_iter(node, &t(RDF_TYPE)).filter(|o| o.is_iri()).map(|o| o.value().to_string()).collect();
        v.sort_by(|a, b| cmp_ordinal(a, b));
        v.dedup();
        v
    }

    /// All literal values the document states for this element, by property IRI (both sorted).
    pub(crate) fn literals(&self, node: &RdfTerm) -> Vec<(String, Vec<String>)> {
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        for q in self.raw.find(Some(node), None, None) {
            if q.object.is_literal() {
                map.entry(q.predicate.value().to_string()).or_default().push(q.object.value().to_string());
            }
        }
        let mut result: Vec<(String, Vec<String>)> = map
            .into_iter()
            .map(|(k, mut v)| {
                v.sort_by(|a, b| cmp_ordinal(a, b));
                (k, v)
            })
            .collect();
        result.sort_by(|a, b| cmp_ordinal(&a.0, &b.0));
        result
    }

    /// The elements that contain this one directly (contains, belongsTo, containsBehavior).
    pub(crate) fn containers(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        Self::union(CONTAINMENT.iter().map(|&p| self.subjects(node, p, any)).chain([self.objects(
            node,
            sp::belongsTo,
            any,
        )]))
    }

    /// The parts this element contains directly.
    pub(crate) fn parts(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        Self::union(CONTAINMENT.iter().map(|&p| self.objects(node, p, any)).chain([self.subjects(
            node,
            sp::belongsTo,
            any,
        )]))
    }

    /// All elements that contain this one, directly or indirectly, nearest first.
    pub(crate) fn ancestors(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        let mut seen: HashSet<RdfTerm, TermBuild> = HashSet::default();
        let mut result = Vec::new();
        let mut todo: std::collections::VecDeque<RdfTerm> = self.containers(node).into();
        while let Some(e) = todo.pop_front() {
            if &e == node || !seen.insert(e.clone()) {
                continue;
            }
            todo.extend(self.containers(&e));
            result.push(e);
        }
        result
    }

    fn enclosing(&self, node: &RdfTerm, f: Filter) -> Option<RdfTerm> {
        self.ancestors(node).into_iter().find(|e| f(self.view(e)))
    }

    // ---------------------------------------------------------------- the document

    /// The elements described in this document (with statements of their own) that pass the filter, sorted.
    pub(crate) fn elements(&self, f: Filter) -> Vec<RdfTerm> {
        let list: Vec<RdfTerm> = self
            .inferred
            .subjects_iter(&t(RDF_TYPE), &t(sp::PASSProcessModelElement))
            .filter(|n| n.is_iri() && self.raw.has_subject(n) && f(self.view(n)))
            .cloned()
            .collect();
        unique(list)
    }

    /// The element with this IRI, if the document has a PASS element there.
    pub(crate) fn element(&self, iri: &str) -> Option<RdfTerm> {
        let node = RdfTerm::iri(iri);
        self.is_v(&node, sp::PASSProcessModelElement).then_some(node)
    }

    /// The element whose hasModelComponentID equals the id and that passes the filter; with several, the one with
    /// the smallest IRI.
    pub(crate) fn element_by_id(&self, id: &str, f: Filter) -> Option<RdfTerm> {
        let mut best: Option<RdfTerm> = None;
        for s in self.raw.find(None, Some(&t(sp::hasModelComponentID)), None) {
            if !s.subject.is_iri() || !s.object.is_literal() || s.object.value() != id || !f(self.view(&s.subject)) {
                continue;
            }
            if best.as_ref().is_none_or(|b| cmp_ordinal(s.subject.value(), b.value()).is_lt()) {
                best = Some(s.subject);
            }
        }
        best
    }

    /// The label of any resource (rdfs:label, else hasModelComponentLabel).
    pub(crate) fn label_of(&self, iri: &str) -> Option<String> {
        let node = RdfTerm::iri(iri);
        for p in [RDFS_LABEL, sp::hasModelComponentLabel] {
            let found = self
                .raw
                .objects_iter(&node, &RdfTerm::iri(p))
                .filter(|o| o.is_literal())
                .map(RdfTerm::value)
                .min_by(|a, b| cmp_ordinal(a, b));
            if let Some(v) = found {
                return Some(v.to_string());
            }
        }
        None
    }

    pub(crate) fn create_process_model(&mut self, id: &str) -> Result<RdfTerm> {
        self.create_element(id, sp::PASSProcessModel)
    }

    // ---------------------------------------------------------------- deleting

    /// Elements that must be deleted together with this one, beyond the parts it contains.
    fn dependents(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        match self.view(node) {
            // everything inside the model goes with it, even elements another container shares
            ViewType::ProcessModel => self.model_elements(node, any),
            ViewType::Subject => Self::union([self.incoming_exchanges(node), self.outgoing_exchanges(node)]),
            ViewType::State => {
                let mut result = Self::union([self.outgoing_transitions(node), self.incoming_transitions(node)]);
                // an Action groups a state with its outgoing transitions; without the state it is meaningless
                result.extend(self.containers(node).into_iter().filter(|c| self.is_v(c, sp::Action)));
                result
            }
            ViewType::Transition => {
                // only take the condition along if no other transition uses it
                match self.condition(node) {
                    Some(c) if self.subjects(&c, sp::hasTransitionCondition, only!(Transition)).len() == 1 => vec![c],
                    _ => Vec::new(),
                }
            }
            ViewType::MessageSpecification => Self::union([self.exchanges_of_message(node), self.payloads(node)]),
            _ => Vec::new(),
        }
    }

    /// Removes an element, the parts only it contains and its dependents, and every statement about them.
    pub(crate) fn delete(&mut self, element: &RdfTerm) {
        let outside: HashSet<RdfTerm, TermBuild> = self.ancestors(element).into_iter().collect();
        let mut doomed: HashSet<RdfTerm, TermBuild> = HashSet::default();
        doomed.insert(element.clone());
        let mut order = vec![element.clone()];
        let mut changed = true;
        while changed {
            changed = false;
            for d in order.clone() {
                for dependent in self.dependents(&d) {
                    if doomed.insert(dependent.clone()) {
                        order.push(dependent);
                        changed = true;
                    }
                }
                for part in self.parts(&d) {
                    if doomed.contains(&part) || outside.contains(&part) {
                        continue;
                    }
                    if self.containers(&part).iter().all(|c| doomed.contains(c) || outside.contains(c)) {
                        doomed.insert(part.clone());
                        order.push(part);
                        changed = true;
                    }
                }
            }
        }
        let mut removed = Vec::new();
        let views = self.views.get_mut();
        for node in &order {
            removed.extend(self.raw.find(Some(node), None, None));
            removed.extend(self.raw.find(None, None, Some(node)));
            views.remove(node);
        }
        for q in &removed {
            self.raw.remove_unchecked(&q.subject, &q.predicate, &q.object);
        }
        self.withdrawn(&removed);
    }

    // ---------------------------------------------------------------- containers

    /// The model's or layer's subjects (a model: all, also through layers).
    pub(crate) fn container_subjects(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        if self.view(node) == ViewType::ProcessModel {
            self.model_elements(node, only!(Subject))
        } else {
            self.objects(node, sp::contains, only!(Subject))
        }
    }

    pub(crate) fn container_message_specifications(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        if self.view(node) == ViewType::ProcessModel {
            self.model_elements(node, only!(MessageSpecification))
        } else {
            self.objects(node, sp::contains, only!(MessageSpecification))
        }
    }

    pub(crate) fn container_message_exchanges(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        if self.view(node) == ViewType::ProcessModel {
            self.model_elements(node, only!(MessageExchange))
        } else {
            self.objects(node, sp::contains, only!(MessageExchange))
        }
    }

    pub(crate) fn contents(&self, node: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(node, sp::contains, any)
    }

    fn create_part(&mut self, container: &RdfTerm, id: &str, type_iri: &str) -> Result<RdfTerm> {
        let part = self.create_element(id, type_iri)?;
        self.link(container, sp::contains, &part);
        // PASS tools list an element created in a layer in its process model, too
        for model in self.subjects(container, sp::contains, only!(ProcessModel)) {
            self.link(&model, sp::contains, &part);
        }
        Ok(part)
    }

    pub(crate) fn create_subject(&mut self, container: &RdfTerm, id: &str, kind: SubjectKind) -> Result<RdfTerm> {
        let class = kind.class_iri().unwrap_or(sp::Subject);
        self.create_part(container, id, class)
    }

    pub(crate) fn create_message_specification(&mut self, container: &RdfTerm, id: &str) -> Result<RdfTerm> {
        self.create_part(container, id, sp::MessageSpecification)
    }

    pub(crate) fn create_message_exchange(
        &mut self,
        container: &RdfTerm,
        id: &str,
        sender: &RdfTerm,
        receiver: &RdfTerm,
        message: &RdfTerm,
    ) -> Result<RdfTerm> {
        let exchange = self.create_part(container, id, sp::MessageExchange)?;
        self.set_sender(&exchange, Some(sender));
        self.set_receiver(&exchange, Some(receiver));
        self.set_link(&exchange, sp::hasMessageType, Some(message));
        Ok(exchange)
    }

    // ---------------------------------------------------------------- process models and layers

    /// All elements in this model, directly or through layers and behaviors, sorted by IRI.
    pub(crate) fn model_elements(&self, model: &RdfTerm, f: Filter) -> Vec<RdfTerm> {
        let mut seen: HashSet<RdfTerm, TermBuild> = HashSet::default();
        seen.insert(model.clone());
        let mut todo = vec![model.clone()];
        let mut result = Vec::new();
        while let Some(next) = todo.pop() {
            for part in self.parts(&next) {
                if !seen.insert(part.clone()) {
                    continue;
                }
                if f(self.view(&part)) {
                    result.push(part.clone());
                }
                todo.push(part);
            }
        }
        unique(result)
    }

    pub(crate) fn layers(&self, model: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(model, sp::contains, only!(ModelLayer))
    }

    pub(crate) fn start_subjects(&self, model: &RdfTerm) -> Vec<RdfTerm> {
        let starts: Vec<RdfTerm> =
            self.container_subjects(model).into_iter().filter(|s| self.is_start_subject(s)).collect();
        Self::union([self.objects(model, sp::hasStartSubject, only!(Subject)), starts])
    }

    pub(crate) fn create_layer(&mut self, model: &RdfTerm, id: &str, kind: LayerKind) -> Result<RdfTerm> {
        // The PASS tools number the layers of a model 1, 2, ... in the order they are created.
        let priority = self.layers(model).iter().map(|l| self.priority(l).unwrap_or(0)).max().unwrap_or(0) + 1;
        let layer = self.create_element(id, kind.class_iri().unwrap_or(alps::ModelLayer))?;
        self.link(model, sp::contains, &layer);
        self.set_priority(&layer, Some(priority));
        Ok(layer)
    }

    pub(crate) fn layer_kind(&self, layer: &RdfTerm) -> LayerKind {
        kind_of(LayerKind::ALL, LayerKind::class_iri, |c| self.is(layer, c), LayerKind::Standard)
    }

    pub(crate) fn enclosing_model(&self, node: &RdfTerm) -> Option<RdfTerm> {
        self.enclosing(node, only!(ProcessModel))
    }

    pub(crate) fn priority(&self, node: &RdfTerm) -> Option<i32> {
        self.integer_of(node, sp::hasPriorityNumber)
    }

    pub(crate) fn extended_layers(&self, layer: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(layer, alps::extends, only!(ModelLayer))
    }

    pub(crate) fn guarded_layers(&self, layer: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(layer, alps::guardsLayer, only!(ModelLayer))
    }

    // ---------------------------------------------------------------- subjects

    pub(crate) fn subject_kind(&self, s: &RdfTerm) -> SubjectKind {
        kind_of(SubjectKind::ALL, SubjectKind::class_iri, |c| self.is(s, c), SubjectKind::Other)
    }

    pub(crate) fn is_start_subject(&self, s: &RdfTerm) -> bool {
        self.is_v(s, sp::StartSubject) || !self.subjects(s, sp::hasStartSubject, only!(ProcessModel)).is_empty()
    }

    pub(crate) fn set_start_subject(&mut self, s: &RdfTerm, value: bool) {
        if value {
            self.add(s, &t(RDF_TYPE), &t(sp::StartSubject));
            if let Some(model) = self.enclosing_model(s) {
                self.link(&model, sp::hasStartSubject, s);
            }
        } else {
            self.remove(s, &t(RDF_TYPE), &t(sp::StartSubject));
            self.remove_links(None, sp::hasStartSubject, Some(s));
        }
    }

    pub(crate) fn maximum_instances(&self, s: &RdfTerm) -> Option<i32> {
        self.integer_of(s, sp::hasMaximumSubjectInstanceRestriction)
    }

    pub(crate) fn set_maximum_instances(&mut self, s: &RdfTerm, value: Option<i32>) {
        self.set_integer(s, sp::hasMaximumSubjectInstanceRestriction, value, "nonNegativeInteger");
    }

    pub(crate) fn set_priority(&mut self, node: &RdfTerm, value: Option<i32>) {
        self.set_integer(node, sp::hasPriorityNumber, value, "positiveInteger");
    }

    pub(crate) fn behaviors(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(SubjectBehavior);
        Self::union([
            self.objects(s, sp::containsBaseBehavior, f),
            self.objects(s, sp::containsBehavior, f),
            self.subjects(s, sp::belongsTo, f),
        ])
    }

    pub(crate) fn base_behavior(&self, s: &RdfTerm) -> Option<RdfTerm> {
        self.object(s, sp::containsBaseBehavior, only!(SubjectBehavior))
    }

    pub(crate) fn create_behavior(&mut self, s: &RdfTerm, id: &str, kind: BehaviorKind, name: &str) -> Result<RdfTerm> {
        if kind == BehaviorKind::Base && self.base_behavior(s).is_some() {
            return Err(Error::InvalidOperation(format!("{name} already has a base behavior")));
        }
        let containers: Vec<RdfTerm> = self.containers(s).into_iter().filter(|c| is_container(self.view(c))).collect();
        let behavior = self.create_element(id, kind.class_iri().unwrap_or(sp::SubjectBehavior))?;
        self.link(s, sp::containsBehavior, &behavior);
        if kind == BehaviorKind::Base {
            self.link(s, sp::containsBaseBehavior, &behavior);
        }
        // PASS tools also list behaviors in the layers and models that hold the subject
        for c in containers {
            self.link(&c, sp::contains, &behavior);
        }
        self.set_priority(&behavior, Some(1)); // as the PASS tools write it
        Ok(behavior)
    }

    pub(crate) fn incoming_exchanges(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(MessageExchange);
        Self::union([self.objects(s, sp::hasIncomingMessageExchange, f), self.subjects(s, sp::hasReceiver, f)])
    }

    pub(crate) fn outgoing_exchanges(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(MessageExchange);
        Self::union([self.objects(s, sp::hasOutgoingMessageExchange, f), self.subjects(s, sp::hasSender, f)])
    }

    pub(crate) fn extended_subject(&self, s: &RdfTerm) -> Option<RdfTerm> {
        self.object(s, alps::extends, only!(Subject))
    }

    pub(crate) fn set_extended_subject(&mut self, s: &RdfTerm, target: Option<&RdfTerm>) {
        self.set_link(s, alps::extends, target);
    }

    pub(crate) fn implemented_subjects(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(s, alps::implements, only!(Subject))
    }

    pub(crate) fn referenced_subject(&self, s: &RdfTerm) -> Option<RdfTerm> {
        self.object(s, sp::references, only!(Subject))
    }

    pub(crate) fn set_referenced_subject(&mut self, s: &RdfTerm, target: Option<&RdfTerm>) {
        self.set_link(s, sp::references, target);
    }

    pub(crate) fn members(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(s, sp::contains, only!(Subject))
    }

    // ---------------------------------------------------------------- behaviors

    pub(crate) fn behavior_kind(&self, b: &RdfTerm) -> BehaviorKind {
        let kind = kind_of(BehaviorKind::ALL, BehaviorKind::class_iri, |c| self.is(b, c), BehaviorKind::Other);
        if kind == BehaviorKind::Other && !self.subjects(b, sp::containsBaseBehavior, only!(Subject)).is_empty() {
            return BehaviorKind::Base;
        }
        kind
    }

    /// The subject a behavior belongs to. Tools also list the behavior of an extension in the subject it extends, for
    /// tools that only know standard PASS: it belongs to the extension then.
    pub(crate) fn behavior_subject(&self, b: &RdfTerm) -> Option<RdfTerm> {
        let owners = self.behavior_owners(b);
        if owners.len() < 2 {
            return owners.into_iter().next();
        }
        let extended: Vec<RdfTerm> =
            owners.iter().filter_map(|s| self.extended_subject(s).filter(|e| e != s)).collect();
        let mut outermost: Vec<&RdfTerm> = owners.iter().filter(|s| !extended.contains(s)).collect();
        if outermost.is_empty() {
            outermost = owners.iter().collect(); // subjects extending each other
        }
        outermost.iter().find(|s| self.is_extension(s)).or(outermost.first()).map(|s| (*s).clone())
    }

    fn is_extension(&self, s: &RdfTerm) -> bool {
        matches!(
            self.subject_kind(s),
            SubjectKind::Extension | SubjectKind::GuardExtension | SubjectKind::MacroExtension
        ) || self.extended_subject(s).is_some()
    }

    /// All subjects that list a behavior: an extension and the subject it extends may both do.
    pub(crate) fn behavior_owners(&self, b: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(Subject);
        Self::union([
            self.objects(b, sp::belongsTo, f),
            self.subjects(b, sp::containsBehavior, f),
            self.subjects(b, sp::containsBaseBehavior, f),
        ])
    }

    pub(crate) fn states(&self, b: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(State);
        Self::union([self.objects(b, sp::contains, f), self.subjects(b, sp::belongsTo, f)])
    }

    pub(crate) fn transitions(&self, b: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(Transition);
        Self::union([self.objects(b, sp::contains, f), self.subjects(b, sp::belongsTo, f)])
    }

    pub(crate) fn initial_state(&self, b: &RdfTerm) -> Option<RdfTerm> {
        self.object(b, sp::hasInitialState, only!(State))
            .or_else(|| self.states(b).into_iter().find(|s| self.is_initial_state(s)))
    }

    pub(crate) fn end_states(&self, b: &RdfTerm) -> Vec<RdfTerm> {
        let ends: Vec<RdfTerm> = self.states(b).into_iter().filter(|s| self.is_end_state(s)).collect();
        Self::union([self.objects(b, sp::hasEndState, only!(State)), ends])
    }

    pub(crate) fn guarded_states(&self, b: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(b, sp::guardsState, only!(State))
    }

    pub(crate) fn guarded_behaviors(&self, b: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(b, sp::guardsBehavior, only!(SubjectBehavior))
    }

    pub(crate) fn create_state(&mut self, b: &RdfTerm, id: &str, kind: StateKind) -> Result<RdfTerm> {
        if kind == StateKind::Other {
            return Err(Error::InvalidArgument(
                "Choose a specific state kind; Other has no ontology class to create".to_string(),
            ));
        }
        let first = self.initial_state(b).is_none();
        let state = self.create_element(id, kind.class_iri().unwrap_or(sp::State))?;
        self.link(b, sp::contains, &state);
        if first {
            self.set_initial_state(&state, true, "")?;
        }
        Ok(state)
    }

    pub(crate) fn create_transition(
        &mut self,
        b: &RdfTerm,
        id: &str,
        source: &RdfTerm,
        target: &RdfTerm,
        kind: Option<TransitionKind>,
    ) -> Result<RdfTerm> {
        let k = kind.unwrap_or_else(|| match self.state_kind(source) {
            StateKind::Send => TransitionKind::Send,
            StateKind::Receive => TransitionKind::Receive,
            _ => TransitionKind::Do,
        });
        let class = if k == TransitionKind::Time {
            sp::DayTimeTimerTransition
        } else {
            k.class_iri().unwrap_or(sp::Transition)
        };
        let transition = self.create_element(id, class)?;
        self.link(b, sp::contains, &transition);
        self.set_source(&transition, Some(source));
        self.set_target(&transition, Some(target));
        Ok(transition)
    }

    // ---------------------------------------------------------------- states

    pub(crate) fn state_kind(&self, s: &RdfTerm) -> StateKind {
        kind_of(StateKind::ALL, StateKind::class_iri, |c| self.is(s, c), StateKind::Other)
    }

    pub(crate) fn enclosing_behavior(&self, node: &RdfTerm) -> Option<RdfTerm> {
        self.enclosing(node, only!(SubjectBehavior))
    }

    pub(crate) fn is_initial_state(&self, s: &RdfTerm) -> bool {
        self.is_v(s, sp::InitialStateOfBehavior)
            || !self.subjects(s, sp::hasInitialState, only!(SubjectBehavior)).is_empty()
    }

    /// `name`: the state's name for the error message.
    pub(crate) fn set_initial_state(&mut self, s: &RdfTerm, value: bool, name: &str) -> Result<()> {
        if value {
            let behavior = self
                .enclosing_behavior(s)
                .ok_or_else(|| Error::InvalidOperation(format!("{name} belongs to no behavior")))?;
            for other in self.states(&behavior) {
                if &other != s && self.is_initial_state(&other) {
                    self.set_initial_state(&other, false, name)?;
                }
            }
            self.remove_links(Some(&behavior), sp::hasInitialState, None);
            self.add(s, &t(RDF_TYPE), &t(sp::InitialStateOfBehavior));
            self.link(&behavior, sp::hasInitialState, s);
            self.remove_links(Some(s), sp::isInitialStateOf, None);
            self.link(s, sp::isInitialStateOf, &behavior);
        } else {
            self.remove(s, &t(RDF_TYPE), &t(sp::InitialStateOfBehavior));
            self.remove_links(None, sp::hasInitialState, Some(s));
            self.remove_links(Some(s), sp::isInitialStateOf, None);
        }
        Ok(())
    }

    pub(crate) fn is_end_state(&self, s: &RdfTerm) -> bool {
        self.is_v(s, sp::EndState) || !self.subjects(s, sp::hasEndState, only!(SubjectBehavior)).is_empty()
    }

    pub(crate) fn set_end_state(&mut self, s: &RdfTerm, value: bool, name: &str) -> Result<()> {
        if value {
            let behavior = self
                .enclosing_behavior(s)
                .ok_or_else(|| Error::InvalidOperation(format!("{name} belongs to no behavior")))?;
            self.add(s, &t(RDF_TYPE), &t(sp::EndState));
            self.link(&behavior, sp::hasEndState, s);
        } else {
            self.remove(s, &t(RDF_TYPE), &t(sp::EndState));
            self.remove_links(None, sp::hasEndState, Some(s));
            self.remove_links(Some(s), sp::isEndStateOf, None);
        }
        Ok(())
    }

    pub(crate) fn outgoing_transitions(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(Transition);
        Self::union([self.objects(s, sp::hasOutgoingTransition, f), self.subjects(s, sp::hasSourceState, f)])
    }

    pub(crate) fn incoming_transitions(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(Transition);
        Self::union([self.objects(s, sp::hasIncomingTransition, f), self.subjects(s, sp::hasTargetState, f)])
    }

    pub(crate) fn function_specification(&self, s: &RdfTerm) -> Option<RdfTerm> {
        self.object(s, sp::hasFunctionSpecification, any)
    }

    pub(crate) fn macro_behavior(&self, s: &RdfTerm) -> Option<RdfTerm> {
        self.object(s, sp::referencesMacroBehavior, only!(SubjectBehavior))
    }

    pub(crate) fn referenced_state(&self, s: &RdfTerm) -> Option<RdfTerm> {
        self.object(s, sp::references, only!(State))
    }

    pub(crate) fn inner_states(&self, s: &RdfTerm) -> Vec<RdfTerm> {
        let f = only!(State);
        Self::union([self.objects(s, sp::contains, f), self.subjects(s, sp::belongsTo, f)])
    }

    pub(crate) fn initial_inner_state(&self, s: &RdfTerm) -> Option<RdfTerm> {
        self.object(s, sp::hasInitialState, only!(State))
    }

    // ---------------------------------------------------------------- transitions and conditions

    pub(crate) fn transition_kind(&self, tr: &RdfTerm) -> TransitionKind {
        kind_of(TransitionKind::ALL, TransitionKind::class_iri, |c| self.is(tr, c), TransitionKind::Other)
    }

    pub(crate) fn alps_type(&self, tr: &RdfTerm) -> AlpsTransitionType {
        kind_of(AlpsTransitionType::ALL, AlpsTransitionType::class_iri, |c| self.is(tr, c), AlpsTransitionType::None)
    }

    pub(crate) fn source(&self, tr: &RdfTerm) -> Option<RdfTerm> {
        let f = only!(State);
        Self::union([self.objects(tr, sp::hasSourceState, f), self.subjects(tr, sp::hasOutgoingTransition, f)])
            .into_iter()
            .next()
    }

    pub(crate) fn target(&self, tr: &RdfTerm) -> Option<RdfTerm> {
        let f = only!(State);
        Self::union([self.objects(tr, sp::hasTargetState, f), self.subjects(tr, sp::hasIncomingTransition, f)])
            .into_iter()
            .next()
    }

    /// Removes both directions of the old link, then writes the direction PASS tools write.
    pub(crate) fn set_source(&mut self, tr: &RdfTerm, state: Option<&RdfTerm>) {
        self.remove_links(Some(tr), sp::hasSourceState, None);
        self.remove_links(None, sp::hasOutgoingTransition, Some(tr));
        if let Some(s) = state {
            self.link(tr, sp::hasSourceState, s);
        }
    }

    pub(crate) fn set_target(&mut self, tr: &RdfTerm, state: Option<&RdfTerm>) {
        self.remove_links(Some(tr), sp::hasTargetState, None);
        self.remove_links(None, sp::hasIncomingTransition, Some(tr));
        if let Some(s) = state {
            self.link(tr, sp::hasTargetState, s);
        }
    }

    pub(crate) fn condition(&self, tr: &RdfTerm) -> Option<RdfTerm> {
        self.object(tr, sp::hasTransitionCondition, only!(TransitionCondition))
    }

    pub(crate) fn transition_message_type(&self, tr: &RdfTerm) -> Option<RdfTerm> {
        self.condition(tr).and_then(|c| self.condition_message_type(&c))
    }

    pub(crate) fn transition_partner(&self, tr: &RdfTerm) -> Option<RdfTerm> {
        self.condition(tr).and_then(|c| self.condition_partner(&c))
    }

    pub(crate) fn transition_timeout(&self, tr: &RdfTerm) -> Option<String> {
        self.condition(tr).and_then(|c| self.condition_timeout(&c))
    }

    pub(crate) fn condition_kind(&self, c: &RdfTerm) -> ConditionKind {
        kind_of(ConditionKind::ALL, ConditionKind::class_iri, |k| self.is(c, k), ConditionKind::Other)
    }

    pub(crate) fn condition_transition(&self, c: &RdfTerm) -> Option<RdfTerm> {
        self.subjects(c, sp::hasTransitionCondition, only!(Transition)).into_iter().next()
    }

    pub(crate) fn condition_message_type(&self, c: &RdfTerm) -> Option<RdfTerm> {
        let f = only!(MessageSpecification);
        Self::union([
            self.objects(c, sp::requiresSendingOfMessage, f),
            self.objects(c, sp::requiresReceptionOfMessage, f),
        ])
        .into_iter()
        .next()
    }

    pub(crate) fn condition_partner(&self, c: &RdfTerm) -> Option<RdfTerm> {
        let f = only!(Subject);
        Self::union([self.objects(c, sp::requiresMessageSentTo, f), self.objects(c, sp::requiresMessageSentFrom, f)])
            .into_iter()
            .next()
    }

    pub(crate) fn condition_exchange(&self, c: &RdfTerm) -> Option<RdfTerm> {
        self.object(c, sp::requiresPerformedMessageExchange, only!(MessageExchange))
    }

    /// The timeout as written (the first time value property that has a value).
    pub(crate) fn condition_timeout(&self, c: &RdfTerm) -> Option<String> {
        const TIME_VALUES: [&str; 8] = [
            sp::hasDayTimeDurationTimeOutTime,
            sp::hasYearMonthDurationTimeOutTime,
            sp::hasBusinessDayDurationTimeOutTime,
            sp::hasDurationTimeOutTime,
            sp::hasCalendarBasedFrequencyOrDate,
            sp::hasTimeBasedReoccuranceFrequencyOrDate,
            sp::hasReoccuranceFrequenyOrDate,
            sp::hasTimeValue,
        ];
        TIME_VALUES.iter().find_map(|&p| self.string_of(c, p))
    }

    pub(crate) fn multi_lower_bound(&self, c: &RdfTerm) -> Option<i32> {
        self.integer_of(c, sp::hasMultiSendLowerBound).or_else(|| self.integer_of(c, sp::hasMultiReceiveLowerBound))
    }

    pub(crate) fn multi_upper_bound(&self, c: &RdfTerm) -> Option<i32> {
        self.integer_of(c, sp::hasMultiSendUpperBound).or_else(|| self.integer_of(c, sp::hasMultiReceiveUpperBound))
    }

    /// Sets what a send or receive transition sends or receives, and to or from whom. `name`: the transition's name
    /// for messages.
    pub(crate) fn set_message(
        &mut self,
        tr: &RdfTerm,
        partner: Option<&RdfTerm>,
        message: Option<&RdfTerm>,
        name: &str,
    ) -> Result<()> {
        let kind = self.transition_kind(tr);
        if kind != TransitionKind::Send && kind != TransitionKind::Receive {
            return Err(Error::InvalidOperation(format!(
                "{name} is a {} transition; only send and receive transitions carry messages",
                kind.constant_name()
            )));
        }
        let send = kind == TransitionKind::Send;
        let condition = self
            .condition_of_type(tr, if send { sp::SendTransitionCondition } else { sp::ReceiveTransitionCondition })?;
        self.set_link(
            &condition,
            if send { sp::requiresSendingOfMessage } else { sp::requiresReceptionOfMessage },
            message,
        );
        self.set_link(&condition, if send { sp::requiresMessageSentTo } else { sp::requiresMessageSentFrom }, partner);
        let behavior = self.enclosing_behavior(tr);
        let own = behavior.as_ref().and_then(|b| self.behavior_subject(b));
        let mut exchange = None;
        if let (Some(own), Some(partner), Some(message)) = (own, partner, message) {
            // a message exchange of another subject listing the behavior (the extended one) serves as well
            let mut owners = vec![own.clone()];
            owners.extend(behavior.iter().flat_map(|b| self.behavior_owners(b)));
            exchange = owners.iter().find_map(|s| {
                if send { self.find_exchange(s, partner, message) } else { self.find_exchange(partner, s, message) }
            });
            if exchange.is_none() {
                let (sender, receiver) = if send { (&own, partner) } else { (partner, &own) };
                exchange = Some(self.create_exchange(sender, receiver, message)?);
            }
        }
        self.set_link(&condition, sp::requiresPerformedMessageExchange, exchange.as_ref());
        Ok(())
    }

    /// Sets the timeout of a time transition, as an ISO 8601 day-time duration (e.g. "PT2H30M").
    pub(crate) fn set_timeout(&mut self, tr: &RdfTerm, duration: &str, name: &str) -> Result<()> {
        let kind = self.transition_kind(tr);
        if kind != TransitionKind::Time {
            return Err(Error::InvalidOperation(format!(
                "{name} is a {} transition; only time transitions have timeouts",
                kind.constant_name()
            )));
        }
        let condition = self.condition_of_type(tr, sp::DayTimeTimerTransitionCondition)?;
        self.set_value(
            &condition,
            sp::hasDayTimeDurationTimeOutTime,
            Some(duration),
            Some("http://www.w3.org/2001/XMLSchema#dayTimeDuration"),
        );
        Ok(())
    }

    fn condition_of_type(&mut self, tr: &RdfTerm, type_iri: &str) -> Result<RdfTerm> {
        if let Some(existing) = self.condition(tr) {
            return Ok(existing);
        }
        let id = self.string_of(tr, sp::hasModelComponentID).unwrap_or_else(|| tr.value().to_string());
        let base_id = format!("{}_condition", local_name(&id));
        let fresh = self.fresh_id(&base_id);
        let condition = self.create_element(&fresh, type_iri)?;
        self.link(tr, sp::hasTransitionCondition, &condition);
        if let Some(b) = self.enclosing_behavior(tr) {
            self.link(&b, sp::contains, &condition);
        }
        Ok(condition)
    }

    fn id_or_iri(&self, node: &RdfTerm) -> String {
        self.string_of(node, sp::hasModelComponentID).unwrap_or_else(|| node.value().to_string())
    }

    fn find_exchange(&self, sender: &RdfTerm, receiver: &RdfTerm, message: &RdfTerm) -> Option<RdfTerm> {
        self.outgoing_exchanges(sender).into_iter().find(|e| {
            self.exchange_receiver(e).as_ref() == Some(receiver)
                && self.exchange_message_type(e).as_ref() == Some(message)
        })
    }

    fn create_exchange(&mut self, sender: &RdfTerm, receiver: &RdfTerm, message: &RdfTerm) -> Result<RdfTerm> {
        // create it where the sending subject lives, preferring its layer over the whole model (a stable sort)
        let mut homes: Vec<(usize, RdfTerm)> = self
            .containers(sender)
            .into_iter()
            .map(|c| (if self.view(&c) == ViewType::ModelLayer { 0 } else { 1 }, c))
            .collect();
        homes.sort_by_key(|h| h.0);
        let home = homes.into_iter().map(|(_, c)| c).find(|c| is_container(self.view(c))).ok_or_else(|| {
            Error::InvalidOperation(format!("Subject({}) is in no process model or layer", sender.value()))
        })?;
        let id = format!(
            "{}_from_{}_to_{}",
            local_name(&self.id_or_iri(message)),
            local_name(&self.id_or_iri(sender)),
            local_name(&self.id_or_iri(receiver))
        );
        let id = self.fresh_id(&id);
        self.create_message_exchange(&home, &id, sender, receiver, message)
    }

    // ---------------------------------------------------------------- messages

    pub(crate) fn payloads(&self, m: &RdfTerm) -> Vec<RdfTerm> {
        self.objects(m, sp::containsPayloadDescription, any)
    }

    pub(crate) fn exchanges_of_message(&self, m: &RdfTerm) -> Vec<RdfTerm> {
        self.subjects(m, sp::hasMessageType, only!(MessageExchange))
    }

    pub(crate) fn exchange_sender(&self, x: &RdfTerm) -> Option<RdfTerm> {
        let f = only!(Subject);
        Self::union([self.objects(x, sp::hasSender, f), self.subjects(x, sp::hasOutgoingMessageExchange, f)])
            .into_iter()
            .next()
    }

    pub(crate) fn exchange_receiver(&self, x: &RdfTerm) -> Option<RdfTerm> {
        let f = only!(Subject);
        Self::union([self.objects(x, sp::hasReceiver, f), self.subjects(x, sp::hasIncomingMessageExchange, f)])
            .into_iter()
            .next()
    }

    pub(crate) fn exchange_message_type(&self, x: &RdfTerm) -> Option<RdfTerm> {
        self.object(x, sp::hasMessageType, only!(MessageSpecification))
    }

    pub(crate) fn set_sender(&mut self, x: &RdfTerm, s: Option<&RdfTerm>) {
        self.remove_links(Some(x), sp::hasSender, None);
        self.remove_links(None, sp::hasOutgoingMessageExchange, Some(x));
        if let Some(s) = s {
            self.link(x, sp::hasSender, s);
        }
    }

    pub(crate) fn set_receiver(&mut self, x: &RdfTerm, s: Option<&RdfTerm>) {
        self.remove_links(Some(x), sp::hasReceiver, None);
        self.remove_links(None, sp::hasIncomingMessageExchange, Some(x));
        if let Some(s) = s {
            self.link(x, sp::hasReceiver, s);
        }
    }

    pub(crate) fn set_message_type(&mut self, x: &RdfTerm, m: Option<&RdfTerm>) {
        self.set_link(x, sp::hasMessageType, m);
    }

    /// Statements of the hierarchy and inverse links, for saving.
    pub(crate) fn with_inverse_links(&self) -> PassGraph {
        self.hierarchy.with_inverse_links(&self.raw)
    }
}
