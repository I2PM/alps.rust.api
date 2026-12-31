//! The rules about order for a behavior of X that several subjects of Y share (rule S11): what must come after, what
//! must come before, and what must not come after a state, in every joint run of them. In contrast to a single subject,
//! others go on while one is in a state. So a state counts as done when it is left, and as started when it is entered.

use std::collections::{BTreeSet, HashSet};

use super::behavior_check::{
    BehaviorCheck, Edge, Goal, MAX_TARGETS, alternatives, demanded, implements_transition, is_bi_directional, mask,
    names_of, too_many_targets,
};
use super::context::Context;
use super::finding::Severity;
use super::flow::{Step, visiting};
use super::joint_runs::{JointRuns, Parts};
use super::linked_set::LinkedSet;
use super::names::{self, all_quoted, quoted};
use crate::element::{ElementView, PassElement, State, Transition};
use crate::kinds::AlpsTransitionType;
use crate::sisi::java::OrderedMap;

struct Violation {
    rule: &'static str,
    severity: Severity,
    x: PassElement,
    y: PassElement,
    message: String,
    run: Vec<String>,
}

type Violations = OrderedMap<String, Violation>;

pub(super) struct JointCheck<'c> {
    context: &'c Context,
    check: &'c BehaviorCheck<'c>,
    parts: &'c Parts<'c>,
}

/// The rules checked in one graph of runs.
struct RunCheck<'c> {
    check: &'c BehaviorCheck<'c>,
    context: &'c Context,
    parts: &'c Parts<'c>,
    runs: &'c JointRuns<'c>,
    found: Violations,
}

impl<'c> JointCheck<'c> {
    pub(super) fn new(context: &'c Context, check: &'c BehaviorCheck<'c>, parts: &'c Parts<'c>) -> Self {
        JointCheck { context, check, parts }
    }

    pub(super) fn run(self) {
        // Every run found here can really happen, if messages from outside may come at any time.
        let Some((possible, first)) = self.violations(false, false) else { return };
        self.check_reachability(&first);
        let waits_for_others = !first.informed.is_empty();
        let certain = waits_for_others.then(|| self.violations(false, true));
        // Every possible run is in here, but maybe others too.
        let all = first.incomplete.then(|| self.violations(true, false));
        let certain_incomplete = matches!(&certain, Some(Some((_, runs))) if runs.incomplete);
        let all_certain = certain_incomplete.then(|| self.violations(true, true));
        if [&certain, &all, &all_certain].iter().any(|v| matches!(v, Some(None))) {
            return; // too large, which is reported
        }
        let found = |v: Option<Option<(Violations, JointRuns)>>| v.flatten().map(|(found, _)| found);
        let (certain, all, all_certain) = (found(certain), found(all), found(all_certain));
        let certain = certain.as_ref().unwrap_or(&possible);
        let all = all.as_ref().unwrap_or(&possible);
        let all_certain = all_certain.as_ref().unwrap_or(certain);
        let mut undecided = all.keys().iter().any(|k| !possible.contains_key(k));
        for (key, own) in possible.entries() {
            let sure = certain.get(key);
            let v = sure.unwrap_or(own);
            if v.severity == Severity::Note || sure.is_some() {
                self.report(v.rule, v.severity, v, v.message.clone());
            } else if all_certain.contains_key(key) {
                undecided = true;
            } else {
                let message = format!(
                    "{} This cannot happen if {} always pass(es) things on in the right order and to the right process. \
                     That is not checked.",
                    v.message,
                    all_quoted(&first.informed, " and ")
                );
                self.report("S11", Severity::Warning, v, message);
            }
        }
        if undecided {
            let what = format!(
                "More and more messages can wait between {}, so not every rule could be decided for all their runs.",
                self.check.who()
            );
            self.context.not_supported(false, &self.parts.subjects[0], &what);
        }
    }

    fn report(&self, rule: &'static str, severity: Severity, v: &Violation, message: String) {
        self.context.add_with_run(rule, severity, Some(&v.x), Some(&v.y), message, v.run.clone());
    }

    /// What is wrong in these runs; `None` if there are too many of them.
    fn violations(&self, unbounded: bool, after_news: bool) -> Option<(Violations, JointRuns<'c>)> {
        let runs = JointRuns::new(self.parts, unbounded, after_news);
        if runs.too_large {
            let what = format!(
                "There are too many ways how {} can work together. The order of their states was not checked.",
                self.check.who()
            );
            self.context.not_supported(false, &self.parts.subjects[0], &what);
            return None;
        }
        let mut one = RunCheck {
            check: self.check,
            context: self.context,
            parts: self.parts,
            runs: &runs,
            found: OrderedMap::new(),
        };
        one.check_triggers();
        one.check_precedences();
        one.check_group_origins();
        one.check_flow_restrictors();
        let found = one.found;
        Some((found, runs))
    }

    fn check_reachability(&self, runs: &JointRuns) {
        if runs.incomplete {
            return;
        }
        let reached: HashSet<usize> = runs.nodes.iter().flat_map(|n| n.entered.iter().copied()).collect();
        for x in self.check.x_states() {
            for y in self.check.implementing_any(std::slice::from_ref(x)) {
                if !reached.contains(&y) {
                    let state = &self.parts.states[y];
                    let message = format!("{} implements {}, but no run ever gets there.", quoted(state), quoted(x));
                    self.context.add("M2", Severity::Warning, Some(x), Some(state), message);
                }
            }
        }
    }
}

impl RunCheck<'_> {
    fn add(
        &mut self,
        key: String,
        (rule, severity): (&'static str, Severity),
        (x, y): (&PassElement, &PassElement),
        message: String,
        run: &[usize],
    ) {
        if !self.found.contains_key(&key) {
            let run = self.names(run);
            self.found.set(key, Violation { rule, severity, x: x.clone(), y: y.clone(), message, run });
        }
    }

    fn names(&self, run: &[usize]) -> Vec<String> {
        let states = run.iter().flat_map(|&n| &self.runs.nodes[n].entered);
        states.map(|&s| format!("{}: {}", names::of(self.subject_of(s)), names::of(self.state(s)))).collect()
    }

    fn state(&self, number: usize) -> &State {
        &self.parts.states[number]
    }

    fn subject_of(&self, state: usize) -> &PassElement {
        self.parts.subjects[self.parts.part_of[state]].as_element()
    }

    fn implementing(&self, x: &State) -> BTreeSet<usize> {
        self.check.implementing_any(std::slice::from_ref(x))
    }

    fn bits(&self, states: &[State]) -> Vec<BTreeSet<usize>> {
        states.iter().map(|s| self.implementing(s)).collect()
    }

    /// Remembers which of these states were entered.
    fn entering(&self, states: &[State]) -> impl Fn(usize, u32) -> u32 {
        let visit = visiting(self.bits(states));
        move |node, memory| self.runs.nodes[node].entered.iter().fold(memory, |m, &s| visit(s, m))
    }

    // ---------------------------------------------------------------- what must come after

    fn check_triggers(&mut self) {
        let (check, parts) = (self.check, self.parts);
        for x in check.x_states() {
            let own: Vec<&Edge> = check.edges().iter().filter(|e| !e.from_group && e.origins.contains(x)).collect();
            let is_there = |e: &&&Edge| check.is_implemented(&e.targets);
            let demands: Vec<&Edge> = own.iter().filter(|e| e.triggers()).filter(is_there).copied().collect();
            let known: Vec<&Edge> = own.iter().filter(|e| e.is_flow()).copied().collect();
            let outcomes: Vec<&Edge> = known.iter().filter(is_there).copied().collect();
            let free = outcomes.len() < known.len();
            for y in self.implementing(x) {
                let open = demands.iter().filter(|e| !check.is_merged(y, e)).count();
                let strict = !free && open > 0 && open == demands.len();
                if strict && !(x.is_end_state() && self.state(y).is_end_state()) {
                    self.check_staying(y, &outcomes);
                }
                for t in &parts.exits[y] {
                    let labelled: Vec<&Edge> =
                        known.iter().filter(|e| implements_transition(t, &e.transition)).copied().collect();
                    if labelled.is_empty() && strict {
                        self.check_exit(y, t, &outcomes, false);
                    }
                    for e in labelled.into_iter().filter(|e| check.is_implemented(&e.targets)) {
                        if e.triggers() && !check.is_merged(y, e) {
                            self.check_exit(y, t, &[e], true);
                        }
                        if e.kind == AlpsTransitionType::Precedence {
                            self.check_possible(y, t, e);
                        }
                    }
                }
            }
        }
    }

    /// That everything ends while one part is still in `y`.
    fn check_staying(&mut self, y: usize, outcomes: &[&Edge]) {
        let runs = self.runs;
        let (goal, e) = (Goal::of(outcomes), outcomes[0]);
        if goal.targets.len() > MAX_TARGETS {
            return; // reported with its exits
        }
        let stop = |s: Step| goal.is_reached(s.memory) || runs.nodes[s.state].left == Some(y);
        let steps = runs.explore(runs.entering(y), &self.entering(&goal.targets), &stop);
        if let Some(s) = steps.iter().find(|&s| !stop(s) && runs.can_end(s.state)) {
            let message = format!(
                "The process can end in {}, but {} must come after it.{}",
                quoted(self.state(y)),
                demanded(outcomes),
                self.waiting(s.state)
            );
            let key = format!("stay {} {y}", e.transition.iri());
            let ends = (e.transition.as_element(), self.parts.states[y].as_element());
            self.add(key, (e.rule(), Severity::Error), ends, message, &runs.run(&steps, s));
        }
    }

    fn check_exit(&mut self, y: usize, t: &Transition, demands: &[&Edge], known: bool) {
        let runs = self.runs;
        let start = runs.leaving(y, t);
        if start.is_empty() {
            return;
        }
        let (goal, e) = (Goal::of(demands), demands[0]);
        if goal.targets.len() > MAX_TARGETS {
            too_many_targets(self.context, e);
            return;
        }
        let memory = self.entering(&goal.targets);
        let done = |s: Step| goal.is_reached(s.memory) || !known && runs.nodes[s.state].entered.contains(&y);
        let steps = runs.explore(start, &memory, &done);
        let key = format!("{} {}", t.iri(), e.transition.iri());
        let after = format!("After leaving {} by {}", quoted(self.state(y)), quoted(t));
        let what = demanded(demands);
        let ends = (e.transition.as_element(), self.parts.states[y].as_element());
        if let Some(s) = steps.iter().find(|&s| !done(s) && runs.can_end(s.state)) {
            let message = format!("{after} the process can end without {what}.{}", self.waiting(s.state));
            let run = runs.run(&steps, s);
            drop(memory);
            self.add(format!("end {key}"), (e.rule(), Severity::Error), ends, message, &run);
            return;
        }
        if runs.incomplete {
            return; // the way there may be among the runs left out
        }
        let good = runs.hopeful(&steps, &memory, &|s| !done(s), &done);
        drop(memory);
        let Some(bad) = steps.iter().find(|s| !good.contains(s)) else { return };
        let run = runs.run(&steps, bad);
        if good.is_empty() {
            let severity = if known { Severity::Error } else { Severity::Note };
            let message = format!("{after}, {what} can never be reached.");
            self.add(format!("never {key}"), ("B16", severity), ends, message, &run);
        } else {
            let message = format!("{after} the process can get to where {what} can no longer be reached.");
            self.add(format!("trapped {key}"), ("B16", Severity::Note), ends, message, &run);
        }
    }

    /// Precedence alone demands nothing after A, but its exit must be able to lead to B.
    fn check_possible(&mut self, y: usize, t: &Transition, e: &Edge) {
        let runs = self.runs;
        let start = runs.leaving(y, t);
        if start.is_empty() || runs.incomplete {
            return;
        }
        let steps = runs.explore(start, &|_, _| 0, &|_| false);
        let entered: HashSet<usize> = steps.iter().flat_map(|s| runs.nodes[s.state].entered.iter().copied()).collect();
        for b in &e.targets {
            if !self.implementing(b).iter().any(|s| entered.contains(s)) {
                let state = &self.parts.states[y];
                let message =
                    format!("After leaving {} by {}, {} can never be reached.", quoted(state), quoted(t), quoted(b));
                let key = format!("possible {} {}", t.iri(), b.iri());
                self.add(key, ("B16", Severity::Error), (&e.transition, state), message, &[]);
            }
        }
    }

    /// Who waits for a message that never comes.
    fn waiting(&self, node: usize) -> String {
        let stays = |s: usize| format!("{} stays in {}", quoted(self.subject_of(s)), quoted(self.state(s)));
        let all: Vec<String> = self.runs.unfinished(node).into_iter().map(stays).collect();
        if all.is_empty() { String::new() } else { format!(" {} forever.", all.join(" and ")) }
    }

    // ---------------------------------------------------------------- what must come before

    fn check_precedences(&mut self) {
        let check = self.check;
        let mut before: OrderedMap<State, Vec<&Edge>> = OrderedMap::new();
        for e in check.edges().iter().filter(|e| e.precedes()) {
            for b in &e.targets {
                before.get_or_add(b.clone(), Vec::new).push(e);
            }
        }
        for (b, rules) in before.entries() {
            let targets = self.implementing(b);
            if targets.is_empty() || b.is_initial_state() || check.may_come_first(b) {
                continue;
            }
            if !rules.iter().all(|e| check.is_implemented(&e.origins)) {
                continue;
            }
            self.check_before(b, rules, &targets);
        }
    }

    fn check_before(&mut self, b: &State, rules: &[&Edge], targets: &BTreeSet<usize>) {
        let runs = self.runs;
        let (groups, singles): (Vec<&Edge>, Vec<&Edge>) = rules.iter().partition(|e| e.from_group);
        let single = singles.iter().flat_map(|e| self.check.implementing_any(&e.origins)).collect();
        let members: LinkedSet<State> = groups.iter().flat_map(|e| e.origins.iter().cloned()).collect();
        let members = members.into_vec();
        if members.len() > MAX_TARGETS {
            let what = format!("The groups before {} have too many states.", quoted(b));
            self.context.not_supported(true, b, &what);
            return;
        }
        let mut bits = vec![single];
        bits.extend(self.bits(&members));
        let enough: Vec<u32> = [1].into_iter().chain(groups.iter().map(|e| mask(&e.origins, &members, 2))).collect();
        let allowed = |m: u32| enough.iter().any(|n| m & n == *n);
        let visit = visiting(bits);
        let memory = |node: usize, m: u32| runs.nodes[node].left.map_or(m, |left| visit(left, m));
        let steps = runs.explore([0], &memory, &|s| allowed(s.memory));
        for s in steps.iter() {
            // One state for both, B and what must come before it, is fine (B11).
            let wrong = |y: &&usize| targets.contains(y) && !allowed(visit(**y, s.memory));
            let Some(&y) = runs.nodes[s.state].entered.iter().find(wrong) else { continue };
            let (e, state) = (rules[0], &self.parts.states[y]);
            let message = format!(
                "{} can come before {} is done.",
                quoted(state),
                alternatives(rules.iter().map(|r| names_of(&r.origins)))
            );
            let run = runs.run(&steps, s);
            let ends = (e.transition.as_element(), state.as_element());
            self.add(format!("before {}", b.iri()), (e.rule(), Severity::Error), ends, message, &run);
            return;
        }
    }

    // ---------------------------------------------------------------- groups of states, flow restrictors

    fn check_group_origins(&mut self) {
        let (check, runs, parts) = (self.check, self.runs, self.parts);
        for e in check.edges() {
            if !e.from_group || !e.is_flow() || !check.is_implemented(&e.origins) {
                continue;
            }
            let ends = (e.transition.as_element(), parts.subjects[0].as_element());
            let visit = visiting(self.bits(&e.origins));
            let all: u32 = (1 << e.origins.len()) - 1;
            // A state without exits is never left.
            let visited = |node: usize, m: u32| {
                let node = &runs.nodes[node];
                let stays = node.entered.iter().filter(|&&s| parts.exits[s].is_empty());
                node.left.iter().chain(stays).fold(m, |m, &s| visit(s, m))
            };
            let origins = names_of(&e.origins);
            if !runs.explore([0], &visited, &|_| false).iter().any(|s| s.memory == all) {
                if !runs.incomplete {
                    let message = format!(
                        "No run visits all of {origins}, but only together they lead to {}.",
                        names_of(&e.targets)
                    );
                    self.add(format!("all {}", e.transition.iri()), ("B13", Severity::Error), ends, message, &[]);
                }
                continue;
            }
            if !e.triggers() || !check.is_implemented(&e.targets) {
                continue;
            }
            let members = check.implementing_any(&e.origins);
            for c in &e.targets {
                let targets = self.implementing(c);
                let done = all + 1;
                let memory = |n: usize, m: u32| {
                    let node = &runs.nodes[n];
                    let now = visited(n, m & all);
                    if now == all && node.entered.iter().any(|s| targets.contains(s)) {
                        return now | done;
                    }
                    if node.left.is_some_and(|s| members.contains(&s)) { now } else { now | m & done }
                };
                let after = runs.explore([0], &memory, &|_| false);
                let owing = |s: Step| s.memory == all;
                let key = format!("{} {}", e.transition.iri(), c.iri());
                if let Some(end) = after.iter().find(|&s| owing(s) && runs.can_end(s.state)) {
                    let message = format!(
                        "After {origins} the process can end without {}.{}",
                        quoted(c),
                        self.waiting(end.state)
                    );
                    let run = runs.run(&after, end);
                    self.add(format!("group {key}"), ("B13", Severity::Error), ends, message, &run);
                } else if !runs.incomplete {
                    let good = runs.hopeful(&after, &memory, &owing, &|_| false);
                    let Some(s) = after.iter().find(|s| !good.contains(s)) else { continue };
                    let message =
                        format!("After {origins} the process can get to where it can no longer reach {}.", quoted(c));
                    let run = runs.run(&after, s);
                    self.add(format!("trapped {key}"), ("B13", Severity::Note), ends, message, &run);
                }
            }
        }
    }

    fn check_flow_restrictors(&mut self) {
        for e in self.check.edges().iter().filter(|e| e.kind == AlpsTransitionType::FlowRestrictor) {
            self.restrict(e, &e.origins, &e.targets);
            if is_bi_directional(e) {
                self.restrict(e, &e.targets, &e.origins);
            }
        }
    }

    fn restrict(&mut self, e: &Edge, origins: &[State], targets: &[State]) {
        let (runs, parts) = (self.runs, self.parts);
        let forbidden = self.check.implementing_any(targets);
        for y in self.check.implementing_any(origins) {
            let start = runs.entering(y);
            // At the start all parts begin at once, so any of them may be the later one.
            let at_once = &runs.nodes[0].entered;
            let other = at_once.iter().find(|&&s| s != y && forbidden.contains(&s)).filter(|_| at_once.contains(&y));
            let (later, run) = if let Some(&other) = other {
                (other, vec![0])
            } else {
                let then: BTreeSet<usize> = start.iter().flat_map(|&n| runs.next(n)).copied().collect();
                let steps = runs.explore(then, &|_, _| 0, &|_| false);
                let entered = |s: Step| runs.nodes[s.state].entered[0];
                let Some(s) = steps.iter().find(|&s| forbidden.contains(&entered(s))) else { continue };
                let all = runs.explore(start, &|_, _| 1, &|_| false);
                let last = all.iter().find(|&x| x.state == s.state && all.has_before(x));
                (entered(s), last.map_or_else(|| runs.run(&steps, s), |last| runs.run(&all, last)))
            };
            let message = format!(
                "{} can come after {}, which a flow restrictor forbids.",
                quoted(&parts.states[later]),
                quoted(&parts.states[y])
            );
            let key = format!("restrict {} {y}", e.transition.iri());
            self.add(key, ("B10", Severity::Error), (&e.transition, &parts.states[y]), message, &run);
        }
    }
}
