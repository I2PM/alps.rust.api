//! Who stands for whom, including subject groups and system interfaces (rule S9). A message of a group counts for every
//! subject in it.

use std::collections::VecDeque;

use super::exchange::{Exchange, element};
use super::linked_set::LinkedSet;
use crate::element::{ElementView, PassElement, Subject};
use crate::sisi::java::OrderedMap;
use crate::vocabulary::alps;

pub(super) type SubjectMap = OrderedMap<String, Vec<Subject>>;

pub(super) struct Groups {
    /// IRI of a subject of X to the subjects of Y that have a link to it.
    pub(super) linked: SubjectMap,
    /// IRI of a subject of Y to the subjects of X it has a link to.
    pub(super) implemented: SubjectMap,
    /// IRIs of the subjects of X that several subjects of Y share, so that each does only a part (rule S10).
    pub(super) split: LinkedSet<String>,
    x_groups: OrderedMap<String, LinkedSet<Subject>>,
    y_groups: OrderedMap<String, LinkedSet<Subject>>,
}

impl Groups {
    pub(super) fn new(
        x_subjects: &[Subject],
        y_subjects: &[Subject],
        linked: SubjectMap,
        implemented: SubjectMap,
        split: LinkedSet<String>,
    ) -> Self {
        Groups { linked, implemented, split, x_groups: groups_of(x_subjects), y_groups: groups_of(y_subjects) }
    }

    pub(super) fn is_group(s: &PassElement) -> bool {
        s.cast::<Subject>().is_some() && (s.has_type(alps::SubjectGroup) || s.has_type(alps::SystemInterfaceSubject))
    }

    /// Everything inside a group, also in groups inside it.
    pub(super) fn content(group: &PassElement) -> LinkedSet<Subject> {
        let mut result = LinkedSet::new();
        let Some(subject) = group.cast::<Subject>().filter(|_| Self::is_group(group)) else { return result };
        let mut todo = VecDeque::from(subject.members());
        while let Some(s) = todo.pop_front() {
            if s != subject && result.insert(s.clone()) && Self::is_group(&s) {
                todo.extend(s.members());
            }
        }
        result
    }

    /// The exchanges with one for every subject that is or is in the sender or receiver.
    pub(super) fn expand(exchanges: &[Exchange]) -> Vec<Exchange> {
        let mut result = Vec::new();
        for e in exchanges {
            for from in with_content(&e.sender) {
                for to in with_content(&e.receiver) {
                    if from != to || e.sender == e.receiver {
                        result.push(Exchange { sender: from.clone(), receiver: to, ..e.clone() });
                    }
                }
            }
        }
        result
    }

    /// The subjects of Y with a link to a subject of X.
    pub(super) fn linked(&self, iri: &str) -> &[Subject] {
        self.linked.get(iri).map_or(&[], Vec::as_slice)
    }

    /// The subjects of X that a subject of Y has a link to.
    pub(super) fn implemented(&self, iri: &str) -> &[Subject] {
        self.implemented.get(iri).map_or(&[], Vec::as_slice)
    }

    /// The subjects of Y that have to do what a subject of X does. In each of the sets one subject is enough: every
    /// implementer of a normal subject is a set of its own. All that stand for a group or share a subject are one set.
    pub(super) fn units(&self, x: &PassElement) -> Vec<LinkedSet<Subject>> {
        let mut result = Vec::new();
        for y in self.linked(x.iri()) {
            let mut unit = LinkedSet::from_iter([y.clone()]);
            unit.extend(Self::content(y));
            result.push(unit);
        }
        if !Self::is_group(x) && !self.split.contains(x.iri()) {
            return result;
        }
        let mut all: LinkedSet<Subject> = result.into_iter().flatten().collect();
        for s in Self::content(x) {
            if !Self::is_group(&s) {
                all.extend(self.units(&s).into_iter().flatten());
            } else {
                for y in self.linked(s.iri()) {
                    all.insert(y.clone());
                    all.extend(Self::content(y));
                }
            }
        }
        if all.is_empty() { Vec::new() } else { vec![all] }
    }

    /// All subjects of Y that stand for a subject or group of X.
    pub(super) fn implementers(&self, x: &PassElement) -> LinkedSet<Subject> {
        self.units(x).into_iter().flatten().collect()
    }

    /// For every subject of X the subjects and groups of Y that may be the partner of a message in its place.
    pub(super) fn partners(&self, x_subjects: &[Subject]) -> SubjectMap {
        let mut result = SubjectMap::new();
        for x in x_subjects {
            let mut all = self.implementers(x);
            for y in all.clone() {
                all.extend(self.y_groups.get(y.iri()).cloned().into_iter().flatten());
            }
            result.set(x.iri().to_string(), all.into_vec());
        }
        result
    }

    /// What a subject of Y stands for in X: by its links, by those of the groups it is in, and the groups around that.
    pub(super) fn covered(&self, y: &PassElement) -> Vec<Subject> {
        let mut result: LinkedSet<Subject> = self.implemented(y.iri()).iter().cloned().collect();
        for g in self.y_groups.get(y.iri()).into_iter().flatten() {
            result.extend(self.implemented(g.iri()).iter().cloned());
        }
        for x in result.clone() {
            result.extend(self.x_groups.get(x.iri()).cloned().into_iter().flatten());
        }
        result.into_vec()
    }
}

/// IRI of a subject to the groups it is in.
fn groups_of(subjects: &[Subject]) -> OrderedMap<String, LinkedSet<Subject>> {
    let mut result = OrderedMap::new();
    for g in subjects {
        for s in Groups::content(g) {
            result.get_or_add(s.iri().to_string(), LinkedSet::new).insert(g.clone());
        }
    }
    result
}

fn with_content(s: &PassElement) -> LinkedSet<PassElement> {
    let mut result = LinkedSet::from_iter([s.clone()]);
    result.extend(Groups::content(s).iter().map(element));
    result
}

/// Whether one of the subjects has the IRI of this element.
pub(super) fn contains<'s>(subjects: impl IntoIterator<Item = &'s Subject>, e: &impl ElementView) -> bool {
    let iri = e.as_element().iri();
    subjects.into_iter().any(|s| s.iri() == iri)
}
