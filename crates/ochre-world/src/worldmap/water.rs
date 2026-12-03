//! Rivers and lakes at block scale: a river is segments between cell centres, so a 6-block one stays narrow.

use super::{WaterCell, WorldMap, NEIGHBOURS, NO_FLOW};

// Straight pieces a river's curve between two cells is measured as.
const CURVE_PIECES: usize = 8;

#[derive(Debug, Copy, Clone, PartialEq)]
pub struct RiverHit {
    /// Blocks from the river's centre line.
    pub distance: f32,
    pub width: f32,
    /// Height of the water's surface there.
    pub surface: f32,
    /// Height of the riverbed at the centre line.
    pub bed: f32,
    /// How deep the water is at the centre line, not counting the column of a fall's lip.
    pub depth: f32,
    /// Blocks the stretch's water falls for each block along it.
    pub grade: f32,
}

// Points along each stretch between two cells (every few blocks) where a river's water level is worked out.
pub(super) const PROFILE_POINTS: usize = 8;
// A stretch falling this much a block on average, along its cell, runs in treads and falls, see `stairs`.
const STAIR_GRADE: f32 = 0.2;
const TREAD_DROP: f32 = 4.0;
// A drop between two profile points this big is a fall, and its lip a step.
const FALL_MIN: f32 = 5.0;
// Two falls closer than this many blocks along a river are one: the shelf between them is a column or two of water.
const MIN_TREAD: f32 = 4.0;
// How many blocks before its lip a fall's bed steps down to the lower tread: the sheet is this thick, which a coarse LOD's cells still hit.
const SHEET_THICKNESS: f32 = 4.0;
// Points an interval is looked at in for its lip.
const LIP_SEARCH: usize = 16;
// How many cells on a river is followed to the still water it ends in.
const SINK_HOPS: usize = 400;
// A river into a lake ends where its water would stand this far under the lake: a river can't rise to feed it.
const UNDER_LAKE: f32 = 1.0;
// How far a river's level may sit over the lake or sea it enters (`MOUTH_SLOPE`), and how far over is lowered.
const MOUTH_SLOPE: f32 = 0.05;
const MOUTH_DROP: f32 = 8.0;
// The most, in blocks, a river is dug under the ground at its middle to stay under its banks.
const MAX_CUT: f64 = 6.0;
// Steps along a stretch a river into a lake looks for the shore in.
const SHORE_STEPS: usize = 60;
// How far, in cells, a river runs on past the centre of the water it drains into.
const MOUTH_REACH: f64 = 0.75;
// How many cells back from its mouth a river is brought down to the water it runs into.
const MOUTH_CELLS: usize = 6;
// How steeply, in blocks of height a block, a river comes down from the lake it leaves.
const OUTLET_SLOPE: f32 = 0.25;

/// How far a river's water lies under the ground beside it, up to a block, less for narrow streams.
pub(super) fn freeboard(width: f32) -> f32 {
    (width * 0.25).clamp(0.2, 1.0)
}

/// `WorldMap::still_beside`, from layers of water kinds and surfaces `dim` cells across.
pub(super) fn still_beside(dim: usize, kind: &[u8], surface: &[f32], i: usize) -> f32 {
    let dim = dim as i64;
    let (x, z) = (i as i64 % dim, i as i64 / dim);
    NEIGHBOURS
        .iter()
        .map(|&(dx, dz)| (x + dx, z + dz))
        .filter(|&(nx, nz)| (0..dim).contains(&nx) && (0..dim).contains(&nz))
        .map(|(nx, nz)| (nz * dim + nx) as usize)
        .filter(|&n| {
            matches!(
                WaterCell::from_u8(kind[n]),
                WaterCell::Lake | WaterCell::Ocean
            )
        })
        .map(|n| surface[n])
        .fold(f32::MIN, f32::max)
}

/// How deep, in blocks, a river `width` blocks across is.
pub(crate) fn depth_for_width(width: f32) -> f32 {
    // depth grows with width the way `river_depth` does with `river_width`, near enough
    (0.6 + (width - 1.2).max(0.0) / 3.0).min(12.0)
}

// A steep stretch's levels as treads and falls: groups of points held at their lowest within `TREAD_DROP`.
fn stairs(data: &mut [f32; PROFILE_POINTS + 1], cell: f32) {
    if (data[0] - data[PROFILE_POINTS]) / cell < STAIR_GRADE {
        return;
    }
    let from = *data;
    let mut a = 1;
    while a <= PROFILE_POINTS {
        let mut b = a;
        while b < PROFILE_POINTS && from[a] - from[b + 1] <= TREAD_DROP {
            b += 1;
        }
        data[a..=b].fill(from[b]);
        a = b + 1;
    }
}

/// A river's course between two cells: a smooth curve through their centres, see `river_tangents`.
#[derive(Debug, Copy, Clone)]
pub(super) struct Stretch {
    from: usize,
    to: usize,
    a: (f64, f64),
    b: (f64, f64),
    m0: [f64; 2],
    m1: [f64; 2],
    width: f32,
    end_width: f32,
    into_river: bool,
}

impl Stretch {
    /// The curve `t` of the way along, 0..1.
    pub(super) fn point(&self, t: f64) -> (f64, f64) {
        let (t2, t3) = (t * t, t * t * t);
        let (h00, h10, h01, h11) = (
            2.0 * t3 - 3.0 * t2 + 1.0,
            t3 - 2.0 * t2 + t,
            -2.0 * t3 + 3.0 * t2,
            t3 - t2,
        );
        (
            h00 * self.a.0 + h10 * self.m0[0] + h01 * self.b.0 + h11 * self.m1[0],
            h00 * self.a.1 + h10 * self.m0[1] + h01 * self.b.1 + h11 * self.m1[1],
        )
    }

    pub(super) fn width_at(&self, t: f64) -> f32 {
        self.width + (self.end_width - self.width) * t as f32
    }
}

/// Each river stretch's water level every few blocks along it, see `PROFILE_POINTS`.
#[derive(Default)]
pub struct RiverProfiles {
    // the stretch's profile in `data` by the cell it starts in
    index: Vec<u32>,
    data: Vec<[f32; PROFILE_POINTS + 1]>,
    // by interval of each profile, where in it the water falls from one point's level to the next's, 0..1, or NaN
    lips: Vec<[f32; PROFILE_POINTS]>,
    // how far along the stretch, 0..1, a river into a lake reaches: its curve runs past the shore, leaving a stub
    ends: Vec<f32>,
    stretches: Vec<Stretch>,
    // the course's points `CURVE_PIECES` ways along it, which `river_hits` joins with straight pieces
    curves: Vec<[(f64, f64); CURVE_PIECES + 1]>,
    // by map cell, the stretches that reach into it, see `index`: `near[near_start[cell]..near_start[cell + 1]]`
    near_start: Vec<u32>,
    near: Vec<u32>,
    // each stretch's river: the head of the widest-feeder run it's in, so a tributary is its own river
    stem: Vec<u32>,
}

impl RiverProfiles {
    const NONE: u32 = u32::MAX;

    /// How far along the stretch from `cell`, 0..1, its river reaches, see `ends`.
    fn end(&self, cell: usize) -> f32 {
        self.ends[self.index[cell] as usize]
    }

    fn grade(&self, cell: usize) -> f32 {
        let n = self.index[cell] as usize;
        let (s, levels) = (&self.stretches[n], &self.data[n]);
        let chord = ((s.b.0 - s.a.0).powi(2) + (s.b.1 - s.a.1).powi(2)).sqrt() as f32;
        (levels[0] - levels[PROFILE_POINTS]) / chord.max(1.0)
    }

    pub(super) fn course(&self, cell: usize) -> Option<(f32, [f32; PROFILE_POINTS + 1], Stretch)> {
        let n = *self.index.get(cell).filter(|&&n| n != Self::NONE)? as usize;
        Some((self.ends[n], self.data[n], self.stretches[n]))
    }

    /// Where each river's water falls: the lip's position on the stretch's curve, the drop and the level above it.
    pub fn falls(&self) -> Vec<(f64, f64, f32, f32)> {
        let mut out = Vec::new();
        for (n, lips) in self.lips.iter().enumerate() {
            for (k, lip) in lips.iter().enumerate().filter(|(_, l)| !l.is_nan()) {
                let t = (k as f64 + *lip as f64) / PROFILE_POINTS as f64;
                let (x, z) = self.stretches[n].point(t);
                let data = &self.data[n];
                out.push((x, z, data[k] - data[k + 1], data[k]));
            }
        }
        out
    }

    /// The level `blocks` along the stretch that starts in `cell`, which may be further than its end, on the stretch after it,
    /// if a lip lies between: a fall's bed steps down before it, but a rapid, which only runs down a ramp, keeps its own.
    fn level_ahead(&self, cell: usize, t: f32, blocks: f32) -> f32 {
        let chord = |n: usize| {
            let s = &self.stretches[n];
            ((s.b.0 - s.a.0).powi(2) + (s.b.1 - s.a.1).powi(2)).sqrt() as f32
        };
        // whether stretch `n` has a lip from `from` to `to`, as fractions of it
        let lip_in = |n: usize, from: f32, to: f32| {
            let points = PROFILE_POINTS as f32;
            self.lips.get(n).is_some_and(|lips| {
                lips.iter().enumerate().any(|(k, &lip)| {
                    let at = (k as f32 + lip) / points;
                    !lip.is_nan() && at >= from && at < to
                })
            })
        };
        let n = self.index[cell] as usize;
        let t_end = t + blocks / chord(n).max(1.0);
        if t_end <= 1.0 {
            return self.level(cell, if lip_in(n, t, t_end) { t_end } else { t });
        }
        let next = self.index.get(self.stretches[n].to).filter(|&&m| m != Self::NONE);
        let Some(&m) = next else {
            return self.level(cell, if lip_in(n, t, 1.0) { 1.0 } else { t });
        };
        let into = ((t_end - 1.0) * chord(n) / chord(m as usize).max(1.0)).min(1.0);
        if lip_in(n, t, 1.0) || lip_in(m as usize, 0.0, into) {
            self.level(self.stretches[n].to, into)
        } else {
            self.level(cell, t)
        }
    }

    fn level(&self, cell: usize, t: f32) -> f32 {
        let n = self.index[cell] as usize;
        let profile = &self.data[n];
        let at = t.clamp(0.0, 1.0) * PROFILE_POINTS as f32;
        let k = (at as usize).min(PROFILE_POINTS - 1);
        let mut along = at - k as f32;
        if let Some(&lip) = self
            .lips
            .get(n)
            .map(|lips| &lips[k])
            .filter(|l| !l.is_nan())
        {
            // a step, not a ramp, so no column stands at a level between the two treads
            along = f32::from(along >= lip);
        }
        profile[k] + (profile[k + 1] - profile[k]) * along
    }

    /// Lists each stretch in every cell its water, banks and valley reach: the bend's cells, plus `margin` blocks.
    pub fn index(&mut self, map: &WorldMap, margin: f64) {
        self.stem = self.stems();
        self.curves = self
            .stretches
            .iter()
            .map(|s| std::array::from_fn(|k| s.point(k as f64 / CURVE_PIECES as f64)))
            .collect();
        let (dim, cell) = (map.dim() as i64, map.config.map_cell as f64);
        let cells_of = |s: &Stretch| {
            let reach = super::source::river_reach(s.width.max(s.end_width)) as f64 + cell + margin;
            let (lo, hi) = (
                map.to_cell(s.a.0.min(s.b.0) - reach, s.a.1.min(s.b.1) - reach),
                map.to_cell(s.a.0.max(s.b.0) + reach, s.a.1.max(s.b.1) + reach),
            );
            let span = |a: f64, b: f64| (a.round() as i64).max(0)..=(b.round() as i64).min(dim - 1);
            (span(lo.0, hi.0), span(lo.1, hi.1))
        };
        let mut count = vec![0u32; (dim * dim) as usize + 1];
        for s in &self.stretches {
            let (xs, zs) = cells_of(s);
            for z in zs {
                for x in xs.clone() {
                    count[(z * dim + x) as usize + 1] += 1;
                }
            }
        }
        for i in 1..count.len() {
            count[i] += count[i - 1];
        }
        let mut next = count.clone();
        self.near = vec![0; *count.last().unwrap() as usize];
        for (n, s) in self.stretches.iter().enumerate() {
            let (xs, zs) = cells_of(s);
            for z in zs {
                for x in xs.clone() {
                    let slot = &mut next[(z * dim + x) as usize];
                    self.near[*slot as usize] = n as u32;
                    *slot += 1;
                }
            }
        }
        self.near_start = count;
    }

    // Each stretch's river, see `stem`: it continues the river it runs into if the widest feeder, else heads its own.
    fn stems(&self) -> Vec<u32> {
        let next = |n: usize| {
            let to = self.index[self.stretches[n].to];
            (to != Self::NONE).then_some(to as usize)
        };
        let mut widest = vec![u32::MAX; self.stretches.len()];
        for n in 0..self.stretches.len() {
            if let Some(m) = next(n) {
                let width = |k: u32| self.stretches[k as usize].width;
                if widest[m] == u32::MAX || width(n as u32) > width(widest[m]) {
                    widest[m] = n as u32;
                }
            }
        }
        let mut stem = vec![u32::MAX; self.stretches.len()];
        for start in 0..self.stretches.len() {
            // down the river until a stretch whose river is known, or that heads its own
            let mut path = vec![start];
            let found = loop {
                let n = *path.last().unwrap();
                if stem[n] != u32::MAX {
                    break stem[n];
                }
                match next(n) {
                    Some(m) if widest[m] == n as u32 && path.len() <= self.stretches.len() => {
                        path.push(m)
                    }
                    _ => break n as u32,
                }
            };
            for n in path {
                stem[n] = found;
            }
        }
        stem
    }

    /// The stretches that can reach into map cell `cell`, see `index`.
    pub fn near(&self, cell: usize) -> &[u32] {
        match self.near_start.get(cell..cell + 2) {
            Some(&[from, to]) => &self.near[from as usize..to as usize],
            _ => &[],
        }
    }

    /// Width bound for adjacent columns, and whether a clipped mouth needs a direct check.
    pub(super) fn neighbour_bounds(&self, cell: usize) -> (f32, bool) {
        self.near(cell)
            .iter()
            .fold((0.0f32, false), |(width, mouth), &n| {
                let n = n as usize;
                let s = self.stretches[n];
                (
                    width.max((s.width - s.end_width).abs() * 0.5),
                    mouth || self.ends[n] < 1.0,
                )
            })
    }
}

impl WorldMap {
    /// The highest lake or sea level of any cell round cell `i`, or far under any ground if none.
    pub(super) fn still_beside(&self, i: usize) -> f32 {
        still_beside(self.dim(), &self.water_kind, &self.water_surface, i)
    }

    pub(super) fn downstream(&self, cx: usize, cz: usize) -> Option<(usize, usize)> {
        match self.down[self.index(cx, cz)] {
            NO_FLOW => None,
            d => {
                let (dx, dz) = NEIGHBOURS[d as usize];
                Some(((cx as i64 + dx) as usize, (cz as i64 + dz) as usize))
            }
        }
    }

    /// The way each river cell's water leaves it, blending in and out directions so rivers curve; zero with no river.
    pub fn river_tangents(&self) -> Vec<[f32; 2]> {
        let dim = self.dim();
        let direction = |i: usize| -> Option<[f32; 2]> {
            let d = self.down[i];
            if d == NO_FLOW {
                return None;
            }
            let (dx, dz) = NEIGHBOURS[d as usize];
            let len = ((dx * dx + dz * dz) as f32).sqrt();
            Some([dx as f32 / len, dz as f32 / len])
        };
        // the biggest river cell running into each cell
        let mut main_up = vec![usize::MAX; self.height.len()];
        for i in (0..self.height.len()).filter(|&i| self.river_width[i] > 0.0) {
            if let Some((dx, dz)) = self.downstream(i % dim, i / dim) {
                let d = self.index(dx, dz);
                if main_up[d] == usize::MAX || self.flow[i] > self.flow[main_up[d]] {
                    main_up[d] = i;
                }
            }
        }
        (0..self.height.len())
            .map(|i| {
                if self.river_width[i] <= 0.0 {
                    return [0.0, 0.0];
                }
                let out = direction(i).unwrap_or([1.0, 0.0]);
                let into = (main_up[i] != usize::MAX)
                    .then(|| direction(main_up[i]))
                    .flatten()
                    .unwrap_or(out);
                let sum = [out[0] + into[0], out[1] + into[1]];
                let len = (sum[0] * sum[0] + sum[1] * sum[1]).sqrt();
                if len < 1e-3 {
                    out
                } else {
                    [sum[0] / len, sum[1] / len]
                }
            })
            .collect()
    }

    /// The river whose water or banks are nearest (`x`, `z`), if one is within a few cells.
    pub fn river_at(&self, profiles: &RiverProfiles, x: f64, z: f64) -> Option<RiverHit> {
        self.river_hits(profiles, x, z)[0]
    }

    /// The lake cell draining into cell (`cx`, `cz`), or into a dry cell draining into it; the river starts below the rim
    pub(super) fn outlet_lake(&self, cx: usize, cz: usize) -> Option<(usize, usize)> {
        let kind = |(x, z): (usize, usize)| self.water_kind[self.index(x, z)];
        self.feeders(cx, cz).find_map(|u| {
            if kind(u) == WaterCell::Lake as u8 {
                Some(u)
            } else if kind(u) == WaterCell::None as u8 {
                self.feeders(u.0, u.1)
                    .find(|&w| kind(w) == WaterCell::Lake as u8)
            } else {
                None
            }
        })
    }

    pub(super) fn feeders(&self, x: usize, z: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        let dim = self.dim() as i64;
        NEIGHBOURS
            .iter()
            .map(move |&(nx, nz)| (x as i64 + nx, z as i64 + nz))
            .filter(move |&(ux, uz)| (0..dim).contains(&ux) && (0..dim).contains(&uz))
            .map(|(ux, uz)| (ux as usize, uz as usize))
            .filter(move |&(ux, uz)| self.downstream(ux, uz) == Some((x, z)))
    }

    /// The course from river cell `i` to the one it drains into, if it has one.
    pub(super) fn stretch(&self, tangents: &[[f32; 2]], i: usize) -> Option<Stretch> {
        let dim = self.dim();
        let (cx, cz) = (i % dim, i / dim);
        let width = self.river_width[i];
        if width <= 0.0 {
            return None;
        }
        let (dx, dz) = self.downstream(cx, cz)?;
        let j = self.index(dx, dz);
        // a river runs on into the lake or sea at its mouth, at its own width
        let into_river = self.water_kind[j] == WaterCell::River as u8;
        let end_width = if into_river {
            self.river_width[j]
        } else {
            width
        };
        let (mut a, mut b) = (self.cell_centre(cx, cz), self.cell_centre(dx, dz));
        // whether a lake drains into this cell: the river is its outlet, and starts at the lake
        let outlet = self.outlet_lake(cx, cz);
        let (sx, sz) = (b.0 - a.0, b.1 - a.1);
        let mut length = (sx * sx + sz * sz).sqrt();
        let along = [(sx / length) as f32, (sz / length) as f32];
        // a river runs on past the centre of the lake or sea cell it drains into, which may be land, to reach real water
        let extra = self.config.map_cell as f64 * MOUTH_REACH;
        if !into_river {
            b = (b.0 + along[0] as f64 * extra, b.1 + along[1] as f64 * extra);
            length += extra;
        }
        if let Some((ux, uz)) = outlet {
            // from the middle of the lake cell that drains into it, so the river starts in the lake's water, not short on the rim
            let from = self.cell_centre(ux, uz);
            length += ((a.0 - from.0).powi(2) + (a.1 - from.1).powi(2)).sqrt();
            a = from;
        }
        let t0 = tangents[i];
        let t1 = if into_river { tangents[j] } else { along };
        Some(Stretch {
            from: i,
            to: j,
            a,
            b,
            m0: [t0[0] as f64 * length, t0[1] as f64 * length],
            m1: [t1[0] as f64 * length, t1[1] as f64 * length],
            width,
            end_width,
            into_river,
        })
    }

    /// Water levels as the map has them, straight between each stretch's cells, before `build_river_profiles`.
    pub fn flat_river_profiles(&self, tangents: &[[f32; 2]]) -> RiverProfiles {
        let mut profiles = RiverProfiles {
            index: vec![RiverProfiles::NONE; self.height.len()],
            ..RiverProfiles::default()
        };
        for i in 0..self.height.len() {
            let Some(stretch) = self.stretch(tangents, i) else {
                continue;
            };
            profiles.stretches.push(stretch);
            let end = if stretch.into_river {
                self.water_surface[stretch.to]
            } else {
                self.water_surface[i]
            };
            let start = self.water_surface[i];
            let mut data = [0.0; PROFILE_POINTS + 1];
            for (k, level) in data.iter_mut().enumerate() {
                *level = start + (end - start) * k as f32 / PROFILE_POINTS as f32;
            }
            profiles.index[i] = profiles.data.len() as u32;
            profiles.data.push(data);
            profiles.ends.push(1.0);
        }
        profiles.index(self, 0.0);
        profiles
    }

    /// Each stretch's water level every few blocks, held under the lowest ground round it and never rising downstream.
    pub fn build_river_profiles(
        &self,
        tangents: &[[f32; 2]],
        ground: &(dyn Fn(f64, f64) -> f64 + Sync),
        centre: &(dyn Fn(f64, f64) -> (f64, f64) + Sync),
        in_still_water: &(dyn Fn(f64, f64) -> bool + Sync),
    ) -> RiverProfiles {
        let dim = self.dim();
        let stretches: Vec<Stretch> = (0..self.height.len())
            .filter_map(|i| self.stretch(tangents, i))
            .collect();
        // how high the ground allows the water at each point along each stretch
        let mut caps: Vec<[f32; PROFILE_POINTS + 1]> =
            vec![[0.0; PROFILE_POINTS + 1]; stretches.len()];
        let threads = super::worker_threads();
        let per_thread = stretches.len().div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            for (chunk, out) in stretches
                .chunks(per_thread)
                .zip(caps.chunks_mut(per_thread))
            {
                scope.spawn(move || {
                    for (stretch, cap) in chunk.iter().zip(out.iter_mut()) {
                        for (k, level) in cap.iter_mut().enumerate() {
                            let t = k as f64 / PROFILE_POINTS as f64;
                            let width = stretch.width_at(t);
                            let (x, z) = centre(stretch.point(t).0, stretch.point(t).1);
                            let reach = width as f64 / 2.0 + 1.0;
                            let middle = ground(x, z);
                            let mut lowest = middle;
                            for (dx, dz) in
                                [(reach, 0.0), (-reach, 0.0), (0.0, reach), (0.0, -reach)]
                            {
                                lowest = lowest.min(ground(x + dx, z + dz));
                            }
                            // a bank much lower than the middle doesn't dig the river in: the water stands over it and the bank is built up
                            *level = lowest.max(middle - MAX_CUT) as f32 - freeboard(width);
                        }
                    }
                });
            }
        });
        // a river leaving a lake starts at the lake's level and comes down through the rim, so no bank parts the waters
        let cell_blocks = self.config.map_cell as f32;
        let mut from_lake = vec![false; stretches.len()];
        for (n, stretch) in stretches.iter().enumerate() {
            let (cx, cz) = (stretch.from % dim, stretch.from / dim);
            let Some((fx, fz)) = self.outlet_lake(cx, cz) else {
                continue;
            };
            let feeder = self.index(fx, fz);
            // the lake's water is a whole block, floored: the river's never lies in a block over it
            let top = self.water_surface[feeder].floor();
            from_lake[n] = true;
            for (k, level) in caps[n].iter_mut().enumerate() {
                let back = k as f32 / PROFILE_POINTS as f32 * cell_blocks;
                *level = level.max(top - back * OUTLET_SLOPE).min(top);
            }
        }
        let at: std::collections::HashMap<usize, usize> = stretches
            .iter()
            .enumerate()
            .map(|(n, s)| (s.from, n))
            .collect();
        // the surface of the lake the river ends in, the only still water that can stand over ground the river runs on
        let into_lake: Vec<Option<f32>> = (0..stretches.len())
            .map(|n| {
                let mut end = stretches[n];
                for _ in 0..SINK_HOPS {
                    let kind = self.water_kind[end.to];
                    if kind == WaterCell::Lake as u8 || kind == WaterCell::Ocean as u8 {
                        return (kind == WaterCell::Lake as u8).then(|| self.water_surface[end.to]);
                    }
                    match at.get(&end.to) {
                        Some(&next) => end = stretches[next],
                        None => return None,
                    }
                }
                None
            })
            .collect();
        // a river into a lake is held at the lake's level where its valley floor (`valley_floor`) dips under it
        for (n, lake) in into_lake.iter().enumerate() {
            if let Some(lake) = lake {
                for cap in caps[n].iter_mut() {
                    *cap = cap.max(lake - UNDER_LAKE * 0.5);
                }
            }
        }
        // a river runs down to the lake or sea it drains into over its last few cells; one far above ends in a cliff or fall
        for n in 0..stretches.len() {
            let mut hops = 0;
            let mut end = stretches[n];
            let (still, surface) = loop {
                let to = end.to;
                if self.water_kind[to] == WaterCell::Lake as u8
                    || self.water_kind[to] == WaterCell::Ocean as u8
                {
                    break (true, self.water_surface[to]);
                }
                hops += 1;
                match at.get(&to) {
                    Some(&next) if hops < MOUTH_CELLS => end = stretches[next],
                    _ => break (false, 0.0),
                }
            };
            if !still {
                continue;
            }
            let cell = self.config.map_cell as f32;
            for (k, level) in caps[n].iter_mut().enumerate() {
                // blocks back from the mouth: the cells between, and what's left of this stretch
                let back = (hops as f32 + 1.0 - k as f32 / PROFILE_POINTS as f32) * cell - cell;
                let ramp = surface + back.max(0.0) * MOUTH_SLOPE;
                if *level - ramp <= MOUTH_DROP {
                    *level = level.min(ramp);
                }
            }
        }
        // a river never rises, so work from the sources down, each stretch downstream of all that run into it
        let mut inflow = vec![0u32; stretches.len()];
        for s in &stretches {
            if let Some(&next) = at.get(&s.to) {
                inflow[next] += 1;
            }
        }
        let mut ready: Vec<usize> = (0..stretches.len()).filter(|&n| inflow[n] == 0).collect();
        let mut envelope = vec![f32::MAX; stretches.len()];
        let mut profiles = RiverProfiles {
            index: vec![RiverProfiles::NONE; self.height.len()],
            data: vec![[0.0; PROFILE_POINTS + 1]; stretches.len()],
            ends: vec![1.0; stretches.len()],
            stretches: stretches.clone(),
            ..RiverProfiles::default()
        };
        // a river into a lake or sea ends, rounded, where land last gives way to water; low ground inland doesn't count
        for (n, stretch) in stretches.iter().enumerate() {
            let into = self.water_kind[stretch.to];
            if into != WaterCell::Lake as u8 && into != WaterCell::Ocean as u8 {
                continue;
            }
            let wet = |step: usize| {
                let t = step as f64 / SHORE_STEPS as f64;
                let (x, z) = centre(stretch.point(t).0, stretch.point(t).1);
                in_still_water(x, z)
            };
            if wet(SHORE_STEPS) {
                let shore = (0..=SHORE_STEPS)
                    .rev()
                    .find(|&step| !wet(step))
                    .unwrap_or(0);
                profiles.ends[n] = ((shore + 3) as f32 / SHORE_STEPS as f32).min(1.0);
            }
        }
        let mut order = Vec::with_capacity(stretches.len());
        while let Some(n) = ready.pop() {
            order.push(n);
            let stretch = stretches[n];
            let mut level = envelope[n];
            for (slot, cap) in profiles.data[n].iter_mut().zip(&caps[n]) {
                level = level.min(*cap);
                *slot = level;
            }
            profiles.index[stretch.from] = n as u32;
            if let Some(&next) = at.get(&stretch.to) {
                envelope[next] = envelope[next].min(level);
                inflow[next] -= 1;
                if inflow[next] == 0 {
                    ready.push(next);
                }
            }
        }
        // a stream into a river comes down to its level over its last cells, so its water isn't left standing over it
        let mut feeders: Vec<Vec<usize>> = vec![Vec::new(); stretches.len()];
        for (n, stretch) in stretches.iter().enumerate() {
            if let Some(&next) = at.get(&stretch.to) {
                feeders[next].push(n);
            }
        }
        let cell = self.config.map_cell as f32;
        for next in 0..stretches.len() {
            let target = profiles.data[next][0];
            // the widest feeder is the river itself running on, which already comes down to its own next stretch
            let main = feeders[next]
                .iter()
                .copied()
                .max_by(|&a, &b| stretches[a].width.total_cmp(&stretches[b].width));
            let mut level: Vec<(usize, f32)> = feeders[next]
                .iter()
                .filter(|&&feeder| Some(feeder) != main)
                .map(|&feeder| (feeder, 0.0))
                .collect();
            let mut hops = 0;
            while !level.is_empty() && hops < MOUTH_CELLS {
                let mut up = Vec::new();
                for (n, run) in level {
                    // one that leaves a lake keeps the lake's level at its start
                    if from_lake[n] {
                        continue;
                    }
                    let mut lowered = false;
                    for (k, here) in profiles.data[n].iter_mut().enumerate() {
                        let back = run + (1.0 - k as f32 / PROFILE_POINTS as f32) * cell;
                        let ramp = target + back * MOUTH_SLOPE;
                        if *here > ramp && *here - ramp <= MOUTH_DROP {
                            *here = ramp;
                            lowered = true;
                        }
                    }
                    if lowered {
                        // lowered a point at a time, a stretch never rises again further down it
                        for k in 1..=PROFILE_POINTS {
                            profiles.data[n][k] = profiles.data[n][k].min(profiles.data[n][k - 1]);
                        }
                        up.extend(feeders[n].iter().map(|&f| (f, run + cell)));
                    }
                }
                level = up;
                hops += 1;
            }
        }
        // streams lowered toward a river further on may now end under the one they run into: it comes down with them
        for &n in &order {
            if let Some(&next) = at.get(&stretches[n].to) {
                let end = profiles.data[n][PROFILE_POINTS];
                for level in profiles.data[next].iter_mut() {
                    *level = level.min(end);
                }
            }
        }
        // the next stretch can start lower than the last ends: both are one point, so upstream ends drop to the shared level
        for &n in order.iter().rev() {
            if let Some(&next) = at.get(&stretches[n].to) {
                profiles.data[n][PROFILE_POINTS] = profiles.data[next][0];
            }
        }
        for (n, lake) in into_lake.iter().enumerate() {
            if let Some(k) = lake.and_then(|lake| {
                (0..=PROFILE_POINTS).find(|&k| profiles.data[n][k] < lake - UNDER_LAKE)
            }) {
                profiles.ends[n] = profiles.ends[n].min(k as f32 / PROFILE_POINTS as f32);
            }
        }
        for data in profiles.data.iter_mut() {
            stairs(data, cell_blocks);
        }
        // a fall's lip is where the ground falls most in its interval, if it falls a block or more at once
        let interval = cell_blocks / PROFILE_POINTS as f32;
        let mut all_lips = vec![[f32::NAN; PROFILE_POINTS]; stretches.len()];
        std::thread::scope(|scope| {
            for ((chunk, data), lips) in stretches
                .chunks(per_thread)
                .zip(profiles.data.chunks_mut(per_thread))
                .zip(all_lips.chunks_mut(per_thread))
            {
                scope.spawn(move || {
                    for ((stretch, profile), lips) in chunk.iter().zip(data).zip(lips) {
                        let data = *profile;
                        for (k, lip) in lips.iter_mut().enumerate() {
                            if data[k] - data[k + 1] < FALL_MIN {
                                continue;
                            }
                            let at = |j: usize| {
                                let t = (k as f64 + j as f64 / LIP_SEARCH as f64)
                                    / PROFILE_POINTS as f64;
                                let (x, z) = centre(stretch.point(t).0, stretch.point(t).1);
                                ground(x, z)
                            };
                            let (mut best, mut most) = (LIP_SEARCH / 2, 1.0);
                            let mut last = at(0);
                            for j in 0..LIP_SEARCH {
                                let next = at(j + 1);
                                if last - next > most {
                                    (best, most) = (j, last - next);
                                }
                                last = next;
                            }
                            *lip = (best as f32 + 0.5) / LIP_SEARCH as f32;
                        }
                        // two falls with less than a tread between them are one: the level between goes down to the lower
                        for k in 0..PROFILE_POINTS - 1 {
                            if lips[k].is_nan() || lips[k + 1].is_nan() {
                                continue;
                            }
                            let gap =
                                ((k + 1) as f32 + lips[k + 1] - (k as f32 + lips[k])) * interval;
                            if gap < MIN_TREAD {
                                profile[k + 1] = profile[k + 2];
                                lips[k + 1] = f32::NAN;
                            }
                        }
                    }
                });
            }
        });
        profiles.lips = all_lips;
        profiles
    }

    /// The two nearest rivers' water or banks: the nearest and the nearest of another river, so a joiner isn't short
    pub fn river_hits(&self, profiles: &RiverProfiles, x: f64, z: f64) -> [Option<RiverHit>; 2] {
        let (u, v) = self.to_cell(x, z);
        let max = self.dim() as f64 - 1.0;
        let cell = self.index(
            u.round().clamp(0.0, max) as usize,
            v.round().clamp(0.0, max) as usize,
        );
        // each stretch near the point, as (margin, hit, its river)
        let mut found: Vec<(f32, RiverHit, u32)> = Vec::new();
        {
            for &n in profiles.near(cell) {
                let stretch = profiles.stretches[n as usize];
                let i = stretch.from;
                // too far from the line between its cells for any of its curve, a cell off that at most, to reach the point
                let reach = super::source::river_reach(stretch.width.max(stretch.end_width)) as f64
                    + self.config.map_cell as f64;
                let (ex, ez) = (stretch.b.0 - stretch.a.0, stretch.b.1 - stretch.a.1);
                let f = (((x - stretch.a.0) * ex + (z - stretch.a.1) * ez)
                    / (ex * ex + ez * ez).max(1e-9))
                .clamp(0.0, 1.0);
                let (qx, qz) = (stretch.a.0 + ex * f - x, stretch.a.1 + ez * f - z);
                if qx * qx + qz * qz > reach * reach {
                    continue;
                }
                // the curve as short straight pieces, and the nearest point on them
                let (mut best_d2, mut best_t) = (f64::MAX, 0.0);
                let curve = &profiles.curves[n as usize];
                let mut last = curve[0];
                for (k, &next) in curve.iter().enumerate().skip(1) {
                    let (ex, ez) = (next.0 - last.0, next.1 - last.1);
                    let len2 = (ex * ex + ez * ez).max(1e-9);
                    let f = (((x - last.0) * ex + (z - last.1) * ez) / len2).clamp(0.0, 1.0);
                    let (qx, qz) = (last.0 + ex * f - x, last.1 + ez * f - z);
                    let d2 = qx * qx + qz * qz;
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_t = (k as f64 - 1.0 + f) / CURVE_PIECES as f64;
                    }
                    last = next;
                }
                // a river into a lake stops at its shore, with a rounded end, not on over the land past it
                let end = profiles.end(i) as f64;
                // a river that ends before this stretch begins has none of it
                if end <= 0.0 {
                    continue;
                }
                if best_t > end {
                    let (ex, ez) = stretch.point(end);
                    best_d2 = (x - ex) * (x - ex) + (z - ez) * (z - ez);
                    best_t = end;
                    // and no banks round that end: they would be a bar across the mouth
                    let half = stretch.width_at(end) as f64 / 2.0;
                    if best_d2 > half * half {
                        continue;
                    }
                }
                let distance = best_d2.sqrt() as f32;
                let surface = profiles.level(i, best_t as f32);
                // the bed steps down before the water does, so at a lip the water stands in a column down to the lower tread's bed: the sheet of the fall
                let ahead = profiles.level_ahead(i, best_t as f32, SHEET_THICKNESS);
                let width = stretch.width_at(best_t);
                // nearest the water first, not the centre line, so a wide river wins over a narrow one
                let margin = distance - width / 2.0;
                // a ford is shallow however wide the river is there
                let depth = if self.ford[i] == 1 {
                    0.9
                } else {
                    depth_for_width(width)
                };
                let hit = RiverHit {
                    distance,
                    width,
                    surface,
                    bed: surface.min(ahead) - depth,
                    depth,
                    grade: profiles.grade(i),
                };
                found.push((margin, hit, profiles.stem[n as usize]));
            }
        }
        let nearest = found.iter().min_by(|a, b| a.0.total_cmp(&b.0)).copied();
        let Some((_, first, river)) = nearest else {
            return [None, None];
        };
        // not another stretch of the same river: a wide one's reach over several of them
        let other = found
            .iter()
            .filter(|s| s.2 != river)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|s| s.1);
        [Some(first), other]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worldmap::WorldConfig;

    #[test]
    fn test_depth_follows_width() {
        assert!(depth_for_width(5.0) < depth_for_width(40.0));
        assert!(depth_for_width(500.0) <= 12.0);
    }

    #[test]
    fn test_a_right_angle_bend_turns_smoothly_not_in_a_kink() {
        let config = WorldConfig {
            size: 32 * 32,
            map_cell: 32,
            ..Default::default()
        };
        let mut map = WorldMap::empty(1, config);
        // east along row 10 to the corner at cell 15, then south down column 15
        let mut path: Vec<(usize, usize)> = (5..=15).map(|cx| (cx, 10)).collect();
        path.extend((11..=20).map(|cz| (15, cz)));
        for (n, &(cx, cz)) in path.iter().enumerate() {
            let i = map.index(cx, cz);
            map.river_width[i] = 6.0;
            map.water_kind[i] = WaterCell::River as u8;
            map.water_surface[i] = 460.0;
            map.flow[i] = 1.0 + n as f32;
            map.down[i] = match path.get(n + 1) {
                Some(&(nx, nz)) => NEIGHBOURS
                    .iter()
                    .position(|&d| d == (nx as i64 - cx as i64, nz as i64 - cz as i64))
                    .unwrap() as u8,
                None => NO_FLOW,
            };
        }
        let tangents = map.river_tangents();
        // at the corner the water runs south east, halfway between the two legs
        let corner = tangents[map.index(15, 10)];
        assert!(
            (corner[0] - 0.707).abs() < 0.01 && (corner[1] - 0.707).abs() < 0.01,
            "{corner:?}"
        );
        // and the way before and after it is nearly straight
        let before = tangents[map.index(12, 10)];
        assert!(before[0] > 0.99);
        // the curve still passes through the corner's centre, so the river keeps its course
        let (cx, cz) = map.cell_centre(15, 10);
        let profiles = map.flat_river_profiles(&tangents);
        assert!(map.river_at(&profiles, cx, cz).unwrap().distance < 0.01);
    }

    #[test]
    fn test_river_is_found_along_its_line_and_not_far_from_it() {
        let config = WorldConfig {
            size: 32 * 32,
            map_cell: 32,
            ..Default::default()
        };
        let mut map = WorldMap::empty(1, config);
        // a river running east along row 10, from cell 5 to cell 15
        for cx in 5..15 {
            let i = map.index(cx, 10);
            map.river_width[i] = 8.0;
            map.water_kind[i] = WaterCell::River as u8;
            map.water_surface[i] = 460.0;
            map.down[i] = 0;
        }
        let i = map.index(15, 10);
        map.water_kind[i] = WaterCell::Ocean as u8;
        let (x, z) = map.cell_centre(8, 10);
        let tangents = map.river_tangents();
        let profiles = map.flat_river_profiles(&tangents);
        let on = map.river_at(&profiles, x + 7.0, z + 3.0).unwrap();
        assert!((on.distance - 3.0).abs() < 1e-3 && on.width == 8.0);
        assert!(map.river_at(&profiles, x, z + 200.0).is_none());
    }

    #[test]
    fn test_a_river_never_rises_along_its_course() {
        for seed in [3, 5, 10] {
            let terrain = crate::worldmap::test_terrain(seed);
            let (map, (tangents, profiles)) = (terrain.map(), terrain.rivers());
            for i in 0..map.height.len() {
                let (Some(stretch), n) = (map.stretch(tangents, i), profiles.index[i]) else {
                    continue;
                };
                if n == RiverProfiles::NONE {
                    continue;
                }
                let levels = profiles.data[n as usize];
                assert!(
                    levels.windows(2).all(|w| w[1] <= w[0]),
                    "seed {seed} cell {i}: {levels:?}"
                );
                let next = profiles.index[stretch.to];
                if next != RiverProfiles::NONE {
                    let on = profiles.data[next as usize][0];
                    assert!(
                        (on - levels[PROFILE_POINTS]).abs() < 1e-3,
                        "seed {seed} cell {i} joins {on}: {levels:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_a_steep_run_becomes_treads_and_falls_that_stay_under_its_levels() {
        let steep = [100.0, 96.0, 92.0, 88.0, 84.0, 80.0, 76.0, 72.0, 68.0];
        let mut stairs_of = steep;
        stairs(&mut stairs_of, 32.0);
        assert_eq!((steep[0], steep[8]), (stairs_of[0], stairs_of[8]));
        for k in 0..PROFILE_POINTS {
            assert!(stairs_of[k] <= steep[k] && stairs_of[k + 1] <= stairs_of[k]);
        }
        // each point a step of its own here: every interval is a fall
        let falls = (0..PROFILE_POINTS)
            .filter(|&k| stairs_of[k] - stairs_of[k + 1] >= FALL_MIN)
            .count();
        assert!(falls >= 4, "{stairs_of:?}");
        // a gentle run is left as it was
        let gentle = [10.0, 9.5, 9.0, 8.5, 8.0, 7.5, 7.0, 6.5, 6.0];
        let mut same = gentle;
        stairs(&mut same, 32.0);
        assert_eq!(gentle, same);
    }

    #[test]
    fn test_the_water_steps_at_a_lip_and_runs_level_either_side() {
        let mut data = [50.0; PROFILE_POINTS + 1];
        data[3..].fill(40.0);
        let mut lips = [f32::NAN; PROFILE_POINTS];
        lips[2] = 0.5;
        let profiles = RiverProfiles {
            index: vec![0],
            data: vec![data],
            lips: vec![lips],
            ..RiverProfiles::default()
        };
        let at = |k: f32| profiles.level(0, k / PROFILE_POINTS as f32);
        assert_eq!((50.0, 40.0), (at(2.3), at(2.7)));
        // and no lip: the straight run between points
        assert_eq!(45.0, profiles_level_without_lips(&data, 2.5));
    }

    #[test]
    fn test_the_bed_steps_down_before_a_lip_on_the_next_stretch_too() {
        let stretch = |from, to, a: f64| Stretch {
            from,
            to,
            a: (a, 0.0),
            b: (a + 32.0, 0.0),
            m0: [0.0; 2],
            m1: [0.0; 2],
            width: 4.0,
            end_width: 4.0,
            into_river: false,
        };
        // a lip half way along the next stretch's first interval, which a sheet 4 blocks thick reaches back to
        let mut lower = [40.0; PROFILE_POINTS + 1];
        lower[0] = 50.0;
        let mut lips = [f32::NAN; PROFILE_POINTS];
        lips[0] = 0.5;
        let profiles = RiverProfiles {
            index: vec![0, 1, RiverProfiles::NONE],
            data: vec![[50.0; PROFILE_POINTS + 1], lower],
            lips: vec![[f32::NAN; PROFILE_POINTS], lips],
            stretches: vec![stretch(0, 1, 0.0), stretch(1, 2, 32.0)],
            ..RiverProfiles::default()
        };
        assert_eq!(50.0, profiles.level_ahead(0, 0.5, SHEET_THICKNESS));
        assert_eq!(40.0, profiles.level_ahead(0, 0.95, SHEET_THICKNESS));
        // and the last stretch's end has nothing past it
        assert_eq!(40.0, profiles.level_ahead(1, 0.95, SHEET_THICKNESS));
    }

    #[test]
    fn test_the_bed_keeps_to_the_level_down_a_rapid_with_no_lip() {
        // a ramp from 50 to 45 over the stretch, steeper than the sheet's two blocks over its thickness: no fall, so no step
        let data = std::array::from_fn(|k| 50.0 - 5.0 * k as f32 / PROFILE_POINTS as f32);
        let stretch = Stretch {
            from: 0,
            to: 1,
            a: (0.0, 0.0),
            b: (32.0, 0.0),
            m0: [0.0; 2],
            m1: [0.0; 2],
            width: 4.0,
            end_width: 4.0,
            into_river: false,
        };
        let profiles = RiverProfiles {
            index: vec![0, RiverProfiles::NONE],
            data: vec![data],
            lips: vec![[f32::NAN; PROFILE_POINTS]],
            stretches: vec![stretch],
            ..RiverProfiles::default()
        };
        assert_eq!(profiles.level(0, 0.4), profiles.level_ahead(0, 0.4, SHEET_THICKNESS));
        assert_eq!(profiles.level(0, 0.95), profiles.level_ahead(0, 0.95, SHEET_THICKNESS));
    }

    fn profiles_level_without_lips(data: &[f32; PROFILE_POINTS + 1], k: f32) -> f32 {
        let profiles = RiverProfiles {
            index: vec![0],
            data: vec![*data],
            ..RiverProfiles::default()
        };
        profiles.level(0, k / PROFILE_POINTS as f32)
    }
}
