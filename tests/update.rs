//! T2 — updates: feed parsing, checks of a downloaded installer, sources,
//! installed-copy detection.

use std::path::Path;

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use quickswitch::update::{Feed, Source, decode_public_key, installer_name, parse_feed, same_dir, verify};
use sha2::{Digest, Sha256};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn signed(bytes: &[u8], key: &SigningKey, version: &str) -> Feed {
    Feed {
        version: version.into(),
        installer: installer_name(version),
        size: bytes.len() as u64,
        sha256: Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect(),
        signature: B64.encode(key.sign(bytes).to_bytes()),
        changes: Vec::new(),
        published_at: None,
    }
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

#[test]
fn good_feed_parses() {
    let text = r#"{"version":"0.5.1","installer":"QuickSwitch-0.5.1-setup.exe","size":3,"sha256":"ab",
        "signature":"cd","changes":[{"version":"0.5.1","date":"2026-12-13","changes":["A line."]}],
        "publishedAt":"2026-12-13T10:00:00Z"}"#;
    let feed = parse_feed(text).unwrap();
    assert_eq!(feed.version, "0.5.1");
    assert_eq!(feed.changes[0].changes, ["A line."]);
}

#[test]
fn bad_feeds_are_refused() {
    assert!(parse_feed(r#"{"version":"0.5.1"}"#).is_err());
    assert!(parse_feed("not json").is_err());
    let other_name = r#"{"version":"0.5.1","installer":"..\\evil.exe","size":3,"sha256":"ab","signature":"cd"}"#;
    assert!(parse_feed(other_name).unwrap_err().contains("unexpected installer"));
    let bad_version =
        r#"{"version":"latest","installer":"QuickSwitch-latest-setup.exe","size":3,"sha256":"ab","signature":"cd"}"#;
    assert!(parse_feed(bad_version).is_err());
}

#[test]
fn a_signed_installer_passes() {
    let k = key(7);
    let bytes = b"installer bytes".to_vec();
    let feed = signed(&bytes, &k, "0.5.1");
    assert_eq!(verify(&bytes, &feed, &k.verifying_key().to_bytes()), Ok(()));
}

#[test]
fn changed_bytes_fail_the_checksum() {
    let k = key(7);
    let bytes = b"installer bytes".to_vec();
    let feed = signed(&bytes, &k, "0.5.1");
    let mut changed = bytes.clone();
    changed[0] ^= 1;
    assert!(
        verify(&changed, &feed, &k.verifying_key().to_bytes())
            .unwrap_err()
            .contains("checksum")
    );
}

#[test]
fn wrong_size_fails_first() {
    let k = key(7);
    let bytes = b"installer bytes".to_vec();
    let feed = signed(&bytes, &k, "0.5.1");
    assert!(
        verify(b"short", &feed, &k.verifying_key().to_bytes())
            .unwrap_err()
            .contains("size")
    );
}

#[test]
fn another_key_fails_the_signature() {
    let bytes = b"installer bytes".to_vec();
    let feed = signed(&bytes, &key(7), "0.5.1");
    let err = verify(&bytes, &feed, &key(8).verifying_key().to_bytes()).unwrap_err();
    assert!(err.contains("signature"), "{err}");
}

#[test]
fn public_keys_decode_to_32_bytes() {
    let k = key(3).verifying_key().to_bytes();
    assert_eq!(decode_public_key(&B64.encode(k)), Some(k));
    assert_eq!(decode_public_key("c2hvcnQ="), None);
    assert_eq!(decode_public_key("not base64!"), None);
}

#[test]
fn sources_need_a_repo_and_a_key() {
    let k = B64.encode(key(3).verifying_key().to_bytes());
    let s = Source::from_parts("someone/quickswitch", &k).unwrap();
    assert_eq!(
        s.feed_url(),
        "https://github.com/someone/quickswitch/releases/latest/download/latest.json"
    );
    let feed = signed(b"x", &key(3), "0.5.1");
    assert_eq!(
        s.installer_url(&feed),
        "https://github.com/someone/quickswitch/releases/download/v0.5.1/QuickSwitch-0.5.1-setup.exe"
    );
    assert!(Source::from_parts("no-slash", &k).is_none());
    assert!(Source::from_parts("a/b?x=1", &k).is_none());
    assert!(Source::from_parts("someone/quickswitch", "").is_none());
}

#[test]
fn installed_copy_matches_install_location() {
    let dir = Path::new(r"C:\Users\me\AppData\Local\Programs\QuickSwitch");
    assert!(same_dir(dir, r"C:\Users\me\AppData\Local\Programs\QuickSwitch\"));
    assert!(same_dir(dir, r"c:\users\me\appdata\local\programs\quickswitch"));
    assert!(!same_dir(
        Path::new(r"C:\src\quickswitch\target\release"),
        r"C:\Users\me\AppData\Local\Programs\QuickSwitch\"
    ));
    assert!(!same_dir(dir, ""));
}
