//! SP-09 fixtures trace the shipped articulated tank before resolving local hits.
use voxel_sim::{
    ballistics::ImpactEvent,
    battle::{
        Snapshot, damage, engagement,
        objectives::Objectives,
        reserve::{self, Kind, Status},
    },
    battlefield::tank_parts,
    decal::preview_energy_j,
    destruction::store::Destructible,
    map::Map,
    navigation::Navigation,
    raycast::{Grid, Ray, Scene, Trace},
    vox_loader::{AssetSet, TANK_PIVOT},
};

struct Air;
impl Grid for Air {
    fn material(&self, _: [u32; 3]) -> u8 {
        0
    }
}

/// Keep the live battle untouched and vary one subsystem per tank copy.
pub(super) fn exercise(
    snapshot: Snapshot,
    assets: &AssetSet,
    map: &Map,
    world: &Destructible,
) -> Result<String, String> {
    let parts = tank_parts(assets, TANK_PIVOT.map(f64::from), 0., 0.)?;
    let scene = Scene::new(&Air, &parts)?;
    let hit = |origin, direction| -> Result<ImpactEvent, String> {
        let ray = Ray {
            origin,
            direction,
            max_distance: 100.,
        };
        let hit = scene
            .trace(ray)
            .ok_or_else(|| format!("SP-09 missed hull from {origin:?}"))?;
        parts[0]
            .local_impact(&ImpactEvent {
                shooter_id: 17,
                projectile_id: 1,
                ammo_id: 5,
                energy_j: preview_energy_j(5).ok_or("missing A05 energy")?,
                incoming: direction,
                incidence_rad: 0.,
                hit,
            })
            .ok_or_else(|| format!("SP-09 expected hull from {origin:?}"))
    };
    let front = |x, y| hit([x, y, 82.], [0., 0., -1.]);
    let side = |z| hit([-4., 10.5, z], [1., 0., 0.]);
    let table = &assets.material_palette;
    let fresh = snapshot.units[8];
    let left = front(2.5, 4.5)?;
    let right = front(25.5, 4.5)?;
    for (first, second, bit, sign) in [(left, right, 1, -1.), (right, left, 2, 1.)] {
        let mut tank = fresh;
        let mut rifle = first;
        rifle.ammo_id = 1;
        rifle.energy_j = preview_energy_j(1).ok_or("missing A01 energy")?;
        if damage::disable(&mut tank, &rifle, table, false)
            || !damage::disable(&mut tank, &first, table, false)
            || damage::disable(&mut tank, &first, table, false)
            || tank.tracks != bit
        {
            return Err(format!(
                "SP-09 single track {bit} failed at {:?}",
                first.hit.voxel
            ));
        }
        let goal = [4000., 4000.];
        tank.body.order(goal);
        damage::constrain(&mut tank);
        if tank.body.goal.is_some()
            || tank.body.position != fresh.body.position
            || (tank.yaw - fresh.yaw) * sign <= 0.
            || (tank.yaw + tank.turret_yaw - fresh.yaw - fresh.turret_yaw).abs() > 1e-10
            || tank.engine
            || tank.crew
            || tank.destroyed
        {
            return Err(format!("SP-09 track {bit} pivot failed"));
        }
        let yaw = tank.yaw;
        damage::constrain(&mut tank);
        if tank.yaw != yaw || !damage::disable(&mut tank, &second, table, false) {
            return Err("SP-09 idle pivot or second track failed".into());
        }
        tank.body.order(goal);
        damage::constrain(&mut tank);
        if tank.yaw != yaw
            || tank.body.enabled
            || tank.tracks != 3
            || tank.engine
            || tank.crew
            || tank.destroyed
        {
            return Err("SP-09 double track failed".into());
        }
    }
    let mut engine = fresh;
    if !damage::disable(&mut engine, &side(12.5)?, table, false)
        || !engine.engine
        || engine.body.enabled
        || engine.crew
        || engine.destroyed
    {
        return Err("SP-09 engine failed".into());
    }
    let mut crew = fresh;
    crew.target = Some(17);
    let kinetic = front(14.5, 9.5)?;
    let chemical = ImpactEvent {
        ammo_id: 6,
        energy_j: 8_000_000.,
        ..kinetic
    };
    if damage::disable(&mut crew, &chemical, table, false)
        || !damage::disable(&mut crew, &kinetic, table, false)
        || !crew.crew
        || crew.target.is_some()
        || !crew.body.enabled
        || crew.destroyed
    {
        return Err("SP-09 frontal KE/CE or crew failed".into());
    }
    // Give the old hull a movement order, a target and a broken track.
    // A fresh assignment must not inherit any of those states.
    let mut rack = fresh;
    if !damage::disable(&mut rack, &left, table, false) {
        return Err("SP-09 pre-replacement track hit failed".into());
    }
    rack.body.order([4000., 4000.]);
    rack.target = Some(17);
    rack.cooldown = 101;
    let event = side(21.5)?;
    if !damage::disable(&mut rack, &event, table, false)
        || !rack.destroyed
        || rack.body.enabled
        || !rack.crew
        || damage::disable(&mut rack, &event, table, false)
    {
        return Err("SP-09 rack failed".into());
    }
    if rack.target.is_some() || rack.body.goal.is_some() {
        return Err("SP-09 destruction retained orders".into());
    }
    let mut units = snapshot.units;
    units[8] = rack;
    units[8].body.order([4000., 4000.]);
    damage::constrain(&mut units[8]);
    if units[8].body.goal.is_some()
        || units[8].yaw != fresh.yaw
        || engagement::automatic(&units, 8, |i| i == 17).is_some()
    {
        return Err("SP-09 destroyed hull accepted motion or fire".into());
    }
    let mut objectives = Objectives::reinforced();
    let receipt = reserve::request(
        &mut units,
        &mut objectives,
        &Navigation::new(map, world),
        world,
        0,
        Kind::Tank,
    );
    let replacement = units[8];
    if receipt.status != Status::Deployed
        || receipt.mask != 1 << 8
        || replacement.destroyed
        || replacement.engine
        || replacement.crew
        || replacement.tracks != 0
        || replacement.cooldown != 0
        || replacement.body.goal.is_some()
        || replacement.target.is_some()
    {
        return Err(format!(
            "SP-09 replacement did not reset {receipt:?} {replacement:?}"
        ));
    }
    // Isolate the new vehicle's fire policy from the map's line of sight.
    let [x, y, z] = replacement.body.position;
    units[17].body.position = [x + 192., y, z];
    let goal = [x + 96., z];
    units[8].body.order(goal);
    damage::constrain(&mut units[8]);
    if units[8].body.goal != Some(goal) || engagement::automatic(&units, 8, |i| i == 17) != Some(17)
    {
        return Err("SP-09 replacement cannot move or acquire a target".into());
    }
    Ok("replacement=ready tracks=both_orders pivot=true engine_stop=true crew_cease=true rack_kill=true frontal_ke_ce=true".into())
}
