use crate::vox_loader::MaterialTable;

pub(super) fn tone(target: u8, inner: bool, lighter: bool) -> u8 {
    match target {
        // Char and soot on the exposed face, smoke and chipped edges behind it.
        176 | 184 | 188 | 192 | 196 | 214 => target + 2 * u8::from(!inner) + u8::from(lighter),
        // Stay within each two-shade family, especially the six M57 RHA classes.
        180 | 182 | 200 | 202 | 204 | 206 | 208 | 210 | 212 => target + u8::from(!inner),
        // Snow exposes soil. Mods may request a specific non-leading shade.
        _ => target,
    }
}

/// D03 explicit stain target. Other surfaces require a decal. Blasts never call this.
pub fn blood_variant(material: u8, dark: bool) -> Option<u8> {
    let first = match material {
        2..=9 => 218,
        38..=45 => 220,
        152..=155 => 222,
        _ => return None,
    };
    Some(first + u8::from(!dark))
}

// sRGB from deep char to lighter chipped edges, in D02 index order.
const COLORS: [[u32; 4]; 12] = [
    [0x241e1b, 0x3b2d23, 0x544236, 0x806348], // M50 soil
    [0x25292a, 0x686964, 0x1b1c1e, 0x444443], // M51 rock, M52 asphalt
    [0x232222, 0x453f3a, 0x736c61, 0xb7ad99], // M53 concrete
    [0x281f1e, 0x4c3029, 0x784637, 0xca8262], // M54 brick
    [0x171517, 0x302321, 0x4b3428, 0x826048], // M55 wood
    [0x1b2024, 0x333737, 0x555351, 0x888780], // M56 steel
    [0x202322, 0x52534b, 0x22251e, 0x585b4b], // M57a/b
    [0x26271d, 0x5f5d49, 0x272a23, 0x605f51], // M57c/d
    [0x181a1b, 0x434443, 0x221e1b, 0x534c45], // M57e/f
    [0x111011, 0x302e2d, 0x1d1817, 0x332723], // M58 rubber, M59
    [0x48332d, 0x644b40, 0x461e18, 0x713427], // M59, M60a
    [0x522321, 0x884038, 0x53191a, 0x8f2e29], // M60b/c
];

/// Project M1's blank damage slots for display only. Preserve authored colours,
/// MATL roughness, and the master palette used by maps and replays.
pub fn display_palette(table: &MaterialTable) -> [[u8; 4]; 256] {
    let mut palette = table.rgb_roughness();
    for (slot, color) in palette[176..=223].iter_mut().zip(COLORS.as_flattened()) {
        if slot[..3] == [0; 3] {
            slot[..3].copy_from_slice(&color.to_be_bytes()[1..]);
        }
    }
    palette
}
