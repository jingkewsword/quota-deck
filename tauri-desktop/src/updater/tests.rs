use super::*;

#[test]
fn static_assets_are_pinned_per_platform_and_version() {
    let current = Version::parse("0.9.9").unwrap();
    for (os, arch) in [
        ("windows", "x86_64"),
        ("macos", "x86_64"),
        ("macos", "aarch64"),
    ] {
        let spec = target(os, arch).unwrap();
        let (platform, suffix) = spec;
        let file = format!("Quota-Deck-0.10.0-{suffix}");
        let url = format!("{RELEASES}/download/v0.10.0/{file}");
        let mut m =
            json!({"version":"0.10.0","platforms":{platform:{"url":url,"signature":"fixture"}}});
        assert_eq!(validate(&m, &current, spec), Ok(Some(file)));
        assert_eq!(
            validate(&m, &Version::parse("0.10.0").unwrap(), spec),
            Ok(None)
        );
        assert_eq!(
            validate(&m, &Version::parse("1.0.0").unwrap(), spec),
            Ok(None)
        );
        for version in [
            "0.10.0-alpha.1",
            "0.10.0+metadata",
            "0.10",
            "0.10.0/../x",
            "0.11.0",
        ] {
            m["version"] = json!(version);
            assert!(validate(&m, &current, spec).is_err());
        }
        m["version"] = json!("0.10.0");
        for bad in [
            url.replace("Moyf", "other"),
            url.replace("https:", "http:"),
            url.replace(suffix, "different.exe"),
            format!("{url}?another"),
        ] {
            m["platforms"][platform]["url"] = json!(bad);
            assert!(validate(&m, &current, spec).is_err());
        }
        m["platforms"][platform]["url"] = json!(url);
        m["platforms"][platform]["signature"] = json!("");
        assert!(validate(&m, &current, spec).is_err());
    }
    assert!(target("windows", "aarch64").is_none());
    assert!(validate(
        &json!({"version":"1.0.0","url":"https://example.org"}),
        &current,
        target("windows", "x86_64").unwrap()
    )
    .is_err());
}

#[test]
fn redirects_allow_github_assets_not_credentialed_or_downgraded_urls() {
    let ok = |address: &str, n| allowed_redirect(&reqwest::Url::parse(address).unwrap(), n);
    assert!(ok(&format!("{RELEASES}/download/v1.2.3/latest.json"), 1));
    assert!(ok(
        "https://release-assets.githubusercontent.com/file?sig=test",
        2
    ));
    assert!(!ok("https://release-assets.githubusercontent.com/file", 5));
    for url in [
        "https://objects.githubusercontent.com.evil.test/file",
        "https://example.com@github.com/Moyf/quota-deck/releases/download/x",
        "https://github.com/example/repo/releases/download/file",
        "http://objects.githubusercontent.com/file",
        "https://objects.githubusercontent.com:1234/file",
        "http://127.0.0.1/",
    ] {
        assert!(!ok(url, 1));
    }
}

#[test]
fn missing_key_bad_signature_and_swapped_architecture_fail_closed() {
    for key in [None, Some(""), Some("not base64"), Some("SGVsbG8=")] {
        assert!(public_key(key).is_none())
    }
    assert!(matches_file("bogus", "file").is_err());
    // Only the filename parser is being tested here; this synthetic structure
    // cannot pass Update::verify. Real signature tests live in scripts/updater.
    let mut packet = [0u8; 74];
    packet[..2].copy_from_slice(b"ED");
    let fixture=STANDARD.encode(format!("untrusted comment: fixture\n{}\ntrusted comment: timestamp:1\tfile:intel\tversion:0.10.0\n{}\n",STANDARD.encode(packet),STANDARD.encode([0u8;64])));
    assert!(matches_file(&fixture, "intel").is_ok());
    assert_eq!(matches_file(&fixture, "arm"), Err(UNSIGNED));
}

#[test]
fn auto_check_preferences_round_trip_and_clock_skew_recovers() {
    let mut p = Preferences::read(Value::Null);
    assert!(p.due(0));
    p.checked = Some(123);
    p.skipped = Some("0.10.0".into());
    p.manifest = json!({"version":"0.10.0"});
    let mut p = Preferences::read(p.serialize());
    assert!(!p.due(123 + DAY - 1));
    assert!(p.due(123 + DAY));
    assert!(p.due(122));
    assert_eq!(p.skipped.as_deref(), Some("0.10.0"));
    assert_eq!(p.manifest["version"], "0.10.0");
    p.auto = false;
    assert!(!Preferences::read(p.serialize()).due(124 + DAY));
}

#[test]
fn cancelled_or_duplicate_download_cannot_commit_after_retry() {
    let mut d = Download::default();
    assert!(!d.cancel());
    let previous = d.start().unwrap();
    assert!(d.start().is_none());
    assert!(d.cancel());
    let next = d.start().unwrap();
    assert!(!d.active(&previous));
    assert!(!d.finish(&previous));
    assert!(d.active(&next));
    assert!(d.finish(&next));
    assert!(!d.cancel());
    assert!(!d.finish(&next));
}

#[test]
fn stale_acknowledgement_and_save_failure_cannot_start_installer() {
    let mut ack = Flush::default();
    let mut rx = ack.begin(5);
    ack.confirm(4, true);
    assert_eq!(
        rx.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    );
    ack.confirm(5, false);
    ack.confirm(5, true);
    assert!(!rx.try_recv().unwrap());
    assert!(install_after_saving(
        false,
        || panic!("preference flush failed"),
        || panic!("installer ran")
    )
    .is_err());
    assert!(install_after_saving(true, || Err("disk full"), || panic!("installer ran")).is_err());
    let mut next = ack.begin(7);
    ack.confirm(7, true);
    let persisted = std::cell::Cell::new(false);
    assert!(install_after_saving(
        next.try_recv().unwrap(),
        || {
            persisted.set(true);
            Ok(())
        },
        || {
            assert!(persisted.get());
            Ok(())
        }
    )
    .is_ok());
}

#[test]
fn offline_restart_keeps_cached_release_and_manual_check_bypasses_throttle() {
    let old = json!({"version":"0.10.0"});
    let prefs = Preferences::read(json!({"manifest":old,"checked":1}));
    let pending = prefs.attempt(DAY + 1, false).unwrap();
    // No success response: restart from the state written before the fetch.
    let restored = Preferences::read(pending.serialize());
    assert_eq!(restored.manifest, old);
    assert!(restored.attempt(2 * DAY, false).is_none());
    assert!(restored.attempt(2 * DAY + 1, false).is_some());
    assert!(restored.attempt(DAY + 2, true).is_some());
    let disabled = Preferences::read(json!({"autoCheck":false}));
    assert!(disabled.attempt(DAY, true).is_some());
    assert!(disabled.attempt(DAY, false).is_none());
}

#[test]
fn portable_and_installed_windows_updates_are_not_interchangeable() {
    let installed = ("windows-x86_64", "windows-x64-setup.exe");
    let v = Version::parse("0.5.5").unwrap();
    let mut m = json!({"version":"0.5.6","platforms":{}});
    for (key, suffix) in [installed, PORTABLE] {
        m["platforms"][key] = json!({"signature":"fixture","url":
            format!("{RELEASES}/download/v0.5.6/Quota-Deck-0.5.6-{suffix}")});
    }
    assert_eq!(
        target("windows", "x86_64"),
        Some(if cfg!(feature = "portable") {
            PORTABLE
        } else {
            installed
        })
    );
    assert!(validate(&m, &v, PORTABLE)
        .unwrap()
        .unwrap()
        .ends_with("-portable.exe"));
    m["platforms"][PORTABLE.0] = m["platforms"][installed.0].clone();
    assert!(validate(&m, &v, PORTABLE).is_err());
    m["platforms"].as_object_mut().unwrap().remove(PORTABLE.0);
    assert!(validate(&m, &v, PORTABLE).is_err());
    assert!(validate(&m, &v, installed).is_ok());
}
