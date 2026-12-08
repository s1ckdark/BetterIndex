use std::path::Path;
use unicode_normalization::UnicodeNormalization;

/// Normalize Unicode text to NFC so macOS NFD Hangul filenames match standard NFC queries.
pub fn normalize_nfc(input: &str) -> String {
    input.nfc().collect()
}

/// Normalize to NFC and lowercase for case-insensitive matching.
pub fn normalize_search(input: &str) -> String {
    input.nfc().collect::<String>().to_lowercase()
}

/// Extract Korean initial consonants (초성) from a string.
/// Non-Hangul characters are preserved as lowercase so mixed queries like "ㅂㅌindex" work too.
const CHOSUNG_TABLE: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];

pub fn extract_chosung(input: &str) -> String {
    let nfc = normalize_nfc(input);
    let mut out = String::with_capacity(nfc.len());
    for ch in nfc.chars() {
        let code = ch as u32;
        if (0xAC00..=0xD7A3).contains(&code) {
            let idx = ((code - 0xAC00) / 588) as usize;
            out.push(CHOSUNG_TABLE[idx]);
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

/// Returns true if the string consists exclusively of Korean Jamo chosung characters (plus optional whitespace).
pub fn is_chosung_query(input: &str) -> bool {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut has_chosung = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if CHOSUNG_TABLE.contains(&ch) {
            has_chosung = true;
        } else {
            return false;
        }
    }
    has_chosung
}

/// Split a query into clean normalized search tokens.
pub fn tokenize_query(query: &str) -> Vec<String> {
    normalize_search(query)
        .split(|c: char| c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Build an FTS5 `unicode61` query using quoted prefix tokens: `"tok1"* AND "tok2"*`.
/// Returns None if no usable alphanumeric/Hangul tokens exist.
pub fn build_unicode61_fts_query(query: &str) -> Option<String> {
    let normalized = normalize_search(query);
    let tokens: Vec<String> = normalized
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| {
            let escaped = t.replace('"', "\"\"");
            format!("\"{escaped}\"*")
        })
        .collect();

    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

/// Build an FTS5 `trigram` query for tokens of length >= 3 Unicode chars.
pub fn build_trigram_fts_query(tokens: &[String]) -> Option<String> {
    let trigram_tokens: Vec<String> = tokens
        .iter()
        .filter(|t| t.chars().count() >= 3)
        .map(|t| {
            let escaped = t.replace('"', "\"\"");
            format!("\"{escaped}\"")
        })
        .collect();

    if trigram_tokens.is_empty() {
        None
    } else {
        Some(trigram_tokens.join(" AND "))
    }
}

/// Determine whether a path is a text/code/document file suitable for full-text indexing.
pub fn is_text_indexable_path(path: &Path) -> bool {
    // Skip generated lockfiles and minified web bundles from FTS content (filenames are still indexed)
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "cargo.lock"
                | "poetry.lock"
                | "composer.lock"
                | "gemfile.lock"
                | "podfile.lock"
                | "bun.lock"
                | "bun.lockb"
        ) || lower.ends_with(".min.js")
            || lower.ends_with(".min.css")
            || lower.ends_with(".bundle.js")
            || lower.ends_with(".d.ts")
            || lower.ends_with(".map")
        {
            return false;
        }
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    if let Some(ext) = ext.as_deref() {
        return matches!(
            ext,
            // Docs & prose
            "txt" | "md" | "markdown" | "mdx" | "rst" | "adoc" | "org" | "tex" | "log" | "csv" | "tsv"
            // Systems & native code
            | "rs" | "swift" | "m" | "mm" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "go" | "zig"
            // Web & scripting
            | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "vue" | "svelte"
            | "html" | "htm" | "css" | "scss" | "sass" | "less"
            | "py" | "pyi" | "rb" | "php" | "lua" | "pl" | "r" | "jl" | "ex" | "exs" | "erl"
            | "java" | "kt" | "kts" | "scala" | "cs" | "fs" | "dart" | "clj" | "hs"
            // Shell & DevOps
            | "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "dockerfile" | "tf" | "hcl" | "nix"
            // Data & config
            | "json" | "jsonc" | "jsonl" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf"
            | "xml" | "plist" | "svg" | "sql" | "graphql" | "gql" | "proto" | "prisma"
            | "env" | "properties" | "gradle" | "cmake" | "mk"
        );
    }

    // Extensionless well-known text files
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        return matches!(
            lower.as_str(),
            "makefile"
                | "dockerfile"
                | "readme"
                | "license"
                | "changelog"
                | "gemfile"
                | "podfile"
                | "procfile"
                | "justfile"
                | "vagrantfile"
                | ".gitignore"
                | ".dockerignore"
                | ".editorconfig"
                | ".env"
                | ".zshrc"
                | ".bashrc"
                | ".gitconfig"
        );
    }

    false
}

/// Safely decode file bytes into NFC-normalized text if it looks like UTF-8 text (no NUL bytes).
pub fn extract_text_content(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let check_len = bytes.len().min(8192);
    if bytes[..check_len].contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(normalize_nfc(s)),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfd_and_nfc_hangul_normalize_identically() {
        let nfc = "월간보고서.md";
        let nfd: String = nfc.nfd().collect();
        assert_ne!(nfc, nfd);
        assert_eq!(normalize_search(nfc), normalize_search(&nfd));
    }

    #[test]
    fn chosung_extraction_works() {
        assert_eq!(extract_chosung("보고서.md"), "ㅂㄱㅅ.md");
        assert!(is_chosung_query("ㅂㄱㅅ"));
        assert!(!is_chosung_query("보고서"));
    }

    #[test]
    fn fts_query_builders_escape_quotes() {
        let q = build_unicode61_fts_query("hello \"world\" 검색").unwrap();
        assert_eq!(q, "\"hello\"* AND \"world\"* AND \"검색\"*");
    }
}
