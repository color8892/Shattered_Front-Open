//! Same 120-tick pier blast as the rendered smoke run, on all worker counts.
use voxel_sim::{destruction::Demolition, map::Map, raycast::Grid};
// Continued fuel loss can invalidate a partial support scan. Let the existing
// page budget retire that work; require the same structural evidence.
pub(super) const WORKSHOP_STEPS: u64 = 600;
pub(super) fn workshop(map: &Map, d: &mut Demolition, first: u64) -> Result<String, String> {
    d.enable_structures(map, false);
    let mut commands = Vec::new();
    voxel_sim::destruction::fixture_commands(42, &mut commands);
    for c in &mut commands {
        c.tick = first;
    }
    let mut peak = 0;
    let mut cuts = 0;
    for step in 0..WORKSHOP_STEPS {
        let start = std::time::Instant::now();
        let out = d.step_fixed_30hz(first + step, &commands)?;
        peak = peak.max(start.elapsed().as_nanos());
        commands.clear();
        cuts += out.removed;
        if out.exhausted {
            return Err("workshop page exhaustion".into());
        }
        if step >= 179 && d.collapse_report().crushed > 0 {
            eprintln!("workshop crush confirmed after {} steps", step + 1);
            break;
        }
    }
    let r = d.collapse_report();
    eprintln!(
        "workshop workers={} peak_ns={peak} report={r:?}",
        map.pool().current_num_threads()
    );
    if cuts == 0
        || r.crushed == 0
        || r.peak_pages == 0
        || r.peak_pages > 24
        || d.storage().state_hash() != d.storage().recompute_hash()
    {
        return Err(format!("invalid workshop {r:?}"));
    }
    Ok(format!(
        "workshop_pages={} workshop_bodies={} workshop_hash={:016x} map_hash={:016x}",
        r.peak_pages,
        r.spawned,
        d.collapse_hash(),
        d.storage().state_hash()
    ))
}
pub(super) fn exercise(map: &Map, d: &mut Demolition, first: u64) -> Result<String, String> {
    d.enable_structures(map, true);
    let mut peak = 0;
    let mut fired = 0;
    let mut nav = voxel_sim::navigation::Navigation::new(map, d.storage());
    let mut refreshed = 0;
    let mut sampled = 0;
    for step in 1..=120 {
        let now = std::time::Instant::now();
        let out = d.step_fixed_30hz(first + step - 1, &[])?;
        peak = peak.max(now.elapsed().as_nanos());
        fired += out.applied;
        let count = nav.refresh(d.storage());
        if count > 4 {
            return Err("collapse refresh budget exceeded".into());
        }
        refreshed += count;
        if matches!(step, 50 | 60 | 85 | 120) {
            // The pier crosses four sectors. Compare samples with aligned cubes of raw material.
            for level in 0..=3 {
                let side = 4u32 << level;
                for x in [3996, 4000] {
                    for z in [3996, 4000] {
                        for y in [64, 76, 88, 108] {
                            let p = [x, y, z];
                            let [a, b, c] = p.map(|v| v / side * side);
                            let solid = (a..a + side).any(|i| {
                                (b..b + side).any(|j| {
                                    (c..c + side).any(|k| d.storage().material([i, j, k]) != 0)
                                })
                            });
                            if nav.occupied(p, level) != Some(solid) {
                                return Err(format!(
                                    "occupancy mismatch at {p:?} level={level} step={step}"
                                ));
                            }
                            sampled += 1;
                        }
                    }
                }
            }
        }
        let r = d.collapse_report();
        if step < 52
            && (r.spawned != 0 || r.crushed != 0 || d.storage().material([4000, 89, 4000]) != 46)
        {
            return Err(format!("unstable intact storey {step} {r:?}"));
        }
        if out.exhausted || r.peak_pages > 24 {
            return Err(format!("collapse budget {r:?}"));
        }
    }
    let r = d.collapse_report();
    eprintln!(
        "physics workers={} peak_ns={peak} report={r:?}",
        map.pool().current_num_threads()
    );
    if refreshed == 0
        || nav.pending() != 0
        || fired != 1
        || r.spawned == 0
        || !r.fallen
        || !r.tilted
        || d.storage().material([4000, 89, 4000]) != 0
        || d.storage().state_hash() != d.storage().recompute_hash()
    {
        return Err(format!("pier stayed suspended or lost grid sync {r:?}"));
    }
    Ok(format!(
        "samples={sampled} nav_updates={refreshed} bodies={} boxes={} pages={} tilted={} fallen={} physics_hash={:016x} debris_hash={:016x}",
        r.spawned,
        r.boxes,
        r.peak_pages,
        r.tilted,
        r.fallen,
        d.collapse_hash(),
        d.storage().state_hash()
    ))
}
