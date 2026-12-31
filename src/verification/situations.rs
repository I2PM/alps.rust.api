//! Flattens a choice segment (rule H1): every combination of where its paths are becomes a situation of its own, with
//! steps between them. Segments in a path are flattened in the same way, as a part of the place where that path is.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use super::behavior_check::is_flow;
use super::segments::Segments;
use crate::element::{State, Transition};
use crate::kinds::TransitionKind;

/// Where the paths of a segment are; `None` before a path starts.
type Places = Rc<Vec<Option<Rc<Place>>>>;

/// Where a path is: the state in it, or the path itself when it is finished.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct Place {
    state: State,
    /// Where the paths of the state are if it is a choice segment itself, else empty.
    inner: Places,
}

/// The state the run entered last (`None` if it only finished a path) together with where all paths are.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct Situation {
    pub(super) entered: Option<State>,
    at: Places,
}

/// A step to another situation. `by` is `None` for the start of a path.
pub(super) struct SituationStep {
    pub(super) by: Option<Transition>,
    pub(super) to: Rc<Situation>,
}

/// An exit of a state in a path.
struct Exit {
    transition: Transition,
    target: State,
    anytime: bool,
}

pub(super) struct Situations {
    pub(super) segment: State,
    pub(super) part: usize,
    /// The number of each situation, and those whose steps are not known yet.
    pub(super) known: HashMap<Rc<Situation>, usize>,
    pub(super) todo: VecDeque<Rc<Situation>>,
    /// What stands for the time after the segment if an abstract model leaves that open.
    pub(super) gap: Option<usize>,
    segments: Rc<Segments>,
    /// The exits of the states in the paths, which are asked for in every situation.
    exits: RefCell<HashMap<State, Rc<Vec<Exit>>>>,
}

impl Situations {
    pub(super) fn new(segments: Rc<Segments>, segment: State, part: usize) -> Self {
        Situations {
            segment,
            part,
            known: HashMap::new(),
            todo: VecDeque::new(),
            gap: None,
            segments,
            exits: RefCell::default(),
        }
    }

    pub(super) fn start(&self) -> Rc<Situation> {
        Rc::new(Situation { entered: Some(self.segment.clone()), at: self.enter(&self.segment).inner.clone() })
    }

    fn enter(&self, s: &State) -> Rc<Place> {
        Rc::new(Place { state: s.clone(), inner: Rc::new(vec![None; self.segments.paths(s).len()]) })
    }

    pub(super) fn steps(&self, now: &Situation) -> Vec<SituationStep> {
        self.steps_in(&self.segment, &now.at)
    }

    fn steps_in(&self, of: &State, at: &Places) -> Vec<SituationStep> {
        let mut result = Vec::new();
        for (p, (path, place)) in self.segments.paths(of).iter().zip(at.iter()).enumerate() {
            let mut step = |by: Option<&Transition>, entered: Option<State>, place: Rc<Place>| {
                let to = Rc::new(Situation { entered, at: with(at, p, place) });
                result.push(SituationStep { by: by.cloned(), to });
            };
            let Some(place) = place else {
                step(None, Some(path.first.clone()), self.enter(&path.first));
                continue;
            };
            if place.state == path.state {
                continue;
            }
            let finished = self.is_finished(place);
            for e in self.exits_of(&place.state).iter().filter(|e| finished || e.anytime) {
                let entered = (e.target != path.state).then(|| e.target.clone());
                step(Some(&e.transition), entered, self.enter(&e.target));
            }
            for s in self.steps_in(&place.state, &place.inner) {
                let inner = Rc::new(Place { state: place.state.clone(), inner: s.to.at.clone() });
                step(s.by.as_ref(), s.to.entered.clone(), inner);
            }
        }
        result
    }

    fn exits_of(&self, s: &State) -> Rc<Vec<Exit>> {
        let read = || {
            let exit = |t: Transition| Some(Exit { target: t.target()?, anytime: is_anytime(&t), transition: t });
            Rc::new(exits(s).into_iter().filter_map(exit).collect())
        };
        self.exits.borrow_mut().entry(s.clone()).or_insert_with(read).clone()
    }

    pub(super) fn can_leave(&self, now: &Situation) -> bool {
        self.all_finished(&self.segment, &now.at)
    }

    /// Whether every path of a segment is finished or need not be (H2). Every other state can be left.
    pub(super) fn is_finished(&self, place: &Place) -> bool {
        self.all_finished(&place.state, &place.inner)
    }

    fn all_finished(&self, segment: &State, at: &Places) -> bool {
        self.segments.paths(segment).iter().zip(at.iter()).all(|(path, at)| match at {
            None => path.optional_to_start,
            // A state without an exit finishes its path.
            Some(at) => {
                at.state == path.state
                    || path.optional_to_end
                    || self.exits_of(&at.state).is_empty() && self.is_finished(at)
            }
        })
    }

    /// Rule H7: where a guard continues that jumps to a state in a path. The other paths stay where they are; if the
    /// segment was not active (`now` is `None`), they have not started. `None` if the state is in no path.
    pub(super) fn jump(&self, now: Option<&Situation>, target: &State) -> Option<Rc<Situation>> {
        let at = now.map_or_else(|| self.enter(&self.segment).inner.clone(), |s| s.at.clone());
        let at = self.jump_in(&self.segment, &at, target)?;
        Some(Rc::new(Situation { entered: Some(target.clone()), at }))
    }

    fn jump_in(&self, segment: &State, at: &Places, target: &State) -> Option<Places> {
        let around = self.segments.paths_around(target);
        for (p, path) in self.segments.paths(segment).iter().enumerate() {
            for s in &path.inner {
                if s == target {
                    return Some(with(at, p, self.enter(target)));
                }
                if !around.iter().any(|q| self.segments.paths(s).contains(q)) {
                    continue;
                }
                let now = at[p].clone().filter(|now| now.state == *s).unwrap_or_else(|| self.enter(s));
                let inner = self.jump_in(s, &now.inner, target)?;
                return Some(with(at, p, Rc::new(Place { state: s.clone(), inner })));
            }
        }
        None
    }

    /// Where the paths of a segment are while it is active in a situation.
    pub(super) fn find(&self, now: &Situation, wanted: &State) -> Option<Rc<Place>> {
        if self.segment == *wanted {
            return Some(Rc::new(Place { state: self.segment.clone(), inner: now.at.clone() }));
        }
        find_in(&now.at, wanted)
    }
}

fn find_in(at: &Places, wanted: &State) -> Option<Rc<Place>> {
    at.iter().flatten().find_map(|p| if p.state == *wanted { Some(p.clone()) } else { find_in(&p.inner, wanted) })
}

fn with(at: &Places, p: usize, place: Rc<Place>) -> Places {
    let mut result = (**at).clone();
    result[p] = Some(place);
    Rc::new(result)
}

/// The transitions that can be taken from a state.
pub(super) fn exits(s: &State) -> Vec<Transition> {
    let mut result = s.outgoing_transitions();
    result.retain(is_flow);
    result
}

/// A timeout or a cancellation leaves a segment whatever its paths have done.
pub(super) fn is_anytime(t: &Transition) -> bool {
    matches!(t.kind(), TransitionKind::Time | TransitionKind::UserCancel)
}
