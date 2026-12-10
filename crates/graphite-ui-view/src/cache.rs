use crate::work::Cancel;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// A key of a [`SourceCache`]; a coarser key may stand in while a finer one loads.
pub trait CacheKey: Clone + Eq + Hash {
    /// The key whose value is drawn in place of this one until it loads,
    /// such as a parent tile or node.
    fn stand_in(&self) -> Option<Self> {
        None
    }
}

impl CacheKey for u64 {}
impl CacheKey for usize {}
impl CacheKey for String {}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct RetryPolicy {
    /// Seconds before the first retry, doubling each time.
    pub base: f64,
    pub max: f64,
    /// Attempts before a key stays failed.
    pub attempts: u32,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base: 0.5,
            max: 30.,
            attempts: 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct CachePolicy {
    pub budget_bytes: usize,
    pub max_in_flight: usize,
    pub retry: RetryPolicy,
}

impl Default for CachePolicy {
    fn default() -> Self {
        Self {
            budget_bytes: 512 << 20,
            max_in_flight: 8,
            retry: RetryPolicy::default(),
        }
    }
}

/// What eviction knows about a loaded value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntryStats {
    pub bytes: usize,
    /// The plan number when it was last wanted.
    pub last_wanted: u64,
}

/// Orders loaded values for eviction: the lowest score goes first. Wanted
/// keys and their stand-ins are never offered.
pub trait Eviction {
    fn score(&self, entry: &EntryStats) -> f64;
}

/// Least recently drawn first.
#[derive(Clone, Copy, Debug, Default)]
pub struct LeastRecentlyDrawn;

impl Eviction for LeastRecentlyDrawn {
    fn score(&self, entry: &EntryStats) -> f64 {
        entry.last_wanted as f64
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadStatus {
    Loaded,
    Pending,
    Failed(String),
}

/// A load for the caller to start, as a `Job`; report it with [`SourceCache::finish`].
#[derive(Clone, Debug)]
pub struct Load<K> {
    pub key: K,
    pub cancel: Cancel,
}

enum Slot<V> {
    Loaded(V, usize),
    Pending(Cancel),
    Failed { reason: String, retry_at: f64 },
}

struct Entry<V> {
    slot: Slot<V>,
    last_wanted: u64,
    /// Failed attempts since the last success.
    failures: u32,
}

/// Keyed, asynchronously loaded values under a byte budget. Each frame,
/// [`Self::plan`] takes the wanted keys in priority order and returns the
/// loads to start; it cancels loads no longer wanted and retries failures
/// with back-off.
pub struct SourceCache<K, V> {
    entries: HashMap<K, Entry<V>>,
    protected: HashSet<K>,
    plan: u64,
    bytes: usize,
    policy: CachePolicy,
    eviction: Box<dyn Eviction>,
}

impl<K: CacheKey, V> Default for SourceCache<K, V> {
    fn default() -> Self {
        Self::new(CachePolicy::default())
    }
}

impl<K: CacheKey, V> SourceCache<K, V> {
    pub fn new(policy: CachePolicy) -> Self {
        Self {
            entries: HashMap::new(),
            protected: HashSet::new(),
            plan: 0,
            bytes: 0,
            policy,
            eviction: Box::new(LeastRecentlyDrawn),
        }
    }
    pub fn policy(&self) -> &CachePolicy {
        &self.policy
    }
    pub fn set_policy(&mut self, policy: CachePolicy) {
        self.policy = policy;
        self.evict();
    }
    pub fn set_eviction(&mut self, eviction: Box<dyn Eviction>) {
        self.eviction = eviction;
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn get(&self, key: &K) -> Option<&V> {
        match self.entries.get(key).map(|e| &e.slot) {
            Some(Slot::Loaded(value, _)) => Some(value),
            _ => None,
        }
    }
    /// The nearest loaded value for `key`: its own, or a stand-in's.
    pub fn get_or_stand_in(&self, key: &K) -> Option<(&K, &V)> {
        let mut at = Some(key.clone());
        while let Some(k) = at {
            if let Some((
                k,
                Entry {
                    slot: Slot::Loaded(v, _),
                    ..
                },
            )) = self.entries.get_key_value(&k)
            {
                return Some((k, v));
            }
            at = k.stand_in();
        }
        None
    }
    /// The earliest time, in the seconds given to [`Self::finish`], at which
    /// a failed load may be tried again; `None` when none will be.
    pub fn next_retry(&self) -> Option<f64> {
        self.entries
            .values()
            .filter(|e| e.failures < self.policy.retry.attempts)
            .filter_map(|e| match e.slot {
                Slot::Failed { retry_at, .. } => Some(retry_at),
                _ => None,
            })
            .min_by(f64::total_cmp)
    }
    /// Forgets `key`'s value or load, so the next plan that wants it loads
    /// it again; a load on its way is cancelled.
    pub fn invalidate(&mut self, key: &K) {
        match self.entries.remove(key).map(|entry| entry.slot) {
            Some(Slot::Loaded(_, bytes)) => self.bytes -= bytes,
            Some(Slot::Pending(cancel)) => cancel.cancel(),
            _ => {}
        }
    }
    /// Forgets every value and cancels every load on its way, keeping the
    /// policy: for when the keys start naming different things.
    pub fn clear(&mut self) {
        for entry in self.entries.values() {
            if let Slot::Pending(cancel) = &entry.slot {
                cancel.cancel();
            }
        }
        self.entries.clear();
        self.protected.clear();
        self.bytes = 0;
    }
    pub fn status(&self, key: &K) -> Option<LoadStatus> {
        self.entries.get(key).map(|e| match &e.slot {
            Slot::Loaded(..) => LoadStatus::Loaded,
            Slot::Pending(_) => LoadStatus::Pending,
            Slot::Failed { reason, .. } => LoadStatus::Failed(reason.clone()),
        })
    }

    /// Takes this frame's wanted keys, most important first, at `now` seconds.
    pub fn plan(&mut self, wanted: &[K], now: f64) -> Vec<Load<K>> {
        self.plan += 1;
        let wanted_set: HashSet<&K> = wanted.iter().collect();
        self.entries.retain(|key, entry| match &entry.slot {
            Slot::Pending(cancel) if !wanted_set.contains(key) => {
                cancel.cancel();
                false
            }
            _ => true,
        });
        let mut in_flight = self
            .entries
            .values()
            .filter(|e| matches!(e.slot, Slot::Pending(_)))
            .count();
        let mut loads = Vec::new();
        for key in wanted {
            let entry = self.entries.get_mut(key);
            let start = match &entry {
                None => true,
                Some(Entry {
                    slot: Slot::Failed { retry_at, .. },
                    failures,
                    ..
                }) => *failures < self.policy.retry.attempts && now >= *retry_at,
                Some(_) => false,
            };
            let failures = entry.as_ref().map_or(0, |e| e.failures);
            if let Some(entry) = entry {
                entry.last_wanted = self.plan;
            }
            if !start || in_flight >= self.policy.max_in_flight {
                continue;
            }
            let cancel = Cancel::default();
            let entry = Entry {
                slot: Slot::Pending(cancel.clone()),
                last_wanted: self.plan,
                failures,
            };
            self.entries.insert(key.clone(), entry);
            in_flight += 1;
            loads.push(Load {
                key: key.clone(),
                cancel,
            });
        }
        self.protected = wanted
            .iter()
            .flat_map(|k| std::iter::successors(Some(k.clone()), K::stand_in))
            .collect();
        self.evict();
        loads
    }

    /// Reports a load: its value and size in bytes, or why it failed.
    /// Results of cancelled loads are dropped.
    pub fn finish(&mut self, key: &K, result: Result<(V, usize), String>, now: f64) {
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        let Slot::Pending(cancel) = &entry.slot else {
            return;
        };
        if cancel.is_cancelled() {
            return;
        }
        entry.slot = match result {
            Ok((value, bytes)) => {
                entry.failures = 0;
                self.bytes += bytes;
                Slot::Loaded(value, bytes)
            }
            Err(reason) => {
                entry.failures += 1;
                let retry = &self.policy.retry;
                let delay = retry.base * 2f64.powi(entry.failures as i32 - 1);
                Slot::Failed {
                    reason,
                    retry_at: now + delay.min(retry.max),
                }
            }
        };
        self.evict();
    }

    fn evict(&mut self) {
        while self.bytes > self.policy.budget_bytes {
            let victim = self
                .entries
                .iter()
                .filter(|(k, _)| !self.protected.contains(*k))
                .filter_map(|(k, e)| match e.slot {
                    Slot::Loaded(_, bytes) => {
                        let stats = EntryStats {
                            bytes,
                            last_wanted: e.last_wanted,
                        };
                        Some((k, self.eviction.score(&stats)))
                    }
                    _ => None,
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else { break };
            if let Some(Entry {
                slot: Slot::Loaded(_, bytes),
                ..
            }) = self.entries.remove(&victim)
            {
                self.bytes -= bytes;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tile at a level; its parent stands in.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    struct Tile(u8, u32);
    impl CacheKey for Tile {
        fn stand_in(&self) -> Option<Self> {
            (self.0 > 0).then(|| Tile(self.0 - 1, self.1 / 2))
        }
    }

    fn keys(loads: &[Load<Tile>]) -> Vec<Tile> {
        loads.iter().map(|l| l.key).collect()
    }

    #[test]
    fn loads_are_bounded_cancelled_and_retried() {
        let policy = CachePolicy {
            max_in_flight: 2,
            ..Default::default()
        };
        let mut cache = SourceCache::<Tile, &str>::new(policy);
        let (a, b, c) = (Tile(1, 0), Tile(1, 1), Tile(1, 2));
        let first = cache.plan(&[a, b, c], 0.);
        assert_eq!(keys(&first), [a, b], "two in flight");
        assert_eq!(
            keys(&cache.plan(&[a, c], 0.)),
            [c],
            "b is cancelled, c starts"
        );
        assert!(first[1].cancel.is_cancelled());
        cache.finish(&b, Ok(("late", 1)), 0.);
        assert_eq!(cache.status(&b), None, "a cancelled result is dropped");

        cache.finish(&a, Ok(("a", 1)), 0.);
        cache.finish(&c, Err("offline".into()), 0.);
        assert_eq!(cache.status(&c), Some(LoadStatus::Failed("offline".into())));
        assert_eq!(cache.next_retry(), Some(0.5), "when to plan again");
        assert!(
            cache.plan(&[a, c], 0.2).is_empty(),
            "waits for the back-off"
        );
        assert_eq!(keys(&cache.plan(&[a, c], 0.6)), [c]);
        cache.finish(&c, Err("offline".into()), 0.6);
        assert!(
            cache.plan(&[c], 1.5).is_empty(),
            "the second back-off is doubled"
        );
        assert_eq!(keys(&cache.plan(&[c], 1.7)), [c]);
        assert_eq!(cache.get(&a), Some(&"a"));
    }

    #[test]
    fn eviction_keeps_wanted_keys_and_their_stand_ins() {
        let policy = CachePolicy {
            budget_bytes: 20,
            ..Default::default()
        };
        let mut cache = SourceCache::<Tile, u32>::new(policy);
        let (root, left, right, deep) = (Tile(0, 0), Tile(1, 0), Tile(1, 1), Tile(2, 1));
        for key in [root, left, right] {
            cache.plan(&[key], 0.);
            cache.finish(&key, Ok((1, 8)), 0.);
        }
        assert_eq!(
            cache.bytes(),
            16,
            "the wanted key's stand-in, the root, stays"
        );
        assert_eq!(cache.status(&left), None);
        cache.plan(&[deep], 0.);
        assert_eq!(cache.get_or_stand_in(&deep), Some((&root, &1)));
        cache.finish(&deep, Ok((2, 8)), 0.);
        assert_eq!(cache.status(&right), None, "least recently drawn goes");
        assert_eq!(cache.status(&root), Some(LoadStatus::Loaded));
    }
}
