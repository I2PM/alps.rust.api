//! The choice segments of a behavior (rules H1 to H10): groups of paths that run in any sequence, their steps mixed.

use std::collections::VecDeque;
use std::rc::Rc;

use super::behavior_check::{is_flow, states};
use super::exchange::element;
use super::guard::Guard;
use super::linked_set::LinkedSet;
use super::names::quoted;
use crate::element::{PassElement, State, SubjectBehavior, Transition};
use crate::kinds::StateKind;
use crate::sisi::java::OrderedMap;
use crate::vocabulary::standard_pass as sp;

/// One path: where it starts, and the states in it, but not what lies in a choice segment among them. A transition to
/// the path itself finishes it.
#[derive(Debug)]
pub(super) struct Path {
    pub(super) state: State,
    pub(super) first: State,
    pub(super) inner: LinkedSet<State>,
    pub(super) optional_to_start: bool,
    pub(super) optional_to_end: bool,
}

/// A path is always read in the same way.
impl PartialEq for Path {
    fn eq(&self, other: &Self) -> bool {
        self.state == other.state
    }
}

impl Path {
    pub(super) fn contains(&self, s: &State) -> bool {
        *s == self.state || self.inner.contains(s)
    }

    /// The transitions inside the path, with those that finish it, but without the one to its first state.
    pub(super) fn transitions(&self, behavior: &SubjectBehavior) -> Vec<Transition> {
        let mut result = behavior.transitions();
        result.retain(|t| {
            t.source().is_some_and(|s| self.inner.contains(&s)) && t.target().is_some_and(|s| self.contains(&s))
        });
        result
    }
}

/// Something wrong with a behavior itself, whatever it implements (H6).
pub(super) struct Problem {
    pub(super) element: PassElement,
    pub(super) message: String,
    /// Whether something is only missing, which is no mistake in a specification.
    pub(super) incomplete: bool,
}

#[derive(Default)]
pub(super) struct Segments {
    paths: OrderedMap<State, Vec<Rc<Path>>>,
    path_of: OrderedMap<State, Rc<Path>>,
    problems: Vec<Problem>,
}

impl Segments {
    pub(super) fn of(behavior: &SubjectBehavior) -> Segments {
        let mut result = Segments::default();
        let all = states(behavior);
        for s in all.iter().filter(|s| s.kind() == StateKind::ChoiceSegment) {
            result.read(s, behavior);
        }
        for s in all.iter().filter(|s| s.kind() == StateKind::ChoiceSegmentPath) {
            let known = result.paths.values().iter().flatten().any(|p| p.state == *s)
                || result.problems.iter().any(|p| p.element == **s);
            if !known {
                result.problem(s, format!("The path {} lies in no choice segment of its behavior.", quoted(s)));
            }
        }
        for s in result.paths.keys().to_vec() {
            if result.paths_around(&s).iter().any(|p| result.paths(&s).contains(p)) {
                result.problem(&s, format!("The choice segment {} lies in itself.", quoted(&s)));
                return result;
            }
        }
        if !result.is_empty() {
            result.check(behavior);
        }
        result
    }

    fn problem(&mut self, e: &PassElement, message: String) {
        self.problems.push(Problem { element: e.clone(), message, incomplete: false });
    }

    fn read(&mut self, segment: &State, behavior: &SubjectBehavior) {
        let mut own = Vec::new();
        for p in segment.inner_states() {
            if p.kind() != StateKind::ChoiceSegmentPath {
                let message =
                    format!("{} lies in the choice segment {}, but in none of its paths.", quoted(&p), quoted(segment));
                self.problem(&p, message);
                continue;
            }
            let mut inner = LinkedSet::new();
            let mut deeper = LinkedSet::new(); // some tools list these in the outer path too
            let mut todo = VecDeque::from(p.inner_states());
            while let Some(s) = todo.pop_front() {
                if !inner.insert(s.clone()) {
                    continue;
                }
                if s.kind() == StateKind::ChoiceSegment {
                    deeper.extend(within(&s));
                } else {
                    todo.extend(s.inner_states());
                }
            }
            inner.retain(|s| !deeper.contains(s));
            let first = p.initial_inner_state().or_else(|| {
                behavior.transitions().iter().filter(|t| t.source().as_ref() == Some(&p)).find_map(Transition::target)
            });
            let Some(first) = first.filter(|f| inner.contains(f)) else {
                self.problem(&p, format!("The path {} has no first state.", quoted(&p)));
                continue;
            };
            let path = Rc::new(Path {
                first,
                optional_to_start: is_true(
                    &p,
                    sp::isOptionalToStartChoiceSegmentPath,
                    sp::OptionalToStartChoiceSegmentPath,
                ),
                optional_to_end: is_true(&p, sp::isOptionalToEndChoiceSegmentPath, sp::OptionalToEndChoiceSegmentPath),
                state: p,
                inner,
            });
            self.path_of.set(path.state.clone(), path.clone());
            for s in &path.inner {
                if let Some(other) = self.path_of(s) {
                    let (other, this) = (quoted(&other.state), quoted(&path.state));
                    self.problem(s, format!("{} lies in the paths {other} and {this}.", quoted(s)));
                }
                self.path_of.set(s.clone(), path.clone());
            }
            own.push(path);
        }
        self.paths.set(segment.clone(), own);
    }

    fn check(&mut self, behavior: &SubjectBehavior) {
        for t in behavior.transitions() {
            let (true, Some(source), Some(target)) = (is_flow(&t), t.source(), t.target()) else { continue };
            let message = match (self.path_of(&source), self.path_of(&target)) {
                (from, to) if from == to => continue,
                (Some(from), _) => format!("leaves the path {}", quoted(&from.state)),
                (None, Some(to)) => format!("leads into the path {}", quoted(&to.state)),
                (None, None) => continue,
            };
            let only = "Only the whole choice segment can be entered and left.";
            self.problem(&t, format!("The transition {} {message}. {only}", quoted(&t)));
        }
        let ending: Vec<(State, String)> = self
            .path_of
            .entries()
            .filter(|(s, _)| s.is_end_state() || s.kind() == StateKind::ReturnToOrigin)
            .map(|(s, path)| {
                let message = format!("{} ends the behavior inside the path {}.", quoted(s), quoted(&path.state));
                (s.clone(), message)
            })
            .collect();
        for (s, message) in ending {
            self.problem(&s, message);
        }
        for segment in self.paths.keys() {
            if self.path_of(segment).is_none()
                && !segment.is_end_state()
                && !segment.outgoing_transitions().iter().any(is_flow)
            {
                self.problems.push(Problem {
                    element: element(segment),
                    message: format!("No transition leaves the choice segment {}.", quoted(segment)),
                    incomplete: true,
                });
            }
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub(super) fn problems(&self) -> &[Problem] {
        &self.problems
    }

    pub(super) fn segments(&self) -> &[State] {
        self.paths.keys()
    }

    pub(super) fn paths(&self, segment: &State) -> &[Rc<Path>] {
        self.paths.get(segment).map_or(&[], Vec::as_slice)
    }

    /// The paths around a state, from the inside to the outside; more than one if choice segments are nested.
    pub(super) fn paths_around(&self, s: &State) -> Vec<Rc<Path>> {
        let mut result: Vec<Rc<Path>> = Vec::new();
        let mut now = self.path_of(s);
        while let Some(p) = now.filter(|p| !result.contains(p)) {
            result.push(p.clone());
            now = self.segment_of(p).and_then(|segment| self.path_of(segment));
        }
        result
    }

    /// The choice segment a path belongs to; every path that was read has one.
    pub(super) fn segment_of(&self, path: &Path) -> Option<&State> {
        self.paths.entries().find(|(_, own)| own.iter().any(|p| **p == *path)).map(|(segment, _)| segment)
    }

    /// The path a state lies in or is; `None` for all others. If segments are nested, it is the innermost one.
    pub(super) fn path_of(&self, s: &State) -> Option<&Rc<Path>> {
        self.path_of.get(s)
    }

    /// Rule H7: a guard guards a choice segment as a whole or not at all. Returns the guard with the segments and all
    /// states in them, or `None` after adding what is wrong to `wrong`.
    pub(super) fn with_inside(&self, guard: &Rc<Guard>, wrong: &mut Vec<String>) -> Option<Rc<Guard>> {
        let mut all = guard.states.clone();
        for segment in self.paths.keys() {
            if self.path_of(segment).is_some() {
                continue; // guarded with the segment around it
            }
            let inside = within(segment);
            // A path or segment that is named stands for all states in it.
            let mut named = LinkedSet::new();
            for s in inside.iter().filter(|s| guard.states.contains(*s)) {
                named.insert(s.clone());
                if s.kind() != StateKind::Group {
                    named.extend(within(s));
                }
            }
            if !guard.states.contains(segment) {
                if named.is_empty() {
                    continue;
                }
                let is_plain = |s: &State| {
                    !matches!(s.kind(), StateKind::Group | StateKind::ChoiceSegment | StateKind::ChoiceSegmentPath)
                };
                if inside.iter().any(|s| !named.contains(s) && is_plain(s)) {
                    wrong.push(format!(
                        "guards only a part of the choice segment {}. It must guard all of it or nothing",
                        quoted(segment)
                    ));
                }
            }
            all.insert(segment.clone());
            all.extend(inside);
        }
        wrong.is_empty().then(|| Rc::new(Guard { states: all, ..(**guard).clone() }))
    }

    pub(super) fn is_inside(&self, t: &Transition) -> bool {
        let inside = |s: Option<State>| s.is_some_and(|s| self.path_of.contains_key(&s));
        inside(t.source()) || inside(t.target())
    }
}

/// Everything in a state, on all levels.
pub(super) fn within(s: &State) -> LinkedSet<State> {
    let mut result = LinkedSet::new();
    let mut todo = VecDeque::from(s.inner_states());
    while let Some(inner) = todo.pop_front() {
        if result.insert(inner.clone()) {
            todo.extend(inner.inner_states());
        }
    }
    result
}

fn is_true(path: &State, property: &str, class: &str) -> bool {
    path.has_type(class) || path.values(property).iter().any(|v| v.eq_ignore_ascii_case("true") || v == "1")
}
