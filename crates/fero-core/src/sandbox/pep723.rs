//! PEP 723 inline script metadata parser for Python tools.

use anyhow::Context;
use serde::{Deserialize, Serialize};

/// Parsed PEP 723 script block.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Pep723Metadata {
    /// Python version requirement (e.g., ">=3.10").
    #[serde(default)]
    pub requires_python: Option<String>,
    /// List of dependencies (package names or "pkg@version" or "pkg[extra]@version").
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// Optional: fero-specific metadata extracted from comments.
    #[serde(default)]
    pub fero_summary: Option<String>,
    #[serde(default)]
    pub fero_env: Vec<String>,
}

/// Parse PEP 723 metadata from a Python script file.
/// Supports both `# /// script` block and `# fero:` comment metadata.
pub fn parse_pep723(path: impl AsRef<std::path::Path>) -> anyhow::Result<Pep723Metadata> {
    let path_ref = path.as_ref();
    let content = std::fs::read_to_string(path_ref)
        .with_context(|| format!("read script file: {}", path_ref.display()))?;

    let mut meta = Pep723Metadata::default();
    let mut in_script_block = false;

    for line in content.lines() {
        let trimmed = line.trim_start();

        if trimmed.starts_with("# /// script") {
            in_script_block = true;
            continue;
        }
        if in_script_block && trimmed.starts_with("# ///") {
            in_script_block = false;
            continue;
        }
        if in_script_block {
            let unwrapped = if let Some(rest) = trimmed.strip_prefix("# ") {
                rest
            } else if let Some(rest) = trimmed.strip_prefix('#') {
                rest.trim_start()
            } else {
                trimmed
            };

            if let Some((key, value)) = unwrapped.split_once('=') {
                match key.trim() {
                    "requires-python" => {
                        let v = value.trim().trim_matches('"').trim_matches('\'');
                        meta.requires_python = Some(v.to_string());
                    }
                    "dependencies" => {
                        // Parse the TOML array using a small synthetic document.
                        if let Ok(parsed) = toml::from_str::<Pep723Deps>(&format!(
                            "dependencies = {}",
                            value.trim()
                        )) {
                            meta.dependencies = parsed.dependencies;
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("# fero:") {
            let rest = rest.trim_start();
            if let Some((key, value)) = rest.split_once(' ') {
                match key {
                    "summary" => meta.fero_summary = Some(value.to_string()),
                    "env" => {
                        meta.fero_env = value.split(',').map(|s| s.trim().to_string()).collect()
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(meta)
}

#[derive(Deserialize)]
struct Pep723Deps {
    #[serde(default)]
    dependencies: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn parses_pep723_block() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "# /// script").unwrap();
        writeln!(f, "# requires-python = \">=3.10\"").unwrap();
        writeln!(f, "# dependencies = [\"requests\", \"click@8.1\"]").unwrap();
        writeln!(f, "# ///").unwrap();
        writeln!(f, "print('hello')").unwrap();
        f.flush().unwrap();

        let meta = parse_pep723(f.path()).unwrap();
        assert_eq!(meta.requires_python, Some(">=3.10".into()));
        assert_eq!(meta.dependencies, vec!["requests", "click@8.1"]);
    }

    #[test]
    fn parses_fero_comment_metadata() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "# fero:summary Echo tool for testing sandbox isolation").unwrap();
        writeln!(f, "# fero:env API_KEY, DATABASE_URL").unwrap();
        writeln!(f, "print('hello')").unwrap();
        f.flush().unwrap();

        let meta = parse_pep723(f.path()).unwrap();
        assert_eq!(
            meta.fero_summary,
            Some("Echo tool for testing sandbox isolation".into())
        );
        assert_eq!(meta.fero_env, vec!["API_KEY", "DATABASE_URL"]);
    }

    #[test]
    fn handles_missing_block() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "print('no metadata')").unwrap();
        f.flush().unwrap();

        let meta = parse_pep723(f.path()).unwrap();
        assert_eq!(meta.requires_python, None);
        assert!(meta.dependencies.is_empty());
    }
}
