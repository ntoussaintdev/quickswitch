//! What's new, from `CHANGELOG.md` built into the app, and version numbers.
//!
//! The changelog keeps one section per release, headed
//! `## [X.Y.Z] - YYYY-MM-DD`, with `- ` bullets under `### Added` and the
//! like. What's new shows the bullets as plain text.

/// The changelog this build was made with.
pub const CHANGELOG: &str = include_str!("../CHANGELOG.md");

/// A version as three numbers, so 0.4.10 sorts after 0.4.9. A leading "v"
/// is accepted; anything else that isn't X.Y.Z gives `None`.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let v = (next()?, next()?, next()?);
    parts.next().is_none().then_some(v)
}

/// `candidate` is a higher version than `current`. Unreadable versions are
/// never newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// One release's lines, as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionNotes {
    pub version: String,
    pub date: String,
    pub lines: Vec<String>,
}

/// Every release section in `text`, in file order (newest first).
pub fn sections(text: &str) -> Vec<VersionNotes> {
    let mut out: Vec<VersionNotes> = Vec::new();
    let mut in_comment = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if in_comment {
            in_comment = !trimmed.contains("-->");
            continue;
        }
        if trimmed.starts_with("<!--") {
            in_comment = !trimmed.contains("-->");
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## [") {
            let Some((version, after)) = rest.split_once(']') else {
                continue;
            };
            let date = after.trim().trim_start_matches('-').trim().to_string();
            out.push(VersionNotes {
                version: version.trim().to_string(),
                date,
                lines: Vec::new(),
            });
            continue;
        }
        let Some(current) = out.last_mut() else { continue };
        if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            current.lines.push(plain(item));
        } else if !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && line.starts_with(char::is_whitespace)
            && let Some(last) = current.lines.last_mut()
        {
            // A wrapped bullet: join it to the line it continues.
            last.push(' ');
            last.push_str(&plain(trimmed));
        }
    }
    out
}

/// The lines of every release after `previous`, up to and including
/// `current`, newest first. Empty when nothing is newer.
pub fn notes_since(text: &str, previous: &str, current: &str) -> Vec<VersionNotes> {
    let (Some(prev), Some(cur)) = (parse_version(previous), parse_version(current)) else {
        return Vec::new();
    };
    sections(text)
        .into_iter()
        .filter(|s| parse_version(&s.version).is_some_and(|v| v > prev && v <= cur) && !s.lines.is_empty())
        .collect()
}

/// Markdown bullet text as plain text: `**bold**`, `` `code` `` and
/// `[text](address)` lose their marks.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("**") {
            rest = r;
        } else if let Some(r) = rest.strip_prefix('`') {
            rest = r;
        } else if let Some(r) = rest.strip_prefix('[')
            && let Some((label, after)) = r.split_once("](")
            && let Some((_, tail)) = after.split_once(')')
        {
            out.push_str(label);
            rest = tail;
        } else {
            let c = rest.chars().next().unwrap_or_default();
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}
