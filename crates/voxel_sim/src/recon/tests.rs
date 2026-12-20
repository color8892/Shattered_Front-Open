use super::*;
use crate::damage::Sandbox;
use rayon::ThreadPoolBuilder;

fn pool(n: usize) -> ThreadPool {
    ThreadPoolBuilder::new().num_threads(n).build().unwrap()
}

fn duo() -> [Soldier; 2] {
    [
        Soldier::new(4, 0, [3800, 0, 4000], [1, 0]),
        Soldier::new(9, 1, [4200, 0, 4000], [-1, 0]),
    ]
}

#[test]
fn pinned_confirmation_times_and_directions() {
    let pool = pool(2);
    let time = |a: Soldier, b: Soldier, cutoff| {
        let mut r = Recon::new(Mode::Reference, &[a, b]).unwrap();
        for t in 1..=40 {
            r.step(t, 0, &[a, b], &pool, &|_, end| end[1] >= cutoff)
                .unwrap();
            if let Some(first) = r.contact(a.id, b.id).unwrap().confirmed_at {
                return first;
            }
        }
        0
    };
    let [a, b] = duo();
    assert_eq!(time(a, b, 0), 10);
    assert_eq!(time(a, b, 8), 15);
    assert_eq!(time(a, b, 13), 30);
    assert_eq!(time(a, b, 14), 0);
    assert_eq!(time(a, Soldier { shadow: true, ..b }, 0), 20);
    assert_eq!(
        time(
            a,
            Soldier {
                camouflaged: true,
                ..b
            },
            0
        ),
        20
    );
    assert_eq!(time(a, Soldier { running: true, ..b }, 0), 5);
    assert_eq!(time(a, Soldier { firing: true, ..b }, 0), 3);
    assert_eq!(
        time(
            Soldier {
                facing: [0, 1],
                ..a
            },
            b,
            0
        ),
        20
    );
    assert_eq!(
        time(
            Soldier {
                facing: [-1, 0],
                ..a
            },
            b,
            0
        ),
        0
    );
    assert_eq!(
        time(
            Soldier {
                facing: [0, 0],
                ..a
            },
            b,
            0
        ),
        0
    );
    let distant = Soldier {
        feet: [6201, 0, 4000],
        ..b
    };
    assert_eq!(time(a, distant, 0), 0);
    assert_eq!(time(Soldier { optics: true, ..a }, distant, 0), 20);
}

#[test]
fn full_voxel_a_and_b_walls_and_corner() {
    let pool = pool(2);
    for city in [false, true] {
        let world = Sandbox::new(11, 1, city).unwrap();
        let clear = |a, b| world.reference_hit(a, b)[3] == 0;
        // B: west wall is only one voxel thick. NW corner spans a Z brick boundary.
        let cases = if city {
            [
                ([3390, 0, 3424], [3410, 0, 3424]),
                ([3384, 0, 3392], [3416, 0, 3424]),
            ]
        } else {
            [
                ([3800, 0, 4000], [4200, 0, 4000]),
                ([2310, 0, 4000], [2330, 0, 4000]),
            ]
        };
        for (start, end) in cases {
            let mut soldiers = duo();
            soldiers[0].feet = start;
            soldiers[1].feet = end;
            let mut r = Recon::new(Mode::Reference, &soldiers).unwrap();
            for t in 1..=35 {
                let s = r.step(t, 1, &soldiers, &pool, &clear).unwrap();
                assert_eq!((s.candidates, s.updates, s.rays), (2, 2, 6));
            }
            for (a, b) in [(4, 9), (9, 4)] {
                assert_eq!(r.can_fire(a, b, &clear), !city);
                if !city {
                    assert_eq!(
                        r.contact(a, b).unwrap().confirmed_at,
                        Some(if start[0] == 2310 { 15 } else { 10 })
                    );
                }
                assert_eq!(
                    r.state(a, b),
                    Some(if city {
                        Detection::Hidden
                    } else {
                        Detection::Confirmed
                    })
                );
            }
        }
    }
}

#[test]
fn teammate_report_never_bypasses_shooter_line() {
    let pool = pool(2);
    let [a, b] = duo();
    let units = [
        a,
        b,
        Soldier {
            id: 22,
            feet: [3800, 0, 4020],
            ..a
        },
    ];
    let clear = |start: [i32; 3], _| start[2] != 4020;
    let mut r = Recon::new(Mode::Reference, &units).unwrap();
    for t in 1..=10 {
        r.step(t, 0, &units, &pool, &clear).unwrap();
    }
    assert_eq!(r.state(22, 9), Some(Detection::Hidden));
    assert!(!r.can_fire(22, 9, &clear));
    assert!(r.can_fire(22, 9, &|_, _| true));
    assert!(!r.can_fire(4, 9, &|_, _| false));
    assert!(!r.can_fire(4, 22, &clear));
}

#[test]
fn rejects_invalid_frames_without_mutating_state() {
    let pool = pool(1);
    let units = duo();
    let mut r = Recon::new(Mode::Reference, &units).unwrap();
    r.step(4, 3, &units, &pool, &|_, _| true).unwrap();
    let hash = r.state_hash();
    let mut bad = units;
    bad[1].feet[1] = 115;
    for (tick, version, input) in [
        (4, 3, units),
        (5, 2, units),
        (5, 3, bad),
        (5, 3, [units[0]; 2]),
    ] {
        assert!(r.step(tick, version, &input, &pool, &|_, _| true).is_err());
        assert_eq!(r.state_hash(), hash);
    }
    assert!(Recon::new(Mode::Reference, &[units[1]; 2]).is_err());
}

#[test]
fn reseal_discards_exposure_and_replay_is_order_independent() {
    let replay = |workers, swap: bool| {
        let pool = pool(workers);
        let mut units = duo();
        if swap {
            for s in &mut units {
                s.team ^= 1;
            }
        }
        let mut r = Recon::new(Mode::Reference, &units).unwrap();
        let mut hashes = Vec::new();
        for t in 1..=60 {
            if workers != 1 {
                units.reverse();
            }
            let version = [10, 11, 22].iter().filter(|&&n| t >= n).count() as u64;
            r.step(t, version, &units, &pool, &|_, _| version.is_multiple_of(2))
                .unwrap();
            let c = r.contact(4, 9).unwrap();
            let expected = match t {
                1 | 52.. => Detection::Hidden,
                20 | 21 => Detection::Confirmed,
                _ => Detection::Suspicious,
            };
            assert_eq!(c.state, expected, "{t}");
            assert_eq!(*c, *r.contact(9, 4).unwrap());
            hashes.push(r.state_hash());
        }
        hashes
    };
    assert_eq!(replay(1, false), replay(4, false));
    replay(2, true);
}
#[test]
fn city_breach_and_restore_invalidate_even_off_phase() {
    use crate::damage::LiveInput;
    let pool = pool(2);
    let mut world = Sandbox::new(11, 1, true).unwrap();
    let mut units = duo();
    units[0].feet = [3390, 0, 3424];
    units[1].feet = [3410, 0, 3424];
    let mut reference = Recon::new(Mode::Reference, &units).unwrap();
    let mut staggered = Recon::new(Mode::Staggered, &units).unwrap();
    for t in 1..=30 {
        let action = match t {
            2 => LiveInput::Fire([3380, 8, 3424], [3400, 8, 3424]),
            28 => LiveInput::Reset,
            _ => LiveInput::Idle,
        };
        world.step_fixed_30hz(t, action).unwrap();
        let version = u64::from(t >= 2) + u64::from(t >= 28);
        let clear = |a, b| world.reference_hit(a, b)[3] == 0;
        let expected = match t {
            1 | 2 => Detection::Hidden,
            11..=27 => Detection::Confirmed,
            _ => Detection::Suspicious,
        };
        for r in [&mut reference, &mut staggered] {
            r.step(t, version, &units, &pool, &clear).unwrap();
            assert_eq!(r.state(4, 9), Some(expected), "{t}");
            assert_eq!(r.can_fire(4, 9, &clear), expected == Detection::Confirmed);
            if t >= 28 {
                assert_eq!(r.contact(4, 9).unwrap().last_seen, Some(27));
            }
        }
        assert_eq!(reference.observation_hash(), staggered.observation_hash());
    }
}

#[test]
fn fixed_roster_cadence_and_confirmation_match_reference() {
    let pool = pool(4);
    // Synthetic clear line fixture: isolate scheduling from city ray cost.
    for (n, dx, engaged, stride, confirm) in [
        (100, 600, false, 3, 10),
        (50, 1200, false, 15, 20),
        (50, 1200, true, 3, 20),
    ] {
        let mut units = Vec::new();
        for i in 0..n {
            units.push(Soldier::new(i, 0, [1000, 0, 2000 + i as i32], [1, 0]));
            let mut b = Soldier::new(i + n, 1, [1000 + dx, 0, 2000 + i as i32], [-1, 0]);
            b.engaged = engaged;
            units.push(b);
        }
        units.sort_unstable_by_key(|s| s.id);
        let mut reference = Recon::new(Mode::Reference, &units).unwrap();
        let mut staggered = Recon::new(Mode::Staggered, &units).unwrap();
        let pairs = (2 * n * n) as usize;
        let mut max = 0;
        let mut rays = 0;
        for t in 1..=confirm + 15 {
            let baseline = reference.step(t, 0, &units, &pool, &|_, _| true).unwrap();
            let fast = staggered.step(t, 0, &units, &pool, &|_, _| true).unwrap();
            assert_eq!(baseline.rays, 3 * pairs);
            assert_eq!(fast.candidates, pairs);
            assert_eq!(fast.changes, baseline.changes);
            max = max.max(fast.max_gap);
            if (2..=stride + 1).contains(&t) {
                rays += fast.rays;
            }
        }
        assert_eq!(rays, 3 * pairs);
        assert_eq!(max, stride);
        for (slow, fast) in reference.pairs.iter().zip(&staggered.pairs) {
            assert_eq!(slow.contact.confirmed_at, Some(confirm));
            assert_eq!(fast.contact.confirmed_at, slow.contact.confirmed_at);
        }
    }
}

#[test]
fn staggered_movement_resets_exposure_and_replays_across_worker_counts() {
    let replay = |workers| {
        let pool = pool(workers);
        let mut units = duo();
        units[1].feet[0] = 5000;
        let mut r = Recon::new(Mode::Staggered, &units).unwrap();
        let mut hashes = Vec::new();
        for t in 1..=38 {
            units[1].feet[2] = 4000 + i32::from(t == 17);
            let s = r.step(t, 1, &units, &pool, &|a, b| a[2] == b[2]).unwrap();
            if t == 17 || t == 18 {
                assert_eq!(s.rays, 6);
            }
            if t == 17 {
                assert_eq!(r.contact(4, 9).unwrap().score, 0);
            }
            hashes.push(r.state_hash());
        }
        assert_eq!(r.contact(4, 9).unwrap().confirmed_at, Some(37));
        hashes
    };
    assert_eq!(replay(1), replay(4));
}

#[test]
fn batch_edges_preserve_arbitrary_team_ids_and_confirmation_index() {
    let mut units = Vec::new();
    for i in 0..37 {
        let team = [0, 1, 127, 255][i % 4];
        units.push(Soldier::new(
            i as u32,
            team,
            [100 + i as i32, 0, 100],
            [1, 0],
        ));
    }
    let pool = pool(8);
    let mut r = Recon::new(Mode::Staggered, &units).unwrap();
    let mut confirmed = 0;
    for tick in 1..=13 {
        let s = r.step(tick, 0, &units, &pool, &|_, _| true).unwrap();
        confirmed = s.confirmed;
    }
    assert!(confirmed > 0);
    assert!(r.audit(&units, &pool, &|_, _| true));
    assert!(r.can_fire(3, 36, &|_, _| true));
    let s = r.step(14, 1, &units, &pool, &|_, _| false).unwrap();
    assert_eq!(s.confirmed, 0);
    assert!(!r.can_fire(3, 36, &|_, _| true));
    assert!(r.audit(&units, &pool, &|_, _| false));
}
