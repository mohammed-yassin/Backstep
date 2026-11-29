//! End-to-end tests of the `backstep` binary.

use std::process::Command;

fn backstep() -> Command {
    Command::new(env!("CARGO_BIN_EXE_backstep"))
}

#[test]
fn info_lists_both_targets() {
    let out = backstep().arg("info").output().expect("run backstep info");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf-8 output");
    assert!(stdout.starts_with(&format!("backstep {}", env!("CARGO_PKG_VERSION"))));
    assert!(stdout.contains("qemu-mps2-an386"));
    assert!(stdout.contains("nucleo-f411re"));
}

#[test]
fn crc32_of_check_string() {
    let dir = std::env::temp_dir().join(format!("backstep-cli-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let file = dir.join("check.txt");
    std::fs::write(&file, b"123456789").expect("write test file");

    let out = backstep()
        .arg("crc32")
        .arg(&file)
        .output()
        .expect("run backstep crc32");
    std::fs::remove_dir_all(&dir).ok();

    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf-8 output");
    assert!(stdout.starts_with("CBF43926  "), "got: {stdout}");
}

#[test]
fn crc32_of_missing_file_fails_with_status_2() {
    let out = backstep()
        .args(["crc32", "this-file-does-not-exist.bin"])
        .output()
        .expect("run backstep crc32");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).expect("utf-8 output");
    assert!(stderr.contains("cannot read"));
}

#[test]
fn unknown_subcommand_is_rejected() {
    let out = backstep().arg("frobnicate").output().expect("run backstep");
    assert!(!out.status.success());
}

#[test]
fn inspect_and_replay_reject_bad_input_with_status_2() {
    let dir = std::env::temp_dir().join(format!("backstep-cli-rec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let bad = dir.join("bad.bsr");
    std::fs::write(&bad, b"not a recording at all").expect("write test file");

    let inspect = backstep()
        .arg("inspect")
        .arg(&bad)
        .output()
        .expect("run inspect");
    let missing = backstep()
        .arg("inspect")
        .arg(dir.join("missing.bsr"))
        .output()
        .expect("run inspect");
    let replay = backstep()
        .arg("replay")
        .arg(&bad)
        .arg(&bad)
        .output()
        .expect("run replay");
    std::fs::remove_dir_all(&dir).ok();

    assert_eq!(inspect.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&inspect.stderr).contains("not a Backstep recording"));
    assert_eq!(missing.status.code(), Some(2));
    assert_eq!(replay.status.code(), Some(2));
}

/// A fresh directory with mkdbg's sample bundle as an incident's
/// bundle.json, and two recordings.
fn mkdbg_incident(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("backstep-mkdbg-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("incident")).expect("create temp dir");
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    std::fs::copy(
        format!("{root}/backstep-mkdbg/tests/fixtures/mkdbg/sample_bundle.json"),
        dir.join("incident/bundle.json"),
    )
    .expect("copy the bundle");
    for (from, to) in [
        ("irq_ambiguous.bsr", "run.bsr"),
        ("irq_crash.bsr", "crash.bsr"),
    ] {
        std::fs::copy(
            format!("{root}/backstep-replay/tests/fixtures/{from}"),
            dir.join(to),
        )
        .expect("copy a recording");
    }
    dir
}

fn run(args: &[&std::ffi::OsStr]) -> (i32, String, String) {
    let out = backstep().args(args).output().expect("run backstep");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn mkdbg_show_attach_and_check() {
    let dir = mkdbg_incident("attach");
    let incident = dir.join("incident");
    let bundle = incident.join("bundle.json");
    let original = std::fs::read_to_string(&bundle).unwrap();
    let (code, out, _) = run(&["mkdbg".as_ref(), "show".as_ref(), incident.as_os_str()]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("early_resource_fault, 78% confidence")
            && out.contains("no recording attached"),
        "{out}"
    );

    let (code, out, err) = run(&[
        "mkdbg".as_ref(),
        "attach".as_ref(),
        incident.as_os_str(),
        dir.join("run.bsr").as_os_str(),
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let attached = std::fs::read_to_string(&bundle).unwrap();
    let kept = original.trim_end().strip_suffix('}').unwrap().trim_end();
    assert!(attached.starts_with(kept), "mkdbg's text kept");
    assert!(incident.join("backstep/run.bsr").exists());
    let (code, out, _) = run(&[
        "mkdbg".as_ref(),
        "show".as_ref(),
        "--json".as_ref(),
        bundle.as_os_str(),
    ]);
    assert_eq!(code, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["backstep"]["intact"], true);
    assert_eq!(v["backstep"]["end"], "state");
    assert_eq!(v["verdicts"][0]["category"], "early_resource_fault");
    assert_eq!(v["timeline"].as_array().unwrap().len(), 3);

    // Attaching again (the same file) changes nothing; another recording
    // replaces the member, one name per file.
    let (code, ..) = run(&[
        "mkdbg".as_ref(),
        "attach".as_ref(),
        incident.as_os_str(),
        dir.join("run.bsr").as_os_str(),
    ]);
    assert_eq!(code, 0);
    assert_eq!(std::fs::read_to_string(&bundle).unwrap(), attached);
    let (code, out, _) = run(&[
        "mkdbg".as_ref(),
        "attach".as_ref(),
        incident.as_os_str(),
        dir.join("crash.bsr").as_os_str(),
    ]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        std::fs::read_to_string(&bundle)
            .unwrap()
            .matches("\"backstep\"")
            .count(),
        1
    );
    std::fs::copy(dir.join("crash.bsr"), dir.join("run.bsr")).unwrap();
    let (code, _, err) = run(&[
        "mkdbg".as_ref(),
        "attach".as_ref(),
        incident.as_os_str(),
        dir.join("run.bsr").as_os_str(),
    ]);
    assert_eq!(
        code, 2,
        "a different recording under a name in use is refused"
    );
    assert!(err.contains("another recording"), "{err}");

    // A damaged recording, a missing one: show says so.
    let file = incident.join("backstep/crash.bsr");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[100] ^= 1;
    std::fs::write(&file, &bytes).unwrap();
    let (code, out, _) = run(&["mkdbg".as_ref(), "show".as_ref(), incident.as_os_str()]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("PROBLEM"), "{out}");
    std::fs::remove_file(&file).unwrap();
    let (code, ..) = run(&["mkdbg".as_ref(), "show".as_ref(), incident.as_os_str()]);
    assert_eq!(code, 1);

    // Not a bundle mkdbg reads.
    std::fs::write(&bundle, r#"{"pc": 1}"#).unwrap();
    let (code, _, err) = run(&["mkdbg".as_ref(), "show".as_ref(), incident.as_os_str()]);
    assert_eq!(code, 2);
    assert!(err.contains("mkdbg would refuse it"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn mkdbg_export_and_check_a_crash() {
    let dir = mkdbg_incident("export");
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let elf = std::path::PathBuf::from(format!(
        "{root}/backstep-replay/tests/fixtures/irq_ambiguous.elf"
    ));
    let out = dir.join("crash-incident");
    std::fs::create_dir_all(&out).unwrap();
    let (code, text, err) = run(&[
        "mkdbg".as_ref(),
        "export".as_ref(),
        elf.as_os_str(),
        dir.join("crash.bsr").as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ]);
    assert_eq!(code, 0, "{text}{err}");
    // The bundle mkdbg's probe would write for this fault, read as mkdbg
    // reads it: INVSTATE at the corrupted call target 0x1000.
    let bundle = std::fs::read_to_string(out.join("bundle.json")).unwrap();
    assert!(bundle.starts_with(
        "{\n  \"halt_signal\": 11,\n  \"halt_signal_name\": \"SIGSEGV\",\n  \"registers\": {"
    ));
    let b = backstep_mkdbg::Bundle::parse(bundle.clone()).unwrap();
    let crash = b.crash().unwrap();
    assert_eq!(
        (crash.pc.as_str(), crash.cfsr.as_str()),
        ("0x00001000", "0x00020000")
    );
    assert!(crash.cfsr_decoded.starts_with("INVSTATE"));
    assert_eq!(
        b.attachment().unwrap().unwrap().recording,
        "backstep/crash.bsr"
    );
    let (code, text, _) = run(&[
        "mkdbg".as_ref(),
        "check".as_ref(),
        out.as_os_str(),
        elf.as_os_str(),
    ]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("agree") && !text.contains("DIFFER"), "{text}");

    // A dump that disagrees with the replay: mkdbg's pc, then a register.
    let r5 = bundle
        .lines()
        .find(|l| l.trim_start().starts_with("\"r5\""))
        .unwrap();
    for (from, to) in [
        ("\"pc\": \"0x00001000\"", "\"pc\": \"0x00001002\""),
        (r5, "    \"r5\": \"0xdeadbeef\","),
        (r5, "    \"r5\": \"0x1deadbeef\","),
    ] {
        std::fs::write(out.join("bundle.json"), bundle.replacen(from, to, 1)).unwrap();
        let (code, text, _) = run(&[
            "mkdbg".as_ref(),
            "check".as_ref(),
            out.as_os_str(),
            elf.as_os_str(),
        ]);
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("DIFFER"), "{text}");
    }

    // A recording without a fault, a bundle that exists, a bundle without
    // a crash dump.
    let (code, _, err) = run(&[
        "mkdbg".as_ref(),
        "export".as_ref(),
        elf.as_os_str(),
        dir.join("run.bsr").as_os_str(),
        "--out".as_ref(),
        dir.join("x.json").as_os_str(),
    ]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("no fault"), "{err}");
    let (code, ..) = run(&[
        "mkdbg".as_ref(),
        "export".as_ref(),
        elf.as_os_str(),
        dir.join("crash.bsr").as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ]);
    assert_eq!(code, 2, "an existing bundle is not overwritten");
    let incident = dir.join("incident");
    let (code, ..) = run(&[
        "mkdbg".as_ref(),
        "attach".as_ref(),
        incident.as_os_str(),
        dir.join("crash.bsr").as_os_str(),
    ]);
    assert_eq!(code, 0);
    let (code, _, err) = run(&[
        "mkdbg".as_ref(),
        "check".as_ref(),
        incident.as_os_str(),
        elf.as_os_str(),
    ]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("no crash summary"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}
