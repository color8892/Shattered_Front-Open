use super::*;
use std::fmt::Write as _;
use voxel_sim::fixture::{BRICK_BYTES, World};

fn trace(length: usize) -> String {
    let mut data = String::from(
        "m0-trace-v1,abc,000000000000000a,000000000000000b,11,100,full,1\ntick,command,world,nav,recon\n",
    );
    for t in 1..=length {
        writeln!(data, "{t},noop,{t:016x},{t:016x},{t:016x}").unwrap();
    }
    data
}

#[test]
fn strict_identity_but_workers_may_vary() {
    let input = trace(LENGTH);
    let other = input.replacen("full,1", "full,8", 1);
    let (a, b) = load_pair(&input, &other, LENGTH).unwrap();
    assert_eq!(a.samples.len() / STRIDE, 180);
    assert_eq!((a.workers, b.workers), (1, 8));
    assert_eq!(compare(&a.samples, &b.samples), None);
    let short = trace(300);
    for (from, to) in [
        ("v1", "v2"),
        ("abc", "def"),
        ("a,", "c,"),
        ("b,", "d,"),
        (",11,", ",29,"),
        (",100,", ",50,"),
        ("full", "lite"),
    ] {
        assert!(
            load_pair(&short, &short.replacen(from, to, 1), 300).is_err(),
            "{from}"
        );
    }
}

#[test]
fn rejects_bad_or_incomplete_records() {
    let input = trace(300);
    for (from, to) in [
        ("\n1,", "\n2,"),
        ("\n99,", "\n98,"),
        ("noop", ""),
        ("noop", "a,b"),
        ("noop", "a b"),
        ("full,1", "full,0"),
        ("0000000000000001", "1"),
        ("0000000000000001", "000000000000000g"),
    ] {
        assert!(parse(&input.replacen(from, to, 1), 300).is_err(), "{to}");
    }
    assert!(parse(&input, LENGTH).is_err());
    assert!(parse(&trace(299), 300).is_err());
    assert!(parse(&trace(301), 300).is_err());
}

#[test]
fn detects_transient_and_command_only_even_when_checkpoints_match() {
    let (_, a) = parse(&trace(300), 300).unwrap();
    let (_, mut b) = parse(&trace(300), 300).unwrap();
    b.samples[100].nav_recon = Some((0, 101));
    let first = compare(&a.samples, &b.samples).unwrap();
    assert_eq!((first.tick, first.checkpoint), (101, None));
    b.samples[299].world = 0;
    let first = compare(&a.samples, &b.samples).unwrap();
    assert_eq!((first.tick, first.checkpoint), (101, Some(300)));
    b.samples[0].command = "edit".to_owned();
    let diff = compare(&a.samples, &b.samples).unwrap();
    assert_eq!(diff.tick, 1);
    let mut rows = Vec::new();
    report(&mut rows, &a, &b, &diff).unwrap();
    assert_eq!(String::from_utf8(rows).unwrap().lines().count(), 32);
    b.samples[0].command = "noop".to_owned();
    b.samples[100].nav_recon = a.samples[100].nav_recon;
    assert_eq!(compare(&a.samples, &b.samples).unwrap().tick, 300);
}

#[test]
fn replays_m0_script_and_localizes_both_faults() {
    let map = World::new(11, 1).unwrap().full_hash();
    let mut csv = format!("m0-fixture-v1,30hz,64x4096,11,{map:016x}\n");
    for t in 1..=LENGTH {
        let address = (t % 64) * BRICK_BYTES + (17 * t + 11) % BRICK_BYTES;
        writeln!(csv, "{t},{address},{}", 128 + (t + 11) % 127).unwrap();
    }
    assert!(fixture::pair(29, 2, "clean", Some(&csv)).is_err());
    assert!(fixture::pair(11, 2, "clean", Some(&csv.replacen("\n2,", "\n3,", 1))).is_err());
    for mode in ["clean", "dirty", "command"] {
        let (a, b) = fixture::pair(11, 2, mode, Some(&csv)).unwrap();
        let diff = compare(&a.samples, &b.samples);
        if mode == "clean" {
            assert_eq!(diff, None);
            continue;
        }
        let diff = diff.unwrap();
        assert_eq!((diff.tick, diff.checkpoint), (271, Some(300)));
        let mut rows = Vec::new();
        report(&mut rows, &a, &b, &diff).unwrap();
        let text = String::from_utf8(rows).unwrap();
        let lines: Vec<_> = text.lines().skip(1).collect();
        assert_eq!(lines.len(), 61);
        assert!(lines[0].starts_with("271,300,241,"));
        assert!(lines[60].starts_with("271,300,301,"));
        assert_eq!(lines[30].contains("brick0@0:254"), mode == "command");
    }
}
