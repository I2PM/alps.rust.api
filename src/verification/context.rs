//! The two models, the links between them and the findings so far. X is the specification, Y the implementing model.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::behavior_check::states;
use super::exchange::Exchange;
use super::extensions::{Remark, RemarkKind};
use super::finding::{Finding, FindingElement, Mode, Severity};
use super::guard::Guard;
use super::linked_set::LinkedSet;
use super::messages::Messages;
use super::names::{self, quoted};
use super::subject_check::is_provider;
use crate::element::{ElementView, PassElement, ProcessModel, State, Subject, SubjectBehavior, Transition};
use crate::generated::schema;
use crate::internal::text::cmp_ordinal;
use crate::kinds::BehaviorKind;
use crate::state::ViewType;
use crate::vocabulary::{alps, standard_pass as sp};

pub(super) struct Context {
    pub(super) x: ProcessModel,
    pub(super) y: ProcessModel,
    pub(super) mode: Mode,
    /// Further specifications that are checked too, each on its own (C1).
    others: Vec<ProcessModel>,
    pub(super) messages: Messages,
    x_elements: HashMap<String, PassElement>,
    findings: RefCell<Vec<Finding>>,
    reported: RefCell<HashSet<Reported>>,
    /// Pairs of behaviors already compared, so that a macro called twice is compared once.
    pub(super) compared: RefCell<HashSet<Vec<String>>>,
    /// What [`Context::implemented_provided`] has found.
    provided: RefCell<HashMap<String, Rc<LinkedSet<String>>>>,
}

/// A finding without its example run: the rule, the severity, the elements and the message.
type Reported = (&'static str, Severity, String, String, String);

/// An element as one of X (first) or of Y.
pub(super) fn sided(spec: bool, e: &PassElement) -> (Option<&PassElement>, Option<&PassElement>) {
    if spec { (Some(e), None) } else { (None, Some(e)) }
}

/// The IRIs an element implements. Not [`Subject::implemented_subjects`]: that leaves out targets that are not in the
/// same document.
pub(super) fn implemented(e: &PassElement) -> LinkedSet<String> {
    e.related(alps::implements).iter().map(names::iri_of).collect()
}

/// Whether a behavior is a macro or a guard, which can end by returning to where it came from.
pub(super) fn is_provided(b: &SubjectBehavior) -> bool {
    b.kind() == BehaviorKind::Macro || Guard::is_guard(b)
}

/// Namespaces in Java's string order.
fn sorted<V>(map: HashMap<String, V>) -> Vec<(String, V)> {
    let mut result: Vec<(String, V)> = map.into_iter().collect();
    result.sort_by(|a, b| cmp_ordinal(&a.0, &b.0));
    result
}

impl Context {
    pub(super) fn new(x: ProcessModel, y: ProcessModel, mode: Mode, others: Vec<ProcessModel>) -> Self {
        let mut x_elements = HashMap::from([(x.iri().to_string(), x.as_element().clone())]);
        x_elements.extend(x.elements().into_iter().map(|e| (e.iri().to_string(), e)));
        Context {
            messages: Messages::new(&x, &y, &others),
            x,
            y,
            mode,
            others,
            x_elements,
            findings: RefCell::default(),
            reported: RefCell::default(),
            compared: RefCell::default(),
            provided: RefCell::default(),
        }
    }

    // ---------------------------------------------------------------- findings

    pub(super) fn add_with_run(
        &self,
        rule: &'static str,
        severity: Severity,
        in_x: Option<&PassElement>,
        in_y: Option<&PassElement>,
        message: String,
        path: Vec<String>,
    ) {
        // Comparing a macro for several callers shows the same problem again.
        let iri = |e: Option<&PassElement>| e.map_or(String::new(), names::iri_of);
        if !self.reported.borrow_mut().insert((rule, severity, iri(in_x), iri(in_y), message.clone())) {
            return;
        }
        self.findings.borrow_mut().push(Finding {
            rule,
            severity,
            in_specification: in_x.map(FindingElement::of),
            in_implementation: in_y.map(FindingElement::of),
            message,
            path,
        });
    }

    pub(super) fn add(
        &self,
        rule: &'static str,
        severity: Severity,
        in_x: Option<&PassElement>,
        in_y: Option<&PassElement>,
        message: String,
    ) {
        self.add_with_run(rule, severity, in_x, in_y, message, Vec::new());
    }

    /// An error about an element of X and one of Y.
    pub(super) fn error(&self, rule: &'static str, in_x: &PassElement, in_y: &PassElement, message: String) {
        self.add(rule, Severity::Error, Some(in_x), Some(in_y), message);
    }

    pub(super) fn add_remark(&self, r: &Remark, spec: bool) {
        let (in_x, in_y) = sided(spec, &r.element);
        match r.kind {
            RemarkKind::Error => self.add(r.rule, Severity::of_model(spec), in_x, in_y, r.message.clone()),
            RemarkKind::NotChecked => self.not_supported(spec, &r.element, &r.message),
            RemarkKind::Note => self.add(r.rule, Severity::Note, in_x, in_y, r.message.clone()),
        }
    }

    pub(super) fn into_findings(self) -> Vec<Finding> {
        self.findings.into_inner()
    }

    // ---------------------------------------------------------------- links

    pub(super) fn in_x(&self, iri: &str) -> Option<&PassElement> {
        self.x_elements.get(iri)
    }

    pub(super) fn in_x_as<T: ElementView>(&self, iri: &str) -> Option<T> {
        self.in_x(iri).and_then(PassElement::cast)
    }

    /// Rule M5 for all links of Y.
    pub(super) fn check_links(&self) {
        let own = names::namespace(self.x.iri());
        let mut foreign: HashMap<String, Vec<PassElement>> = HashMap::new();
        let mut all = self.y.elements();
        all.push(self.y.as_element().clone());
        for e in &all {
            for iri in implemented(e) {
                let namespace = names::namespace(&iri);
                if let Some(target) = self.in_x(&iri) {
                    if sort(e) != sort(target) {
                        let (e_name, target_name) = (quoted(e), quoted(target));
                        self.error(
                            "M5",
                            target,
                            e,
                            format!("{e_name} ({}) cannot implement {target_name} ({}).", sort(e), sort(target)),
                        );
                    }
                } else if namespace == own {
                    let what = format!("{} implements <{iri}>, which does not exist in the specification.", quoted(e));
                    self.unknown("M5", e, what);
                } else {
                    foreign.entry(namespace.to_string()).or_default().push(e.clone());
                }
            }
        }
        for o in &self.others {
            foreign.remove(names::namespace(o.iri()));
        }
        for (namespace, elements) in sorted(foreign) {
            let message = format!(
                "{} link(s) point to elements of <{namespace}>, which is not available, for example from {}. They \
                 cannot be checked.",
                elements.len(),
                quoted(&elements[0])
            );
            self.unknown("M5", &elements[0], message);
        }
    }

    /// Rule C1: what X itself implements must be checked as well.
    pub(super) fn check_own_specifications(&self) {
        let mut missing: HashMap<String, ()> = HashMap::new();
        for e in self.x.elements().iter().chain([self.x.as_element()]) {
            missing.extend(implemented(e).iter().map(|iri| (names::namespace(iri).to_string(), ())));
        }
        for given in [&self.x, &self.y].into_iter().chain(&self.others) {
            missing.remove(names::namespace(given.iri()));
        }
        let severity = if self.mode == Mode::Strict { Severity::NotChecked } else { Severity::Warning };
        for (namespace, ()) in sorted(missing) {
            let message = format!(
                "{} implements a specification itself, <{namespace}>. Its rules stay in force, but it was not given, so \
                 they were not checked.",
                quoted(&self.x)
            );
            self.add("C1", severity, Some(&self.x), None, message);
        }
    }

    fn unknown(&self, rule: &'static str, in_y: &PassElement, message: String) {
        let severity = if self.mode == Mode::Strict { Severity::Error } else { Severity::Warning };
        self.add(rule, severity, None, Some(in_y), message);
    }

    // ---------------------------------------------------------------- what is not supported

    /// Reports types the ontology does not know.
    pub(super) fn check_support(&self, model: &ProcessModel, spec: bool) {
        for e in model.elements() {
            if Exchange::legacy_type(&e).is_some() {
                continue;
            }
            let types = e.type_iris();
            let mut pass = types.iter().filter(|t| t.starts_with(sp::NS) || t.starts_with(alps::NS)).peekable();
            let Some(first) = pass.peek().map(|t| names::local(t)) else { continue };
            if !pass.any(|t| is_known_type(t)) {
                let message = format!("{} has the type {first}, which the ontology does not know.", quoted(&e));
                self.not_supported(spec, &e, &message);
            }
        }
    }

    pub(super) fn not_supported(&self, in_specification: bool, e: &PassElement, message: &str) {
        let (in_x, in_y) = sided(in_specification, e);
        let start = if in_specification { "Specification: " } else { "Implementing model: " };
        self.add("-", Severity::NotChecked, in_x, in_y, format!("{start}{message}"));
    }

    /// The macros or guards of X that a macro or guard of Y implements. The link usually stands at the subject that only
    /// holds it (an extension or a stand-alone macro subject), but may also stand at the behavior itself.
    pub(super) fn implemented_provided(&self, behavior: &SubjectBehavior) -> Rc<LinkedSet<String>> {
        if let Some(known) = self.provided.borrow().get(behavior.iri()) {
            return known.clone();
        }
        let found = Rc::new(self.find_provided(behavior));
        self.provided.borrow_mut().insert(behavior.iri().to_string(), found.clone());
        found
    }

    fn find_provided(&self, behavior: &SubjectBehavior) -> LinkedSet<String> {
        let mut result = implemented(behavior);
        for holder in self.y.subjects() {
            if !is_provider(&holder) || own(&holder, &self.y) != [behavior.clone()] {
                continue;
            }
            for iri in implemented(&holder) {
                if let Some(s) = self.in_x_as::<Subject>(&iri).filter(is_provider) {
                    let same = |b: &SubjectBehavior| Guard::is_guard(b) == Guard::is_guard(behavior);
                    result.extend(own(&s, &self.x).into_iter().filter(same).map(|b| b.iri().to_string()));
                }
            }
        }
        result
    }

    /// Rule M5 for macro calls of Y: the macro may be in Y or in X.
    pub(super) fn check_calls(&self) {
        for s in self.y.elements_of::<State>() {
            for called in s.related(sp::referencesMacroBehavior) {
                let iri = names::iri_of(&called);
                if s.macro_behavior().is_none() && self.in_x(&iri).is_none() {
                    self.unknown("M5", &s, format!("{} calls the macro <{iri}>, which is not available.", quoted(&s)));
                }
            }
        }
    }

    /// Rules B17 and B21: only a macro or guard that implements one of X may contain something that implements its
    /// states and transitions. Reported once for each behavior.
    pub(super) fn check_provided_links(&self) {
        for behavior in self.y.elements_of::<SubjectBehavior>() {
            let inside = is_provided(&behavior);
            let allowed = if inside { self.implemented_provided(&behavior) } else { Rc::new(LinkedSet::new()) };
            let own = states(&behavior).iter().map(|s| s.as_element().clone()).collect::<Vec<_>>();
            let transitions = behavior.transitions();
            let elements = own.iter().chain(transitions.iter().map(|t| t.as_element()));
            let wrong =
                elements.flat_map(|e| implemented(e).into_iter().map(move |iri| (e, iri))).find_map(|(e, iri)| {
                    let target = self.in_x(&iri)?;
                    let home = match target.view_type() {
                        ViewType::State => target.cast::<State>()?.behavior()?,
                        ViewType::Transition => target.cast::<Transition>()?.behavior()?,
                        _ => return None,
                    };
                    (!allowed.contains(home.iri()) && (inside || is_provided(&home))).then_some((e, target, home))
                });
            let Some((e, target, home)) = wrong else { continue };
            let guard = Guard::is_guard(if inside { &behavior } else { &home });
            let what = if guard { "guard" } else { "macro" };
            let message = if inside {
                format!(
                    "{} is inside the {what} {}, so it cannot implement {}. Only a {what} that implements a {what} of the \
                     specification may do so, for the elements of that {what}.",
                    quoted(e),
                    quoted(&behavior),
                    quoted(target)
                )
            } else {
                format!(
                    "{} implements {}, which is inside a {what} of the specification. Only a {what} that implements that \
                     {what} may contain it.",
                    quoted(e),
                    quoted(target)
                )
            };
            self.error(if guard { "B21" } else { "B17" }, target, e, message);
        }
    }
}

/// The sort of an element, which a link must not change.
fn sort(e: &PassElement) -> &'static str {
    match e.view_type() {
        ViewType::Subject => "subject",
        ViewType::State => "state",
        ViewType::Transition => "transition",
        ViewType::SubjectBehavior => "behavior",
        ViewType::MessageSpecification => "message",
        ViewType::ModelLayer | ViewType::ProcessModel => "model or layer",
        _ => "other element",
    }
}

/// The behaviors of a subject, without those of its extensions, which Visio lists at the extended subject too.
fn own(holder: &Subject, model: &ProcessModel) -> Vec<SubjectBehavior> {
    let mut result = holder.behaviors();
    for s in model.subjects() {
        if s.extended_subject().as_ref() == Some(holder) {
            let theirs = s.behaviors();
            result.retain(|b| !theirs.contains(b));
        }
    }
    result
}

/// Whether the ontologies have a term with this IRI (of one of their own namespaces).
fn is_known_type(iri: &str) -> bool {
    schema::DESCRIBED.binary_search(&iri).is_ok() || iri == sp::NS || iri == alps::NS
}
