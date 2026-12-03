// Samples terrain round rivers, lakes and coasts at block scale and counts what looks wrong, one `AUDIT` line a kind.
use std::sync::Arc;
use std::time::Instant;

use ochre_base::terrain_source::{TerrainSource, WaterKind};
use ochre_terrain::generate::region_store::{bed_top, water_block_top};
use ochre_world::worldmap::{WaterCell, WorldConfig, WorldMap, WorldTerrain, NEIGHBOURS};

// Every this many edge cells of each kind is looked at closely.
const PICK_EVERY: usize = 100;

#[derive(Default)]
struct Counts {
    windows: usize,
    wet: usize,
    walls: usize,
    tall_walls: usize,
    steps: usize,
    dry_near: usize,
    raised: usize,
    fine_walls: usize,
    fine_tall_walls: usize,
    fine_open_edges: usize,
}

// A window of columns round each of `picks`, counting walls of water, steps and raised banks.
fn audit(
    t: &WorldTerrain,
    map: &WorldMap,
    picks: &[usize],
    kind: WaterKind,
    fine: bool,
    marks: &mut Vec<(&'static str, f64, f64, f64)>,
) -> Counts {
    let dim = map.dim();
    let mut c = Counts {
        windows: picks.len(),
        ..Counts::default()
    };
    for &i in picks {
        let (x0, z0) = map.cell_centre(i % dim, i / dim);
        let (n, g) = (48i64, 4.0);
        let at = |x: i64, z: i64| (x0 + ((x - n / 2) as f64) * g, z0 + ((z - n / 2) as f64) * g);
        let s: Vec<_> = (0..n * n)
            .map(|q| {
                let (x, z) = at(q % n, q / n);
                t.sample(x, z)
            })
            .collect();
        for z in 1..n - 1 {
            for x in 1..n - 1 {
                let p = &s[(z * n + x) as usize];
                if p.water_kind == WaterKind::None {
                    let near = [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)]
                        .iter()
                        .any(|&(dx, dz)| s[((z + dz) * n + x + dx) as usize].water_kind == kind);
                    if near {
                        c.dry_near += 1;
                        let (wx, wz) = at(x, z);
                        c.raised += (p.height - map.height_at(wx, wz) as f64 > 2.0) as usize;
                    }
                    continue;
                }
                if p.water_kind != kind {
                    continue;
                }
                c.wet += 1;
                if fine && kind == WaterKind::River {
                    let (wx, wz) = at(x, z);
                    for (dx, dz) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                        let q = t.sample(wx + dx, wz + dz);
                        if q.water_kind == WaterKind::None {
                            let drop = p.water_surface as f64 - q.height;
                            if bed_top(q.height as f32, q.water_surface)
                                < water_block_top(p.water_surface)
                            {
                                c.fine_open_edges += 1;
                                if c.fine_open_edges <= 8 {
                                    marks.push(("open block edge", wx, wz, drop));
                                }
                            }
                            if drop > 1.5 {
                                c.fine_walls += 1;
                                c.fine_tall_walls += (drop > 6.0) as usize;
                                if c.fine_walls <= 8 {
                                    marks.push(("one-block wall", wx, wz, drop));
                                }
                            }
                        }
                    }
                }
                for (dx, dz) in [(1i64, 0i64), (0, 1)] {
                    let q = &s[((z + dz) * n + x + dx) as usize];
                    if q.water_kind == WaterKind::None {
                        let d = p.water_surface as f64 - q.height;
                        if (d > 1.5 && marks.len() < 8) || (d > 6.0 && c.tall_walls < 3) {
                            let (wx, wz) = at(x, z);
                            marks.push((if d > 6.0 { "tall wall" } else { "wall" }, wx, wz, d));
                        }
                        c.walls += (d > 1.5) as usize;
                        c.tall_walls += (d > 6.0) as usize;
                    } else if q.water_kind == kind
                        && (p.water_surface - q.water_surface).abs() >= 1.5
                    {
                        c.steps += 1;
                        if marks.len() < 16 && c.steps.is_multiple_of(8) {
                            let (wx, wz) = at(x, z);
                            marks.push((
                                "step",
                                wx,
                                wz,
                                (p.water_surface - q.water_surface) as f64,
                            ));
                        }
                    }
                }
            }
        }
    }
    c
}

// Every `PICK_EVERY`th cell of `kind` with a neighbour of another kind: its edge.
fn edge_picks(map: &WorldMap, kind: WaterCell) -> Vec<usize> {
    let dim = map.dim() as i64;
    (0..map.height.len())
        .filter(|&i| {
            map.water_kind[i] == kind as u8 && {
                let (x, z) = ((i as i64) % dim, (i as i64) / dim);
                NEIGHBOURS.iter().any(|&(dx, dz)| {
                    let (nx, nz) = (x + dx, z + dz);
                    (0..dim).contains(&nx)
                        && (0..dim).contains(&nz)
                        && map.water_kind[(nz * dim + nx) as usize] != kind as u8
                })
            }
        })
        .enumerate()
        .filter(|(n, _)| n % PICK_EVERY == PICK_EVERY - 1)
        .map(|(_, i)| i)
        .collect()
}

// Dry cells over 2 blocks under a neighbouring lake or sea level, where water would stand held only by cell edges.
fn uncontained(map: &WorldMap) -> usize {
    let dim = map.dim() as i64;
    let mut count = 0;
    for i in 0..map.height.len() {
        let kind = map.water_kind[i];
        if kind != WaterCell::Lake as u8 && kind != WaterCell::Ocean as u8 {
            continue;
        }
        let (x, z) = ((i as i64) % dim, (i as i64) / dim);
        for (dx, dz) in NEIGHBOURS {
            let (nx, nz) = (x + dx, z + dz);
            if !(0..dim).contains(&nx) || !(0..dim).contains(&nz) {
                continue;
            }
            let n = (nz * dim + nx) as usize;
            count += (map.water_kind[n] == WaterCell::None as u8
                && map.height[n] < map.water_surface[i] - 2.0) as usize;
        }
    }
    count
}

// `--banks`, in whole blocks over the top water block: a floating swimmer climbs out onto a bank this high (`CLIMB_OUT_SPEED`), then walks up a block a block.
const CLIMB: f64 = 1.0;
const WALK: f64 = 1.0;
// Upper ends of the bank height bins, in blocks over the surface; the last bin is everything over.
const BINS: [f64; 6] = [0.0, 1.0, 2.0, 3.0, 5.0, 8.0];
// Why a bank can't be climbed: `CAUSES[i]` names `Banks::causes[i]`.
const CAUSES: [&str; 4] = ["mountain", "canyon", "valley", "plain"];

#[derive(Default)]
struct Banks {
    edges: usize,
    climbable: usize,
    // the bank's height at the water's edge, and the most it rises within 3 blocks of it
    edge: [usize; 7],
    rise: [usize; 7],
    // edges within the window's middle, and of them those with a climbable edge at 0, 10 and 24 blocks
    inner: usize,
    near: [usize; 3],
    causes: [usize; 4],
    // blocks the map's smooth ground stands over the water at unclimbable edges, summed
    incision: f64,
}

fn bin(h: f64) -> usize {
    BINS.iter().position(|&b| h <= b).unwrap_or(BINS.len())
}

// Every edge between `kind` water and dry ground in a block-scale window round each pick, walked 3 blocks out.
fn banks(t: &WorldTerrain, map: &WorldMap, picks: &[usize], kind: WaterKind) -> Banks {
    let dim = map.dim();
    let mut b = Banks::default();
    let n = 96i64;
    for &i in picks {
        let (x0, z0) = map.cell_centre(i % dim, i / dim);
        let at = |x: i64, z: i64| ((x0 as i64 + x - n / 2) as f64, (z0 as i64 + z - n / 2) as f64);
        let s: Vec<_> = (0..n * n).map(|q| { let (x, z) = at(q % n, q / n); t.sample(x, z) }).collect();
        let get = |x: i64, z: i64| (0..n).contains(&x) && (0..n).contains(&z);
        let mut edges = Vec::new();
        for z in 0..n {
            for x in 0..n {
                let p = &s[(z * n + x) as usize];
                if p.water_kind != kind {
                    continue;
                }
                let surface = p.water_surface as f64;
                let top = water_block_top(p.water_surface) as f64;
                for (dx, dz) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                    let dry = |d: i64| get(x + dx * d, z + dz * d).then(|| &s[((z + dz * d) * n + x + dx * d) as usize]).filter(|q| q.water_kind == WaterKind::None);
                    let Some(first) = dry(1) else { continue };
                    let mut heights = vec![first.height.round() - top];
                    for d in 2..=3 {
                        match dry(d) { Some(q) => heights.push(q.height.round() - top), None => break }
                    }
                    let rise = heights.iter().copied().fold(f64::MIN, f64::max);
                    let ok = heights[0] <= CLIMB && heights.windows(2).all(|w| w[1] - w[0] <= WALK);
                    edges.push((x, z, ok));
                    b.edges += 1;
                    b.climbable += ok as usize;
                    b.edge[bin(heights[0])] += 1;
                    b.rise[bin(rise)] += 1;
                    if !ok {
                        let (wx, wz) = at(x, z);
                        let (u, v) = map.to_cell(wx, wz);
                        let c = map.index((u.round() as usize).min(dim - 1), (v.round() as usize).min(dim - 1));
                        let cause = if map.landform[c] == ochre_world::worldmap::landform::MOUNTAIN { 0 } else if map.canyon[c] != 0 { 1 } else if map.valley[c] != 0 { 2 } else { 3 };
                        b.causes[cause] += 1;
                        b.incision += map.height_at(wx, wz) as f64 - surface;
                    }
                }
            }
        }
        let ways_out: Vec<_> = edges.iter().filter(|e| e.2).collect();
        for &(x, z, ok) in edges.iter().filter(|e| (e.0 - n / 2).abs() < n / 4 && (e.1 - n / 2).abs() < n / 4) {
            b.inner += 1;
            let nearest = if ok { 0 } else { ways_out.iter().map(|w| (w.0 - x).pow(2) + (w.1 - z).pow(2)).min().unwrap_or(i64::MAX) };
            for (k, r) in [0i64, 10, 24].into_iter().enumerate() {
                b.near[k] += (nearest <= r * r) as usize;
            }
        }
    }
    b
}

fn main() {
    let seed: u64 = std::env::args().nth(1).expect("a seed").parse().unwrap();
    let fine = std::env::args().any(|arg| arg == "--fine");
    let bank_check = std::env::args().any(|arg| arg == "--banks");
    let start = Instant::now();
    let map = Arc::new(ochre_world::worldmap::generate(
        seed as _,
        ochre_world::worldmap::character::world_config(seed as _, WorldConfig::default()),
    ));
    println!("map {:.2?}", start.elapsed());
    let start = Instant::now();
    let t = WorldTerrain::new(map.clone());
    println!("terrain setup {:.2?}", start.elapsed());
    let dim = map.dim();
    let (mut deep, mut deep50) = (0, 0);
    let mut worst: Vec<(f64, f64, f64)> = Vec::new();
    for i in 0..dim * dim {
        if map.river_width[i] <= 0.0 {
            continue;
        }
        let (x, z) = map.cell_centre(i % dim, i / dim);
        // how far the river bed is cut under the ground without the river, at the deepest wet column near centre
        let mut cut = 0.0f64;
        for dz in (-48..=48).step_by(12) {
            for dx in (-48..=48).step_by(12) {
                let p = t.sample(x + dx as f64, z + dz as f64);
                if p.water_kind == WaterKind::River {
                    cut = cut.max(map.height_at(x + dx as f64, z + dz as f64) as f64 - p.height);
                }
            }
        }
        if cut > 25.0 && worst.len() < 4 {
            worst.push((x, z, cut));
        }
        deep += (cut > 14.0) as usize;
        deep50 += (cut > 25.0) as usize;
    }
    let rivers: Vec<usize> = (0..dim * dim)
        .filter(|&i| map.water_kind[i] == WaterCell::River as u8)
        .enumerate()
        .filter(|(n, _)| n % PICK_EVERY == PICK_EVERY - 1)
        .map(|(_, i)| i)
        .collect();
    let mut kinds = Vec::new();
    for (name, kind, picks) in [
        ("rivers", WaterKind::River, rivers.clone()),
        ("lakes", WaterKind::Lake, edge_picks(&map, WaterCell::Lake)),
        (
            "coasts",
            WaterKind::Ocean,
            edge_picks(&map, WaterCell::Ocean),
        ),
    ] {
        let mut marks = Vec::new();
        let counts = audit(&t, &map, &picks, kind, fine, &mut marks);
        kinds.push((name, counts, marks));
    }
    if bank_check {
        let lakes = edge_picks(&map, WaterCell::Lake);
        for (name, kind, picks) in [("rivers", WaterKind::River, &rivers), ("lakes", WaterKind::Lake, &lakes)] {
            let b = banks(&t, &map, picks, kind);
            let share = |v: usize, of: usize| 100.0 * v as f64 / of.max(1) as f64;
            let bins = |h: &[usize; 7]| h.iter().map(|&v| format!("{:.1}", share(v, b.edges))).collect::<Vec<_>>().join(" ");
            println!("BANKS seed={seed} {name} windows={} edges={} climbable={:.1}% way_out_within_0/10/24={:.1}/{:.1}/{:.1}%", picks.len(), b.edges, share(b.climbable, b.edges), share(b.near[0], b.inner), share(b.near[1], b.inner), share(b.near[2], b.inner));
            println!("BANKS seed={seed} {name} edge_blocks% (0 1 2 3 4-5 6-8 >8) {}", bins(&b.edge));
            println!("BANKS seed={seed} {name} rise_in_3% (0 1 2 3 4-5 6-8 >8) {}", bins(&b.rise));
            let stuck = b.edges - b.climbable;
            let causes = CAUSES.iter().zip(b.causes).map(|(c, v)| format!("{c}={:.0}%", share(v, stuck))).collect::<Vec<_>>().join(" ");
            println!("BANKS seed={seed} {name} unclimbable by {causes} mean_smooth_over_water={:.1}", b.incision / stuck.max(1) as f64);
        }
    }
    for (name, _, marks) in &kinds {
        for m in marks {
            println!("  {name} {} {:.1} at {:.0},{:.0}", m.0, m.3, m.1, m.2);
        }
    }
    for w in &worst {
        println!("  deep cut {:.0} at {:.0},{:.0}", w.2, w.0, w.1);
    }
    println!(
        "AUDIT seed={seed} map uncontained={} deep14={deep} deep25={deep50}",
        uncontained(&map)
    );
    for (name, c, _) in kinds {
        println!(
            "AUDIT seed={seed} {name} windows={} wet={} walls={} tall_walls={} steps={} dry_near={} raised={}",
            c.windows, c.wet, c.walls, c.tall_walls, c.steps, c.dry_near, c.raised
        );
        if fine && name == "rivers" {
            println!(
                "AUDIT seed={seed} {name} one_block_walls={} one_block_tall_walls={} open_block_edges={}",
                c.fine_walls, c.fine_tall_walls, c.fine_open_edges
            );
        }
    }
}
