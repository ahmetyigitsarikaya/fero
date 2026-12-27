//! Worker exploration cache and owned-path scope helpers.

use serde_json::Value;
use std::collections::HashMap;

type ReadFileCacheKey = (String, Option<usize>, Option<usize>);

#[derive(Debug, Default)]
pub(super) struct WorkerExplorationCache {
    list_dir_cache: HashMap<(String, usize), Value>,
    read_file_cache: HashMap<ReadFileCacheKey, (u32, Value)>,
}

impl WorkerExplorationCache {
    pub(super) fn normalize_dir(path: &str) -> String {
        let norm = path.trim().replace('\\', "/");
        let trimmed = norm.trim_start_matches("./").trim_end_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            ".".to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub(super) fn normalize_file(path: &str) -> String {
        path.trim()
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string()
    }

    pub(super) fn check_list_dir(&self, path: &str, depth: usize) -> Option<&Value> {
        self.list_dir_cache.get(&(Self::normalize_dir(path), depth))
    }

    pub(super) fn record_list_dir(&mut self, path: &str, depth: usize, value: Value) {
        self.list_dir_cache
            .insert((Self::normalize_dir(path), depth), value);
    }

    pub(super) fn check_read_file(
        &self,
        path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
    ) -> Option<&Value> {
        let key = (Self::normalize_file(path), start_line, end_line);
        self.read_file_cache
            .get(&key)
            .and_then(|(count, val)| (*count >= 2).then_some(val))
    }

    pub(super) fn record_read_file(
        &mut self,
        path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        value: Value,
    ) {
        let key = (Self::normalize_file(path), start_line, end_line);
        let entry = self.read_file_cache.entry(key).or_insert((0, Value::Null));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = value;
    }

    pub(super) fn invalidate_file(&mut self, path: &str) {
        let norm = Self::normalize_file(path);
        self.read_file_cache.retain(|(p, _, _), _| p != &norm);
    }
}

pub(super) fn normalize_owned_rel_path(raw: &str) -> Option<String> {
    let replaced = raw.trim().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

pub(super) fn is_path_owned(owned_paths: &[String], rel_path: &str) -> bool {
    let Some(norm_path) = normalize_owned_rel_path(rel_path) else {
        return false;
    };
    if norm_path.is_empty() {
        return false;
    }
    for raw_owned in owned_paths {
        let owned = raw_owned
            .trim()
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string();
        if owned.is_empty() {
            continue;
        }
        if let Some(prefix) = owned.strip_suffix("/**") {
            let p = prefix.trim_end_matches('/');
            if p.is_empty() || norm_path == p || norm_path.starts_with(&format!("{p}/")) {
                return true;
            }
        } else if let Some(prefix) = owned.strip_suffix("/*") {
            let p = prefix.trim_end_matches('/');
            if (p.is_empty() && !norm_path.contains('/')) || norm_path.starts_with(&format!("{p}/"))
            {
                return true;
            }
        } else {
            let clean = owned.trim_end_matches('/');
            if norm_path == clean || norm_path.starts_with(&format!("{clean}/")) {
                return true;
            }
        }
    }
    false
}
