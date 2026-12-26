//! `tree-sitter` multi-language AST parser & symbol extractor.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tree_sitter::{Language, Node, Parser};

/// Extracted symbol metadata for a single definition in a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolEntry {
    pub file_path: String,
    pub language: String,
    pub kind: String,
    pub name: String,
    pub signature: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportedLang {
    Rust,
    Python,
    TypeScript,
    Tsx,
    JavaScript,
}

impl SupportedLang {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Some(Self::Rust),
            "py" => Some(Self::Python),
            "ts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::TypeScript | Self::Tsx => "typescript",
            Self::JavaScript => "javascript",
        }
    }

    fn language(self) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        }
    }
}

/// Parse `source` and extract all top-level and nested symbol definitions.
pub fn extract_symbols(rel_path: &str, lang: SupportedLang, source: &str) -> Vec<SymbolEntry> {
    let mut parser = Parser::new();
    if parser.set_language(&lang.language()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };

    let bytes = source.as_bytes();
    let mut out = Vec::new();
    walk_node(tree.root_node(), rel_path, lang, bytes, &mut out);
    out
}

fn walk_node(
    node: Node<'_>,
    rel_path: &str,
    lang: SupportedLang,
    src: &[u8],
    out: &mut Vec<SymbolEntry>,
) {
    if let Some(entry) = try_extract_node(node, rel_path, lang, src) {
        out.push(entry);
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, rel_path, lang, src, out);
    }
}

fn try_extract_node(
    node: Node<'_>,
    rel_path: &str,
    lang: SupportedLang,
    src: &[u8],
) -> Option<SymbolEntry> {
    let node_kind = node.kind();
    let sym_kind = match lang {
        SupportedLang::Rust => match node_kind {
            "function_item" => {
                if has_ancestor_kind(node, "impl_item") || has_ancestor_kind(node, "trait_item") {
                    "method"
                } else {
                    "fn"
                }
            }
            "struct_item" => "struct",
            "enum_item" => "enum",
            "trait_item" => "trait",
            "impl_item" => "impl",
            _ => return None,
        },
        SupportedLang::Python => match node_kind {
            "function_definition" => {
                if has_ancestor_kind(node, "class_definition") {
                    "method"
                } else {
                    "fn"
                }
            }
            "class_definition" => "class",
            _ => return None,
        },
        SupportedLang::TypeScript | SupportedLang::Tsx => match node_kind {
            "function_declaration" => "fn",
            "method_definition" => "method",
            "class_declaration" => "class",
            "interface_declaration" => "interface",
            _ => return None,
        },
        SupportedLang::JavaScript => match node_kind {
            "function_declaration" => "fn",
            "method_definition" => "method",
            "class_declaration" => "class",
            _ => return None,
        },
    };

    let name = extract_symbol_name(node, lang, src)?;
    let signature = extract_signature(node, src);
    let start_line = node.start_position().row + 1;
    let end_line = node.end_position().row + 1;

    Some(SymbolEntry {
        file_path: rel_path.to_string(),
        language: lang.label().to_string(),
        kind: sym_kind.to_string(),
        name,
        signature,
        start_line,
        end_line,
    })
}

fn has_ancestor_kind(mut node: Node<'_>, target: &str) -> bool {
    while let Some(parent) = node.parent() {
        if parent.kind() == target {
            return true;
        }
        node = parent;
    }
    false
}

fn extract_symbol_name(node: Node<'_>, lang: SupportedLang, src: &[u8]) -> Option<String> {
    if lang == SupportedLang::Rust && node.kind() == "impl_item" {
        let type_text = node
            .child_by_field_name("type")
            .and_then(|n| n.utf8_text(src).ok())
            .map(str::trim)?;
        if let Some(trait_text) = node
            .child_by_field_name("trait")
            .and_then(|n| n.utf8_text(src).ok())
            .map(str::trim)
        {
            return Some(format!("{trait_text} for {type_text}"));
        }
        return Some(type_text.to_string());
    }

    if let Some(name_node) = node.child_by_field_name("name") {
        if let Ok(text) = name_node.utf8_text(src) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if matches!(
            child.kind(),
            "identifier" | "type_identifier" | "property_identifier"
        ) {
            if let Ok(text) = child.utf8_text(src) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

fn extract_signature(node: Node<'_>, src: &[u8]) -> String {
    let text = node.utf8_text(src).unwrap_or("");
    let header = match text.find('{') {
        Some(idx) => &text[..idx],
        None => text.lines().next().unwrap_or(text),
    };
    let compact: String = header.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = compact.trim_end_matches(':').trim();
    if trimmed.chars().count() > 140 {
        let mut s: String = trimmed.chars().take(137).collect();
        s.push_str("...");
        s
    } else {
        trimmed.to_string()
    }
}
