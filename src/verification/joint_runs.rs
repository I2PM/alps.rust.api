//! The runs of several subjects that work together, as a graph (rule S11). A situation is the state each of them is in
//! and the messages between them that wait in an input pool. A node of the graph is a step that led to a situation: one
//! subject left a state and entered the next one.

use std::collections::{HashMap, HashSet, VecDeque};

use super::exchange::Exchange;
use super::flow::{Step, Steps};
use super::groups::Groups;
use super::linked_set::LinkedSet;
use crate::element::{ElementView, PassElement, State, Subject, Transition};
use crate::kinds::TransitionKind;

/// More steps than this would take too long.
const MAX_NODES: usize = 150_000;
/// So many equal messages may wait; see [`JointRuns::new`].
const MAX_WAITING: u32 = 2;
/// The number of news a situation can remember.
const MAX_NEWS: usize = 31;

/// What the graph is built from. The states of all parts are numbered together.
pub(super) struct Parts<'p> {
    pub(super) subjects: &'p [Subject],
    pub(super) states: &'p [State],
    /// The part each state belongs to.
    pub(super) part_of: Vec<usize>,
    /// The first state of each part.
    pub(super) initial: Vec<usize>,
    /// The exits of each state.
    pub(super) exits: Vec<Vec<Transition>>,
    pub(super) targets: HashMap<Transition, usize>,
    /// Whether each state implements one of X.
    pub(super) matters: Vec<bool>,
    /// Message exchanges of Y, for every subject in a group.
    pub(super) exchanges: &'p [Exchange],
    /// Whether a message can be received as another one.
    pub(super) fits: &'p dyn Fn(Option<&PassElement>, Option<&PassElement>) -> bool,
    /// Whether X itself says when this message comes.
    pub(super) is_in_specification: &'p dyn Fn(&Transition) -> bool,
}

/// A step. `left` and `by` are missing for the start, where every part enters its first state.
pub(super) struct Node {
    situation: usize,
    pub(super) entered: Vec<usize>,
    pub(super) left: Option<usize>,
    by: Option<usize>,
}

/// How the memory of a step follows from the node entered and the memory before.
pub(super) type NodeMemory<'m> = &'m dyn Fn(usize, u32) -> u32;
type Test<'t> = &'t dyn Fn(Step) -> bool;

/// Messages of one kind from one part to another.
#[derive(PartialEq)]
struct Channel {
    from: usize,
    to: usize,
    message: Option<PassElement>,
}

/// An exit of a state with everything the search needs to know about it. In the steps of these searches,
/// `state` is the number of a node.
struct Way {
    transition: usize,
    target: usize,
    kind: TransitionKind,
    /// The parts it can exchange its message with; `None` stands for everybody outside.
    partners: Vec<Option<usize>>,
    /// The channels of a send transition for each of the partners, or those a receive transition can receive from.
    channels: Vec<usize>,
    /// The news it brings to subjects outside.
    news: u32,
    /// The news that must be there before it can receive from outside.
    needed: u32,
}

pub(super) struct JointRuns<'p> {
    parts: &'p Parts<'p>,
    /// If true, two waiting messages stand for two or more. This allows all possible runs and maybe others.
    unbounded: bool,
    /// If true, what comes from outside may have to wait until another part has sent something there.
    after_news: bool,
    channels: Vec<Channel>,
    ways: Vec<Vec<Way>>,
    transitions: HashMap<Transition, usize>,
    aside: Vec<bool>,
    /// Subjects outside through which one part may have to wait for another.
    pub(super) informed: LinkedSet<Subject>,

    numbers: HashMap<Box<[u32]>, usize>,
    situations: Vec<Box<[u32]>>,
    next: Vec<Vec<usize>>,
    ends: Vec<bool>,
    pub(super) nodes: Vec<Node>,
    node_numbers: HashMap<(usize, usize), usize>,
    before: Steps<Step>,
    /// Whether runs were left out, because too many messages were waiting.
    pub(super) incomplete: bool,
    pub(super) too_large: bool,
}

impl<'p> JointRuns<'p> {
    pub(super) fn new(parts: &'p Parts<'p>, unbounded: bool, after_news: bool) -> Self {
        let mut runs = JointRuns {
            parts,
            unbounded,
            after_news,
            channels: Vec::new(),
            ways: Vec::new(),
            transitions: HashMap::new(),
            aside: Vec::new(),
            informed: LinkedSet::new(),
            numbers: HashMap::new(),
            situations: Vec::new(),
            next: Vec::new(),
            ends: Vec::new(),
            nodes: Vec::new(),
            node_numbers: HashMap::new(),
            before: Steps::new(),
            incomplete: false,
            too_large: false,
        };
        runs.read_messages();
        runs.aside = (0..parts.states.len()).map(|s| runs.is_aside(s)).collect();
        let mut start: Vec<u32> = parts.initial.iter().map(|&s| s as u32).collect();
        start.resize(parts.subjects.len() + runs.channels.len() + 1, 0);
        let situation = runs.situation(start.into());
        runs.nodes.push(Node { situation, entered: parts.initial.clone(), left: None, by: None });
        let mut s = 0;
        while s < runs.situations.len() && !runs.too_large {
            runs.expand(s);
            s += 1;
        }
        if !runs.too_large {
            runs.before = runs.explore([0], &|_, _| 0, &|_| false);
        }
        runs
    }

    // ---------------------------------------------------------------- messages

    fn partners(&self, t: &Transition, own: usize) -> Vec<Option<usize>> {
        let mut result: LinkedSet<Option<usize>> = LinkedSet::new();
        match t.partner() {
            None => {
                result.insert(None);
                if t.kind() == TransitionKind::Receive {
                    result.extend((0..self.parts.subjects.len()).map(Some));
                }
            }
            Some(partner) => {
                let mut all = Groups::content(&partner);
                if all.is_empty() {
                    all.insert(partner);
                }
                for s in all.iter().filter(|s| !Groups::is_group(s) || s.members().is_empty()) {
                    result.insert(self.parts.subjects.iter().position(|p| p == s));
                }
            }
        }
        if result.contains(&Some(own)) {
            result.retain(|p| *p != Some(own));
            result.insert(None);
        }
        result.into_vec()
    }

    fn read_messages(&mut self) {
        let parts = self.parts;
        // In the order in which the parts can get to them.
        let mut order: Vec<usize> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        let mut todo = VecDeque::new();
        for &s in &parts.initial {
            seen.insert(s);
            todo.push_back(s);
        }
        while let Some(state) = todo.pop_front() {
            order.push(state);
            for t in &parts.exits[state] {
                let target = parts.targets[t];
                if seen.insert(target) {
                    todo.push_back(target);
                }
            }
        }
        // What a part tells to a subject outside.
        let mut news: LinkedSet<(usize, String)> = LinkedSet::new();
        for &state in &order {
            let own = parts.part_of[state];
            for t in parts.exits[state].iter().filter(|t| t.kind() == TransitionKind::Send) {
                for p in self.partners(t, own) {
                    match p {
                        Some(to) => {
                            let channel = Channel { from: own, to, message: message_of(t) };
                            if !self.channels.contains(&channel) {
                                self.channels.push(channel);
                            }
                        }
                        None => news.extend(self.outsiders(t).into_iter().map(|o| (own, o))),
                    }
                }
            }
        }
        // With too many of them, everything may come from outside at any time.
        let news = if news.len() > MAX_NEWS { Vec::new() } else { news.into_vec() };
        let mut conditions: HashMap<&Transition, u32> = HashMap::new();
        for &state in &order {
            let own = parts.part_of[state];
            for t in parts.exits[state].iter().filter(|t| t.kind() == TransitionKind::Receive) {
                let Some(partner) = t.partner().filter(|_| self.partners(t, own).contains(&None)) else { continue };
                if (parts.is_in_specification)(t) {
                    continue;
                }
                let outsiders = self.outsiders(t);
                let mut needed = 0;
                for (n, (from, outsider)) in news.iter().enumerate() {
                    if *from != own && self.reached_from(outsider).iter().any(|o| outsiders.contains(o)) {
                        needed |= 1 << n;
                    }
                }
                if needed != 0 {
                    conditions.insert(t, needed);
                    self.informed.insert(partner);
                }
            }
        }
        for (state, exits) in parts.exits.iter().enumerate() {
            let own = parts.part_of[state];
            let mut ways = Vec::new();
            for t in exits {
                let partners = self.partners(t, own);
                let message = message_of(t);
                let channels = match t.kind() {
                    // Only states that no part gets to have messages without a channel.
                    TransitionKind::Send => {
                        let channel = |to| {
                            self.channels.iter().position(|c| *c == Channel { from: own, to, message: message.clone() })
                        };
                        partners.iter().flatten().filter_map(|&to| channel(to)).collect()
                    }
                    TransitionKind::Receive => {
                        let fits = |c: &Channel| {
                            c.to == own
                                && partners.contains(&Some(c.from))
                                && (parts.fits)(c.message.as_ref(), message.as_ref())
                        };
                        (0..self.channels.len()).filter(|&c| fits(&self.channels[c])).collect()
                    }
                    _ => Vec::new(),
                };
                let outsiders = if t.kind() == TransitionKind::Send { self.outsiders(t) } else { LinkedSet::new() };
                let is_told = |(from, o): &(usize, String)| *from == own && outsiders.contains(o);
                let told = news.iter().enumerate().filter(|(_, n)| is_told(n)).fold(0, |m, (n, _)| m | 1 << n);
                let count = self.transitions.len();
                ways.push(Way {
                    transition: *self.transitions.entry(t.clone()).or_insert(count),
                    target: parts.targets[t],
                    kind: t.kind(),
                    partners,
                    channels,
                    news: told,
                    needed: conditions.get(t).copied().unwrap_or(0),
                });
            }
            self.ways.push(ways);
        }
    }

    fn is_part(&self, s: &PassElement) -> bool {
        self.parts.subjects.iter().any(|p| p.as_element() == s)
    }

    fn outsiders(&self, t: &Transition) -> LinkedSet<String> {
        let Some(partner) = t.partner() else { return LinkedSet::new() };
        let content = Groups::content(&partner);
        let all = [partner].into_iter().chain(content);
        all.filter(|s| !self.is_part(s)).map(|s| s.iri().to_string()).collect()
    }

    /// Everybody outside who may learn of something this subject was told.
    fn reached_from(&self, outsider: &str) -> HashSet<String> {
        let mut result = HashSet::from([outsider.to_string()]);
        let mut more = true;
        while more {
            more = false;
            for e in self.parts.exchanges {
                if result.contains(e.sender.iri()) && !self.is_part(&e.receiver) {
                    more |= result.insert(e.receiver.iri().to_string());
                }
            }
        }
        result
    }

    // ---------------------------------------------------------------- building

    fn situation(&mut self, values: Box<[u32]>) -> usize {
        if let Some(&known) = self.numbers.get(&values) {
            return known;
        }
        let number = self.situations.len();
        self.situations.push(values.clone());
        self.numbers.insert(values, number);
        number
    }

    fn expand(&mut self, number: usize) {
        let now = self.situations[number].clone();
        let ways = std::mem::take(&mut self.ways);
        let (next, end) = self.steps(&now, &ways);
        self.ways = ways;
        self.next.push(next);
        self.ends.push(end);
        self.too_large |= self.nodes.len() > MAX_NODES;
    }

    /// The nodes after a situation, and whether everything can stop there.
    fn steps(&mut self, now: &[u32], ways: &[Vec<Way>]) -> (Vec<usize>, bool) {
        let count = self.parts.subjects.len();
        let moved = |p: usize, way: &Way| {
            let mut then: Box<[u32]> = now.into();
            then[p] = way.target as u32;
            then
        };
        for (p, &state) in now[..count].iter().enumerate() {
            let state = state as usize;
            if self.aside[state] {
                let way = &ways[state][0];
                return (vec![self.node(moved(p, way), state, way)], false);
            }
        }
        let mut steps: LinkedSet<usize> = LinkedSet::new();
        let mut end = true;
        for (p, &state) in now[..count].iter().enumerate() {
            let state = state as usize;
            let mut any = false;
            let mut must_go_on = false; // a message for it is waiting
            let mut open = false; // what it waits for may still come, or was left out
            for way in &ways[state] {
                match way.kind {
                    TransitionKind::Send => {
                        let mut channels = way.channels.iter();
                        for partner in &way.partners {
                            let mut then = moved(p, way);
                            if partner.is_some() {
                                let Some(c) = channels.next().map(|c| count + c) else { continue };
                                if then[c] < MAX_WAITING {
                                    then[c] += 1;
                                } else if !self.unbounded {
                                    self.incomplete = true;
                                    open = true;
                                    continue;
                                }
                            } else if self.after_news {
                                then[now.len() - 1] |= way.news;
                            }
                            any = true;
                            steps.insert(self.node(then, state, way));
                        }
                    }
                    TransitionKind::Receive => {
                        for c in way.channels.iter().map(|c| count + c).filter(|&c| now[c] != 0) {
                            must_go_on = true;
                            any = true;
                            let mut then = moved(p, way);
                            then[c] -= 1;
                            steps.insert(self.node(then, state, way));
                            if self.unbounded && now[c] == MAX_WAITING {
                                steps.insert(self.node(moved(p, way), state, way));
                            }
                        }
                        if way.partners.contains(&None) {
                            let needed = if self.after_news { way.needed } else { 0 };
                            if needed == 0 || now[now.len() - 1] & needed != 0 {
                                any = true;
                                steps.insert(self.node(moved(p, way), state, way));
                            } else {
                                open = true;
                            }
                        }
                    }
                    _ => {
                        any = true;
                        steps.insert(self.node(moved(p, way), state, way));
                    }
                }
            }
            end &= !any && !open || self.parts.states[state].is_end_state() && !must_go_on;
        }
        (steps.into_vec(), end)
    }

    /// Whether a part is in a state where only one thing can happen, which matters neither to X nor to the other parts.
    /// Then it makes no difference when it happens, and only the runs where it happens at once are followed.
    fn is_aside(&self, state: usize) -> bool {
        // Not in a circle of such states: the others would never get their turn.
        let mut seen = HashSet::new();
        let mut now = state;
        while self.is_aside_alone(now) {
            if !seen.insert(now) {
                return false;
            }
            now = self.ways[now][0].target;
        }
        !seen.is_empty()
    }

    fn is_aside_alone(&self, state: usize) -> bool {
        let [way] = &self.ways[state][..] else { return false };
        if self.parts.states[state].is_end_state() || self.parts.matters[state] || self.parts.matters[way.target] {
            return false;
        }
        let sends = way.kind == TransitionKind::Send;
        // What is told outside, or awaited from there, matters if others may depend on it.
        !(sends || way.kind == TransitionKind::Receive)
            || way.partners == [None] && !(self.after_news && (sends || way.needed != 0))
    }

    fn node(&mut self, then: Box<[u32]>, left: usize, by: &Way) -> usize {
        let situation = self.situation(then);
        let nodes = &mut self.nodes;
        *self.node_numbers.entry((situation, by.transition)).or_insert_with(|| {
            nodes.push(Node { situation, entered: vec![by.target], left: Some(left), by: Some(by.transition) });
            nodes.len() - 1
        })
    }

    // ---------------------------------------------------------------- searching

    pub(super) fn next(&self, node: usize) -> &[usize] {
        &self.next[self.nodes[node].situation]
    }

    /// Whether everything can stop here: every part is in an end state or waits for a message that never comes.
    pub(super) fn can_end(&self, node: usize) -> bool {
        self.ends[self.nodes[node].situation]
    }

    /// The states of the parts that are not in an end state after a step.
    pub(super) fn unfinished(&self, node: usize) -> Vec<usize> {
        let now = &self.situations[self.nodes[node].situation][..self.parts.subjects.len()];
        now.iter().map(|&s| s as usize).filter(|&s| !self.parts.states[s].is_end_state()).collect()
    }

    /// The nodes where a state was entered.
    pub(super) fn entering(&self, state: usize) -> Vec<usize> {
        (0..self.nodes.len()).filter(|&n| self.nodes[n].entered.contains(&state)).collect()
    }

    /// The nodes where a state was left by a transition.
    pub(super) fn leaving(&self, state: usize, by: &Transition) -> Vec<usize> {
        let Some(&by) = self.transitions.get(by) else { return Vec::new() };
        let is_wanted = |n: &Node| n.left == Some(state) && n.by == Some(by);
        (0..self.nodes.len()).filter(|&n| is_wanted(&self.nodes[n])).collect()
    }

    /// All steps from these nodes on, each with the one before it. The memory of the first ones starts with 0.
    pub(super) fn explore(&self, from: impl IntoIterator<Item = usize>, memory: NodeMemory, stop: Test) -> Steps<Step> {
        let mut steps = Steps::new();
        for n in from {
            steps.add(Step { state: n, memory: memory(n, 0) }, None);
        }
        let mut i = 0;
        while i < steps.len() {
            let s = steps.get(i);
            if !stop(s) {
                for &n in self.next(s.state) {
                    steps.add(Step { state: n, memory: memory(n, s.memory) }, Some(i));
                }
            }
            i += 1;
        }
        steps
    }

    /// The steps from which a step can be reached that owes nothing.
    pub(super) fn hopeful(&self, steps: &Steps<Step>, memory: NodeMemory, owing: Test, stop: Test) -> HashSet<Step> {
        let mut back: HashMap<Step, Vec<Step>> = HashMap::new();
        let mut good = HashSet::new();
        for s in steps.iter() {
            if !owing(s) {
                good.insert(s);
            }
            if stop(s) {
                continue;
            }
            for &n in self.next(s.state) {
                back.entry(Step { state: n, memory: memory(n, s.memory) }).or_default().push(s);
            }
        }
        let mut todo: Vec<Step> = good.iter().copied().collect();
        while let Some(s) = todo.pop() {
            for &before in back.get(&s).into_iter().flatten() {
                if good.insert(before) {
                    todo.push(before);
                }
            }
        }
        good
    }

    /// The run from the very start to a step found by [`explore`](Self::explore), as nodes.
    pub(super) fn run(&self, steps: &Steps<Step>, end: Step) -> Vec<usize> {
        let run = steps.run(end);
        let first = run.first().map_or(end.state, |s| s.state);
        let mut result = self.before.run(Step { state: first, memory: 0 });
        result.extend(run.into_iter().skip(1));
        result.into_iter().map(|s| s.state).collect()
    }
}

fn message_of(t: &Transition) -> Option<PassElement> {
    t.message_type().map(|m| m.as_element().clone())
}
