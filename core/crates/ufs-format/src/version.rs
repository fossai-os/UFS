//! Version vectors: detect whether two edits of the same file happened one after another
//! (safe to apply automatically) or concurrently (a conflict — the user is asked).

use crate::DeviceId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VersionVector(pub BTreeMap<DeviceId, u64>);

/// Relation between two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Causality {
    Equal,
    /// `self` happened before `other` (other already includes self).
    Before,
    /// `self` includes `other`.
    After,
    /// Independent edits: a conflict.
    Concurrent,
}

impl VersionVector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, d: &DeviceId) -> u64 {
        self.0.get(d).copied().unwrap_or(0)
    }

    /// Records a new local edit by `device`.
    pub fn bump(&mut self, device: DeviceId) {
        *self.0.entry(device).or_insert(0) += 1;
    }

    /// Component-wise maximum (used when the user resolves a conflict: the result supersedes both).
    pub fn merge(&mut self, other: &VersionVector) {
        for (d, &n) in &other.0 {
            let e = self.0.entry(*d).or_insert(0);
            *e = (*e).max(n);
        }
    }

    pub fn compare(&self, other: &VersionVector) -> Causality {
        let mut less = false;
        let mut greater = false;
        for d in self.0.keys().chain(other.0.keys()) {
            let (a, b) = (self.get(d), other.get(d));
            if a < b {
                less = true;
            }
            if a > b {
                greater = true;
            }
        }
        match (less, greater) {
            (false, false) => Causality::Equal,
            (true, false) => Causality::Before,
            (false, true) => Causality::After,
            (true, true) => Causality::Concurrent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn causality() {
        let (a, b) = (DeviceId::random(), DeviceId::random());
        let mut base = VersionVector::new();
        base.bump(a);
        let mut x = base.clone();
        x.bump(a);
        let mut y = base.clone();
        y.bump(b);
        assert_eq!(base.compare(&base), Causality::Equal);
        assert_eq!(base.compare(&x), Causality::Before);
        assert_eq!(x.compare(&base), Causality::After);
        assert_eq!(x.compare(&y), Causality::Concurrent);
        let mut m = x.clone();
        m.merge(&y);
        assert_eq!(m.compare(&x), Causality::After);
        assert_eq!(m.compare(&y), Causality::After);
    }
}
