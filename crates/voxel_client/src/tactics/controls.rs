//! Scripted click-through of the production input path. No OS input injection.
use super::{
    CameraPlane, Display, ElementState, Map, MouseButton, Order, Pos2, Roster, Tactics, Vec2, View,
    WindowEvent, centre, inspect,
};
use voxel_sim::battle::{COUNT, RED, TANK};
use winit::{dpi::PhysicalPosition, event::DeviceId};

/// Check the deployed practice map before any shots are fired. These local orders are
/// inspected, never sent to the runner, so the actual replay remains unchanged.
pub fn check_controls(
    view: &View,
    screen: Vec2,
    map: &Map,
    damage: &Display,
    near: bool,
) -> Result<String, String> {
    let snapshot = damage
        .battle
        .as_ref()
        .ok_or("missing initial battle snapshot")?;
    let plane = CameraPlane::new(view, screen, inspect::height(map, view.focus));
    let roster = Roster::from_units(&snapshot.units);
    if roster.rifles.count_ones() as usize != TANK {
        return Err("expected a complete section".into());
    }
    let mut ui = Tactics::default();
    ui.set_hud(true);
    let device_id = DeviceId::dummy();
    let input = |ui: &mut Tactics, event| ui.input(&event, view, screen, map, damage, near);
    let point = |ui: &mut Tactics, at: Pos2| {
        input(
            ui,
            WindowEvent::CursorMoved {
                device_id,
                position: PhysicalPosition::new(at.x.into(), at.y.into()),
            },
        )
    };
    let press = |ui: &mut Tactics, button, state| {
        input(
            ui,
            WindowEvent::MouseInput {
                device_id,
                state,
                button,
            },
        )
    };
    let left = |ui: &mut Tactics, from: Pos2, to: Pos2| -> Result<(), String> {
        point(ui, from)?;
        press(ui, MouseButton::Left, ElementState::Pressed)?;
        point(ui, to)?;
        press(ui, MouseButton::Left, ElementState::Released)?;
        Ok(())
    };
    let at = |i: usize| plane.at(centre(&snapshot.units[i]));
    let mut found = None;
    for i in 0..TANK {
        ui.set_selection(0);
        left(&mut ui, at(i), at(i))?;
        if ui.selected != roster.sections(1 << i, &snapshot.groups) || ui.selected.count_ones() < 2
        {
            continue;
        }
        left(&mut ui, at(i), at(i))?;
        if ui.selected == 1 << i {
            found = Some(i);
            break;
        }
    }
    let soldier = found.ok_or("cannot select a squad and then one rifleman")?;
    let single = 1 << soldier;
    // Drag diagonally across this soldier, excluding the independently controlled tank.
    let delta = egui::vec2(4., 4.);
    left(&mut ui, at(soldier) + delta, at(soldier) - delta)?;
    if ui.selected & single == 0 || ui.selected & !roster.rifles != 0 {
        return Err("battle box selection mismatch".into());
    }
    ui.set_selection(roster.rifles);
    let right = |ui: &mut Tactics, delta: egui::Vec2| -> Result<Option<Order>, String> {
        if press(ui, MouseButton::Right, ElementState::Pressed)?.is_some() {
            return Err("early move on right press".into());
        }
        if delta != egui::Vec2::ZERO {
            point(ui, ui.cursor.ok_or("lost pointer")? + delta)?;
        }
        press(ui, MouseButton::Right, ElementState::Released)
    };
    let mut enemy = None;
    for i in RED..COUNT {
        point(&mut ui, at(i))?;
        if let Some(Order::Attack { mask, target }) = right(&mut ui, egui::Vec2::ZERO)?
            && mask == roster.rifles
            && target == i
        {
            enemy = Some(target);
            break;
        }
    }
    let target = enemy.ok_or("cannot issue a focus-fire order from a right click")?;
    point(&mut ui, plane.centre)?;
    if !matches!(right(&mut ui,egui::Vec2::ZERO)?,Some(Order::Move{mask,at}) if mask==roster.rifles &&
        (at[0]-f64::from(view.focus[0])).abs()<0.01 && (at[1]-f64::from(view.focus[1])).abs()<0.01)
    {
        return Err("right click did not resolve to the central ground tile".into());
    }
    if !matches!(right(&mut ui,egui::vec2(40.,0.))?,Some(Order::Guard{mask,at,facing}) if mask==roster.rifles &&
        (at[0]-f64::from(view.focus[0])).abs()<0.01 && (at[1]-f64::from(view.focus[1])).abs()<0.01 &&
        (facing[0]-f64::from(plane.right.x)).abs()<0.001 && (facing[1]-f64::from(plane.right.y)).abs()<0.001)
    {
        return Err("guard drag changed destination or direction".into());
    }
    point(&mut ui, plane.centre)?;
    press(&mut ui, MouseButton::Right, ElementState::Pressed)?;
    input(&mut ui, WindowEvent::Focused(false))?;
    point(&mut ui, plane.centre)?;
    if press(&mut ui, MouseButton::Right, ElementState::Released)?.is_some() {
        return Err("blurred drag issued a stale order".into());
    }
    ui.smoke = true;
    if !matches!(press(&mut ui,MouseButton::Left,ElementState::Pressed)?,Some(Order::Smoke{mask,..}) if mask==roster.rifles)
    {
        return Err("smoke order missed terrain".into());
    }
    ui.smoke = false;
    ui.force = true;
    if !matches!(press(&mut ui,MouseButton::Left,ElementState::Pressed)?,Some(Order::Ground{mask,..}) if mask==roster.rifles)
    {
        return Err("forced ground command did not reach the map".into());
    }
    ui.force = false;
    left(&mut ui, at(TANK), at(TANK))?;
    if ui.selected != 1 << TANK {
        return Err("tank selection mismatch".into());
    }
    let chart = super::overlay::board::chart(screen);
    if chart.is_positive() {
        let p = chart.center();
        left(&mut ui, p, p)?;
        if !ui
            .take_focus()
            .is_some_and(|v| v.iter().all(|n| (*n - 4000.).abs() < 0.02))
            || ui.take_focus().is_some()
            || ui.selected != 1 << TANK
        {
            return Err("minimap focus changed selection or missed map centre".into());
        }
        if !matches!(press(&mut ui,MouseButton::Right,ElementState::Pressed)?,Some(Order::Move{mask,at}) if mask==1<<TANK && at.iter().all(|v|(*v-4000.).abs()<0.02))
            || press(&mut ui, MouseButton::Right, ElementState::Released)?.is_some()
        {
            return Err("minimap order missing or duplicated".into());
        }
    }
    left(&mut ui, plane.centre, plane.centre)?;
    if ui.selected != 0 {
        return Err("clicking empty ground must cancel the selection".into());
    }
    Ok(format!(
        "squad_mask={} single_mask={single} boxed=true target={target} move=true guard=true cancel=true ground=true tank=true clear=true\n",
        roster.rifles
    ))
}
