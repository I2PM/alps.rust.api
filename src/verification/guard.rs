//! A guard of a subject, seen from the behavior it guards (rules B20 to B23).

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use super::behavior_check::{is_flow, states};
use super::linked_set::LinkedSet;
use crate::element::{ProcessModel, State, Subject, SubjectBehavior};
use crate::kinds::{BehaviorKind, StateKind, SubjectKind};
use crate::vocabulary::standard_pass as sp;

#[derive(Debug, Clone)]
pub(super) struct Guard {
    /// What the guard does.
    pub(super) behavior: SubjectBehavior,
    /// The state it starts in.
    pub(super) first: State,
    /// The states it guards; empty if it guards the whole behavior.
    pub(super) states: LinkedSet<State>,
    /// Whether it guards the whole behavior.
    pub(super) whole: bool,
    /// Whether it can return to the interrupted state.
    pub(super) returns: bool,
    /// The states of the guarded behavior where it can continue instead.
    pub(super) jumps: LinkedSet<State>,
    /// Whether the process can end inside the guard.
    pub(super) ends: bool,
}

/// Guards are compared within one check, where every guard behavior is read in only one way.
impl PartialEq for Guard {
    fn eq(&self, other: &Self) -> bool {
        self.behavior == other.behavior
    }
}

impl Eq for Guard {}

impl Hash for Guard {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.behavior.hash(state);
    }
}

/// Whether a guard can interrupt the normal behavior of its subject at all (B27).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GuardStatus {
    Active,
    Deactivated,
    Unclear,
}

impl Guard {
    pub(super) fn is_guard(b: &SubjectBehavior) -> bool {
        b.kind() == BehaviorKind::Guard || b.subject().is_some_and(|s| s.kind() == SubjectKind::GuardExtension)
    }

    /// Rule B27: a guard on a layer with a lower priority (a greater number) than the normal behavior is deactivated.
    /// With extension layers the normal behavior can lie on several layers. If a priority is missing, the guard is
    /// active.
    pub(super) fn status(guard: &SubjectBehavior, subject: &Subject, model: &ProcessModel) -> GuardStatus {
        let layers = model.layers();
        let normal: Vec<_> = layers.iter().filter(|l| l.subjects().contains(subject)).collect();
        let holder = guard.subject().filter(|s| s != subject);
        let own: Vec<_> = layers.iter().filter(|l| holder.as_ref().is_some_and(|s| l.subjects().contains(s))).collect();
        if own.iter().any(|l| normal.contains(l)) {
            return GuardStatus::Active;
        }
        let others: Vec<i32> = normal.iter().filter_map(|l| l.priority()).collect();
        match own.iter().filter_map(|l| l.priority()).min() {
            None => GuardStatus::Active,
            Some(priority) if others.iter().all(|&p| priority < p) => GuardStatus::Active,
            Some(priority) if others.iter().all(|&p| priority > p) => GuardStatus::Deactivated,
            Some(_) => GuardStatus::Unclear,
        }
    }

    /// The guard behaviors of a subject that can become active: its own and those of its guard extensions.
    pub(super) fn of(subject: &Subject, model: &ProcessModel) -> Vec<SubjectBehavior> {
        let mut result = Self::all(subject, model);
        result.retain(|b| Self::status(b, subject, model) != GuardStatus::Deactivated);
        result
    }

    /// The guard behaviors of a subject, including deactivated ones.
    pub(super) fn all(subject: &Subject, model: &ProcessModel) -> Vec<SubjectBehavior> {
        let mut result: LinkedSet<SubjectBehavior> = subject.behaviors().into_iter().collect();
        for s in model.subjects() {
            if s.extended_subject().as_ref() == Some(subject) {
                result.extend(s.behaviors());
            }
        }
        result.into_iter().filter(|b| Self::is_guard(b) && !b.states().is_empty()).collect()
    }

    /// A behavior and all macros it calls, directly or through other macros.
    pub(super) fn with_macros(behavior: &SubjectBehavior) -> LinkedSet<SubjectBehavior> {
        let mut result = LinkedSet::new();
        let mut todo = VecDeque::from([behavior.clone()]);
        while let Some(b) = todo.pop_front() {
            if result.insert(b.clone()) {
                todo.extend(states(&b).iter().filter_map(State::macro_behavior));
            }
        }
        result
    }

    /// Whether it is limited to certain states and one of them is in this behavior or a macro it calls.
    pub(super) fn is_limited_to(&self, behavior: &SubjectBehavior) -> bool {
        !self.whole && Self::with_macros(behavior).iter().any(|b| states(b).iter().any(|s| self.states.contains(s)))
    }

    /// The first state of a guard: its initial state, or its only guard receive state.
    pub(super) fn first(guard: &SubjectBehavior) -> Option<State> {
        guard.initial_state().or_else(|| {
            let is_receive = |s: &State| s.type_iris().iter().any(|t| t.ends_with("#GuardReceiveState"));
            let mut receives = guard.states().into_iter().filter(is_receive);
            receives.next().filter(|_| receives.next().is_none())
        })
    }

    /// Reads a guard whose elements are all supported; `None` if it has no first state.
    pub(super) fn read(guard: &SubjectBehavior) -> Option<Rc<Guard>> {
        let first = Self::first(guard)?;
        let (mut returns, mut ends) = (false, false);
        let mut jumps = LinkedSet::new();
        let mut seen = LinkedSet::from_iter([first.clone()]);
        let mut todo = VecDeque::from([first.clone()]);
        while let Some(s) = todo.pop_front() {
            let next: Vec<State> =
                s.outgoing_transitions().iter().filter(|t| is_flow(t)).filter_map(|t| t.target()).collect();
            match s.kind() {
                StateKind::ReturnToOrigin => returns = true,
                StateKind::Reference => jumps.extend(s.referenced_state()),
                _ => ends |= s.is_end_state() || next.is_empty(),
            }
            for n in next {
                if seen.insert(n.clone()) {
                    todo.push_back(n);
                }
            }
        }
        Some(Rc::new(Guard {
            behavior: guard.clone(),
            first,
            states: guard.guarded_states().into_iter().collect(),
            whole: guard.related(sp::guardsState).is_empty(),
            returns,
            jumps,
            ends,
        }))
    }

    /// Rule B24: whether this guard is on a layer with a higher priority (a smaller number) than the other one, so that
    /// it can interrupt it. `None` if the model does not say.
    pub(super) fn is_above(&self, other: &Guard, model: &ProcessModel) -> Option<bool> {
        Some(self.layer(model)? < other.layer(model)?)
    }

    fn layer(&self, model: &ProcessModel) -> Option<i32> {
        let subject = self.behavior.subject()?;
        model.layers().iter().filter(|l| l.subjects().contains(&subject)).filter_map(|l| l.priority()).min()
    }

    /// Whether the interrupted state is always resumed, so that the guard changes nothing.
    pub(super) fn always_returns(&self) -> bool {
        self.returns && !self.ends && self.jumps.is_empty()
    }
}
