//! Re-execute two compatible traces only up to the first disagreement.
//! A corrupt record or a scheduling bug need not reproduce on a second pass.
use super::*;
use trace::Run;

fn digest_matches(s: &Scenario, run: &Run, index: usize) -> bool {
    let [w, n, r] = s.digests();
    let row = &run.samples[index];
    row.world == w && row.nav_recon == Some((n, r))
}

fn write_evidence(path: &Path, a: &Scenario, b: &Scenario) -> Result<bool> {
    let mut has_pages = false;
    let mut pages = csv(path, "pages.csv")?;
    writeln!(pages, "page,x,y,z,expected,actual")?;
    for (id, ((pos, x), (_, y))) in a.terrain().pages().zip(b.terrain().pages()).enumerate() {
        if x != y {
            has_pages = true;
            let [px, py, pz] = pos;
            writeln!(pages, "{id},{px},{py},{pz},{x:016x},{y:016x}")?;
        }
    }
    pages.flush()?;
    let mut actors = csv(path, "actors.csv")?;
    writeln!(actors, "id,flow,expected_x,expected_z,actual_x,actual_z")?;
    let mut first = None;
    for (i, ((flow, x, z), (_, bx, bz))) in a.actors().zip(b.actors()).enumerate() {
        if (x, z) != (bx, bz) {
            first.get_or_insert(i + 1);
            writeln!(actors, "{},{flow},{x},{z},{bx},{bz}", i + 1)?;
        }
    }
    actors.flush()?;
    let mut contacts = csv(path, "contacts.csv")?;
    writeln!(
        contacts,
        "observer,target,expected_state,actual_state,expected_score,actual_score,expected_updated,actual_updated,expected_seen,actual_seen,expected_confirmed,actual_confirmed"
    )?;
    let mut pair = None;
    for (index, _) in a.actors().enumerate() {
        let observer = index as u32 + 1;
        for (j, _) in a.actors().enumerate() {
            let target = j as u32 + 1;
            if let (Some(left), Some(right)) = (
                a.recon().contact(observer, target),
                b.recon().contact(observer, target),
            ) && left != right
            {
                pair.get_or_insert((observer, target));
                writeln!(
                    contacts,
                    "{observer},{target},{:?},{:?},{},{},{:?},{:?},{:?},{:?},{:?},{:?}",
                    left.state,
                    right.state,
                    left.score,
                    right.score,
                    left.last_update,
                    right.last_update,
                    left.last_seen,
                    right.last_seen,
                    left.confirmed_at,
                    right.confirmed_at
                )?;
            }
        }
    }
    contacts.flush()?;
    println!("first_position_difference={first:?} first_contact_difference={pair:?}");
    Ok(has_pages || first.is_some() || pair.is_some())
}

pub(super) fn diagnose(left: &str, right: &str, out: &str) -> Result<()> {
    let (a, b) = (fs::read_to_string(left)?, fs::read_to_string(right)?);
    let len = a.lines().count().saturating_sub(2);
    if !matches!(len, 300 | 5400) {
        return Err("expected 300 or 5400 rows".into());
    }
    let ([_, _, _, seed, pop, profile], data) = trace::parse(&a, len)?;
    let seed = seed.parse::<u32>()?;
    let pop = pop.parse::<usize>()?;
    let mode = match profile {
        "reference" => Mode::Reference,
        "staggered" => Mode::Staggered,
        _ => return Err("bad profile".into()),
    };
    let make = |n| Scenario::new(seed, pop, Workers::new(n)?, QUOTA, mode);
    let mut sim_a = make(data.workers)?;
    let meta = metadata(&sim_a, seed, pop, mode, profile)?;
    let (orders_a, run_a) = inputs(&a, &meta, len)?;
    let (orders_b, run_b) = inputs(&b, &meta, len)?;
    let mut sim_b = make(run_b.workers)?;
    let Some(index) = run_a
        .samples
        .iter()
        .zip(&run_b.samples)
        .position(|(x, y)| x != y)
    else {
        return Err("no differing record".into());
    };
    let (mut bad_a, mut bad_b) = (None, None);
    for i in 0..=index {
        let tick = i as u32 + 1;
        sim_a.step_fixed_30hz(TickCommand {
            tick,
            order: orders_a[i],
        })?;
        sim_b.step_fixed_30hz(TickCommand {
            tick,
            order: orders_b[i],
        })?;
        if !digest_matches(&sim_a, &run_a, i) {
            bad_a.get_or_insert(tick);
        }
        if !digest_matches(&sim_b, &run_b, i) {
            bad_b.get_or_insert(tick);
        }
    }
    let path = Path::new(out);
    fs::create_dir(path)?;
    let (left_ok, right_ok) = (bad_a.is_none(), bad_b.is_none());
    let (x, y) = (&run_a.samples[index], &run_b.samples[index]);
    let world = x.world != y.world;
    let nav = x.nav_recon.map(|p| p.0) != y.nav_recon.map(|p| p.0);
    let recon = x.nav_recon.map(|p| p.1) != y.nav_recon.map(|p| p.1);
    let no_detail = !(left_ok && right_ok && write_evidence(path, &sim_a, &sim_b)?);
    let mut out = csv(path, "reproduction.csv")?;
    writeln!(
        out,
        "first_tick,expected_command,actual_command,expected_reproduced,actual_reproduced,first_bad_expected,first_bad_actual,world_diff,nav_diff,recon_diff,no_entity_detail"
    )?;
    writeln!(
        out,
        "{},{},{},{left_ok},{right_ok},{bad_a:?},{bad_b:?},{world},{nav},{recon},{no_detail}",
        index + 1,
        orders_a[index].code(),
        orders_b[index].code()
    )?;
    out.flush()?;
    println!(
        "first_tick={} left_reproduced={left_ok} right_reproduced={right_ok}",
        index + 1
    );
    if !left_ok || !right_ok {
        return Err("difference not reproduced, retain the original traces".into());
    }
    Ok(())
}
