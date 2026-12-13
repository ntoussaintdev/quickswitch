//! T2 — What's new from CHANGELOG.md, and version order.

use quickswitch::changelog::{CHANGELOG, is_newer, notes_since, parse_version, plain, sections};

const SAMPLE: &str = "# Changelog

<!--
## [9.9.9] - in a comment, ignored
-->

## [0.5.0] - 2026-12-12

### Added
- **Updates**: QuickSwitch updates itself. See `Settings` and the [Releases page](https://example.com).
- A tip
  that wraps.

## [0.4.4] - 2026-11-29

### Fixed
- Programs get the current PATH.

## [0.4.3] - 2026-11-13

- Older.
";

#[test]
fn versions_compare_as_numbers() {
    assert!(is_newer("0.4.10", "0.4.9"));
    assert!(is_newer("0.5.0", "0.4.99"));
    assert!(is_newer("v1.0.0", "0.9.9"));
    assert!(!is_newer("0.5.0", "0.5.0"));
    assert!(!is_newer("0.4.4", "0.5.0"));
    assert!(!is_newer("garbage", "0.1.0"));
    assert_eq!(parse_version("1.2"), None);
    assert_eq!(parse_version("1.2.3.4"), None);
}

#[test]
fn markdown_marks_are_removed() {
    assert_eq!(
        plain("**Bold** and `code` and [a link](https://x.y/z)."),
        "Bold and code and a link."
    );
    assert_eq!(plain("a [bracket] stays"), "a [bracket] stays");
}

#[test]
fn sections_read_bullets_and_skip_comments() {
    let s = sections(SAMPLE);
    assert_eq!(
        s.iter().map(|v| v.version.as_str()).collect::<Vec<_>>(),
        ["0.5.0", "0.4.4", "0.4.3"]
    );
    assert_eq!(s[0].date, "2026-12-12");
    assert_eq!(
        s[0].lines,
        [
            "Updates: QuickSwitch updates itself. See Settings and the Releases page.",
            "A tip that wraps."
        ]
    );
}

#[test]
fn notes_since_lists_versions_after_the_previous_one() {
    let n = notes_since(SAMPLE, "0.4.3", "0.5.0");
    assert_eq!(
        n.iter().map(|v| v.version.as_str()).collect::<Vec<_>>(),
        ["0.5.0", "0.4.4"]
    );
    assert!(notes_since(SAMPLE, "0.5.0", "0.5.0").is_empty());
    // A downgrade shows nothing.
    assert!(notes_since(SAMPLE, "0.6.0", "0.5.0").is_empty());
}

#[test]
fn the_changelog_has_this_version() {
    let version = env!("CARGO_PKG_VERSION");
    let s = sections(CHANGELOG);
    assert_eq!(
        s.first().map(|v| v.version.as_str()),
        Some(version),
        "CHANGELOG.md needs a section for {version} at the top"
    );
    assert!(!s[0].lines.is_empty());
}
