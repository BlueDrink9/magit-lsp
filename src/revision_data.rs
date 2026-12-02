//! Cached, server-owned structured detail for one revision.
//!
//! Like [`crate::log_view::LogView`]'s page, repository access happens in
//! `load`; rendering reads only the cached value.

use crate::git::{GitRepo, RevisionData};
use crate::Result;

/// One revision's structured detail, fetched only when the revision changes.
///
/// A fixed object ID always names the same commit, so only loading a different
/// revision replaces the cache.
pub struct RevisionDataCache {
    repo: GitRepo,
    oid: Option<String>,
    data: Option<RevisionData>,
}

impl RevisionDataCache {
    /// Create an empty cache for `repo`.
    pub fn new(repo: GitRepo) -> Self {
        Self {
            repo,
            oid: None,
            data: None,
        }
    }

    /// Detail for `oid`, fetched once and reused while that revision stays loaded.
    pub fn load(&mut self, oid: &str) -> Result<&RevisionData> {
        if self.oid.as_deref() != Some(oid) {
            self.data = Some(self.repo.revision_detail(oid)?);
            self.oid = Some(oid.to_string());
        }
        self.data
            .as_ref()
            .ok_or_else(|| crate::Error::new("revision detail is unavailable"))
    }

    /// The cached detail, if a revision has been loaded.
    pub fn data(&self) -> Option<&RevisionData> {
        self.data.as_ref()
    }
}
