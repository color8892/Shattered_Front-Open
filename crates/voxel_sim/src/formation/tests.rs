use super::*;
use crate::{
    map::{AIR, ASPHALT},
    movement::{Mobility, advance},
    raycast::Grid,
};
use rayon::ThreadPoolBuilder;

fn soldier(x: f64, z: f64) -> Body {
    Body::new(Mobility::Infantry, [x, 12., z])
}

fn empty() -> [Body; N] {
    let mut absent = soldier(0., 0.);
    absent.enabled = false;
    [absent; N]
}

#[test]
fn ranks_translate_exactly_and_close_gaps_without_changing_ids() {
    let mut start = std::array::from_fn(|i| {
        (i < 8).then_some([40. - (i % 2) as f64 * 13., 51. + (i / 2) as f64 * 9.])
    });
    let goals = layout(start, [113.5, 64.5]);
    assert_eq!(goals, start.map(|p| p.map(|[x, z]| [x + 80., z])));
    for casualty in [2, 6, 3, 0, 5, 1, 4] {
        start[casualty] = None;
        let goals = layout(start, [155., 101.]);
        assert_eq!(goals.map(|p| p.is_some()), start.map(|p| p.is_some()));
        let n = goals.iter().flatten().count();
        let mut sum = DVec2::ZERO;
        for (i, p) in goals.iter().enumerate() {
            let Some(p) = point(*p) else { continue };
            sum += p;
            for &q in goals[..i].iter().flatten() {
                assert!(p.distance(q.into()) >= LATERAL - 1e-8);
            }
        }
        assert!((sum / n as f64).distance(DVec2::new(155., 101.)) < 1e-8);
    }
    assert_eq!(layout(start, [144., 64.])[7], Some([144., 64.]));
}

#[test]
fn edge_adjustment_keeps_entire_squad_inside_even_with_coincident_starts() {
    let start = [Some([16., 16.]); N];
    for at in [[0., 0.], [7999., 7999.], [16., 16.]] {
        let goals = layout(start, at);
        for (i, p) in goals.iter().enumerate() {
            let p = p.unwrap();
            assert!(
                p.into_iter()
                    .all(|v| (6. - 1e-8..=7994. + 1e-8).contains(&v))
            );
            assert!(!goals[..i].contains(&Some(p)));
        }
    }
    assert_eq!(layout(start, [f64::NAN, 0.]), [None; N]);
    assert_eq!(layout([None; N], [0., 0.]), [None; N]);
}

#[test]
fn watch_sectors_redistribute_for_every_surviving_roster() {
    for mask in 0..=u8::MAX {
        let count = mask.count_ones() as usize;
        let all = watch(mask.into(), None);
        assert_eq!(watch(mask.into(), Some(f64::NAN)), all);
        let main = PI - 0.03;
        let biased = watch(mask.into(), Some(main));
        let mut front = 0;
        let mut rank = 0;
        for i in 0..N {
            if u128::from(mask) & (1 << i) == 0 {
                assert!(all[i].is_none() && biased[i].is_none());
                continue;
            }
            let expected = TAU * rank as f64 / count as f64;
            assert!((libm::cos(all[i].unwrap() - expected) - 1.).abs() < 1e-9);
            if libm::cos(biased[i].unwrap() - main) > libm::cos(FRAC_PI_4) {
                front += 1;
            }
            rank += 1;
        }
        assert_eq!(front, if count == 0 { 0 } else { 1 + count / 2 });
    }
}

#[test]
fn wait_only_for_moving_stragglers_and_give_a_crowded_exit_priority() {
    let mut b = empty();
    b[0] = soldier(80., 64.);
    b[1] = soldier(24., 64.);
    let mut goals = [None; N];
    goals[0] = Some([144., 64.]);
    goals[1] = Some([144., 73.]);
    b[0].motion = Motion::Moving;
    b[1].motion = Motion::Moving;
    assert_eq!(pace_with_tank(b, goals, goals, None)[0], None);
    for motion in [Motion::Idle, Motion::Blocked, Motion::Arrived] {
        b[1].motion = motion;
        assert_eq!(pace_with_tank(b, goals, goals, None)[0], goals[0]);
    }
    b[1].motion = Motion::Moving;
    b[2] = soldier(73., 64.);
    goals[2] = Some([144., 55.]);
    assert_eq!(pace_with_tank(b, goals, goals, None)[0], goals[0]);
}

#[test]
fn converging_soldiers_have_a_stable_leader_at_a_narrow_entrance() {
    let mut b = empty();
    b[0] = soldier(32., 61.5);
    b[1] = soldier(32., 66.5);
    let mut next = [None; N];
    next[..2].fill(Some([40., 64.]));
    let mut goals = [None; N];
    goals[..2].fill(Some([120., 64.]));
    let step = pace_with_tank(b, next, goals, None);
    assert!(step[0].is_some_and(|[x, z]| x > 32. && z == 61.5));
    assert!(step[1].is_none());
}

struct Ground(bool);
impl Grid for Ground {
    fn dimensions(&self) -> Result<[u32; 3], &'static str> {
        Ok([192, 64, 192])
    }
    fn material(&self, [x, y, z]: [u32; 3]) -> u8 {
        if y < 12 {
            ASPHALT
        } else if self.0 && (80..96).contains(&x) && !(61..67).contains(&z) {
            52
        } else {
            AIR
        }
    }
}

#[test]
fn two_soldiers_file_through_six_cell_lane_then_reform_on_one_or_eight_workers() {
    let run = |workers| {
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        let mut b = empty();
        b[0] = soldier(40., 59.5);
        b[1] = soldier(26., 68.5);
        let goals = layout(
            b.map(|s| s.enabled.then_some(xz(s).to_array())),
            [144., 64.],
        );
        let mut in_lane = [false; 2];
        for tick in 0..240 {
            let mut next = goals;
            for (i, s) in b[..2].iter().enumerate() {
                let [x, _, z] = s.position;
                if (80.0..96.).contains(&x) {
                    in_lane[i] = true;
                    assert_eq!(z, 64.);
                }
                if x < 64. {
                    next[i] = Some([64., 64.]);
                } else if x < 104. {
                    next[i] = Some([104., 64.]);
                }
            }
            let step = pace_with_tank(b, next, goals, None);
            for (s, aim) in b[..2].iter_mut().zip(step) {
                if let Some(point) = aim {
                    s.order(point);
                } else {
                    s.stop();
                }
            }
            advance(&pool, &Ground(true), &mut b[..2]).unwrap();
            if b[..2].iter().all(|s| s.position[0] == 144.) {
                assert_eq!(in_lane, [true; 2]);
                assert_eq!(b[0].position, [144., 12., 59.5]);
                assert_eq!(b[1].position, [144., 12., 68.5]);
                return (tick, b);
            }
        }
        panic!("formation failed to reform");
    };
    assert_eq!(run(1), run(8));
}

#[test]
fn individual_can_pass_a_stationary_friend_or_an_immobilised_tank() {
    let pool = ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    for tank in [false, true] {
        let mut b = empty();
        b[0] = soldier(32., 96.);
        let mut obstacle = soldier(96., 96.);
        if tank {
            obstacle.mobility = Mobility::Tank;
            obstacle.enabled = false;
        } else {
            b[1] = obstacle;
        }
        let mut goals = [None; N];
        goals[0] = Some([160., 96.]);
        for _ in 0..260 {
            let step = pace_with_tank(b, goals, goals, tank.then_some(obstacle));
            b[0].order(step[0].unwrap());
            let mut pair = [b[0], obstacle];
            advance(&pool, &Ground(false), &mut pair).unwrap();
            b[0] = pair[0];
            assert!(xz(b[0]).distance(xz(obstacle)) >= 2.5 + obstacle.mobility.radius());
            if b[0].motion == Motion::Arrived && b[0].position[0] == 160. {
                break;
            }
        }
        assert_eq!(b[0].position, [160., 12., 96.]);
    }
}

#[test]
fn occupied_goal_blocks_but_an_obstruction_on_the_way_can_be_passed_on_either_side() {
    let mut b = empty();
    b[0] = soldier(32., 64.);
    b[1] = soldier(37., 64.);
    let mut goals = [None; N];
    goals[0] = Some([37., 64.]);
    let step = pace_with_tank(b, goals, goals, None);
    assert_eq!(step[0], goals[0]);
    b[0].order(step[0].unwrap());
    let pool = ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    advance(&pool, &Ground(false), &mut b[..2]).unwrap();
    assert_eq!(b[0].motion, Motion::Blocked);

    goals[0] = Some([120., 64.]);
    let right = pace_with_tank(b, goals, goals, None)[0].unwrap();
    assert!(right[1] > 64.);
    b[0].order(right);
    b[0].motion = Motion::Blocked;
    let left = pace_with_tank(b, goals, goals, None)[0].unwrap();
    assert!(left[1] < 64.);
}
