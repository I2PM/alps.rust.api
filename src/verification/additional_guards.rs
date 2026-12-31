//! Rule B25: where X says `additionalGuardsAllowed = false` (at a state, behavior or subject), only the guards of X may
//! interrupt. That counts for guards that always return too, and for the macros that a state calls.

use std::collections::HashSet;
use std::rc::Rc;

use super::behavior_check::states;
use super::context::{Context, implemented, is_provided};
use super::guard::Guard;
use super::linked_set::LinkedSet;
use super::names::quoted;
use super::segments::{Segments, within};
use crate::element::{ElementView, PassElement, State, Subject, SubjectBehavior};
use crate::sisi::java::OrderedMap;
use crate::vocabulary::{alps, standard_pass as sp};

/// A guard of Y that X does not have in some place, or for which that is not known.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Intruder {
    guard: Rc<Guard>,
    known: bool,
}

/// The guard that the checked states belong to: a guard of X and the one of Y that implements it.
type Host = Option<(Rc<Guard>, Rc<Guard>)>;

/// A macro or guard with everything its check depends on.
type Visit = (SubjectBehavior, Vec<Intruder>, Host, Option<PassElement>);

pub(super) struct AdditionalGuards<'a> {
    context: &'a Context,
    x_subject: &'a Subject,
    x_behavior: &'a SubjectBehavior,
    x_guards: &'a [Rc<Guard>],
    y_guards: &'a [Rc<Guard>],
    /// IRI of a state of X to the state with the property: itself or one around it.
    protected_states: OrderedMap<String, PassElement>,
    conflicts: OrderedMap<(Intruder, PassElement), LinkedSet<String>>,
    visited: HashSet<Visit>,
}

pub(super) fn is_forbidden(e: &PassElement) -> bool {
    e.values(alps::additionalGuardsAllowed).iter().any(|v| v == "false" || v == "0")
}

fn links(s: &State) -> LinkedSet<String> {
    let mut result = implemented(s);
    result.insert(s.iri().to_string());
    result
}

fn guards_one_of(x: &Guard, links: &LinkedSet<String>) -> bool {
    x.whole || x.states.iter().any(|t| links.contains(t.iri()))
}

impl<'a> AdditionalGuards<'a> {
    pub(super) fn new(
        context: &'a Context,
        x_subject: &'a Subject,
        x_behavior: &'a SubjectBehavior,
        x_guards: &'a [Rc<Guard>],
    ) -> Self {
        let mut protected_states = OrderedMap::new();
        for s in context.x.elements_of::<State>().iter().filter(|s| is_forbidden(s)) {
            protected_states.set(s.iri().to_string(), s.as_element().clone());
            for inner in within(s) {
                protected_states.get_or_add(inner.iri().to_string(), || s.as_element().clone());
            }
        }
        AdditionalGuards {
            context,
            x_subject,
            x_behavior,
            x_guards,
            y_guards: &[],
            protected_states,
            conflicts: OrderedMap::new(),
            visited: HashSet::new(),
        }
    }

    /// Checks a behavior of Y that implements the one of X, with the guards of its subject.
    pub(super) fn check(mut self, y_behavior: &SubjectBehavior, y_guards: &'a [Rc<Guard>]) {
        self.y_guards = y_guards;
        let segments = Segments::of(y_behavior);
        let behavior = is_forbidden(self.x_behavior).then(|| self.x_behavior.as_element().clone());
        for s in states(y_behavior) {
            let mut all = links(&s);
            for p in segments.paths_around(&s) {
                all.extend(links(&p.state));
                all.extend(segments.segment_of(&p).into_iter().flat_map(links));
            }
            let intruders = y_guards
                .iter()
                .filter(|g| g.whole || g.states.contains(&s))
                .filter(|g| !self.is_unreadable(g) && !self.in_x(g).iter().any(|x| guards_one_of(x, &all)))
                .map(|g| Intruder { guard: g.clone(), known: true })
                .collect();
            self.check_state(&s, &all, behavior.as_ref(), intruders, &None);
        }
        for g in y_guards {
            for x in self.in_x(g) {
                let host = Some((x, g.clone()));
                let whole = y_guards.iter().filter(|o| o.whole);
                let intruders = whole.filter_map(|o| self.intruder(o, &host, &LinkedSet::new())).collect();
                self.check_inside(&g.behavior, intruders, &host, None);
            }
        }
        self.report();
    }

    /// This guard, if it can interrupt states inside a guard or macro (B24) and X does not have it there. `links` is what
    /// the interrupted state implements, if the guard is limited to certain states.
    fn intruder(&self, g: &Rc<Guard>, host: &Host, links: &LinkedSet<String>) -> Option<Intruder> {
        if host.as_ref().is_some_and(|(_, y)| y == g) || self.is_unreadable(g) {
            return None;
        }
        let mut same = self.in_x(g);
        same.retain(|x| guards_one_of(x, links));
        let Some((host_x, host_y)) = host else {
            return same.is_empty().then(|| Intruder { guard: g.clone(), known: true });
        };
        let above = g.is_above(host_y, &self.context.y);
        let known: Vec<Option<bool>> = same.iter().map(|x| x.is_above(host_x, &self.context.x)).collect();
        if above == Some(false) || known.contains(&Some(true)) {
            return None;
        }
        Some(Intruder { guard: g.clone(), known: above.is_some() && !known.contains(&None) })
    }

    /// A macro or guard: all its states are interrupted by the same guards, and by those that name them. `around` is what
    /// protects the state that calls the macro.
    fn check_inside(
        &mut self,
        provided: &SubjectBehavior,
        intruders: Vec<Intruder>,
        host: &Host,
        around: Option<PassElement>,
    ) {
        if !self.visited.insert((provided.clone(), intruders.clone(), host.clone(), around.clone())) {
            return;
        }
        let mut own = (*self.context.implemented_provided(provided)).clone();
        own.insert(provided.iri().to_string());
        let forbidding = own.iter().filter_map(|iri| self.context.in_x(iri)).find(|e| is_forbidden(e));
        let source = forbidding.cloned().or(around);
        for s in states(provided) {
            let links = links(&s);
            let mut all: LinkedSet<Intruder> = intruders.iter().cloned().collect();
            let limited = self.y_guards.iter().filter(|g| !g.whole && g.states.contains(&s));
            all.extend(limited.filter_map(|g| self.intruder(g, host, &links)));
            self.check_state(&s, &links, source.as_ref(), all.into_vec(), host);
        }
    }

    fn check_state(
        &mut self,
        s: &State,
        links: &LinkedSet<String>,
        behavior: Option<&PassElement>,
        intruders: Vec<Intruder>,
        host: &Host,
    ) {
        let source = links
            .iter()
            .find_map(|iri| self.protected_states.get(iri))
            .or(behavior)
            .or_else(|| is_forbidden(self.x_subject).then(|| self.x_subject.as_element()))
            .cloned();
        if let Some(source) = &source {
            for i in &intruders {
                self.conflicts.get_or_add((i.clone(), source.clone()), LinkedSet::new).insert(quoted(s));
            }
        }
        if let Some(m) = s.macro_behavior() {
            self.check_inside(&m, intruders.clone(), host, source.clone());
        }
        // Y can also call the macro of X itself.
        for m in s.related(sp::referencesMacroBehavior) {
            if let Some(called) = self.context.in_x_as::<SubjectBehavior>(m.iri()) {
                self.check_inside(&called, intruders.clone(), host, source.clone());
            }
        }
    }

    fn report(&self) {
        for ((intruder, source), states) in self.conflicts.entries() {
            let guard = &intruder.guard.behavior;
            let what = format!("interrupt {}", states.iter().map(String::as_str).collect::<Vec<_>>().join(", "));
            if intruder.known {
                let message = format!(
                    "The guard {} can {what}, but {} allows no additional guards.",
                    quoted(guard),
                    quoted(source)
                );
                self.context.error("B25", source, guard, message);
            } else {
                let what = format!(
                    "Whether the guard {} can {what} is not known, because a layer or its priority number is missing. {} \
                     allows no additional guards.",
                    quoted(guard),
                    quoted(source)
                );
                self.context.not_supported(false, guard, &what);
            }
        }
    }

    fn in_x(&self, y: &Guard) -> Vec<Rc<Guard>> {
        let links = self.context.implemented_provided(&y.behavior);
        self.x_guards.iter().filter(|x| links.contains(x.behavior.iri())).cloned().collect()
    }

    /// Whether it implements a guard of X that cannot be checked, which is reported elsewhere.
    fn is_unreadable(&self, y: &Guard) -> bool {
        let links = self.context.implemented_provided(&y.behavior);
        Guard::of(self.x_subject, &self.context.x)
            .iter()
            .any(|b| links.contains(b.iri()) && !self.x_guards.iter().any(|g| g.behavior == *b))
    }
}

/// A subject of X without a behavior can forbid guards as well.
pub(super) fn check_without_behavior(context: &Context, x: &Subject, y: &Subject) {
    if !is_forbidden(x) {
        return;
    }
    let own: HashSet<String> = Guard::of(x, &context.x).iter().map(|b| b.iri().to_string()).collect();
    for b in Guard::of(y, &context.y) {
        if context.implemented_provided(&b).iter().any(|iri| own.contains(iri)) {
            continue;
        }
        let message =
            format!("{} has the guard {}, but {} allows no additional guards.", quoted(y), quoted(&b), quoted(x));
        context.error("B25", x, &b, message);
    }
}

/// Reports where the property stands in X without being understood.
pub(super) fn check_places(context: &Context, subjects: &[Subject], behaviors: &HashSet<SubjectBehavior>) {
    for e in context.x.elements().iter().filter(|e| is_forbidden(e)) {
        let known_subject = e.cast::<Subject>().is_some() && subjects.iter().any(|s| s.iri() == e.iri());
        let known_behavior = e.cast::<SubjectBehavior>().is_some_and(|b| is_provided(&b) || behaviors.contains(&b));
        if e.cast::<State>().is_some() || known_subject || known_behavior {
            continue;
        }
        let what = format!(
            "additionalGuardsAllowed at {} is not supported. It can stand at a state, a behavior or a subject that is \
             not an extension.",
            quoted(e)
        );
        context.not_supported(true, e, &what);
    }
}
