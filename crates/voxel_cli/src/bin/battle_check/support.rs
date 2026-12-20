//! Exercise actual command delivery and replacement through the public battle API.
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{
        Battle, Order,
        engagement::Stance,
        reserve::{Kind, Status},
    },
    destruction::Demolition,
};

pub(super) fn exercise(b: &mut Battle, d: &mut Demolition, first: u64) -> Result<String, String> {
    let [x, y, z] = b.snapshot().units[1].body.position;
    let [rx, ry, rz] = b.snapshot().units[9].body.position;
    let mut tick = first;
    let mut step = |orders: &[Order]| -> Result<_, String> {
        let commands: Vec<_> = orders
            .iter()
            .map(|&cmd| TickCommand { tick, cmd })
            .collect();
        b.step_fixed_30hz(tick, &commands, d)?;
        tick += 1;
        Ok(b.snapshot())
    };
    let hold = Order::Stance {
        mask: 511,
        stance: Stance::Hold,
    };
    let stage = step(&[hold])?;
    let start = step(&[
        Order::Begin,
        Order::Ground {
            mask: 1 << 2,
            point: [rx, ry + 7., rz],
        },
        Order::Ground {
            mask: 1,
            point: [x, y + 7., z],
        },
    ])?;
    if stage.elapsed_ticks != 0 || start.elapsed_ticks != 1 || !start.units[1].destroyed {
        return Err("staged casualty failed".into());
    }
    let request = Order::Reinforce { kind: Kind::Rifle };
    step(&[Order::Pause, request])?;
    let frozen = step(&[request, Order::Reinforce { kind: Kind::Tank }])?;
    if !frozen.paused
        || start.units != frozen.units
        || start.intel != frozen.intel
        || start.traces != frozen.traces
        || start.objectives != frozen.objectives
        || start.elapsed_ticks != frozen.elapsed_ticks
    {
        return Err("paused simulation advanced".into());
    }
    let s = step(&[Order::Pause])?;
    let edge = s.units[1].body.position[0];
    if s.paused
        || s.elapsed_ticks != 2
        || s.receipt.status != Status::Deployed
        || s.receipt.mask != 2
        || s.receipt.cost != 10
        || s.objectives.balance(0) != Some((3000, 960))
        || s.units[1].destroyed
        || edge > 32.
    {
        return Err(format!(
            "replacement {:?} x={edge} {:?}",
            s.receipt,
            s.objectives.balance(0)
        ));
    }
    let mut end = step(&[request])?;
    for _ in 0..5 {
        end = step(&[])?;
    }
    if end.receipt.status != Status::Full
        || end.objectives.balance(0) != Some((3000, 960))
        || end.units[1].body.position == s.units[1].body.position
    {
        return Err(format!(
            "edge advance failed {:?} {:?}",
            end.receipt, end.units[1].body
        ));
    }
    while end.elapsed_ticks < 149 {
        end = step(&[])?;
    }
    if end.units[1].body.position[0] <= edge {
        return Err(format!("no inward progress {:?}", end.units[1].body));
    }
    if !end.units[9].destroyed {
        return Err("missing red casualty before resupply".into());
    }
    let arrived = step(&[])?;
    let red = arrived.units[9].body.position[0];
    for _ in 0..120 {
        end = step(&[])?;
    }
    if arrived.units[9].destroyed
        || red < 7900.
        || end.units[9].body.position[0] >= red
        || arrived.visible(9)
    {
        return Err(format!(
            "red resupply or intel failed x={red} {:?} {:?}",
            end.units[9].body, end.intel[9]
        ));
    }
    Ok(format!(
        "red_edge={red:.2} pause=ok edge={edge:.2} debit=10 duplicate=full support_hash={:016x}",
        b.state_hash(d)
    ))
}
