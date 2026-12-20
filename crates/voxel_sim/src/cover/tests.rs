use super::*;

const EMPTY: [Point; SQUAD] = [[f64::NAN; 2]; SQUAD];

struct Sites<'a>(&'a [Cell]);
impl Field for Sites<'_> {
    fn cell(&self, at: Point) -> Option<Cell> {
        self.0.iter().find(|c| c.center == at).copied()
    }

    fn connected(&self, _from: Point, to: Point) -> bool {
        to != [214., 102.] // A pocket cut off by a wall.
    }

    fn cluster_has_cover(&self, at: Point) -> bool {
        let block = |p: Point| p.map(|v| v as u32 / CLUSTER_SIZE);
        self.0
            .iter()
            .any(|cell| sheltered(cell) && block(cell.center) == block(at))
    }
}

fn site(x: f64, z: f64, cover: [u8; 4]) -> Cell {
    Cell {
        center: [x, z],
        height: 65,
        infantry: true,
        tank: false,
        cover,
    }
}
fn hero(at: Point) -> [Point; SQUAD] {
    let mut members = EMPTY;
    members[0] = at;
    members
}

#[test]
fn only_a_surviving_minority_gets_the_warning() {
    assert!(!heavy_losses(4, 8));
    assert!(heavy_losses(3, 8));
    assert!(heavy_losses(1, 3));
    assert!(!heavy_losses(0, 8));
    assert!(!heavy_losses(0, 0));
    assert!(!heavy_losses(9, 8));
}

#[test]
fn move_keeps_the_exact_disc_even_after_a_wall_is_removed() {
    let at = [102., 102.];
    let mut walls = [
        site(182., 102., [5, 0, 0, 0]),
        site(182., 106., [12, 12, 12, 12]),
        site(102., 102., [4; 4]),
    ];
    let pick = |walls: &[Cell]| {
        allocate(
            &Sites(walls),
            hero(at),
            EMPTY,
            1,
            Some(at),
            [0.; 2],
            [None; 2],
        )[0]
    };
    assert_eq!(pick(&walls), Some([182., 102.]));
    walls[0].cover = [0; 4];
    assert_eq!(pick(&walls), None);
}

#[test]
fn watch_vector_selects_the_protected_side_and_falls_back_to_stable_order() {
    let walls = [
        site(90., 102., [12, 0, 0, 0]),
        site(114., 102., [0, 0, 12, 0]),
    ];
    let field = Sites(&walls);
    let at = [102., 102.];
    let pick = |dir| allocate(&field, hero(at), hero(at), 1, Some(at), dir, [None; 2])[0];
    assert_eq!(pick([4., 0.]), Some([90., 102.]));
    assert_eq!(pick([-1., 0.]), Some([114., 102.]));
    assert_eq!(pick([0.; 2]), Some([90., 102.]));
    assert_eq!(pick([f64::NAN, 1.]), pick([0.; 2]));
}

#[test]
fn occupied_points_and_adjacent_overlaps_are_reserved() {
    let walls = [
        site(102., 102., [12; 4]),
        site(106., 102., [12; 4]),
        site(110., 102., [12; 4]),
        site(114., 102., [12; 4]),
        site(118., 102., [12; 4]),
    ];
    let field = Sites(&walls);
    let mut members = hero([86., 90.]);
    members[1] = [86., 98.];
    members[2] = [102., 102.]; // Outside the selection.
    let result = allocate(
        &field,
        members,
        EMPTY,
        0b1011,
        Some([102., 102.]),
        [0.; 2],
        [None; 2],
    );
    assert_eq!(result[0], Some([110., 102.]));
    assert_eq!(result[1], Some([118., 102.]));
    assert!(result[2..].iter().all(Option::is_none));
    let moved = allocate(
        &field,
        members,
        hero([118., 102.]),
        1,
        Some([102., 102.]),
        [0.; 2],
        [None; 2],
    );
    assert_eq!(moved[0], Some([118., 102.]));
    let mut slots = EMPTY;
    slots[2] = [110., 102.]; // Existing order from the other group.
    let reserved = allocate(
        &field,
        members,
        slots,
        1,
        Some([102., 102.]),
        [0.; 2],
        [None; 2],
    );
    assert_eq!(reserved[0], Some([118., 102.]));
}

#[test]
fn withdrawal_is_nearest_connected_across_clusters_even_beyond_ten_metres() {
    let mut solid = site(194., 102., [12; 4]);
    solid.infantry = false;
    let walls = [
        solid,
        site(214., 102., [12; 4]),
        site(202., 102., [4; 4]),
        site(86., 102., [14; 4]),
        site(306., 102., [5; 4]),
    ];
    let field = Sites(&walls);
    let origin = [198., 102.];
    let pick = |objective| {
        allocate(
            &field,
            hero(origin),
            EMPTY,
            1,
            objective,
            [1., 0.],
            [None; 2],
        )[0]
    };
    assert_eq!(pick(Some(origin)), None);
    assert_eq!(pick(None), Some([306., 102.]));
}

#[test]
fn empty_map_and_invalid_objectives_never_authorize_a_withdrawal() {
    let edge = [6., 6.];
    let units = hero(edge);
    let walls = [site(10., 6., [10; 4])];
    let field = Sites(&walls);
    let local = |at| allocate(&field, units, EMPTY, 1, Some(at), [0.; 2], [None; 2])[0];
    assert_eq!(local([0., 0.]), Some([10., 6.]));
    assert_eq!(local([f64::NAN, 0.]), None);
    assert_eq!(local([f64::from(SIDE), 0.]), None);
    assert_eq!(
        allocate(&Sites(&[]), units, EMPTY, 1, None, [0.; 2], [None; 2]),
        [None; SQUAD]
    );
}

#[test]
fn leave_room_for_the_tank_at_both_ends_of_its_order() {
    let walls = [
        site(102., 102., [12; 4]),
        site(142., 102., [12; 4]),
        site(182., 102., [12; 4]),
    ];
    let field = Sites(&walls);
    let pickup = |tank| {
        allocate(
            &field,
            hero([102., 62.]),
            EMPTY,
            1,
            Some([102., 102.]),
            [0.; 2],
            tank,
        )[0]
    };
    let parked = Some([102., 102.]);
    assert_eq!(pickup([None; 2]), parked);
    assert_eq!(pickup([parked, None]), Some([142., 102.]));
    assert_eq!(pickup([parked, Some([142., 102.])]), Some([182., 102.]));
}
