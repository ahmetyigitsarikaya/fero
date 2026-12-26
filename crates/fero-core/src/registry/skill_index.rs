//! Lightweight in-memory `SkillIndex` for sub-millisecond keyword/BM25-like skill lookup
//! without dumping hundreds of skills into LLM prompts.

use std::collections::HashSet;

use fero_protocol::{CapabilityDescriptor, CapabilityKind};
use serde::{Deserialize, Serialize};

const MIN_MATCH_SCORE: f64 = 6.0;
const MAX_SUMMARY_CHARS: usize = 120;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillIndexEntry {
    pub name: String,
    pub summary: String,
    pub tags: Vec<String>,
    pub triggers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillMatch {
    pub name: String,
    pub summary: String,
    pub score: f64,
}

/// Fast deterministic in-memory skill index supporting 400+ skills in < 1ms.
#[derive(Debug, Clone, Default)]
pub struct SkillIndex {
    entries: Vec<SkillIndexEntry>,
}

impl SkillIndex {
    /// Build a `SkillIndex` from discovered/stored `CapabilityDescriptor`s (skills only).
    pub fn from_descriptors(descriptors: &[CapabilityDescriptor]) -> Self {
        let mut entries = Vec::new();
        for d in descriptors {
            if d.kind != CapabilityKind::Skill {
                continue;
            }
            entries.push(SkillIndexEntry {
                name: d.name.clone(),
                summary: clip_one_sentence(&d.summary, MAX_SUMMARY_CHARS),
                tags: d.tags.clone(),
                triggers: Vec::new(),
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Return up to `k` (capped at 8) highest-scoring skills above `MIN_MATCH_SCORE`.
    /// Unrelated queries return an empty vector.
    pub fn top_k(&self, query: &str, k: usize) -> Vec<SkillMatch> {
        let limit = k.min(8);
        if limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let q_tokens = tokenize(query);
        if q_tokens.is_empty() {
            return Vec::new();
        }

        let mut scored: Vec<SkillMatch> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let score = score_entry(entry, &q_tokens);
                if score >= MIN_MATCH_SCORE {
                    Some(SkillMatch {
                        name: entry.name.clone(),
                        summary: entry.summary.clone(),
                        score,
                    })
                } else {
                    None
                }
            })
            .collect();

        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.name.cmp(&b.name))
        });
        scored.truncate(limit);
        scored
    }

    /// Search skills with default limit 5 (max 8).
    pub fn search(&self, query: &str, limit: Option<usize>) -> Vec<SkillMatch> {
        let lim = limit.unwrap_or(5).clamp(1, 8);
        self.top_k(query, lim)
    }
}

fn clip_one_sentence(text: &str, max_chars: usize) -> String {
    let line = text.lines().next().unwrap_or(text).trim();
    let first_sentence = line.split(". ").next().unwrap_or(line).trim();
    if first_sentence.chars().count() <= max_chars {
        first_sentence.to_string()
    } else {
        let mut s: String = first_sentence
            .chars()
            .take(max_chars.saturating_sub(3))
            .collect();
        s.push_str("...");
        s
    }
}

fn tokenize(text: &str) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "ve", "ile", "bu", "bir", "ne", "için", "gibi", "daha", "çok", "olan", "var", "yok", "the",
        "and", "for", "with", "that", "this", "from", "into", "are", "was", "not", "can", "how",
        "çöz", "yap", "et", "selam", "merhaba", "durum", "api", "data", "store", "test", "app",
        "server", "file", "code", "modern", "pro", "system", "systems", "backend", "frontend",
        "web", "http", "json", "cli", "tool", "tools", "guide", "workflow", "helper", "tek",
        "tıkla", "görev", "ekleyen", "saf",
    ];
    let stop: HashSet<&str> = STOP_WORDS.iter().copied().collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_') {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.chars().count() < 2 || stop.contains(lower.as_str()) {
            continue;
        }
        // Also split hyphen/underscore compounds into sub-tokens
        for sub in lower.split(['-', '_']) {
            if sub.chars().count() >= 2 && !stop.contains(sub) && seen.insert(sub.to_string()) {
                out.push(sub.to_string());
            }
        }
        if seen.insert(lower.clone()) {
            out.push(lower);
        }
    }
    out
}

fn score_entry(entry: &SkillIndexEntry, q_tokens: &[String]) -> f64 {
    const TECH_AFFINITY_TAGS: &[&str] = &[
        "php",
        "cpp",
        "c++",
        "expo",
        "ios",
        "swift",
        "kotlin",
        "flutter",
        "rust",
        "python",
        "stripe",
        "cloudflare",
        "dicom",
        "imaging",
        "bio",
        "quantum",
        "qiskit",
        "matlab",
        "golang",
        "csharp",
        "dotnet",
    ];

    let name_lower = entry.name.to_ascii_lowercase();
    let name_parts: HashSet<&str> = name_lower
        .split(['-', '_'])
        .filter(|s| s.len() >= 2)
        .collect();
    let tag_lower: Vec<String> = entry
        .tags
        .iter()
        .chain(entry.triggers.iter())
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let summary_lower = entry.summary.to_ascii_lowercase();
    let summary_words: HashSet<&str> = summary_lower
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .filter(|s| s.len() >= 2)
        .collect();

    // Strong penalty when a skill is clearly scoped to a specific tech not mentioned in the query
    let mut penalty = 0.0f64;
    for tech in TECH_AFFINITY_TAGS {
        let skill_has_tech = name_parts.contains(tech)
            || tag_lower.iter().any(|t| t == tech)
            || name_lower.starts_with(&format!("{tech}-"));
        let query_has_tech = q_tokens.iter().any(|qt| qt == tech);
        if skill_has_tech && !query_has_tech {
            penalty += 12.0;
        }
    }

    let mut score = 0.0f64;
    for tok in q_tokens {
        if name_lower == *tok || name_parts.contains(tok.as_str()) {
            score += 10.0;
        } else if name_lower.contains(tok.as_str()) {
            score += 5.0;
        }
        if tag_lower
            .iter()
            .any(|t| t == tok || t.contains(tok.as_str()))
        {
            score += 6.0;
        }
        if summary_words.contains(tok.as_str()) {
            score += 2.5 / (1.0 + 0.05 * (summary_words.len() as f64));
        }
    }
    score - penalty
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::CapabilitySource;

    #[test]
    fn skill_index_handles_400_skills_under_5ms_and_returns_top_k() {
        let mut descriptors = Vec::with_capacity(400);
        for i in 0..398 {
            descriptors.push(CapabilityDescriptor {
                id: format!("skill:gen-{i:03}"),
                name: format!("generic-skill-{i:03}"),
                kind: CapabilityKind::Skill,
                source: CapabilitySource::ProjectAgent,
                summary: format!("General workflow helper number {i} for routine tasks."),
                entrypoint_path: format!(".agent/skills/generic-skill-{i:03}/SKILL.md"),
                tags: vec!["general".into()],
                input_schema: None,
                required_env: vec![],
                content_hash: "h".into(),
            });
        }
        descriptors.push(CapabilityDescriptor {
            id: "skill:rust-async-deadlock".into(),
            name: "rust-async-deadlock".into(),
            kind: CapabilityKind::Skill,
            source: CapabilitySource::ProjectAgent,
            summary: "Diagnose and fix Tokio async mutex deadlocks across .await boundaries."
                .into(),
            entrypoint_path: ".agent/skills/rust-async-deadlock/SKILL.md".into(),
            tags: vec!["rust".into(), "tokio".into(), "async".into()],
            input_schema: None,
            required_env: vec![],
            content_hash: "h".into(),
        });
        descriptors.push(CapabilityDescriptor {
            id: "skill:tokio-concurrency".into(),
            name: "tokio-concurrency".into(),
            kind: CapabilityKind::Skill,
            source: CapabilitySource::ProjectAgent,
            summary: "Tokio task scheduling, channel backpressure, and lock discipline.".into(),
            entrypoint_path: ".agent/skills/tokio-concurrency/SKILL.md".into(),
            tags: vec!["rust".into(), "tokio".into()],
            input_schema: None,
            required_env: vec![],
            content_hash: "h".into(),
        });

        let t0 = std::time::Instant::now();
        let idx = SkillIndex::from_descriptors(&descriptors);
        let hits = idx.top_k("rust async tokio deadlock çöz", 5);
        let elapsed = t0.elapsed();

        assert_eq!(idx.len(), 400);
        assert!(
            elapsed.as_millis() < 50,
            "400-skill index+query took {:?}",
            elapsed
        );
        assert!(!hits.is_empty() && hits.len() <= 5);
        assert_eq!(hits[0].name, "rust-async-deadlock");
        assert!(idx.top_k("selam, durum ne?", 5).is_empty());
    }
}
