//! Round trips on mkdbg's own sample bundle (tests/fixtures/mkdbg) and on
//! a probe crash report written as mkdbg's `replay_test.c` writes one: the
//! bundle reads as mkdbg reads it, and adding a Backstep recording changes
//! nothing mkdbg wrote, nor anything mkdbg's readers find in it.

use backstep_mkdbg::json::Value;
use backstep_mkdbg::{Attachment, Bundle, MEMBER};

const SAMPLE: &str = include_str!("fixtures/mkdbg/sample_bundle.json");

fn attachment(end: &str) -> Attachment {
    Attachment {
        recording: "backstep/run-1.bsr".into(),
        crc32: 0x1234_5678,
        format_version: if end == "open" { 5 } else { 4 },
        target: "nucleo-f411re".into(),
        image_crc32: 0x9ABC_DEF0,
        peripheral_loads: 4096,
        interrupts: 128,
        end: end.into(),
    }
}

/// mkdbg's members, in order, as (key, value) (Backstep's left out).
fn mkdbg_members(bundle: &Bundle) -> Vec<(String, Value)> {
    let Value::Object(members) = &bundle.root().value else {
        panic!("not an object")
    };
    members
        .iter()
        .filter(|m| m.key != MEMBER)
        .map(|m| (m.key.clone(), m.node.value.clone()))
        .collect()
}

/// Everything mkdbg reads, and the members it wrote: unchanged.
fn same_for_mkdbg(before: &Bundle, after: &Bundle) {
    assert_eq!(
        before.crash().unwrap(),
        after.crash().unwrap(),
        "mkdbg's crash summary"
    );
    assert_eq!(
        before.timeline().unwrap(),
        after.timeline().unwrap(),
        "mkdbg's timeline"
    );
    assert_eq!(before.verdicts(), after.verdicts());
    assert_eq!(mkdbg_members(before), mkdbg_members(after));
}

#[test]
fn mkdbgs_sample_bundle_reads_as_mkdbg_reads_it() {
    let b = Bundle::parse(SAMPLE.to_owned()).unwrap();
    let verdicts = b.verdicts();
    assert_eq!(verdicts.len(), 1);
    assert_eq!(
        (
            verdicts[0].category.as_str(),
            verdicts[0].confidence,
            verdicts[0].stage.as_str()
        ),
        ("early_resource_fault", 78, "drivers")
    );
    // The events of the slice, in order (its event window declares 4, the
    // slice lists 3: mkdbg reads the 3).
    let timeline = b.timeline().unwrap();
    let msgs: Vec<&str> = timeline.iter().map(|e| e.msg.as_str()).collect();
    assert_eq!(
        msgs,
        [
            "bringup stage drivers enter",
            "kdi irq storm sensor fail=2",
            "Fault(cpu:MemManage)"
        ]
    );
    let faults: Vec<i64> = timeline
        .iter()
        .filter(|e| e.is_fault())
        .map(|e| e.event_id)
        .collect();
    assert_eq!(faults.len(), 1, "mkdbg's fault event");
    assert_eq!(
        b.crash().unwrap(),
        backstep_mkdbg::Crash::default(),
        "a triage bundle has no probe crash"
    );
    assert_eq!(b.attachment().unwrap(), None);
}

#[test]
fn attaching_to_mkdbgs_sample_changes_nothing_mkdbg_wrote() {
    let before = Bundle::parse(SAMPLE.to_owned()).unwrap();
    let text = before.with_attachment(&attachment("state"));
    // Byte for byte: mkdbg's text up to its last member, and its closing.
    let last_end = SAMPLE.trim_end().len() - 1;
    let kept = SAMPLE[..last_end].trim_end();
    assert!(text.starts_with(kept));
    assert!(
        text.ends_with(&SAMPLE[last_end..]),
        "the closing brace and final new line"
    );
    let after = Bundle::parse(text.clone()).unwrap();
    same_for_mkdbg(&before, &after);
    assert_eq!(after.attachment().unwrap(), Some(attachment("state")));
    // Attaching again replaces the member; the same attachment gives the
    // same text.
    assert_eq!(after.with_attachment(&attachment("state")), text);
    let open = Bundle::parse(after.with_attachment(&attachment("open"))).unwrap();
    same_for_mkdbg(&before, &open);
    assert_eq!(open.attachment().unwrap(), Some(attachment("open")));
    assert_eq!(open.text().matches("\"backstep\"").count(), 1);
}

/// A probe crash report as mkdbg's `tests/replay_test.c` writes one.
fn crash_report(large: bool) -> String {
    format!(
        "{{\"padding\":\"{}\",\"halt_signal\":5,\"timeout\":0,\"pc\":\"0x08001234\",\
         \"lr\":\"0x08000abc\",\"sp\":\"0x2001ffe0\",\"cfsr\":\"0x00000100\",\
         \"cfsr_decoded\":\"IBUSERR\"}}\n",
        if large {
            "x".repeat(70_000)
        } else {
            String::new()
        }
    )
}

#[test]
fn a_probe_crash_report_round_trips() {
    for large in [false, true] {
        let text = crash_report(large);
        let before = Bundle::parse(text.clone()).unwrap();
        let c = before.crash().unwrap();
        assert_eq!(
            (
                c.halt_signal,
                c.pc.as_str(),
                c.lr.as_str(),
                c.sp.as_str(),
                c.cfsr.as_str(),
                c.cfsr_decoded.as_str()
            ),
            (
                5,
                "0x08001234",
                "0x08000abc",
                "0x2001ffe0",
                "0x00000100",
                "IBUSERR"
            )
        );
        let after = Bundle::parse(before.with_attachment(&attachment("open"))).unwrap();
        same_for_mkdbg(&before, &after);
        assert!(
            after.text().starts_with(&text[..text.len() - 2]),
            "mkdbg's bytes kept"
        );
    }
}
