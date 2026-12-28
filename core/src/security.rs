//! Mandatory sensitive-path rules and the access scope derived from the active configuration.

use crate::config::{Config, expand_tilde};
use crate::indexer::ExclusionMatcher;
use crate::models::{ChangeEvent, FileInfo, IndexTier, SearchResponse};
use anyhow::{Result, anyhow};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Bump whenever the rules below change, so that writers purge newly covered rows once.
pub const SENSITIVE_RULES_VERSION: i64 = 1;

/// Single message for every refusal: it does not reveal whether the path exists or why it is refused.
pub const ACCESS_DENIED: &str = "Access denied: path is unavailable or outside the indexed scope";

const ALLOWED_ENV_SAMPLES: [&str; 3] = [".env.example", ".env.sample", ".env.template"];

const SENSITIVE_NAMES: [&str; 16] = [
    // Credential files
    "auth.json",
    "credentials.json",
    "service-account.json",
    "application_default_credentials.json",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    "id_rsa",
    "id_ed25519",
    "id_dsa",
    "id_ecdsa",
    // Credential directories
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
];

const SENSITIVE_SUFFIXES: [&str; 7] = [".env", ".pem", ".key", ".p12", ".pfx", ".kdbx", ".jks"];

fn starts_with_ignore_case(name: &str, prefix: &str) -> bool {
    name.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn ends_with_ignore_case(name: &str, suffix: &str) -> bool {
    name.len()
        .checked_sub(suffix.len())
        .is_some_and(|at| name.as_bytes()[at..].eq_ignore_ascii_case(suffix.as_bytes()))
}

fn is_sensitive_name(name: &str) -> bool {
    // Desktop actions trim the path they receive, so ".env " must not be a way to reach ".env".
    let name = name.trim();
    if ALLOWED_ENV_SAMPLES
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
    {
        return false;
    }
    starts_with_ignore_case(name, ".env.")
        || SENSITIVE_NAMES.iter().any(|s| name.eq_ignore_ascii_case(s))
        || SENSITIVE_SUFFIXES
            .iter()
            .any(|s| ends_with_ignore_case(name, s))
}

/// Whether any component of `path` is sensitive. The rules ignore ASCII case, look only at names (so
/// they also work for deleted paths) and cannot be relaxed by configuration.
pub fn is_sensitive_path(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(name) => is_sensitive_name(&name.to_string_lossy()),
        _ => false,
    })
}

fn denied() -> anyhow::Error {
    anyhow!(ACCESS_DENIED)
}

pub fn is_access_denied(err: &anyhow::Error) -> bool {
    err.to_string() == ACCESS_DENIED
}

/// Canonicalize `path`, or its nearest existing ancestor when the rest does not exist.
/// Dangling symlinks, unreadable parents and `..` below a missing directory are not resolvable.
fn canonicalize_allow_missing(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        match fs::symlink_metadata(existing) {
            Ok(_) => {
                let mut resolved = fs::canonicalize(existing).ok()?;
                resolved.extend(missing.iter().rev());
                return Some(resolved);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                missing.push(existing.file_name()?);
                existing = existing.parent()?;
            }
            Err(_) => return None,
        }
    }
}

struct ScopeRoot {
    configured: PathBuf,
    canonical: PathBuf,
}

impl ScopeRoot {
    /// `path` as the scanner names it: below the configured root, whichever spelling was given.
    fn view(&self, path: &Path) -> Option<PathBuf> {
        let rel = path
            .strip_prefix(&self.configured)
            .or_else(|_| path.strip_prefix(&self.canonical))
            .ok()?;
        Some(self.join(rel))
    }

    fn join(&self, rel: &Path) -> PathBuf {
        if rel.as_os_str().is_empty() {
            self.configured.clone()
        } else {
            self.configured.join(rel)
        }
    }
}

/// What may be read, acted on or reported under one configuration: paths below an enabled root that
/// are neither excluded by the user, nor BetterIndex's own data, nor sensitive.
pub struct AccessPolicy {
    matcher: ExclusionMatcher,
    roots: Vec<ScopeRoot>,
}

impl AccessPolicy {
    pub fn from_config(cfg: &Config) -> Self {
        let mut configured: Vec<&PathBuf> = IndexTier::ALL
            .into_iter()
            .map(|t| cfg.tiers.get(t))
            .filter(|tc| tc.enabled)
            .flat_map(|tc| &tc.roots)
            .collect();
        if configured.is_empty() {
            configured = cfg.roots.iter().collect(); // same legacy fallback as TierRouter
        }
        let roots = configured
            .into_iter()
            .map(|raw| expand_tilde(raw))
            .filter(|root| root.is_absolute())
            .map(|configured| ScopeRoot {
                canonical: canonicalize_allow_missing(&configured)
                    .unwrap_or_else(|| configured.clone()),
                configured,
            })
            .collect();
        Self {
            matcher: ExclusionMatcher::from_config(cfg),
            roots,
        }
    }

    fn is_view_excluded(&self, view: &Path, root: &ScopeRoot) -> bool {
        // The scanner never descends into an excluded directory, so its ancestors count as well.
        self.matcher.is_excluded(view)
            || view
                .ancestors()
                .take_while(|a| *a != root.configured)
                .skip(1)
                .any(|a| self.matcher.matches_glob(a))
    }

    /// Whether an indexed path may be reported. Purely lexical, so it also covers deleted files.
    pub fn allows_indexed(&self, path: &Path) -> bool {
        path.is_absolute()
            && !path.components().any(|c| c == Component::ParentDir)
            && !self.matcher.is_forbidden(path)
            && self.roots.iter().any(|root| {
                root.view(path)
                    .is_some_and(|view| !self.is_view_excluded(&view, root))
            })
    }

    fn resolve(&self, raw: &str, must_exist: bool) -> Result<PathBuf> {
        let requested = expand_tilde(Path::new(raw));
        if !requested.is_absolute() || self.matcher.is_forbidden(&requested) {
            return Err(denied());
        }
        // The spelling of the request must not cross an excluded directory either.
        let mut spelled = self
            .roots
            .iter()
            .filter_map(|root| Some((root, root.view(&requested)?)))
            .peekable();
        if spelled.peek().is_some() && spelled.all(|(root, v)| self.is_view_excluded(&v, root)) {
            return Err(denied());
        }

        let canonical = if must_exist {
            fs::canonicalize(&requested).ok()
        } else {
            canonicalize_allow_missing(&requested)
        }
        .filter(|p| !self.matcher.is_forbidden(p))
        .ok_or_else(denied)?;

        self.roots
            .iter()
            .filter_map(|root| {
                let view = root.join(canonical.strip_prefix(&root.canonical).ok()?);
                (!self.is_view_excluded(&view, root)).then_some((root, view))
            })
            // Prefer the spelling that was asked for, then the most specific root.
            .max_by_key(|(root, view)| (*view == requested, root.canonical.components().count()))
            .map(|(_, view)| view)
            .ok_or_else(denied)
    }

    /// Authorize an existing path. The result is free of `..` and of symlinks below its root, and is
    /// spelled the way the index stores it.
    pub fn authorize(&self, raw: &str) -> Result<PathBuf> {
        self.resolve(raw, true)
    }

    /// Like `authorize`, but also accepts paths that no longer exist, for index lookups.
    pub fn authorize_indexed(&self, raw: &str) -> Result<PathBuf> {
        self.resolve(raw, false)
    }

    /// Authorize the target of a desktop action. Actions trim their argument, so the authorized path
    /// has to survive that unchanged.
    pub fn authorize_action(&self, raw: &str) -> Result<String> {
        let path = self.authorize(raw.trim())?;
        path.to_str()
            .filter(|s| s.trim() == *s)
            .map(String::from)
            .ok_or_else(denied)
    }

    /// Authorize the directory a terminal would open for `raw` (the parent if it is a file).
    pub fn authorize_terminal(&self, raw: &str) -> Result<String> {
        let path = self.authorize_action(raw)?;
        if Path::new(&path).is_dir() {
            return Ok(path);
        }
        let parent = Path::new(&path)
            .parent()
            .and_then(Path::to_str)
            .ok_or_else(denied)?;
        self.authorize_action(parent)
    }

    pub fn filter_search(&self, mut resp: SearchResponse) -> SearchResponse {
        resp.hits
            .retain(|h| self.allows_indexed(Path::new(&h.path)));
        resp
    }

    /// Drop events outside the scope and forget a rename source that is outside of it.
    pub fn filter_events(&self, mut events: Vec<ChangeEvent>) -> Vec<ChangeEvent> {
        events.retain_mut(|ev| {
            ev.old_path
                .take_if(|old| !self.allows_indexed(Path::new(old)));
            self.allows_indexed(Path::new(&ev.path))
        });
        events
    }

    pub fn filter_file_info(&self, mut info: FileInfo) -> Option<FileInfo> {
        if !self.allows_indexed(Path::new(&info.path)) {
            return None;
        }
        info.recent_changes = self.filter_events(info.recent_changes);
        Some(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_component_exclusions_above_a_root_do_not_apply_to_it() {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let shared = base.join("outer/shared");
        let root = shared.join("project");
        fs::create_dir_all(root.join("tool/cache/deep")).unwrap();
        for file in [
            root.join("report.md"),
            root.join("tool/cache/deep/a.md"),
            shared.join("outside.md"),
        ] {
            fs::write(file, "x").unwrap();
        }

        let mut cfg = Config {
            data_dir: Some(base.join("data")),
            exclude_patterns: vec!["outer/shared".into(), "tool/cache".into()],
            ..Default::default()
        };
        cfg.tiers.hot.roots = vec![root.clone()];
        cfg.tiers.warm.roots.clear();
        cfg.tiers.cold.roots.clear();
        let policy = AccessPolicy::from_config(&cfg);

        for path in [root.clone(), root.join("report.md")] {
            assert!(policy.allows_indexed(&path), "{path:?}");
            assert_eq!(
                policy.authorize_terminal(path.to_str().unwrap()).unwrap(),
                root.to_str().unwrap()
            );
        }
        for path in [
            root.join("tool/cache"),
            root.join("tool/cache/deep/a.md"),
            shared.clone(),
            shared.join("outside.md"),
        ] {
            assert!(!policy.allows_indexed(&path), "{path:?}");
            let err = policy
                .authorize_terminal(path.to_str().unwrap())
                .unwrap_err();
            assert!(is_access_denied(&err), "{path:?}");
        }
    }

    #[test]
    fn sensitive_rules_match_components_ignoring_ascii_case() {
        for p in [
            "/w/.env",
            "/w/.ENV",
            "/w/.env.local",
            "/w/.env.example.bak",
            "/w/prod.env",
            "/w/Auth.json",
            "/w/credentials.json",
            "/w/service-account.json",
            "/w/application_default_credentials.json",
            "/w/.netrc",
            "/w/.npmrc",
            "/w/.pypirc",
            "/w/.git-credentials",
            "/w/id_rsa",
            "/w/ID_ED25519",
            "/w/id_dsa",
            "/w/id_ecdsa",
            "/w/a.pem",
            "/w/a.KEY",
            "/w/a.p12",
            "/w/a.pfx",
            "/w/a.kdbx",
            "/w/a.jks",
            "/w/.ssh/config",
            "/w/.AWS/deep/file.txt",
            "/w/.gnupg",
            "/w/.kube/config",
            "/w/.env ",
        ] {
            assert!(is_sensitive_path(Path::new(p)), "{p}");
        }
        for p in [
            "/w/.env.example",
            "/w/.env.sample",
            "/w/.ENV.Template",
            "/w/.environment",
            "/w/package.json",
            "/w/my-auth.json",
            "/w/ssh/config",
            "/w/keyboard.txt",
            "/w/monkey",
            "/w/인증.키",
            "/w/한글 문서.hwpx",
            "/",
        ] {
            assert!(!is_sensitive_path(Path::new(p)), "{p}");
        }
    }
}
