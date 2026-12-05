//! The set of open keys that trees, collapsible sections and accordions share.
use std::borrow::Borrow;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expansion<K> {
    open: BTreeSet<K>,
}

impl<K> Default for Expansion<K> {
    fn default() -> Self {
        Self {
            open: BTreeSet::new(),
        }
    }
}

impl<K: Ord> FromIterator<K> for Expansion<K> {
    fn from_iter<I: IntoIterator<Item = K>>(keys: I) -> Self {
        Self {
            open: keys.into_iter().collect(),
        }
    }
}

impl<K: Ord + Clone> Expansion<K> {
    pub fn is_open(&self, key: impl Borrow<K>) -> bool {
        self.open.contains(key.borrow())
    }

    /// Opens or closes `key`; returns whether that changed anything.
    pub fn set(&mut self, key: K, open: bool) -> bool {
        if open {
            self.open.insert(key)
        } else {
            self.open.remove(&key)
        }
    }

    /// Returns whether `key` is open afterwards.
    pub fn toggle(&mut self, key: K) -> bool {
        let open = !self.open.contains(&key);
        self.set(key, open);
        open
    }

    /// Opens `key` and closes everything else, as a single-open accordion does.
    pub fn open_only(&mut self, key: K) {
        self.open = BTreeSet::from([key]);
    }

    pub fn extend(&mut self, keys: impl IntoIterator<Item = K>) {
        self.open.extend(keys);
    }

    pub fn clear(&mut self) {
        self.open.clear();
    }

    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        self.open.retain(keep);
    }

    pub fn keys(&self) -> &BTreeSet<K> {
        &self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_open_close_toggle_and_exclude_each_other() {
        let mut expansion: Expansion<&str> = ["layers"].into_iter().collect();
        assert!(expansion.is_open("layers") && !expansion.is_open("blocks"));
        assert!(!expansion.set("layers", true), "already open");
        assert!(expansion.toggle("blocks"));
        assert!(!expansion.toggle("layers"));
        assert_eq!(expansion.keys(), &BTreeSet::from(["blocks"]));
        expansion.extend(["layers", "xrefs"]);
        expansion.open_only("xrefs");
        assert_eq!(expansion.keys(), &BTreeSet::from(["xrefs"]));
        expansion.retain(|key| *key != "xrefs");
        assert!(expansion.keys().is_empty());
    }
}
