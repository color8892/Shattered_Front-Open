//! Median-split AABBs flattened in preorder, so a miss can skip an entire
//! subtree without recursion or a per-worker traversal stack.
use super::{Bounds, Hit, Line, Part};

pub(super) struct Index<'a> {
    parts: &'a [Part<'a>],
    nodes: Vec<Node>,
}

struct Node {
    bounds: Bounds,
    after: usize,
    part: Option<usize>,
}

impl<'a> Index<'a> {
    pub fn new(parts: &'a [Part<'a>]) -> Result<Self, &'static str> {
        const DUPLICATE: &str = "duplicate raycast shape ID";
        let mut nodes = Vec::new();
        if parts.len() <= 4 {
            for (i, part) in parts.iter().enumerate() {
                if parts[..i].iter().any(|p| p.id == part.id) {
                    return Err(DUPLICATE);
                }
            }
        } else {
            let mut ids: Vec<_> = (0..parts.len()).collect();
            ids.sort_unstable_by_key(|&i| parts[i].id);
            if ids.windows(2).any(|p| parts[p[0]].id == parts[p[1]].id) {
                return Err(DUPLICATE);
            }
            nodes.reserve(2 * parts.len() - 1);
            build(parts, &mut ids, &mut nodes);
        }
        Ok(Self { parts, nodes })
    }

    pub fn nearest(&self, line: &mut Line) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        let mut consider = |part: &Part, ray: &mut Line| {
            if let Some(hit) = part.trace(*ray)
                && best.is_none_or(|b| (hit.distance, hit.shape_id) < (b.distance, b.shape_id))
            {
                ray.limit = hit.distance;
                best = Some(hit);
            }
        };
        if self.nodes.is_empty() {
            for part in self.parts {
                if part.bounds.entry(*line).is_some() {
                    consider(part, line);
                }
            }
        } else {
            let mut i = 0;
            while let Some(node) = self.nodes.get(i) {
                if node.bounds.entry(*line).is_none() {
                    i = node.after;
                    continue;
                }
                if let Some(id) = node.part {
                    consider(&self.parts[id], line);
                }
                i += 1;
            }
        }
        best
    }
}

fn build(parts: &[Part], ids: &mut [usize], nodes: &mut Vec<Node>) {
    let root = nodes.len();
    let bounds = ids.iter().fold(parts[ids[0]].bounds, |b, &i| Bounds {
        lo: b.lo.min(parts[i].bounds.lo),
        hi: b.hi.max(parts[i].bounds.hi),
    });
    nodes.push(Node {
        bounds,
        after: root + 2 * ids.len() - 1,
        part: (ids.len() == 1).then_some(ids[0]),
    });
    if ids.len() > 1 {
        let span = bounds.hi - bounds.lo;
        let axis = if span.x >= span.y.max(span.z) {
            0
        } else if span.y >= span.z {
            1
        } else {
            2
        };
        let center = |i: usize| parts[i].bounds.lo[axis] + parts[i].bounds.hi[axis];
        let mid = ids.len() / 2;
        ids.select_nth_unstable_by(mid, |&a, &b| {
            center(a)
                .total_cmp(&center(b))
                .then(parts[a].id.cmp(&parts[b].id))
        });
        let (left, right) = ids.split_at_mut(mid);
        build(parts, left, nodes);
        build(parts, right, nodes);
    }
}
