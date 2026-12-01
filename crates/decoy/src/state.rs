//! Shared runtime state: Intercepted Hosts, Rules and the Call Journal.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use http::HeaderMap;

use crate::journal::{Journal, now_ms};
use crate::model::{
    InterceptedHost, Rule, RuleSpec, UnmatchedPolicy, host_matches, normalize_host,
};

pub type SharedState = Arc<State>;

pub struct State {
    inner: RwLock<Inner>,
    next_rule: AtomicU64,
    pub journal: Journal,
}

#[derive(Default)]
struct Inner {
    hosts: BTreeMap<String, InterceptedHost>,
    rules: Vec<Arc<Rule>>,
}

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("{0}")]
    Invalid(String),
    #[error("host {0:?} is not an Intercepted Host; add it first")]
    UnknownHost(String),
    #[error("{0}")]
    NotFound(String),
}

impl State {
    pub fn new(journal_capacity: usize) -> SharedState {
        Arc::new(State {
            inner: RwLock::new(Inner::default()),
            next_rule: AtomicU64::new(1),
            journal: Journal::new(journal_capacity),
        })
    }

    // ---- hosts ----

    /// Adds an Intercepted Host or replaces its Unmatched Policy. Returns whether it is new.
    pub fn put_host(
        &self,
        name: &str,
        unmatched: UnmatchedPolicy,
    ) -> Result<(InterceptedHost, bool), StateError> {
        let name = normalize_host(name).map_err(StateError::Invalid)?;
        unmatched.validate().map_err(StateError::Invalid)?;
        let host = InterceptedHost {
            name: name.clone(),
            unmatched,
        };
        let created = self
            .inner
            .write()
            .unwrap()
            .hosts
            .insert(name, host.clone())
            .is_none();
        Ok((host, created))
    }

    pub fn hosts(&self) -> Vec<InterceptedHost> {
        self.inner.read().unwrap().hosts.values().cloned().collect()
    }

    pub fn host(&self, name: &str) -> Option<InterceptedHost> {
        let name = name.to_ascii_lowercase();
        self.inner.read().unwrap().hosts.get(&name).cloned()
    }

    /// Removes an Intercepted Host and the Rules scoped to exactly that name.
    pub fn remove_host(&self, name: &str) -> Result<usize, StateError> {
        let name = normalize_host(name).map_err(StateError::Invalid)?;
        let mut inner = self.inner.write().unwrap();
        if inner.hosts.remove(&name).is_none() {
            return Err(StateError::NotFound(format!(
                "host {name:?} is not intercepted"
            )));
        }
        let before = inner.rules.len();
        inner
            .rules
            .retain(|r| r.spec.host.as_deref() != Some(name.as_str()));
        Ok(before - inner.rules.len())
    }

    /// The Intercepted Host entry covering `name`: an exact entry wins over a wildcard, a longer
    /// wildcard over a shorter one.
    pub fn lookup_host(&self, name: &str) -> Option<InterceptedHost> {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        let inner = self.inner.read().unwrap();
        if let Some(exact) = inner.hosts.get(&name) {
            return Some(exact.clone());
        }
        inner
            .hosts
            .values()
            .filter(|h| h.name.starts_with("*.") && host_matches(&h.name, &name))
            .max_by_key(|h| h.name.len())
            .cloned()
    }

    pub fn is_intercepted(&self, name: &str) -> bool {
        self.lookup_host(name).is_some()
    }

    // ---- rules ----

    pub fn add_rule(&self, spec: RuleSpec) -> Result<Arc<Rule>, StateError> {
        let seq = self.next_rule.fetch_add(1, Ordering::Relaxed);
        let rule = Arc::new(Rule::new(seq, now_ms(), spec).map_err(StateError::Invalid)?);
        if let Some(host) = &rule.spec.host
            && !self.is_intercepted(host)
        {
            return Err(StateError::UnknownHost(host.clone()));
        }
        self.inner.write().unwrap().rules.push(rule.clone());
        Ok(rule)
    }

    pub fn rules(&self, label: Option<&str>, host: Option<&str>) -> Vec<Arc<Rule>> {
        self.inner
            .read()
            .unwrap()
            .rules
            .iter()
            .filter(|r| label.is_none_or(|l| r.spec.label.as_deref() == Some(l)))
            .filter(|r| host.is_none_or(|h| r.spec.host.as_deref() == Some(h)))
            .cloned()
            .collect()
    }

    pub fn rule(&self, id: &str) -> Option<Arc<Rule>> {
        self.inner
            .read()
            .unwrap()
            .rules
            .iter()
            .find(|r| r.id == id)
            .cloned()
    }

    pub fn remove_rule(&self, id: &str) -> bool {
        let mut inner = self.inner.write().unwrap();
        let before = inner.rules.len();
        inner.rules.retain(|r| r.id != id);
        inner.rules.len() != before
    }

    /// Bulk delete. `None` filters match everything.
    pub fn remove_rules(&self, label: Option<&str>, host: Option<&str>) -> usize {
        let mut inner = self.inner.write().unwrap();
        let before = inner.rules.len();
        inner.rules.retain(|r| {
            !(label.is_none_or(|l| r.spec.label.as_deref() == Some(l))
                && host.is_none_or(|h| r.spec.host.as_deref() == Some(h)))
        });
        before - inner.rules.len()
    }

    /// The Rule that answers this request: highest priority, then newest.
    pub fn find_rule(
        &self,
        host: &str,
        method: &str,
        path: &str,
        headers: &HeaderMap,
    ) -> Option<Arc<Rule>> {
        self.inner
            .read()
            .unwrap()
            .rules
            .iter()
            .filter(|r| r.matches(host, method, path, headers))
            .max_by_key(|r| (r.spec.priority, r.seq))
            .cloned()
    }
}
