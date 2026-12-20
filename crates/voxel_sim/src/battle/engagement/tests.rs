use super::*;
use crate::movement::{Body, Mobility};

fn roster() -> [Unit; COUNT] {
    std::array::from_fn(|i| {
        let kind = if i == 8 || i == 17 {
            Mobility::Tank
        } else {
            Mobility::Infantry
        };
        Unit {
            team: u8::from(i >= 9),
            role: Default::default(),
            aid: Default::default(),
            flash: 0,
            systems: Default::default(),
            body: Body::new(
                kind,
                [
                    100. + (i / 9) as f64 * 100.,
                    65.,
                    100. + (i % 9) as f64 * 12.,
                ],
            ),
            yaw: 0.,
            turret_yaw: 0.,
            cooldown: 0,
            embarked: false,
            destroyed: false,
            engine: false,
            tracks: 0,
            crew: false,
            target: None,
            aim: None,
            reaction: Reaction::default(),
        }
    })
}
fn miss(z: f64) -> Tracer {
    Tracer {
        from: [200., 72., z],
        to: [50., 72., z],
        team: 1,
    }
}

#[test]
fn policy_cycles_and_explicit_commands_have_priority() {
    let mut units = roster();
    let start = units[0].reaction.stance;
    assert_eq!(start, Stance::Free);
    assert_eq!(start.next(), Stance::ReturnFire);
    assert_eq!(start.next().next(), Stance::Hold);
    assert_eq!(start.next().next().next(), start);
    assert_eq!(automatic(&units, 0, |_| true), Some(9));
    assert_eq!(automatic(&units, 0, |_| false), None);
    assert_eq!(automatic(&units, 0, |i| i != 9), Some(10));
    units[0].target = Some(12);
    assert_eq!(automatic(&units, 0, |_| true), None);
    units[0].target = None;
    units[0].aim = Some([1.; 3]);
    assert_eq!(automatic(&units, 0, |_| true), None);
}

#[test]
fn notice_is_shared_by_the_squad_but_never_reveals_a_hidden_enemy() {
    let mut units = roster();
    for u in &mut units {
        u.reaction.set_stance(Stance::ReturnFire);
    }
    assert_eq!(automatic(&units, 0, |_| true), None);
    incoming(&mut units, 9, miss(94.));
    assert!(units[0].reaction.prone());
    assert!(!units[1].reaction.prone());
    assert_eq!(automatic(&units, 1, |i| i != 9), None);
    assert_eq!(automatic(&units, 1, |_| true), Some(9));
    assert_eq!(automatic(&units, 8, |_| true), None);
    assert_eq!(automatic(&units, 10, |_| true), None);
    units[0].reaction.set_stance(Stance::Hold);
    assert_eq!(automatic(&units, 0, |_| true), None);
    assert!(units[0].reaction.prone());
    for _ in 0..NOTICE {
        units[1].reaction.tick();
    }
    assert_eq!(automatic(&units, 1, |_| true), None);
}

#[test]
fn suppression_slows_and_widens_dispersion_then_recovers() {
    let mut units = roster();
    incoming(&mut units, 9, miss(92.));
    assert!(units[0].reaction.prone());
    assert!(units[0].reaction.speed_scale() < 1.);
    assert!(units[0].reaction.spread(100.) > 0.);
    for _ in 0..SUPPRESS - 1 {
        units[0].reaction.tick();
    }
    incoming(&mut units, 9, miss(99.));
    units[0].reaction.tick();
    assert!(units[0].reaction.prone());
    for _ in 1..SUPPRESS {
        units[0].reaction.tick();
    }
    assert!(!units[0].reaction.prone());
    assert_eq!(units[0].reaction.speed_scale(), 1.);
    assert_eq!(units[0].reaction.spread(100.), 0.);
}

#[test]
fn clipped_or_friendly_shots_do_not_pin_a_hidden_rifleman() {
    let mut units = roster();
    incoming(
        &mut units,
        9,
        Tracer {
            to: [105., 72., 100.],
            ..miss(100.)
        },
    );
    incoming(&mut units, 9, miss(91.9));
    incoming(
        &mut units,
        9,
        Tracer {
            to: [200., 72., 100.],
            ..miss(100.)
        },
    );
    incoming(
        &mut units,
        1,
        Tracer {
            team: 0,
            ..miss(100.)
        },
    );
    assert!(!units[0].reaction.prone());
}

#[test]
fn armor_prefers_armor_and_does_not_drop_prone() {
    let mut units = roster();
    assert_eq!(automatic(&units, 8, |_| true), Some(17));
    assert_eq!(automatic(&units, 0, |i| i == 17), None);
    units[8].reaction.set_stance(Stance::ReturnFire);
    incoming(&mut units, 17, miss(196.));
    assert_eq!(automatic(&units, 8, |_| true), Some(17));
    assert!(!units[8].reaction.prone());
    units[8].crew = true;
    assert_eq!(automatic(&units, 8, |_| true), None);
}

#[test]
fn auto_aim_must_reacquire_after_losing_contact() {
    let mut r = Reaction::default();
    for id in [9, 10] {
        let n = (0..=24).find(|_| r.acquire(1, Some(id))).unwrap();
        assert!((12..=24).contains(&n));
        assert!(r.acquire(1, Some(id)));
    }
    assert!(!r.acquire(1, None));
    assert!(!r.acquire(1, Some(10)));
    r.set_stance(Stance::Hold);
    assert!(!r.acquire(1, Some(10)));
    assert_eq!(r.tracking, None);
}

#[test]
fn equally_close_contacts_have_stable_priority_until_lost() {
    let mut units = roster();
    units[10].body.position = units[9].body.position;
    assert_eq!(automatic(&units, 0, |_| true), Some(9));
    units[0].reaction.acquire(0, Some(10));
    assert_eq!(automatic(&units, 0, |_| true), Some(10));
    units[10].destroyed = true;
    assert_eq!(automatic(&units, 0, |_| true), Some(9));
}
#[test]
fn autonomous_shots_wait_for_friends_and_skip_disarmed_armor() {
    let mut units = roster();
    units[1].body.position = [130., 65., 100.];
    assert_eq!(automatic(&units, 0, |i| i == 9), None);
    units[1].body.position = [230., 65., 100.];
    assert_eq!(automatic(&units, 0, |i| i == 9), Some(9));
    units[17].crew = true;
    assert_eq!(automatic(&units, 8, |i| i == 17), None);
}
