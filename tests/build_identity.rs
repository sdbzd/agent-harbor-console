#[path = "../src/build_identity.rs"]
mod identity;

use identity::resolve;
const SHA: &str = "08478ec0274cc59f12fd34da417eabf5ad11f3f0";

#[test]
fn local_build_is_not_a_release() {
    assert_eq!(resolve("0.1.0", None, (None, None), None, None).unwrap(), ("v0.1.0-dev".into(), "".into()));
}

#[test]
fn retry_gets_distinct_test_tag_and_keeps_sha() {
    for (retry, tag) in [("1", "v0.1.0-test.487573726790001"), ("2", "v0.1.0-test.487573726790002")] {
        assert_eq!(resolve("0.1.0", None, (Some("branch"), Some("test/foo")), Some((Some("48757372679"), Some(retry))), Some(SHA)).unwrap(), (tag.into(), SHA.into()));
    }
}

#[test]
fn tag_override_and_validation() {
    for tag in ["v0.1.0", "v0.1.0-rc.3", "v0.1.0-preview.2", "v0.1.0-test.2026121101"] {
        assert_eq!(resolve("0.1.0", Some(tag), (Some("tag"), Some(tag)), None, Some(SHA)).unwrap().0, tag);
    }
    for bad in ["v0.1.1", "v0.1.01", "r1", "v0.1.0-test.", "v0.1.0-test.1\nInvalid", "v0.1.0-test.01"] {
        assert!(resolve("0.1.0", Some(bad), (None, None), None, Some(SHA)).is_err());
    }
    assert!(resolve("0.1.0", Some("v0.1.0-rc.3"), (Some("tag"), Some("v0.1.0-rc.2")), None, Some(SHA)).is_err());
    assert!(resolve("0.1.0", None, (None, None), Some((Some("123"), Some("1"))), Some("bad")).is_err());
}
