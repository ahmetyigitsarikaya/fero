//! Zero-token-waste `tree-sitter` AST indexer & symbol reader.

pub mod parser;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use tokio::sync::RwLock;
use walkdir::WalkDir;

use crate::error::{CoreError, Result};
use crate::tools::ToolOutput;
pub use parser::{extract_symbols, SupportedLang, SymbolEntry};

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    ".fero",
    "dist",
    "build",
];

#[derive(Debug, Clone)]
struct CachedFileSymbols {
    mtime_nanos: u128,
    size: u64,
    symbols: Vec<SymbolEntry>,
}

/// Cached multi-language `tree-sitter` AST indexer for a workspace.
#[derive(Clone, Default)]
pub struct AstIndexer {
    cache: Arc<RwLock<HashMap<String, CachedFileSymbols>>>,
}

impl AstIndexer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a compact symbol map under `workspace` (optionally scoped to `subpath`), capped at `max_symbols`.
    pub async fn ast_map(
        &self,
        workspace: &Path,
        subpath: Option<&str>,
        max_symbols: usize,
    ) -> Result<ToolOutput> {
        let target_root = match subpath.map(str::trim).filter(|s| !s.is_empty()) {
            Some(rel) => {
                let candidate = workspace.join(rel);
                let canon_ws = workspace
                    .canonicalize()
                    .unwrap_or_else(|_| workspace.to_path_buf());
                let canon_cand = candidate
                    .canonicalize()
                    .map_err(|e| CoreError::Config(format!("invalid path '{rel}': {e}")))?;
                if !canon_cand.starts_with(&canon_ws) {
                    return Err(CoreError::PermissionDenied("path escapes workspace".into()));
                }
                candidate
            }
            None => workspace.to_path_buf(),
        };

        let mut files = Vec::new();
        if target_root.is_file() {
            files.push(target_root);
        } else {
            let walker = WalkDir::new(&target_root)
                .into_iter()
                .filter_entry(|entry| {
                    if entry.depth() == 0 {
                        return true;
                    }
                    let name = entry.file_name().to_str().unwrap_or("");
                    if entry.file_type().is_dir() {
                        return !IGNORED_DIRS.contains(&name);
                    }
                    true
                });
            for entry in walker.flatten() {
                if entry.file_type().is_file() && SupportedLang::from_path(entry.path()).is_some() {
                    files.push(entry.path().to_path_buf());
                }
            }
        }
        files.sort();

        let mut all_symbols = Vec::new();
        let mut truncated = false;

        for file in files {
            if all_symbols.len() >= max_symbols {
                truncated = true;
                break;
            }
            let symbols = self.symbols_for_file(workspace, &file).await?;
            for sym in symbols {
                if all_symbols.len() >= max_symbols {
                    truncated = true;
                    break;
                }
                all_symbols.push(sym);
            }
        }

        let outline_lines: Vec<String> = all_symbols
            .iter()
            .map(|s| {
                format!(
                    "{}:{}-{} [{}] {}",
                    s.file_path, s.start_line, s.end_line, s.kind, s.signature
                )
            })
            .collect();

        Ok(ToolOutput {
            ok: true,
            value: serde_json::json!({
                "outline": outline_lines.join("\n"),
                "symbols": all_symbols,
                "count": outline_lines.len(),
                "truncated": truncated,
            }),
        })
    }

    /// Read ONLY the exact line range for `symbol` in `rel_path` (with optional `context_lines`).
    pub async fn read_symbol(
        &self,
        workspace: &Path,
        rel_path: &str,
        symbol_query: &str,
        context_lines: usize,
    ) -> Result<ToolOutput> {
        let target = workspace.join(rel_path);
        let canon_ws = workspace
            .canonicalize()
            .unwrap_or_else(|_| workspace.to_path_buf());
        let canon_target = target
            .canonicalize()
            .map_err(|e| CoreError::Config(format!("invalid path '{rel_path}': {e}")))?;
        if !canon_target.starts_with(&canon_ws) {
            return Err(CoreError::PermissionDenied("path escapes workspace".into()));
        }

        let symbols = self.symbols_for_file(workspace, &target).await?;
        let matches: Vec<SymbolEntry> = symbols
            .into_iter()
            .filter(|s| s.name == symbol_query || s.name.ends_with(&format!("::{symbol_query}")))
            .collect();

        if matches.is_empty() {
            return Ok(ToolOutput {
                ok: false,
                value: serde_json::json!({
                    "error": format!("symbol '{symbol_query}' not found in '{rel_path}'"),
                }),
            });
        }

        let content = tokio::fs::read_to_string(&target).await?;
        let lines: Vec<&str> = content.lines().collect();

        let mut slices = Vec::new();
        for m in &matches {
            let start = m.start_line.saturating_sub(1 + context_lines);
            let end = (m.end_line + context_lines).min(lines.len());
            let numbered: Vec<String> = lines
                .get(start..end)
                .unwrap_or(&[])
                .iter()
                .enumerate()
                .map(|(i, line)| format!("{:>4} | {line}", start + i + 1))
                .collect();
            slices.push(serde_json::json!({
                "name": m.name,
                "kind": m.kind,
                "start_line": m.start_line,
                "end_line": m.end_line,
                "slice_start": start + 1,
                "slice_end": end,
                "code": numbered.join("\n"),
            }));
        }

        Ok(ToolOutput {
            ok: true,
            value: serde_json::json!({
                "path": rel_path.replace('\\', "/"),
                "symbol": symbol_query,
                "matches": slices,
            }),
        })
    }

    async fn symbols_for_file(
        &self,
        workspace: &Path,
        abs_path: &Path,
    ) -> Result<Vec<SymbolEntry>> {
        let Some(lang) = SupportedLang::from_path(abs_path) else {
            return Ok(Vec::new());
        };

        let meta = tokio::fs::metadata(abs_path).await?;
        let size = meta.len();
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        let rel_path = abs_path
            .strip_prefix(workspace)
            .unwrap_or(abs_path)
            .to_string_lossy()
            .replace('\\', "/");

        if let Some(cached) = self.cache.read().await.get(&rel_path) {
            if cached.mtime_nanos == mtime_nanos && cached.size == size {
                return Ok(cached.symbols.clone());
            }
        }

        let source = tokio::fs::read_to_string(abs_path).await?;
        let symbols = extract_symbols(&rel_path, lang, &source);
        self.cache.write().await.insert(
            rel_path,
            CachedFileSymbols {
                mtime_nanos,
                size,
                symbols: symbols.clone(),
            },
        );
        Ok(symbols)
    }
}

/// Convert `ast.map` / `ast.symbol` JSON arguments cleanly.
pub fn parse_max_symbols(args: &Value) -> usize {
    args.get("max_symbols")
        .and_then(|v| v.as_u64())
        .unwrap_or(150)
        .clamp(1, 1000) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn extracts_rust_python_ts_js_symbols_and_reads_exact_slice() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();

        std::fs::write(
            tmp.path().join("src/lib.rs"),
            r#"pub struct Widget {
    pub id: u32,
}

impl Widget {
    pub fn render(&self) -> String {
        format!("widget:{}", self.id)
    }
}

pub fn helper_fn(x: i32) -> i32 {
    x + 1
}
"#,
        )
        .unwrap();

        std::fs::write(
            tmp.path().join("src/app.py"),
            r#"class Greeter:
    def greet(self, name: str) -> str:
        return f"hi {name}"

def top_level(a: int) -> int:
    return a * 2
"#,
        )
        .unwrap();

        std::fs::write(
            tmp.path().join("src/index.ts"),
            r#"export interface Config {
    port: number;
}

export class Server {
    start(): void {
        console.log("up");
    }
}

export function boot(cfg: Config): number {
    return cfg.port;
}
"#,
        )
        .unwrap();

        let indexer = AstIndexer::new();
        let map_out = indexer.ast_map(tmp.path(), None, 100).await.unwrap();
        assert!(map_out.ok);
        let symbols: Vec<SymbolEntry> =
            serde_json::from_value(map_out.value["symbols"].clone()).unwrap();

        assert!(symbols
            .iter()
            .any(|s| s.name == "Widget" && s.kind == "struct" && s.start_line == 1));
        assert!(symbols
            .iter()
            .any(|s| s.name == "render" && s.kind == "method" && s.language == "rust"));
        assert!(symbols
            .iter()
            .any(|s| s.name == "helper_fn" && s.kind == "fn" && s.start_line == 11));
        assert!(symbols
            .iter()
            .any(|s| s.name == "Greeter" && s.kind == "class" && s.language == "python"));
        assert!(symbols
            .iter()
            .any(|s| s.name == "top_level" && s.kind == "fn" && s.language == "python"));
        assert!(symbols
            .iter()
            .any(|s| s.name == "Config" && s.kind == "interface" && s.language == "typescript"));
        assert!(symbols
            .iter()
            .any(|s| s.name == "boot" && s.kind == "fn" && s.language == "typescript"));

        // read_symbol returns ONLY the target slice
        let slice_out = indexer
            .read_symbol(tmp.path(), "src/lib.rs", "helper_fn", 0)
            .await
            .unwrap();
        assert!(slice_out.ok);
        let code = slice_out.value["matches"][0]["code"].as_str().unwrap();
        assert!(code.contains("pub fn helper_fn"));
        assert!(!code.contains("pub struct Widget"));

        // Unknown symbol returns ok: false cleanly
        let missing = indexer
            .read_symbol(tmp.path(), "src/lib.rs", "does_not_exist", 0)
            .await
            .unwrap();
        assert!(!missing.ok);
    }
}
