use bevy::ecs::component::Component;
use bevy::math::{IVec3, Vec3};
use ochre_base::block::BlockType;
use std::collections::HashMap;

/// Whether a block is drawn as sculpted ground: logs and leaves are drawn as they are.
pub fn sculpted(block: BlockType) -> bool {
    block.is_opaque() && !matches!(block, BlockType::Leaves | BlockType::Log)
}

/// For each corner of a triangle, the block whose material it is drawn in, in mesh units, and that block.
pub type Drawn = [(IVec3, BlockType); 3];

// The sculpted ground's triangles by the columns they cross, in mesh units, for plants, player collision and picking.
#[derive(Component, Default)]
pub struct Floor {
    triangles: Vec<[Vec3; 3]>,
    columns: HashMap<(i32, i32), Vec<usize>>,
    // in step with `triangles`, or empty when not known
    drawn: Vec<Drawn>,
}

/// Where a ray meets a floor, see `Floor::raycast`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloorHit {
    pub distance: f32,
    /// Facing out of the ground.
    pub normal: Vec3,
    /// The block whose material is drawn where the ray meets the surface, when the floor knows it.
    pub block: Option<(IVec3, BlockType)>,
}

impl Floor {
    pub fn new(triangles: Vec<[Vec3; 3]>) -> Self {
        Self::with_drawn(triangles, Vec::new())
    }

    /// A floor that knows which block each corner of its triangles is drawn from, so a ray can pick the block it sees.
    pub fn with_drawn(triangles: Vec<[Vec3; 3]>, drawn: Vec<Drawn>) -> Self {
        assert!(drawn.is_empty() || drawn.len() == triangles.len());
        let mut columns: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (n, t) in triangles.iter().enumerate() {
            let (low, high) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
            for x in low.x.round() as i32..=high.x.round() as i32 {
                for z in low.z.round() as i32..=high.z.round() as i32 {
                    columns.entry((x, z)).or_default().push(n);
                }
            }
        }
        Self { triangles, columns, drawn }
    }

    /// The first face from `origin` along `direction` within `reach`, seen from outside the ground, and the block drawn there: of the materials its corners are drawn in, the one with most weight at the point, as the shader blends them, and of its corners in that material the nearest.
    pub fn raycast(&self, origin: Vec3, direction: Vec3, reach: f32) -> Option<FloorHit> {
        let direction = direction.normalize_or_zero();
        let end = origin + direction * reach;
        let (n, distance, [u, v]) = self
            .indices_near(origin.min(end), origin.max(end))
            .into_iter()
            .filter_map(|n| {
                let [a, b, c] = self.triangles[n];
                // Moller-Trumbore, front faces alone: the ground winds with the cross product pointing into it, so a ray in has det below 0
                let (e1, e2) = (b - a, c - a);
                let p = direction.cross(e2);
                let det = e1.dot(p);
                if det >= -1e-9 {
                    return None;
                }
                let s = origin - a;
                let (u, q) = (s.dot(p) / det, s.cross(e1));
                let (v, t) = (direction.dot(q) / det, e2.dot(q) / det);
                (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && (0.0..=reach).contains(&t)).then_some((n, t, [u, v]))
            })
            .min_by(|p, q| p.1.total_cmp(&q.1))?;
        let [a, b, c] = self.triangles[n];
        let block = self.drawn.get(n).map(|drawn| {
            let weights = [1.0 - u - v, u, v];
            let of = |m: BlockType| (0..3).filter(|&k| drawn[k].1 == m).map(|k| weights[k]).sum::<f32>();
            let shown = (0..3).max_by(|&i, &j| of(drawn[i].1).total_cmp(&of(drawn[j].1))).unwrap_or(0);
            let corner = (0..3).filter(|&k| drawn[k].1 == drawn[shown].1).max_by(|&i, &j| weights[i].total_cmp(&weights[j])).unwrap_or(shown);
            drawn[corner]
        });
        Some(FloorHit { distance, normal: (c - a).cross(b - a).normalize_or_zero(), block })
    }

    // The highest surface crossing `at`'s column from `below` under it to `above` over it, and which way it faces.
    pub fn surface(&self, at: Vec3, below: f32, above: f32) -> Option<(f32, Vec3)> {
        self.surface_facing(at, below, above, 0.0)
    }

    // The same among faces whose normal points up at least `up`, so steep ones can be left out.
    pub fn surface_facing(&self, at: Vec3, below: f32, above: f32, up: f32) -> Option<(f32, Vec3)> {
        let cell = self.columns.get(&(at.x.round() as i32, at.z.round() as i32))?;
        cell.iter()
            .filter_map(|&n| {
                let [a, b, c] = self.triangles[n];
                // upward faces alone, which wind with the cross product pointing down into the ground
                if (b - a).cross(c - a).y >= 0.0 {
                    return None;
                }
                let area = (b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z);
                if area.abs() < 1e-6 {
                    return None;
                }
                let u = ((b.x - at.x) * (c.z - at.z) - (c.x - at.x) * (b.z - at.z)) / area;
                let v = ((c.x - at.x) * (a.z - at.z) - (a.x - at.x) * (c.z - at.z)) / area;
                let w = 1.0 - u - v;
                let height = a.y * u + b.y * v + c.y * w;
                let facing = (c - a).cross(b - a).normalize_or_zero();
                (u >= -1e-4 && v >= -1e-4 && w >= -1e-4).then_some((height, facing))
            })
            .filter(|&(y, facing)| y >= at.y - below && y <= at.y + above && facing.y >= up)
            .max_by(|p, q| p.0.total_cmp(&q.0))
    }

    // Every triangle crossing a column from `min` to `max` across, once each.
    pub fn near(&self, min: Vec3, max: Vec3) -> Vec<[Vec3; 3]> {
        self.indices_near(min, max).into_iter().map(|n| self.triangles[n]).collect()
    }

    fn indices_near(&self, min: Vec3, max: Vec3) -> Vec<usize> {
        let mut found: Vec<usize> = Vec::new();
        for x in min.x.round() as i32..=max.x.round() as i32 {
            for z in min.z.round() as i32..=max.z.round() as i32 {
                found.extend(self.columns.get(&(x, z)).into_iter().flatten());
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The edge of the patch drawn from `block`, for a highlight: across each triangle with corners drawn from it and from others, the line where its corners' weight is a half.
    pub fn outline(&self, block: IVec3) -> Vec<[Vec3; 2]> {
        let at = block.as_vec3();
        self.indices_near(at - 2.0, at + 2.0)
            .into_iter()
            .filter_map(|n| {
                let (t, drawn) = (self.triangles[n], self.drawn.get(n)?);
                let mixed: Vec<Vec3> = (0..3).filter(|&k| (drawn[k].0 == block) != (drawn[(k + 1) % 3].0 == block)).map(|k| (t[k] + t[(k + 1) % 3]) * 0.5).collect();
                (mixed.len() == 2).then(|| [mixed[0], mixed[1]])
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// Every triangle with the blocks its corners are drawn from, when the floor knows them.
    pub fn faces(&self) -> impl Iterator<Item = (&[Vec3; 3], Option<&Drawn>)> {
        self.triangles.iter().enumerate().map(|(n, t)| (t, self.drawn.get(n)))
    }

    pub fn into_parts(self) -> (Vec<[Vec3; 3]>, Vec<Drawn>) {
        (self.triangles, self.drawn)
    }
}

#[cfg(test)]
mod tests {
    use super::Floor;
    use bevy::math::Vec3;

    // A slope rising along x from y = 0 at x = -1 to y = 2 at x = 1, and a flat shelf over it at y = 5.
    fn slope_and_shelf() -> Floor {
        let quad = |y0: f32, y1: f32| {
            let (a, b, c, d) = (Vec3::new(-1.0, y0, -1.0), Vec3::new(1.0, y1, -1.0), Vec3::new(1.0, y1, 1.0), Vec3::new(-1.0, y0, 1.0));
            [[a, b, c], [a, c, d]]
        };
        Floor::new([quad(0.0, 2.0), quad(5.0, 5.0)].concat())
    }

    #[test]
    fn test_the_highest_surface_in_reach_and_its_slope() {
        let floor = slope_and_shelf();
        let height = |at: Vec3, below: f32, above: f32| floor.surface(at, below, above).map(|(h, _)| h);
        assert!((height(Vec3::new(0.0, 0.6, 0.3), 1.0, 1.0).unwrap() - 1.0).abs() < 1e-5);
        assert!((height(Vec3::new(0.5, 1.2, -0.4), 1.0, 1.0).unwrap() - 1.5).abs() < 1e-5);
        // the shelf over the slope, when it's in reach
        assert_eq!(height(Vec3::new(0.0, 4.5, 0.0), 1.0, 1.0), Some(5.0));
        assert!((height(Vec3::new(0.0, 4.5, 0.0), 4.0, 0.0).unwrap() - 1.0).abs() < 1e-5);
        assert_eq!(height(Vec3::new(0.0, 3.0, 0.0), 1.0, 1.0), None);
        assert_eq!(height(Vec3::new(4.0, 1.0, 0.0), 1.0, 1.0), None);
        // the slope faces up and back down it, toward -x
        let (_, facing) = floor.surface(Vec3::new(0.0, 1.0, 0.0), 1.0, 1.0).unwrap();
        assert!(facing.y > 0.0 && facing.x < 0.0 && facing.z.abs() < 1e-5, "{facing}");
    }

    #[test]
    fn test_a_ray_picks_the_block_drawn_where_it_meets_the_face() {
        use bevy::math::IVec3;
        use ochre_base::block::BlockType::{Granite, Rock};
        // a flat square at y = 0, its corner at -x -z drawn from a block of granite and the rest from rock
        let (a, b, c, d) = (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 1.0), Vec3::new(-1.0, 0.0, 1.0));
        let (ga, rb, rc, rd) = ((IVec3::new(-1, -1, -1), Granite), (IVec3::new(1, -1, -1), Rock), (IVec3::new(1, -1, 1), Rock), (IVec3::new(-1, -1, 1), Rock));
        let floor = Floor::with_drawn(vec![[a, b, c], [a, c, d]], vec![[ga, rb, rc], [ga, rc, rd]]);
        let down = |x: f32, z: f32| floor.raycast(Vec3::new(x, 3.0, z), Vec3::NEG_Y, 5.0);
        let hit = down(-0.8, -0.7).unwrap();
        assert_eq!((hit.block, hit.normal), (Some(ga), Vec3::Y));
        assert!((hit.distance - 3.0).abs() < 1e-5);
        // past the middle the rock outweighs the granite, and the rock corner nearest is the block
        assert_eq!(down(0.4, -0.6).unwrap().block, Some(rb));
        assert_eq!(down(-0.5, 0.4).unwrap().block, Some(rd));
        // seen from under the ground, out of reach or off the square, nothing
        assert_eq!(floor.raycast(Vec3::new(0.0, -3.0, 0.0), Vec3::Y, 5.0), None);
        assert_eq!(floor.raycast(Vec3::new(0.0, 3.0, 0.0), Vec3::NEG_Y, 2.9), None);
        assert_eq!(down(1.5, 0.0), None);
        // the granite's patch is edged half way from its corner to the others, across both triangles
        assert_eq!(floor.outline(ga.0), vec![[Vec3::new(0.0, 0.0, -1.0), Vec3::ZERO], [Vec3::ZERO, Vec3::new(-1.0, 0.0, 0.0)]]);
        assert!(floor.outline(IVec3::new(5, 0, 5)).is_empty());
        // the shelf over the slope is met first, and a floor that doesn't know its blocks names none
        let hit = slope_and_shelf().raycast(Vec3::new(0.0, 8.0, 0.0), Vec3::NEG_Y, 10.0).unwrap();
        assert_eq!((hit.distance, hit.block), (3.0, None));
    }
}
