//! Every fuzz target, briefly, on every platform: no failing input, and
//! the mutants get past the checksums into the code behind them.

use backstep_fuzz::{resign, Fuzzer, Rng, Target};

#[test]
fn fuzz_every_target() {
    // (target, inputs, the least share accepted, in percent)
    for (target, n, accepted) in [
        (Target::Parse, 1000, 5),
        (Target::Replay, 12, 30),
        (Target::Text, 1000, 5),
        (Target::Mkdbg, 10_000, 1),
        (Target::Mcp, 1500, 5),
    ] {
        let report = Fuzzer::new(target, 7).run(n, None);
        assert_eq!(report.executions, n);
        let failures: Vec<&str> = report.failures.iter().map(|f| f.message.as_str()).collect();
        assert!(failures.is_empty(), "{}: {failures:?}", target.name());
        assert!(
            report.accepted * 100 >= n * accepted,
            "{}: only {} of {n} inputs accepted: the mutants do not get deep enough",
            target.name(),
            report.accepted
        );
    }
}

#[test]
fn resigned_mutants_reach_the_structure_checks() {
    // A changed byte in a chunk, re-signed, is refused by what the chunk
    // means, not by a checksum.
    let mut data = backstep_fuzz::seeds::IRQ_RECORDING.to_vec();
    data[16 + 8] ^= 0xFF; // the first chunk's first payload word
    let refused = backstep_replay::parse(&data).unwrap_err();
    assert!(
        matches!(refused, backstep_replay::FormatError::FileChecksum),
        "{refused}"
    );
    resign(&mut data);
    match backstep_replay::parse(&data) {
        Ok(r) => assert_ne!(r.target_id, 0x1000_0001 ^ 0xFF),
        Err(e) => assert!(
            !matches!(
                e,
                backstep_replay::FormatError::FileChecksum
                    | backstep_replay::FormatError::ChunkChecksum(_)
                    | backstep_replay::FormatError::SnapshotChecksum
            ),
            "{e}"
        ),
    }
    // A changed RAM byte in the snapshot, re-signed, parses.
    let mut data = backstep_fuzz::seeds::IRQ_RECORDING.to_vec();
    let at = data.len() / 3;
    data[at] ^= 0x5A;
    resign(&mut data);
    let rec = backstep_replay::parse(&data);
    assert!(
        !matches!(
            rec,
            Err(backstep_replay::FormatError::SnapshotChecksum
                | backstep_replay::FormatError::FileChecksum)
        ),
        "{rec:?}"
    );
}

#[test]
fn the_generator_is_deterministic() {
    let (mut a, mut b) = (Rng::new(42), Rng::new(42));
    assert!((0..100).all(|_| a.next_u64() == b.next_u64()));
    let r1 = Fuzzer::new(Target::Parse, 3).run(300, None);
    let r2 = Fuzzer::new(Target::Parse, 3).run(300, None);
    assert_eq!(r1.accepted, r2.accepted);
}
