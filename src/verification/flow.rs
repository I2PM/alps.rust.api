//! The runs through a behavior, as a graph of numbered states. The questions the behavior rules ask are answered by
//! searching pairs of a state and a memory (which of the interesting states the run has visited).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::Hash;

/// A state of the behavior together with what the run remembers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Step {
    pub(super) state: usize,
    pub(super) memory: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FailureKind {
    /// The run can end without it.
    Ends,
    /// It can never happen, whatever the run does.
    Unreachable,
    /// The run can get to where it can never happen any more.
    Trapped,
}

/// Why an obligation can fail, with an example run.
#[derive(Debug, Clone)]
pub(super) struct Failure {
    pub(super) kind: FailureKind,
    pub(super) run: Vec<usize>,
}

/// How the memory of a step follows from the state entered and the memory before.
pub(super) type Remember<'f> = &'f dyn Fn(usize, u32) -> u32;
pub(super) type Test<'f> = &'f dyn Fn(Step) -> bool;

/// Steps in the order of a search, each with the one it was first reached from.
pub(super) struct Steps<S> {
    order: Vec<S>,
    from: Vec<Option<usize>>,
    index: HashMap<S, usize>,
}

impl<S: Copy + Eq + Hash> Steps<S> {
    pub(super) fn new() -> Self {
        Steps { order: Vec::new(), from: Vec::new(), index: HashMap::new() }
    }

    /// Adds a step unless it is known.
    pub(super) fn add(&mut self, step: S, from: Option<usize>) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.index.entry(step) {
            e.insert(self.order.len());
            self.order.push(step);
            self.from.push(from);
        }
    }

    pub(super) fn len(&self) -> usize {
        self.order.len()
    }

    pub(super) fn get(&self, i: usize) -> S {
        self.order[i]
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = S> + '_ {
        self.order.iter().copied()
    }

    /// Whether a step was reached from another one, and is not where the search began.
    pub(super) fn has_before(&self, step: S) -> bool {
        self.index.get(&step).is_some_and(|&i| self.from[i].is_some())
    }

    /// The steps from the start to this one; empty if it is not known.
    pub(super) fn run(&self, end: S) -> Vec<S> {
        let mut run = Vec::new();
        let mut now = self.index.get(&end).copied();
        while let Some(i) = now {
            run.push(self.order[i]);
            now = self.from[i];
        }
        run.reverse();
        run
    }
}

#[derive(Default)]
pub(super) struct Flow {
    next: Vec<BTreeSet<usize>>,
    ends: HashSet<usize>,
    /// States that stand for a guard interrupting the state before.
    guards: HashSet<usize>,
    /// Those of them that the specification has too, so that what they skip is allowed.
    permitted: HashSet<usize>,
    /// Places where a more detailed model can still add something, so that nothing is certain about them (C2).
    gaps: HashSet<usize>,
    pub(super) initial: Option<usize>,
}

impl Flow {
    pub(super) fn add_state(&mut self, end: bool) -> usize {
        self.next.push(BTreeSet::new());
        let state = self.next.len() - 1;
        if end {
            self.ends.insert(state);
        }
        state
    }

    /// Adds the interruption of `interrupted` by a guard.
    pub(super) fn add_guard(&mut self, interrupted: usize, end: bool, allowed: bool) -> usize {
        let guard = self.add_state(end);
        self.guards.insert(guard);
        if allowed {
            self.permitted.insert(guard);
        }
        self.add_transition(interrupted, guard);
        guard
    }

    pub(super) fn set_end(&mut self, state: usize) {
        self.ends.insert(state);
    }

    pub(super) fn set_gap(&mut self, state: usize) {
        self.gaps.insert(state);
    }

    pub(super) fn is_gap(&self, state: usize) -> bool {
        self.gaps.contains(&state)
    }

    pub(super) fn is_permitted(&self, state: usize) -> bool {
        self.permitted.contains(&state)
    }

    /// The guards that can interrupt a state without the specification having them.
    pub(super) fn additional_guards(&self, state: usize) -> Vec<usize> {
        self.next[state].iter().copied().filter(|n| self.guards.contains(n) && !self.permitted.contains(n)).collect()
    }

    pub(super) fn next(&self, state: usize) -> &BTreeSet<usize> {
        &self.next[state]
    }

    pub(super) fn add_transition(&mut self, from: usize, to: usize) {
        self.next[from].insert(to);
    }

    fn can_end(&self, state: usize) -> bool {
        // Waiting for a guard is no way on.
        self.ends.contains(&state)
            || !self.guards.contains(&state) && self.next[state].iter().all(|n| self.guards.contains(n))
    }

    /// All states a run can be in after `from`, including the start states themselves.
    pub(super) fn reachable(&self, from: impl IntoIterator<Item = usize>) -> HashSet<usize> {
        let mut todo: Vec<usize> = from.into_iter().collect();
        let mut seen: HashSet<usize> = todo.iter().copied().collect();
        while let Some(state) = todo.pop() {
            for &n in &self.next[state] {
                if seen.insert(n) {
                    todo.push(n);
                }
            }
        }
        seen
    }

    /// Whether a run can come back to `state` (all numbers of it are the `same`), other than by a permitted guard.
    pub(super) fn is_in_loop(&self, state: usize, same: &dyn Fn(usize) -> bool) -> bool {
        self.next[state].iter().any(|&n| self.find(n, 0, &|_, _| 0, &|s| same(s.state), &|_| false).is_some())
    }

    /// The shortest run from the initial state to `state`, without `state` itself; empty if there is none.
    pub(super) fn run_to(&self, state: usize) -> Vec<usize> {
        let Some(initial) = self.initial else { return Vec::new() };
        let mut run = self.find_all(initial, 0, &|_, _| 0, &|s| s.state == state, &|_| false).unwrap_or_default();
        run.pop();
        run
    }

    /// The shortest run from `start` to a step that `wanted` accepts. The memory of a step follows from the state
    /// entered and the memory before; runs are not followed beyond steps that `stop` accepts, nor into permitted
    /// guards.
    pub(super) fn find(
        &self,
        start: usize,
        memory: u32,
        remember: Remember,
        wanted: Test,
        stop: Test,
    ) -> Option<Vec<usize>> {
        let steps = self.explore(start, memory, remember, wanted, &|s| stop(s) || self.is_permitted(s.state));
        first(&steps, &|s| wanted(s) && !self.is_permitted(s.state))
    }

    /// The same, but also through permitted guards.
    pub(super) fn find_all(
        &self,
        start: usize,
        memory: u32,
        remember: Remember,
        wanted: Test,
        stop: Test,
    ) -> Option<Vec<usize>> {
        first(&self.explore(start, memory, remember, wanted, stop), wanted)
    }

    /// Whether every run from `start` fulfils an obligation. A step owes something as long as `owing` accepts it;
    /// `settling` accepts the steps after which a run need not be followed. A permitted guard settles everything.
    /// Returns `None` if every run does, else why not.
    pub(super) fn obligation(
        &self,
        start: usize,
        memory: u32,
        remember: Remember,
        owing: Test,
        settling: Test,
    ) -> Option<Failure> {
        let open = |s: Step| owing(s) && !self.is_permitted(s.state);
        let settled = |s: Step| settling(s) || self.is_permitted(s.state);
        let steps = self.explore(start, memory, remember, &|_| false, &settled);
        let mut good = HashSet::new();
        let mut back: HashMap<Step, Vec<Step>> = HashMap::new();
        for s in steps.iter() {
            if !open(s) {
                good.insert(s);
            }
            if settled(s) {
                continue;
            }
            for &n in &self.next[s.state] {
                back.entry(Step { state: n, memory: remember(n, s.memory) }).or_default().push(s);
            }
        }
        // Everything from which a step that owes nothing can be reached.
        let mut todo: Vec<Step> = good.iter().copied().collect();
        while let Some(s) = todo.pop() {
            for &before in back.get(&s).into_iter().flatten() {
                if good.insert(before) {
                    todo.push(before);
                }
            }
        }
        let failure = |kind, s| Some(Failure { kind, run: states(steps.run(s)) });
        if let Some(s) = steps.iter().find(|&s| open(s) && self.can_end(s.state)) {
            return failure(FailureKind::Ends, s);
        }
        if !good.contains(&steps.get(0)) {
            return Some(Failure { kind: FailureKind::Unreachable, run: vec![start] });
        }
        steps.iter().find(|s| !good.contains(s)).and_then(|s| failure(FailureKind::Trapped, s))
    }

    /// All steps in the order of a breadth-first search, each with the step it was first reached from.
    fn explore(&self, start: usize, memory: u32, remember: Remember, wanted: Test, stop: Test) -> Steps<Step> {
        let mut steps = Steps::new();
        steps.add(Step { state: start, memory: remember(start, memory) }, None);
        let mut i = 0;
        while i < steps.len() {
            let s = steps.get(i);
            if wanted(s) {
                return steps;
            }
            if !stop(s) {
                for &n in &self.next[s.state] {
                    steps.add(Step { state: n, memory: remember(n, s.memory) }, Some(i));
                }
            }
            i += 1;
        }
        steps
    }
}

fn first(steps: &Steps<Step>, wanted: Test) -> Option<Vec<usize>> {
    steps.iter().find(|&s| wanted(s)).map(|s| states(steps.run(s)))
}

fn states(steps: Vec<Step>) -> Vec<usize> {
    steps.into_iter().map(|s| s.state).collect()
}

/// States that must be entered, as bits of a memory: how to test and to remember them. A number of the behavior of Y
/// belongs to state `i` of X if it is in `bits[i]`.
pub(super) fn visiting(bits: Vec<BTreeSet<usize>>) -> impl Fn(usize, u32) -> u32 {
    move |state, memory| {
        bits.iter().enumerate().fold(memory, |m, (i, own)| if own.contains(&state) { m | 1 << i } else { m })
    }
}
