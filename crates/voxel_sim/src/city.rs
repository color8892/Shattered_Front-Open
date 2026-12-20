/// Static sparse-brick fixture. X/Z cover one kilometre; Y covers 16 metres.
#[derive(Default)]
pub struct Scene {
    pub(crate) index: Vec<u32>,
    pub(crate) data: Vec<u8>,
}
impl Scene {
    /// Immutable page table, with zero reserved for empty bricks.
    pub fn index(&self) -> &[u32] {
        &self.index
    }
    /// Dense palette bytes in page order.
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
    pub(crate) fn set(&mut self, x: usize, y: usize, z: usize, m: u8) {
        let k = x / 16 + 500 * (z / 16 + 500 * (y / 16));
        let key = &mut self.index[k];
        if *key == 0 {
            self.data.resize(self.data.len() + 4096, 0);
            *key = (self.data.len() / 4096) as u32
        }
        self.data[(*key as usize - 1) * 4096 + x % 16 + 16 * (z % 16 + 16 * (y % 16))] = m;
    }
    /// Construct the open or urban fixture with reproducible building heights.
    pub fn make(city: bool, seed: usize) -> Self {
        let mut s = Self {
            index: vec![0; 500 * 500 * 8],
            data: Vec::new(),
        };
        if city {
            for i in 0..8 {
                for j in 0..8 {
                    let a = 3360 + 320 * (i / 2) + 40 + 144 * (i % 2);
                    let b = 3360 + 320 * (j / 2) + 48 + 144 * (j % 2);
                    let variation = (seed as u32 ^ ((i * 8 + j) as u32)).wrapping_mul(2654435761);
                    let h = 32 * (1 + (variation >> 16) as usize % 3);
                    let roof = 3 + (variation >> 31) as u8;
                    for x in 0..96 {
                        for z in 0..80 {
                            let edge = x == 0 || x == 95 || z == 0 || z == 79;
                            s.set(a + x, h, b + z, roof);
                            if edge {
                                s.set(a + x, h + 1, b + z, 5);
                                for y in 0..h {
                                    let along = if x == 0 || x == 95 { z } else { x };
                                    let m = if y % 32 == 31 {
                                        5
                                    } else if (8..22).contains(&(y % 32))
                                        && (4..12).contains(&(along % 16))
                                    {
                                        2
                                    } else if y < 20 && (35..46).contains(&along) {
                                        6
                                    } else {
                                        1
                                    };
                                    s.set(a + x, y, b + z, m);
                                }
                            }
                            if (15..33).contains(&x) && (20..34).contains(&z) {
                                for y in 1..6 {
                                    s.set(a + x, h + y, b + z, 4);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            for x in [2320, 5680] {
                for z in 3700..4300 {
                    for y in 0..10 {
                        s.set(x, y, z, 5)
                    }
                }
            }
        }
        s
    }
}
#[test]
fn corners_are_independent() {
    let mut s = Scene {
        index: vec![0; 500 * 500 * 8],
        data: Vec::new(),
    };
    s.set(0, 0, 0, 1);
    s.set(7999, 127, 7999, 2);
    assert_eq!(s.data.len(), 8192);
    assert_eq!(s.data[8191], 2);
    assert_eq!(s.data[0], 1);
}
