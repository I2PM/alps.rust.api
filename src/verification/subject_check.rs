//! The subject level: which subject implements which, and the messages between them (rules M2, M6, S1 to S10).

use std::collections::{BTreeMap, HashSet};

use super::additional_guards::{check_places, check_without_behavior};
use super::behavior_check::{BehaviorCheck, states};
use super::context::{Context, implemented, is_provided, sided};
use super::exchange::{Exchange, ExchangeType, element};
use super::finding::{Mode, Severity};
use super::groups::{Groups, SubjectMap, contains};
use super::guard::{Guard, GuardStatus};
use super::linked_set::LinkedSet;
use super::messages::Match;
use super::names::{all_quoted, quoted};
use crate::element::{ElementView, ModelLayer, PassElement, ProcessModel, State, Subject, SubjectBehavior};
use crate::kinds::{BehaviorKind, StateKind, SubjectKind};
use crate::sisi::java::OrderedMap;
use crate::vocabulary::{alps, standard_pass as sp};

/// A communication channel or restriction between two subjects.
struct Pair {
    element: PassElement,
    one: String,
    other: String,
}

impl Pair {
    fn connects(&self, a: &str, b: &str) -> bool {
        self.one == a && self.other == b || self.one == b && self.other == a
    }
}

pub(super) struct SubjectCheck<'a> {
    context: &'a Context,
    x_subjects: OrderedMap<String, Subject>,
    y_subjects: Vec<Subject>,
    groups: Groups,
    x_exchanges: Vec<Exchange>,
    /// With one exchange for every subject in a group.
    y_exchanges: Vec<Exchange>,
    restrictions: Vec<Pair>,
    channels: Vec<Pair>,
}

/// Whether a subject only provides a macro or guard. Visio writes such extensions as plain extensions.
pub(super) fn is_provider(s: &Subject) -> bool {
    match s.kind() {
        SubjectKind::MacroExtension | SubjectKind::StandAloneMacro | SubjectKind::GuardExtension => true,
        SubjectKind::Extension => {
            let own = s.behaviors();
            !own.is_empty() && own.iter().all(is_provided)
        }
        _ => false,
    }
}

pub(super) fn main_behavior(s: &Subject) -> Option<SubjectBehavior> {
    let is_main = |b: &SubjectBehavior| matches!(b.kind(), BehaviorKind::Base | BehaviorKind::Other);
    s.base_behavior().or_else(|| s.behaviors().into_iter().find(is_main))
}

/// The main behavior, if it has states.
fn filled_behavior(s: &Subject) -> Option<SubjectBehavior> {
    main_behavior(s).filter(|b| !states(b).is_empty())
}

/// Whether Y describes what this subject does; an interface subject says it does not (M6).
fn is_described(y: &Subject) -> bool {
    y.kind() != SubjectKind::Interface && !Groups::is_group(y)
}

fn is_multi(s: &Subject) -> bool {
    s.is_multi_subject() || s.maximum_instances().unwrap_or(0) > 1
}

fn is_single(s: &Subject) -> bool {
    !is_multi(s) && (s.has_type(sp::SingleSubject) || s.maximum_instances().unwrap_or(0) == 1)
}

fn begins_with_receive(y: &Subject) -> Option<State> {
    main_behavior(y)?.initial_state().filter(|s| s.kind() == StateKind::Receive)
}

/// The subjects of a model, also those that are only listed in a group.
fn subjects(model: &ProcessModel) -> LinkedSet<Subject> {
    let own = model.subjects();
    let inside: Vec<Subject> = own.iter().flat_map(|s| Groups::content(s)).collect();
    own.into_iter().chain(inside).collect()
}

/// The subject an exchange belongs to: for a macro or guard extension the one it extends.
fn owner(e: PassElement) -> PassElement {
    let extended = e.cast::<Subject>().filter(is_provider).and_then(|s| s.extended_subject());
    extended.map_or(e, |s| element(&s))
}

/// The behaviors and all macros they call, directly or through other macros. A macro counts only if it is called.
fn with_macros(behaviors: Vec<SubjectBehavior>) -> LinkedSet<SubjectBehavior> {
    behaviors.iter().filter(|b| b.kind() != BehaviorKind::Macro).flat_map(Guard::with_macros).collect()
}

/// Of two answers, the one that says more: yes, then unknown.
fn better(best: Match, m: Match) -> Match {
    if m == Match::Yes || best == Match::No { m } else { best }
}

/// Runs all checks of a specification and an implementing model.
pub(super) fn run(context: &Context) {
    context.check_support(&context.x, true);
    context.check_support(&context.y, false);
    context.check_links();
    context.check_calls();
    context.check_provided_links();
    check_priorities(context, true);
    check_priorities(context, false);
    check_deactivated(context, true);
    check_deactivated(context, false);
    context.messages.check_parents(context);
    let mut x_subjects = OrderedMap::new();
    for s in subjects(&context.x).into_iter().filter(|s| is_supported(context, s, true)) {
        x_subjects.set(s.iri().to_string(), s);
    }
    let y_subjects: Vec<Subject> =
        subjects(&context.y).into_iter().filter(|s| is_supported(context, s, false)).collect();
    let mut linked = SubjectMap::new();
    for x in x_subjects.keys() {
        linked.set(x.clone(), Vec::new());
    }
    let mut own = SubjectMap::new();
    for y in &y_subjects {
        let targets: Vec<Subject> = implemented(y).iter().filter_map(|iri| x_subjects.get(iri)).cloned().collect();
        for x in &targets {
            linked.get_or_add(x.iri().to_string(), Vec::new).push(y.clone());
        }
        own.set(y.iri().to_string(), targets);
    }
    let x_exchanges = complete(context, true);
    let y_exchanges = Groups::expand(&complete(context, false));
    let is_shared = |x: &&Subject| is_split(x, linked.get(x.iri()).map_or(&[], Vec::as_slice));
    let split = x_subjects.values().iter().filter(is_shared).map(|x| x.iri().to_string()).collect();
    let check = SubjectCheck {
        context,
        groups: Groups::new(x_subjects.values(), &y_subjects, linked, own, split),
        x_subjects,
        y_subjects,
        x_exchanges,
        y_exchanges,
        restrictions: pairs(context, alps::CommunicationRestriction),
        channels: pairs(context, alps::CommunicationChannel),
    };
    check.run();
}

fn is_supported(context: &Context, s: &Subject, spec: bool) -> bool {
    if is_provider(s) {
        let own = s.behaviors();
        let extended = s.extended_subject();
        if (own.is_empty() || own.iter().any(Guard::is_guard)) && extended.as_ref().is_none_or(is_provider) {
            let what = format!(
                "The guard extension {}{}",
                quoted(s),
                if extended.is_none() {
                    " extends no available subject."
                } else {
                    " extends another extension, which is not supported yet."
                }
            );
            context.not_supported(spec, s, &what);
        }
        return false; // what counts is who calls the macro or is guarded
    }
    if s.kind() == SubjectKind::Extension {
        return false; // could not be combined with its subject, which is reported (E1)
    }
    if s.has_type(alps::SystemInterfaceSubject)
        && let Some(m) = s.members().iter().find(|m| m.kind() != SubjectKind::Interface)
    {
        let (in_x, in_y) = sided(spec, s);
        let message = format!(
            "The system interface {} contains {}, which is not an interface subject. Only a subject group may contain \
                 it.",
            quoted(s),
            quoted(m)
        );
        context.add("S9", Severity::of_model(spec), in_x, in_y, message);
    }
    true
}

/// The message exchanges of a model that name both their subjects.
fn complete(context: &Context, spec: bool) -> Vec<Exchange> {
    let mut result = Vec::new();
    for e in Exchange::of(if spec { &context.x } else { &context.y }) {
        let (Some(sender), Some(receiver)) = (e.sender, e.receiver) else {
            let what = format!("The message exchange {} has no sender or no receiver.", quoted(&e.element));
            context.not_supported(spec, &e.element, &what);
            continue;
        };
        result.push(Exchange {
            element: e.element,
            kind: e.kind,
            sender: owner(sender),
            receiver: owner(receiver),
            message: e.message,
        });
    }
    result
}

fn pairs(context: &Context, class: &str) -> Vec<Pair> {
    let mut result = Vec::new();
    for e in context.x.elements().into_iter().filter(|e| e.has_type(class)) {
        let ends: LinkedSet<String> = [sp::hasCorrespondent, sp::hasSender, sp::hasReceiver]
            .iter()
            .flat_map(|p| e.related(p))
            .map(|s| s.iri().to_string())
            .collect();
        match <[String; 2]>::try_from(ends.into_vec()) {
            Ok([one, other]) => result.push(Pair { element: e, one, other }),
            Err(_) => {
                context.not_supported(true, &e, &format!("{} does not connect exactly two subjects.", quoted(&e)));
            }
        }
    }
    result
}

/// Whether several subjects of Y share a subject of X (rule S10). An interface subject may always be shared. An abstract
/// one with a behavior is shared if its implementers do not all implement the same states of it; otherwise each of them is
/// a complete implementation of its own.
fn is_split(x: &Subject, ys: &[Subject]) -> bool {
    if x.kind() == SubjectKind::Interface {
        return true;
    }
    if !x.is_abstract() {
        return false;
    }
    if ys.iter().any(|y| !Groups::content(y).is_empty()) {
        return true;
    }
    if ys.len() < 2 {
        return false;
    }
    let all: HashSet<String> = main_behavior(x).iter().flat_map(states).map(|s| s.iri().to_string()).collect();
    if all.is_empty() {
        return true;
    }
    let mut parts: Vec<HashSet<String>> = Vec::new();
    for y in ys.iter().filter(|y| is_described(y)) {
        let links = main_behavior(y).iter().flat_map(states).flat_map(|s| implemented(&s)).collect::<Vec<_>>();
        let part: HashSet<String> = links.into_iter().filter(|iri| all.contains(iri)).collect();
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    let others_elsewhere = ys.iter().any(|y| !is_described(y));
    parts.len() > 1 || parts.len() == 1 && others_elsewhere && !parts.contains(&all)
}

/// Rule B27: reports guards that never become active because of their priority.
fn check_deactivated(context: &Context, spec: bool) {
    let model = if spec { &context.x } else { &context.y };
    for s in model.subjects().iter().filter(|s| s.extended_subject().is_none()) {
        for b in Guard::all(s, model) {
            match Guard::status(&b, s, model) {
                GuardStatus::Active => {}
                GuardStatus::Deactivated => {
                    let (in_x, in_y) = sided(spec, &b);
                    let message = format!(
                        "The guard {} is deactivated, because its layer has a lower priority (a greater number) than the \
                         normal behavior of {}. {}",
                        quoted(&b),
                        quoted(s),
                        if spec { "So nothing follows from it." } else { "So it was ignored." }
                    );
                    context.add("B27", Severity::Warning, in_x, in_y, message);
                }
                GuardStatus::Unclear => {
                    let what = format!(
                        "Whether the guard {} can interrupt the normal behavior of {} everywhere is not clear, because its \
                         layer does not have a higher priority than all layers of that behavior.",
                        quoted(&b),
                        quoted(s)
                    );
                    context.not_supported(spec, &b, &what);
                }
            }
        }
    }
}

/// Two layers with the same priority: which one comes first is not clear (B24).
fn check_priorities(context: &Context, spec: bool) {
    let mut layers: BTreeMap<i32, Vec<ModelLayer>> = BTreeMap::new();
    for l in (if spec { &context.x } else { &context.y }).layers() {
        if let Some(p) = l.priority() {
            layers.entry(p).or_default().push(l);
        }
    }
    for (p, same) in layers.iter().filter(|(_, same)| same.len() > 1) {
        let (in_x, in_y) = sided(spec, &same[0]);
        let message = format!(
            "The layers {} have the same priority number {p}. Every layer of a model should have its own.",
            all_quoted(same, ", ")
        );
        context.add("B24", Severity::Warning, in_x, in_y, message);
    }
}

fn report_other(context: &Context, b: &SubjectBehavior, s: &Subject, spec: bool) {
    if b.kind() == BehaviorKind::Extension {
        let what = format!("The extension behavior {} of {} is not supported yet.", quoted(b), quoted(s));
        context.not_supported(spec, b, &what);
    }
}

impl SubjectCheck<'_> {
    fn run(&self) {
        let context = self.context;
        self.check_specification();
        if self.x_subjects.values().iter().all(|x| self.groups.linked(x.iri()).is_empty()) {
            if context.x.subjects().is_empty() {
                let what = format!("The specification {} has no subjects.", quoted(&context.x));
                context.not_supported(true, &context.x, &what);
            } else if !self.x_subjects.is_empty() {
                let message =
                    format!("No subject of {} implements a subject of {}.", quoted(&context.y), quoted(&context.x));
                context.error("M1", &context.x, &context.y, message);
            }
            return;
        }
        for x in self.x_subjects.values() {
            self.check_subject(x);
        }
        for y in &self.y_subjects {
            self.check_merging(y);
        }
        for e in &self.x_exchanges {
            self.check_required(e);
        }
        self.check_additional_messages();
        self.check_restrictions();
        self.check_channels();
        self.check_behaviors();
    }

    fn check_specification(&self) {
        for r in &self.restrictions {
            let channel = self.channels.iter().any(|c| c.connects(&r.one, &r.other));
            if channel || Groups::expand(&self.x_exchanges).iter().any(|e| e.connects(&r.one, &r.other)) {
                let message = format!(
                    "The communication restriction {} forbids what a {} between the same subjects describes.",
                    quoted(&r.element),
                    if channel { "communication channel" } else { "message exchange" }
                );
                self.context.add("S6", Severity::SpecificationError, Some(&r.element), None, message);
            }
        }
    }

    // ---------------------------------------------------------------- subjects

    /// Rule S10: a normal subject must not be split up over the subjects of a group.
    fn check_splitting(&self, x: &Subject, group: &Subject) {
        let inside = Groups::content(group).iter().filter(|s| !Groups::is_group(s)).count();
        if x.kind() == SubjectKind::Interface || x.is_abstract() || inside < 2 {
            return;
        }
        let message = format!(
            "The group {} with {inside} subjects implements {}. Only interface and abstract subjects may be split up.",
            quoted(group),
            quoted(x)
        );
        self.context.error("S10", x, group, message);
    }

    fn is_covered_and_described(&self, x: &PassElement) -> bool {
        self.groups.implementers(x).iter().any(is_described)
    }

    fn check_subject(&self, x: &Subject) {
        let context = self.context;
        let ys = self.groups.linked(x.iri());
        let content = Groups::content(x);
        if self.groups.implementers(x).is_empty() {
            let needed = self.x_exchanges.iter().find(|e| {
                e.sender.iri() == x.iri() && self.is_covered_and_described(&e.receiver)
                    || e.receiver.iri() == x.iri() && self.is_covered_and_described(&e.sender)
            });
            if let Some(e) = needed {
                let message = format!(
                    "No subject implements {}, although it exchanges {} with a subject whose behavior is described.",
                    quoted(x),
                    e.message_name()
                );
                context.add("M6", Severity::Error, Some(x), None, message);
            } else if content.is_empty() {
                let message = format!("The subject {} is not covered.", quoted(x));
                context.add("M6", Severity::Note, Some(x), None, message);
            }
            return;
        }
        if Groups::is_group(x) {
            if x.is_finalized() && !content.is_empty() {
                self.check_content(x, &content, ys);
            }
            return;
        }
        for y in ys {
            if Groups::is_group(y) {
                self.check_splitting(x, y);
            } else {
                self.check_kind(x, y, ys);
            }
        }
    }

    /// Rule S1.
    fn check_kind(&self, x: &Subject, y: &Subject, ys: &[Subject]) {
        let context = self.context;
        let described = is_described(y);
        if x.kind() == SubjectKind::FullySpecified && !x.is_abstract() && described && y.is_abstract() {
            let message = format!(
                "The abstract subject {} cannot implement the fully specified subject {}.",
                quoted(y),
                quoted(x)
            );
            context.error("S1", x, y, message);
        }
        if is_single(x) && is_multi(y) {
            let message = format!("{} may have several instances, but {} is a single subject.", quoted(y), quoted(x));
            context.error("S1", x, y, message);
        }
        if is_multi(x) && !is_multi(y) && !self.groups.implemented(y.iri()).iter().any(is_single) {
            let message = format!("{} is not a multi-subject, but {} is one.", quoted(y), quoted(x));
            context.error("S1", x, y, message);
        }
        if let Some(max) = x.maximum_instances().filter(|_| is_multi(x) && is_multi(y))
            && y.maximum_instances().is_none_or(|own| own > max)
        {
            let message = format!("{} may have more instances than {} (at most {max}).", quoted(y), quoted(x));
            context.add("S1", Severity::Warning, Some(x), Some(y), message);
        }
        if x.is_start_subject() && described {
            // If the subject is split up, one part that can start is enough.
            let another_starts =
                self.groups.split.contains(x.iri()) && ys.iter().any(|other| begins_with_receive(other).is_none());
            if let Some(s) = begins_with_receive(y).filter(|_| !another_starts) {
                let message = format!("The start subject {} begins with the receive state {}.", quoted(y), quoted(&s));
                context.error("S1", x, y, message);
            }
        }
    }

    /// Rule S9: a finalized group gets no additional subjects.
    fn check_content(&self, x: &Subject, content: &LinkedSet<Subject>, ys: &[Subject]) {
        let mut inside: LinkedSet<Subject> = ys.iter().cloned().collect();
        inside.extend(ys.iter().flat_map(|y| Groups::content(y)));
        for y in &inside {
            if Groups::is_group(y) || self.groups.implemented(y.iri()).iter().any(|s| content.contains(s)) {
                continue;
            }
            let message =
                format!("The group {} is finalized, but {} is an additional subject in it.", quoted(x), quoted(y));
            self.context.error("S9", x, y, message);
        }
    }

    fn check_merging(&self, y: &Subject) {
        let context = self.context;
        let all = self.groups.implemented(y.iri());
        // A group together with a subject in it is no merging.
        let xs: Vec<&Subject> = all.iter().filter(|x| !Groups::content(x).iter().any(|s| all.contains(s))).collect();
        if xs.len() < 2 {
            return;
        }
        let start = format!("{} implements several subjects, but ", quoted(y));
        for x in &xs {
            if x.is_finalized() {
                context.error("S5", x, y, format!("{start}{} is finalized.", quoted(x)));
            } else if !x.is_abstract() && x.kind() != SubjectKind::Interface {
                let message = format!("{start}{} is neither abstract nor an interface subject.", quoted(x));
                context.error("S7", x, y, message);
            }
        }
        for (i, a) in xs.iter().enumerate() {
            for b in &xs[i + 1..] {
                let both = format!("{} and {}", quoted(a), quoted(b));
                for e in &self.x_exchanges {
                    if e.kind != ExchangeType::Abstract && e.connects(a.iri(), b.iri()) {
                        let message = format!(
                            "{start}the exchange of {} between {both} is not abstract, so they must stay separate.",
                            e.message_name()
                        );
                        context.error("S7", &e.element, y, message);
                    }
                }
                for r in &self.restrictions {
                    if self.is_in(a, &r.one) && self.is_in(b, &r.other)
                        || self.is_in(b, &r.one) && self.is_in(a, &r.other)
                    {
                        let message = format!("{start}a communication restriction keeps {both} apart.");
                        context.error("S7", &r.element, y, message);
                    }
                }
            }
        }
    }

    /// Whether a subject of X is the given one or inside it.
    fn is_in(&self, x: &Subject, iri: &str) -> bool {
        x.iri() == iri || self.x_subject(iri).is_some_and(|s| Groups::content(s).contains(x))
    }

    fn x_subject(&self, iri: &str) -> Option<&Subject> {
        self.x_subjects.get(iri)
    }

    // ---------------------------------------------------------------- messages

    /// Rules S2 to S4: the exchange must exist, for every described subject that takes part in it.
    fn check_required(&self, x: &Exchange) {
        let senders = self.groups.implementers(&x.sender);
        let receivers = self.groups.implementers(&x.receiver);
        if senders.is_empty() || receivers.is_empty() {
            return; // reported with the subject
        }
        if !senders.iter().chain(&receivers).any(is_described) {
            if !self.y_exchanges.iter().any(|e| self.matches(e, x, &senders, &receivers) == Match::Yes) {
                let message = format!(
                    "The exchange of {} from {} to {} is not covered.",
                    x.message_name(),
                    quoted(&x.sender),
                    quoted(&x.receiver)
                );
                self.context.add("M6", Severity::Note, Some(&x.element), None, message);
            }
            return;
        }
        for unit in self.groups.units(&x.sender) {
            self.check_unit(x, &unit, true, &senders, &receivers);
        }
        for unit in self.groups.units(&x.receiver) {
            self.check_unit(x, &unit, false, &senders, &receivers);
        }
    }

    /// One of the subjects in `unit` must take part in the exchange.
    fn check_unit(
        &self,
        x: &Exchange,
        unit: &LinkedSet<Subject>,
        sends: bool,
        senders: &LinkedSet<Subject>,
        receivers: &LinkedSet<Subject>,
    ) {
        let described: Vec<&Subject> = unit.iter().filter(|s| is_described(s)).collect();
        let Some(first) = described.first() else { return };
        // Merged: nothing to send if the exchange is abstract; otherwise check_merging reports it. With a group on the
        // other side, the rest of the group still has to take part.
        let is_merged = |y: &Subject| {
            let own = self.groups.implemented(y.iri());
            (if sends { receivers } else { senders }).contains(y)
                && (x.kind == ExchangeType::Abstract || contains(own, &x.sender) && contains(own, &x.receiver))
        };
        if unit.iter().any(is_merged) {
            return;
        }
        let mut best = Match::No;
        for e in self.y_exchanges.iter().filter(|e| contains(unit, if sends { &e.sender } else { &e.receiver })) {
            best = better(best, self.matches(e, x, senders, receivers));
        }
        if best == Match::Yes {
            return;
        }
        let rule = match x.kind {
            ExchangeType::Standard => "S2",
            ExchangeType::Abstract => "S3",
            ExchangeType::Finalized => "S4",
        };
        let who = if described.len() == 1 {
            format!("{} does not", quoted(first))
        } else {
            format!("None of {} can", all_quoted(described.iter().copied(), ", "))
        };
        let (what, partner) = if sends { ("send", ("to", &x.receiver)) } else { ("receive", ("from", &x.sender)) };
        let message = format!(
            "{who} {what} {} {} the subject that implements {}.",
            x.message_name(),
            partner.0,
            quoted(partner.1)
        );
        self.missing(rule, &x.element, first, message, best);
    }

    /// Reports a missing message; in open world mode not as an error if a message with an unknown parent may be it.
    fn missing(&self, rule: &'static str, x: &PassElement, y: &PassElement, message: String, found: Match) {
        if found == Match::Unknown && self.context.mode == Mode::OpenWorld {
            let message = format!("{message} A message whose parent is in neither model may stand for it.");
            self.context.add(rule, Severity::NotChecked, Some(x), Some(y), message);
        } else {
            self.context.error(rule, x, y, message);
        }
    }

    fn matches(
        &self,
        y: &Exchange,
        x: &Exchange,
        senders: &LinkedSet<Subject>,
        receivers: &LinkedSet<Subject>,
    ) -> Match {
        if !contains(senders, &y.sender) || !contains(receivers, &y.receiver) {
            return Match::No;
        }
        self.context.messages.matches(y.message.as_ref(), x.message.as_ref())
    }

    /// Rules S4 and S5: no additional messages for finalized exchanges and finalized subjects.
    fn check_additional_messages(&self) {
        for y in &self.y_exchanges {
            let from = self.groups.covered(&y.sender);
            let to = self.groups.covered(&y.receiver);
            let is_between = |x: &&Exchange| contains(&from, &x.sender) && contains(&to, &x.receiver);
            let closed = self.x_exchanges.iter().filter(|x| x.kind == ExchangeType::Finalized).find(is_between);
            let finalized = from
                .iter()
                .chain(&to)
                .filter(|s| s.is_finalized() && Groups::content(s).is_empty())
                .find(|s| !(from.contains(s) && to.contains(s)));
            let (rule, x, what) = match (closed, finalized) {
                (Some(e), _) => ("S4", &e.element, format!("the exchange {}", quoted(&e.element))),
                (None, Some(s)) => ("S5", s.as_element(), quoted(s)),
                (None, None) => continue,
            };
            let mut best = Match::No;
            for x in self.x_exchanges.iter().filter(is_between) {
                best = better(best, self.context.messages.matches(y.message.as_ref(), x.message.as_ref()));
            }
            if best == Match::Yes {
                continue;
            }
            let message = format!(
                "The message {} from {} to {} is additional, but {what} is finalized.",
                y.message_name(),
                quoted(&y.sender),
                quoted(&y.receiver)
            );
            self.missing(rule, x, &y.element, message, best);
        }
    }

    fn check_restrictions(&self) {
        for r in &self.restrictions {
            for e in self.y_exchanges.iter().filter(|e| self.implements_both(e, r)) {
                let message = format!(
                    "A communication restriction forbids the message {} from {} to {}.",
                    e.message_name(),
                    quoted(&e.sender),
                    quoted(&e.receiver)
                );
                self.context.error("S6", &r.element, &e.element, message);
            }
        }
    }

    fn check_channels(&self) {
        for c in &self.channels {
            let (Some(one), Some(other)) = (self.x_subject(&c.one), self.x_subject(&c.other)) else { continue };
            let ones = self.groups.implementers(one);
            let others = self.groups.implementers(other);
            if ones.is_empty() || others.is_empty() || ones.iter().any(|s| others.contains(s)) {
                continue;
            }
            if !self.y_exchanges.iter().any(|e| self.implements_both(e, c)) {
                let message = format!("The communication channel {} is not used.", quoted(&c.element));
                self.context.add("S8", Severity::Note, Some(&c.element), None, message);
            }
        }
    }

    fn implements_both(&self, e: &Exchange, p: &Pair) -> bool {
        let receivers = self.groups.covered(&e.receiver);
        self.groups.covered(&e.sender).iter().any(|a| receivers.iter().any(|b| p.connects(a.iri(), b.iri())))
    }

    // ---------------------------------------------------------------- behaviors

    fn check_behaviors(&self) {
        let context = self.context;
        let partners = self.groups.partners(self.x_subjects.values());
        let exchanges = Groups::expand(&self.x_exchanges);
        for y in &self.y_subjects {
            let covered = self.groups.covered(y);
            let owned: HashSet<String> =
                covered.iter().flat_map(|x| x.behaviors()).map(|b| b.iri().to_string()).collect();
            for b in y.behaviors().iter().filter(|b| !is_provided(b)) {
                self.check_state_links(b, &owned);
            }
        }
        let mut called = LinkedSet::new();
        for x in self.x_subjects.values() {
            called.extend(with_macros(x.behaviors()));
            called.extend(with_macros(Guard::all(x, &context.x)));
        }
        for b in context.x.elements_of::<SubjectBehavior>() {
            if b.kind() == BehaviorKind::Macro && !called.contains(&b) {
                let message = format!("The macro {} is never called, so nothing follows from it.", quoted(&b));
                context.add("B18", Severity::Note, Some(&b), None, message);
            }
        }
        let main = self.x_subjects.values().iter().filter_map(main_behavior).collect();
        check_places(context, self.x_subjects.values(), &main);
        for x in self.x_subjects.values() {
            for b in x.behaviors() {
                report_other(context, &b, x, true);
            }
            for y in self.groups.linked(x.iri()) {
                self.check_behavior(x, y, &partners, &exchanges);
            }
        }
    }

    fn check_behavior(&self, x: &Subject, y: &Subject, partners: &SubjectMap, exchanges: &[Exchange]) {
        let context = self.context;
        let ys = self.groups.linked(x.iri());
        let content = Groups::content(y);
        let Some(xb) = filled_behavior(x) else {
            check_without_behavior(context, x, y);
            for inner in &content {
                check_without_behavior(context, x, inner);
            }
            if !Guard::of(x, &context.x).is_empty() {
                let what = format!("{} has a guard, but no behavior that it could guard.", quoted(x));
                context.not_supported(true, x, &what);
            }
            return;
        };
        if self.groups.split.contains(x.iri()) && (ys.len() > 1 || !content.is_empty()) {
            if ys.first() == Some(y) {
                self.check_together(x, &xb, partners, exchanges);
            }
            return;
        }
        if !content.is_empty() {
            if content.len() < 2 {
                let what = format!(
                    "The behavior of {} was not compared, because the group {} implements it, not the subject inside.",
                    quoted(x),
                    quoted(y)
                );
                context.not_supported(false, y, &what);
            }
            return; // otherwise reported by check_splitting
        }
        if !is_described(y) {
            let message =
                format!("The behavior of {} is not covered, because {} is an interface subject.", quoted(x), quoted(y));
            context.add("M6", Severity::Note, Some(x), Some(y), message);
            return;
        }
        for b in y.behaviors() {
            report_other(context, &b, y, false);
        }
        let Some(yb) = filled_behavior(y) else {
            context.error("M2", x, y, format!("{} has no behavior, but {} has one.", quoted(y), quoted(x)));
            return;
        };
        BehaviorCheck::new(context, partners, exchanges, (x, &xb), vec![(y.clone(), yb)]).run();
    }

    /// Rule S11: several subjects of Y share the behavior of an abstract subject.
    fn check_together(&self, x: &Subject, xb: &SubjectBehavior, partners: &SubjectMap, exchanges: &[Exchange]) {
        let context = self.context;
        let mut parts = self.groups.implementers(x).into_vec();
        parts.retain(|y| Groups::content(y).is_empty());
        let Some(first) = parts.first() else { return };
        let who = all_quoted(&parts, ", ");
        if parts.len() > 1 && !Guard::of(x, &context.x).is_empty() {
            let message = format!("{} has a guard, so it must not be split up over {who}.", quoted(x));
            context.error("S10", x, first, message);
            return;
        }
        if !parts.iter().any(is_described) {
            let message =
                format!("The behavior of {} is not covered, because {who} are interface subjects.", quoted(x));
            context.add("M6", Severity::Note, Some(x), Some(first), message);
            return;
        }
        let mut described = Vec::new();
        for y in &parts {
            for b in y.behaviors() {
                report_other(context, &b, y, false);
            }
            let Some(yb) = filled_behavior(y).filter(|_| is_described(y)) else {
                let what = format!(
                    "The behavior of {} is split up over {who}, but {} has no behavior here. So it was not checked.",
                    quoted(x),
                    quoted(y)
                );
                context.not_supported(false, y, &what);
                return;
            };
            described.push((y.clone(), yb));
        }
        BehaviorCheck::new(context, partners, exchanges, (x, xb), described).run_together(&self.y_exchanges);
    }

    /// A state may only implement states of the subjects its own subject implements.
    fn check_state_links(&self, behavior: &SubjectBehavior, owned: &HashSet<String>) {
        for s in states(behavior) {
            for iri in implemented(&s) {
                let Some(target) = self.context.in_x_as::<State>(&iri) else { continue };
                if target.behavior().is_some_and(|home| !is_provided(&home) && !owned.contains(home.iri())) {
                    let message = format!(
                        "The state {} implements {}, but its subject does not implement the subject that one belongs to.",
                        quoted(&s),
                        quoted(&target)
                    );
                    self.context.error("M5", &target, &s, message);
                }
            }
        }
    }
}
