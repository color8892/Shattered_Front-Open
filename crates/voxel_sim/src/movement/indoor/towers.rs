//! Stair portals are hints for the generated floor plan only. Each leg is
//! solved against the live voxel grid, including the switchback and landings.
use super::{Body, Local, Mobility, Node};
use crate::raycast::Grid;

impl Local {
    pub(crate) fn paris_ready(&self) -> bool {
        !self.started || self.at_exit()
    }

    // Gate the narrow doorway in roster order. No predecessor reference
    // survives a cancellation, casualty or failed path.
    pub(crate) fn paris_delay(rank: u32) -> u8 {
        (rank * 30).min(255) as u8
    }

    // Columns immediately outside the 20-cell stair core. Walk sideways
    // before turning along the hall so the next soldier can leave the flight.
    pub(crate) fn paris_post(
        &mut self,
        grid: &impl Grid,
        [cx, y, cz]: Node,
        taken: impl Fn(Node) -> bool,
    ) -> Option<Node> {
        for row in 0..4 {
            let z = cz - 40 + 8 * row;
            // The core spans [cx-10,cx+10). Keep the full five-cell check outside it.
            for x in [cx + 12, cx - 13] {
                let post = [x, y, z];
                if taken(post) {
                    continue;
                }
                // Check the entire short aisle for missing floor, debris
                // and headroom. A* and the movement sweep remain authoritative.
                if (x - 2..=x + 2).all(|a| {
                    (z - 2..=cz + 2).all(|b| {
                        grid.material([a, y - 1, b]) != crate::map::AIR
                            && (y..y + 14).all(|h| grid.material([a, h, b]) == crate::map::AIR)
                    })
                }) {
                    self.started = true;
                    self.target = [x, y, cz];
                    self.stops.push([self.target[0], y, z]);
                    return Some(post);
                }
            }
        }
        None
    }

    // Paris apartments have variable spacing and polygonal footprints.
    // Only guide a local order between levels near a matching landing.
    // The search still checks each flight against live, destructible cells.
    pub(crate) fn paris_portals(&mut self, body: Body, sites: &[[u32; 6]]) {
        if self.started || body.mobility != Mobility::Infantry || sites.is_empty() {
            return;
        }
        let here = body.position.map(|v| v as u32);
        let goal = self.target;
        if here[1].abs_diff(goal[1]) < 16 {
            return;
        }
        let upper = if here[1] > goal[1] { here } else { goal };
        let candidate = sites
            .iter()
            .filter_map(|&[x, z, slab, eaves, floors, _]| {
                let base = slab + 1;
                let y = |i| base + i * eaves / floors;
                let level = |p: Node| {
                    if p[1].abs_diff(base) <= 8 {
                        return Some(0);
                    }
                    (1..floors).find(|&i| y(i).abs_diff(p[1]) <= 2)
                };
                let from = level(here)?;
                let to = level(goal)?;
                let dx = upper[0].abs_diff(x + 10);
                let dz = upper[2].abs_diff(z + 28);
                (from != to && dx <= 96 && dz <= 96).then_some((
                    dx * dx + dz * dz,
                    x,
                    z,
                    base,
                    eaves,
                    floors,
                    from,
                    to,
                ))
            })
            .min();
        let Some((_, x, z, base, eaves, floors, from, to)) = candidate else {
            return;
        };
        self.started = true;
        let flight = |i: u32| {
            let low = base + i * eaves / floors;
            let high = base + (i + 1) * eaves / floors;
            let mid = (low + high) / 2;
            [
                [x + 5, low, z + 49],
                [x + 5, mid, z + 5],
                [x + 15, mid, z + 5],
                [x + 15, high, z + 49],
            ]
        };
        if from < to {
            for i in from..to {
                self.stops.extend(flight(i));
            }
        } else {
            for i in (to..from).rev() {
                self.stops.extend(flight(i).into_iter().rev());
            }
        }
        self.stops.push(goal);
        self.stops.reverse();
        if let Some(first) = self.stops.pop() {
            self.target = first;
        }
    }

    pub(crate) fn plan_towers(
        &mut self,
        grid: &impl Grid,
        version: u64,
        b: Body,
        sites: &[[u32; 5]],
    ) {
        if !self.started && b.mobility == Mobility::Infantry {
            self.started = true;
            let here = b.position.map(|v| v as u32);
            for &[x, z, w, base, h] in sites {
                let inside = |[a, y, c]: Node| {
                    (x..x + w).contains(&a)
                        && (z..z + w).contains(&c)
                        && (base..base + h).contains(&y)
                };
                let entry = inside(self.target);
                let exit = inside(here);
                if !entry && !exit {
                    continue;
                }
                let from = if exit { (here[1] - base) / 32 } else { 0 };
                let to = if entry {
                    (self.target[1] - base) / 32
                } else {
                    0
                };
                // Short bounded searches instead of a frontier across 128 storeys.
                let lobby = [x + w / 2, base, z + w - 10];
                let approach = [x + w / 2, base, z + w + 5];
                if !exit {
                    self.stops.extend([approach, lobby]);
                }
                if from < to {
                    for floor in from..to {
                        self.stops.extend(flight(x, z, base + 32 * floor));
                    }
                } else {
                    for floor in (to..from).rev() {
                        self.stops
                            .extend(flight(x, z, base + 32 * floor).into_iter().rev());
                    }
                }
                if !entry {
                    self.stops.extend([lobby, approach]);
                }
                self.stops.push(self.target);
                // In 20 m towers opposite corners can exceed the bounded
                // solver's radius. Cross the shared open hall for these legs.
                let mut previous = here;
                let mut i = 0;
                while i < self.stops.len() {
                    let next = self.stops[i];
                    if inside(previous)
                        && inside(next)
                        && (previous[0].abs_diff(next[0]) > 120
                            || previous[2].abs_diff(next[2]) > 120)
                    {
                        self.stops.insert(i, [x + w / 2, next[1], z + w / 2]);
                        i += 1;
                    }
                    previous = next;
                    i += 1;
                }
                self.stops.reverse();
                self.target = self.stops.pop().unwrap();
                break;
            }
        }
        self.plan(grid, version, b);
    }
}

fn flight(x: u32, z: u32, y: u32) -> [Node; 4] {
    [
        [x + 19, y, z + 49],
        [x + 19, y + 16, z + 10],
        [x + 29, y + 16, z + 10],
        [x + 29, y + 32, z + 49],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        destruction::store::Destructible,
        map::{Map, bricks::BrickMap},
        movement, vox_loader,
    };
    use rayon::prelude::*;

    #[test]
    fn squad_enters_six_storey_tower_and_descends() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let assets = vox_loader::load_set(&path, &[]).unwrap();
        let mut map = Map::new(&assets, 8).unwrap();
        map.place_floors(128, 128, 128, 6).unwrap();
        let site = map.floor_towers().next().unwrap();
        let mut grid =
            Destructible::new(BrickMap::build_near(&map, [192, 192], 160).unwrap(), 64).unwrap();
        let base = f64::from(site[3]);
        let pool = map.pool();
        let mut bodies: [Body; 8] = std::array::from_fn(|i| {
            Body::new(Mobility::Infantry, [192., base, 264. + 10. * i as f64])
        });
        let mut orders: [Local; 8] =
            std::array::from_fn(|i| Local::new([222. - 8. * i as f64, base + 160., 181.]));
        for _ in 0..3200 {
            pool.install(|| {
                orders
                    .par_iter_mut()
                    .zip(bodies.par_iter_mut())
                    .for_each(|(job, b)| {
                        job.plan_towers(&grid, 0, *b, &[site]);
                        job.follow(b);
                    })
            });
            if orders.iter().all(|j| j.arrived) {
                break;
            }
            movement::advance(pool, &grid, &mut bodies).unwrap();
        }
        assert!(
            orders.iter().all(|j| j.arrived) && bodies.iter().all(|b| b.position[1] == base + 160.),
            "{bodies:?}"
        );
        // One new order from the back of the squad to street level.
        let b = &mut bodies[7];
        let mut leave = Local::new([192., base, 266.]);
        for _ in 0..2400 {
            leave.plan_towers(&grid, 0, *b, &[site]);
            leave.follow(b);
            if leave.arrived {
                break;
            }
            *b = movement::plan(&grid, grid.dimensions().unwrap(), *b);
        }
        assert!(leave.arrived && b.position[1] == base, "{b:?}");

        // Remove an entire strip of the first flight. An upper destination
        // must not become a false arrival on the ground below that floor.
        let mut edits = Vec::new();
        for x in 142..152 {
            for z in 148..158 {
                for y in site[3]..site[3] + 16 {
                    let voxel = [x, y, z];
                    let before = grid.material(voxel);
                    if matches!(before, 43 | 44) {
                        edits.push(crate::destruction::Edit {
                            voxel,
                            before,
                            after: crate::map::AIR,
                        });
                    }
                }
            }
        }
        assert!(!edits.is_empty());
        grid.apply(&edits).unwrap();
        let mut blocked = Local::new([192., base + 32., 181.]);
        for _ in 0..900 {
            blocked.plan_towers(&grid, 1, *b, &[site]);
            blocked.follow(b);
            if blocked.limited || blocked.trapped || blocked.arrived {
                break;
            }
            *b = movement::plan(&grid, grid.dimensions().unwrap(), *b);
        }
        assert!(
            !blocked.arrived && (blocked.limited || blocked.trapped) && b.position[1] < base + 16.
        );
    }
}
