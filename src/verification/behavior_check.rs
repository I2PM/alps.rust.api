//! Compares one behavior of X with the behavior of the subject of Y that implements it, or a macro or guard of X with the
//! one of Y that implements it (rules B1 to B28). What a macro called by Y does inside is a detail of the state that
//! calls it.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;

use super::additional_guards::AdditionalGuards;
use super::context::{Context, implemented, is_provided, sided};
use super::exchange::{Exchange, ExchangeType, element};
use super::finding::{Mode, Severity};
use super::flow::{Failure, FailureKind, Flow, Step, visiting};
use super::groups::{Groups, SubjectMap};
use super::guard::Guard;
use super::joint_check::JointCheck;
use super::joint_runs::Parts;
use super::linked_set::LinkedSet;
use super::messages::Match;
use super::names::{self, all_quoted, iri_of, quoted, strip};
use super::segments::{Path, Problem, Segments, within};
use super::situations::{Place, Situation, Situations, exits, is_anytime};
use crate::element::{ElementView, PassElement, State, Subject, SubjectBehavior, Transition};
use crate::kinds::{AlpsTransitionType, StateKind, TransitionKind};
use crate::sisi::java::OrderedMap;
use crate::vocabulary::{alps, standard_pass as sp};

/// Groups larger than this would take too long to check.
const MAX_GROUP: usize = 12;
/// More situations in one choice segment are not checked.
const MAX_SITUATIONS: usize = 100_000;
/// More targets than this do not fit into the memory of a run.
pub(super) const MAX_TARGETS: usize = 30;

static NONE: BTreeSet<usize> = BTreeSet::new();

/// A rule drawn in X as a transition. Origins or targets are several states if they are a group.
#[derive(Debug, Clone)]
pub(super) struct Edge {
    pub(super) transition: Transition,
    pub(super) kind: AlpsTransitionType,
    pub(super) origins: Vec<State>,
    pub(super) targets: Vec<State>,
    pub(super) from_group: bool,
    pub(super) to_group: bool,
}

impl Edge {
    /// Whether B must come after A.
    pub(super) fn triggers(&self) -> bool {
        use AlpsTransitionType::{Finalized, None, Trigger};
        matches!(self.kind, None | Trigger | Finalized)
    }

    /// Whether B may only come after A.
    pub(super) fn precedes(&self) -> bool {
        use AlpsTransitionType::{Finalized, None, Precedence};
        matches!(self.kind, None | Precedence | Finalized)
    }

    pub(super) fn rule(&self) -> &'static str {
        if self.from_group {
            return "B13";
        }
        if self.to_group {
            return "B12";
        }
        match self.kind {
            AlpsTransitionType::Trigger => "B5",
            AlpsTransitionType::Precedence => "B6",
            AlpsTransitionType::Finalized => "B9",
            AlpsTransitionType::FlowRestrictor => "B10",
            AlpsTransitionType::Advice => "B15",
            AlpsTransitionType::None => "B7",
        }
    }

    /// Whether it is part of the flow, and neither an advice nor a flow restrictor.
    pub(super) fn is_flow(&self) -> bool {
        !matches!(self.kind, AlpsTransitionType::Advice | AlpsTransitionType::FlowRestrictor)
    }

    pub(super) fn describe(&self) -> String {
        format!("{} ({} to {})", quoted(&self.transition), names_of(&self.origins), names_of(&self.targets))
    }
}

/// What has to come: all targets of one of the demands.
pub(super) struct Goal {
    pub(super) targets: Vec<State>,
    enough: Vec<u32>,
}

impl Goal {
    pub(super) fn of(demands: &[&Edge]) -> Self {
        let targets = demands.iter().flat_map(|e| e.targets.iter().cloned()).collect::<LinkedSet<_>>().into_vec();
        let enough = demands.iter().map(|e| mask(&e.targets, &targets, 1)).collect();
        Goal { targets, enough }
    }

    pub(super) fn is_reached(&self, memory: u32) -> bool {
        self.enough.iter().any(|m| memory & m == *m)
    }
}

/// The bits of some states in a memory with one bit for each of `all`, the first one being `first`.
pub(super) fn mask(states: &[State], all: &[State], first: u32) -> u32 {
    let places = states.iter().filter_map(|s| all.iter().position(|a| a == s));
    places.fold(0, |m, i| m | first.wrapping_shl(i as u32))
}

/// Something that can interrupt this macro or guard (B24): a guard, or a timeout or cancellation of the state that calls
/// the macro.
#[derive(Debug, Clone)]
struct Interrupter {
    name: String,
    /// Whether X allows that too.
    permitted: bool,
    /// Whether the macro is always called again afterwards.
    restarts: bool,
}

/// A guard that is limited to certain states and may name some inside this macro or guard (B24).
#[derive(Debug, Clone)]
struct Limited {
    guard: Rc<Guard>,
    /// The guards of X it implements that can interrupt here.
    in_x: Vec<Rc<Guard>>,
    /// Whether what X allows is not known.
    permitted: bool,
    restarts: bool,
}

pub(super) struct BehaviorCheck<'a> {
    context: &'a Context,
    /// IRI of a subject of X to the subjects and groups of Y that may be the partner of a message in its place.
    implementers: &'a SubjectMap,
    x_exchanges: &'a [Exchange],
    x_subject: Subject,
    x_behavior: SubjectBehavior,
    /// The subjects of Y that share the behavior of X, and their behaviors: normally only one (S11).
    parts: Vec<Subject>,
    y_behaviors: Vec<SubjectBehavior>,

    flow: Flow,
    y_states: Vec<State>,
    number: HashMap<State, usize>,
    /// The number in `parts` of the subject each state of Y belongs to.
    part_of: HashMap<usize, usize>,
    /// IRI of a state of X to the numbers of the states of Y that implement it.
    implementing: OrderedMap<String, BTreeSet<usize>>,
    x_states: OrderedMap<String, State>,
    /// States of X that mean the same as another one, which stands for all of them: returns to origin (a macro has only
    /// one outcome) and references to the same state.
    stands_for: HashMap<State, State>,
    /// The names of the numbers in `flow` that stand for guards.
    guard_names: HashMap<usize, String>,
    /// Whether the behavior of Y is itself only a specification, which leaves something open (C2).
    open: bool,
    /// The transitions of groups in an abstract behavior of Y, to the gaps in `flow` that stand for them.
    gaps: OrderedMap<Transition, Option<usize>>,
    /// The choice segments of both behaviors. In Y, a state in a path has one number for every situation of the other
    /// paths.
    x_segments: Rc<Segments>,
    y_segments: Rc<Segments>,
    /// Only when a path of X is compared with one of Y: these two (H4).
    x_path: Option<Rc<Path>>,
    y_path: Option<Rc<Path>>,
    /// Where a run can be right after a transition that lies in a path.
    after_in_path: HashMap<Transition, BTreeSet<usize>>,
    /// The flattened choice segments of Y (without those inside others), and the situation each of their numbers stands
    /// for.
    situations: Vec<Situations>,
    situation_of: HashMap<usize, Rc<Situation>>,
    /// Numbers of states in a segment that no run has reached so far.
    unreached: HashSet<usize>,
    /// The guards of Y that do not always return, those of X they implement, and the numbers that stand for them.
    y_guards: OrderedMap<Rc<Guard>, Vec<Rc<Guard>>>,
    /// Guards that implement one of X that cannot be checked.
    unknown_guards: HashSet<Rc<Guard>>,
    guard_of: HashMap<usize, Rc<Guard>>,
    interrupters: Vec<Interrupter>,
    limited: Vec<Limited>,
    /// The numbers that stand for an interruption after which this macro or guard is not continued.
    abandoned: HashSet<usize>,
    /// Only when paths are compared: the check of the whole behavior.
    top: Option<&'a BehaviorCheck<'a>>,
    /// Whether something only Y has can end a segment around the compared paths.
    interrupted_above: bool,
    /// The states of X that stand for all with the same meaning, by their target ("" for a return).
    first_of_its_kind: HashMap<String, State>,
    /// Numbers in `flow` for "a path was just finished", where the run is in no state.
    between: HashSet<usize>,
    edges: Vec<Edge>,
    /// States of X that Y may leave out and does: optional ones and messages between merged subjects.
    left_out: LinkedSet<String>,
    /// States of X that may come first in Y, because nothing in X has to come before them.
    may_come_first: HashSet<String>,
}

// -------------------------------------------------------------------- what the other checks use too

/// The states of a behavior, including those inside groups and segments.
pub(super) fn states(behavior: &SubjectBehavior) -> Vec<State> {
    let mut result = LinkedSet::new();
    let mut todo = VecDeque::from(behavior.states());
    while let Some(s) = todo.pop_front() {
        if result.insert(s.clone()) {
            todo.extend(s.inner_states());
        }
    }
    result.into_vec()
}

pub(super) fn is_flow(t: &Transition) -> bool {
    !matches!(t.alps_type(), AlpsTransitionType::Advice | AlpsTransitionType::FlowRestrictor)
}

pub(super) fn implements_transition(y: &Transition, x: &Transition) -> bool {
    implemented(y).contains(x.iri())
}

/// Whether a truth value is stated as true.
pub(super) fn is_bi_directional(e: &Edge) -> bool {
    e.transition.values(alps::isBiDirectional).iter().any(|v| v == "true" || v == "1")
}

pub(super) fn demanded(demands: &[&Edge]) -> String {
    alternatives(demands.iter().map(|e| names_of(&e.targets)))
}

/// Different texts, joined by "or".
pub(super) fn alternatives(texts: impl IntoIterator<Item = String>) -> String {
    texts.into_iter().collect::<LinkedSet<_>>().into_vec().join(" or ")
}

pub(super) fn names_of(states: &[State]) -> String {
    all_quoted(states, " and ")
}

/// Whether a transition only says that something comes some time later or before.
fn is_loose(t: &Transition) -> bool {
    is_of_group(t) || matches!(t.alps_type(), AlpsTransitionType::Trigger | AlpsTransitionType::Precedence)
}

/// Whether a transition begins or ends at a group. It demands all members, so a way through one of them alone is not
/// what Y draws. Every other transition is taken as it is drawn (C2).
fn is_of_group(t: &Transition) -> bool {
    let is_group = |s: Option<State>| s.is_some_and(|s| s.kind() == StateKind::Group);
    is_flow(t) && (is_group(t.source()) || is_group(t.target()))
}

fn is_return(s: &State) -> bool {
    s.kind() == StateKind::ReturnToOrigin
}

/// A state, or everything in a group, also in groups inside it.
fn members(s: &State) -> Vec<State> {
    if s.kind() != StateKind::Group {
        return vec![s.clone()];
    }
    let mut result = LinkedSet::new();
    let mut seen = LinkedSet::from_iter([s.clone()]); // a group may lie in itself by mistake
    let mut todo = s.inner_states();
    todo.reverse();
    while let Some(inner) = todo.pop() {
        if inner.kind() != StateKind::Group {
            result.insert(inner);
        } else if seen.insert(inner.clone()) {
            todo.extend(inner.inner_states().into_iter().rev());
        }
    }
    result.into_vec()
}

fn members_of(s: Option<State>) -> Vec<State> {
    s.as_ref().map(members).unwrap_or_default()
}

fn bound(x: &State, property: &str, otherwise: usize) -> usize {
    // Not a number: no bound, as for "*".
    let numbers = x.values(property).into_iter().filter_map(|v| strip(&v).parse::<i32>().ok());
    numbers.filter_map(|n| usize::try_from(n).ok()).next().unwrap_or(otherwise)
}

/// A kind in words.
fn in_words(constant: &str) -> String {
    constant.to_lowercase().replace('_', " ")
}

impl<'a> BehaviorCheck<'a> {
    pub(super) fn new(
        context: &'a Context,
        implementers: &'a SubjectMap,
        x_exchanges: &'a [Exchange],
        (x_subject, x_behavior): (&Subject, &SubjectBehavior),
        parts: Vec<(Subject, SubjectBehavior)>,
    ) -> Self {
        let (parts, y_behaviors) = parts.into_iter().unzip();
        BehaviorCheck {
            context,
            implementers,
            x_exchanges,
            x_subject: x_subject.clone(),
            x_behavior: x_behavior.clone(),
            parts,
            y_behaviors,
            flow: Flow::default(),
            y_states: Vec::new(),
            number: HashMap::new(),
            part_of: HashMap::new(),
            implementing: OrderedMap::new(),
            x_states: OrderedMap::new(),
            stands_for: HashMap::new(),
            guard_names: HashMap::new(),
            open: false,
            gaps: OrderedMap::new(),
            x_segments: Rc::default(),
            y_segments: Rc::default(),
            x_path: None,
            y_path: None,
            after_in_path: HashMap::new(),
            situations: Vec::new(),
            situation_of: HashMap::new(),
            unreached: HashSet::new(),
            y_guards: OrderedMap::new(),
            unknown_guards: HashSet::new(),
            guard_of: HashMap::new(),
            interrupters: Vec::new(),
            limited: Vec::new(),
            abandoned: HashSet::new(),
            top: None,
            interrupted_above: false,
            first_of_its_kind: HashMap::new(),
            between: HashSet::new(),
            edges: Vec::new(),
            left_out: LinkedSet::new(),
            may_come_first: HashSet::new(),
        }
    }

    /// Another behavior of X and the one of a part of Y that implements it.
    fn inner(&self, x: &SubjectBehavior, part: &Subject, y: &SubjectBehavior) -> BehaviorCheck<'a> {
        let parts = vec![(part.clone(), y.clone())];
        BehaviorCheck::new(self.context, self.implementers, self.x_exchanges, (&self.x_subject, x), parts)
    }

    /// The check of the whole behavior, if this one is about a path of it.
    fn top(&self) -> &BehaviorCheck<'a> {
        self.top.unwrap_or(self)
    }

    fn y_subject(&self) -> &Subject {
        &self.parts[0]
    }

    fn y_behavior(&self) -> &SubjectBehavior {
        &self.y_behaviors[0]
    }

    /// The part of Y a state belongs to.
    fn part(&self, y: &State) -> &Subject {
        let part = self.number.get(y).and_then(|n| self.part_of.get(n)).copied().unwrap_or(0);
        &self.parts[part]
    }

    pub(super) fn run(mut self) {
        let mut pair: Vec<String> = [
            self.x_subject.as_element(),
            self.y_subject().as_element(),
            self.x_behavior.as_element(),
            self.y_behavior().as_element(),
        ]
        .map(|e| e.iri().to_string())
        .to_vec();
        pair.extend(self.interrupters.iter().map(|i| format!("{}{}{}", i.name, i.permitted, i.restarts)));
        pair.extend(self.limited.iter().map(|l| {
            let in_x: Vec<&str> = l.in_x.iter().map(|x| x.behavior.iri()).collect();
            format!("{}{}{}[{}]", l.guard.behavior.iri(), l.permitted, l.restarts, in_x.join(", "))
        }));
        if !self.context.compared.borrow_mut().insert(pair) {
            return;
        }
        let supported = self.is_supported(&self.x_behavior, true);
        if !self.read_y() || !supported || !self.read_x() {
            return;
        }
        if !is_provided(&self.x_behavior) && !is_provided(self.y_behavior()) && !self.read_guards() {
            return;
        }
        self.read_interrupters();
        if self.open {
            self.read_gaps();
        }
        self.check_rules();
        self.check_segments();
    }

    fn check_rules(&mut self) {
        self.check_states();
        self.check_merged_states();
        self.contract_left_out();
        self.check_exits();
        self.check_finalized_states();
        self.check_triggers();
        self.check_precedences();
        self.check_group_origins();
        self.check_final_transitions();
        self.check_flow_restrictors();
        self.check_reachability();
        self.check_macros();
    }

    // ---------------------------------------------------------------- several subjects of Y for one of X

    /// Compares a behavior of X with what several subjects of Y do together (S11).
    pub(super) fn run_together(mut self, y_exchanges: &[Exchange]) {
        let context = self.context;
        let mut supported = self.is_supported(&self.x_behavior, true);
        for (part, behavior) in self.parts.iter().zip(&self.y_behaviors) {
            supported &= self.is_supported_part(part, behavior);
        }
        let split = format!("The behavior of {} is split up over {}, but ", quoted(&self.x_subject), self.who());
        for b in self.y_behaviors.iter().filter(|b| self.is_open(b)) {
            let what = format!("{split}{} leaves something open itself. This is not supported yet.", quoted(b));
            context.not_supported(false, b, &what);
            supported = false;
        }
        if supported {
            self.x_segments = Rc::new(Segments::of(&self.x_behavior));
            self.check_segments_together();
        }
        for (i, b) in [&self.x_behavior].into_iter().chain(&self.y_behaviors).enumerate() {
            if !Segments::of(b).is_empty() {
                let what = format!("{split}{} uses choice segments. This is not supported yet.", quoted(b));
                context.not_supported(i == 0, b, &what);
                supported = false;
            }
        }
        if !supported || !self.read_y() || !self.read_x() {
            return;
        }
        for (part, behavior) in self.parts.iter().zip(&self.y_behaviors) {
            let guards = self.guards(part, behavior, false);
            AdditionalGuards::new(context, &self.x_subject, &self.x_behavior, &[]).check(behavior, &guards);
        }
        self.check_states();
        self.check_merged_states();
        self.contract_left_out();
        self.check_exits();
        self.check_finalized_states();
        self.check_final_transitions();
        self.check_macros();
        let starts = self.y_behaviors.iter().map(|b| self.number.get(&b.initial_state()?).copied());
        let Some(initial) = starts.collect::<Option<Vec<usize>>>() else { return };
        let all_exits: Vec<Vec<Transition>> = (0..self.y_states.len()).map(|y| self.exits(y)).collect();
        let targets = all_exits.iter().flatten().filter_map(|t| Some((t.clone(), self.target_of(t)?))).collect();
        let x_receives: Vec<&Exchange> = self
            .x_exchanges
            .iter()
            .filter(|e| e.receiver.iri() == self.x_subject.iri() && e.message.is_some())
            .collect();
        let x_transitions = self.x_behavior.transitions();
        let is_match = |sent: Option<&PassElement>, expected: Option<&PassElement>| {
            context.messages.matches(sent, expected) == Match::Yes
        };
        let parts = Parts {
            subjects: &self.parts,
            states: &self.y_states,
            part_of: (0..self.y_states.len()).map(|y| self.part_of.get(&y).copied().unwrap_or(0)).collect(),
            initial,
            exits: all_exits,
            targets,
            matters: (0..self.y_states.len())
                .map(|y| self.implementing.values().iter().any(|ys| ys.contains(&y)))
                .collect(),
            exchanges: y_exchanges,
            fits: &|sent, expected| sent.is_none() || expected.is_none() || is_match(sent, expected),
            is_in_specification: &|receive| {
                x_transitions.iter().any(|x| implements_transition(receive, x))
                    || receive
                        .message_type()
                        .is_some_and(|m| x_receives.iter().any(|e| is_match(Some(&m), e.message.as_ref())))
            },
        };
        JointCheck::new(context, &self, &parts).run();
    }

    /// Whether everything that the parts tell each other is visible in their behaviors.
    fn is_supported_part(&self, part: &Subject, behavior: &SubjectBehavior) -> bool {
        let who = format!("The behavior of {} was not checked: ", quoted(&self.x_subject));
        if !part.related(sp::hasInputPoolConstraint).is_empty() {
            self.context.not_supported(false, part, &format!("{who}{} limits its input pool.", quoted(part)));
            return false;
        }
        for b in Guard::of(part, &self.context.y) {
            let harmless = self.is_supported(&b, false)
                && Guard::read(&b).is_some_and(|g| g.always_returns())
                && !self.talks_to_others(&b, part);
            if !harmless {
                let what = format!(
                    "{who}the guard {} of {}, which is only a part of it, can change what the parts do together.",
                    quoted(&b),
                    quoted(part)
                );
                self.context.not_supported(false, &b, &what);
                return false;
            }
        }
        for s in states(behavior) {
            if s.macro_behavior().is_some_and(|m| self.talks_to_others(&m, part)) {
                let what =
                    format!("{who}the macro that {} calls exchanges messages with another part of it.", quoted(&s));
                self.context.not_supported(false, &s, &what);
                return false;
            }
        }
        true
    }

    fn talks_to_others(&self, b: &SubjectBehavior, part: &Subject) -> bool {
        let is_other = |s: &Subject| s != part && self.parts.contains(s);
        b.transitions()
            .iter()
            .filter_map(|t| t.partner())
            .any(|s| is_other(&s) || Groups::content(&s).iter().any(is_other))
            || states(b)
                .iter()
                .filter_map(State::macro_behavior)
                .filter(|m| m != b)
                .any(|m| m.transitions().iter().any(|t| t.partner().is_some_and(|p| is_other(&p))))
    }

    /// The subjects of Y, for texts.
    pub(super) fn who(&self) -> String {
        all_quoted(&self.parts, ", ")
    }

    pub(super) fn x_states(&self) -> &[State] {
        self.x_states.values()
    }

    pub(super) fn edges(&self) -> &[Edge] {
        &self.edges
    }

    pub(super) fn may_come_first(&self, x: &State) -> bool {
        self.may_come_first.contains(x.iri())
    }

    fn state(&self, node: usize) -> &State {
        &self.y_states[node]
    }

    /// The states of Y with these numbers.
    fn states_of<'n>(&self, ys: impl IntoIterator<Item = &'n usize>) -> LinkedSet<State> {
        ys.into_iter().map(|&y| self.state(y).clone()).collect()
    }

    fn implementing(&self, x: &State) -> &BTreeSet<usize> {
        self.implementing.get(x.iri()).unwrap_or(&NONE)
    }

    // ---------------------------------------------------------------- reading

    fn is_supported(&self, behavior: &SubjectBehavior, spec: bool) -> bool {
        let guard = Guard::is_guard(behavior);
        let all = states(behavior);
        let mut kinds: BTreeSet<&str> = BTreeSet::new();
        for s in &all {
            match s.kind() {
                StateKind::ChoiceSegment | StateKind::ChoiceSegmentPath if guard => {
                    kinds.insert("choice segments in a guard");
                }
                StateKind::Reference if !guard => {
                    kinds.insert("state references");
                }
                StateKind::Reference if s.referenced_state().is_none() => {
                    kinds.insert("references to a state that is not available");
                }
                StateKind::Reference if !s.outgoing_transitions().is_empty() => {
                    kinds.insert("state references with exits");
                }
                StateKind::ReturnToOrigin if !is_provided(behavior) => {
                    kinds.insert("a return to origin outside of a macro or guard");
                }
                StateKind::Placeholder if !spec && guard => {
                    kinds.insert("placeholders in a guard of the implementing model");
                }
                _ => {}
            }
        }
        let not_checked = |e: &PassElement, message: String| {
            self.context.not_supported(spec, e, &message);
            false
        };
        if let Some(s) = all.iter().find(|s| s.kind() == StateKind::Group && within(s).contains(s)) {
            return not_checked(s, format!("The group {} contains itself.", quoted(s)));
        }
        let transitions = behavior.transitions();
        let mut with_exits: LinkedSet<Transition> = transitions.iter().cloned().collect();
        for s in &all {
            for t in s.outgoing_transitions() {
                if t.source().as_ref() != Some(s) {
                    return not_checked(&t, format!("The transition {} has more than one origin.", quoted(&t)));
                }
                with_exits.insert(t);
            }
        }
        let own: HashSet<&State> = all.iter().collect();
        for t in &with_exits {
            let (Some(source), Some(target)) = (t.source(), t.target()) else {
                return not_checked(t, format!("The transition {} has no origin or no target.", quoted(t)));
            };
            if !own.contains(&source) || !own.contains(&target) {
                return not_checked(t, format!("The transition {} leaves its behavior.", quoted(t)));
            }
            if !spec && guard && is_loose(t) {
                kinds.insert("trigger, precedence or group transitions in a guard of the implementing model");
            }
        }
        let first = if guard { Guard::first(behavior) } else { behavior.initial_state() };
        if first.is_none() && (guard || !spec && !self.is_open(behavior)) {
            let what = format!("The behavior {} has no initial state.", quoted(behavior));
            self.context.not_supported(spec, behavior, &what);
            return false;
        }
        let segments = Segments::of(behavior);
        let open = !guard && (spec || self.is_open(behavior));
        if !spec && open && !segments.is_empty() {
            let in_segment = |s: &State| s.kind() == StateKind::ChoiceSegment || segments.path_of(s).is_some();
            let unclear = all.iter().any(|s| s.kind() == StateKind::Placeholder && segments.path_of(s).is_some())
                || transitions.iter().filter(|t| is_of_group(t)).any(|t| {
                    members_of(t.source()).iter().any(in_segment) || members_of(t.target()).iter().any(in_segment)
                });
            if unclear {
                kinds.insert("choice segments with placeholders or transitions of groups");
            }
        }
        if spec {
            let path = |s: Option<State>| s.and_then(|s| segments.path_of(&s).cloned());
            for t in transitions.iter().filter(|t| t.alps_type() == AlpsTransitionType::FlowRestrictor) {
                if segments.is_inside(t) && path(t.source()) != path(t.target()) {
                    kinds.insert("flow restrictors between a path of a choice segment and other states");
                }
            }
        }
        let problems: Vec<&Problem> = segments.problems().iter().filter(|p| !open || !p.incomplete).collect();
        for p in &problems {
            let (in_x, in_y) = sided(spec, &p.element);
            self.context.add("H6", Severity::of_model(spec), in_x, in_y, p.message.clone());
        }
        if !problems.is_empty() {
            return false;
        }
        if kinds.is_empty() {
            return true;
        }
        let what = format!(
            "The behavior {} uses {}, which are not supported yet. Its behavior rules were not checked.",
            quoted(behavior),
            kinds.into_iter().collect::<Vec<_>>().join(", ")
        );
        self.context.not_supported(spec, behavior, &what);
        false
    }

    /// Whether a behavior of Y is only a specification itself.
    fn is_open(&self, b: &SubjectBehavior) -> bool {
        self.y_behaviors.iter().position(|own| own == b).is_some_and(|p| self.parts[p].is_abstract())
            || b.transitions().iter().any(is_loose)
            || states(b).iter().any(|s| s.kind() == StateKind::Placeholder)
    }

    /// Reports a transition of Y that does not lead to a state of its behavior.
    fn leaves_behavior(&self, t: &Transition) -> bool {
        self.context.not_supported(false, t, &format!("The transition {} leaves its behavior.", quoted(t)));
        false
    }

    /// Adds what a behavior of Y leaves open: transitions of groups, placeholders, states where it does not say how to go
    /// on, and a start that is not given.
    fn read_gaps(&mut self) {
        let count = self.y_states.len();
        let mut entered: HashSet<usize> = (0..count).flat_map(|y| self.flow.next(y).iter().copied()).collect();
        for t in self.gaps.keys().to_vec() {
            let (Some(source), targets) = (t.source(), self.targets_of(&t)) else { continue };
            let gap = self.add_gap(&source);
            self.gaps.set(t, Some(gap));
            for s in members(&source) {
                if let Some(&from) = self.number.get(&s) {
                    self.flow.add_transition(from, gap);
                }
            }
            for target in targets {
                self.flow.add_transition(gap, target);
                entered.insert(target);
            }
        }
        for y in 0..count {
            if self.situation_of.contains_key(&y) || self.unreached.contains(&y) || self.guard_names.contains_key(&y) {
                entered.insert(y);
                continue;
            }
            let s = self.state(y);
            if s.kind() == StateKind::Placeholder
                || self.exits(y).is_empty() && !s.is_end_state() && !is_return(s) && s.kind() != StateKind::Reference
            {
                self.flow.set_gap(y);
            }
        }
        if self.flow.initial.is_none() {
            let start = self.add_gap(&self.state(0).clone());
            self.flow.initial = Some(start);
            for y in (0..count).filter(|y| !entered.contains(y)) {
                self.flow.add_transition(start, y);
            }
            // A choice segment that nothing leads to can come first too.
            for i in 0..self.situations.len() {
                let Some(&n) = self.number.get(&self.situations[i].segment) else { continue };
                if !(0..count).any(|y| self.flow.next(y).contains(&n)) {
                    self.flow.add_transition(start, n);
                }
            }
        }
        let message = format!(
            "The behavior {} is a specification itself. What it leaves open is no error; the rules of {} stay in force \
             for the models that implement it.",
            quoted(self.y_behavior()),
            quoted(&self.context.x)
        );
        self.context.add("C2", Severity::Note, None, Some(self.y_behavior()), message);
    }

    fn add_gap(&mut self, near: &State) -> usize {
        let gap = self.flow.add_state(false);
        self.flow.set_gap(gap);
        self.y_states.push(near.clone());
        self.guard_names.insert(gap, "...".to_string());
        gap
    }

    /// Adds a state of Y with a number of its own.
    fn add_y_state(&mut self, s: &State, end: bool, part: usize) -> usize {
        let n = self.flow.add_state(end);
        self.number.insert(s.clone(), n);
        self.part_of.insert(n, part);
        self.y_states.push(s.clone());
        n
    }

    /// The two paths are read like small behaviors of their own; reaching the path itself again is their end.
    /// `interrupted` says whether something only Y has can end the segment before this path is finished.
    fn read_path(&mut self, x_path: &Rc<Path>, y_path: &Rc<Path>, open: bool, interrupted: bool) -> bool {
        self.x_path = Some(x_path.clone());
        self.y_path = Some(y_path.clone());
        self.open = open;
        self.x_segments = Rc::new(Segments::of(&self.x_behavior));
        self.y_segments = Rc::new(Segments::of(self.y_behavior()));
        for s in y_path.inner.iter().chain([&y_path.state]) {
            if s.kind() != StateKind::Group {
                self.add_y_state(s, *s == y_path.state, 0);
            }
        }
        for from in 0..self.y_states.len() {
            if self.state(from).kind() == StateKind::ChoiceSegment {
                if !self.read_segment(from, 0) {
                    return false;
                }
                continue;
            }
            for t in self.exits(from) {
                let Some(to) = self.target_of(&t) else { return self.leaves_behavior(&t) };
                self.flow.add_transition(from, to);
            }
        }
        let Some(&first) = self.number.get(&y_path.first) else {
            let what = format!("The path {} begins with a group, which is not supported yet.", quoted(&y_path.state));
            self.context.not_supported(false, &y_path.state, &what);
            return false;
        };
        self.flow.initial = Some(first);
        self.may_come_first.insert(x_path.first.iri().to_string());
        self.read_jumps(y_path, first, interrupted) && self.read_x()
    }

    fn lies_in(&self, s: &State, path: &Path) -> bool {
        self.y_segments.paths_around(s).iter().any(|p| **p == *path)
    }

    /// Adds what the guards of the whole behavior do to this path, which begins at `first`.
    fn read_jumps(&mut self, y_path: &Rc<Path>, first: usize, interrupted: bool) -> bool {
        let Some(top) = self.top else { return true };
        // Jumps into this path from where none of its states was before.
        let mut before: HashSet<usize> = HashSet::new();
        let mut todo: Vec<usize> = top.flow.initial.into_iter().collect();
        while let Some(n) = todo.pop() {
            let in_state = !top.guard_names.contains_key(&n) && !top.between.contains(&n);
            if top.flow.is_permitted(n) || in_state && self.lies_in(top.state(n), y_path) || !before.insert(n) {
                continue;
            }
            todo.extend(top.flow.next(n));
        }
        let mut root = None;
        for g in top.y_guards.keys() {
            let jumps: Vec<State> = g.jumps.iter().filter(|s| self.lies_in(s, y_path)).cloned().collect();
            if jumps.is_empty() {
                continue;
            }
            let name = format!("guard {}", names::of(&g.behavior));
            if before.iter().any(|n| top.guard_of.get(n) == Some(g)) {
                let root = *root.get_or_insert_with(|| {
                    let n = self.flow.add_state(false);
                    self.y_states.push(y_path.first.clone());
                    self.guard_names.insert(n, "...".to_string());
                    self.flow.add_transition(n, first);
                    self.flow.initial = Some(n);
                    n
                });
                if !self.add_interruption(root, &name, &jumps) {
                    return false;
                }
            }
            let Some(&start) = top.number.get(&y_path.first) else { continue };
            if !top.guards_state(g, start) || top.is_permitted(g, start) {
                continue;
            }
            if !self.for_every_place(&mut |check, y| check.add_interruption(y, &name, &jumps)) {
                return false;
            }
        }
        // The segment must be entered again (H10), so the path starts again, unless it need not start.
        if !interrupted || y_path.optional_to_end {
            return true;
        }
        let segment = self.y_segments.segment_of(y_path).map(|s| names::of(s)).unwrap_or_default();
        let name = format!("timeout or guard at {segment}");
        self.for_every_place(&mut |check, y| {
            if *check.state(y) == y_path.state {
                return true;
            }
            let n = check.y_states.len();
            if !check.add_interruption(y, &name, std::slice::from_ref(&y_path.first)) {
                return false;
            }
            if let Some(&end) = check.number.get(&y_path.state).filter(|_| y_path.optional_to_start) {
                check.flow.add_transition(n, end);
            }
            true
        })
    }

    /// Runs `action` for every number a run can be at, including those it adds, until it returns false.
    fn for_every_place(&mut self, action: &mut dyn FnMut(&mut Self, usize) -> bool) -> bool {
        let mut done = HashSet::new();
        let mut more = true;
        while more {
            more = false;
            let mut y = 0;
            while y < self.y_states.len() {
                if !self.guard_names.contains_key(&y) && !self.unreached.contains(&y) && done.insert(y) {
                    if !action(self, y) {
                        return false;
                    }
                    more = true;
                }
                y += 1;
            }
        }
        true
    }

    fn add_interruption(&mut self, y: usize, name: &str, jumps: &[State]) -> bool {
        let n = self.flow.add_guard(y, false, false);
        self.y_states.push(self.state(y).clone());
        self.guard_names.insert(n, name.to_string());
        for s in jumps {
            let Some(to) = self.jump(y, s) else { return false };
            self.flow.add_transition(n, to);
        }
        true
    }

    /// The number where a run is after a jump from `y` to a state; `None` if that cannot be checked, which is reported.
    fn jump(&mut self, y: usize, target: &State) -> Option<usize> {
        let around = self.y_segments.paths_around(target);
        let outer = around.iter().take_while(|p| self.y_path.as_ref() != Some(p)).last();
        let segment = outer.and_then(|p| self.y_segments.segment_of(p));
        let to = match segment.and_then(|s| self.situations.iter().position(|own| own.segment == *s)) {
            None => self.number.get(target).copied(),
            Some(i) => {
                let s = &self.situations[i];
                let now = self.situation_of.get(&y).filter(|now| s.known.get(*now) == Some(&y));
                match s.jump(now.map(|now| &**now), target) {
                    Some(situation) => {
                        let to = self.number_of(i, &situation);
                        return self.read_situations(i).then_some(to);
                    }
                    None => None,
                }
            }
        };
        if to.is_none() {
            let what =
                format!("A guard continues in {}, where no run can go on. This is not supported.", quoted(target));
            self.context.not_supported(false, target, &what);
        }
        to
    }

    /// Rule H1: adds all runs through a choice segment of Y, which has the number `n`. A number stands for the state the
    /// run entered last together with where all paths are.
    fn read_segment(&mut self, n: usize, part: usize) -> bool {
        let segment = self.state(n).clone();
        let mut s = Situations::new(self.y_segments.clone(), segment.clone(), part);
        // A specification need not say what comes after the segment.
        if self.open && self.y_path.is_none() && exits(&segment).is_empty() && !segment.is_end_state() {
            s.gap = Some(self.add_gap(&segment));
        }
        let start = s.start();
        s.known.insert(start.clone(), n);
        s.todo.push_back(start.clone());
        self.situation_of.insert(n, start);
        self.situations.push(s);
        if !self.read_situations(self.situations.len() - 1) {
            return false;
        }
        for inner in within(&segment) {
            if !matches!(inner.kind(), StateKind::Group | StateKind::ChoiceSegmentPath)
                && !self.number.contains_key(&inner)
            {
                let n = self.add_y_state(&inner, false, part);
                self.unreached.insert(n);
            }
        }
        true
    }

    /// The number of a situation in the choice segment with index `i`; a new one if it is not known.
    fn number_of(&mut self, i: usize, situation: &Rc<Situation>) -> usize {
        if let Some(&known) = self.situations[i].known.get(situation) {
            return known;
        }
        let first = situation.entered.as_ref().and_then(|s| self.number.get(s)).copied();
        let result = match first.filter(|n| self.unreached.remove(n)) {
            Some(first) => first,
            None => {
                let n = self.flow.add_state(false);
                self.y_states.push(situation.entered.clone().unwrap_or_else(|| self.situations[i].segment.clone()));
                self.part_of.insert(n, self.situations[i].part);
                match &situation.entered {
                    None => {
                        self.between.insert(n);
                    }
                    Some(entered) => {
                        self.number.entry(entered.clone()).or_insert(n);
                    }
                }
                if !self.x_states.is_empty() {
                    self.add_implementing(n); // X was read before
                }
                n
            }
        };
        self.situations[i].known.insert(situation.clone(), result);
        self.situations[i].todo.push_back(situation.clone());
        self.situation_of.insert(result, situation.clone());
        result
    }

    fn read_situations(&mut self, i: usize) -> bool {
        let segment = self.situations[i].segment.clone();
        let leaving = exits(&segment);
        let leaves = segment.is_end_state() || self.y_path.is_some() && leaving.is_empty();
        let ways: Vec<(&Transition, bool)> = leaving.iter().map(|t| (t, is_anytime(t))).collect();
        while let Some(now) = self.situations[i].todo.pop_front() {
            let from = self.situations[i].known[&now];
            if self.situations[i].known.len() > MAX_SITUATIONS {
                let what = format!(
                    "There are too many ways through the choice segment {} to check them all. The behavior rules of {} \
                     were not checked.",
                    quoted(&segment),
                    quoted(self.y_behavior())
                );
                self.context.not_supported(false, &segment, &what);
                return false;
            }
            for step in self.situations[i].steps(&now) {
                let to = self.number_of(i, &step.to);
                self.flow.add_transition(from, to);
                if let Some(by) = step.by {
                    self.after_in_path.entry(by).or_default().insert(to);
                }
            }
            let can_leave = self.situations[i].can_leave(&now);
            if can_leave && leaves {
                self.flow.set_end(from);
            }
            if let Some(gap) = self.situations[i].gap.filter(|_| can_leave) {
                self.flow.add_transition(from, gap);
            }
            for (t, anytime) in &ways {
                if !can_leave && !anytime {
                    continue;
                }
                let Some(to) = self.target_of(t) else { return self.leaves_behavior(t) };
                self.flow.add_transition(from, to);
            }
        }
        true
    }

    fn read_y(&mut self) -> bool {
        self.y_segments = Rc::new(Segments::of(self.y_behavior()));
        self.open = self.y_behaviors.len() == 1 && self.is_open(self.y_behavior());
        for (p, b) in self.y_behaviors.clone().iter().enumerate() {
            let all = states(b);
            if !self.is_supported(b, false) {
                return false;
            }
            for s in all {
                if s.kind() == StateKind::Group || self.y_segments.path_of(&s).is_some() {
                    continue;
                }
                let end = s.is_end_state() && s.kind() != StateKind::ChoiceSegment
                    || is_return(&s)
                    || s.kind() == StateKind::Reference;
                self.add_y_state(&s, end, p);
            }
        }
        for from in 0..self.y_states.len() {
            if self.state(from).kind() == StateKind::ChoiceSegment {
                if !self.read_segment(from, self.part_of.get(&from).copied().unwrap_or(0)) {
                    return false;
                }
                continue;
            }
            for t in self.exits(from) {
                if is_of_group(&t) {
                    let mut ends = members_of(t.source());
                    ends.extend(members_of(t.target()));
                    if !ends.iter().all(|s| self.number.contains_key(s)) {
                        return self.leaves_behavior(&t);
                    }
                    self.gaps.set(t, None);
                    continue;
                }
                let Some(to) = self.target_of(&t) else { return self.leaves_behavior(&t) };
                self.flow.add_transition(from, to);
            }
        }
        let y = self.y_behavior();
        let first = if Guard::is_guard(y) { Guard::first(y) } else { y.initial_state() };
        self.flow.initial = first.and_then(|s| self.number.get(&s)).copied();
        self.flow.initial.is_some() || self.open && !self.y_states.is_empty()
    }

    fn exits(&self, y: usize) -> Vec<Transition> {
        let s = self.state(y);
        if self.guard_names.contains_key(&y)
            || self.between.contains(&y)
            || self.y_path.as_ref().is_some_and(|p| p.state == *s)
        {
            return Vec::new();
        }
        let own = exits(s);
        if !self.open {
            return own;
        }
        let of_groups = self.y_transitions().into_iter().filter(|t| {
            is_flow(t) && t.source().is_some_and(|g| g.kind() == StateKind::Group && members(&g).contains(s))
        });
        own.into_iter().chain(of_groups).collect::<LinkedSet<_>>().into_vec()
    }

    fn targets_of(&self, t: &Transition) -> Vec<usize> {
        members_of(t.target()).iter().filter_map(|s| self.number.get(s)).copied().collect()
    }

    /// A state and the one that its transition leads to, as an example run. The end of a path has no number.
    fn step(&self, y: usize, t: &Transition) -> Vec<usize> {
        let target = members_of(t.target()).into_iter().next();
        let next = target.and_then(|s| {
            let any = || self.numbers_of(&HashSet::from([s.clone()])).first().copied();
            self.number.get(&s).copied().or_else(any)
        });
        [y].into_iter().chain(next).collect()
    }

    /// Where a run can be right after a transition of Y: in its target, or in the gap before it.
    fn after(&self, t: &Transition) -> Vec<usize> {
        if t.source().is_some_and(|s| self.is_flattened(&s)) {
            return self.after_in_path.get(t).map(|ns| ns.iter().copied().collect()).unwrap_or_default();
        }
        self.gaps.get(t).copied().flatten().or_else(|| self.target_of(t)).into_iter().collect()
    }

    /// Whether a state lies in a flattened segment, so that it has several numbers.
    fn is_flattened(&self, s: &State) -> bool {
        self.y_segments.path_of(s).is_some_and(|path| self.y_path.as_ref() != Some(path))
    }

    /// One number for each of the states with these numbers.
    fn one_per_state<'n>(&self, ys: impl IntoIterator<Item = &'n usize>) -> Vec<usize> {
        let mut seen = HashSet::new();
        ys.into_iter().copied().filter(|&y| seen.insert(self.state(y))).collect()
    }

    /// Whether a number stands for a run being in its state.
    fn is_in_state(&self, y: usize) -> bool {
        !self.guard_names.contains_key(&y) && !self.between.contains(&y)
    }

    fn is_same(&self, a: usize, b: usize) -> bool {
        a == b || self.is_in_state(a) && self.is_in_state(b) && self.state(a) == self.state(b)
    }

    fn target_of(&self, t: &Transition) -> Option<usize> {
        self.number.get(&t.target()?).copied()
    }

    /// The states an end of a transition of X stands for.
    fn ends(&self, s: &State) -> Vec<State> {
        let ends = members(s).into_iter().map(|m| self.stands_for.get(&m).cloned().unwrap_or(m));
        ends.collect::<LinkedSet<_>>().into_vec()
    }

    /// Adds a number to the states of X that its state implements.
    fn add_implementing(&mut self, y: usize) {
        if !self.is_in_state(y) {
            return;
        }
        let s = self.state(y);
        let of_kind = |key: &str| self.first_of_its_kind.get(key).map(|x| x.iri().to_string());
        let xs: Vec<String> = if is_return(s) {
            of_kind("").into_iter().collect()
        } else if s.kind() == StateKind::Reference {
            let target = s.referenced_state();
            target.iter().flat_map(|t| implemented(t)).filter_map(|iri| of_kind(&iri)).collect()
        } else {
            let special = |iri: &str| self.first_of_its_kind.values().any(|x| x.iri() == iri);
            implemented(s).into_iter().filter(|iri| !special(iri)).collect()
        };
        for x in xs {
            if let Some(ys) = self.implementing.get_mut(&x) {
                ys.insert(y);
            }
        }
    }

    fn read_x(&mut self) -> bool {
        if self.x_path.is_none() {
            self.x_segments = Rc::new(Segments::of(&self.x_behavior));
        }
        let x_path = self.x_path.clone();
        let mut own = states(&self.x_behavior);
        own.retain(|s| match &x_path {
            None => self.x_segments.path_of(s).is_none(),
            Some(path) => path.contains(s),
        });
        for s in &own {
            let meaning = if is_return(s) {
                Some(String::new())
            } else if s.kind() == StateKind::Reference {
                s.referenced_state().map(|r| r.iri().to_string())
            } else {
                None
            };
            if let Some(meaning) = meaning {
                if let Some(same) = self.first_of_its_kind.get(&meaning) {
                    self.stands_for.insert(s.clone(), same.clone());
                    continue;
                }
                self.first_of_its_kind.insert(meaning, s.clone());
            }
            self.x_states.set(s.iri().to_string(), s.clone());
            self.implementing.set(s.iri().to_string(), BTreeSet::new());
        }
        for y in 0..self.y_states.len() {
            self.add_implementing(y);
        }
        let transitions = match &x_path {
            None => {
                let mut all = self.x_behavior.transitions();
                all.retain(|t| !self.x_segments.is_inside(t));
                all
            }
            Some(path) => path.transitions(&self.x_behavior),
        };
        for t in transitions {
            let (Some(from), Some(to)) = (t.source(), t.target()) else { continue };
            let e = Edge {
                kind: t.alps_type(),
                origins: self.ends(&from),
                targets: self.ends(&to),
                from_group: from.kind() == StateKind::Group,
                to_group: to.kind() == StateKind::Group,
                transition: t,
            };
            let t = &e.transition;
            if e.origins.len() > MAX_GROUP || e.targets.len() > MAX_GROUP {
                let what = format!("The group at {} has more than {MAX_GROUP} states.", quoted(t));
                self.context.not_supported(true, t, &what);
                return false;
            }
            if e.kind == AlpsTransitionType::Finalized && (e.from_group || e.to_group) {
                let message =
                    format!("The final transition {} begins or ends at a group, which cannot be fulfilled.", quoted(t));
                self.context.add("B13", Severity::SpecificationError, Some(t), None, message);
                continue;
            }
            let known = |s: &State| self.x_states.get(s.iri()).is_some();
            if e.kind != AlpsTransitionType::Advice && !e.origins.iter().chain(&e.targets).all(known) {
                self.context.not_supported(true, t, &format!("The transition {} leaves its behavior.", quoted(t)));
                return false;
            }
            self.edges.push(e);
        }
        for x in own.iter().filter(|x| x.kind() == StateKind::Placeholder) {
            if self.implementing(x).is_empty() {
                let found = self.find_placeholder(x);
                if let Some(ys) = self.implementing.get_mut(&x.iri().to_string()) {
                    ys.extend(found);
                }
            }
        }
        true
    }

    /// A placeholder is a state like any other, only that any state can stand for it. So Y need not name it: it is where
    /// the transitions of Y begin that implement its exits, and if none of them can be reached, the state that a
    /// transition to it leads to. Without any rule for the placeholder itself nothing is looked for, as every way to go on
    /// is fine then.
    fn find_placeholder(&self, x: &State) -> BTreeSet<usize> {
        let matters = self.edges.iter().any(|e| {
            e.kind != AlpsTransitionType::Advice && e.origins.contains(x)
                || e.kind == AlpsTransitionType::FlowRestrictor && e.targets.contains(x)
        });
        if !matters {
            return BTreeSet::new();
        }
        let exits: HashSet<State> = self.flows_at(x, true).iter().flat_map(|t| members_of(t.source())).collect();
        let mut found = exits.clone();
        for target in self.flows_at(x, false).iter().flat_map(|t| members_of(t.target())) {
            // Several subjects can hand over to each other, so any exit counts there.
            let reached = if self.parts.len() > 1 {
                !exits.is_empty()
            } else {
                let from = self.numbers_of(&HashSet::from([target.clone()]));
                self.flow.reachable(from).iter().any(|&y| exits.contains(self.state(y)))
            };
            if !reached {
                found.insert(target);
            }
        }
        self.numbers_of(&found)
    }

    /// All numbers of these states; inside choice segments a state has several.
    fn numbers_of(&self, ys: &HashSet<State>) -> BTreeSet<usize> {
        (0..self.y_states.len()).filter(|&y| ys.contains(self.state(y)) && self.is_in_state(y)).collect()
    }

    /// The transitions of Y that implement those of X from or to a state.
    fn flows_at(&self, x: &State, from: bool) -> Vec<Transition> {
        let rules: Vec<&Edge> = self
            .edges
            .iter()
            .filter(|e| e.is_flow() && (if from { &e.origins } else { &e.targets }).contains(x))
            .collect();
        let mut result = self.y_transitions();
        result.retain(|t| is_flow(t) && rules.iter().any(|r| implements_transition(t, &r.transition)));
        result
    }

    // ---------------------------------------------------------------- guards

    /// The guards of a subject that can be checked. Those of X are reported here only once, with their subject.
    fn guards(&self, subject: &Subject, guarded: &SubjectBehavior, spec: bool) -> Vec<Rc<Guard>> {
        let mut result = Vec::new();
        for b in Guard::of(subject, if spec { &self.context.x } else { &self.context.y }) {
            if !self.is_supported(&b, spec) {
                continue;
            }
            let Some(g) = Guard::read(&b) else { continue };
            let others = b.guarded_behaviors();
            if !others.is_empty() && !others.contains(guarded) && g.whole {
                let what = format!(
                    "The guard {} guards another behavior than {}, which is not supported yet.",
                    quoted(&b),
                    quoted(guarded)
                );
                self.context.not_supported(spec, &b, &what);
                continue;
            }
            let mut wrong = Vec::new();
            let inside = Segments::of(guarded).with_inside(&g, &mut wrong);
            for w in wrong {
                let (in_x, in_y) = sided(spec, &b);
                let message = format!("The guard {} {w}.", quoted(&b));
                self.context.add("H7", Severity::of_model(spec), in_x, in_y, message);
            }
            let Some(g) = inside else { continue };
            if let Some(outside) = g.jumps.iter().find(|s| s.behavior().as_ref() != Some(guarded)) {
                let what = format!(
                    "The guard {} continues in {}, which is not a state of {}. This is not supported yet.",
                    quoted(&b),
                    quoted(outside),
                    quoted(guarded)
                );
                self.context.not_supported(spec, &b, &what);
                continue;
            }
            result.push(g);
        }
        result
    }

    /// The guards of X that a guard of Y implements.
    fn links_to(&self, y: &Guard, x: &SubjectBehavior) -> bool {
        self.context.implemented_provided(&y.behavior).contains(x.iri())
    }

    /// Rules B20 and B22: adds what guards can do to the runs, and compares guards that implement one of X.
    fn read_guards(&mut self) -> bool {
        let context = self.context;
        let x_guards = self.guards(&self.x_subject, &self.x_behavior, true);
        let all = self.guards(self.y_subject(), self.y_behavior(), false);
        let of_x = Guard::of(&self.x_subject, &context.x);
        for g in all.iter().filter(|g| !g.always_returns()) {
            // What a guard of X that cannot be checked allows is not known; that it is not checked is reported.
            if of_x.iter().any(|b| self.links_to(g, b) && !x_guards.iter().any(|x| x.behavior == *b)) {
                self.unknown_guards.insert(g.clone());
            }
            let same = x_guards.iter().filter(|x| self.links_to(g, &x.behavior)).cloned().collect();
            self.y_guards.set(g.clone(), same);
        }
        AdditionalGuards::new(context, &self.x_subject, &self.x_behavior, &x_guards).check(self.y_behavior(), &all);
        // A jump into a choice segment can add new situations, which are guarded too.
        let guards = self.y_guards.keys().to_vec();
        let complete = self.for_every_place(&mut |check, y| {
            for g in &guards {
                if !check.guards_state(g, y) {
                    continue;
                }
                let permitted = check.is_permitted(g, y);
                let n = check.flow.add_guard(y, g.ends, permitted);
                check.y_states.push(g.first.clone());
                check.guard_names.insert(n, format!("guard {}", names::of(&g.behavior)));
                check.guard_of.insert(n, g.clone());
                for t in &g.jumps {
                    let Some(to) = check.jump(y, t) else { return false };
                    check.flow.add_transition(n, to);
                }
                if !g.ends && g.jumps.is_empty() {
                    check.flow.add_transition(n, n); // it never comes back
                }
            }
            true
        });
        if !complete {
            return false;
        }
        for x in &x_guards {
            self.check_guard(x, &all);
        }
        self.check_order(&x_guards, &all);
        true
    }

    /// Rule B24: adds the guards that can interrupt this macro or guard.
    fn read_interrupters(&mut self) {
        if self.interrupters.is_empty() && self.limited.is_empty() {
            return;
        }
        let mut here = Vec::new();
        for l in std::mem::take(&mut self.limited) {
            let mut wrong = Vec::new();
            let guard = Segments::of(self.y_behavior()).with_inside(&l.guard, &mut wrong);
            for w in wrong {
                let b = &l.guard.behavior;
                let message = format!("The guard {} {w}.", quoted(b));
                self.context.add("H7", Severity::Error, None, Some(b), message);
            }
            if let Some(guard) = guard {
                here.push(Limited { guard, ..l });
            }
        }
        self.limited = here.clone();
        self.for_every_place(&mut |check, y| {
            let s = check.state(y).clone();
            if is_return(&s) || s.kind() == StateKind::Reference {
                return true;
            }
            let mut all = check.interrupters.clone();
            for l in here.iter().filter(|l| l.guard.states.contains(&s)) {
                all.push(Interrupter {
                    name: format!("guard {}", names::of(&l.guard.behavior)),
                    permitted: l.permitted || l.in_x.iter().any(|x| check.is_guarded_in_x(x, y)),
                    restarts: l.restarts,
                });
            }
            for i in all {
                let n = check.flow.add_guard(y, !i.restarts, i.permitted);
                check.y_states.push(s.clone());
                check.guard_names.insert(n, i.name);
                if !i.restarts {
                    check.abandoned.insert(n);
                } else if let Some(initial) = check.flow.initial {
                    check.flow.add_transition(n, initial);
                }
            }
            true
        });
    }

    /// What can interrupt a macro called in a state: every guard that can interrupt this state.
    fn interrupters_of_state(&self, y: &State) -> Vec<Interrupter> {
        let mut nodes: OrderedMap<String, Vec<usize>> = OrderedMap::new();
        for n in 0..self.y_states.len() {
            if self.guard_names.contains_key(&n) || self.unreached.contains(&n) || self.state(n) != y {
                continue;
            }
            for &next in self.flow.next(n) {
                if let Some(name) = self.guard_names.get(&next).filter(|_| !self.flow.is_gap(next)) {
                    nodes.get_or_add(name.clone(), Vec::new).push(next);
                }
            }
        }
        let interrupter = |(name, all): (&String, &Vec<usize>)| Interrupter {
            name: name.clone(),
            permitted: all.iter().all(|&n| self.flow.is_permitted(n)),
            restarts: self.comes_back(all, y),
        };
        nodes.entries().map(interrupter).collect()
    }

    /// A timeout or cancellation of the state that calls a macro ends the macro too, unless X has it as well.
    fn timeouts_of(&self, x: &State, y: &State) -> Vec<Interrupter> {
        let interrupter = |t: Transition| Interrupter {
            name: format!("transition {}", names::of(&t)),
            permitted: exits(x).iter().any(|e| is_anytime(e) && implements_transition(&t, e)),
            restarts: self.comes_back(&self.after(&t), y),
        };
        exits(y).into_iter().filter(is_anytime).map(interrupter).collect()
    }

    /// Whether a run always enters a state again after each of these numbers.
    fn comes_back(&self, from: &[usize], y: &State) -> bool {
        let again = |s: Step| !self.guard_names.contains_key(&s.state) && self.state(s.state) == y;
        from.iter().all(|&n| self.flow.obligation(n, 0, &|_, _| 0, &|s| !again(s), &again).is_none())
    }

    /// The guards that may name states inside a macro called in this state.
    fn limited_in_state(&self, y: &State) -> Vec<Limited> {
        if is_provided(self.y_behavior()) {
            return self.limited.iter().map(|l| Limited { restarts: false, ..l.clone() }).collect();
        }
        let returns_to = |t: &State| t == y || self.number.get(t).is_some_and(|&n| self.comes_back(&[n], y));
        self.y_guards
            .entries()
            .filter(|(g, _)| !g.whole)
            .map(|(g, in_x)| Limited {
                guard: g.clone(),
                in_x: in_x.clone(),
                permitted: self.unknown_guards.contains(g),
                restarts: !g.ends && g.jumps.iter().all(returns_to),
            })
            .collect()
    }

    /// Reports that it is not known whether one guard can interrupt another one.
    fn unclear_priority(&self, other: &Guard, y: &Guard) {
        let what = format!(
            "Whether the guard {} can interrupt the guard {} is not known, because a layer or its priority number is \
             missing.",
            quoted(&other.behavior),
            quoted(&y.behavior)
        );
        self.context.not_supported(false, &y.behavior, &what);
    }

    /// The guards limited to certain states that can interrupt a guard of Y in these states.
    fn limited_in_guard(&self, x: &Guard, y: &Guard) -> Vec<Limited> {
        let mut result = Vec::new();
        for (other, in_x) in self.y_guards.entries() {
            if **other == *y || !other.is_limited_to(&y.behavior) {
                continue;
            }
            let above = other.is_above(y, &self.context.y);
            if above == Some(false) {
                continue;
            }
            if above.is_none() || in_x.iter().any(|g| g.is_above(x, &self.context.x).is_none()) {
                self.unclear_priority(other, y);
                continue;
            }
            let in_x = in_x.iter().filter(|g| g.is_above(x, &self.context.x) == Some(true)).cloned().collect();
            let permitted = self.unknown_guards.contains(other);
            result.push(Limited { guard: other.clone(), in_x, permitted, restarts: false });
        }
        result
    }

    /// Rule B26: if X gives one guard a higher priority than another, Y must do that too.
    fn check_order(&self, x_guards: &[Rc<Guard>], all: &[Rc<Guard>]) {
        for first in x_guards {
            for second in x_guards.iter().filter(|second| first.is_above(second, &self.context.x) == Some(true)) {
                for a in all.iter().filter(|a| self.links_to(a, &first.behavior)) {
                    for b in all.iter().filter(|b| *b != a && self.links_to(b, &second.behavior)) {
                        match a.is_above(b, &self.context.y) {
                            Some(true) => {}
                            None => {
                                let what = format!(
                                    "Whether the guard {} has a higher priority than {} is not known, because a layer or \
                                     its priority number is missing.",
                                    quoted(&a.behavior),
                                    quoted(&b.behavior)
                                );
                                self.context.not_supported(false, &a.behavior, &what);
                            }
                            Some(false) => {
                                let message = format!(
                                    "The guard {} must be on a layer with a higher priority (a smaller number) than {}, \
                                     as {} is in the specification.",
                                    quoted(&a.behavior),
                                    quoted(&b.behavior),
                                    quoted(&first.behavior)
                                );
                                self.context.error("B26", &first.behavior, &a.behavior, message);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Rule B22 for the states inside macros and other guards that a guard of X covers.
    fn add_open_inside(&self, x: &Guard, ys: &[&Rc<Guard>], all: &[Rc<Guard>], open: &mut LinkedSet<State>) {
        let is_guarded = |s: &State| ys.iter().any(|g| g.whole || g.states.contains(s));
        let mut inside = Guard::with_macros(self.y_behavior());
        inside.retain(|b| b != self.y_behavior());
        for host in all {
            inside.extend(Guard::with_macros(&host.behavior));
            let above = x.whole
                && self
                    .guards(&self.x_subject, &self.x_behavior, true)
                    .iter()
                    .any(|h| self.links_to(host, &h.behavior) && x.is_above(h, &self.context.x) == Some(true));
            if above {
                let own = states(&host.behavior).into_iter();
                open.extend(own.filter(|s| !is_return(s) && s.kind() != StateKind::Reference && !is_guarded(s)));
            }
        }
        for s in inside.iter().flat_map(states) {
            let links = implemented(&s);
            if x.states.iter().any(|t| links.contains(t.iri())) && !is_guarded(&s) {
                open.insert(s);
            }
        }
    }

    /// What can interrupt a guard of Y that implements one of X: guards of the whole behavior on a layer above it.
    fn interrupters_of_guard(&self, x: &Guard, y: &Guard) -> Vec<Interrupter> {
        let mut result = Vec::new();
        for (other, in_x) in self.y_guards.entries() {
            if **other == *y || !other.whole {
                continue;
            }
            let above = other.is_above(y, &self.context.y);
            if above == Some(false) {
                continue;
            }
            let same: Vec<Option<bool>> =
                in_x.iter().filter(|g| g.whole).map(|g| g.is_above(x, &self.context.x)).collect();
            let permitted = self.unknown_guards.contains(other) || same.contains(&Some(true));
            if !permitted && (above.is_none() || same.contains(&None)) {
                if x.behavior.transitions().iter().any(is_flow) {
                    self.unclear_priority(other, y);
                }
                continue;
            }
            let name = format!("guard {}", names::of(&other.behavior));
            result.push(Interrupter { name, permitted, restarts: false });
        }
        result
    }

    /// Whether X has the same guard in this place, so that what it skips is allowed.
    fn is_permitted(&self, g: &Rc<Guard>, y: usize) -> bool {
        self.unknown_guards.contains(g)
            || self.y_guards.get(g).into_iter().flatten().any(|x| self.is_guarded_in_x(x, y))
    }

    /// Whether a state implements what a guard of X guards; a choice segment stands for everything in it.
    fn is_guarded_in_x(&self, x: &Guard, y: usize) -> bool {
        if x.whole {
            return true;
        }
        let around = self.y_segments.paths_around(self.state(y));
        let segments = around.iter().filter_map(|p| self.number.get(self.y_segments.segment_of(p)?));
        let mut places: Vec<usize> = segments.copied().chain([y]).collect();
        if self.between.contains(&y) {
            places.extend(self.number.get(self.state(y)));
        }
        x.states.iter().any(|s| places.iter().any(|p| self.implementing(s).contains(p)))
    }

    fn guards_state(&self, g: &Guard, y: usize) -> bool {
        g.whole || g.states.contains(self.state(y))
    }

    fn check_guard(&self, x: &Rc<Guard>, y_guards: &[Rc<Guard>]) {
        let xb = &x.behavior;
        let context = self.context;
        let ys: Vec<&Rc<Guard>> = y_guards.iter().filter(|g| self.links_to(g, xb)).collect();
        let Some(first) = ys.first() else {
            let implements = |b: &SubjectBehavior| context.implemented_provided(b).contains(xb.iri());
            if Guard::of(self.y_subject(), &context.y).iter().any(implements) {
                return; // it cannot be checked, which is reported
            }
            match Guard::all(self.y_subject(), &context.y).into_iter().find(implements) {
                Some(b) => {
                    let message = format!(
                        "The guard {} implements the guard {}, but it is deactivated: its layer has a lower priority \
                         than the normal behavior.",
                        quoted(&b),
                        quoted(xb)
                    );
                    context.error("B22", xb, &b, message);
                }
                None => {
                    let message =
                        format!("No guard of {} implements the guard {}.", quoted(self.y_subject()), quoted(xb));
                    context.error("B22", xb, self.y_subject(), message);
                }
            }
            return;
        };
        let mut open = LinkedSet::new();
        for y in 0..self.y_states.len() {
            if !self.guard_names.contains_key(&y)
                && !ys.iter().any(|g| self.guards_state(g, y))
                && self.is_guarded_in_x(x, y)
            {
                open.insert(self.state(y).clone());
            }
        }
        self.add_open_inside(x, &ys, y_guards, &mut open);
        if !open.is_empty() {
            let left: LinkedSet<String> = open.iter().map(|s| quoted(s)).collect();
            let message = format!(
                "The guard {} must guard {}, but it does not guard {}.",
                quoted(&first.behavior),
                if x.whole { "the whole behavior" } else { "every state that implements a guarded one" },
                left.into_vec().join(", ")
            );
            context.error("B22", xb, &first.behavior, message);
        }
        for g in ys {
            let mut check = self.inner(xb, self.y_subject(), &g.behavior);
            check.interrupters = self.interrupters_of_guard(x, g);
            check.limited = self.limited_in_guard(x, g);
            check.run();
            if !implemented(&g.first).contains(x.first.iri()) {
                let message = format!(
                    "The guard {} starts with {}, which does not implement {}, the first state of {}.",
                    quoted(&g.behavior),
                    quoted(&g.first),
                    quoted(&x.first),
                    quoted(xb)
                );
                context.error("B22", &x.first, &g.first, message);
            }
            self.check_guard_ends(x, g);
        }
    }

    fn check_guard_ends(&self, x: &Guard, y: &Guard) {
        let (start, xb) = (format!("The guard {}", quoted(&y.behavior)), quoted(&x.behavior));
        let error = |message: String| self.context.error("B22", &x.behavior, &y.behavior, message);
        if y.returns && !x.returns {
            error(format!("{start} can return to the interrupted state, but {xb} cannot."));
        }
        if y.ends && !x.ends {
            error(format!("{start} can end the process, but {xb} cannot."));
        }
        if x.ends && !y.ends {
            error(format!("{start} cannot end the process, but {xb} can."));
        }
        for t in &y.jumps {
            let links = implemented(t);
            if !x.jumps.iter().any(|s| links.contains(s.iri())) {
                error(format!(
                    "{start} can continue in {}, which implements no state where {xb} can continue.",
                    quoted(t)
                ));
            }
        }
    }

    // ---------------------------------------------------------------- states

    fn check_states(&mut self) {
        let context = self.context;
        let mut left_out = LinkedSet::new();
        for x in self.x_states.values() {
            if x.kind() == StateKind::Group {
                continue;
            }
            let numbers = self.implementing(x);
            let ys = self.states_of(numbers);
            if is_return(x) || x.kind() == StateKind::Reference {
                if ys.is_empty() {
                    let guard = Guard::is_guard(&self.x_behavior);
                    let end = match x.referenced_state().filter(|_| !is_return(x)) {
                        None => "returns to its origin".to_string(),
                        Some(target) => format!("continues in a state that implements {}", quoted(&target)),
                    };
                    let what = if guard { "guard" } else { "macro" };
                    let message = format!("The {what} {} never {end}.", quoted(self.y_behavior()));
                    context.error(if guard { "B22" } else { "B19" }, x, self.y_behavior(), message);
                }
                continue;
            }
            for y in &ys {
                self.check_state_type(x, y);
            }
            if x.kind() == StateKind::Placeholder {
                continue;
            }
            let (lower, upper) = if x.is_abstract() {
                let upper = bound(x, alps::implementationUpperBound, i32::MAX as usize);
                (bound(x, alps::implementationLowerBound, 1), upper)
            } else {
                (1, 1)
            };
            if lower > upper {
                let message = format!("The lower bound of {} is above its upper bound.", quoted(x));
                context.add("B2", Severity::SpecificationError, Some(x), None, message);
                continue;
            }
            if ys.is_empty() && (lower == 0 || self.is_between_merged(x)) {
                left_out.insert(x.iri().to_string());
            } else if ys.is_empty() {
                let message = format!("No state of {} implements {}.", self.who(), quoted(x));
                context.error("M2", x, self.y_subject(), message);
            } else if ys.len() < lower || ys.len() > upper {
                let (which, limit) = if ys.len() < lower { ("at least", lower) } else { ("at most", upper) };
                let found: Vec<String> = ys.iter().map(|y| names::of(y)).collect();
                let message = format!(
                    "{} state(s) implement {}, but {which} {limit} may: [{}].",
                    ys.len(),
                    quoted(x),
                    found.join(", ")
                );
                context.error("B2", x, self.y_subject(), message);
            }
            if x.values(alps::cycleAllowed).iter().any(|v| v == "false" || v == "0") {
                for y in self.one_per_state(numbers) {
                    if self.flow.is_in_loop(y, &|n| self.is_same(n, y)) {
                        let name = quoted(self.state(y));
                        let message =
                            format!("The process can come back to {name}, which {} does not allow.", quoted(x));
                        context.error("B3", x, self.state(y), message);
                    }
                }
            }
        }
        self.left_out.extend(left_out);
    }

    fn check_state_type(&self, x: &State, y: &State) {
        let (xk, yk) = (x.kind(), y.kind());
        let fits = match xk {
            StateKind::Do => matches!(yk, StateKind::Do | StateKind::Macro),
            StateKind::Send | StateKind::Receive | StateKind::ChoiceSegment | StateKind::ChoiceSegmentPath => xk == yk,
            _ => true,
        };
        // An abstract state that does not say its type leaves it open.
        let left_open = self.open && y.is_abstract() && matches!(yk, StateKind::Other | StateKind::Placeholder);
        if !fits && !left_open {
            let message = format!(
                "The {} state {} cannot implement the {} state {}.",
                in_words(yk.constant_name()),
                quoted(y),
                in_words(xk.constant_name()),
                quoted(x)
            );
            self.context.error("B1", x, y, message);
        }
    }

    /// Whether a state only sends or receives abstract messages between subjects that Y merges (S3).
    fn is_between_merged(&self, x: &State) -> bool {
        if !matches!(x.kind(), StateKind::Send | StateKind::Receive) {
            return false;
        }
        let mut messages = x.outgoing_transitions();
        messages.retain(|t| matches!(t.kind(), TransitionKind::Send | TransitionKind::Receive));
        !messages.is_empty()
            && messages.iter().all(|t| {
                let Some(partner) = t.partner() else { return false };
                let mut exchanges = self.x_exchanges.iter().filter(|e| self.is_exchange_of(e, t, &partner)).peekable();
                self.implementers.get(partner.iri()).is_some_and(|ys| ys.iter().any(|y| self.parts.contains(y)))
                    && exchanges.peek().is_some()
                    && exchanges.all(|e| e.kind == ExchangeType::Abstract)
            })
    }

    fn is_exchange_of(&self, e: &Exchange, t: &Transition, partner: &Subject) -> bool {
        let (own, other) =
            if t.kind() == TransitionKind::Send { (&e.sender, &e.receiver) } else { (&e.receiver, &e.sender) };
        own.iri() == self.x_subject.iri()
            && other.iri() == partner.iri()
            && match (t.message_type(), &e.message) {
                (Some(m), Some(own)) => m.iri() == own.iri(),
                _ => true,
            }
    }

    /// Rule B11: one state of Y for several of X.
    fn check_merged_states(&self) {
        let context = self.context;
        for y in &self.y_states {
            let xs: Vec<&State> = implemented(y).iter().filter_map(|iri| self.x_states.get(iri)).collect();
            if xs.len() < 2 {
                continue;
            }
            for x in &xs {
                let finalized = x.is_finalized();
                if !x.is_abstract() && x.kind() != StateKind::Placeholder || finalized {
                    let message = format!(
                        "{} implements several states, but {} is {}.",
                        quoted(y),
                        quoted(x),
                        if finalized { "finalized" } else { "not abstract" }
                    );
                    context.error("B11", x, y, message);
                }
            }
            for e in &self.edges {
                let what = match e.kind {
                    AlpsTransitionType::Finalized => "final transition",
                    AlpsTransitionType::FlowRestrictor => "flow restrictor",
                    _ => continue,
                };
                let is_own = |s: &State| xs.contains(&s);
                if e.origins.iter().any(is_own) && e.targets.iter().any(is_own) && e.origins != e.targets {
                    let message = format!("{} implements both ends of the {what} {}.", quoted(y), e.describe());
                    context.error("B11", &e.transition, y, message);
                }
            }
        }
    }

    /// Takes the states Y may leave out away from X: `A -> D -> B` becomes `A -> B`. Without one clear successor of D there
    /// is no such rule, and the order around D cannot be checked.
    fn contract_left_out(&mut self) {
        for iri in self.left_out.clone() {
            let Some(d) = self.x_states.get(&iri).cloned() else { continue };
            let leads = |e: &&Edge, ends: &[State]| ends.contains(&d) && e.is_flow();
            let out: Vec<Edge> = self.edges.iter().filter(|e| leads(e, &e.origins)).cloned().collect();
            let into: Vec<Edge> = self.edges.iter().filter(|e| leads(e, &e.targets)).cloned().collect();
            self.edges.retain(|e| !e.origins.contains(&d) && !e.targets.contains(&d));
            let simple = out.len() <= 1
                && !into
                    .iter()
                    .chain(&out)
                    .any(|e| e.from_group || e.to_group || e.kind == AlpsTransitionType::Finalized);
            let next = || out.iter().flat_map(|e| &e.targets).map(|t| t.iri().to_string());
            if !simple {
                let what = format!(
                    "Y leaves out {}, which is allowed. The order of the states around it was not checked.",
                    quoted(&d)
                );
                self.context.not_supported(true, &d, &what);
                self.may_come_first.extend(next());
            } else if let Some(o) = out.first() {
                if d.is_initial_state() || self.may_come_first.contains(&iri) {
                    self.may_come_first.extend(next());
                }
                for i in into {
                    if i.origins.contains(&d) {
                        continue; // a loop on D itself
                    }
                    let kind = if i.kind == o.kind || o.kind == AlpsTransitionType::None {
                        i.kind
                    } else if i.kind == AlpsTransitionType::None {
                        o.kind
                    } else {
                        continue;
                    };
                    self.edges.push(Edge { kind, targets: o.targets.clone(), from_group: false, to_group: false, ..i });
                }
            }
        }
    }

    // ---------------------------------------------------------------- transitions

    pub(super) fn is_implemented(&self, states: &[State]) -> bool {
        !states.iter().any(|s| self.implementing(s).is_empty())
    }

    /// The numbers of all states of Y that implement one of these.
    pub(super) fn implementing_any(&self, states: &[State]) -> BTreeSet<usize> {
        states.iter().flat_map(|s| self.implementing(s)).copied().collect()
    }

    fn bits(&self, states: &[State]) -> Vec<BTreeSet<usize>> {
        states.iter().map(|s| self.implementing(s).clone()).collect()
    }

    /// Whether one state of Y stands for both ends of the rule, which fulfils it (B11).
    pub(super) fn is_merged(&self, y: usize, e: &Edge) -> bool {
        !e.from_group && e.origins != e.targets && e.targets.iter().all(|t| self.implementing(t).contains(&y))
    }

    /// Rule B4: every transition of X exists, at every state that implements its origin.
    fn check_exits(&self) {
        let context = self.context;
        let all = self.y_transitions();
        for e in self.edges.iter().filter(|e| e.kind != AlpsTransitionType::FlowRestrictor) {
            let x = &e.transition;
            if e.kind == AlpsTransitionType::Advice {
                if !all.iter().any(|t| implements_transition(t, x)) {
                    let message = format!("The advice {} is not followed.", e.describe());
                    context.add("B15", Severity::Note, Some(x), None, message);
                }
                continue;
            }
            if !self.is_implemented(&e.origins) {
                continue; // a missing state is reported; a placeholder that nothing leads to demands nothing
            }
            let origins = self.implementing_any(&e.origins);
            let mut any = false;
            for y in self.one_per_state(&origins) {
                let mut found = self.exits(y);
                found.retain(|t| implements_transition(t, x));
                any |= !found.is_empty();
                for t in &found {
                    self.check_transition(e, t);
                }
                if found.is_empty() && !e.from_group && !self.is_merged(y, e) {
                    let s = self.state(y);
                    let message = format!("No exit of {} implements the transition {}.", quoted(s), e.describe());
                    context.error("B4", x, s, message);
                }
            }
            if e.from_group && !any {
                let message = format!(
                    "No exit of the states that implement the group implements the transition {}.",
                    e.describe()
                );
                context.error("B4", x, self.y_subject(), message);
            }
            let own = self.states_of(&origins);
            for t in all.iter().filter(|t| is_flow(t) && implements_transition(t, x)) {
                let Some(source) = t.source() else { continue };
                if !members(&source).iter().any(|s| own.contains(s)) {
                    let message = format!(
                        "The transition {} implements {}, but it starts at {}, which does not implement its origin.",
                        quoted(t),
                        e.describe(),
                        quoted(&source)
                    );
                    context.error("B4", x, t, message);
                }
            }
        }
    }

    fn y_transitions(&self) -> Vec<Transition> {
        match &self.y_path {
            Some(path) => path.transitions(self.y_behavior()),
            None => self.y_behaviors.iter().flat_map(|b| b.transitions()).collect(),
        }
    }

    fn check_transition(&self, e: &Edge, y: &Transition) {
        let context = self.context;
        let x = &e.transition;
        let (xk, yk) = (x.kind(), y.kind());
        let special = matches!(xk, TransitionKind::Time | TransitionKind::UserCancel | TransitionKind::SendingFailed);
        let open_kind = !special
            && (xk == TransitionKind::Other
                || self.open && yk == TransitionKind::Other
                || e.origins.iter().any(|s| matches!(s.kind(), StateKind::Other | StateKind::Placeholder)));
        if !open_kind && xk != yk {
            let message = format!(
                "The {} transition {} cannot implement the {} transition {}.",
                in_words(yk.constant_name()),
                quoted(y),
                in_words(xk.constant_name()),
                e.describe()
            );
            context.error("B4", x, y, message);
            return;
        }
        if let Some(partner) = x.partner() {
            let allowed = self.implementers.get(partner.iri()).map_or(&[][..], Vec::as_slice);
            let own = y.partner();
            // If nobody may be the partner, it is reported with the subject.
            let wrong = match &own {
                None => !self.open,
                Some(own) => !allowed.contains(own),
            };
            if !allowed.is_empty() && wrong {
                let message = format!(
                    "{} has {} as its partner, which does not implement {}.",
                    quoted(y),
                    own.map_or("no subject".to_string(), |s| quoted(&s)),
                    quoted(&partner)
                );
                context.error("B4", x, y, message);
            }
        }
        let own = y.message_type().map(|m| element(&m));
        if let Some(message) = x.message_type().filter(|_| !self.open || own.is_some()) {
            let found = context.messages.matches(own.as_ref(), Some(&message));
            if found != Match::Yes {
                let open = found == Match::Unknown && context.mode == Mode::OpenWorld;
                let text = format!(
                    "{} uses {}{}{}.",
                    quoted(y),
                    own.as_ref().map_or("no message".to_string(), quoted),
                    if open {
                        ", whose parent is in neither model. It may be "
                    } else {
                        ", which neither implements nor is a sub-class of "
                    },
                    quoted(&message)
                );
                let severity = if open { Severity::NotChecked } else { Severity::Error };
                context.add("N1", severity, Some(x), Some(y), text);
            }
        }
        if let Some(timeout) = x.timeout() {
            let own = y.timeout();
            if own.as_ref() != Some(&timeout) {
                let message = format!(
                    "The timeout of {} is {}, in the specification it is {timeout}.",
                    quoted(y),
                    own.as_deref().unwrap_or("not set")
                );
                context.add("B4", Severity::Warning, Some(x), Some(y), message);
            }
        }
    }

    /// Rule B14: a finalized state has exactly its exits.
    fn check_finalized_states(&self) {
        for x in self.x_states.values().iter().filter(|x| x.is_finalized()) {
            for y in self.one_per_state(self.implementing(x)) {
                let s = self.state(y);
                for t in self.exits(y) {
                    let known = self.edges.iter().any(|e| {
                        e.kind != AlpsTransitionType::FlowRestrictor
                            && e.origins.contains(x)
                            && implements_transition(&t, &e.transition)
                    });
                    if !known {
                        let message = format!(
                            "The state {} is finalized, but {} has the additional exit {}.",
                            quoted(x),
                            quoted(s),
                            quoted(&t)
                        );
                        self.context.error("B14", x, s, message);
                    }
                }
                for guard in self.flow.additional_guards(y) {
                    let message = format!(
                        "The state {} is finalized, but the {} can interrupt {} without returning to it.",
                        quoted(x),
                        self.guard_name(guard),
                        quoted(s)
                    );
                    self.context.error("B23", x, s, message);
                }
            }
        }
    }

    fn guard_name(&self, guard: usize) -> &str {
        self.guard_names.get(&guard).map_or("", String::as_str)
    }

    // ---------------------------------------------------------------- what must come after

    /// Rules B5, B7, B8, B12 and B16, from every state that implements the origin.
    fn check_triggers(&self) {
        for x in self.x_states.values() {
            let own: Vec<&Edge> = self.edges.iter().filter(|e| !e.from_group && e.origins.contains(x)).collect();
            let demands: Vec<&Edge> =
                own.iter().copied().filter(|e| e.triggers() && self.is_implemented(&e.targets)).collect();
            if demands.is_empty() {
                continue;
            }
            let known: Vec<&Edge> = own.into_iter().filter(|e| e.is_flow()).collect();
            // Additional exits may also lead to what a precedence transition of X leads to. Nothing can be said if an exit
            // of X leads to a placeholder.
            let outcomes: Vec<&Edge> = known.iter().copied().filter(|e| self.is_implemented(&e.targets)).collect();
            let free = outcomes.len() < known.len();
            for y in self.one_per_state(self.implementing(x)) {
                let open: Vec<&Edge> = demands.iter().copied().filter(|e| !self.is_merged(y, e)).collect();
                let Some(first) = open.first() else { continue };
                let strict = !free && open.len() == demands.len();
                let s = self.state(y);
                if strict && s.is_end_state() && !x.is_end_state() {
                    let message = format!(
                        "The process can end in {}, but {} must come after it.",
                        quoted(s),
                        demanded(&outcomes)
                    );
                    let run = self.names(&[&self.flow.run_to(y), &[y]]);
                    self.context.add_with_run(
                        first.rule(),
                        Severity::Error,
                        Some(&first.transition),
                        Some(s),
                        message,
                        run,
                    );
                }
                if strict {
                    self.check_abandoned(s, self.implementing(x), &outcomes);
                    for guard in self.flow.additional_guards(y) {
                        let leaving = format!("interrupting {} by the {}", quoted(s), self.guard_name(guard));
                        self.check_additional_exit(y, guard, &leaving, &outcomes);
                    }
                }
                for t in self.exits(y) {
                    let labelled: Vec<&Edge> =
                        known.iter().copied().filter(|e| implements_transition(&t, &e.transition)).collect();
                    if labelled.is_empty() && strict {
                        for start in self.after(&t) {
                            self.check_additional_exit(y, start, &self.leaving(y, &t), &outcomes);
                        }
                    }
                    for e in labelled {
                        self.check_known_exit(y, &t, e);
                    }
                }
            }
        }
        // Precedence alone demands nothing after A, but its exit must be able to lead to B.
        for e in self.edges.iter().filter(|e| e.kind == AlpsTransitionType::Precedence) {
            if !self.is_implemented(&e.targets) || !self.is_implemented(&e.origins) {
                continue;
            }
            for y in self.one_per_state(&self.implementing_any(&e.origins)) {
                for t in self.exits(y).iter().filter(|t| implements_transition(t, &e.transition)) {
                    let reachable = self.flow.reachable(self.after(t));
                    // If there is none, the state itself is never reached.
                    if reachable.is_empty() || reachable.iter().any(|&n| self.flow.is_gap(n)) {
                        continue;
                    }
                    for b in &e.targets {
                        if !self.implementing(b).iter().any(|n| reachable.contains(n)) {
                            let message = format!("After {}, {} can never be reached.", self.leaving(y, t), quoted(b));
                            self.context.error("B16", &e.transition, self.state(y), message);
                        }
                    }
                }
            }
        }
    }

    fn check_known_exit(&self, y: usize, t: &Transition, e: &Edge) {
        if !e.triggers() || !self.is_implemented(&e.targets) || self.is_merged(y, e) {
            return;
        }
        let all = (1 << e.targets.len()) - 1;
        let remember = visiting(self.bits(&e.targets));
        let settled = |s: Step| s.memory == all || self.flow.is_gap(s.state);
        for start in self.after(t) {
            let failure = self.flow.obligation(start, 0, &remember, &|s| !settled(s), &settled);
            self.report(y, start, &self.leaving(y, t), &[e], true, failure);
        }
    }

    /// A state in a path need not be left by its own exits: the path can be given up, or a timeout or a guard can end the
    /// whole segment while another path goes on. What must come after this state must come anyway.
    fn check_abandoned(&self, y: &State, numbers: &BTreeSet<usize>, demands: &[&Edge]) {
        let mut around = self.y_segments.paths_around(y);
        if let Some(i) = around.iter().position(|p| self.y_path.as_ref() == Some(p)) {
            around.truncate(i);
        }
        let Some(innermost) = around.first() else { return };
        let ends_early = |segment: &State| exits(segment).iter().any(is_anytime);
        let given = around.iter().find(|p| p.optional_to_end || self.y_segments.segment_of(p).is_some_and(ends_early));
        let is_guarded = |&n: &usize| self.state(n) == y && !self.flow.additional_guards(n).is_empty();
        if given.is_none() && !numbers.iter().any(is_guarded) {
            return;
        }
        let path = given.unwrap_or(innermost);
        let goal = Goal::of(demands);
        if goal.targets.len() > MAX_TARGETS {
            return; // reported with the exits
        }
        let leaving = format!(
            "{} the path {} in {}",
            if path.optional_to_end { "giving up" } else { "interrupting" },
            quoted(&path.state),
            quoted(y)
        );
        let remember = visiting(self.bits(&goal.targets));
        let done = |s: Step| goal.is_reached(s.memory);
        for &n in numbers.iter().filter(|&&n| self.state(n) == y && !self.unreached.contains(&n)) {
            let failure = self.flow.obligation(n, 0, &remember, &|s| !done(s), &done);
            self.report(n, n, &leaving, demands, false, failure);
        }
    }

    /// An exit only Y has must lead to what one of the exits of X demands, or back to where it started (B8).
    fn check_additional_exit(&self, y: usize, start: usize, leaving: &str, demands: &[&Edge]) {
        let goal = Goal::of(demands);
        if goal.targets.len() > MAX_TARGETS {
            too_many_targets(self.context, demands[0]);
            return;
        }
        let done = |s: Step| self.is_same(s.state, y) || self.flow.is_gap(s.state) || goal.is_reached(s.memory);
        let remember = visiting(self.bits(&goal.targets));
        let failure = self.flow.obligation(start, 0, &remember, &|s| !done(s), &done);
        self.report(y, start, leaving, demands, false, failure);
    }

    /// Endless loops do not break the specification and only give a note, unless a transition of X (`required`) leads
    /// nowhere else: then it is not implemented.
    fn report(
        &self,
        y: usize,
        start: usize,
        leaving: &str,
        demands: &[&Edge],
        required: bool,
        failure: Option<Failure>,
    ) {
        let (Some(failure), Some(e)) = (failure, demands.first()) else { return };
        let what = demanded(demands);
        // In a choice segment the example must also lead to the right situation of the other paths.
        let known = self.situations.is_empty() || !self.is_flattened(self.state(y));
        let mut before = self.flow.run_to(if known { y } else { start });
        if known {
            before.push(y);
        }
        let (rule, severity, message) = match failure.kind {
            FailureKind::Ends => {
                let end = if failure.run.last().is_some_and(|n| self.abandoned.contains(n)) {
                    format!("{} is given up", quoted(self.y_behavior()))
                } else {
                    "the process can end".to_string()
                };
                (e.rule(), Severity::Error, format!("After {leaving} {end} without {what}."))
            }
            FailureKind::Unreachable => {
                let severity = if required { Severity::Error } else { Severity::Note };
                ("B16", severity, format!("After {leaving}, {what} can never be reached."))
            }
            FailureKind::Trapped => {
                let message = format!("After {leaving} the process can get to where {what} can no longer be reached.");
                ("B16", Severity::Note, message)
            }
        };
        let run = self.names(&[&before, &failure.run]);
        self.context.add_with_run(rule, severity, Some(&e.transition), Some(self.state(y)), message, run);
    }

    fn leaving(&self, y: usize, t: &Transition) -> String {
        format!("leaving {} by {}", quoted(self.state(y)), quoted(t))
    }

    // ---------------------------------------------------------------- what must come before

    /// Rules B6 and B7: B only after one of its origins in X; for a group after all its members (B13).
    fn check_precedences(&self) {
        let Some(initial) = self.flow.initial else { return };
        let mut before: OrderedMap<State, Vec<&Edge>> = OrderedMap::new();
        for e in self.edges.iter().filter(|e| e.precedes()) {
            for b in &e.targets {
                before.get_or_add(b.clone(), Vec::new).push(e);
            }
        }
        for (b, rules) in before.entries() {
            let targets = self.implementing(b);
            if targets.is_empty() || b.is_initial_state() || self.may_come_first(b) {
                continue;
            }
            if !rules.iter().all(|e| self.is_implemented(&e.origins)) {
                continue;
            }
            // Single origins need no memory of their own: one bit for all of them. Groups need one bit per member.
            let (groups, singles): (Vec<&Edge>, Vec<&Edge>) = rules.iter().partition(|e| e.from_group);
            let single: BTreeSet<usize> = singles.iter().flat_map(|e| self.implementing_any(&e.origins)).collect();
            let members: LinkedSet<State> = groups.iter().flat_map(|e| e.origins.iter().cloned()).collect();
            let members = members.into_vec();
            if members.len() > MAX_GROUP {
                let what = format!("The groups before {} have too many states.", quoted(b));
                self.context.not_supported(true, b, &what);
                continue;
            }
            let enough: Vec<u32> = groups.iter().map(|e| mask(&e.origins, &members, 2)).collect();
            let visited = visiting(self.bits(&members));
            // Two more bits: in a guard that X has too, and in the state it led to, which may come without its origins.
            let guard: u32 = 1 << (members.len() + 1);
            let excused = guard << 1;
            let remember = |state: usize, memory: u32| {
                let m = memory & (guard - 1);
                if self.flow.is_permitted(state) {
                    return m | guard;
                }
                // What is open about B itself comes after it.
                if self.flow.is_gap(state) && !targets.contains(&state) {
                    return m | 1;
                }
                visited(state, m >> 1) << 1
                    | m & 1
                    | u32::from(single.contains(&state))
                    | if memory & guard != 0 { excused } else { 0 }
            };
            let allowed = |s: Step| s.memory & 1 != 0 || enough.iter().any(|m| s.memory & m == *m);
            let wrong = |s: Step| targets.contains(&s.state) && !allowed(s) && s.memory & excused == 0;
            let Some(run) = self.flow.find_all(initial, 0, &remember, &wrong, &allowed) else { continue };
            let (Some(&last), Some(e)) = (run.last(), rules.first()) else { continue };
            let message = format!(
                "{} can come without {} before it.",
                quoted(self.state(last)),
                alternatives(rules.iter().map(|r| names_of(&r.origins)))
            );
            let (x, y) = (Some(e.transition.as_element()), Some(self.state(last).as_element()));
            self.context.add_with_run(e.rule(), Severity::Error, x, y, message, self.names(&[&run]));
        }
    }

    // ---------------------------------------------------------------- groups as origins

    /// Rule B13: once all members were visited, C must come; and all must be able to happen in one run.
    fn check_group_origins(&self) {
        let Some(initial) = self.flow.initial else { return };
        for e in self.edges.iter().filter(|e| e.from_group && e.is_flow() && self.is_implemented(&e.origins)) {
            let all: u32 = (1 << e.origins.len()) - 1;
            let visited = visiting(self.bits(&e.origins));
            let members = self.implementing_any(&e.origins);
            let origins = names_of(&e.origins);
            if self.flow.find_all(initial, 0, &visited, &|s| s.memory == all, &|_| false).is_none() {
                if !self.flow.reachable([initial]).iter().any(|&n| self.flow.is_gap(n)) {
                    let message = format!(
                        "No run visits all of {origins}, but only together they lead to {}.",
                        names_of(&e.targets)
                    );
                    self.context.error("B13", &e.transition, self.y_subject(), message);
                }
                continue;
            }
            if !e.triggers() || !self.is_implemented(&e.targets) {
                continue;
            }
            for c in &e.targets {
                let targets = self.implementing(c);
                let done = all + 1;
                let remember = |state: usize, memory: u32| {
                    let m = visited(state, memory & all);
                    if targets.contains(&state) || self.flow.is_gap(state) {
                        return if m == all { m | done } else { m };
                    }
                    if members.contains(&state) { m } else { m | memory & done }
                };
                let failure = self.flow.obligation(initial, 0, &remember, &|s| s.memory == all, &|_| false);
                let Some(failure) = failure else { continue };
                let (severity, what) = if failure.kind == FailureKind::Ends {
                    (Severity::Error, "end without")
                } else {
                    (Severity::Note, "get to where it can no longer reach")
                };
                let message = format!("After {origins} the process can {what} {}.", quoted(c));
                let run = self.names(&[&failure.run]);
                let (x, y) = (Some(e.transition.as_element()), Some(self.y_subject().as_element()));
                self.context.add_with_run("B13", severity, x, y, message, run);
            }
        }
    }

    // ---------------------------------------------------------------- final transitions and flow restrictors

    /// Rule B9: a final transition is a standard one (checked with the others) that also leads directly to its target.
    fn check_final_transitions(&self) {
        for e in self.edges.iter().filter(|e| e.kind == AlpsTransitionType::Finalized) {
            if !self.is_implemented(&e.origins) || !self.is_implemented(&e.targets) {
                continue;
            }
            let targets = self.states_of(&self.implementing_any(&e.targets));
            for y in self.one_per_state(&self.implementing_any(&e.origins)) {
                for t in self.exits(y).iter().filter(|t| implements_transition(t, &e.transition)) {
                    if members_of(t.target()).iter().any(|s| targets.contains(s)) {
                        continue;
                    }
                    let message = format!(
                        "The final transition {} must lead directly to {}.",
                        e.describe(),
                        names_of(&e.targets)
                    );
                    let run = self.names(&[&self.step(y, t)]);
                    self.context.add_with_run("B9", Severity::Error, Some(&e.transition), Some(t), message, run);
                }
            }
        }
    }

    /// Rule B10.
    fn check_flow_restrictors(&self) {
        for e in self.edges.iter().filter(|e| e.kind == AlpsTransitionType::FlowRestrictor) {
            self.restrict(e, &e.origins, &e.targets);
            if is_bi_directional(e) {
                self.restrict(e, &e.targets, &e.origins);
            }
        }
    }

    fn restrict(&self, e: &Edge, origins: &[State], targets: &[State]) {
        let forbidden = self.implementing_any(targets);
        for y in self.implementing_any(origins) {
            let find =
                |&next: &usize| self.flow.find(next, 0, &|_, _| 0, &|s| forbidden.contains(&s.state), &|_| false);
            let Some(run) = self.flow.next(y).iter().find_map(find) else { continue };
            let Some(&last) = run.last() else { continue };
            let s = self.state(y);
            let message =
                format!("{} can come after {}, which a flow restrictor forbids.", quoted(self.state(last)), quoted(s));
            let run = self.names(&[&self.flow.run_to(y), &[y], &run]);
            self.context.add_with_run("B10", Severity::Error, Some(&e.transition), Some(s), message, run);
        }
    }

    fn check_reachability(&self) {
        let Some(initial) = self.flow.initial.filter(|_| !self.open) else {
            return; // how a state is reached may be left open
        };
        let reachable: HashSet<&State> = self.flow.reachable([initial]).into_iter().map(|n| self.state(n)).collect();
        for x in self.x_states.values() {
            for y in self.states_of(self.implementing(x)).iter().filter(|y| !reachable.contains(y)) {
                let message = format!("{} implements {}, but no run ever gets there.", quoted(y), quoted(x));
                self.context.add("M2", Severity::Warning, Some(x), Some(y), message);
            }
        }
    }

    // ---------------------------------------------------------------- choice segments

    /// Rules H4 and H5: a choice segment of X is there in Y with the same paths, and each path is compared on its own.
    fn check_segments(&self) {
        for x in self.x_segments.segments() {
            if self.implementing.get(x.iri()).is_none() {
                continue; // in a path, compared with that
            }
            for y in self.states_of(self.implementing(x)).iter().filter(|y| y.kind() == StateKind::ChoiceSegment) {
                self.check_segment(x, y);
            }
        }
        if !self.x_segments.is_empty() && self.x_path.is_none() {
            self.check_places();
        }
    }

    /// Rule H8: a choice segment is not split up; one of the parts has it as a whole.
    fn check_segments_together(&self) {
        for x in self.x_segments.segments() {
            let is_own = |y: &State| y.kind() == StateKind::ChoiceSegment && implemented(y).contains(x.iri());
            let found = self.y_behaviors.iter().flat_map(states).filter(is_own).count();
            if found == 1 {
                continue;
            }
            let message = format!(
                "The choice segment {} must not be split up: exactly one of {} must have it as a whole, but {} of them \
                 implement it.",
                quoted(x),
                self.who(),
                if found == 0 { "none" } else { "several" }
            );
            self.context.error("H8", x, self.y_subject(), message);
        }
        if !self.x_segments.is_empty() {
            self.check_places();
        }
    }

    fn check_places(&self) {
        let mut inside: HashMap<String, Rc<Path>> = HashMap::new();
        for s in states(&self.x_behavior) {
            if let Some(path) = self.x_segments.path_of(&s) {
                inside.insert(s.iri().to_string(), path.clone());
            }
        }
        for t in self.x_behavior.transitions() {
            if let Some(path) = t.source().and_then(|s| self.x_segments.path_of(&s).cloned()) {
                inside.insert(t.iri().to_string(), path);
            }
        }
        for b in &self.y_behaviors {
            let segments = Segments::of(b);
            for s in states(b) {
                self.check_place(&s, &segments.paths_around(&s), &inside);
            }
            for t in b.transitions() {
                if let Some(s) = t.source() {
                    self.check_place(&t, &segments.paths_around(&s), &inside);
                }
            }
        }
    }

    /// What implements something in a path of X must lie in the path that implements this one.
    fn check_place(&self, y: &PassElement, places: &[Rc<Path>], inside: &HashMap<String, Rc<Path>>) {
        for iri in implemented(y) {
            let (Some(path), Some(x)) = (inside.get(&iri), self.context.in_x(&iri)) else { continue };
            if places.iter().any(|p| implemented(&p.state).contains(path.state.iri())) {
                continue;
            }
            let message = format!(
                "{} implements {}, but it does not lie in a path that implements {}.",
                quoted(y),
                quoted(x),
                quoted(&path.state)
            );
            self.context.error("H4", x, y, message);
        }
    }

    /// Rule H10: only what X has too can end a segment of X before its paths are finished. Everything else must come back
    /// to the segment. Returns whether there is something that does.
    fn check_interruptions(&self, x: &State, y: &State) -> bool {
        if self.x_segments.paths(x).iter().all(|p| p.optional_to_start && p.optional_to_end) {
            return false;
        }
        let mut active: HashMap<usize, Rc<Place>> = HashMap::new();
        for s in &self.situations {
            active.extend(s.known.iter().filter_map(|(situation, &n)| Some((n, s.find(situation, y)?))));
        }
        let Some(any) = self.situations.first() else { return false };
        let x_exits = exits(x);
        let in_x = |t: &Transition| x_exits.iter().any(|e| is_anytime(e) && implements_transition(t, e));
        let allowed: HashSet<usize> =
            exits(y).iter().filter(|t| is_anytime(t) && in_x(t)).flat_map(|t| self.after(t)).collect();
        let back = |s: Step| active.contains_key(&s.state) || self.flow.is_gap(s.state);
        let mut result = false;
        let numbers: BTreeSet<usize> = active.keys().copied().collect();
        for n in numbers {
            for &next in self.flow.next(n) {
                if active.contains_key(&next)
                    || allowed.contains(&next)
                    || self.flow.is_permitted(next)
                    || self.flow.is_gap(next)
                    || any.is_finished(&active[&n])
                {
                    continue;
                }
                result = true;
                let Some(failure) = self.flow.obligation(next, 0, &|_, _| 0, &|s| !back(s), &back) else { continue };
                let way = match self.guard_names.get(&next) {
                    Some(name) => format!("by the {name}"),
                    None => format!("to {}", quoted(self.state(next))),
                };
                let message = format!(
                    "The choice segment {} can be left before its paths are finished, {way}, without coming back to it. \
                     {} does not allow that.",
                    quoted(y),
                    quoted(x)
                );
                let run = self.names(&[&self.flow.run_to(n), &[n], &failure.run]);
                self.context.add_with_run("H10", Severity::Error, Some(x), Some(y), message, run);
                return false; // said once is enough
            }
        }
        result
    }

    fn check_segment(&self, x: &State, y: &State) {
        let context = self.context;
        let interrupted = self.check_interruptions(x, y) || self.interrupted_above;
        let y_paths = self.y_segments.paths(y);
        let is_same = |p: &Path, q: &Path| implemented(&q.state).contains(p.state.iri());
        for p in self.x_segments.paths(x) {
            let found: Vec<&Rc<Path>> = y_paths.iter().filter(|q| is_same(p, q)).collect();
            let [q] = found[..] else {
                let message = format!(
                    "{} of the choice segment {} implements the path {}.",
                    if found.is_empty() { "No path" } else { "More than one path" },
                    quoted(y),
                    quoted(&p.state)
                );
                context.error("H4", &p.state, y, message);
                continue;
            };
            let options =
                [(p.optional_to_start, q.optional_to_start, "start"), (p.optional_to_end, q.optional_to_end, "end")];
            for (_, in_y, when) in options.into_iter().filter(|(in_x, in_y, _)| in_x != in_y) {
                let message = format!(
                    "The path {} is {} to {when}, but {} is not.",
                    quoted(&q.state),
                    if in_y { "optional" } else { "mandatory" },
                    quoted(&p.state)
                );
                context.error("H4", &p.state, &q.state, message);
            }
            let mut check: BehaviorCheck<'_> = self.inner(&self.x_behavior, self.part(y), self.y_behavior());
            check.top = Some(self.top());
            check.interrupted_above = interrupted;
            if check.read_path(p, q, self.open, interrupted) {
                check.check_rules();
                check.check_segments();
            }
        }
        for q in y_paths {
            let count = self.x_segments.paths(x).iter().filter(|p| is_same(p, q)).count();
            if count != 1 {
                let message = format!(
                    "The path {} implements {} of the choice segment {}, which must stay as it is.",
                    quoted(&q.state),
                    if count == 0 { "no path" } else { "several paths" },
                    quoted(x)
                );
                context.error("H4", x, &q.state, message);
            }
        }
    }

    // ---------------------------------------------------------------- macros

    /// Rule B18: where X calls a macro, Y must call the same one, or one that implements it.
    fn check_macros(&self) {
        for x in self.x_states.values() {
            for called in x.related(sp::referencesMacroBehavior) {
                for y in &self.states_of(self.implementing(x)) {
                    self.check_call(x, &called, y);
                }
            }
        }
    }

    fn check_call(&self, x: &State, required: &PassElement, y: &State) {
        let context = self.context;
        let in_x = context.in_x_as::<SubjectBehavior>(&iri_of(required));
        let called = y.related(sp::referencesMacroBehavior);
        if called.iter().any(|c| iri_of(c) == iri_of(required)) {
            if !in_x.is_some_and(|m| m.transitions().iter().any(is_flow)) {
                return;
            }
            let mut all = self.top().interrupters_of_state(y);
            all.extend(self.timeouts_of(x, y));
            if let Some(i) = all.iter().find(|i| !i.permitted && !i.restarts) {
                let what = format!(
                    "The {} can interrupt the macro {} of the specification, which {} calls directly. Whether its rules \
                     still hold then is not checked yet.",
                    i.name,
                    quoted(required),
                    quoted(y)
                );
                context.not_supported(false, y, &what);
            }
            return;
        }
        let start = format!("{} calls the macro {}, but {}", quoted(x), quoted(required), quoted(y));
        let Some(first) = called.first() else {
            context.error("B18", x, y, format!("{start} calls none."));
            return;
        };
        let Some(own) = y.macro_behavior() else {
            if context.in_x(&iri_of(first)).is_some() {
                context.error("B18", x, y, format!("{start} calls the macro {}.", quoted(first)));
            } else {
                let severity = if context.mode == Mode::Strict { Severity::Error } else { Severity::NotChecked };
                let message = format!(
                    "{start} calls the macro <{}>, which is not available. It may or may not implement the required one.",
                    iri_of(first)
                );
                context.add("M5", severity, Some(x), Some(y), message);
            }
            return;
        };
        if !context.implemented_provided(&own).contains(&iri_of(required)) {
            let message = format!("{start} calls the macro {}, which does not implement it.", quoted(&own));
            context.error("B18", x, y, message);
        } else if let Some(in_x) = in_x {
            let mut check = self.inner(&in_x, self.part(y), &own);
            check.interrupters = self.top().interrupters_of_state(y);
            check.interrupters.extend(self.timeouts_of(x, y));
            check.limited = self.top().limited_in_state(y);
            check.run();
        } else {
            context.not_supported(true, x, &format!("The macro that {} calls is not available.", quoted(x)));
        }
    }

    // ---------------------------------------------------------------- texts

    fn names(&self, runs: &[&[usize]]) -> Vec<String> {
        let numbers = runs.iter().flat_map(|run| run.iter()).filter(|n| !self.between.contains(n));
        numbers.map(|n| self.guard_names.get(n).cloned().unwrap_or_else(|| names::of(self.state(*n)))).collect()
    }
}

pub(super) fn too_many_targets(context: &Context, e: &Edge) {
    let what = format!("The origin of {} has too many targets to check additional exits.", e.describe());
    context.not_supported(true, &e.transition, &what);
}
