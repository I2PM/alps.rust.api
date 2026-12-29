//! The SiSi engine: path trees, subject runs, response paths and the simulation (port of alps.net.api's Engine.cs,
//! SubjectRun.cs and Simulation.cs, themselves ports of the Java SiSi's PathTree, SubjectRun, MacroRun,
//! ResponsePath, ResponseObject and Simulation, which port the Visio add-in's VBA). The structure and the order of all
//! calculations follow the other ports, so all give the same numbers.
//!
//! The objects of the other ports point to each other freely; here they live in arenas of the simulation (path tree
//! nodes, subject runs, response objects and response paths) and refer to each other by index. Every method works on
//! the simulation with the index of its object, reads and writes fields in place (as the other ports do through
//! shared references), and holds no reference into an arena across a call.

use std::collections::{HashMap, HashSet};

use crate::kinds::{BehaviorKind, StateKind, SubjectKind, TransitionKind};
use crate::sisi::data::{self, CostDistribution, Distribution};
use crate::sisi::java::{self, OrderedMap, OrderedSet};
use crate::sisi::mini_xml;
use crate::sisi::results::{
    CategoryTime, CostStats, Finding, MessageCategoryTime, Section, Severity, SiSiSettings, SimulationResult,
    SubjectResult, TimeStats, ValueStreamSummary,
};
use crate::snapshot::{
    ElementSnapshot, MessageSpecificationSnapshot, ProcessSnapshot, StateSnapshot, SubjectBehaviorSnapshot,
    SubjectSnapshot, TransitionSnapshot,
};

type NodeId = usize;
type RunId = usize;
type ObjId = usize;
type PathId = usize;

/// How many earlier messages to the same subject are tried when looking for the one a message answers.
const MAXIMUM_RESPONSE_CONTEXT_SKIPS: i32 = 5;
const NANOS_PER_DAY: f64 = 24.0 * 60.0 * 60.0 * 1_000_000_000.0;

// ====================================================================== names

/// SiSi's name of a subject or message: its label (whitespace collapsed), else its ID.
fn name_of(e: Option<ElementSnapshot<'_>>) -> String {
    match e {
        None => String::new(),
        Some(e) => java::trim(&java::collapse_whitespace(e.label().unwrap_or(e.name()))).to_string(),
    }
}

fn describe_state(s: StateSnapshot<'_>) -> String {
    match s.label() {
        Some(label) => format!("state: {} - (Label: {})", s.name(), java::collapse_whitespace(label)),
        None => format!("state: {}", s.name()),
    }
}

fn describe_transition(t: TransitionSnapshot<'_>) -> String {
    match t.label() {
        Some(label) => format!("{} - (Label: {})", t.name(), java::collapse_whitespace(label)),
        None => t.name().to_string(),
    }
}

// ====================================================================== the objects

/// How many steps one path may have; the calculation follows a path recursively.
const MAXIMUM_PATH_LENGTH: usize = 500;

/// Why building a behavior's paths was given up: they exceed a limit.
struct TooManyPaths(String);

/// One path through a behavior that ends in sending a message (response path, first-send path or trigger path).
/// The nodes run backwards: the sending state first, the start of the path last.
#[derive(Default)]
struct ResponsePath {
    path_duration: Distribution,
    chance: f64,
    correspondence_subject: String,
    triggered_subject: String,
    inquiry_message: String,
    response_message: String,
    nodes: Vec<NodeId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponseType {
    Response,
    FirstSend,
    Trigger,
}

/// All paths of a subject that lead to one kind of answer, with their combined time and chance.
struct ResponseObject {
    paths: Vec<PathId>,
    average_duration: Distribution,
    chance: f64,
    correspondence_subject: String,
    target_subject: String,
    inquiry_message: String,
    response_message: String,
    alternatives: Option<Vec<ObjId>>,
    sequence_parts: Option<Vec<ObjId>>,
    uncapped_chance_sum: f64,
    kind: ResponseType,
}

impl ResponseObject {
    fn new(kind: ResponseType) -> Self {
        ResponseObject {
            paths: Vec::new(),
            average_duration: Distribution::default(),
            chance: 0.0,
            correspondence_subject: String::new(),
            target_subject: String::new(),
            inquiry_message: String::new(),
            response_message: String::new(),
            alternatives: None,
            sequence_parts: None,
            uncapped_chance_sum: 0.0,
            kind,
        }
    }
}

/// One node of SiSi's path tree: a state as reached along one path through a behavior, with the chance of taking
/// this path from the parent, and the times of the state and of everything after it.
struct Node<'a> {
    response_context_subject: String,
    response_context_message: String,
    inquiry_context_subject: String,
    inquiry_context_message: String,
    input_receive_correspondence: Option<RunId>,
    input_receive_timeout_chance: f64,
    input_receive_user_cancel_chance: f64,
    original_receive_chance: f64,
    receive_response_object: Option<ObjId>,
    receive_uses_first_send: bool,
    receive_correspondence: Option<RunId>,
    used_trigger_path: bool,
    children: OrderedMap<String, NodeId>,
    terminal: bool,
    cut_off_by_recursion_depth: bool,
    check_only: bool,
    end_state: bool,
    internal_duration: Distribution,
    internal_waiting_time: Distribution,
    resulting_waiting_time: Distribution,
    overall: Distribution,
    overall_waiting: Distribution,
    overall_billed: Distribution,
    internal_billed: Distribution,
    overall_cost: CostDistribution,
    internal_cost: f64,
    vsm_type: i32,
    vsm_main: Distribution,
    vsm_secondary: Distribution,
    vsm_waiting: Distribution,
    category_key: String,
    category_durations: OrderedMap<String, Distribution>,
    own_category_duration: Option<Distribution>,
    macro_run: Option<RunId>,
    macro_called: bool,
    run: RunId,
    parent: Option<NodeId>,
    /// The number of steps from the start of the path to this one, including those of the calling macro states.
    length: usize,
    /// `None` only for terminal nodes.
    state: Option<StateSnapshot<'a>>,
    input: Option<TransitionSnapshot<'a>>,
    chance: f64,
}

impl<'a> Node<'a> {
    fn new(
        run: RunId,
        parent: Option<NodeId>,
        state: Option<StateSnapshot<'a>>,
        input: Option<TransitionSnapshot<'a>>,
        chance: f64,
    ) -> Self {
        Node {
            response_context_subject: String::new(),
            response_context_message: String::new(),
            inquiry_context_subject: String::new(),
            inquiry_context_message: String::new(),
            input_receive_correspondence: None,
            input_receive_timeout_chance: 0.0,
            input_receive_user_cancel_chance: 0.0,
            original_receive_chance: 1.0,
            receive_response_object: None,
            receive_uses_first_send: false,
            receive_correspondence: None,
            used_trigger_path: false,
            children: OrderedMap::new(),
            terminal: false,
            cut_off_by_recursion_depth: false,
            check_only: false,
            end_state: false,
            internal_duration: Distribution::default(),
            internal_waiting_time: Distribution::default(),
            resulting_waiting_time: Distribution::default(),
            overall: Distribution::default(),
            overall_waiting: Distribution::default(),
            overall_billed: Distribution::default(),
            internal_billed: Distribution::default(),
            overall_cost: CostDistribution::default(),
            internal_cost: 0.0,
            vsm_type: 0,
            vsm_main: Distribution::default(),
            vsm_secondary: Distribution::default(),
            vsm_waiting: Distribution::default(),
            category_key: String::new(),
            category_durations: OrderedMap::new(),
            own_category_duration: None,
            macro_run: None,
            macro_called: false,
            run,
            parent,
            length: 0, // set by Simulation::new_node
            state,
            input,
            chance,
        }
    }

    fn is_receive_path(&self) -> bool {
        self.input.is_some_and(|t| t.kind() == TransitionKind::Receive)
    }

    fn is_send_path(&self) -> bool {
        self.input.is_some_and(|t| t.kind() == TransitionKind::Send)
    }
}

/// What a subject says when asked for a response object (see [`Simulation::ask_with_extending`]).
enum Answer {
    /// It has such objects; this is the one asked for, if any.
    Own(Option<ObjId>),
    /// An interface subject's default.
    Default,
    /// It has none: the subjects extending it may.
    AskExtending,
}

type ByMessage = OrderedMap<String, ObjId>;
type ByInquiry = OrderedMap<String, ByMessage>;

/// SiSi's view of one subject (or macro behavior): its path tree, the response, first-send and trigger paths it
/// offers to the others, its waiting time until it is activated, and its results.
struct Run<'a> {
    root: Option<NodeId>,
    root_valid: bool,
    /// The paths exceeded the limits (see [`SiSiSettings::max_path_steps`]): not simulated, and reported as such.
    too_many_paths: bool,
    start_state: Option<StateSnapshot<'a>>,
    extending_subjects: Vec<RunId>,
    entry_state_extensions: Vec<StateSnapshot<'a>>,
    additional_entry_paths: Vec<NodeId>,
    /// By correspondence subject, inquiry message and response message.
    response_objects: OrderedMap<String, ByInquiry>,
    /// By receiver and message.
    first_send_paths: OrderedMap<String, ByMessage>,
    /// By correspondence subject, inquiry message, triggered subject and message.
    trigger_paths: OrderedMap<String, OrderedMap<String, ByInquiry>>,
    waiting_until_activation: Distribution,
    waiting_until_activation_previous: Option<Distribution>,
    sum_of_incoming_first_send_chances: f64,
    previous_sum_of_incoming_first_send_chances: f64,
    using_trigger: bool,
    activated_by_cache: HashMap<String, bool>,
    runtime_clear: bool,
    responses_clear: bool,
    first_sends_clear: bool,
    triggers_clear: bool,
    messages_sent_in_sbd: OrderedSet,
    messages_received_in_sbd: OrderedSet,
    states_in_tree: OrderedSet,
    visited_transitions: OrderedSet,
    end_state_chances: OrderedMap<StateSnapshot<'a>, f64>,
    active_duration: Distribution,
    inactive_duration: Distribution,
    billed_duration: Distribution,
    cost_per_execution: CostDistribution,
    name: String,
    iri: String,
    subject: Option<SubjectSnapshot<'a>>,
    behavior: Option<SubjectBehaviorSnapshot<'a>>,
    is_interface: bool,
}

impl<'a> Run<'a> {
    fn new(
        name: String,
        iri: String,
        subject: Option<SubjectSnapshot<'a>>,
        behavior: Option<SubjectBehaviorSnapshot<'a>>,
        is_interface: bool,
    ) -> Self {
        Run {
            root: None,
            root_valid: false,
            too_many_paths: false,
            start_state: None,
            extending_subjects: Vec::new(),
            entry_state_extensions: Vec::new(),
            additional_entry_paths: Vec::new(),
            response_objects: OrderedMap::new(),
            first_send_paths: OrderedMap::new(),
            trigger_paths: OrderedMap::new(),
            waiting_until_activation: Distribution::default(),
            waiting_until_activation_previous: None,
            sum_of_incoming_first_send_chances: 1.0,
            previous_sum_of_incoming_first_send_chances: 0.0,
            using_trigger: false,
            activated_by_cache: HashMap::new(),
            runtime_clear: false,
            responses_clear: false,
            first_sends_clear: false,
            triggers_clear: false,
            messages_sent_in_sbd: OrderedSet::default(),
            messages_received_in_sbd: OrderedSet::default(),
            states_in_tree: OrderedSet::default(),
            visited_transitions: OrderedSet::default(),
            end_state_chances: OrderedMap::new(),
            active_duration: Distribution::default(),
            inactive_duration: Distribution::default(),
            billed_duration: Distribution::default(),
            cost_per_execution: CostDistribution::default(),
            name,
            iri,
            subject,
            behavior,
            is_interface,
        }
    }

    fn response_object_ids(&self) -> Vec<ObjId> {
        self.response_objects
            .values()
            .iter()
            .flat_map(|a| a.values().iter().flat_map(|b| b.values().iter().copied()))
            .collect()
    }

    fn first_send_ids(&self) -> Vec<ObjId> {
        self.first_send_paths.values().iter().flat_map(|a| a.values().iter().copied()).collect()
    }

    fn trigger_ids(&self) -> Vec<ObjId> {
        self.trigger_paths
            .values()
            .iter()
            .flat_map(|a| a.values().iter().flat_map(|b| b.values().iter().flat_map(|c| c.values().iter().copied())))
            .collect()
    }
}

struct MessageCategory {
    name: String,
    count: usize,
    time: Distribution,
}

type FindingKey = (Severity, String, String, String);

// ====================================================================== the simulation

/// One SiSi run over a process model: sets up the subjects, recalculates them until all times are known, reports.
pub(crate) struct Simulation<'a> {
    model: &'a ProcessSnapshot,
    settings: SiSiSettings,
    /// The labels of the element category classes, by IRI.
    category_labels: HashMap<String, String>,
    error_report_run: bool,
    /// The findings, each once (the first time it is found decides its section).
    findings: OrderedMap<FindingKey, Finding>,
    section: Section,
    iterations: usize,
    internal_subjects: OrderedMap<String, RunId>,
    interface_subjects: OrderedMap<String, RunId>,
    macro_runs: Vec<RunId>,
    macros: HashMap<String, RunId>,
    macros_in_progress: HashSet<String>,
    transmission_times: HashMap<String, Distribution>,
    runs_by_behavior: HashMap<String, RunId>,
    message_categories: OrderedMap<String, MessageCategory>,
    nodes: Vec<Node<'a>>,
    runs: Vec<Run<'a>>,
    objects: Vec<ResponseObject>,
    paths: Vec<ResponsePath>,
    /// The steps of all paths built so far.
    path_steps: usize,
    /// While a macro is set up: the length of the path to the state calling it.
    caller_path_length: usize,
    /// How many calls of `try_to_calculate_all_first_send_paths` are inside each other.
    first_send_depth: usize,
}

impl<'a> Simulation<'a> {
    pub(crate) fn new(
        model: &'a ProcessSnapshot,
        settings: SiSiSettings,
        category_labels: HashMap<String, String>,
    ) -> Self {
        Simulation {
            model,
            settings,
            category_labels,
            error_report_run: false,
            findings: OrderedMap::new(),
            section: Section::Construction,
            iterations: 0,
            internal_subjects: OrderedMap::new(),
            interface_subjects: OrderedMap::new(),
            macro_runs: Vec::new(),
            macros: HashMap::new(),
            macros_in_progress: HashSet::new(),
            transmission_times: HashMap::new(),
            runs_by_behavior: HashMap::new(),
            message_categories: OrderedMap::new(),
            nodes: Vec::new(),
            runs: Vec::new(),
            objects: Vec::new(),
            paths: Vec::new(),
            path_steps: 0,
            caller_path_length: 0,
            first_send_depth: 0,
        }
    }

    /// The type IRIs of a snapshot that name element categories (their labels name the categories).
    pub(crate) fn category_types(model: &ProcessSnapshot) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        for e in &model.elements {
            for t in &e.type_iris {
                let local = &t[t.rfind(['#', '/']).map_or(0, |i| i + 1)..];
                if local.find("_Category_").is_some_and(|i| i > 0) && !result.contains(t) {
                    result.push(t.clone());
                }
            }
        }
        result
    }

    // ------------------------------------------------------------------ categories

    /// SiSi's category key of an element, "element type|category name": the ALPS exporter types a categorized element
    /// with a class of the model named <ElementType>_Category_<ID>, labelled with the category's name.
    fn category_key_of(&self, e: ElementSnapshot<'_>) -> String {
        for type_iri in e.type_iris() {
            let local = &type_iri[type_iri.rfind(['#', '/']).map_or(0, |i| i + 1)..];
            if let Some(i) = local.find("_Category_")
                && i > 0
            {
                let name = match self.category_labels.get(type_iri) {
                    Some(label) => label.as_str(),
                    None => &local[i + "_Category_".len()..],
                };
                return format!("{}|{}", &local[..i], java::trim(name));
            }
        }
        String::new()
    }

    fn category_name(key: &str) -> String {
        match key.find('|') {
            Some(i) => key[i + 1..].to_string(),
            None => String::new(),
        }
    }

    /// Category times grouped by category name: total, and do, send and receive states (as SiSi groups them).
    fn group_category_times(by_key: &OrderedMap<String, Distribution>) -> Vec<CategoryTime> {
        let mut groups: OrderedMap<String, [Distribution; 4]> = OrderedMap::new();
        let mut names: HashMap<String, String> = HashMap::new();
        for (key, value) in by_key.entries() {
            Self::add_category_time(&mut groups, &mut names, key, value);
        }
        Self::to_category_times(&groups, &names)
    }

    fn to_category_times(
        groups: &OrderedMap<String, [Distribution; 4]>,
        names: &HashMap<String, String>,
    ) -> Vec<CategoryTime> {
        groups
            .entries()
            .map(|(k, v)| CategoryTime {
                name: names[k].clone(),
                total: v[0].to_stats(),
                do_states: v[1].to_stats(),
                send_states: v[2].to_stats(),
                receive_states: v[3].to_stats(),
            })
            .collect()
    }

    fn add_category_time(
        groups: &mut OrderedMap<String, [Distribution; 4]>,
        names: &mut HashMap<String, String>,
        key: &str,
        time: &Distribution,
    ) {
        let Some(i) = key.find('|') else { return };
        let element_type = &key[..i];
        let name = java::trim(&key[i + 1..]).to_string();
        let group_key = java::lower(&name);
        let g = groups.get_or_add(group_key.clone(), || {
            [
                Distribution::known_zero(),
                Distribution::known_zero(),
                Distribution::known_zero(),
                Distribution::known_zero(),
            ]
        });
        g[0].add(time);
        match element_type {
            "DoState" => g[1].add(time),
            "SendState" => g[2].add(time),
            "ReceiveState" => g[3].add(time),
            _ => {}
        }
        names.entry(group_key).or_insert(name);
    }

    // ------------------------------------------------------------------ the run

    pub(crate) fn run(mut self) -> SimulationResult {
        for m in self.model.message_specifications() {
            self.read_transmission_time(m);
        }
        // create all runs first, so subjects can find the subjects extending them
        let mut runs: Vec<(SubjectSnapshot<'a>, RunId)> = Vec::new();
        for s in self.model.subjects() {
            let name = name_of(Some(*s));
            let behavior = s.base_behavior().or_else(|| s.behaviors().first().copied());
            let is_interface = s.kind() == SubjectKind::Interface || s.kind() == SubjectKind::Group;
            let id = self.runs.len();
            self.runs.push(Run::new(
                name,
                s.iri().to_string(),
                Some(s),
                if is_interface { None } else { behavior },
                is_interface,
            ));
            runs.push((s, id));
        }
        for &(s, run) in &runs {
            if let Some(extended) = s.extended_subject()
                && let Some(&(_, target)) = runs.iter().find(|(x, _)| *x == extended)
            {
                self.runs[target].extending_subjects.push(run);
            }
        }

        let mut order: Vec<RunId> = Vec::new();
        for &(_, run) in &runs {
            if self.runs[run].is_interface {
                self.initialize_interface(run);
                self.register(false, run);
            } else {
                let as_macro = self.runs[run].behavior.and_then(|b| self.macros.get(b.iri()).copied());
                if let Some(as_macro) = as_macro {
                    // the behavior already ran as a called macro: use that run for the subject too
                    self.register(true, as_macro);
                    order.push(as_macro);
                    continue;
                }
                self.initialize_subject(run);
                self.register(true, run);
                order.push(run);
                if let Some(b) = self.runs[run].behavior {
                    self.runs_by_behavior.insert(b.iri().to_string(), run);
                }
            }
        }
        self.section = Section::Additional;
        self.report_guard_behaviors(&order);
        self.reiterate();
        let results: Vec<SubjectResult> = order.iter().map(|&r| self.result(r)).collect();
        let value_stream = self.value_stream_summary(&results);
        let findings: Vec<Finding> = self.findings.values().to_vec();
        let result =
            SimulationResult { subjects: results, findings, value_stream: Some(value_stream), settings: self.settings };
        if log::log_enabled!(target: super::LOG_TARGET, log::Level::Debug) {
            for s in &result.subjects {
                log::debug!(target: super::LOG_TARGET,
                    "SiSi subject {}: path tree of {} nodes, {} deep; active duration {}; end-state chances add up to {}",
                    s.name, s.path_tree_size, s.path_tree_depth, s.active_duration,
                    java::double_to_string(s.sum_of_end_state_chances));
            }
            for f in &result.findings {
                log::debug!(target: super::LOG_TARGET, "SiSi finding {} {}", f.section.constant_name(), f);
            }
        }
        log::debug!(target: super::LOG_TARGET,
            "SiSi worked through the subjects {} time(s) to determine the times", self.iterations);
        result
    }

    fn report_guard_behaviors(&mut self, subjects: &[RunId]) {
        let mut guard_found = false;
        for &s in subjects {
            let Some(subject) = self.runs[s].subject else { continue };
            let name = self.runs[s].name.clone();
            if subject.kind() == SubjectKind::GuardExtension {
                guard_found = true;
                self.finding(
                    s,
                    Severity::Note,
                    None,
                    format!(
                        "Note: {name} is a guard behavior. Its runtime (once it is triggered) is listed separately, \
                         but it is not part of the runtime of the guarded subject."
                    ),
                );
            } else if subject.kind() == SubjectKind::Extension {
                self.finding(
                    s,
                    Severity::Note,
                    None,
                    format!(
                        "Note: {name} is an extension behavior. It is checked from all its entry points (state \
                         extensions with outgoing transitions), but its runtime is not meaningful. For a simulation, \
                         change the base behavior instead."
                    ),
                );
            }
            if subject.kind() == SubjectKind::GuardExtension {
                continue;
            }
            for b in subject.behaviors() {
                // guards of a guard extension are reported there, even if the extended subject lists them too
                if b.kind() != BehaviorKind::Guard || b.subject() != Some(subject) {
                    continue;
                }
                guard_found = true;
                self.finding(
                    s,
                    Severity::Note,
                    None,
                    format!(
                        "Note: {} is a guard behavior of {name}. Its runtime is not part of the runtime of the subject.",
                        name_of(Some(*b))
                    ),
                );
            }
        }
        if guard_found {
            self.report(
                Severity::Warning,
                "",
                "",
                "Warning: the model contains guard behaviors (interrupts at an unknown point in time). SimpleSim does \
                 not consider them in the runtimes - with guards the calculated runtimes are debatable."
                    .to_string(),
            );
        }
    }

    fn register(&mut self, internal: bool, run: RunId) {
        let name = self.runs[run].name.clone();
        let exists = if internal {
            self.internal_subjects.contains_key(&name)
        } else {
            self.interface_subjects.contains_key(&name)
        };
        if exists {
            let iri = self.runs[run].iri.clone();
            self.report(
                Severity::Warning,
                &name,
                &iri,
                format!(
                    "The subject name \"{name}\" seems to exist multiple times within your model.  This does cause \
                     problems for model check and simulation."
                ),
            );
            return;
        }
        if internal {
            self.internal_subjects.set(name, run);
        } else {
            self.interface_subjects.set(name, run);
        }
    }

    fn reiterate(&mut self) {
        let internal: Vec<RunId> =
            self.internal_subjects.values().iter().copied().chain(self.macro_runs.iter().copied()).collect();
        let number_of_subjects = self.internal_subjects.len() + self.interface_subjects.len();
        let mut all_known = false;
        for i in 0..number_of_subjects + 4 {
            self.iterations = i + 1;
            all_known = true;
            for &s in &internal {
                if !self.all_response_paths_known(s) {
                    all_known = false;
                    self.try_to_calculate_all_response_paths(s);
                }
                if !self.all_first_send_paths_known(s) {
                    all_known = false;
                    self.try_to_calculate_all_first_send_paths(s);
                }
                if i == 1
                    && let Some(root) = self.runs[s].root
                {
                    self.set_paths_with_trigger_used_to_unknown(root);
                }
                if !self.all_trigger_paths_known(s) {
                    self.runs[s].runtime_clear = false;
                    all_known = false;
                    self.try_to_calculate_all_trigger_paths(s, &mut None);
                }
                if !self.active_duration_known(s) || !self.runs[s].waiting_until_activation.known {
                    all_known = false;
                    self.try_to_calculate_all_paths(s);
                }
            }
            if all_known {
                break;
            }
        }
        self.error_report_run = true;
        for &s in &internal {
            self.check_all_states_and_transitions_in_a_path(s);
            if !all_known {
                if !self.all_response_paths_known(s) {
                    self.try_to_calculate_all_response_paths(s);
                    if !self.all_first_send_paths_known(s) {
                        all_known = false;
                    }
                }
                if !self.all_first_send_paths_known(s) {
                    all_known = false;
                    self.try_to_calculate_all_first_send_paths(s);
                }
                if !self.all_trigger_paths_known(s) {
                    all_known = false;
                    self.try_to_calculate_all_trigger_paths(s, &mut None);
                }
                if !self.active_duration_known(s) || !self.runs[s].waiting_until_activation.known {
                    all_known = false;
                    self.try_to_calculate_all_paths(s);
                }
                if all_known {
                    break;
                }
            }
        }
        self.section = Section::RuntimeChance;
        for &s in &internal {
            self.calculate_active_duration(s);
        }
        self.error_report_run = false;
    }

    fn read_transmission_time(&mut self, m: MessageSpecificationSnapshot<'a>) {
        let d = data::transmission_duration(&m, self.settings.sigmas_for_min_max);
        let name = name_of(Some(*m));
        match self.transmission_times.get(&name) {
            None => {
                self.transmission_times.insert(name, d.clone());
                let key = self.category_key_of(*m);
                if !key.is_empty() {
                    let category = Self::category_name(&key);
                    let group = self.message_categories.get_or_add(java::lower(&category), || MessageCategory {
                        name: category.clone(),
                        count: 0,
                        time: Distribution::known_zero(),
                    });
                    group.time.add(&d);
                    group.count += 1;
                }
            }
            Some(existing) => {
                if existing.mean != d.mean || existing.sd != d.sd || existing.min != d.min || existing.max != d.max {
                    self.report(
                        Severity::Warning,
                        "",
                        m.iri(),
                        format!(
                            "Warning: the message label > {name} < exists several times with different transmission \
                             times. SimpleSim uses the time of the first one found for all of them. Rename the \
                             messages to distinguish them."
                        ),
                    );
                }
            }
        }
    }

    fn value_stream_summary(&self, results: &[SubjectResult]) -> ValueStreamSummary {
        let (mut mean, mut min, mut max) = (0.0, 0.0, 0.0);
        let (mut conv_in, mut conv_ex, mut info_in, mut info_ex) = (0.0, 0.0, 0.0, 0.0);
        for m in self.model.message_specifications() {
            let d = data::transmission_duration(&m, self.settings.sigmas_for_min_max);
            mean += d.mean;
            min += d.min;
            max += d.max;
            match java::trim(m.value(data::VSM_MESSAGE_TYPE).unwrap_or("")) {
                "Conveyance Time (internal)" => conv_in += d.mean,
                "Conveyance Time (external)" => conv_ex += d.mean,
                "Information Flow (internal)" => info_in += d.mean,
                "Information Flow (external)" => info_ex += d.mean,
                _ => {}
            }
        }
        let mut main = Distribution::known_zero();
        let mut secondary = Distribution::known_zero();
        let mut waiting = Distribution::known_zero();
        let add_sums = |total: &mut Distribution, t: &TimeStats| {
            total.mean += t.mean_nanos() as f64 / NANOS_PER_DAY;
            total.min += t.min_nanos() as f64 / NANOS_PER_DAY;
            total.max += t.max_nanos() as f64 / NANOS_PER_DAY;
        };
        for r in results {
            if !r.simulated {
                continue;
            }
            add_sums(&mut main, &r.vsm_main_processing);
            add_sums(&mut secondary, &r.vsm_secondary_processing);
            add_sums(&mut waiting, &r.vsm_waiting);
        }
        let mut process: OrderedMap<String, [Distribution; 4]> = OrderedMap::new();
        let mut names: HashMap<String, String> = HashMap::new();
        for &run in self.internal_subjects.values() {
            let r = &self.runs[run];
            let Some(root) = r.root else { continue };
            if !r.root_valid {
                continue;
            }
            for (key, value) in self.nodes[root].category_durations.entries() {
                Self::add_category_time(&mut process, &mut names, key, value);
            }
        }
        let process_categories = Self::to_category_times(&process, &names);
        let categories = self
            .message_categories
            .values()
            .iter()
            .map(|g| MessageCategoryTime { name: g.name.clone(), messages: g.count, time: g.time.to_stats() })
            .collect();
        let mut transmission = Distribution::known_zero();
        transmission.mean = mean;
        transmission.min = min;
        transmission.max = max;
        ValueStreamSummary {
            message_transmission: transmission.to_stats(),
            conveyance_internal: TimeStats::nanos(conv_in),
            conveyance_external: TimeStats::nanos(conv_ex),
            information_flow_internal: TimeStats::nanos(info_in),
            information_flow_external: TimeStats::nanos(info_ex),
            main_processing: main.to_stats(),
            secondary_processing: secondary.to_stats(),
            waiting: waiting.to_stats(),
            message_categories: categories,
            process_categories,
        }
    }

    fn transmission_time(&self, message_name: &str) -> Option<Distribution> {
        self.transmission_times.get(message_name).cloned()
    }

    fn subject(&self, name: &str) -> Option<RunId> {
        let key = name.to_string();
        self.internal_subjects.get(&key).or_else(|| self.interface_subjects.get(&key)).copied()
    }

    /// Records a finding in the current section, unless the same finding was recorded before.
    fn report(&mut self, severity: Severity, subject: &str, element_iri: &str, message: String) {
        let key = (severity, subject.to_string(), element_iri.to_string(), message);
        if !self.findings.contains_key(&key) {
            let finding = Finding {
                section: self.section,
                severity,
                subject: key.1.clone(),
                element_iri: key.2.clone(),
                message: key.3.clone(),
            };
            self.findings.set(key, finding);
        }
    }

    /// The run of a macro behavior, set up once; `None` for a macro that (indirectly) calls itself.
    fn macro_of(
        &mut self,
        macro_behavior: SubjectBehaviorSnapshot<'a>,
        caller: RunId,
        calling_state: StateSnapshot<'a>,
        path_length: usize,
    ) -> Option<RunId> {
        if let Some(&done) = self.macros.get(macro_behavior.iri()) {
            return Some(done);
        }
        if let Some(&of_subject) = self.runs_by_behavior.get(macro_behavior.iri())
            && self.runs[of_subject].root.is_some()
        {
            return Some(of_subject);
        }
        if self.macros_in_progress.contains(macro_behavior.iri()) {
            self.finding(
                caller,
                Severity::Warning,
                Some(*calling_state),
                format!(
                    "{} - the macro {} calls itself; its time is not counted again",
                    describe_state(calling_state),
                    macro_behavior.name()
                ),
            );
            return None;
        }
        self.macros_in_progress.insert(macro_behavior.iri().to_string());
        let run = self.runs.len();
        self.runs.push(Run::new(
            name_of(Some(*macro_behavior)),
            macro_behavior.iri().to_string(),
            None,
            Some(macro_behavior),
            false,
        ));
        let outer = std::mem::replace(&mut self.caller_path_length, path_length);
        self.initialize_subject(run);
        self.caller_path_length = outer;
        self.macros_in_progress.remove(macro_behavior.iri());
        self.macros.insert(macro_behavior.iri().to_string(), run);
        self.macro_runs.push(run);
        Some(run)
    }

    // ====================================================================== response paths

    fn new_path(&mut self, path: ResponsePath) -> PathId {
        self.paths.push(path);
        self.paths.len() - 1
    }

    fn path_copy(&mut self, p: PathId) -> PathId {
        let o = &self.paths[p];
        let mut copy = ResponsePath {
            path_duration: o.path_duration.copy(),
            chance: o.chance,
            correspondence_subject: o.correspondence_subject.clone(),
            triggered_subject: o.triggered_subject.clone(),
            inquiry_message: o.inquiry_message.clone(),
            response_message: o.response_message.clone(),
            nodes: o.nodes.clone(),
        };
        copy.path_duration.known = false; // a cloned path is used in a new context and recalculated
        self.new_path(copy)
    }

    /// Whether, before its last node, the path receives from the subject without sending to it afterwards.
    fn path_contains_receive_from(&self, p: PathId, subject: &str) -> bool {
        let nodes = &self.paths[p].nodes;
        let mut result = false;
        for &n in nodes.iter().take(nodes.len().saturating_sub(1)) {
            let node = &self.nodes[n];
            if !result {
                if node.is_receive_path() && subject == node.response_context_subject {
                    result = true;
                }
            } else if node.is_send_path() && subject == node.inquiry_context_subject {
                result = false;
            }
        }
        result
    }

    fn path_contains_send_to(&self, p: PathId, subject: &str) -> bool {
        let nodes = &self.paths[p].nodes;
        nodes.iter().take(nodes.len().saturating_sub(1)).any(|&n| {
            let node = &self.nodes[n];
            node.is_send_path() && subject == node.inquiry_context_subject
        })
    }

    /// Same correspondence, messages, chance and the same states reached by the same transitions.
    fn path_same_as(&self, a: PathId, b: PathId) -> bool {
        let (x, y) = (&self.paths[a], &self.paths[b]);
        if x.correspondence_subject != y.correspondence_subject
            || x.inquiry_message != y.inquiry_message
            || x.response_message != y.response_message
            || x.chance != y.chance
            || x.nodes.len() != y.nodes.len()
        {
            return false;
        }
        x.nodes.iter().all(|&p| {
            let p = &self.nodes[p];
            y.nodes.iter().any(|&o| {
                let o = &self.nodes[o];
                p.state == o.state && p.input == o.input
            })
        })
    }

    /// The product of the chances of all nodes but the last (the start of the path).
    fn path_recalculate_chance(&mut self, p: PathId) {
        let mut chance = 1.0;
        let nodes = &self.paths[p].nodes;
        for &n in nodes.iter().take(nodes.len().saturating_sub(1)) {
            chance *= self.nodes[n].chance;
        }
        self.paths[p].chance = chance;
    }

    fn path_calculate_time_and_chance(&mut self, p: PathId) {
        self.paths[p].path_duration = Distribution::known_zero();
        self.paths[p].chance = 1.0;
        let mut known_before_last = true;
        let nodes = self.paths[p].nodes.clone();
        let last_index = nodes.len().wrapping_sub(1);
        for (i, &n) in nodes.iter().enumerate() {
            let last = i == last_index;
            if !last {
                let node = &self.nodes[n];
                if !node.internal_duration.known && node.is_receive_path() && node.used_trigger_path {
                    self.try_to_determine_duration(n);
                }
                let node = &self.nodes[n];
                let path = &mut self.paths[p];
                path.chance *= node.chance;
                if path.path_duration.known {
                    path.path_duration.known = node.resulting_waiting_time.known;
                }
            } else {
                known_before_last = self.paths[p].path_duration.known;
            }
            let node = &self.nodes[n];
            let path = &mut self.paths[p];
            path.path_duration.add(&node.internal_duration);
            if last && !node.internal_duration.known && !path.correspondence_subject.is_empty() {
                path.path_duration.known = known_before_last;
            }
            let subject_of_receive = if node.is_receive_path() { node.response_context_subject.as_str() } else { "-1" };
            if path.correspondence_subject != subject_of_receive {
                path.path_duration.add(&node.resulting_waiting_time);
                if path.path_duration.known {
                    path.path_duration.known = node.resulting_waiting_time.known;
                }
            }
        }
    }

    // ====================================================================== response objects

    fn new_object(&mut self, object: ResponseObject) -> ObjId {
        self.objects.push(object);
        self.objects.len() - 1
    }

    /// Adds another object in sequence: chances multiply, times add up.
    fn integrate_in_sequence(&mut self, o: ObjId, other: ObjId) {
        if self.objects[o].alternatives.is_some() {
            self.objects[o].sequence_parts.get_or_insert_with(Vec::new).push(other);
            self.recalculate_from_integrated(o);
            return;
        }
        let (duration, chance) = (self.objects[other].average_duration.clone(), self.objects[other].chance);
        self.objects[o].average_duration.add(&duration);
        self.objects[o].chance *= chance;
    }

    /// Adds another object as an alternative: chances add up (at most 100%), times are mixed.
    fn integrate_as_alternative(&mut self, o: ObjId, other: ObjId) {
        self.objects[o].alternatives.get_or_insert_with(Vec::new).push(other);
        self.recalculate_from_integrated(o);
    }

    fn recalculate_from_integrated(&mut self, o: ObjId) {
        let mut total = 0.0;
        let mut weighted_mean = 0.0;
        let mut weighted_second_moment = 0.0;
        let mut weighted_min = 0.0;
        let mut weighted_max = 0.0;
        let mut absolute_min = 0.0;
        let mut absolute_max = 0.0;
        let mut first = true;
        let mut all_known = true;
        if let Some(alternatives) = &self.objects[o].alternatives {
            for &a in alternatives {
                let p = self.objects[a].chance;
                let d = &self.objects[a].average_duration;
                total += p;
                weighted_mean += p * d.mean;
                weighted_second_moment += p * (d.sd * d.sd + d.mean * d.mean);
                weighted_min += p * d.min;
                weighted_max += p * d.max;
                if first {
                    absolute_min = d.min;
                    absolute_max = d.max;
                    first = false;
                } else {
                    absolute_min = java::min(absolute_min, d.min);
                    absolute_max = java::max(absolute_max, d.max);
                }
                if !d.known {
                    all_known = false;
                }
            }
        }
        self.objects[o].uncapped_chance_sum = total;
        let mut result = Distribution::default();
        if total > 0.0 {
            result.mean = weighted_mean / total;
            result.sd = java::max(0.0, weighted_second_moment / total - result.mean * result.mean).sqrt();
            if self.settings.use_absolute_min_max {
                result.min = absolute_min;
                result.max = absolute_max;
            } else {
                result.min = weighted_min / total;
                result.max = weighted_max / total;
            }
        }
        let mut resulting_chance = java::min(1.0, total);
        if let Some(parts) = &self.objects[o].sequence_parts {
            for &s in parts {
                let part = &self.objects[s];
                result.add(&part.average_duration);
                resulting_chance *= part.chance;
                if !part.average_duration.known {
                    all_known = false;
                }
            }
        }
        result.known = all_known;
        self.objects[o].average_duration = result;
        self.objects[o].chance = resulting_chance;
    }

    fn add_path_if_new(&mut self, o: ObjId, path: PathId) {
        let paths = self.objects[o].paths.clone();
        if paths.iter().any(|&p| self.path_same_as(p, path)) {
            return;
        }
        self.objects[o].paths.push(path);
    }

    fn try_to_calculate_chance_and_time(&mut self, o: ObjId) {
        if self.objects[o].paths.is_empty() && self.objects[o].alternatives.is_some() {
            self.recalculate_from_integrated(o);
            return;
        }
        self.objects[o].average_duration = Distribution::known_zero();
        if self.objects[o].paths.is_empty() {
            return;
        }
        let paths = self.objects[o].paths.clone();
        let mut weight_sum = 0.0;
        self.objects[o].chance = 0.0;
        for &p in &paths {
            self.path_recalculate_chance(p);
            weight_sum += self.paths[p].chance;
        }
        let mut first = true;
        let mut min_min = 0.0;
        let mut max_max = 0.0;
        let absolute = self.settings.use_absolute_min_max;
        for &p in &paths {
            if !self.paths[p].path_duration.known {
                self.path_calculate_time_and_chance(p);
            }
            let path = &self.paths[p];
            let object = &mut self.objects[o];
            if object.average_duration.known {
                object.average_duration.known = path.path_duration.known;
            }
            if weight_sum > 0.0 {
                object.average_duration.add_weighted(&path.path_duration, path.chance / weight_sum);
            } else {
                object.average_duration.add_weighted(&path.path_duration, 0.0);
                if self.error_report_run {
                    self.report_zero_chance(o, p);
                }
            }
            let path = &self.paths[p];
            if absolute {
                if first {
                    min_min = path.path_duration.min;
                    max_max = path.path_duration.max;
                    first = false;
                } else {
                    min_min = java::min(min_min, path.path_duration.min);
                    max_max = java::max(max_max, path.path_duration.max);
                }
            }
            let chance = path.chance;
            self.objects[o].chance += chance;
        }
        if absolute {
            self.objects[o].average_duration.min = min_min;
            self.objects[o].average_duration.max = max_max;
        }
    }

    fn report_zero_chance(&mut self, o: ObjId, p: PathId) {
        let path = &self.paths[p];
        let message = match self.objects[o].kind {
            ResponseType::Response => format!(
                "Warning: 0 Chance Paths in Standard ResponseObject conttacting: {} asking for message: {}",
                path.correspondence_subject, path.inquiry_message
            ),
            ResponseType::Trigger => format!(
                "Warning: 0 Chance for path to trigger subject: {}  - with message: {} - Correspondent: {} - Inquirey \
                 Message: {}",
                path.triggered_subject, path.response_message, path.correspondence_subject, path.inquiry_message
            ),
            ResponseType::FirstSend => format!(
                "Warning: 0 Chance for path to first-send trigger subject: {}  - with message: {}",
                path.triggered_subject, path.response_message
            ),
        };
        self.report(Severity::Warning, "", "", message);
    }

    fn refresh_chance_from_paths(&mut self, o: ObjId) {
        if self.objects[o].paths.is_empty() {
            return; // summing objects and interface definitions have no paths
        }
        let paths = self.objects[o].paths.clone();
        let mut total = 0.0;
        for p in paths {
            self.path_recalculate_chance(p);
            total += self.paths[p].chance;
        }
        self.objects[o].chance = total;
    }

    fn set_all_paths_to_unknown_duration(&mut self, o: ObjId) {
        for i in 0..self.objects[o].paths.len() {
            let p = self.objects[o].paths[i];
            self.paths[p].path_duration.known = false;
        }
    }

    // ====================================================================== the path tree: building

    fn new_node(&mut self, mut node: Node<'a>) -> NodeId {
        node.length = node.parent.map_or(self.caller_path_length, |p| self.nodes[p].length) + 1;
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn st(&self, n: NodeId) -> StateSnapshot<'a> {
        self.nodes[n].state.expect("a path tree node with a state")
    }

    fn sigmas(&self) -> f64 {
        self.settings.sigmas_for_min_max
    }

    /// Counts a step of a path, `length` steps from its start.
    fn count_path_step(&mut self, length: usize) -> Result<(), TooManyPaths> {
        if length > MAXIMUM_PATH_LENGTH {
            return Err(TooManyPaths(format!("a path has more than {MAXIMUM_PATH_LENGTH} steps")));
        }
        let limit = self.settings.max_path_steps;
        if self.path_steps >= limit {
            return Err(TooManyPaths(format!("the paths of the model have more than {limit} steps in total")));
        }
        self.path_steps += 1;
        Ok(())
    }

    /// Builds this path and everything after it; false if it leads nowhere.
    fn initialize(&mut self, n: NodeId) -> Result<bool, TooManyPaths> {
        self.count_path_step(self.nodes[n].length)?;
        let state = self.st(n);
        if self.occurrences(n, state) > self.settings.max_recursion_depth {
            // visited too often on this branch without reaching an end: the branch ends here
            let node = &mut self.nodes[n];
            node.cut_off_by_recursion_depth = true;
            node.end_state = false;
            node.internal_duration.known = false;
            self.try_to_determine_duration(n);
            return Ok(true);
        }
        self.nodes[n].end_state = state.is_end_state() || state.kind() == StateKind::Reference;
        let valid = self.create_follow_up_paths(n)?;
        self.nodes[n].internal_duration.known = false;
        self.try_to_determine_duration(n);
        Ok(valid)
    }

    fn occurrences(&self, n: NodeId, s: StateSnapshot<'a>) -> i32 {
        let mut count = 0;
        let mut p = Some(n);
        while let Some(x) = p {
            if self.nodes[x].state == Some(s) {
                count += 1;
            }
            p = self.nodes[x].parent;
        }
        count
    }

    fn create_follow_up_paths(&mut self, n: NodeId) -> Result<bool, TooManyPaths> {
        let run = self.nodes[n].run;
        let state = self.st(n);
        let outgoing = state.outgoing_transitions();
        let mut sum_of_child_chances = 0.0;
        let mut timeout_chance = 0.0;
        let mut duration_timeout: Option<TransitionSnapshot<'a>> = None;
        let mut sum_of_user_cancels = 0.0;
        let mut number_of_user_cancels = 0;
        let mut number_of_standard_choice_paths = 0;
        let receive_state = state.kind() == StateKind::Receive;

        for &t in &outgoing {
            let choice_chance = choice_chance(t);
            sum_of_child_chances += choice_chance;
            if t.kind() == TransitionKind::Time && data::is_duration_timeout(&t) {
                if duration_timeout.is_none() {
                    duration_timeout = Some(t);
                    timeout_chance = if receive_state { 0.0 } else { self.timeout_chance_for_function_state(n, t) };
                    sum_of_child_chances -= choice_chance;
                } else {
                    self.finding(
                        run,
                        Severity::Warning,
                        Some(*state),
                        format!(
                            "{} - Note: for usefull simulation only duration based timeOut Transition possible ",
                            describe_state(state)
                        ),
                    );
                }
            }
            if t.kind() == TransitionKind::UserCancel {
                sum_of_user_cancels += choice_chance;
                number_of_user_cancels += 1;
            }
            if t.kind() != TransitionKind::Receive
                && t.kind() != TransitionKind::Time
                && !(t.kind() == TransitionKind::UserCancel && receive_state)
            {
                number_of_standard_choice_paths += 1;
            }
        }
        if self.nodes[n].end_state && !receive_state {
            sum_of_child_chances += self.end_stay_chance(n);
        }

        let mut equal_split_reported = false;
        let mut do_transition_labels: HashSet<String> = HashSet::new();
        let mut received_from: HashMap<String, HashSet<String>> = HashMap::new();
        for &t in &outgoing {
            let Some(mut target) = t.target() else {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*t),
                    format!("transition: {} has no target state", describe_transition(t)),
                );
                continue;
            };
            // choice segments: their paths run one after the other, then the segment's follow-up state
            let surrounding_path = choice_path_of(state);
            if let Some(surrounding) = surrounding_path
                && target.kind() != StateKind::ChoiceSegmentPath
                && Some(surrounding) != choice_path_of(target)
            {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*state),
                    format!(
                        "Error in State: {} - State is in choice segement path, but target state {} is not in the \
                         same choice segment path. This is not allowed!",
                        state.name(),
                        target.name()
                    ),
                );
            }
            if target.kind() == StateKind::ChoiceSegment {
                let paths = choice_paths(target);
                let initial = match paths.first() {
                    Some(&first_path) => self.initial_state_of_path(n, first_path),
                    None => None,
                };
                match initial {
                    Some(i) => target = i,
                    None => {
                        self.finding(
                            run,
                            Severity::Warning,
                            Some(*state),
                            format!(
                                "{}. Warning! Found a choice segement but could not find any initial states in any \
                                 choice segement path",
                                describe_state(state)
                            ),
                        );
                        return Ok(false);
                    }
                }
            } else if target.kind() == StateKind::ChoiceSegmentPath {
                let next = next_choice_path(target);
                let resolved = match next {
                    None => self.follow_up_state_of_choice_segment(n, target),
                    Some(next) => self.initial_state_of_path(n, next),
                };
                match resolved {
                    Some(r) => target = r,
                    None => {
                        if self.first_visit(run, *t) {
                            self.finding(
                                run,
                                Severity::Error,
                                Some(*t),
                                format!("transition: {} has no valid target", describe_transition(t)),
                            );
                        }
                        continue;
                    }
                }
            }
            let choice_chance = choice_chance(t);
            let mut new_chance = 0.0;
            if t.kind() == TransitionKind::Receive {
                if (0.0..=1.0).contains(&sum_of_user_cancels) {
                    new_chance = (1.0 - timeout_chance) - sum_of_user_cancels;
                }
            } else if t.kind() == TransitionKind::UserCancel && receive_state {
                if (0.0..=1.0).contains(&choice_chance) {
                    new_chance = choice_chance;
                }
            } else if t.kind() == TransitionKind::Time {
                new_chance = if timeout_chance > 0.0 { timeout_chance } else { 0.0 };
            } else if sum_of_child_chances > 0.0 {
                new_chance = (choice_chance / sum_of_child_chances) * (1.0 - timeout_chance);
            } else {
                if number_of_standard_choice_paths > 0 {
                    new_chance = (1.0 / f64::from(number_of_standard_choice_paths)) * (1.0 - timeout_chance);
                }
                if !equal_split_reported {
                    self.finding(
                        run,
                        Severity::Warning,
                        Some(*state),
                        format!(
                            "{}. Warning! The choice chances of the outgoing transitions sum up to 0 or less. The \
                             chances are split equally.",
                            describe_state(state)
                        ),
                    );
                    equal_split_reported = true;
                }
            }

            let mut child = Node::new(run, Some(n), Some(target), Some(t), new_chance);
            child.check_only = self.nodes[n].check_only;
            let mut receiver = String::new();
            let mut sent_message = String::new();
            if t.kind() == TransitionKind::Receive {
                child.response_context_subject = name_of(t.partner().map(|p| *p));
                child.response_context_message = name_of(t.message_type().map(|m| *m));
                child.input_receive_timeout_chance = timeout_chance;
                if number_of_user_cancels > 0 {
                    if (0.0..=1.0).contains(&sum_of_user_cancels) {
                        child.input_receive_user_cancel_chance = sum_of_user_cancels;
                    } else {
                        self.finding(
                            run,
                            Severity::Warning,
                            Some(*state),
                            format!(
                                "{}. Warning! The User Cancel Transition Chances add up to more than 100% and cancel \
                                 any chances of receive.",
                                describe_state(state)
                            ),
                        );
                    }
                }
                let message = child.response_context_message.clone();
                self.runs[run].messages_received_in_sbd.add(&message);
            }
            if t.kind() == TransitionKind::Send {
                receiver = name_of(t.partner().map(|p| *p));
                sent_message = name_of(t.message_type().map(|m| *m));
                child.inquiry_context_subject = receiver.clone();
                child.inquiry_context_message = sent_message.clone();
                self.runs[run].messages_sent_in_sbd.add(&sent_message);
            }

            let child = self.new_node(child);
            let valid = self.initialize(child)?;
            if valid {
                self.nodes[n].children.set(t.iri().to_string(), child);
            }

            // register response, first-send and trigger paths (not for a branch cut off by the recursion depth)
            if valid
                && !self.nodes[child].cut_off_by_recursion_depth
                && !self.nodes[n].check_only
                && t.kind() == TransitionKind::Send
            {
                if self.is_in_a_direct_response_context_from(n, &receiver) {
                    self.backtrace_and_register_response_time(n, None, &receiver, &sent_message);
                } else {
                    self.backtrace_and_register_first_send_and_trigger_path(n, None, &receiver, &sent_message);
                    // several answers to one request: registered as a further answer to the last message received
                    if self.is_in_a_multi_response_context_for_subject(n, &receiver) {
                        self.backtrace_and_register_response_time(n, None, &receiver, &sent_message);
                    }
                }
            }

            if self.first_visit(run, *t) {
                self.check_transition(n, t, &mut do_transition_labels, &mut received_from);
            }
        }

        if self.nodes[n].end_state {
            let new_chance = if receive_state {
                1.0 - sum_of_child_chances
            } else {
                let stay = self.end_stay_chance(n);
                if stay == 0.0 { 0.0 } else { stay / sum_of_child_chances }
            };
            let mut terminal = Node::new(run, Some(n), None, None, new_chance);
            terminal.terminal = true;
            terminal.overall = Distribution::known_zero();
            terminal.overall_waiting = Distribution::known_zero();
            terminal.vsm_main = Distribution::known_zero();
            terminal.vsm_secondary = Distribution::known_zero();
            terminal.vsm_waiting = Distribution::known_zero();
            let terminal = self.new_node(terminal);
            self.nodes[n].children.set(state.iri().to_string(), terminal);
        }

        self.check_state(n, outgoing.len());
        if !self.nodes[n].children.is_empty() {
            self.runs[run].states_in_tree.add(state.iri());
        }
        Ok(!self.nodes[n].children.is_empty())
    }

    // ------------------------------------------------------------------ choice segments

    fn initial_state_of_path(&mut self, n: NodeId, path: StateSnapshot<'a>) -> Option<StateSnapshot<'a>> {
        let initial = path.initial_inner_state().or_else(|| path.inner_states().first().copied());
        if initial.is_none() {
            let run = self.nodes[n].run;
            self.finding(
                run,
                Severity::Warning,
                Some(*path),
                format!(
                    "Could not find an Initial State in choice segement path: {}. Please make sure that the initial \
                     Transition is connected",
                    path.name()
                ),
            );
        }
        initial
    }

    fn follow_up_state_of_choice_segment(
        &mut self,
        n: NodeId,
        path_or_segment: StateSnapshot<'a>,
    ) -> Option<StateSnapshot<'a>> {
        let run = self.nodes[n].run;
        let mut segment = path_or_segment;
        if path_or_segment.kind() == StateKind::ChoiceSegmentPath {
            segment = path_or_segment.containing_state().unwrap_or(path_or_segment);
        }
        let mut result = None;
        let mut found = false;
        for t in segment.outgoing_transitions() {
            if t.kind() != TransitionKind::Do {
                continue;
            }
            if found {
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*segment),
                    format!(
                        "Warning: Found more than one outgoing Do Transition after Choice Segement: {}",
                        segment.name()
                    ),
                );
            }
            result = t.target();
            found = result.is_some();
            self.first_visit(run, *t);
        }
        if result.is_none() {
            self.finding(
                run,
                Severity::Error,
                Some(*segment),
                format!(
                    "Could not find a follow up state after Choice Segement {}. Please make sure that at least one Do \
                     transistion leads from the choice segment to another state",
                    segment.name()
                ),
            );
        } else {
            self.runs[run].states_in_tree.add(segment.iri());
        }
        result
    }

    fn is_in_optional_choice_segment_path(&self, n: NodeId) -> bool {
        let Some(path) = choice_path_of(self.st(n)) else { return false };
        path.value(data::OPTIONAL_TO_START).is_some_and(|v| java::lower(v) == "true")
    }

    fn end_stay_chance(&self, n: NodeId) -> f64 {
        data::chance(&self.st(n), data::END_STAY_CHANCE).unwrap_or(1.0)
    }

    fn check_transition(
        &mut self,
        n: NodeId,
        t: TransitionSnapshot<'a>,
        do_transition_labels: &mut HashSet<String>,
        received_from: &mut HashMap<String, HashSet<String>>,
    ) {
        let run = self.nodes[n].run;
        let state = self.st(n);
        let k = t.kind();
        let invalid = match state.kind() {
            StateKind::Send => k == TransitionKind::Receive || k == TransitionKind::Do,
            StateKind::Receive => k == TransitionKind::Send || k == TransitionKind::Do,
            StateKind::Do => k == TransitionKind::Receive || k == TransitionKind::Send,
            _ => false,
        };
        if invalid {
            self.finding(
                run,
                Severity::Error,
                Some(*t),
                format!("{} has invalid outgoing Transition: {}", describe_state(state), describe_transition(t)),
            );
        }
        if k == TransitionKind::Do && state.kind() == StateKind::Do {
            let label = t.label().unwrap_or("").to_string();
            if do_transition_labels.contains(&label) {
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*state),
                    format!(
                        "Do-State: {} - multiple outgoing Do-Transitions with the same label found ({label})",
                        describe_state(state)
                    ),
                );
            }
            do_transition_labels.insert(label);
        }
        if k == TransitionKind::Send {
            if t.partner().is_none() {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*t),
                    format!("transition: {} - Missing receiving subject", describe_transition(t)),
                );
            }
            if t.message_type().is_none() {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*t),
                    format!("transition: {} - Missing send message", describe_transition(t)),
                );
            }
        }
        if k == TransitionKind::Receive {
            if t.partner().is_none() {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*t),
                    format!("transition: {} - Missing sending subject", describe_transition(t)),
                );
            }
            if t.message_type().is_none() {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*t),
                    format!("transition: {} - Missing received message", describe_transition(t)),
                );
            } else if t.partner().is_some() {
                let sender = name_of(t.partner().map(|p| *p));
                let message = name_of(t.message_type().map(|m| *m));
                let seen = received_from.entry(sender.clone()).or_default();
                let duplicate = seen.contains(&message);
                seen.insert(message.clone());
                if duplicate {
                    self.finding(
                        run,
                        Severity::Error,
                        Some(*state),
                        format!(
                            "receivestate: {}  - two outgoing transitions with the same receiver/message combination \
                             found({sender}/{message})",
                            describe_state(state)
                        ),
                    );
                }
            }
        }
    }

    fn check_state(&mut self, n: NodeId, number_of_outgoing: usize) {
        let run = self.nodes[n].run;
        let state = self.st(n);
        if state.kind() == StateKind::Send {
            let outgoing = state.outgoing_transitions();
            let sends = outgoing.iter().filter(|t| t.kind() == TransitionKind::Send).count();
            if sends > 1 {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*state),
                    format!("{} - send states must have only one outgoing send transition!", describe_state(state)),
                );
            }
            if sends == 0 {
                self.finding(
                    run,
                    Severity::Error,
                    Some(*state),
                    format!(
                        "{} - send states must have at least one out-going send transition.",
                        describe_state(state)
                    ),
                );
            }
            let failed = outgoing.iter().filter(|t| t.kind() == TransitionKind::SendingFailed).count();
            if failed > 1 {
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*state),
                    format!(
                        "{} - send states should have only one outgoing sending failed transition!",
                        describe_state(state)
                    ),
                );
            }
        }
        if state.kind() == StateKind::Receive && number_of_outgoing == 0 {
            self.finding(
                run,
                Severity::Error,
                Some(*state),
                format!(
                    "{} - receive states must have at least one out-going receive transition.",
                    describe_state(state)
                ),
            );
        }
    }

    // ------------------------------------------------------------------ timeouts

    fn timeout_chance_for_function_state(&mut self, n: NodeId, timeout: TransitionSnapshot<'a>) -> f64 {
        let run = self.nodes[n].run;
        let state = self.st(n);
        let d = data::state_duration(&state, self.sigmas());
        let timeout_time = data::timeout(&timeout);
        if d.max < timeout_time {
            if d.mean > 0.0 {
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*state),
                    format!(
                        "Warning! State: {}.  With current Settings Max time Value < timeOutValue! time-out branch will \
                         not be counted",
                        describe_state(state)
                    ),
                );
            }
            return 0.0;
        }
        let mut sigma = d.sd;
        if sigma <= 0.0 {
            sigma = (d.max - d.mean) / self.sigmas();
        }
        if timeout_time == 0.0 {
            self.finding(
                run,
                Severity::Warning,
                Some(*timeout),
                format!("Found Time Transition with 0 Time in State: {}", describe_state(state)),
            );
        }
        if sigma > 0.0 {
            return normal_upper_tail_chance((timeout_time - d.mean) / sigma);
        }
        if d.mean > timeout_time { 1.0 } else { 0.0 }
    }

    fn chance_of_exceeding(&self, duration: &Distribution, time: f64) -> f64 {
        let mut result = 0.0;
        let mut sigma = duration.sd;
        let sigmas = self.sigmas();
        if sigma <= 0.0 && sigmas > 0.0 {
            if duration.max > duration.mean {
                sigma = (duration.max - duration.mean) / sigmas;
            } else if duration.min < duration.mean {
                sigma = (duration.mean - duration.min) / sigmas;
            }
        }
        if sigma > 0.0 {
            result = normal_upper_tail_chance((time - duration.mean) / sigma);
        } else if duration.mean > time {
            result = 1.0;
        }
        if duration.mean <= duration.max && duration.max <= time {
            result = 0.0;
        }
        if duration.min <= duration.mean && duration.min > time {
            result = 1.0;
        }
        result
    }

    fn is_timeout_path_of_receive_state(&self, n: NodeId) -> bool {
        let node = &self.nodes[n];
        let Some(parent) = node.parent else { return false };
        let parent = &self.nodes[parent];
        parent.parent.is_some()
            && parent.state.is_some_and(|s| s.kind() == StateKind::Receive)
            && node.input.is_some_and(|t| data::is_duration_timeout(&t))
    }

    // ------------------------------------------------------------------ the tree's times and chances

    fn refresh_original_receive_chance(&mut self, n: NodeId) {
        let Some(response) = self.nodes[n].receive_response_object else { return };
        self.refresh_chance_from_paths(response);
        self.nodes[n].original_receive_chance = self.objects[response].chance;
        if self.nodes[n].receive_uses_first_send
            && let Some(correspondence) = self.nodes[n].receive_correspondence
        {
            let name = self.runs[self.nodes[n].run].name.clone();
            let factor = self.activation_chance_seen_from(correspondence, &name, &mut Vec::new(), true);
            self.nodes[n].original_receive_chance *= factor;
        }
    }

    fn try_to_determine_tree_duration(&mut self, n: NodeId) {
        let mut sum_of_receive_chances = 0.0;
        let mut receive_timeout_chance = 0.0;
        let mut receive_user_cancel_chance = 0.0;
        let mut has_receive_child = false;
        let mut terminal_child = None;
        let mut timeout_child = None;
        let children: Vec<NodeId> = self.nodes[n].children.values().to_vec();
        for &c in &children {
            if !self.nodes[c].overall.known {
                self.try_to_determine_tree_duration(c);
            }
            if self.nodes[c].is_receive_path() {
                self.refresh_original_receive_chance(c);
                let child = &self.nodes[c];
                sum_of_receive_chances += child.original_receive_chance;
                receive_timeout_chance = child.input_receive_timeout_chance;
                receive_user_cancel_chance = child.input_receive_user_cancel_chance;
                has_receive_child = true;
            }
            let child = &self.nodes[c];
            if child.terminal {
                terminal_child = Some(c);
            }
            if timeout_child.is_none() && child.input.is_some_and(|t| data::is_duration_timeout(&t)) {
                timeout_child = Some(c);
            }
        }
        let use_receive_timeout = has_receive_child && timeout_child.is_some() && self.nodes[n].parent.is_some();
        let mut receive_timeout_time = 0.0;
        if use_receive_timeout && let Some(tc) = timeout_child {
            receive_timeout_chance = 0.0;
            receive_timeout_time = self.nodes[tc].input.map_or(0.0, |t| data::timeout(&t));
        }
        let mut remaining = (1.0 - receive_timeout_chance) - receive_user_cancel_chance;
        if remaining < 0.0 {
            remaining = 0.0;
            if self.error_report_run {
                let run = self.nodes[n].run;
                let state = self.st(n);
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*state),
                    format!(
                        "Warning: timeout and user cancel chances of state {} add up to more than 100%",
                        state.name()
                    ),
                );
            }
        }
        let mut sum_in_time = 0.0;
        for &c in &children {
            if !self.nodes[c].is_receive_path() {
                continue;
            }
            if sum_of_receive_chances > 0.0 {
                let original = self.nodes[c].original_receive_chance;
                self.nodes[c].chance = if terminal_child.is_none() || sum_of_receive_chances > 1.0 {
                    (original / sum_of_receive_chances) * remaining
                } else {
                    original * remaining
                };
            } else {
                self.nodes[c].chance = 0.0;
                if self.error_report_run {
                    let run = self.nodes[n].run;
                    let state = self.st(n);
                    let label = state.label().unwrap_or(state.name());
                    self.finding(
                        run,
                        Severity::Warning,
                        Some(*state),
                        format!("Warning: 0% chance for receiving after state: {label}({})", state.name()),
                    );
                }
            }
            if use_receive_timeout {
                let exceeding = self.chance_of_exceeding(&self.nodes[c].resulting_waiting_time, receive_timeout_time);
                self.nodes[c].chance *= 1.0 - exceeding;
                sum_in_time += self.nodes[c].chance;
            }
        }
        if let Some(tc) = terminal_child
            && has_receive_child
        {
            self.nodes[tc].chance =
                if sum_of_receive_chances < 1.0 { (1.0 - sum_of_receive_chances) * remaining } else { 0.0 };
        }
        if use_receive_timeout {
            if let Some(tc) = terminal_child {
                self.nodes[tc].chance = 0.0;
            }
            if let Some(tc) = timeout_child {
                self.nodes[tc].chance = java::max(0.0, remaining - sum_in_time);
            }
        }

        let run = self.nodes[n].run;
        if self.nodes[n].parent.is_none() && !self.runs[run].waiting_until_activation.known {
            self.determine_waiting_until_activation(n);
        }
        self.try_to_determine_duration(n);
    }

    /// For the root: how long the subject waits for the message that starts it (a first send of another subject).
    fn determine_waiting_until_activation(&mut self, n: NodeId) {
        let run = self.nodes[n].run;
        let state = self.st(n);
        if state.kind() != StateKind::Receive {
            self.runs[run].waiting_until_activation.known = true;
            return;
        }
        self.runs[run].waiting_until_activation.known = true;
        if self.nodes[n].children.is_empty() {
            return;
        }
        let absolute = self.settings.use_absolute_min_max;
        let run_name = self.runs[run].name.clone();
        let r = &mut self.runs[run];
        r.previous_sum_of_incoming_first_send_chances = r.sum_of_incoming_first_send_chances;
        r.sum_of_incoming_first_send_chances = 0.0;
        let children: Vec<NodeId> = self.nodes[n].children.values().to_vec();
        for &c in &children {
            if self.nodes[c].input_receive_correspondence.is_none() && self.nodes[c].is_receive_path() {
                let found = self.subject(&self.nodes[c].response_context_subject);
                self.nodes[c].input_receive_correspondence = found;
            }
            if self.nodes[c].input_receive_correspondence.is_some() {
                let factor = self.activation_factor(n, c);
                self.runs[run].sum_of_incoming_first_send_chances += factor;
            }
        }
        if self.runs[run].sum_of_incoming_first_send_chances
            != self.runs[run].previous_sum_of_incoming_first_send_chances
        {
            self.invalidate_subjects_activated_by_me(n);
        }
        let mut new_set = false;
        let mut first = true;
        let mut min_min = 0.0;
        let mut max_max = 0.0;
        for &c in &children {
            let Some(correspondence) = self.nodes[c].input_receive_correspondence else { continue };
            let message = self.nodes[c].response_context_message.clone();
            let first_send = self.first_send_object(correspondence, &run_name, &message);
            if !new_set {
                let r = &mut self.runs[run];
                r.waiting_until_activation_previous = Some(r.waiting_until_activation.clone());
                r.waiting_until_activation = Distribution::known_zero();
                new_set = true;
            }
            if let Some(first_send) = first_send {
                let factor = self.activation_factor(n, c);
                let sum = self.runs[run].sum_of_incoming_first_send_chances;
                self.nodes[c].chance = if sum == 0.0 { 1.0 } else { factor / sum };
                let mut d = self.objects[first_send].average_duration.copy();
                if let Some(transmission) = self.transmission_time(&message) {
                    d.add(&transmission);
                }
                let chance = self.nodes[c].chance;
                self.runs[run].waiting_until_activation.add_alternative(&d, chance);
                if absolute {
                    if first {
                        min_min = d.min;
                        max_max = d.max;
                        first = false;
                    } else {
                        min_min = java::min(min_min, d.min);
                        max_max = java::max(max_max, d.max);
                    }
                }
            } else {
                self.runs[run].waiting_until_activation.known = false;
                if self.error_report_run {
                    if message.is_empty() {
                        self.finding(
                            run,
                            Severity::Error,
                            Some(*state),
                            format!("initial receive state: {} - Missing receive Message Name.", state.name()),
                        );
                    } else {
                        let subject = self.nodes[c].response_context_subject.clone();
                        self.finding(
                            run,
                            Severity::Warning,
                            Some(*state),
                            format!(
                                "initial receive state: {} - could not get a first send time from: {subject} asking \
                                 for message: {message} (May not be send?)",
                                state.name()
                            ),
                        );
                    }
                }
            }
        }
        if absolute {
            self.runs[run].waiting_until_activation.min = min_min;
            self.runs[run].waiting_until_activation.max = max_max;
        }
        let r = &self.runs[run];
        let changed = r
            .waiting_until_activation_previous
            .as_ref()
            .is_none_or(|previous| r.waiting_until_activation.mean != previous.mean);
        if changed {
            self.invalidate_subjects_activated_by_me(n);
        }
        let known = self.activation_known_for_all_receive_paths(n);
        self.runs[run].waiting_until_activation.known = known;
    }

    fn activation_known_for_all_receive_paths(&mut self, n: NodeId) -> bool {
        let mut found = false;
        let run_name = self.runs[self.nodes[n].run].name.clone();
        let children: Vec<NodeId> = self.nodes[n].children.values().to_vec();
        for c in children {
            if !self.nodes[c].is_receive_path() {
                continue;
            }
            found = true;
            let Some(correspondence) = self.nodes[c].input_receive_correspondence else { return false };
            let message = self.nodes[c].response_context_message.clone();
            let Some(first_send) = self.first_send_object(correspondence, &run_name, &message) else { return false };
            if !(self.runs[correspondence].waiting_until_activation.known
                && self.objects[first_send].average_duration.known)
            {
                return false;
            }
        }
        found
    }

    fn activation_factor(&mut self, n: NodeId, c: NodeId) -> f64 {
        let run = self.nodes[n].run;
        let run_name = self.runs[run].name.clone();
        let Some(correspondence) = self.nodes[c].input_receive_correspondence else { return 0.0 };
        let message = self.nodes[c].response_context_message.clone();
        let Some(first_send) = self.first_send_object(correspondence, &run_name, &message) else { return 0.0 };
        if self.is_activated_by(correspondence, &run_name, &mut Vec::new(), true) {
            if self.error_report_run {
                let state = self.st(n);
                let other = self.runs[correspondence].name.clone();
                self.finding(
                    run,
                    Severity::Note,
                    Some(*state),
                    format!(
                        "Note: this subject and {other} are (possibly indirectly) initializing each other. This may be \
                         okay, but could also be an untraceable error and it makes tracing activation chances \
                         difficult."
                    ),
                );
            }
            return self.sum_of_incoming_first_send_chances_without_influence_from(
                correspondence,
                &run_name,
                &mut Vec::new(),
                true,
            );
        }
        self.objects[first_send].chance * self.runs[correspondence].sum_of_incoming_first_send_chances
    }

    fn invalidate_subjects_activated_by_me(&mut self, n: NodeId) {
        let run = self.nodes[n].run;
        let run_name = self.runs[run].name.clone();
        let names: Vec<String> = self.runs[run].first_send_paths.keys().to_vec();
        for subject_name in names {
            let Some(other) = self.subject(&subject_name) else { continue };
            if self.is_activated_by(other, &run_name, &mut Vec::new(), true) {
                self.runs[other].waiting_until_activation.known = false;
                if let Some(root) = self.runs[other].root {
                    self.nodes[root].overall.known = false;
                }
            }
        }
    }

    // ------------------------------------------------------------------ the state's times

    fn try_to_determine_duration(&mut self, n: NodeId) {
        if self.nodes[n].overall.known {
            return;
        }
        let run = self.nodes[n].run;
        let state = self.st(n);
        if !self.nodes[n].internal_duration.known {
            let mut internal = data::state_duration(&state, self.sigmas());
            internal.known = true;
            let category_key = self.category_key_of(*state);
            let node = &mut self.nodes[n];
            node.internal_duration = internal;
            node.internal_cost = data::cost_per_execution(&state);
            node.vsm_type = data::time_category(&state);
            node.category_key = category_key;
            if let Some(macro_behavior) = state.macro_behavior() {
                self.nodes[n].macro_called = true;
                let macro_run = self.macro_of(macro_behavior, run, state, self.nodes[n].length);
                self.nodes[n].macro_run = macro_run;
                if let Some(macro_run) = macro_run {
                    match self.runs[macro_run].root {
                        Some(root) => {
                            let overall = self.nodes[root].overall.clone();
                            let node = &mut self.nodes[n];
                            node.internal_duration.add(&overall);
                            node.internal_duration.known = overall.known;
                        }
                        None => self.nodes[n].internal_duration.known = false,
                    }
                }
            } else if state.kind() == StateKind::Macro && !self.nodes[n].macro_called {
                self.finding(
                    run,
                    Severity::Note,
                    Some(*state),
                    format!(
                        "Note: No corresponding Macro Behavior could be found in this model for call in state: {} - \
                         this is normal for simple model check.",
                        describe_state(state)
                    ),
                );
                self.nodes[n].macro_called = true;
            }
            // an optional choice segment path may be skipped: mean and max stay, the minimum is 0
            if self.is_in_optional_choice_segment_path(n) {
                self.nodes[n].internal_duration.min = 0.0;
            }
        }

        if self.nodes[n].is_receive_path() {
            if !self.nodes[n].resulting_waiting_time.known {
                self.determine_waiting_for_message(n);
            }
        } else {
            if self.is_timeout_path_of_receive_state(n) {
                let timeout = self.nodes[n].input.map_or(0.0, |t| data::timeout(&t));
                self.nodes[n].resulting_waiting_time = Distribution::exactly(timeout);
            }
            self.nodes[n].resulting_waiting_time.known = true;
        }
        self.get_duration_including_subtrees(n);
    }

    /// The waiting time after a receive transition: from the sender's response, trigger or first-send paths.
    fn determine_waiting_for_message(&mut self, n: NodeId) {
        let run = self.nodes[n].run;
        let run_name = self.runs[run].name.clone();
        let subject_name = self.nodes[n].response_context_subject.clone();
        let received_message = self.nodes[n].response_context_message.clone();
        let correspondence = self.subject(&subject_name);
        let mut last_message_sent = self.determine_last_message_sent_to(n, &subject_name);
        let input = self.nodes[n].input;
        let parent = self.nodes[n].parent.expect("a receive path has a parent");
        let Some(correspondence) = correspondence else {
            if self.nodes[parent].parent.is_some() {
                self.nodes[n].resulting_waiting_time.known = false;
                if self.error_report_run
                    && let Some(input) = input
                {
                    self.finding(
                        run,
                        Severity::Warning,
                        Some(*input),
                        format!(
                            "receive transition: {} - could not find a corresponiding Subject: {subject_name}",
                            input.name()
                        ),
                    );
                }
            }
            return;
        };
        let mut response = self.response_object_for(correspondence, &run_name, &last_message_sent, &received_message);
        let mut i = 1;
        while response.is_none() && i <= MAXIMUM_RESPONSE_CONTEXT_SKIPS {
            last_message_sent = self.determine_previous_to_last_message_sent_to(n, &subject_name, i, 0);
            response = self.response_object_for(correspondence, &run_name, &last_message_sent, &received_message);
            i += 1;
        }
        self.nodes[n].used_trigger_path = false;
        if response.is_none() && self.should_use_trigger_search(n) {
            response = self.find_trigger_send_object(correspondence, &run_name, &run_name, &received_message, None);
            if let Some(r) = response {
                self.nodes[n].used_trigger_path = true;
                self.runs[run].using_trigger = true;
                let d = &mut self.objects[r].average_duration;
                if d.known && d.mean < d.min {
                    d.known = false;
                }
            }
        }
        let mut used_first_send = false;
        if response.is_none() {
            response = self.first_send_object(correspondence, &run_name, &received_message);
            used_first_send = response.is_some();
        }
        if let Some(response) = response {
            self.nodes[n].original_receive_chance = self.objects[response].chance;
            self.nodes[n].receive_response_object = Some(response);
            self.nodes[n].receive_uses_first_send = used_first_send;
            self.nodes[n].receive_correspondence = Some(correspondence);
            if used_first_send {
                let factor = self.activation_chance_seen_from(correspondence, &run_name, &mut Vec::new(), true);
                self.nodes[n].original_receive_chance *= factor;
            }
            let inquiry = self.transmission_time(&last_message_sent);
            let incoming = self.transmission_time(&received_message);
            let mut from_send_to_reply = Distribution::default();
            from_send_to_reply.add(&inquiry.unwrap_or_default());
            from_send_to_reply.add(&self.objects[response].average_duration.clone());
            from_send_to_reply.add(&incoming.unwrap_or_default());
            let used_trigger = self.nodes[n].used_trigger_path;
            let own_time = self.determine_time_to_get_here(parent, correspondence, &last_message_sent, used_trigger, 0);
            let mut waiting = from_send_to_reply.minus(&own_time);
            waiting.known = self.objects[response].average_duration.known && own_time.known;
            self.nodes[n].resulting_waiting_time = waiting;
        } else {
            self.nodes[n].resulting_waiting_time.known = false;
            if self.error_report_run
                && let Some(input) = input
            {
                let parent_state = self.nodes[parent].state;
                if received_message.is_empty() {
                    self.finding(
                        run,
                        Severity::Error,
                        Some(*input),
                        format!("receive transition: {} - Missing Message Name.", input.name()),
                    );
                } else if parent_state != self.runs[run].start_state
                    && !parent_state.is_some_and(is_guard_receive_state)
                {
                    if last_message_sent.is_empty() {
                        last_message_sent = self.determine_last_message_sent_to(n, &subject_name);
                    }
                    self.finding(
                        run,
                        Severity::Warning,
                        Some(*input),
                        format!(
                            "receive transition: {} - could not get a response from: {subject_name} asking for \
                             message: {received_message} - in response to message: {last_message_sent}",
                            input.name()
                        ),
                    );
                }
            }
        }
    }

    fn should_use_trigger_search(&self, n: NodeId) -> bool {
        let mut p = Some(n);
        while let Some(x) = p {
            if self.nodes[x].state.is_some_and(|s| s.kind() == StateKind::Send) {
                return true;
            }
            p = self.nodes[x].parent;
        }
        false
    }

    fn determine_time_to_get_here(
        &self,
        n: NodeId,
        correspondence: RunId,
        last_message_sent: &str,
        consider_trigger: bool,
        depth: i32,
    ) -> Distribution {
        // iterative walk up the tree (the Java and Python ports recurse to the parent): each node adds its own part,
        // then what the nodes before it add
        let correspondence_name = &self.runs[correspondence].name;
        let mut parts: Vec<Distribution> = Vec::new();
        let mut node = n;
        let mut node_depth = depth;
        loop {
            let x = &self.nodes[node];
            let mut result = Distribution::default();
            result.add(&x.internal_duration);
            result.known = x.internal_duration.known;
            let mut next = None;
            if consider_trigger {
                parts.push(result);
                // with a trigger path only the time since the previous send counts (as in SiSi, not added up)
                if x.parent.is_some() && !x.is_send_path() {
                    next = x.parent;
                }
                match next {
                    None => break,
                    Some(p) => {
                        node = p;
                        node_depth += 1;
                        continue;
                    }
                }
            }
            if !(&x.inquiry_context_subject == correspondence_name && x.inquiry_context_message == last_message_sent) {
                if x.is_receive_path() && &x.response_context_subject == correspondence_name {
                    result.add(&x.resulting_waiting_time);
                    if result.known {
                        result.known = x.resulting_waiting_time.known;
                    }
                }
                if x.parent.is_some() {
                    next = x.parent;
                } else if node_depth > 0 && last_message_sent.is_empty() {
                    let waiting = &self.runs[x.run].waiting_until_activation;
                    result.add(waiting);
                    if result.known {
                        result.known = waiting.known;
                    }
                }
            }
            parts.push(result);
            match next {
                None => break,
                Some(p) => {
                    node = p;
                    node_depth += 1;
                }
            }
        }
        if consider_trigger {
            return parts.swap_remove(0);
        }
        // add up from the oldest node to this one, as the recursion does on its way back
        let mut before: Option<Distribution> = None;
        while let Some(mut result) = parts.pop() {
            if let Some(b) = &before {
                result.add(b);
                if result.known {
                    result.known = b.known;
                }
            }
            before = Some(result);
        }
        before.unwrap_or_default()
    }

    fn determine_last_message_sent_to(&self, n: NodeId, subject_name: &str) -> String {
        let mut p = Some(n);
        while let Some(x) = p {
            if self.nodes[x].inquiry_context_subject == subject_name {
                return self.nodes[x].inquiry_context_message.clone();
            }
            p = self.nodes[x].parent;
        }
        String::new()
    }

    fn determine_previous_to_last_message_sent_to(
        &self,
        n: NodeId,
        subject_name: &str,
        to_skip: i32,
        skipped: i32,
    ) -> String {
        let mut skipped = skipped;
        let mut p = Some(n);
        while let Some(x) = p {
            let node = &self.nodes[x];
            p = node.parent;
            if node.inquiry_context_subject == subject_name {
                if skipped < to_skip {
                    skipped += 1;
                    continue;
                }
                return node.inquiry_context_message.clone();
            }
            if skipped > 0 && node.is_receive_path() && node.response_context_subject == subject_name {
                return String::new();
            }
        }
        String::new()
    }

    // ------------------------------------------------------------------ contexts

    fn is_in_a_direct_response_context_from(&self, n: NodeId, subject_name: &str) -> bool {
        let mut p = Some(n);
        while let Some(x) = p {
            let node = &self.nodes[x];
            if node.response_context_subject == subject_name {
                return true;
            }
            if node.parent.is_none() || node.inquiry_context_subject == subject_name {
                return false;
            }
            p = node.parent;
        }
        false
    }

    fn is_in_a_multi_response_context_for_subject(&self, n: NodeId, subject_name: &str) -> bool {
        let mut p = Some(n);
        while let Some(x) = p {
            if self.nodes[x].response_context_subject == subject_name {
                return true;
            }
            p = self.nodes[x].parent;
        }
        false
    }

    fn currently_in_inquiry_context_from(&self, n: NodeId, subject_name: &str) -> bool {
        let mut p = Some(n);
        while let Some(x) = p {
            let node = &self.nodes[x];
            if node.parent.is_none() {
                return false;
            }
            if node.inquiry_context_subject == subject_name {
                return true;
            }
            if node.response_context_subject == subject_name {
                return false;
            }
            p = node.parent;
        }
        false
    }

    // ------------------------------------------------------------------ registering paths

    fn backtrace_and_register_response_time(
        &mut self,
        n: NodeId,
        path: Option<PathId>,
        receiving_subject: &str,
        response_message: &str,
    ) {
        // iterative walk up the tree (the Python and Java ports recurse to the parent)
        let mut node = Some(n);
        let mut mine = path;
        while let Some(x) = node {
            let mine_id = match mine {
                None => {
                    let internal = &self.nodes[x].internal_duration;
                    let mut duration = internal.copy();
                    duration.known = internal.known;
                    let id = self.new_path(ResponsePath { path_duration: duration, chance: 1.0, ..Default::default() });
                    mine = Some(id);
                    id
                }
                Some(id) => {
                    let internal = self.nodes[x].internal_duration.clone();
                    self.paths[id].path_duration.add(&internal);
                    let xn = &self.nodes[x];
                    if xn.is_send_path()
                        && receiving_subject == xn.response_context_subject
                        && response_message == xn.inquiry_context_message
                    {
                        return;
                    }
                    id
                }
            };
            let xn = &self.nodes[x];
            let path = &mut self.paths[mine_id];
            path.nodes.push(x);
            path.chance *= xn.chance;
            if !xn.resulting_waiting_time.known {
                path.path_duration.known = false;
            }
            if receiving_subject == xn.response_context_subject {
                path.inquiry_message = xn.response_context_message.clone();
                path.correspondence_subject = xn.response_context_subject.clone();
                path.response_message = response_message.to_string();
                let run = xn.run;
                self.add_response_path(run, mine_id);
                return;
            }
            node = xn.parent;
        }
    }

    fn backtrace_and_register_first_send_and_trigger_path(
        &mut self,
        n: NodeId,
        path: Option<PathId>,
        receiving_subject: &str,
        message: &str,
    ) {
        // iterative walk up the tree (the Python and Java ports recurse to the parent)
        let mut node = n;
        let mut mine = path;
        loop {
            if !self.nodes[node].internal_duration.known {
                let mut d = data::state_duration(&self.st(node), self.sigmas());
                d.known = true;
                self.nodes[node].internal_duration = d;
            }
            let mine_id = match mine {
                None => {
                    let internal = &self.nodes[node].internal_duration;
                    let mut duration = internal.copy();
                    duration.known = internal.known;
                    let id = self.new_path(ResponsePath { path_duration: duration, chance: 1.0, ..Default::default() });
                    mine = Some(id);
                    id
                }
                Some(id) => {
                    let xn = &self.nodes[node];
                    if xn.is_send_path() && xn.inquiry_context_subject == receiving_subject {
                        return;
                    }
                    let internal = xn.internal_duration.clone();
                    self.paths[id].path_duration.add(&internal);
                    id
                }
            };
            let xn = &self.nodes[node];
            let path = &mut self.paths[mine_id];
            path.nodes.push(node);
            path.chance *= xn.chance;
            if !xn.resulting_waiting_time.known {
                path.path_duration.known = false;
            }
            let Some(parent) = xn.parent else {
                path.triggered_subject = receiving_subject.to_string();
                path.response_message = message.to_string();
                let run = xn.run;
                self.add_first_send_path(run, mine_id);
                return;
            };
            if self.nodes[parent].parent.is_some()
                && xn.is_receive_path()
                && receiving_subject != xn.response_context_subject
            {
                let subject = xn.response_context_subject.clone();
                if !self.currently_in_inquiry_context_from(node, &subject)
                    && !self.path_contains_receive_from(mine_id, &subject)
                    && !self.path_contains_send_to(mine_id, &subject)
                {
                    let trigger = self.path_copy(mine_id);
                    let xn = &self.nodes[node];
                    let t = &mut self.paths[trigger];
                    t.correspondence_subject = subject;
                    t.inquiry_message = xn.response_context_message.clone();
                    t.triggered_subject = receiving_subject.to_string();
                    t.response_message = message.to_string();
                    let run = xn.run;
                    self.add_trigger_path(run, trigger);
                }
            }
            node = parent;
        }
    }

    /// In the first round, paths that used a trigger time are recalculated.
    fn set_paths_with_trigger_used_to_unknown(&mut self, n: NodeId) -> bool {
        let mut result = false;
        let children: Vec<NodeId> = self.nodes[n].children.values().to_vec();
        for c in children {
            if !self.nodes[c].terminal && self.set_paths_with_trigger_used_to_unknown(c) {
                result = true;
                self.nodes[n].overall.known = false;
            }
        }
        let node = &mut self.nodes[n];
        if node.used_trigger_path {
            result = true;
            node.overall.known = false;
            node.resulting_waiting_time.known = false;
            node.internal_duration.known = false;
        }
        result
    }

    // ------------------------------------------------------------------ times including the subtrees

    /// Computes the node's overall time (and the other times of the subtree), unless it is known.
    fn get_duration_including_subtrees(&mut self, n: NodeId) {
        if self.nodes[n].overall.known {
            return;
        }
        let absolute = self.settings.use_absolute_min_max;
        let parent = self.nodes[n].parent;
        let counts_waiting = parent.is_some_and(|p| self.nodes[p].parent.is_some());
        let internal = self.nodes[n].internal_duration.clone();
        let waiting = self.nodes[n].resulting_waiting_time.clone();

        {
            let node = &mut self.nodes[n];
            node.overall = Distribution::known_zero();
            node.overall_waiting = Distribution::known_zero();
            node.overall_billed = Distribution::known_zero();
            node.internal_billed = Distribution::known_zero();
            node.vsm_main = Distribution::known_zero();
            node.vsm_secondary = Distribution::known_zero();
            node.vsm_waiting = Distribution::known_zero();
            node.overall.add(&internal);
            match node.vsm_type {
                data::VSM_MAIN => node.vsm_main.add(&internal),
                data::VSM_SECONDARY => node.vsm_secondary.add(&internal),
                data::VSM_WAITING => node.vsm_waiting.add(&internal),
                _ => {}
            }
            if parent.is_some() {
                if counts_waiting {
                    node.overall.add(&waiting);
                    node.overall_waiting.add(&waiting);
                }
                node.overall.known = node.overall.known && waiting.known;
            }

            // element categories: the time in this state (with its waiting time, as in the overall duration)
            node.category_durations = OrderedMap::new();
            node.own_category_duration = None;
            if !node.category_key.is_empty() {
                let mut own = Distribution::known_zero();
                own.add(&internal);
                if counts_waiting {
                    own.add(&waiting);
                }
                node.category_durations.set(node.category_key.clone(), own.copy());
                node.own_category_duration = Some(own);
            }
        }

        let macro_root = self.nodes[n].macro_run.and_then(|r| self.runs[r].root);
        let (macro_overall, macro_billed, macro_cost) = match macro_root {
            Some(root) => {
                let r = &self.nodes[root];
                (Some(r.overall.clone()), Some(r.overall_billed.clone()), Some(r.overall_cost.clone()))
            }
            None => (None, None, None),
        };
        let kind = self.st(n).kind();
        if kind == StateKind::Do || kind == StateKind::Send || kind == StateKind::Macro {
            let node = &mut self.nodes[n];
            match (&macro_overall, &macro_billed) {
                (Some(overall), Some(billed)) => {
                    let mut own = internal.copy();
                    own.subtract(overall);
                    node.internal_billed.add(billed);
                    node.internal_billed.add(&own);
                    let internal_billed = node.internal_billed.clone();
                    node.overall_billed.add(&internal_billed);
                }
                _ => {
                    node.overall_billed.add(&internal);
                    node.internal_billed.add(&internal);
                }
            }
        } else if kind == StateKind::Receive {
            self.determine_internal_waiting_time(n, absolute);
            let state = self.st(n);
            let weight = java::max(0.0, java::min(1.0, data::chance(&state, data::BILLED_WAITING_TIME).unwrap_or(0.0)));
            let node = &mut self.nodes[n];
            if parent.is_some() {
                let internal_waiting = node.internal_waiting_time.clone();
                node.overall_billed.add_weighted(&internal_waiting, weight);
                node.internal_billed.add_weighted(&internal_waiting, weight);
                node.vsm_waiting.add_weighted(&internal_waiting, weight);
            }
            node.overall_billed.add_weighted(&internal, weight);
            node.internal_billed.add_weighted(&internal, weight);
        }

        {
            let node = &mut self.nodes[n];
            node.overall_cost = CostDistribution::of(node.internal_cost);
            if let Some(cost) = &macro_cost {
                node.overall_cost.add(cost);
            }
        }
        let internal_min_cost = self.nodes[n].overall_cost.min;
        let internal_max_cost = self.nodes[n].overall_cost.max;

        let (mut min_min, mut max_max, mut min_min_wait, mut max_max_wait) = (0.0, 0.0, 0.0, 0.0);
        let (mut min_min_billed, mut max_max_billed, mut min_min_cost, mut max_max_cost) = (0.0, 0.0, 0.0, 0.0);
        let (mut min_min_main, mut max_max_main, mut min_min_secondary, mut max_max_secondary) = (0.0, 0.0, 0.0, 0.0);
        let (mut min_min_vsm_wait, mut max_max_vsm_wait) = (0.0, 0.0);
        let children: Vec<NodeId> = self.nodes[n].children.values().to_vec();
        if !children.is_empty() {
            let mut first = true;
            {
                let node = &mut self.nodes[n];
                node.overall.begin_alternatives();
                node.overall_waiting.begin_alternatives();
                node.overall_billed.begin_alternatives();
                node.vsm_main.begin_alternatives();
                node.vsm_secondary.begin_alternatives();
                node.vsm_waiting.begin_alternatives();
                node.overall_cost.begin_alternatives();
                for category in node.category_durations.values_mut() {
                    category.begin_alternatives();
                }
            }
            for &c in &children {
                self.get_duration_including_subtrees(c);
                let (node, child) = two(&mut self.nodes, n, c);
                let chance = child.chance;
                let d = &child.overall;
                node.overall.add_alternative(d, chance);
                node.overall_waiting.add_alternative(&child.overall_waiting, chance);
                node.overall_billed.add_alternative(&child.overall_billed, chance);
                node.vsm_main.add_alternative(&child.vsm_main, chance);
                node.vsm_secondary.add_alternative(&child.vsm_secondary, chance);
                node.vsm_waiting.add_alternative(&child.vsm_waiting, chance);
                node.overall_cost.add_alternative(&child.overall_cost, chance);
                for (key, value) in child.category_durations.entries() {
                    let mine = node.category_durations.get_or_add(key.clone(), || {
                        let mut d = Distribution::known_zero();
                        d.begin_alternatives();
                        d
                    });
                    mine.add_alternative(value, chance);
                }
                if absolute {
                    if first {
                        min_min = d.min;
                        max_max = d.max;
                        min_min_wait = child.overall_waiting.min;
                        max_max_wait = child.overall_waiting.max;
                        min_min_billed = child.overall_billed.min;
                        max_max_billed = child.overall_billed.max;
                        min_min_main = child.vsm_main.min;
                        max_max_main = child.vsm_main.max;
                        min_min_secondary = child.vsm_secondary.min;
                        max_max_secondary = child.vsm_secondary.max;
                        min_min_vsm_wait = child.vsm_waiting.min;
                        max_max_vsm_wait = child.vsm_waiting.max;
                        min_min_cost = child.overall_cost.min;
                        max_max_cost = child.overall_cost.max;
                        first = false;
                    } else {
                        min_min = java::min(min_min, d.min);
                        max_max = java::max(max_max, d.max);
                        min_min_wait = java::min(min_min_wait, child.overall_waiting.min);
                        max_max_wait = java::max(max_max_wait, child.overall_waiting.max);
                        min_min_billed = java::min(min_min_billed, child.overall_billed.min);
                        max_max_billed = java::max(max_max_billed, child.overall_billed.max);
                        min_min_main = java::min(min_min_main, child.vsm_main.min);
                        max_max_main = java::max(max_max_main, child.vsm_main.max);
                        min_min_secondary = java::min(min_min_secondary, child.vsm_secondary.min);
                        max_max_secondary = java::max(max_max_secondary, child.vsm_secondary.max);
                        min_min_vsm_wait = java::min(min_min_vsm_wait, child.vsm_waiting.min);
                        max_max_vsm_wait = java::max(max_max_vsm_wait, child.vsm_waiting.max);
                        min_min_cost = java::min(min_min_cost, child.overall_cost.min);
                        max_max_cost = java::max(max_max_cost, child.overall_cost.max);
                    }
                }
            }
        }
        if absolute {
            let node = &mut self.nodes[n];
            let waiting = node.resulting_waiting_time.clone();
            if counts_waiting {
                node.overall.min = min_min + internal.min + waiting.min;
                node.overall.max = max_max + internal.max + waiting.max;
                node.overall_waiting.min = min_min_wait + waiting.min;
                node.overall_waiting.max = max_max_wait + waiting.max;
            } else {
                node.overall.min = min_min + internal.min;
                node.overall.max = max_max + internal.max;
                node.overall_waiting.min = min_min_wait;
                node.overall_waiting.max = max_max_wait;
            }
            node.overall_billed.min = min_min_billed + node.internal_billed.min;
            node.overall_billed.max = max_max_billed + node.internal_billed.max;
            // as in SiSi: only the VSM time of the state's own category gets absolute min/max
            match node.vsm_type {
                data::VSM_MAIN => {
                    node.vsm_main.min = min_min_main + internal.min;
                    node.vsm_main.max = max_max_main + internal.max;
                }
                data::VSM_SECONDARY => {
                    node.vsm_secondary.min = min_min_secondary + internal.min;
                    node.vsm_secondary.max = max_max_secondary + internal.max;
                }
                data::VSM_WAITING => {
                    node.vsm_waiting.min = min_min_vsm_wait + internal.min + waiting.min;
                    node.vsm_waiting.max = max_max_vsm_wait + internal.max + waiting.max;
                }
                _ => {}
            }
            node.overall_cost.min = min_min_cost + internal_min_cost;
            node.overall_cost.max = max_max_cost + internal_max_cost;
            if !children.is_empty() {
                self.set_absolute_category_min_max(n, &children);
            }
        }
    }

    fn set_absolute_category_min_max(&mut self, n: NodeId, children: &[NodeId]) {
        let keys: Vec<String> = self.nodes[n].category_durations.keys().to_vec();
        for key in keys {
            let mut first = true;
            let mut min_min = 0.0;
            let mut max_max = 0.0;
            for &c in children {
                let d = self.nodes[c].category_durations.get(&key);
                let child_min = d.map_or(0.0, |d| d.min);
                let child_max = d.map_or(0.0, |d| d.max);
                if first {
                    min_min = child_min;
                    max_max = child_max;
                    first = false;
                } else {
                    min_min = java::min(min_min, child_min);
                    max_max = java::max(max_max, child_max);
                }
            }
            let node = &mut self.nodes[n];
            let own = if key == node.category_key { node.own_category_duration.clone() } else { None };
            if let Some(entry) = node.category_durations.get_mut(&key) {
                match own {
                    Some(own) => {
                        entry.min = min_min + own.min;
                        entry.max = max_max + own.max;
                    }
                    None => {
                        entry.min = min_min;
                        entry.max = max_max;
                    }
                }
            }
        }
    }

    fn determine_internal_waiting_time(&mut self, n: NodeId, absolute: bool) {
        self.nodes[n].internal_waiting_time = Distribution::default();
        if self.nodes[n].parent.is_none() || self.nodes[n].children.is_empty() {
            return;
        }
        let mut first = true;
        let mut min_min = 0.0;
        let mut max_max = 0.0;
        let children: Vec<NodeId> = self.nodes[n].children.values().to_vec();
        for c in children {
            let (node, child) = two(&mut self.nodes, n, c);
            node.internal_waiting_time.add_alternative(&child.resulting_waiting_time, child.chance);
            if absolute {
                if first {
                    min_min = child.resulting_waiting_time.min;
                    max_max = child.resulting_waiting_time.max;
                    first = false;
                } else {
                    min_min = java::min(min_min, child.resulting_waiting_time.min);
                    max_max = java::max(max_max, child.resulting_waiting_time.max);
                }
            }
        }
        if absolute {
            self.nodes[n].internal_waiting_time.min = min_min;
            self.nodes[n].internal_waiting_time.max = max_max;
        }
    }

    // ------------------------------------------------------------------ end state chances and the tree's size

    fn sum_up_chances_for_paths_to_end_state(
        &self,
        n: NodeId,
        chance_so_far: f64,
        result: &mut OrderedMap<StateSnapshot<'a>, f64>,
    ) {
        // iterative, depth first in the order of the children (the other ports recurse)
        let mut todo: Vec<(NodeId, f64)> = vec![(n, chance_so_far)];
        while let Some((x, so_far)) = todo.pop() {
            let node = &self.nodes[x];
            if node.terminal {
                let key = node.parent.and_then(|p| self.nodes[p].state).expect("a terminal node has a parent state");
                let value = match result.get(&key) {
                    Some(previous) => previous + so_far * node.chance,
                    None => so_far * node.chance,
                };
                result.set(key, value);
                continue;
            }
            for &c in node.children.values().iter().rev() {
                todo.push((c, so_far * node.chance));
            }
        }
    }

    fn max_depth(&self, n: NodeId) -> usize {
        let mut deepest = 0;
        let mut todo = vec![(n, 0usize)];
        while let Some((x, depth)) = todo.pop() {
            let node = &self.nodes[x];
            if node.terminal {
                deepest = deepest.max(depth);
                continue;
            }
            deepest = deepest.max(depth + 1);
            for &c in node.children.values() {
                todo.push((c, depth + 1));
            }
        }
        deepest
    }

    fn size(&self, n: NodeId) -> usize {
        let mut count = 0;
        let mut todo = vec![n];
        while let Some(x) = todo.pop() {
            count += 1;
            todo.extend(self.nodes[x].children.values().iter().copied());
        }
        count
    }

    // ====================================================================== subject runs

    fn finding(&mut self, run: RunId, severity: Severity, element: Option<ElementSnapshot<'a>>, message: String) {
        let r = &self.runs[run];
        let subject = r.name.clone();
        let iri = match element {
            Some(e) => e.iri().to_string(),
            None => r.iri.clone(),
        };
        self.report(severity, &subject, &iri, message);
    }

    fn first_visit(&mut self, run: RunId, transition: ElementSnapshot<'a>) -> bool {
        self.runs[run].visited_transitions.add(transition.iri())
    }

    fn initialize_subject(&mut self, run: RunId) {
        let name = self.runs[run].name.clone();
        if self.runs[run].behavior.is_none() {
            self.finding(run, Severity::Warning, None, format!("Warning! No SBD page found for subject: {name}"));
            return;
        }
        let start = self.find_start_state(run);
        self.runs[run].start_state = start;
        let Some(start) = start else {
            self.finding(run, Severity::Warning, None, format!("Warning! No Start State found in SBD of: {name}"));
            return;
        };
        if let Err(TooManyPaths(limit)) = self.build_paths(run, start, &name) {
            let r = &mut self.runs[run];
            r.too_many_paths = true;
            r.root = None;
            r.root_valid = false;
            r.additional_entry_paths.clear();
            r.response_objects = OrderedMap::new();
            r.first_send_paths = OrderedMap::new();
            r.trigger_paths = OrderedMap::new();
            self.finding(
                run,
                Severity::Error,
                None,
                format!(
                    "The behavior of {name} is not simulated: {limit}. Fewer choices in a row, or a smaller recursion \
                     depth, reduce the paths."
                ),
            );
            return;
        }
        self.compare_messages_sent_in_sid_and_sbd(run);
        self.try_to_calculate_all_response_paths(run);
        self.try_to_calculate_all_first_send_paths(run);
        self.try_to_calculate_all_trigger_paths(run, &mut None);
    }

    fn build_paths(&mut self, run: RunId, start: StateSnapshot<'a>, name: &str) -> Result<(), TooManyPaths> {
        let root = self.new_node(Node::new(run, None, Some(start), None, 1.0));
        self.runs[run].root = Some(root);
        let valid = self.initialize(root)?;
        self.runs[run].root_valid = valid;
        if !valid {
            self.finding(
                run,
                Severity::Error,
                None,
                format!("Could not find a route to an end state in SBD of: {name}"),
            );
            let r = &mut self.runs[run];
            r.responses_clear = false;
            r.first_sends_clear = false;
            r.triggers_clear = false;
            r.runtime_clear = false;
        }
        self.create_additional_entry_paths(run)
    }

    fn find_start_state(&mut self, run: RunId) -> Option<StateSnapshot<'a>> {
        let behavior = self.runs[run].behavior?;
        if let Some(initial) = behavior.initial_state() {
            return Some(initial);
        }
        if self.runs[run].subject.is_some_and(|s| s.kind() == SubjectKind::Extension) {
            for s in behavior.states() {
                if s.kind() == StateKind::Reference && !s.outgoing_transitions().is_empty() {
                    self.runs[run].entry_state_extensions.push(s);
                }
            }
            if let Some(&first) = self.runs[run].entry_state_extensions.first() {
                return Some(first);
            }
        }
        behavior.states().into_iter().find(|s| s.kind() == StateKind::Reference && !s.incoming_transitions().is_empty())
    }

    fn create_additional_entry_paths(&mut self, run: RunId) -> Result<(), TooManyPaths> {
        let entries = self.runs[run].entry_state_extensions.clone();
        for entry in entries {
            if Some(entry) != self.runs[run].start_state {
                let mut path = Node::new(run, None, Some(entry), None, 1.0);
                path.check_only = true;
                let path = self.new_node(path);
                self.initialize(path)?;
                self.runs[run].additional_entry_paths.push(path);
            }
            self.runs[run].states_in_tree.add(entry.iri());
        }
        Ok(())
    }

    /// Interface subjects: no behavior; their answers come from the SimpleSim response definitions, if any.
    fn initialize_interface(&mut self, run: RunId) {
        let name = self.runs[run].name.clone();
        {
            let r = &mut self.runs[run];
            r.runtime_clear = true;
            r.responses_clear = true;
            r.first_sends_clear = true;
            r.triggers_clear = true;
        }
        let Some(subject) = self.runs[run].subject else { return };
        let Some(xml_text) = subject.value(data::INTERFACE_RESPONSES) else { return };
        if xml_text.chars().all(|c| c.is_whitespace() || c == '\u{FEFF}') {
            return;
        }
        let root = if xml_text.to_uppercase().contains("<!DOCTYPE") {
            Err("DOCTYPE is disallowed".to_string())
        } else {
            mini_xml::parse(xml_text)
        };
        let root = match root {
            Ok(root) => root,
            Err(message) => {
                self.finding(
                    run,
                    Severity::Warning,
                    None,
                    format!("Warning! Interface subject: {name} - its response definition cannot be read: {message}"),
                );
                return;
            }
        };
        if root.local_name() != "responseObjects" {
            return;
        }
        for entry in root.elements() {
            let values: Vec<String> = entry.elements().iter().map(|f| java::trim(&f.text()).to_string()).collect();
            let complete = values.len() >= 8;
            let number = |i: usize| if complete { number_of(&values[i]) } else { None };
            let (Some(mean), Some(deviation), Some(chance)) = (number(3), number(4), number(7)) else {
                self.finding(
                    run,
                    Severity::Warning,
                    None,
                    format!(
                        "Warning! Interface subject: {name} - skipped incomplete or non-numeric response definition: {}",
                        values.join(", ")
                    ),
                );
                continue;
            };
            let mut d = Distribution::default();
            d.mean = java::max(0.0, mean);
            d.sd = deviation;
            d.min = number_of(&values[5]).map_or(d.mean, |min| java::min(min, d.mean));
            d.max = number_of(&values[6]).map_or(d.mean, |max| java::max(max, d.mean));
            d.known = true;
            let exists = self.runs[run]
                .response_objects
                .get(&values[0])
                .and_then(|b| b.get(&values[1]))
                .is_some_and(|b| b.contains_key(&values[2]));
            if exists {
                self.finding(
                    run,
                    Severity::Warning,
                    None,
                    format!(
                        "Warning! Found Double Defintion for Response to: {}'s message: {} with message: {}",
                        values[0], values[1], values[2]
                    ),
                );
                continue;
            }
            let mut r = ResponseObject::new(ResponseType::Response);
            r.chance = chance;
            r.average_duration = d;
            r.correspondence_subject = values[0].clone();
            r.inquiry_message = values[1].clone();
            r.response_message = values[2].clone();
            let id = self.new_object(r);
            self.runs[run]
                .response_objects
                .get_or_add(values[0].clone(), OrderedMap::new)
                .get_or_add(values[1].clone(), OrderedMap::new)
                .set(values[2].clone(), id);
        }
    }

    fn compare_messages_sent_in_sid_and_sbd(&mut self, run: RunId) {
        let Some(subject) = self.runs[run].subject else { return };
        let mut sent_in_sid = OrderedSet::default();
        for x in subject.outgoing_message_exchanges() {
            if let Some(m) = x.message_type() {
                sent_in_sid.add(&name_of(Some(*m)));
            }
        }
        let mut received_in_sid = OrderedSet::default();
        for x in subject.incoming_message_exchanges() {
            if let Some(m) = x.message_type() {
                received_in_sid.add(&name_of(Some(*m)));
            }
        }
        let mut sent_in_sbd: HashSet<String> = self.runs[run].messages_sent_in_sbd.iter().cloned().collect();
        let mut received_in_sbd: HashSet<String> = self.runs[run].messages_received_in_sbd.iter().cloned().collect();
        self.collect_messages(run, &mut sent_in_sbd, &mut received_in_sbd);
        for m in sent_in_sid.iter() {
            if !sent_in_sbd.contains(m) {
                self.finding(
                    run,
                    Severity::Warning,
                    None,
                    format!("The message > {m} < is defined to be send in the SID but never send in SBD"),
                );
            }
        }
        for m in received_in_sid.iter() {
            if !received_in_sbd.contains(m) {
                self.finding(
                    run,
                    Severity::Warning,
                    None,
                    format!("The message > {m} < is defined to be received in the SID but never received in SBD"),
                );
            }
        }
    }

    /// The messages sent and received in the behaviors of the subject except the simulated one (guards and macros, for
    /// example) and in those of the subjects extending it, read from the model: they may not be simulated yet, or never.
    fn collect_messages(&self, run: RunId, sent: &mut HashSet<String>, received: &mut HashSet<String>) {
        let mut seen: HashSet<RunId> = HashSet::new();
        let mut todo = vec![run];
        while let Some(x) = todo.pop() {
            if seen.insert(x) {
                let r = &self.runs[x];
                todo.extend(&r.extending_subjects);
                for b in r.subject.iter().flat_map(|s| s.behaviors()) {
                    if x == run && r.behavior == Some(b) {
                        continue;
                    }
                    for t in b.transitions() {
                        let message = || name_of(t.message_type().map(|m| *m));
                        match t.kind() {
                            TransitionKind::Send => sent.insert(message()),
                            TransitionKind::Receive => received.insert(message()),
                            _ => false,
                        };
                    }
                }
            }
        }
    }

    fn add_response_path(&mut self, run: RunId, p: PathId) {
        let path = &self.paths[p];
        let (subject, inquiry, response) =
            (path.correspondence_subject.clone(), path.inquiry_message.clone(), path.response_message.clone());
        let existing = self.runs[run]
            .response_objects
            .get(&subject)
            .and_then(|b| b.get(&inquiry))
            .and_then(|b| b.get(&response))
            .copied();
        let r = match existing {
            Some(r) => r,
            None => {
                let mut object = ResponseObject::new(ResponseType::Response);
                object.correspondence_subject = subject.clone();
                object.inquiry_message = inquiry.clone();
                object.response_message = response.clone();
                let id = self.new_object(object);
                self.runs[run]
                    .response_objects
                    .get_or_add(subject, OrderedMap::new)
                    .get_or_add(inquiry, OrderedMap::new)
                    .set(response, id);
                id
            }
        };
        self.add_path_if_new(r, p);
    }

    fn add_first_send_path(&mut self, run: RunId, p: PathId) {
        let path = &self.paths[p];
        let (target, response) = (path.triggered_subject.clone(), path.response_message.clone());
        let existing = self.runs[run].first_send_paths.get(&target).and_then(|b| b.get(&response)).copied();
        let r = match existing {
            Some(r) => r,
            None => {
                let mut object = ResponseObject::new(ResponseType::FirstSend);
                object.target_subject = target.clone();
                object.response_message = response.clone();
                let id = self.new_object(object);
                self.runs[run].first_send_paths.get_or_add(target, OrderedMap::new).set(response, id);
                id
            }
        };
        self.add_path_if_new(r, p);
    }

    fn add_trigger_path(&mut self, run: RunId, p: PathId) {
        let path = &self.paths[p];
        let (subject, inquiry, target, response) = (
            path.correspondence_subject.clone(),
            path.inquiry_message.clone(),
            path.triggered_subject.clone(),
            path.response_message.clone(),
        );
        let existing = self.runs[run]
            .trigger_paths
            .get(&subject)
            .and_then(|b| b.get(&inquiry))
            .and_then(|b| b.get(&target))
            .and_then(|b| b.get(&response))
            .copied();
        let r = match existing {
            Some(r) => r,
            None => {
                let mut object = ResponseObject::new(ResponseType::Trigger);
                object.correspondence_subject = subject.clone();
                object.target_subject = target.clone();
                object.inquiry_message = inquiry.clone();
                object.response_message = response.clone();
                let id = self.new_object(object);
                self.runs[run]
                    .trigger_paths
                    .get_or_add(subject, OrderedMap::new)
                    .get_or_add(inquiry, OrderedMap::new)
                    .get_or_add(target, OrderedMap::new)
                    .set(response, id);
                id
            }
        };
        self.add_path_if_new(r, p);
    }

    // ------------------------------------------------------------------ what a subject answers

    fn response_object_for(&mut self, run: RunId, sender: &str, inquiry: &str, response: &str) -> Option<ObjId> {
        let found = self.ask_with_extending(
            run,
            &|r| match r.response_objects.get(sender) {
                Some(by_inquiry) => Answer::Own(by_inquiry.get(inquiry).and_then(|b| b.get(response)).copied()),
                None => Answer::AskExtending,
            },
            &|| {
                let mut object = ResponseObject::new(ResponseType::Response);
                object.average_duration = Distribution::known_zero(); // SiSi's default response time of interfaces: 0
                object.chance = 1.0;
                object.inquiry_message = inquiry.to_string();
                object.response_message = response.to_string();
                object.correspondence_subject = sender.to_string();
                object
            },
        );
        if let Some(f) = found {
            self.refresh_chance_from_paths(f);
        }
        found
    }

    /// Asks a subject for a response object, and if it has none of the kind, the subjects extending it, each with
    /// those extending it before the next (without recursion: many subjects can extend each other in a row, and also in
    /// a circle). An interface subject without an answer gives its default.
    fn ask_with_extending(
        &mut self,
        run: RunId,
        own: &dyn Fn(&Run<'a>) -> Answer,
        default_of_interface: &dyn Fn() -> ResponseObject,
    ) -> Option<ObjId> {
        let mut asked: HashSet<RunId> = HashSet::new();
        // the subjects whose extending subjects are being asked, with the number of those asked
        let mut open: Vec<(RunId, usize)> = Vec::new();
        let mut next = Some(run);
        loop {
            let done = if let Some(r) = next.take() {
                match own(&self.runs[r]) {
                    Answer::Own(Some(found)) => return Some(found),
                    Answer::Own(None) => r,
                    Answer::Default => return Some(self.new_object(default_of_interface())),
                    Answer::AskExtending if self.runs[r].extending_subjects.is_empty() => r,
                    Answer::AskExtending => {
                        asked.insert(r);
                        open.push((r, 0));
                        continue;
                    }
                }
            } else {
                let (r, position) = open.last_mut()?;
                if let Some(&e) = self.runs[*r].extending_subjects.get(*position) {
                    *position += 1;
                    if !asked.contains(&e) {
                        next = Some(e);
                    }
                    continue;
                }
                let r = *r;
                open.pop();
                r
            };
            if self.runs[done].is_interface {
                return Some(self.new_object(default_of_interface()));
            }
        }
    }

    fn first_send_object(&mut self, run: RunId, receiver: &str, message: &str) -> Option<ObjId> {
        let found = self.ask_with_extending(
            run,
            &|r| match r.first_send_paths.get(receiver) {
                Some(by_message) => Answer::Own(by_message.get(message).copied()),
                None if r.is_interface => Answer::Default,
                None => Answer::AskExtending,
            },
            &|| {
                let mut object = ResponseObject::new(ResponseType::FirstSend);
                object.target_subject = receiver.to_string();
                object.response_message = message.to_string();
                object
            },
        );
        if let Some(f) = found {
            self.refresh_chance_from_paths(f);
        }
        found
    }

    fn find_trigger_send_object(
        &mut self,
        run: RunId,
        original_trigger: &str,
        subject_asking_me: &str,
        message: &str,
        asked_in_path: Option<Vec<RunId>>,
    ) -> Option<ObjId> {
        let name = self.runs[run].name.clone();
        let mut asked_in_path = match asked_in_path {
            None => Vec::new(),
            Some(asked) => {
                if original_trigger == name {
                    return None;
                }
                if asked.iter().any(|&s| self.runs[s].name == name) {
                    return None;
                }
                asked
            }
        };
        asked_in_path.push(run);
        let mut own: Option<ObjId> = None;
        let mut incoming: Option<ObjId> = None;
        // (subject, inquiry, trigger) in the order of the maps
        let mut entries: Vec<(String, String, ObjId)> = Vec::new();
        for (subject, by_inquiry) in self.runs[run].trigger_paths.entries() {
            for (inquiry, by_triggered) in by_inquiry.entries() {
                let Some(by_message) = by_triggered.get(&subject_asking_me.to_string()) else { continue };
                let Some(&trigger) = by_message.get(&message.to_string()) else { continue };
                entries.push((subject.clone(), inquiry.clone(), trigger));
            }
        }
        for (subject, inquiry, trigger) in entries {
            if subject == original_trigger {
                let o = *own.get_or_insert_with(|| self.summing());
                self.try_to_calculate_chance_and_time(trigger);
                self.integrate_as_alternative(o, trigger);
            } else {
                let Some(other) = self.subject(&subject) else { continue };
                let further = self.find_trigger_send_object(
                    other,
                    original_trigger,
                    &name,
                    &inquiry,
                    Some(asked_in_path.clone()),
                );
                if let Some(further) = further {
                    self.set_all_paths_to_unknown_duration(further);
                    self.try_to_calculate_chance_and_time(further);
                    let o = match own {
                        Some(o) => o,
                        None => {
                            let o = self.summing();
                            own = Some(o);
                            o
                        }
                    };
                    self.try_to_calculate_chance_and_time(trigger);
                    self.integrate_as_alternative(o, trigger);
                    let i = match incoming {
                        Some(i) => i,
                        None => {
                            let i = self.summing();
                            incoming = Some(i);
                            i
                        }
                    };
                    self.integrate_as_alternative(i, further);
                }
            }
        }
        let mut result = own;
        if let Some(incoming) = incoming {
            match result {
                None => result = Some(incoming),
                Some(r) => self.integrate_in_sequence(r, incoming),
            }
        }
        self.report_trigger_chance_above_100(run, own, subject_asking_me, message);
        self.report_trigger_chance_above_100(run, incoming, subject_asking_me, message);
        result
    }

    fn summing(&mut self) -> ObjId {
        let mut r = ResponseObject::new(ResponseType::Trigger);
        r.average_duration.known = true;
        self.new_object(r)
    }

    fn report_trigger_chance_above_100(&mut self, run: RunId, summing: Option<ObjId>, receiver: &str, message: &str) {
        let Some(summing) = summing else { return };
        let sum = self.objects[summing].uncapped_chance_sum;
        if sum <= 1.000001 {
            return;
        }
        let name = self.runs[run].name.clone();
        self.finding(
            run,
            Severity::Warning,
            None,
            format!(
                "Warning: the trigger paths in {name} that lead to the message > {message} < to {receiver} add up to \
                 {}%. They are treated as alternatives and capped at 100% - check whether the paths really exclude \
                 each other and whether their chances are right.",
                java::fixed(sum * 100.0, 1)
            ),
        );
    }

    // ------------------------------------------------------------------ activation

    fn sum_of_incoming_first_send_chances_without_influence_from(
        &mut self,
        run: RunId,
        subject_name: &str,
        checked_runs: &mut Vec<RunId>,
        first: bool,
    ) -> f64 {
        let name = self.runs[run].name.clone();
        if subject_name == name {
            return 0.0;
        }
        if !first && checked_runs.iter().any(|&s| self.runs[s].name == name) {
            return 0.0;
        }
        checked_runs.push(run);
        let mut result = 0.0;
        if let Some(root) = self.runs[run].root
            && let Some(root_state) = self.nodes[root].state
        {
            if root_state.kind() == StateKind::Receive {
                let children: Vec<NodeId> = self.nodes[root].children.values().to_vec();
                for c in children {
                    if self.nodes[c].response_context_subject == subject_name {
                        continue;
                    }
                    let Some(correspondence) = self.subject(&self.nodes[c].response_context_subject) else { continue };
                    let message = self.nodes[c].response_context_message.clone();
                    if let Some(first_send) = self.first_send_object(correspondence, &name, &message) {
                        let chance = self.objects[first_send].chance;
                        result += chance
                            * self.sum_of_incoming_first_send_chances_without_influence_from(
                                correspondence,
                                subject_name,
                                checked_runs,
                                false,
                            );
                    }
                }
            } else {
                result = 1.0;
            }
        }
        result
    }

    /// The chance that this subject is activated at all, seen from a subject waiting for it.
    fn activation_chance_seen_from(
        &mut self,
        run: RunId,
        waiting_subject: &str,
        checked_runs: &mut Vec<RunId>,
        first: bool,
    ) -> f64 {
        let name = self.runs[run].name.clone();
        let root = self.runs[run].root;
        let receives = root.and_then(|r| self.nodes[r].state).is_some_and(|s| s.kind() == StateKind::Receive);
        if waiting_subject == name || !receives {
            return 1.0;
        }
        if !first && checked_runs.iter().any(|&s| self.runs[s].name == name) {
            return 0.0;
        }
        checked_runs.push(run);
        let mut result = 0.0;
        let children: Vec<NodeId> = root.map(|r| self.nodes[r].children.values().to_vec()).unwrap_or_default();
        for c in children {
            if !self.nodes[c].is_receive_path() {
                continue;
            }
            if self.nodes[c].response_context_subject == waiting_subject {
                result += 1.0;
            } else {
                let Some(sender) = self.subject(&self.nodes[c].response_context_subject) else { continue };
                let message = self.nodes[c].response_context_message.clone();
                if let Some(first_send) = self.first_send_object(sender, &name, &message) {
                    let chance = self.objects[first_send].chance;
                    let mut copy = checked_runs.clone();
                    result += chance * self.activation_chance_seen_from(sender, waiting_subject, &mut copy, false);
                }
            }
        }
        java::min(1.0, result)
    }

    fn is_activated_by(&mut self, run: RunId, subject_name: &str, checked_runs: &mut Vec<RunId>, first: bool) -> bool {
        if let Some(&cached) = self.runs[run].activated_by_cache.get(subject_name) {
            return cached;
        }
        let mut result = false;
        let name = self.runs[run].name.clone();
        let root = self.runs[run].root;
        if root.and_then(|r| self.nodes[r].state).is_some_and(|s| s.kind() == StateKind::Receive) {
            let go = first || !checked_runs.iter().any(|&s| self.runs[s].name == name);
            if go {
                checked_runs.push(run);
                let children: Vec<NodeId> = root.map(|r| self.nodes[r].children.values().to_vec()).unwrap_or_default();
                for c in children {
                    if !self.nodes[c].is_receive_path() {
                        continue;
                    }
                    if self.nodes[c].response_context_subject == subject_name {
                        result = true;
                        self.runs[run].activated_by_cache.entry(subject_name.to_string()).or_insert(true);
                        break;
                    }
                    if let Some(correspondence) = self.nodes[c].input_receive_correspondence
                        && self.is_activated_by(correspondence, subject_name, checked_runs, false)
                    {
                        result = true;
                        self.runs[run].activated_by_cache.entry(subject_name.to_string()).or_insert(true);
                        break;
                    }
                }
            }
        }
        self.runs[run].activated_by_cache.entry(subject_name.to_string()).or_insert(false);
        result
    }

    // ------------------------------------------------------------------ calculating

    fn try_to_calculate_all_paths(&mut self, run: RunId) {
        if let Some(root) = self.runs[run].root {
            self.try_to_determine_tree_duration(root);
        }
    }

    fn try_to_calculate_all_response_paths(&mut self, run: RunId) {
        for r in self.runs[run].response_object_ids() {
            self.try_to_calculate_chance_and_time(r);
        }
    }

    fn try_to_calculate_all_first_send_paths(&mut self, run: RunId) {
        // each subject once in a row, and some more: only times that change each other without end go deeper
        if self.first_send_depth > self.runs.len() + 1000 {
            return;
        }
        self.first_send_depth += 1;
        for r in self.runs[run].first_send_ids() {
            let previous = self.objects[r].average_duration.mean;
            self.try_to_calculate_chance_and_time(r);
            if !java::same_double(previous, self.objects[r].average_duration.mean) {
                let target_name = self.objects[r].target_subject.clone();
                if let Some(target) = self.subject(&target_name)
                    && target != run
                {
                    self.runs[target].waiting_until_activation.known = false;
                    self.try_to_calculate_all_first_send_paths(target);
                }
            }
        }
        self.first_send_depth -= 1;
    }

    fn try_to_calculate_all_trigger_paths(&mut self, run: RunId, triggered_subjects: &mut Option<Vec<String>>) {
        let name = self.runs[run].name.clone();
        if triggered_subjects.as_ref().is_some_and(|t| t.contains(&name)) {
            return;
        }
        for r in self.runs[run].trigger_ids() {
            let previous = self.objects[r].average_duration.mean;
            self.try_to_calculate_chance_and_time(r);
            if !java::same_double(previous, self.objects[r].average_duration.mean) {
                let target_name = self.objects[r].target_subject.clone();
                if let Some(target) = self.subject(&target_name)
                    && self.runs[target].using_trigger
                {
                    triggered_subjects.get_or_insert_with(Vec::new).push(name.clone());
                    self.try_to_calculate_all_trigger_paths(target, triggered_subjects);
                }
            }
        }
    }

    fn active_duration_known(&mut self, run: RunId) -> bool {
        let r = &self.runs[run];
        if r.runtime_clear {
            return true;
        }
        if let Some(root) = r.root
            && r.root_valid
        {
            let known = self.nodes[root].overall.known;
            self.runs[run].runtime_clear = known;
            return known;
        }
        false
    }

    fn all_trigger_paths_known(&mut self, run: RunId) -> bool {
        if self.runs[run].is_interface {
            self.runs[run].triggers_clear = true;
        }
        if self.runs[run].triggers_clear {
            return true;
        }
        let known = self.runs[run].trigger_ids().iter().all(|&r| self.objects[r].average_duration.known);
        self.runs[run].triggers_clear = known;
        known
    }

    fn all_response_paths_known(&mut self, run: RunId) -> bool {
        if self.runs[run].is_interface {
            self.runs[run].responses_clear = true;
        }
        if self.runs[run].responses_clear {
            return true;
        }
        if !self.runs[run].response_object_ids().iter().all(|&r| self.objects[r].average_duration.known) {
            return false;
        }
        self.runs[run].responses_clear = true;
        true
    }

    fn all_first_send_paths_known(&self, run: RunId) -> bool {
        if self.runs[run].first_sends_clear {
            return true;
        }
        self.runs[run].first_send_ids().iter().all(|&r| self.objects[r].average_duration.known)
    }

    // ------------------------------------------------------------------ results and the remaining checks

    fn calculate_active_duration(&mut self, run: RunId) {
        let Some(root) = self.runs[run].root else { return };
        if !self.runs[run].root_valid {
            return;
        }
        self.get_duration_including_subtrees(root);
        let node = &self.nodes[root];
        let (overall, waiting, billed, cost) = (
            node.overall.clone(),
            node.overall_waiting.clone(),
            node.overall_billed.clone(),
            node.overall_cost.clone(),
        );
        let mut chances = std::mem::take(&mut self.runs[run].end_state_chances);
        self.sum_up_chances_for_paths_to_end_state(root, 1.0, &mut chances);
        let r = &mut self.runs[run];
        r.active_duration = overall;
        r.inactive_duration = waiting;
        r.billed_duration = billed;
        r.cost_per_execution = cost;
        r.end_state_chances = chances;
        self.report_end_state_chances(run);
    }

    fn report_end_state_chances(&mut self, run: RunId) {
        let mut total = 0.0;
        let entries: Vec<(StateSnapshot<'a>, f64)> =
            self.runs[run].end_state_chances.entries().map(|(k, v)| (*k, *v)).collect();
        for (state, chance) in entries {
            total += chance;
            if chance <= 0.0 {
                let label = state.label().unwrap_or(state.name());
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*state),
                    format!(
                        "Warning: 0% chance to reach end state: {label}(ID: {}). -> Possible errors in process model!",
                        state.name()
                    ),
                );
            }
        }
        if total < self.settings.warning_level_for_path_chances {
            let name = self.runs[run].name.clone();
            self.finding(
                run,
                Severity::Note,
                None,
                format!(
                    "Note: Sum of chances to reach an end states in subject {name} is: {} . -> This could be an \
                     indicator for errors if the behavior is linear (should be close to 1,0) . However, if your \
                     behavior is cyclic, this is relatively normal.",
                    java::double_to_string(total)
                ),
            );
        }
    }

    /// Every state and transition should lie on a valid path; group states are containers and do not count.
    fn check_all_states_and_transitions_in_a_path(&mut self, run: RunId) {
        let Some(behavior) = self.runs[run].behavior else { return };
        let r = &self.runs[run];
        if r.too_many_paths {
            return;
        }
        let mut in_tree: HashSet<String> =
            r.visited_transitions.iter().chain(r.states_in_tree.iter()).cloned().collect();
        for &p in &r.additional_entry_paths {
            self.collect_states(p, &mut in_tree);
        }
        for s in behavior.states() {
            if s.kind() != StateKind::Group && !in_tree.contains(s.iri()) {
                let described = describe_state(s);
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*s),
                    format!("shape: {} not in a valid path ", &described["state: ".len()..]),
                );
            }
        }
        for t in behavior.transitions() {
            if !in_tree.contains(t.iri()) {
                self.finding(
                    run,
                    Severity::Warning,
                    Some(*t),
                    format!("shape: {} not in a valid path ", describe_transition(t)),
                );
            }
        }
    }

    fn collect_states(&self, p: NodeId, into: &mut HashSet<String>) {
        let mut todo = vec![p];
        while let Some(x) = todo.pop() {
            let node = &self.nodes[x];
            if let Some(state) = node.state
                && !node.children.is_empty()
            {
                into.insert(state.iri().to_string());
            }
            todo.extend(node.children.values().iter().copied());
        }
    }

    fn result(&mut self, run: RunId) -> SubjectResult {
        let r = &self.runs[run];
        let mut chances: Vec<(String, f64)> = Vec::new();
        for (state, &chance) in r.end_state_chances.entries() {
            let name = state.name().to_string();
            match chances.iter_mut().find(|(n, _)| *n == name) {
                Some(entry) => entry.1 = chance,
                None => chances.push((name, chance)),
            }
        }
        let category = r.subject.map(|s| Self::category_name(&self.category_key_of(*s))).unwrap_or_default();
        let mut vsm_properties = Vec::new();
        if let Some(subject) = r.subject {
            for (key, iri) in [
                ("subjectType", data::VSM_SUBJECT_TYPE),
                ("qualityRate", data::VSM_QUALITY_RATE),
                ("processQuantity", data::VSM_PROCESS_QUANTITY),
                ("availability", data::VSM_AVAILABILITY),
                ("inventory", data::VSM_INVENTORY),
            ] {
                if let Some(value) = subject.value(iri) {
                    vsm_properties.push((key.to_string(), value.to_string()));
                }
            }
        }
        let (name, iri) = (r.name.clone(), r.iri.clone());
        let root = r.root.filter(|_| r.root_valid);
        let response_paths_known = self.all_response_paths_known(run);
        let first_send_paths_known = self.all_first_send_paths_known(run);
        let zero = TimeStats::ZERO;
        let Some(root) = root else {
            return SubjectResult {
                name,
                iri,
                simulated: false,
                active_duration: zero,
                waiting_duration: zero,
                waiting_until_activation: zero,
                billed_duration: zero,
                costs: CostStats::ZERO,
                vsm_main_processing: zero,
                vsm_secondary_processing: zero,
                vsm_waiting: zero,
                category,
                category_times: Vec::new(),
                vsm_properties,
                response_paths_known,
                first_send_paths_known,
                end_state_chances: chances,
                sum_of_end_state_chances: 0.0,
                path_tree_size: 0,
                path_tree_depth: 0,
            };
        };
        let r = &self.runs[run];
        let node = &self.nodes[root];
        let sum = java::stream_sum(chances.iter().map(|(_, c)| *c));
        SubjectResult {
            name,
            iri,
            simulated: true,
            active_duration: r.active_duration.to_stats(),
            waiting_duration: r.inactive_duration.to_stats(),
            waiting_until_activation: r.waiting_until_activation.to_stats(),
            billed_duration: r.billed_duration.to_stats(),
            costs: r.cost_per_execution.to_stats(),
            vsm_main_processing: node.vsm_main.to_stats(),
            vsm_secondary_processing: node.vsm_secondary.to_stats(),
            vsm_waiting: node.vsm_waiting.to_stats(),
            category,
            category_times: Self::group_category_times(&node.category_durations),
            vsm_properties,
            response_paths_known,
            first_send_paths_known,
            end_state_chances: chances,
            sum_of_end_state_chances: sum,
            path_tree_size: self.size(root),
            path_tree_depth: self.max_depth(root),
        }
    }
}

// ====================================================================== helpers

/// A node and one of its children, both mutable (they are different nodes).
fn two<'n, 'a>(nodes: &'n mut [Node<'a>], a: NodeId, b: NodeId) -> (&'n mut Node<'a>, &'n Node<'a>) {
    assert_ne!(a, b, "a node is not its own child");
    if a < b {
        let (left, right) = nodes.split_at_mut(b);
        (&mut left[a], &right[0])
    } else {
        let (left, right) = nodes.split_at_mut(a);
        (&mut right[0], &left[b])
    }
}

fn choice_chance(t: TransitionSnapshot<'_>) -> f64 {
    data::chance(&t, data::CHOICE_CHANCE).unwrap_or(data::DEFAULT_CHOICE_CHANCE)
}

fn number_of(text: &str) -> Option<f64> {
    java::parse_double(&text.replace(',', "."))
}

/// Upper tail P(Z > x) of the standard normal distribution (Abramowitz/Stegun 26.2.17), as in SiSi.
fn normal_upper_tail_chance(x: f64) -> f64 {
    let abs_x = x.abs();
    let mut result = 0.0;
    if abs_x < 37.0 {
        let t = 1.0 / (1.0 + 0.2316419 * abs_x);
        let mut polynomial = 1.330274429;
        polynomial = -1.821255978 + t * polynomial;
        polynomial = 1.781477937 + t * polynomial;
        polynomial = -0.356563782 + t * polynomial;
        polynomial = 0.31938153 + t * polynomial;
        polynomial *= t;
        #[allow(clippy::approx_constant)] // SiSi's value of pi, not f64::consts::PI
        let density = (-abs_x * abs_x / 2.0).exp() / (2.0 * 3.14159265358979f64).sqrt();
        result = density * polynomial;
    }
    if x < 0.0 { 1.0 - result } else { result }
}

/// The choice segment path a state is directly inside, if any.
fn choice_path_of(s: StateSnapshot<'_>) -> Option<StateSnapshot<'_>> {
    s.containing_state().filter(|c| c.kind() == StateKind::ChoiceSegmentPath)
}

/// The paths of a choice segment, in IRI order (an export does not keep Visio's list order).
fn choice_paths(segment: StateSnapshot<'_>) -> Vec<StateSnapshot<'_>> {
    segment.inner_states().into_iter().filter(|p| p.kind() == StateKind::ChoiceSegmentPath).collect()
}

fn next_choice_path(path: StateSnapshot<'_>) -> Option<StateSnapshot<'_>> {
    let segment = path.containing_state()?;
    let paths = choice_paths(segment);
    let i = paths.iter().position(|p| *p == path)?;
    paths.get(i + 1).copied()
}

/// Guard receive states are not classical waiting states.
fn is_guard_receive_state(s: StateSnapshot<'_>) -> bool {
    s.type_iris().iter().any(|t| t.ends_with("GuardReceiveState"))
}
