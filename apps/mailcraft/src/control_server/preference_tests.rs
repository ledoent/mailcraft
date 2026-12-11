// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::with_local_preference;

#[test]
fn only_an_explicit_local_preference_enables_the_restricted_listener() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("control-agents-only.local");
    let resolve = |normal, port| with_local_preference(dir.path(), normal, port, false);
    assert_eq!(resolve(true, None), (None, false));
    std::fs::write(&path, "invalid").unwrap();
    assert_eq!(resolve(true, None), (None, false));
    std::fs::write(&path, "").unwrap();
    assert_eq!(resolve(true, None), (Some(7991), true));
    assert_eq!(resolve(true, Some(8123)), (Some(8123), true));
    assert_eq!(resolve(false, None), (None, false));
}
