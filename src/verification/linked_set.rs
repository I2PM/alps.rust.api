//! A set that keeps the order in which elements were added, as Java's LinkedHashSet does: the order decides the order of
//! findings and the example runs.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone)]
pub(super) struct LinkedSet<T> {
    items: Vec<T>,
    known: HashSet<T>,
}

impl<T: Clone + Eq + Hash> LinkedSet<T> {
    pub(super) fn new() -> Self {
        LinkedSet { items: Vec::new(), known: HashSet::new() }
    }

    /// Adds an element; `false` if it is there already.
    pub(super) fn insert(&mut self, item: T) -> bool {
        if !self.known.insert(item.clone()) {
            return false;
        }
        self.items.push(item);
        true
    }

    pub(super) fn contains<Q: Hash + Eq + ?Sized>(&self, item: &Q) -> bool
    where
        T: std::borrow::Borrow<Q>,
    {
        self.known.contains(item)
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        self.known.retain(|i| keep(i));
        self.items.retain(|i| keep(i));
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn iter(&self) -> std::slice::Iter<'_, T> {
        self.items.iter()
    }

    pub(super) fn into_vec(self) -> Vec<T> {
        self.items
    }
}

/// Equal sets have the same elements, in any order.
impl<T: Eq + Hash> PartialEq for LinkedSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.known == other.known
    }
}

impl<T: Eq + Hash> Eq for LinkedSet<T> {}

impl<T: Eq + Hash> Hash for LinkedSet<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.items.len().hash(state);
    }
}

impl<T: Clone + Eq + Hash> Extend<T> for LinkedSet<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, items: I) {
        for item in items {
            self.insert(item);
        }
    }
}

impl<T: Clone + Eq + Hash> FromIterator<T> for LinkedSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut result = LinkedSet::new();
        result.extend(items);
        result
    }
}

impl<'a, T> IntoIterator for &'a LinkedSet<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<T> IntoIterator for LinkedSet<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}
