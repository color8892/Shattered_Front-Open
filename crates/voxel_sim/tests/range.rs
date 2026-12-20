use voxel_shared::protocol::{SimCommand::*, TickCommand};
use voxel_sim::{
    range::{CIRCUIT, SIZE, World, sample_commands},
    vox_loader::load_set,
};

fn world(n: usize) -> World {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    World::new(&load_set(&root, &[]).unwrap(), n).unwrap()
}
#[test]
fn identical_inputs_and_chunk_layout_across_worker_counts() {
    let mut serial = world(1);
    let mut parallel = world(8);
    let commands = sample_commands();
    for t in 1..=120 {
        let slice = commands
            .iter()
            .filter(|c| c.tick == t)
            .copied()
            .collect::<Vec<_>>();
        let a = serial.step_fixed_30hz(t, &slice).unwrap();
        assert_eq!(a, parallel.step_fixed_30hz(t, &slice).unwrap());
        assert_eq!(a.dirty, matches!(t, 30 | 42));
        if t % 30 == 0 {
            assert_eq!(serial.state_hash(), parallel.state_hash());
        }
    }
    assert_eq!(serial.snapshot().phase, 20);
    assert_eq!(parallel.state_hash(), parallel.state_hash_full());
    let chunks = serial.chunks();
    assert!(chunks.windows(2).all(|p| {
        let key = |[x, y, z]: [u32; 3]| (z, y, x);
        key(p[0].origin) < key(p[1].origin)
    }));
    for c in chunks.iter() {
        assert!(
            c.origin
                .iter()
                .zip(SIZE)
                .all(|(&v, n)| v % 16 == 0 && v as usize + 16 <= n)
        );
        assert!(c.cells.iter().any(|&v| v != 0));
    }
}
#[test]
fn rejects_whole_invalid_batch_and_preserves_fifo_order() {
    let mut w = world(2);
    let previous = w.state_hash();
    let mut commands = [
        TickCommand {
            tick: 1,
            cmd: Reset,
        },
        TickCommand {
            tick: 2,
            cmd: ToggleDrive,
        },
    ];
    assert!(w.step_fixed_30hz(1, &commands).is_err());
    assert!(w.step_fixed_30hz(2, &[]).is_err());
    assert_eq!(previous, w.state_hash());
    commands[1].tick = 1;
    let s = w.step_fixed_30hz(1, &commands).unwrap();
    assert!(s.reset && !s.driving);
    for c in &mut commands {
        c.tick = 2;
    }
    commands.reverse();
    assert!(w.step_fixed_30hz(2, &commands).unwrap().driving);
    for tick in 3..=u64::from(CIRCUIT) + 2 {
        w.step_fixed_30hz(tick, &[]).unwrap();
    }
    assert_eq!(w.snapshot().phase, 0);
}
#[test]
fn turret_moves_during_a_halt_and_centres_by_the_short_arc() {
    let mut w = world(1);
    let cmds = [ToggleDrive, TurnTurret(-2)].map(|cmd| TickCommand { tick: 1, cmd });
    assert_eq!(w.step_fixed_30hz(1, &cmds).unwrap().turret_deg, 359);
    for tick in 2..=32 {
        w.step_fixed_30hz(tick, &[]).unwrap();
    }
    let s = w.snapshot();
    assert_eq!((s.phase, s.turret_deg, s.aim_deg), (0, 330, 330));
    w.step_fixed_30hz(
        33,
        &[TickCommand {
            tick: 33,
            cmd: CenterTurret,
        }],
    )
    .unwrap();
    assert_eq!(w.snapshot().turret_deg, 331);
    for tick in 34..=62 {
        w.step_fixed_30hz(tick, &[]).unwrap();
    }
    assert_eq!(w.snapshot().turret_deg, 0);
}
