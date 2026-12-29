//! Snapshots: immutable plain copies of a process model for fast runtime use (port of alps.java.api's snapshot layer,
//! via alps.net.api).
//!
//! A snapshot holds elements that point to each other directly (`state.outgoing_transitions()`,
//! `transition.target()`, `transition.partner()`, ...): no RDF, no inference and no lookups in a graph. That is meant
//! for programs that read a model many times, such as a workflow engine or a simulator.

use std::collections::HashMap;
use std::fmt;
use std::ops::Deref;

use crate::internal::text::cmp_ordinal;
use crate::kinds::{AlpsTransitionType, BehaviorKind, StateKind, SubjectKind, TransitionKind};
use crate::state::{State, ViewType};
use crate::term::RdfTerm;
use crate::vocabulary::{alps, standard_pass as sp};

// ---------------------------------------------------------------- durations

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// A day-time duration with nanosecond precision, read like Java's `Duration.parse` and written like
/// `Duration.toString` (`PT2H30M`, `PT48H`, `PT1.5S`), so all PASS libraries agree on timeouts. It is held exactly
/// (as a 128-bit number of nanoseconds).
///
/// ```
/// use alps_api::DayTimeDuration;
/// let d = DayTimeDuration::parse("P1DT2H30M").unwrap();
/// assert_eq!(d.to_string(), "PT26H30M");
/// assert_eq!(DayTimeDuration::parse("PT1.5S").unwrap().milliseconds(), 1500.0);
/// assert!(DayTimeDuration::parse("P1M").is_none()); // a year-month duration
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DayTimeDuration {
    nanos: i128,
}

impl DayTimeDuration {
    /// A duration of so many nanoseconds.
    pub fn of_nanoseconds(nanoseconds: i128) -> Self {
        DayTimeDuration { nanos: nanoseconds }
    }

    /// The whole duration in nanoseconds.
    pub fn nanoseconds(&self) -> i128 {
        self.nanos
    }

    /// The duration in milliseconds (fractions of a millisecond kept as decimals).
    pub fn milliseconds(&self) -> f64 {
        self.nanos as f64 / 1e6
    }

    /// The duration in seconds.
    pub fn seconds(&self) -> f64 {
        self.nanos as f64 / 1e9
    }

    /// The duration as a [`std::time::Duration`]; `None` if it is negative or too long for one.
    pub fn to_std(&self) -> Option<std::time::Duration> {
        if self.nanos < 0 {
            return None;
        }
        let secs = u64::try_from(self.nanos / NANOS_PER_SECOND).ok()?;
        Some(std::time::Duration::new(secs, (self.nanos % NANOS_PER_SECOND) as u32))
    }

    /// A day-time duration (`PT5M`, `P1DT2H`); `None` if it cannot be read that way (year-month durations such as
    /// `P1M`, invalid values, or values Java's `Duration.parse` refuses because a number or a step of its arithmetic
    /// leaves the range of a long of seconds).
    pub fn parse(text: &str) -> Option<DayTimeDuration> {
        let b = text.as_bytes();
        let mut i = 0;
        let negative = match b.first() {
            Some(b'-') => {
                i += 1;
                true
            }
            Some(b'+') => {
                i += 1;
                false
            }
            _ => false,
        };
        if !matches!(b.get(i), Some(b'P' | b'p')) {
            return None;
        }
        i += 1;
        // a signed number: [-+]?[0-9]+
        fn number(b: &[u8], i: &mut usize) -> Option<(i128, bool)> {
            let start = *i;
            let mut j = *i;
            let minus = matches!(b.get(j), Some(b'-'));
            if matches!(b.get(j), Some(b'-' | b'+')) {
                j += 1;
            }
            let digits = j;
            let mut value: i128 = 0;
            while let Some(c) = b.get(j).filter(|c| c.is_ascii_digit()) {
                value = value.checked_mul(10)?.checked_add(i128::from(c - b'0'))?;
                j += 1;
            }
            if j == digits {
                *i = start;
                return None; // a sign without digits
            }
            *i = j;
            Some((if minus { -value } else { value }, minus))
        }
        let starts_number = |i: usize| matches!(b.get(i), Some(c) if c.is_ascii_digit() || *c == b'-' || *c == b'+');
        let mut days = None;
        if starts_number(i) {
            let n = number(b, &mut i)?;
            if !matches!(b.get(i), Some(b'D' | b'd')) {
                return None;
            }
            i += 1;
            days = Some(n.0);
        }
        let (mut hours, mut minutes, mut secs, mut fraction) = (None, None, None, None);
        let mut has_t = false;
        if matches!(b.get(i), Some(b'T' | b't')) {
            has_t = true;
            i += 1;
            while starts_number(i) {
                let (n, minus) = number(b, &mut i)?;
                match b.get(i) {
                    Some(b'H' | b'h') if hours.is_none() && minutes.is_none() && secs.is_none() => {
                        hours = Some(n);
                        i += 1;
                    }
                    Some(b'M' | b'm') if minutes.is_none() && secs.is_none() => {
                        minutes = Some(n);
                        i += 1;
                    }
                    Some(b'.' | b',' | b'S' | b's') if secs.is_none() => {
                        if matches!(b.get(i), Some(b'.' | b',')) {
                            i += 1;
                            let start = i;
                            while b.get(i).is_some_and(u8::is_ascii_digit) {
                                i += 1;
                            }
                            if i - start > 9 {
                                return None;
                            }
                            fraction = Some((&text[start..i], minus));
                        }
                        if !matches!(b.get(i), Some(b'S' | b's')) {
                            return None;
                        }
                        i += 1;
                        secs = Some(n);
                    }
                    _ => return None,
                }
            }
        }
        if i != b.len() {
            return None;
        }
        if days.is_none() && hours.is_none() && minutes.is_none() && secs.is_none() {
            return None;
        }
        if has_t && hours.is_none() && minutes.is_none() && secs.is_none() {
            return None; // "P1DT": a T must be followed by a part
        }
        // as Java's Duration.parse: no duration where a number or a step of its arithmetic leaves the range of a long
        // of seconds (FORMAT.md in alps.conformance)
        let long = |v: i128| (i128::from(i64::MIN)..=i128::from(i64::MAX)).contains(&v).then_some(v);
        let part = |v: Option<i128>, unit: i128| match v {
            Some(v) => long(long(v)? * unit),
            None => Some(0),
        };
        let seconds =
            long(part(days, 86400)? + long(part(hours, 3600)? + long(part(minutes, 60)? + part(secs, 1)?)?)?)?;
        let mut nanos: i128 = 0;
        if let Some((digits, minus)) = fraction
            && !digits.is_empty()
        {
            let padded = format!("{digits:0<9}");
            nanos = padded.parse().ok()?;
            if minus {
                nanos = -nanos;
            }
        }
        // ofSeconds(seconds, nanos)
        let (mut seconds, mut nanos) =
            (long(seconds + nanos.div_euclid(NANOS_PER_SECOND))?, nanos.rem_euclid(NANOS_PER_SECOND));
        if negative {
            // negated(): exact; the whole seconds, truncated, must fit a long; then ofSeconds
            let total = -(seconds * NANOS_PER_SECOND + nanos);
            let whole = long(total / NANOS_PER_SECOND)?; // truncates
            let rest = total - whole * NANOS_PER_SECOND;
            (seconds, nanos) = (long(whole + rest.div_euclid(NANOS_PER_SECOND))?, rest.rem_euclid(NANOS_PER_SECOND));
        }
        Some(DayTimeDuration { nanos: seconds * NANOS_PER_SECOND + nanos })
    }
}

/// The duration as Java's `Duration.toString` writes it: `PT26H30M`, `PT1.5S`, `PT0S`.
impl fmt::Display for DayTimeDuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.nanos;
        if n == 0 {
            return f.write_str("PT0S");
        }
        let sign = if n < 0 { "-" } else { "" };
        let abs = n.unsigned_abs();
        let per_second = NANOS_PER_SECOND as u128;
        let hours = abs / (3600 * per_second);
        let minutes = abs / (60 * per_second) % 60;
        let seconds = abs / per_second % 60;
        let fraction = abs % per_second;
        let mut text = String::from("PT");
        if hours != 0 {
            text.push_str(&format!("{sign}{hours}H"));
        }
        if minutes != 0 {
            text.push_str(&format!("{sign}{minutes}M"));
        }
        if seconds != 0 || fraction != 0 {
            text.push_str(&format!("{sign}{seconds}"));
            if fraction != 0 {
                let digits = format!("{fraction:09}");
                text.push('.');
                text.push_str(digits.trim_end_matches('0'));
            }
            text.push('S');
        }
        f.write_str(&text)
    }
}

// ---------------------------------------------------------------- the data

#[derive(Debug, Default)]
pub(crate) struct SubjectData {
    pub(crate) kind: Option<SubjectKind>,
    pub(crate) is_start_subject: bool,
    pub(crate) is_multi_subject: bool,
    pub(crate) is_abstract: bool,
    pub(crate) maximum_instances: Option<i32>,
    pub(crate) behaviors: Vec<usize>,
    pub(crate) base_behavior: Option<usize>,
    pub(crate) incoming: Vec<usize>,
    pub(crate) outgoing: Vec<usize>,
    pub(crate) referenced_subject: Option<usize>,
    pub(crate) extended_subject: Option<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct BehaviorData {
    pub(crate) kind: Option<BehaviorKind>,
    pub(crate) priority: Option<i32>,
    pub(crate) subject: Option<usize>,
    /// All subjects that list the behavior: an extension and the subject it extends may both do.
    pub(crate) owners: Vec<usize>,
    pub(crate) states: Vec<usize>,
    pub(crate) transitions: Vec<usize>,
    pub(crate) initial_state: Option<usize>,
    pub(crate) end_states: Vec<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct StateData {
    pub(crate) kind: Option<StateKind>,
    pub(crate) is_initial_state: bool,
    pub(crate) is_end_state: bool,
    pub(crate) function_specification_iri: Option<String>,
    pub(crate) behavior: Option<usize>,
    pub(crate) outgoing: Vec<usize>,
    pub(crate) incoming: Vec<usize>,
    pub(crate) macro_behavior: Option<usize>,
    pub(crate) inner_states: Vec<usize>,
    pub(crate) initial_inner_state: Option<usize>,
    pub(crate) containing_state: Option<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct TransitionData {
    pub(crate) kind: Option<TransitionKind>,
    pub(crate) alps_type: Option<AlpsTransitionType>,
    pub(crate) priority: Option<i32>,
    pub(crate) timeout: Option<String>,
    pub(crate) timeout_duration: Option<DayTimeDuration>,
    pub(crate) behavior: Option<usize>,
    pub(crate) source: Option<usize>,
    pub(crate) target: Option<usize>,
    pub(crate) message_type: Option<usize>,
    pub(crate) partner: Option<usize>,
    pub(crate) message_exchange: Option<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct MessageData {
    pub(crate) payload_iris: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct ExchangeData {
    pub(crate) sender: Option<usize>,
    pub(crate) receiver: Option<usize>,
    pub(crate) message_type: Option<usize>,
}

#[derive(Debug)]
pub(crate) enum Detail {
    Subject(SubjectData),
    Behavior(BehaviorData),
    State(StateData),
    Transition(TransitionData),
    Message(MessageData),
    Exchange(ExchangeData),
}

#[derive(Debug)]
pub(crate) struct ElementData {
    pub(crate) iri: String,
    pub(crate) id: Option<String>,
    pub(crate) comment: Option<String>,
    pub(crate) type_iris: Vec<String>,
    pub(crate) labels: Vec<(String, String)>,
    pub(crate) literals: Vec<(String, Vec<String>)>,
    pub(crate) detail: Detail,
}

impl ElementData {
    pub(crate) fn label(&self) -> Option<&str> {
        if let Some((_, v)) = self.labels.iter().find(|(k, _)| k == "en" || k.starts_with("en-")) {
            return Some(v);
        }
        if let Some((_, v)) = self.labels.iter().find(|(k, _)| k.is_empty()) {
            return Some(v);
        }
        self.labels.first().map(|(_, v)| v.as_str())
    }

    pub(crate) fn value(&self, property_iri: &str) -> Option<&str> {
        self.literals.iter().find(|(p, _)| p == property_iri).and_then(|(_, v)| v.first()).map(String::as_str)
    }

    pub(crate) fn name(&self) -> &str {
        match &self.id {
            Some(id) => id,
            None => short_name(&self.iri),
        }
    }
}

/// The part after the last '#' or '/', unless that is empty (then the whole IRI).
fn short_name(iri: &str) -> &str {
    match iri.rfind(['#', '/']) {
        Some(cut) if cut < iri.len() - 1 => &iri[cut + 1..],
        _ => iri,
    }
}

// ---------------------------------------------------------------- the snapshot

/// An immutable copy of one process model. Create one with [`ProcessModel::snapshot`](crate::ProcessModel::snapshot).
///
/// It copies subjects, behaviors, states, transitions (with what their conditions say), message specifications and
/// message exchanges, each with its ID, labels, comment, stated types and literal values. It does not change when
/// the document changes afterwards: take a new snapshot then. Lists are sorted by IRI, so the same model always gives
/// the same order. Layers are flattened: the snapshot holds the elements of all layers of the model. Links to
/// elements outside the model are left empty (`None`). A snapshot is `Send` and `Sync`.
///
/// The elements are views that borrow the snapshot ([`SubjectSnapshot`], [`StateSnapshot`], ...); they are `Copy`.
///
/// ```no_run
/// # fn main() -> alps_api::Result<()> {
/// let doc = alps_api::PassDocument::load("order-process.owl")?;
/// let snap = doc.process_models()[0].snapshot();
/// for s in snap.subjects() {
///     for st in s.base_behavior().map(|b| b.states()).unwrap_or_default() {
///         for t in st.outgoing_transitions() {
///             println!("{} {} -> {:?}", s.name(), st.name(), t.target().map(|x| x.name()));
///         }
///     }
/// }
/// # Ok(())
/// # }
/// ```
pub struct ProcessSnapshot {
    iri: String,
    id: Option<String>,
    pub(crate) elements: Vec<ElementData>,
    by_iri: HashMap<String, usize>,
    subjects: Vec<usize>,
    start_subjects: Vec<usize>,
    messages: Vec<usize>,
    exchanges: Vec<usize>,
}

impl ProcessSnapshot {
    /// Copies a model in two passes: first every element, then the links between them.
    pub(crate) fn build(state: &State, model: &RdfTerm) -> ProcessSnapshot {
        let views = |v: ViewType| -> Vec<RdfTerm> {
            match v {
                ViewType::Subject => state.model_elements(model, |v| v == ViewType::Subject),
                ViewType::SubjectBehavior => state.model_elements(model, |v| v == ViewType::SubjectBehavior),
                ViewType::State => state.model_elements(model, |v| v == ViewType::State),
                ViewType::Transition => state.model_elements(model, |v| v == ViewType::Transition),
                ViewType::MessageSpecification => state.model_elements(model, |v| v == ViewType::MessageSpecification),
                _ => state.model_elements(model, |v| v == ViewType::MessageExchange),
            }
        };
        let kinds = [
            ViewType::Subject,
            ViewType::SubjectBehavior,
            ViewType::State,
            ViewType::Transition,
            ViewType::MessageSpecification,
            ViewType::MessageExchange,
        ];
        let mut elements: Vec<ElementData> = Vec::new();
        let mut by_iri: HashMap<String, usize> = HashMap::new();
        // per kind: the index of each node's element, if it was copied as that kind
        let mut of_kind: Vec<HashMap<String, usize>> = vec![HashMap::new(); kinds.len()];
        let mut nodes: Vec<(usize, RdfTerm)> = Vec::new();
        for (k, &kind) in kinds.iter().enumerate() {
            for node in views(kind) {
                let iri = node.value().to_string();
                if by_iri.contains_key(&iri) {
                    continue; // an element with two kinds keeps the first
                }
                let detail = match kind {
                    ViewType::Subject => Detail::Subject(SubjectData {
                        kind: Some(state.subject_kind(&node)),
                        is_start_subject: state.is_start_subject(&node),
                        is_multi_subject: state.is(&node, sp::MultiSubject),
                        is_abstract: state.is(&node, alps::AbstractSubject),
                        maximum_instances: state.maximum_instances(&node),
                        ..Default::default()
                    }),
                    ViewType::SubjectBehavior => Detail::Behavior(BehaviorData {
                        kind: Some(state.behavior_kind(&node)),
                        priority: state.priority(&node),
                        ..Default::default()
                    }),
                    ViewType::State => Detail::State(StateData {
                        kind: Some(state.state_kind(&node)),
                        is_initial_state: state.is_initial_state(&node),
                        is_end_state: state.is_end_state(&node),
                        function_specification_iri: state.function_specification(&node).map(|f| f.value().to_string()),
                        ..Default::default()
                    }),
                    ViewType::Transition => {
                        let timeout = state.transition_timeout(&node);
                        Detail::Transition(TransitionData {
                            kind: Some(state.transition_kind(&node)),
                            alps_type: Some(state.alps_type(&node)),
                            priority: state.priority(&node),
                            timeout_duration: timeout.as_deref().and_then(DayTimeDuration::parse),
                            timeout,
                            ..Default::default()
                        })
                    }
                    ViewType::MessageSpecification => Detail::Message(MessageData {
                        payload_iris: state.payloads(&node).iter().map(|p| p.value().to_string()).collect(),
                    }),
                    _ => Detail::Exchange(ExchangeData::default()),
                };
                let index = elements.len();
                elements.push(ElementData {
                    iri: iri.clone(),
                    id: state.string_of(&node, sp::hasModelComponentID),
                    comment: state.string_of(&node, sp::hasModelComponentComment),
                    type_iris: state.type_iris(&node),
                    labels: state.labels(&node),
                    literals: state.literals(&node),
                    detail,
                });
                by_iri.insert(iri.clone(), index);
                of_kind[k].insert(iri, index);
                nodes.push((k, node));
            }
        }
        let all = |k: usize, list: Vec<RdfTerm>| -> Vec<usize> { sorted(&elements, found(&of_kind[k], &list)) };
        let one = |k: usize, node: Option<RdfTerm>| -> Option<usize> {
            node.and_then(|n| of_kind[k].get(n.value()).copied())
        };
        let (subject, behavior, st, transition, message, exchange) = (0, 1, 2, 3, 4, 5);
        let mut links: Vec<(usize, Detail)> = Vec::new();
        for (k, node) in &nodes {
            let index = of_kind[*k][node.value()];
            let detail = match *k {
                0 => Detail::Subject(SubjectData {
                    behaviors: all(behavior, state.behaviors(node)),
                    base_behavior: one(behavior, state.base_behavior(node)),
                    incoming: all(exchange, state.incoming_exchanges(node)),
                    outgoing: all(exchange, state.outgoing_exchanges(node)),
                    referenced_subject: one(subject, state.referenced_subject(node)),
                    extended_subject: one(subject, state.extended_subject(node)),
                    ..Default::default()
                }),
                1 => Detail::Behavior(BehaviorData {
                    subject: one(subject, state.behavior_subject(node)),
                    owners: all(subject, state.behavior_owners(node)),
                    states: all(st, state.states(node)),
                    transitions: all(transition, state.transitions(node)),
                    initial_state: one(st, state.initial_state(node)),
                    end_states: all(st, state.end_states(node)),
                    ..Default::default()
                }),
                2 => Detail::State(StateData {
                    behavior: one(behavior, state.enclosing_behavior(node)),
                    outgoing: all(transition, state.outgoing_transitions(node)),
                    incoming: all(transition, state.incoming_transitions(node)),
                    macro_behavior: one(behavior, state.macro_behavior(node)),
                    inner_states: all(st, state.inner_states(node)),
                    initial_inner_state: one(st, state.initial_inner_state(node)),
                    containing_state: one(
                        st,
                        state.containers(node).into_iter().find(|c| state.view(c) == ViewType::State),
                    ),
                    ..Default::default()
                }),
                3 => Detail::Transition(TransitionData {
                    behavior: one(behavior, state.enclosing_behavior(node)),
                    source: one(st, state.source(node)),
                    target: one(st, state.target(node)),
                    message_type: one(message, state.transition_message_type(node)),
                    partner: one(subject, state.transition_partner(node)),
                    message_exchange: one(exchange, state.condition(node).and_then(|c| state.condition_exchange(&c))),
                    ..Default::default()
                }),
                4 => continue,
                _ => Detail::Exchange(ExchangeData {
                    sender: one(subject, state.exchange_sender(node)),
                    receiver: one(subject, state.exchange_receiver(node)),
                    message_type: one(message, state.exchange_message_type(node)),
                }),
            };
            links.push((index, detail));
        }
        for (index, links) in links {
            match (&mut elements[index].detail, links) {
                (Detail::Subject(d), Detail::Subject(l)) => {
                    d.behaviors = l.behaviors;
                    d.base_behavior = l.base_behavior;
                    d.incoming = l.incoming;
                    d.outgoing = l.outgoing;
                    d.referenced_subject = l.referenced_subject;
                    d.extended_subject = l.extended_subject;
                }
                (Detail::Behavior(d), Detail::Behavior(l)) => {
                    d.subject = l.subject;
                    d.owners = l.owners;
                    d.states = l.states;
                    d.transitions = l.transitions;
                    d.initial_state = l.initial_state;
                    d.end_states = l.end_states;
                }
                (Detail::State(d), Detail::State(l)) => {
                    d.behavior = l.behavior;
                    d.outgoing = l.outgoing;
                    d.incoming = l.incoming;
                    d.macro_behavior = l.macro_behavior;
                    d.inner_states = l.inner_states;
                    d.initial_inner_state = l.initial_inner_state;
                    d.containing_state = l.containing_state;
                }
                (Detail::Transition(d), Detail::Transition(l)) => {
                    d.behavior = l.behavior;
                    d.source = l.source;
                    d.target = l.target;
                    d.message_type = l.message_type;
                    d.partner = l.partner;
                    d.message_exchange = l.message_exchange;
                }
                (Detail::Exchange(d), Detail::Exchange(l)) => *d = l,
                _ => {}
            }
        }
        let of = |k: usize| -> Vec<usize> { sorted(&elements, of_kind[k].values().copied().collect()) };
        let subjects = of(subject);
        let messages = of(message);
        let exchanges = of(exchange);
        let start_subjects = sorted(&elements, found(&of_kind[subject], &state.start_subjects(model)));
        ProcessSnapshot {
            iri: model.value().to_string(),
            id: state.string_of(model, sp::hasModelComponentID),
            elements,
            by_iri,
            subjects,
            start_subjects,
            messages,
            exchanges,
        }
    }

    /// The model's IRI.
    pub fn iri(&self) -> &str {
        &self.iri
    }

    /// The model's ID.
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// All subjects of the model.
    pub fn subjects(&self) -> Vec<SubjectSnapshot<'_>> {
        self.subjects.iter().map(|&i| SubjectSnapshot(self.at(i))).collect()
    }

    /// The subjects an instance of the process starts with.
    pub fn start_subjects(&self) -> Vec<SubjectSnapshot<'_>> {
        self.start_subjects.iter().map(|&i| SubjectSnapshot(self.at(i))).collect()
    }

    /// All message specifications of the model.
    pub fn message_specifications(&self) -> Vec<MessageSpecificationSnapshot<'_>> {
        self.messages.iter().map(|&i| MessageSpecificationSnapshot(self.at(i))).collect()
    }

    /// All message exchanges of the model.
    pub fn message_exchanges(&self) -> Vec<MessageExchangeSnapshot<'_>> {
        self.exchanges.iter().map(|&i| MessageExchangeSnapshot(self.at(i))).collect()
    }

    /// How many elements the snapshot holds.
    pub fn size(&self) -> usize {
        self.elements.len()
    }

    /// Any element of the snapshot by IRI; cast it with [`ElementSnapshot::as_state`] and the like.
    pub fn element(&self, iri: &str) -> Option<ElementSnapshot<'_>> {
        self.by_iri.get(iri).map(|&i| self.at(i))
    }

    /// The subject with the given ID.
    pub fn subject(&self, id: &str) -> Option<SubjectSnapshot<'_>> {
        self.subjects().into_iter().find(|s| s.id() == Some(id))
    }

    /// The message specification with the given ID.
    pub fn message_specification(&self, id: &str) -> Option<MessageSpecificationSnapshot<'_>> {
        self.message_specifications().into_iter().find(|m| m.id() == Some(id))
    }

    /// The receive transitions that can take the message a send transition sends: in the behaviors of its receiver,
    /// receiving the same message from the sending subject (or from any sender, if they name none).
    pub fn matching_receives<'a>(&'a self, send: &TransitionSnapshot<'a>) -> Vec<TransitionSnapshot<'a>> {
        self.counterparts(send, TransitionKind::Receive)
    }

    /// The send transitions whose message a receive transition can take (see
    /// [`matching_receives`](Self::matching_receives)).
    pub fn matching_sends<'a>(&'a self, receive: &TransitionSnapshot<'a>) -> Vec<TransitionSnapshot<'a>> {
        self.counterparts(receive, TransitionKind::Send)
    }

    fn counterparts<'a>(&'a self, t: &TransitionSnapshot<'a>, kind: TransitionKind) -> Vec<TransitionSnapshot<'a>> {
        let own = t.behavior().map(|b| b.owners()).unwrap_or_default();
        let (Some(partner), Some(message)) = (t.partner(), t.message_type()) else {
            return Vec::new();
        };
        if own.is_empty() {
            return Vec::new();
        }
        let mut result = Vec::new();
        for b in partner.behaviors() {
            for other in b.transitions() {
                if other.kind() == kind
                    && other.message_type() == Some(message)
                    && other.partner().is_none_or(|p| own.iter().any(|s| same_subject(p, *s)))
                {
                    result.push(other);
                }
            }
        }
        result
    }

    pub(crate) fn at(&self, index: usize) -> ElementSnapshot<'_> {
        ElementSnapshot { snap: self, index }
    }
}

fn same_subject(a: SubjectSnapshot<'_>, b: SubjectSnapshot<'_>) -> bool {
    a == b || a.referenced_subject() == Some(b) || b.referenced_subject() == Some(a)
}

fn found(of_kind: &HashMap<String, usize>, nodes: &[RdfTerm]) -> Vec<usize> {
    let mut v: Vec<usize> = nodes.iter().filter_map(|n| of_kind.get(n.value()).copied()).collect();
    v.dedup();
    v
}

fn sorted(elements: &[ElementData], mut list: Vec<usize>) -> Vec<usize> {
    list.sort_by(|&a, &b| cmp_ordinal(&elements[a].iri, &elements[b].iri));
    list.dedup();
    list
}

/// `ProcessSnapshot id (n subjects, m elements)`.
impl fmt::Display for ProcessSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ProcessSnapshot {} ({} subjects, {} elements)",
            self.id.as_deref().unwrap_or(&self.iri),
            self.subjects.len(),
            self.elements.len()
        )
    }
}

impl fmt::Debug for ProcessSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

// ---------------------------------------------------------------- the element views

/// What every element of a snapshot has: a copy of the element's basic data. The typed views
/// ([`StateSnapshot`], ...) dereference to it.
#[derive(Clone, Copy)]
pub struct ElementSnapshot<'a> {
    snap: &'a ProcessSnapshot,
    index: usize,
}

impl<'a> ElementSnapshot<'a> {
    pub(crate) fn data(&self) -> &'a ElementData {
        &self.snap.elements[self.index]
    }

    /// The snapshot the element belongs to.
    pub fn snapshot(&self) -> &'a ProcessSnapshot {
        self.snap
    }

    /// The element's IRI.
    pub fn iri(&self) -> &'a str {
        &self.data().iri
    }

    /// The model component ID (hasModelComponentID).
    pub fn id(&self) -> Option<&'a str> {
        self.data().id.as_deref()
    }

    /// The hasModelComponentComment value.
    pub fn comment(&self) -> Option<&'a str> {
        self.data().comment.as_deref()
    }

    /// The types stated in the model (not inferred ones), sorted.
    pub fn type_iris(&self) -> &'a [String] {
        &self.data().type_iris
    }

    /// The label to show: English if present, else untagged, else any (the rule of
    /// [`PassElement::label`](crate::PassElement::label)); `None` without labels.
    pub fn label(&self) -> Option<&'a str> {
        self.data().label()
    }

    /// All labels as (language tag, text), "" for untagged, sorted by language.
    pub fn labels(&self) -> &'a [(String, String)] {
        &self.data().labels
    }

    /// All literal values stated for the element, as (property IRI, values), both sorted; such as SimpleSim values.
    pub fn literals(&self) -> &'a [(String, Vec<String>)] {
        &self.data().literals
    }

    /// The first (smallest) literal value of a property.
    pub fn value(&self, property_iri: &str) -> Option<&'a str> {
        self.data().value(property_iri)
    }

    /// The ID if there is one, else the last part of the IRI: a short name for messages and logs.
    pub fn name(&self) -> &'a str {
        self.data().name()
    }

    /// The element as a subject, if it is one.
    pub fn as_subject(&self) -> Option<SubjectSnapshot<'a>> {
        matches!(self.data().detail, Detail::Subject(_)).then_some(SubjectSnapshot(*self))
    }

    /// The element as a subject behavior, if it is one.
    pub fn as_behavior(&self) -> Option<SubjectBehaviorSnapshot<'a>> {
        matches!(self.data().detail, Detail::Behavior(_)).then_some(SubjectBehaviorSnapshot(*self))
    }

    /// The element as a state, if it is one.
    pub fn as_state(&self) -> Option<StateSnapshot<'a>> {
        matches!(self.data().detail, Detail::State(_)).then_some(StateSnapshot(*self))
    }

    /// The element as a transition, if it is one.
    pub fn as_transition(&self) -> Option<TransitionSnapshot<'a>> {
        matches!(self.data().detail, Detail::Transition(_)).then_some(TransitionSnapshot(*self))
    }

    /// The element as a message specification, if it is one.
    pub fn as_message_specification(&self) -> Option<MessageSpecificationSnapshot<'a>> {
        matches!(self.data().detail, Detail::Message(_)).then_some(MessageSpecificationSnapshot(*self))
    }

    /// The element as a message exchange, if it is one.
    pub fn as_message_exchange(&self) -> Option<MessageExchangeSnapshot<'a>> {
        matches!(self.data().detail, Detail::Exchange(_)).then_some(MessageExchangeSnapshot(*self))
    }

    fn kind_name(&self) -> &'static str {
        match self.data().detail {
            Detail::Subject(_) => "Subject",
            Detail::Behavior(_) => "SubjectBehavior",
            Detail::State(_) => "State",
            Detail::Transition(_) => "Transition",
            Detail::Message(_) => "MessageSpecification",
            Detail::Exchange(_) => "MessageExchange",
        }
    }

    fn list<T>(&self, list: &'a [usize], wrap: fn(ElementSnapshot<'a>) -> T) -> Vec<T> {
        list.iter().map(|&i| wrap(self.snap.at(i))).collect()
    }

    fn one<T>(&self, index: Option<usize>, wrap: fn(ElementSnapshot<'a>) -> T) -> Option<T> {
        index.map(|i| wrap(self.snap.at(i)))
    }
}

/// Elements are equal when they are the same element of the same snapshot.
impl PartialEq for ElementSnapshot<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.snap, other.snap) && self.index == other.index
    }
}

impl Eq for ElementSnapshot<'_> {}

impl std::hash::Hash for ElementSnapshot<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

/// The kind and the name, e.g. `State A`.
impl fmt::Display for ElementSnapshot<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind_name(), self.name())
    }
}

impl fmt::Debug for ElementSnapshot<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} <{}>", self.kind_name(), self.iri())
    }
}

macro_rules! snapshot_view {
    ($(#[$meta:meta])* $name:ident, $variant:ident, $data:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name<'a>(pub(crate) ElementSnapshot<'a>);

        impl<'a> Deref for $name<'a> {
            type Target = ElementSnapshot<'a>;

            fn deref(&self) -> &ElementSnapshot<'a> {
                &self.0
            }
        }

        impl<'a> $name<'a> {
            /// The generic element.
            pub fn as_element(&self) -> ElementSnapshot<'a> {
                self.0
            }

            pub(crate) fn d(&self) -> &'a $data {
                match &self.0.data().detail {
                    Detail::$variant(d) => d,
                    _ => unreachable!("a view of the wrong kind"),
                }
            }
        }

        /// The kind and the name, e.g. `State A`.
        impl fmt::Display for $name<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl fmt::Debug for $name<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.0, f)
            }
        }
    };
}

snapshot_view!(
    /// A subject in a snapshot.
    SubjectSnapshot,
    Subject,
    SubjectData
);
snapshot_view!(
    /// A subject behavior in a snapshot.
    SubjectBehaviorSnapshot,
    Behavior,
    BehaviorData
);
snapshot_view!(
    /// A state in a snapshot.
    StateSnapshot,
    State,
    StateData
);
snapshot_view!(
    /// A transition in a snapshot, with what its condition says.
    TransitionSnapshot,
    Transition,
    TransitionData
);
snapshot_view!(
    /// A message specification (a message type) in a snapshot.
    MessageSpecificationSnapshot,
    Message,
    MessageData
);
snapshot_view!(
    /// A message exchange in a snapshot.
    MessageExchangeSnapshot,
    Exchange,
    ExchangeData
);

impl<'a> SubjectSnapshot<'a> {
    /// The subject's kind.
    pub fn kind(&self) -> SubjectKind {
        self.d().kind.unwrap_or(SubjectKind::Other)
    }

    /// Whether it is a start subject.
    pub fn is_start_subject(&self) -> bool {
        self.d().is_start_subject
    }

    /// Whether it is a MultiSubject.
    pub fn is_multi_subject(&self) -> bool {
        self.d().is_multi_subject
    }

    /// Whether it is an ALPS AbstractSubject.
    pub fn is_abstract(&self) -> bool {
        self.d().is_abstract
    }

    /// The maximum number of instances, if the model states one.
    pub fn maximum_instances(&self) -> Option<i32> {
        self.d().maximum_instances
    }

    /// All behaviors of the subject: base, guard, macro and extension behaviors.
    pub fn behaviors(&self) -> Vec<SubjectBehaviorSnapshot<'a>> {
        self.0.list(&self.d().behaviors, SubjectBehaviorSnapshot)
    }

    /// The behavior the subject starts in.
    pub fn base_behavior(&self) -> Option<SubjectBehaviorSnapshot<'a>> {
        self.0.one(self.d().base_behavior, SubjectBehaviorSnapshot)
    }

    /// Message exchanges in which this subject is the receiver.
    pub fn incoming_message_exchanges(&self) -> Vec<MessageExchangeSnapshot<'a>> {
        self.0.list(&self.d().incoming, MessageExchangeSnapshot)
    }

    /// Message exchanges in which this subject is the sender.
    pub fn outgoing_message_exchanges(&self) -> Vec<MessageExchangeSnapshot<'a>> {
        self.0.list(&self.d().outgoing, MessageExchangeSnapshot)
    }

    /// For an interface subject: the fully specified subject it stands for, if it is in the same snapshot.
    pub fn referenced_subject(&self) -> Option<SubjectSnapshot<'a>> {
        self.0.one(self.d().referenced_subject, SubjectSnapshot)
    }

    /// For a subject extension (ALPS): the subject it extends, if it is in the same snapshot.
    pub fn extended_subject(&self) -> Option<SubjectSnapshot<'a>> {
        self.0.one(self.d().extended_subject, SubjectSnapshot)
    }
}

impl<'a> SubjectBehaviorSnapshot<'a> {
    /// The behavior's kind.
    pub fn kind(&self) -> BehaviorKind {
        self.d().kind.unwrap_or(BehaviorKind::Other)
    }

    /// The priority number, if the model states one.
    pub fn priority(&self) -> Option<i32> {
        self.d().priority
    }

    /// The subject the behavior belongs to (the extension, if the subject it extends lists the behavior too).
    pub fn subject(&self) -> Option<SubjectSnapshot<'a>> {
        self.0.one(self.d().subject, SubjectSnapshot)
    }

    /// All subjects that list the behavior: an extension and the subject it extends may both do.
    fn owners(&self) -> Vec<SubjectSnapshot<'a>> {
        self.0.list(&self.d().owners, SubjectSnapshot)
    }

    /// The states of the behavior.
    pub fn states(&self) -> Vec<StateSnapshot<'a>> {
        self.0.list(&self.d().states, StateSnapshot)
    }

    /// The transitions of the behavior.
    pub fn transitions(&self) -> Vec<TransitionSnapshot<'a>> {
        self.0.list(&self.d().transitions, TransitionSnapshot)
    }

    /// Where an instance of the behavior starts.
    pub fn initial_state(&self) -> Option<StateSnapshot<'a>> {
        self.0.one(self.d().initial_state, StateSnapshot)
    }

    /// The end states.
    pub fn end_states(&self) -> Vec<StateSnapshot<'a>> {
        self.0.list(&self.d().end_states, StateSnapshot)
    }

    /// The state with the given ID.
    pub fn state(&self, id: &str) -> Option<StateSnapshot<'a>> {
        self.states().into_iter().find(|s| s.id() == Some(id))
    }
}

impl<'a> StateSnapshot<'a> {
    /// The state's kind.
    pub fn kind(&self) -> StateKind {
        self.d().kind.unwrap_or(StateKind::Other)
    }

    /// Whether it is the initial state of its behavior.
    pub fn is_initial_state(&self) -> bool {
        self.d().is_initial_state
    }

    /// Whether it is an end state.
    pub fn is_end_state(&self) -> bool {
        self.d().is_end_state
    }

    /// The IRI of the state's function specification (what a do state does), if any.
    pub fn function_specification_iri(&self) -> Option<&'a str> {
        self.d().function_specification_iri.as_deref()
    }

    /// The behavior the state belongs to.
    pub fn behavior(&self) -> Option<SubjectBehaviorSnapshot<'a>> {
        self.0.one(self.d().behavior, SubjectBehaviorSnapshot)
    }

    /// Transitions leaving this state: the choices an instance in this state has.
    pub fn outgoing_transitions(&self) -> Vec<TransitionSnapshot<'a>> {
        self.0.list(&self.d().outgoing, TransitionSnapshot)
    }

    /// Transitions entering this state.
    pub fn incoming_transitions(&self) -> Vec<TransitionSnapshot<'a>> {
        self.0.list(&self.d().incoming, TransitionSnapshot)
    }

    /// For a macro state: the macro behavior it runs, if it is in the same snapshot.
    pub fn macro_behavior(&self) -> Option<SubjectBehaviorSnapshot<'a>> {
        self.0.one(self.d().macro_behavior, SubjectBehaviorSnapshot)
    }

    /// States inside this one (the paths of a choice segment, the states of a path or group state).
    pub fn inner_states(&self) -> Vec<StateSnapshot<'a>> {
        self.0.list(&self.d().inner_states, StateSnapshot)
    }

    /// For a choice segment path: the state its inner flow starts in.
    pub fn initial_inner_state(&self) -> Option<StateSnapshot<'a>> {
        self.0.one(self.d().initial_inner_state, StateSnapshot)
    }

    /// The state this one is inside (a choice segment path, choice segment or group state), if any.
    pub fn containing_state(&self) -> Option<StateSnapshot<'a>> {
        self.0.one(self.d().containing_state, StateSnapshot)
    }

    /// Whether it is a send state.
    pub fn is_send(&self) -> bool {
        self.kind() == StateKind::Send
    }

    /// Whether it is a receive state.
    pub fn is_receive(&self) -> bool {
        self.kind() == StateKind::Receive
    }

    /// Whether it is a do state.
    pub fn is_do(&self) -> bool {
        self.kind() == StateKind::Do
    }
}

impl<'a> TransitionSnapshot<'a> {
    /// The transition's kind.
    pub fn kind(&self) -> TransitionKind {
        self.d().kind.unwrap_or(TransitionKind::Other)
    }

    /// The ALPS transition type.
    pub fn alps_type(&self) -> AlpsTransitionType {
        self.d().alps_type.unwrap_or(AlpsTransitionType::None)
    }

    /// The priority number, if the model states one.
    pub fn priority(&self) -> Option<i32> {
        self.d().priority
    }

    /// For a time transition: the timeout as written in the model (an ISO 8601 duration or a date).
    pub fn timeout(&self) -> Option<&'a str> {
        self.d().timeout.as_deref()
    }

    /// The timeout as a duration, if it is a day-time duration (`PT5M`, `P1DT2H`); `None` for year-month durations
    /// (`P1M`) and values that are no duration.
    pub fn timeout_duration(&self) -> Option<DayTimeDuration> {
        self.d().timeout_duration
    }

    /// The behavior the transition belongs to.
    pub fn behavior(&self) -> Option<SubjectBehaviorSnapshot<'a>> {
        self.0.one(self.d().behavior, SubjectBehaviorSnapshot)
    }

    /// The source state.
    pub fn source(&self) -> Option<StateSnapshot<'a>> {
        self.0.one(self.d().source, StateSnapshot)
    }

    /// The target state.
    pub fn target(&self) -> Option<StateSnapshot<'a>> {
        self.0.one(self.d().target, StateSnapshot)
    }

    /// For a send or receive transition: the message sent or received.
    pub fn message_type(&self) -> Option<MessageSpecificationSnapshot<'a>> {
        self.0.one(self.d().message_type, MessageSpecificationSnapshot)
    }

    /// For a send transition the receiver, for a receive transition the sender.
    pub fn partner(&self) -> Option<SubjectSnapshot<'a>> {
        self.0.one(self.d().partner, SubjectSnapshot)
    }

    /// The message exchange the condition refers to, if it states one.
    pub fn message_exchange(&self) -> Option<MessageExchangeSnapshot<'a>> {
        self.0.one(self.d().message_exchange, MessageExchangeSnapshot)
    }

    /// Whether it is a send transition.
    pub fn is_send(&self) -> bool {
        self.kind() == TransitionKind::Send
    }

    /// Whether it is a receive transition.
    pub fn is_receive(&self) -> bool {
        self.kind() == TransitionKind::Receive
    }
}

impl<'a> MessageSpecificationSnapshot<'a> {
    /// The IRIs of the message's payload descriptions.
    pub fn payload_iris(&self) -> &'a [String] {
        &self.d().payload_iris
    }
}

impl<'a> MessageExchangeSnapshot<'a> {
    /// The sending subject.
    pub fn sender(&self) -> Option<SubjectSnapshot<'a>> {
        self.0.one(self.d().sender, SubjectSnapshot)
    }

    /// The receiving subject.
    pub fn receiver(&self) -> Option<SubjectSnapshot<'a>> {
        self.0.one(self.d().receiver, SubjectSnapshot)
    }

    /// The message type.
    pub fn message_type(&self) -> Option<MessageSpecificationSnapshot<'a>> {
        self.0.one(self.d().message_type, MessageSpecificationSnapshot)
    }
}
