//! Validation of a document (a port of alps.net.api's Validator, itself a port of alps.java.api's; see
//! [`Check`]). Works on the document's state behind its lock, on the graph with inferences, so links count in whichever
//! direction they are stated. Never changes the document and never calls user code.
//!
//! The STRUCTURE checks evaluate the bundled SHACL shapes. They use only a small part of SHACL (target classes, simple
//! paths, sh:minCount, sh:maxCount, sh:class, and qualified value shapes holding a sh:class), which is evaluated here
//! directly, following the SHACL specification, so validation needs no SHACL engine.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::generated::{schema, shapes};
use crate::graph::PassGraph;
use crate::internal::inference::RDF_TYPE;
use crate::internal::parsers;
use crate::internal::text::{cmp_ordinal, jena_local_name, jena_namespace};
use crate::issues::RdfFormat;
use crate::kinds::{BehaviorKind, ConditionKind, StateKind, SubjectKind, TransitionKind};
use crate::state::{Filter, State, ViewType, any, t};
use crate::term::{RdfTerm, RdfTriple, TermKind};
use crate::validation::{Check, Severity, ValidationIssue, ValidationOptions, ValidationReport};
use crate::vocabulary::{alps, standard_pass as sp};

const SH: &str = "http://www.w3.org/ns/shacl#";
const PASS_NAMESPACES: [&str; 2] = [sp::NS, alps::NS];

/// The broad kinds of element a link's range is judged by (within one, any type is accepted).
const KINDS: [&str; 23] = [
    "PASSProcessModel",
    "ModelLayer",
    "Subject",
    "SubjectBehavior",
    "State",
    "Transition",
    "TransitionCondition",
    "MessageSpecification",
    "MessageExchange",
    "PayloadDescription",
    "FunctionSpecification",
    "DataMappingFunction",
    "DataTypeDefinition",
    "InputPoolConstraint",
    "CommunicationChannel",
    "CommunicationRestriction",
    "SubjectExecutionMapping",
    "PassiveObjectLifecycle",
    "POLState",
    "POLTransition",
    "POLStateConstraint",
    "AdditionalAttribute",
    "Simple2DVisualizationPathPoint",
];

/// Kinds whose elements a model cannot do without; dangling links to them are warnings.
const CORE_KINDS: [&str; 7] = [
    sp::State,
    sp::Transition,
    sp::Subject,
    sp::SubjectBehavior,
    sp::MessageSpecification,
    sp::MessageExchange,
    sp::TransitionCondition,
];

const SEND_STATE_TRANSITIONS: [TransitionKind; 4] =
    [TransitionKind::Send, TransitionKind::SendingFailed, TransitionKind::Time, TransitionKind::UserCancel];

const RECEIVE_STATE_TRANSITIONS: [TransitionKind; 3] =
    [TransitionKind::Receive, TransitionKind::Time, TransitionKind::UserCancel];

fn only_state(v: ViewType) -> bool {
    v == ViewType::State
}

fn only_transition(v: ViewType) -> bool {
    v == ViewType::Transition
}

fn only_subject(v: ViewType) -> bool {
    v == ViewType::Subject
}

/// The tables of the ontologies and the shapes, prepared once.
struct Tables {
    defined_classes: HashSet<&'static str>,
    object_properties: HashSet<&'static str>,
    described: HashSet<&'static str>,
    /// The ranges of each property, sorted.
    ranges: HashMap<&'static str, Vec<&'static str>>,
    /// The disjoint pairs, sorted by "a b".
    disjoint: Vec<(&'static str, &'static str)>,
    shapes: Vec<Shape>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut ranges: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
        for &(p, r) in schema::RANGE {
            ranges.entry(p).or_default().push(r);
        }
        for list in ranges.values_mut() {
            list.sort_by(|a, b| cmp_ordinal(a, b));
        }
        let mut disjoint: Vec<(&'static str, &'static str)> = schema::DISJOINT_WITH.to_vec();
        disjoint.sort_by(|a, b| cmp_ordinal(&format!("{} {}", a.0, a.1), &format!("{} {}", b.0, b.1)));
        Tables {
            defined_classes: schema::CLASSES.iter().copied().collect(),
            object_properties: schema::OBJECT_PROPERTIES.iter().copied().collect(),
            described: schema::DESCRIBED.iter().copied().collect(),
            ranges,
            disjoint,
            shapes: load_shapes(),
        }
    })
}

/// Validates the document behind the lock.
pub(crate) fn validate(state: &State, options: &ValidationOptions) -> ValidationReport {
    let mut v = Validator { state, options, issues: Vec::new(), tables: tables() };
    if options.enabled() {
        if options.runs(Check::Structure) {
            v.structure();
            v.unknown_classes();
            v.ignored_numbers();
        }
        if options.runs(Check::Contradictions) {
            v.contradictions();
        }
        if options.runs(Check::LinkTypes) {
            v.link_types();
        }
        if options.runs(Check::Behavior) {
            v.behavior();
        }
        if options.runs(Check::Interaction) {
            v.interaction();
        }
    }
    let mut seen: HashSet<ValidationIssue> = HashSet::new();
    let mut unique: Vec<ValidationIssue> = v.issues.into_iter().filter(|i| seen.insert(i.clone())).collect();
    // ties (one element, several findings of a rule) by message, as the reference does
    unique.sort_by(|a, b| {
        b.severity()
            .cmp(&a.severity())
            .then_with(|| cmp_ordinal(a.rule(), b.rule()))
            .then_with(|| cmp_ordinal(a.element_iri(), b.element_iri()))
            .then_with(|| cmp_ordinal(a.message(), b.message()))
    });
    ValidationReport::new(unique)
}

struct Validator<'a> {
    state: &'a State,
    options: &'a ValidationOptions,
    issues: Vec<ValidationIssue>,
    tables: &'static Tables,
}

/// Who communicates with whom about which message, seen from the transition's subject.
struct Communication {
    subject: RdfTerm,
    partner: RdfTerm,
    message: RdfTerm,
}

impl Validator<'_> {
    fn report_element(&mut self, check: Check, rule: &str, severity: Severity, element: &RdfTerm, message: &str) {
        let message = format!("{}: {message}", self.describe(element));
        self.report(check, rule, severity, element.value(), message);
    }

    fn report(&mut self, check: Check, rule: &str, severity: Severity, iri: &str, message: String) {
        if !self.options.runs(check) || self.options.is_disabled(rule) || severity < self.options.minimum_severity() {
            return;
        }
        self.issues.push(ValidationIssue::new(severity, rule, check, iri, message));
    }

    /// What a message calls an element: its view and its ID (else the end of its IRI).
    fn describe(&self, e: &RdfTerm) -> String {
        let kind = match self.state.view(e) {
            ViewType::Element => "Element",
            v => v.name(),
        };
        let id = self.state.string_of(e, sp::hasModelComponentID).unwrap_or_else(|| local_name(e.value()).to_string());
        format!("{kind} '{id}'")
    }

    fn describe_iri(&self, iri: &str) -> String {
        match self.state.element(iri) {
            Some(e) => self.describe(&e),
            None => format!("<{iri}>"),
        }
    }

    fn has_type(&self, node: &RdfTerm, class: &str) -> bool {
        !node.is_literal() && self.state.is(node, class)
    }

    fn raw(&self) -> &PassGraph {
        self.state.raw()
    }

    fn graph(&self) -> &PassGraph {
        self.state.inferred()
    }

    fn elements(&self, f: Filter) -> Vec<RdfTerm> {
        self.state.elements(f)
    }

    // ---------------------------------------------------------------- STRUCTURE

    fn structure(&mut self) {
        let ty = t(RDF_TYPE);
        let tables = self.tables;
        for shape in &tables.shapes {
            let mut focus_nodes = self.graph().subjects(&ty, &RdfTerm::iri(&shape.target_class));
            focus_nodes.sort_by(|a, b| cmp_ordinal(a.value(), b.value()));
            for focus in focus_nodes {
                // only elements of this document, not individuals of the ontologies
                if !focus.is_iri() {
                    continue;
                }
                if !self.raw().has_subject(&focus) && self.raw().count_matches(None, None, Some(&focus)) == 0 {
                    continue;
                }
                let values = unique_values(self.graph().objects(&focus, &RdfTerm::iri(&shape.path)));
                let mut results: Vec<Option<&RdfTerm>> = Vec::new();
                let count = values.len() as i64;
                if shape.min_count.is_some_and(|m| count < m) {
                    results.push(None);
                }
                if shape.max_count.is_some_and(|m| count > m) {
                    results.push(None);
                }
                if let Some(class) = &shape.class {
                    for value in &values {
                        if !self.has_type(value, class) {
                            results.push(Some(value));
                        }
                    }
                }
                if let Some(class) = &shape.qualified_class {
                    let conforming = values.iter().filter(|v| self.has_type(v, class)).count() as i64;
                    if shape.qualified_min.is_some_and(|m| conforming < m) {
                        results.push(None);
                    }
                    if shape.qualified_max.is_some_and(|m| conforming > m) {
                        results.push(None);
                    }
                }
                for value in results {
                    let mut message = format!("{}: {}", self.describe_iri(focus.value()), shape.message);
                    if let Some(value) = value {
                        let shown =
                            if value.is_iri() { self.describe_iri(value.value()) } else { value.value().to_string() };
                        message.push_str(&format!(" (found {shown})"));
                    }
                    self.report(Check::Structure, &shape.rule, shape.severity, focus.value(), message);
                }
            }
        }
    }

    /// Types in the Standard PASS or ALPS namespace that the ontologies do not define (a typo, another version).
    fn unknown_classes(&mut self) {
        let typed = sorted_triples(self.raw().find(None, Some(&t(RDF_TYPE)), None));
        for (s, o) in typed.iter().map(|q| (&q.subject, &q.object)) {
            if !s.is_iri() || !in_pass_namespace(o) || self.tables.defined_classes.contains(o.value()) {
                continue;
            }
            let message = format!(
                "{}: is typed {}, which Standard PASS 1.1.0 and ALPS 0.9.1 do not define (in the namespace <{}>)",
                self.describe_iri(s.value()),
                jena_local_name(o.value()),
                jena_namespace(o.value())
            );
            self.report(Check::Structure, "unknown-class", Severity::Warning, s.value(), message);
        }
    }

    /// Values that should be a number but are read as none, so that nobody loses a priority without noticing. The Visio
    /// stencils write `*` for "unlimited", which is fine as a maximum or an upper bound.
    fn ignored_numbers(&mut self) {
        for e in self.state.elements(any) {
            match self.state.view(&e) {
                ViewType::ModelLayer | ViewType::SubjectBehavior | ViewType::Transition => {
                    self.check_number(&e, sp::hasPriorityNumber, false);
                }
                ViewType::Subject => self.check_number(&e, sp::hasMaximumSubjectInstanceRestriction, true),
                ViewType::TransitionCondition => {
                    self.check_number(&e, sp::hasMultiSendLowerBound, false);
                    self.check_number(&e, sp::hasMultiSendUpperBound, true);
                    self.check_number(&e, sp::hasMultiReceiveLowerBound, false);
                    self.check_number(&e, sp::hasMultiReceiveUpperBound, true);
                }
                _ => {}
            }
        }
    }

    fn check_number(&mut self, e: &RdfTerm, property: &'static str, unlimited_allowed: bool) {
        if self.state.integer_of(e, property).is_some() || unlimited_allowed && self.state.is_unlimited(e, property) {
            return;
        }
        let value = match self.state.string_of(e, property) {
            Some(text) => format!("\"{text}\""),
            None => {
                // no literal: a link, or nothing at all
                let links = self.graph().objects(e, &t(property));
                if links.is_empty() {
                    return;
                }
                let iris = links.iter().filter(|o| o.is_iri()).map(|o| o.value());
                iris.min_by(|a, b| cmp_ordinal(a, b)).map_or("a blank node".to_string(), |iri| format!("<{iri}>"))
            }
        };
        let name = jena_local_name(property);
        let message =
            format!("{name} is ignored: {value} is not a whole number in the digits 0-9 that fits into 32 bits");
        self.report_element(Check::Structure, "ignored-number", Severity::Warning, e, &message);
    }

    // ---------------------------------------------------------------- CONTRADICTIONS

    fn contradictions(&mut self) {
        let tables = self.tables;
        for e in self.elements(any) {
            for &(a, b) in &tables.disjoint {
                if self.has_type(&e, a) && self.has_type(&e, b) {
                    let message = format!(
                        "is both {} and {}, which the ontology declares disjoint",
                        jena_local_name(a),
                        jena_local_name(b)
                    );
                    self.report_element(Check::Contradictions, "disjoint-types", Severity::Error, &e, &message);
                }
            }
        }
    }

    // ---------------------------------------------------------------- LINK_TYPES

    fn link_types(&mut self) {
        let ty = t(RDF_TYPE);
        let tables = self.tables;
        for q in sorted_triples(self.raw().triples()) {
            let target = &q.object;
            let p = q.predicate.value();
            if !target.is_iri() || p == RDF_TYPE || !PASS_NAMESPACES.contains(&jena_namespace(p)) {
                continue;
            }
            if !self.tables.object_properties.contains(p) {
                continue;
            }
            let Some(subject) = q.subject.is_iri().then(|| self.state.element(q.subject.value())).flatten() else {
                continue;
            };
            let ranges: &[&str] = tables.ranges.get(p).map_or(&[], |r| r.as_slice());
            if !self.raw().has_subject(target) {
                // ontology individuals (such as send types) are described in the ontology, not the model
                if self.tables.described.contains(target.value()) {
                    continue;
                }
                // a dangling link to a core element is a broken model; to anything else (Visio's function
                // definitions, for example) it is usually a reference that was never filled in
                let core = ranges.iter().any(|r| CORE_KINDS.contains(&self.kind_of(r)));
                let message = format!(
                    "{} points to <{}>, which is not described in this document",
                    jena_local_name(p),
                    target.value()
                );
                let severity = if core { Severity::Warning } else { Severity::Info };
                self.report_element(Check::LinkTypes, "link-target-missing", severity, &subject, &message);
                continue;
            }
            let types = self.graph().objects(target, &ty);
            let has_pass_type = types.iter().any(in_pass_namespace);
            if has_pass_type
                && !types.iter().any(|t| in_pass_namespace(t) && self.tables.defined_classes.contains(t.value()))
            {
                continue; // see unknown-class
            }
            if !has_pass_type {
                let message = format!(
                    "{} points to <{}>, which has no Standard PASS or ALPS type",
                    jena_local_name(p),
                    target.value()
                );
                self.report_element(Check::LinkTypes, "link-target-unknown-type", Severity::Info, &subject, &message);
                continue;
            }
            for range in ranges {
                let expected = self.kind_of(range);
                if !self.has_type(target, expected) {
                    let message = format!(
                        "{} should point to a {}, but points to {}",
                        jena_local_name(p),
                        jena_local_name(expected),
                        self.describe_iri(target.value())
                    );
                    self.report_element(Check::LinkTypes, "link-target-kind", Severity::Warning, &subject, &message);
                }
            }
        }
    }

    /// The broad kind a range belongs to (see [`KINDS`]), or the range itself.
    fn kind_of<'r>(&self, range: &'r str) -> &'r str {
        for name in KINDS {
            for ns in PASS_NAMESPACES {
                let kind = format!("{ns}{name}");
                if let Some(&defined) = self.tables.defined_classes.get(kind.as_str())
                    && self.state.hierarchy().is_sub_class_of(range, &RdfTerm::iri(defined))
                {
                    return defined;
                }
            }
        }
        range
    }

    // ---------------------------------------------------------------- BEHAVIOR

    fn behavior(&mut self) {
        let st = self.state;
        for s in self.elements(only_state) {
            if st.enclosing_behavior(&s).is_none() {
                let rule = "state-without-behavior";
                self.report_element(Check::Behavior, rule, Severity::Error, &s, "belongs to no subject behavior");
            }
        }
        for tr in self.elements(only_transition) {
            if st.enclosing_behavior(&tr).is_none() {
                let rule = "transition-without-behavior";
                self.report_element(Check::Behavior, rule, Severity::Error, &tr, "belongs to no subject behavior");
            }
            let start = st.source(&tr).and_then(|s| st.enclosing_behavior(&s));
            let end = st.target(&tr).and_then(|s| st.enclosing_behavior(&s));
            if let (Some(start), Some(end)) = (start, end)
                && start != end
            {
                let message = "connects states of two different behaviors";
                self.report_element(Check::Behavior, "transition-crosses-behaviors", Severity::Error, &tr, message);
            }
        }
        for b in self.elements(|v| v == ViewType::SubjectBehavior) {
            self.check_states(&b);
        }
        for s in self.elements(only_subject) {
            let behaviors = st.behaviors(&s);
            if st.subject_kind(&s) == SubjectKind::FullySpecified && behaviors.is_empty() {
                let message = "is fully specified but has no behavior";
                self.report_element(Check::Behavior, "subject-without-behavior", Severity::Warning, &s, message);
            }
            let base_count = behaviors.iter().filter(|b| st.behavior_kind(b) == BehaviorKind::Base).count();
            if base_count > 1 {
                let message = format!("has {base_count} base behaviors; a subject has at most one");
                self.report_element(Check::Behavior, "subject-base-behaviors", Severity::Error, &s, &message);
            }
        }
    }

    fn check_states(&mut self, b: &RdfTerm) {
        let st = self.state;
        let states: Vec<RdfTerm> = st
            .states(b)
            .into_iter()
            .filter(|s| !st.containers(s).iter().any(|c| st.view(c) == ViewType::State))
            .collect();
        if !states.is_empty() && st.end_states(b).is_empty() && st.behavior_kind(b) != BehaviorKind::Guard {
            self.report_element(Check::Behavior, "behavior-without-end-state", Severity::Info, b, "has no end state");
        }
        let initial = st.initial_state(b);
        if initial.is_none() && !states.is_empty() {
            let message = "has states but no initial state";
            self.report_element(Check::Behavior, "behavior-without-initial-state", Severity::Error, b, message);
        }
        if let Some(initial) = initial {
            let reached = self.reachable(initial);
            for s in &states {
                if !reached.contains(s.value()) {
                    let message = "cannot be reached from the initial state of its behavior";
                    self.report_element(Check::Behavior, "state-unreachable", Severity::Warning, s, message);
                }
            }
        }
        for s in &states {
            let outgoing = st.outgoing_transitions(s);
            let kind = st.state_kind(s);
            if outgoing.is_empty() && !st.is_end_state(s) && kind != StateKind::ReturnToOrigin {
                let message = "has no outgoing transition and is not an end state";
                self.report_element(Check::Behavior, "state-dead-end", Severity::Warning, s, message);
            }
            for tr in &outgoing {
                let k = st.transition_kind(tr);
                if kind == StateKind::Send && !SEND_STATE_TRANSITIONS.contains(&k) {
                    let message = format!("leaves a send state but is a {} transition", k.constant_name());
                    self.report_element(Check::Behavior, "send-state-transition", Severity::Warning, tr, &message);
                }
                if kind == StateKind::Receive && !RECEIVE_STATE_TRANSITIONS.contains(&k) {
                    let message = format!("leaves a receive state but is a {} transition", k.constant_name());
                    self.report_element(Check::Behavior, "receive-state-transition", Severity::Warning, tr, &message);
                }
            }
        }
    }

    fn reachable(&self, start: RdfTerm) -> HashSet<String> {
        let st = self.state;
        let mut seen: HashSet<String> = HashSet::new();
        let mut todo = vec![start];
        while let Some(s) = todo.pop() {
            if !seen.insert(s.value().to_string()) {
                continue;
            }
            for tr in st.outgoing_transitions(&s) {
                if let Some(target) = st.target(&tr) {
                    todo.push(target);
                }
            }
            todo.extend(st.inner_states(&s)); // entering a state enters the states nested in it
        }
        seen
    }

    // ---------------------------------------------------------------- INTERACTION

    fn interaction(&mut self) {
        let st = self.state;
        for m in self.elements(|v| v == ViewType::ProcessModel) {
            // info only: the PASS tools do not export start subjects so far
            if st.start_subjects(&m).is_empty() && !st.model_elements(&m, only_subject).is_empty() {
                let rule = "model-without-start-subject";
                self.report_element(Check::Interaction, rule, Severity::Info, &m, "has no start subject");
            }
        }
        let transitions = self.elements(only_transition);
        let sends: Vec<&RdfTerm> =
            transitions.iter().filter(|t| st.transition_kind(t) == TransitionKind::Send).collect();
        let receives: Vec<&RdfTerm> =
            transitions.iter().filter(|t| st.transition_kind(t) == TransitionKind::Receive).collect();
        let sent: Vec<Communication> = sends.iter().flat_map(|t| self.communications(t)).collect();
        let received: Vec<Communication> = receives.iter().flat_map(|t| self.communications(t)).collect();

        for tr in &sends {
            if let Some(c) = self.communication(tr)
                && !st.behaviors(&c.partner).is_empty()
                && !self.matched(tr, &received)
            {
                let message = format!(
                    "sends {} to {}, whose behaviors never receive it from {}",
                    self.describe(&c.message),
                    self.describe(&c.partner),
                    self.describe(&c.subject)
                );
                self.report_element(Check::Interaction, "send-without-receive", Severity::Warning, tr, &message);
            }
        }
        for tr in &receives {
            if let Some(c) = self.communication(tr)
                && !st.behaviors(&c.partner).is_empty()
                && !self.matched(tr, &sent)
            {
                let message = format!(
                    "receives {} from {}, whose behaviors never send it to {}",
                    self.describe(&c.message),
                    self.describe(&c.partner),
                    self.describe(&c.subject)
                );
                self.report_element(Check::Interaction, "receive-without-send", Severity::Warning, tr, &message);
            }
        }
        for x in self.elements(|v| v == ViewType::MessageExchange) {
            let (Some(sender), Some(receiver), Some(message)) =
                (st.exchange_sender(&x), st.exchange_receiver(&x), st.exchange_message_type(&x))
            else {
                continue;
            };
            let used = sent.iter().any(|c| c.subject == sender && c.partner == receiver && c.message == message)
                || received.iter().any(|c| c.subject == receiver && c.partner == sender && c.message == message);
            if !used && (!st.behaviors(&sender).is_empty() || !st.behaviors(&receiver).is_empty()) {
                let text = "no send or receive transition exchanges this message";
                self.report_element(Check::Interaction, "exchange-unused", Severity::Info, &x, text);
            }
        }
        for condition in self.elements(|v| v == ViewType::TransitionCondition) {
            self.check_condition_exchange(&condition);
        }
    }

    fn check_condition_exchange(&mut self, condition: &RdfTerm) {
        let st = self.state;
        let Some(x) = st.condition_exchange(condition) else { return };
        let mut problems: Vec<String> = Vec::new();
        if let (Some(message), Some(x_message)) = (st.condition_message_type(condition), st.exchange_message_type(&x))
            && message != x_message
        {
            problems.push(format!(
                "its message is {}, the exchange's {}",
                self.describe(&message),
                self.describe(&x_message)
            ));
        }
        let partner_in_exchange = match st.condition_kind(condition) {
            ConditionKind::Send => st.exchange_receiver(&x),
            ConditionKind::Receive => st.exchange_sender(&x),
            _ => None,
        };
        if let (Some(partner), Some(in_exchange)) = (st.condition_partner(condition), partner_in_exchange)
            && !self.same(&partner, &in_exchange)
        {
            problems.push(format!(
                "its partner is {}, the exchange's {}",
                self.describe(&partner),
                self.describe(&in_exchange)
            ));
        }
        if !problems.is_empty() {
            let message = format!("disagrees with its message exchange {}: {}", self.describe(&x), problems.join("; "));
            let rule = "condition-exchange-mismatch";
            self.report_element(Check::Interaction, rule, Severity::Error, condition, &message);
        }
    }

    fn communication(&self, tr: &RdfTerm) -> Option<Communication> {
        let st = self.state;
        let subject = st.enclosing_behavior(tr).and_then(|b| st.behavior_subject(&b))?;
        let partner = st.transition_partner(tr)?;
        let message = st.transition_message_type(tr)?;
        Some(Communication { subject, partner, message })
    }

    /// The same for every subject that lists the behavior: an extension and the subject it extends may both do.
    fn communications(&self, tr: &RdfTerm) -> Vec<Communication> {
        let st = self.state;
        let (Some(b), Some(partner), Some(message)) =
            (st.enclosing_behavior(tr), st.transition_partner(tr), st.transition_message_type(tr))
        else {
            return Vec::new();
        };
        let owners = st.behavior_owners(&b).into_iter();
        owners.map(|subject| Communication { subject, partner: partner.clone(), message: message.clone() }).collect()
    }

    /// Whether the partner of a transition has a transition for the same message with one of the transition's subjects.
    fn matched(&self, tr: &RdfTerm, list: &[Communication]) -> bool {
        self.communications(tr).iter().any(|c| self.matches(&c.partner, &c.subject, &c.message, list))
    }

    fn matches(&self, subject: &RdfTerm, partner: &RdfTerm, message: &RdfTerm, list: &[Communication]) -> bool {
        list.iter().any(|c| &c.message == message && self.same(&c.subject, subject) && self.same(&c.partner, partner))
    }

    /// The same subject, or one an interface subject stands for.
    fn same(&self, a: &RdfTerm, b: &RdfTerm) -> bool {
        let st = self.state;
        a == b || st.referenced_subject(a).as_ref() == Some(b) || st.referenced_subject(b).as_ref() == Some(a)
    }
}

// ---------------------------------------------------------------- helpers

/// The part after the last '#' or '/', unless that is empty (then the whole IRI).
fn local_name(iri: &str) -> &str {
    match iri.rfind(['#', '/']) {
        Some(cut) if cut < iri.len() - 1 => &iri[cut + 1..],
        _ => iri,
    }
}

/// Whether a term is an IRI whose namespace (as Jena splits it) is that of Standard PASS or ALPS.
fn in_pass_namespace(term: &RdfTerm) -> bool {
    term.is_iri() && PASS_NAMESPACES.contains(&jena_namespace(term.value()))
}

/// Statements in a fixed order (by subject, predicate and object), so that findings that tie are always in the same
/// order. (The other libraries keep the order of their graphs.)
fn sorted_triples(mut triples: Vec<RdfTriple>) -> Vec<RdfTriple> {
    triples.sort_by(|a, b| {
        cmp_terms(&a.subject, &b.subject)
            .then_with(|| cmp_terms(&a.predicate, &b.predicate))
            .then_with(|| cmp_terms(&a.object, &b.object))
    });
    triples
}

/// A fixed order of terms: by value, then kind, datatype and language.
fn cmp_terms(a: &RdfTerm, b: &RdfTerm) -> Ordering {
    cmp_ordinal(a.value(), b.value())
        .then_with(|| (a.kind() as u8).cmp(&(b.kind() as u8)))
        .then_with(|| cmp_ordinal(a.datatype(), b.datatype()))
        .then_with(|| cmp_ordinal(a.language(), b.language()))
}

/// The distinct values, a literal counted once per lexical form and datatype (whatever its language), sorted by
/// value.
fn unique_values(mut terms: Vec<RdfTerm>) -> Vec<RdfTerm> {
    terms.sort_by(cmp_terms);
    let mut seen: HashSet<(TermKind, String, String)> = HashSet::new();
    terms
        .into_iter()
        .filter(|t| {
            let datatype = if t.is_literal() { t.datatype().to_string() } else { String::new() };
            seen.insert((t.kind(), t.value().to_string(), datatype))
        })
        .collect()
}

// ---------------------------------------------------------------- the SHACL shapes

struct Shape {
    rule: String,
    target_class: String,
    path: String,
    min_count: Option<i64>,
    max_count: Option<i64>,
    class: Option<String>,
    qualified_class: Option<String>,
    qualified_min: Option<i64>,
    qualified_max: Option<i64>,
    severity: Severity,
    message: String,
}

fn load_shapes() -> Vec<Shape> {
    let parsed = parsers::parse(shapes::TURTLE, RdfFormat::Turtle, "urn:alps:shapes").expect("the bundled shapes");
    let graph = PassGraph::from_triples(parsed.triples);
    let value = |s: &RdfTerm, p: &str| -> Option<RdfTerm> {
        graph
            .objects(s, &RdfTerm::iri(&format!("{SH}{p}")))
            .into_iter()
            .min_by(|a, b| cmp_ordinal(a.value(), b.value()))
    };
    let number = |s: &RdfTerm, p: &str| value(s, p).map(|v| v.value().trim().parse::<i64>().expect("a count"));
    let mut subjects = graph.subjects(&RdfTerm::iri(RDF_TYPE), &RdfTerm::iri(&format!("{SH}PropertyShape")));
    subjects.sort_by(|a, b| cmp_ordinal(a.value(), b.value()));
    subjects
        .iter()
        .map(|s| {
            let qualified = value(s, "qualifiedValueShape");
            let severity = value(s, "severity").map_or(format!("{SH}Violation"), |v| v.value().to_string());
            Shape {
                rule: if s.is_iri() { local_name(s.value()).to_string() } else { "shape".to_string() },
                target_class: value(s, "targetClass").expect("sh:targetClass").value().to_string(),
                path: value(s, "path").expect("sh:path").value().to_string(),
                min_count: number(s, "minCount"),
                max_count: number(s, "maxCount"),
                class: value(s, "class").map(|v| v.value().to_string()),
                qualified_class: qualified.and_then(|q| value(&q, "class")).map(|v| v.value().to_string()),
                qualified_min: number(s, "qualifiedMinCount"),
                qualified_max: number(s, "qualifiedMaxCount"),
                severity: if severity.ends_with("#Info") {
                    Severity::Info
                } else if severity.ends_with("#Warning") {
                    Severity::Warning
                } else {
                    Severity::Error
                },
                message: value(s, "message").map_or(String::new(), |v| v.value().to_string()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_bundled_shapes() {
        let shapes = &tables().shapes;
        assert_eq!(shapes.len(), 31);
        let source = shapes.iter().find(|s| s.rule == "transition-source").expect("transition-source");
        assert_eq!(source.min_count, Some(1));
        assert_eq!(source.max_count, Some(1));
        assert_eq!(source.class.as_deref(), Some(sp::State));
        assert_eq!(source.severity, Severity::Error);
        assert!(shapes.iter().any(|s| s.qualified_class.is_some()));
    }

    #[test]
    fn names_like_the_reference() {
        assert_eq!(local_name("http://x/y#z"), "z");
        assert_eq!(local_name("http://x/y/"), "http://x/y/");
        assert!(in_pass_namespace(&RdfTerm::iri(sp::State)));
        assert!(in_pass_namespace(&RdfTerm::iri(sp::NS))); // Jena: the namespace and an empty local name
        assert!(!in_pass_namespace(&RdfTerm::iri(&format!("{}1Subject", sp::NS))));
    }
}
