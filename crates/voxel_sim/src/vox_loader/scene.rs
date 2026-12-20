//! 靜態 VOX 階層。變換只用整數，模型中心以體素邊界為基準。
use super::{Model, TANK_PIVOT, TANK_SIZE, TURRET_PIVOT};
use std::collections::{BTreeMap, BTreeSet};

type Vec3 = [i32; 3];
type Matrix = [Vec3; 3];
const IDENTITY: Matrix = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];

/// Y 向上、列優先正交矩陣。translation 為父座標下的旋轉中心。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Matrix,
}

/// 原始節點 ID 保存在 Scene 的鍵，子節點依檔案順序排列。
#[derive(Debug, PartialEq, Eq)]
pub enum Node {
    Transform {
        name: String,
        local: Transform,
        child: u32,
    },
    Group(Vec<u32>),
    Shape {
        model: usize,
        pivot: Vec3,
    },
}

/// 靜態車輛場景，節點 0 為根。模型仍保有各自局部體素格。
#[derive(Debug, PartialEq, Eq)]
pub struct Scene {
    pub nodes: BTreeMap<u32, Node>,
    pub models: Vec<Model>,
}

fn apply(m: Matrix, v: Vec3) -> Vec3 {
    m.map(|[x, y, z]| x * v[0] + y * v[1] + z * v[2])
}
fn mul(a: Matrix, b: Matrix) -> Matrix {
    a.map(|r| std::array::from_fn(|i| r[0] * b[0][i] + r[1] * b[1][i] + r[2] * b[2][i]))
}

fn rotation(bits: u8) -> Result<Matrix, &'static str> {
    let (x, y) = ((bits & 3) as usize, ((bits >> 2) & 3) as usize);
    if x == y || x == 3 || y == 3 || bits >= 128 {
        return Err("invalid VOX rotation axes");
    }
    let mut m = [[0; 3]; 3];
    for (row, col) in [x, y, 3 - x - y].into_iter().enumerate() {
        m[row][col] = if bits & (16 << row) != 0 { -1 } else { 1 };
    }
    // 基底轉換 C R C^-1。符號置換也涵蓋鏡像。
    Ok(mul(
        mul([[1, 0, 0], [0, 0, 1], [0, -1, 0]], m),
        [[1, 0, 0], [0, 0, -1], [0, 1, 0]],
    ))
}

impl Transform {
    fn parse(frame: &dot_vox::Frame) -> Result<Self, &'static str> {
        let mut parts = frame
            .attributes
            .get("_t")
            .map_or("0 0 0", String::as_str)
            .split_whitespace();
        let mut raw = [0i32; 3];
        for val in &mut raw {
            *val = parts
                .next()
                .and_then(|v| v.parse().ok())
                .ok_or("invalid VOX translation")?;
            // 最多 1024 個節點，即使最深鏈也不會溢位。
            if val.unsigned_abs() > 65536 {
                return Err("excessive VOX translation");
            }
        }
        if parts.next().is_some() {
            return Err("invalid VOX translation");
        }
        let bits = frame
            .attributes
            .get("_r")
            .map_or("4", String::as_str)
            .parse()
            .map_err(|_| "invalid VOX rotation")?;
        Ok(Self {
            translation: [raw[0], raw[2], -raw[1]],
            rotation: rotation(bits)?,
        })
    }

    fn then(self, child: Self) -> Self {
        let offset = apply(self.rotation, child.translation);
        Self {
            translation: std::array::from_fn(|i| self.translation[i] + offset[i]),
            rotation: mul(self.rotation, child.rotation),
        }
    }
}

impl Scene {
    pub(super) fn parse(
        models: Vec<Model>,
        ids: Vec<u32>,
        source: Vec<dot_vox::SceneNode>,
    ) -> Result<Self, &'static str> {
        use dot_vox::SceneNode as Raw;
        let mut nodes = BTreeMap::new();
        for (id, node) in ids.into_iter().zip(source) {
            let node = match node {
                Raw::Transform {
                    attributes,
                    frames,
                    child,
                    ..
                } => {
                    let [frame] = frames.as_slice() else {
                        return Err("expected one static transform frame");
                    };
                    Node::Transform {
                        name: attributes.get("_name").cloned().unwrap_or_default(),
                        local: Transform::parse(frame)?,
                        child,
                    }
                }
                Raw::Group { children, .. } => {
                    if children.is_empty() || children.len() > 1024 {
                        return Err("invalid VOX group size");
                    }
                    Node::Group(children)
                }
                Raw::Shape { models: refs, .. } => {
                    let [shape] = refs.as_slice() else {
                        return Err("expected one static shape reference");
                    };
                    let model = shape.model_id as usize;
                    let [x, y, z] = models.get(model).ok_or("unknown VOX model")?.size;
                    // 來源 Y 反向成遊戲 Z，奇數尺寸要將樞軸一起反轉。
                    Node::Shape {
                        model,
                        pivot: [x as i32 / 2, y as i32 / 2, z.div_ceil(2) as i32],
                    }
                }
            };
            if nodes.insert(id, node).is_some() {
                return Err("duplicate VOX node ID");
            }
        }
        Ok(Self { nodes, models })
    }

    pub(super) fn assemble(&self) -> Result<(Model, Model, Model), &'static str> {
        let blank = Model {
            size: TANK_SIZE,
            cells: vec![0; TANK_SIZE.iter().product::<u32>() as usize],
        };
        let (mut tank, mut hull, mut turret) = (blank.clone(), blank.clone(), blank);
        let root = Transform {
            translation: TANK_PIVOT.map(|n| n as i32),
            rotation: IDENTITY,
        };
        let mut stack = vec![(0, root, "")];
        let mut visited = BTreeSet::new();
        let mut used = BTreeSet::new();
        let mut roles = BTreeSet::new();
        let mut filled = BTreeSet::new();
        while let Some((id, pose, role)) = stack.pop() {
            if !visited.insert(id) {
                return Err("cycle or shared VOX node");
            }
            match self.nodes.get(&id).ok_or("missing VOX node")? {
                Node::Transform { name, local, child } => {
                    let next = pose.then(*local);
                    let parent = match name.as_str() {
                        "chassis" => Some(""),
                        "track_l" | "track_r" | "turret" => Some("chassis"),
                        "barrel" => Some("turret"),
                        _ => None,
                    };
                    let mut next_role = role;
                    if let Some(expected) = parent {
                        if role != expected || !roles.insert(name.as_str()) {
                            return Err("duplicate or misplaced tank part");
                        }
                        next_role = name.as_str();
                        if (name == "turret" && next.translation != TURRET_PIVOT.map(|n| n as i32))
                            || (name == "chassis" && next.translation != root.translation)
                        {
                            return Err("incompatible tank pivot");
                        }
                    }
                    stack.push((*child, next, next_role));
                }
                Node::Group(children) => {
                    stack.extend(children.iter().rev().map(|&child| (child, pose, role)));
                }
                Node::Shape { model, pivot } => {
                    if role.is_empty() {
                        return Err("shape outside chassis");
                    }
                    used.insert(*model);
                    filled.insert(role);
                    let part = if matches!(role, "turret" | "barrel") {
                        &mut turret
                    } else {
                        &mut hull
                    };
                    place(&self.models[*model], *pivot, pose, &mut tank, part)?;
                }
            }
        }
        if visited.len() != self.nodes.len() || used.len() != self.models.len() {
            return Err("unreachable VOX node or model");
        }
        if filled.len() != 5 {
            return Err("missing tank part geometry");
        }
        Ok((tank, hull, turret))
    }
}

fn place(
    src: &Model,
    pivot: Vec3,
    pose: Transform,
    tank: &mut Model,
    part: &mut Model,
) -> Result<(), &'static str> {
    let [sx, sy, _] = src.size;
    let [w, h, _] = tank.size;
    for (i, &color) in src.cells.iter().enumerate() {
        if color == 0 {
            continue;
        }
        let i = i as u32;
        let cell = [i % sx, i / sx % sy, i / sx / sy];
        // 將格心放大兩倍再旋轉，負軸翻轉不會差一格。
        let center = apply(
            pose.rotation,
            std::array::from_fn(|j| 2 * (cell[j] as i32 - pivot[j]) + 1),
        );
        let xyz: [i32; 3] = std::array::from_fn(|j| pose.translation[j] + center[j].div_euclid(2));
        if xyz
            .iter()
            .zip(tank.size)
            .any(|(&n, bound)| n < 0 || n as u32 >= bound)
        {
            return Err("tank part outside [28, 24, 80]");
        }
        let [x, y, z] = xyz.map(|n| n as u32);
        let index = (x + w * (y + h * z)) as usize;
        if tank.cells[index] != 0 {
            return Err("overlapping tank voxels");
        }
        tank.cells[index] = color;
        part.cells[index] = color;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_yaw_rotates_child_position_in_game_coordinates() {
        // VOX x'=-y, y'=x, z'=z 即遊戲 +Z 轉 +X。
        let parent = Transform {
            translation: [4, 5, 6],
            rotation: rotation(17).unwrap(),
        };
        let child = Transform {
            translation: [0, 3, 15],
            rotation: rotation(33).unwrap(),
        };
        assert_eq!(
            parent.then(child),
            Transform {
                translation: [19, 8, 6],
                rotation: IDENTITY
            }
        );
        for bits in [0, 3, 12, 128] {
            assert!(rotation(bits).is_err());
        }
    }
}
