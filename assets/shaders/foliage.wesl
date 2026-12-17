// Leaves and ground flora swaying in the wind, shared by ChunkMaterial's main and shadow
// passes so they keep to their shadows.

import super::curvature::{eye, parting, parting_feet, partings, sway_kept};

// How far, in blocks, leaves sway: little enough that they never pull far from their twigs.
const SWAY: f32 = 0.08;
// How far, in blocks, a plant's tip sways. Its roots stay put.
const FLORA_SWAY: f32 = 0.16;
// How far a plant leans with the wind on average, as a share of `FLORA_SWAY`, so a meadow
// bends one way in a gust rather than wobbling about upright.
const FLORA_LEAN: f32 = 0.35;

// The world's prevailing wind in x and z (`ChunkMaterial::wind`): zero until set, which reads as the old fixed wind.
@group(constants::MATERIAL_BIND_GROUP) @binding(14) var<uniform> wind: vec4<f32>;
// How far apart, in blocks, the broad gust bands that cross open ground are, along the wind.
const BAND_BLOCKS: f32 = 190.0;

fn wind_direction() -> vec2<f32> {
    if dot(wind.xy, wind.xy) < 0.0001 {
        return normalize(vec2<f32>(0.846, 0.538));
    }
    return normalize(wind.xy);
}

// How hard the wind pushes at `world` at `time`, about -1.2..1.2: a quick gust plus slow broad bands along the wind.
fn gust_at(world: vec2<f32>, time: f32) -> f32 {
    let along = dot(world, wind_direction());
    return 0.7 * sin(time * 1.3 + along * 0.13) + 0.5 * sin(time * 0.55 + along * 6.2831853 / BAND_BLOCKS);
}

// Whether a block mesh's vertex alpha, its atlas cell, is leaves'. `LEAF_CELL` comes from
// `ChunkMaterial::specialize`.
fn is_leaf(vertex_alpha: f32) -> bool {
    return abs(vertex_alpha - f32(constants::LEAF_CELL)) < 0.5;
}

// How much of the way leaves at `world_position` are to having their holes filled with the shade
// of the leaves behind them, 0..1: past `INNER_LEAVES_REACH` blocks of the camera at `eye`, over
// the band before it.
fn leaf_holes_filled(world_position: vec3<f32>, eye: vec3<f32>) -> f32 {
    let reach = f32(constants::INNER_LEAVES_REACH);
    let band = f32(constants::INNER_LEAVES_BAND);
    return smoothstep(reach - band, reach, distance(world_position, eye));
}

// Whether it's ground flora's, whose sprites run from `FIRST_FLORA_CELL` up to the game blocks' `FIRST_GAME_CELL`,
// both from `ChunkMaterial::specialize`, or a game block's its game made flora.
fn is_flora(vertex_alpha: f32) -> bool {
    return (vertex_alpha > f32(constants::FIRST_FLORA_CELL) - 0.5 && vertex_alpha < f32(constants::FIRST_GAME_CELL) - 0.5) || is_game_flora(vertex_alpha);
}

// Whether it's a game's branch held up on a plant's stem, by its slot's bit in `BRANCH_GAME_SLOTS`: flora that keeps its size with distance and casts a shadow.
fn is_branch(vertex_alpha: f32) -> bool {
    let slot = i32(floor(vertex_alpha + 0.5)) - i32(constants::FIRST_GAME_CELL);
    return slot >= 0 && slot < 32 && ((u32(constants::BRANCH_GAME_SLOTS) >> u32(slot)) & 1u) == 1u;
}

// needs feel check: a branch turned this nearly edge-on to the view (its slimness, the cosine it faces it by) thins away over this span, as it would smear into a streak
const BRANCH_EDGE: vec2<f32> = vec2<f32>(0.06, 0.2);
// But one this long, in blocks, is a single great leaf, which reads well edge-on and shows holes where it thins.
const GREAT_LEAF: vec2<f32> = vec2<f32>(2.0, 3.0);

// And one this near the eye, in blocks, thins away, as a leaf there would hide half the view.
const BRANCH_NEAR: vec2<f32> = vec2<f32>(0.35, 0.9);

// Whether a pixel of a branch at `world` is given up as too nearly edge-on or too close, by the pixel's dither `threshold`. From its uvs, so the depth pass and the main one agree.
fn given_up(vertex_alpha: f32, world: vec3<f32>, uv: vec2<f32>, threshold: f32) -> bool {
    let across = dpdx(uv);
    let down = dpdy(uv);
    // past the derivatives, which need uniform control flow
    if !is_branch(vertex_alpha) {
        return false;
    }
    let facing = abs(across.x * down.y - across.y * down.x) / max(dot(across, across) + dot(down, down), 1e-12);
    let great = smoothstep(GREAT_LEAF.x, GREAT_LEAF.y, flora_height(vertex_alpha));
    let kept = max(great, smoothstep(BRANCH_EDGE.x, BRANCH_EDGE.y, facing)) * smoothstep(BRANCH_NEAR.x, BRANCH_NEAR.y, distance(world, eye()));
    return kept <= threshold;
}

// Whether it's a game block its game made flora, by its slot's bit in `FLORA_GAME_SLOTS`.
fn is_game_flora(vertex_alpha: f32) -> bool {
    let slot = i32(floor(vertex_alpha + 0.5)) - i32(constants::FIRST_GAME_CELL);
    return slot >= 0 && slot < 32 && ((u32(constants::FLORA_GAME_SLOTS) >> u32(slot)) & 1u) == 1u;
}

// The tint a flower's texel takes: the vertex tint on its greyscale stems and leaves, none on its coloured head.
// Other flora take the vertex tint whole.
fn stem_tint(vertex_alpha: f32, texel: vec3<f32>, tint: vec3<f32>) -> vec3<f32> {
    let slot = i32(floor(vertex_alpha + 0.5)) - i32(constants::FIRST_FLORA_CELL);
    let stemmed = slot >= 0 && slot < 32 && ((u32(constants::STEM_TINTED_FLORA) >> u32(slot)) & 1u) == 1u;
    if !stemmed && !is_branch(vertex_alpha) {
        return tint;
    }
    let hi = max(texel.r, max(texel.g, texel.b));
    let lo = min(texel.r, min(texel.g, texel.b));
    // a wood texel with a little leaf filtered into it takes the tint, or every stem ends in a pale rim
    let coloured = select(vec2<f32>(0.1, 0.3), vec2<f32>(0.28, 0.45), vertex_alpha > f32(constants::FIRST_BIG_FLORA_CELL) - 0.5);
    return mix(tint, vec3<f32>(1.0), smoothstep(coloured.x, coloured.y, (hi - lo) / max(hi, 0.001)));
}

// A plant's height in blocks, which `push_tuft` codes in its vertex alpha's fraction about the atlas cell.
const FLORA_HEIGHT_SPAN: f32 = 4.0;
const FLORA_HEIGHT_CODE: f32 = 0.4;

fn flora_height(vertex_alpha: f32) -> f32 {
    let code = vertex_alpha - floor(vertex_alpha + 0.5);
    return (code / FLORA_HEIGHT_CODE * 0.5 + 0.5) * FLORA_HEIGHT_SPAN;
}

// How far a plant `height` blocks tall at `world` has shrunk into its root, 0..1, tallest last (`FloraFade::gone_at`)
const FLORA_HEIGHTS: vec2<f32> = vec2<f32>(0.4, 1.3);
const FLORA_KEEP: f32 = 0.3;
const FLORA_FIRST_GONE: f32 = 0.35;

fn flora_shrink(world: vec3<f32>, height: f32) -> f32 {
    let start = f32(constants::FLORA_FADE_START);
    let mid = f32(constants::FLORA_FADE_MID);
    let end = f32(constants::FLORA_FADE_END);
    let rank = clamp((height - FLORA_HEIGHTS.x) / (FLORA_HEIGHTS.y - FLORA_HEIGHTS.x), 0.0, 1.0);
    let first = start + (mid - start) * FLORA_FIRST_GONE;
    let gone = select(mid + (end - mid) * (rank - FLORA_KEEP) / (1.0 - FLORA_KEEP), first + (mid - first) * rank / FLORA_KEEP, rank < FLORA_KEEP);
    return smoothstep(start, gone, distance(world, eye()));
}

// A grass carpet's clump carries the distance it shrinks away at in its uvs' u, from 2 up (`carpet::fade_code`),
// in steps of this many blocks, so a meadow thins clump by clump with distance rather than all shrinking at once.
const CARPET_FADE_STEP: f32 = 1.2698413;
// Over how many blocks before its fade a clump shrinks into its root.
const CARPET_FADE_BAND: f32 = 4.0;

// How far a pressed clump's tip leans away and drops, as shares of its height.
const PART_LEAN: f32 = 1.2;
const PART_FLATTEN: f32 = 0.75;
// needs feel check: a woody bush leans this share of a stem's way round a body and lies down this share of it, as its stems hold it up
const WOODY_LEAN: f32 = 0.3;
const WOODY_FLATTEN: f32 = 0.1;

// A stem this near the eye across the ground, in blocks, slims to nothing and is whole again.
const STEM_NEAR: vec2<f32> = vec2<f32>(0.3, 1.3);

// needs feel check: plants on stems bend aside round a body, stems and leaves together, from this many times as far as the carpet, at most to this share of the carpet's reach clear of it, and dip by this share of the way they go
const PLANT_REACH: f32 = 2.6;
const PLANT_CLEAR: f32 = 1.15;
const PLANT_DIP: f32 = 0.12;
// They bend over this many blocks up from its feet, and ease back to where they stood over these, as a tall plant gives at body height and its top only follows.
const PLANT_BEND: f32 = 2.4;
const PLANT_EASE: vec2<f32> = vec2<f32>(3.0, 8.0);

// How far a pressed clump is lifted toward white at its tip and, less, its root, showing its paler underside, at full press.
const TRODDEN_PALE: f32 = 0.3;
const TRODDEN_PALE_ROOT: f32 = 0.2;

// The trodden field (`trodden::TroddenField`): strength in red, the lean's direction in x and z in green and blue.
// It is a ring of `TRODDEN_BLOCKS`, so ground is where it wraps to, and only trusted near the camera.
@group(constants::MATERIAL_BIND_GROUP) @binding(15) var trodden_field: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(16) var trodden_sampler: sampler;
const TRODDEN_BLOCKS: f32 = 128.0;
// How far from the camera, across, the field fades out over, so the ground wrapped in at its edge never shows.
const TRODDEN_FADE: vec2<f32> = vec2<f32>(48.0, 60.0);
// The far field (`trodden::FarTrodden`), the same over coarser texels, which takes over where the near one fades.
@group(constants::MATERIAL_BIND_GROUP) @binding(17) var far_trodden_field: texture_2d<f32>;
const FAR_TRODDEN_BLOCKS: f32 = 1024.0;
const FAR_TRODDEN_FADE: vec2<f32> = vec2<f32>(430.0, 500.0);
// How far ground and carpet pale there at full press: more than near, where the flattened blades show it too.
const FAR_TRODDEN_PALE: f32 = 0.85;
// The straw it pales to, if lighter than its own tint, so untinted rock stays as it is.
const FAR_TRODDEN_STRAW: vec3<f32> = vec3<f32>(1.0, 0.9, 0.62);

// The far field's texel at `world`, its strength faded in where the near one's fades out.
fn far_trodden(world: vec3<f32>) -> vec4<f32> {
    let texel = textureSampleLevel(far_trodden_field, trodden_sampler, world.xz / FAR_TRODDEN_BLOCKS, 0.0);
    let across = max(abs(world.x - eye().x), abs(world.z - eye().z));
    let seen = smoothstep(TRODDEN_FADE.x, TRODDEN_FADE.y, across) * (1.0 - smoothstep(FAR_TRODDEN_FADE.x, FAR_TRODDEN_FADE.y, across));
    return vec4<f32>(texel.r * seen, texel.gba);
}

// `tint` as the far field pales it at `world`.
fn far_trodden_tint(tint: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    return mix(tint, max(tint, FAR_TRODDEN_STRAW), far_trodden(world).r * FAR_TRODDEN_PALE);
}

// How far, 0..1, and which way (x, z) the carpet at `world` is trodden: zero for anything but a carpet clump.
fn trodden(world: vec3<f32>, vertex_alpha: f32, uv: vec2<f32>) -> vec3<f32> {
    if !is_carpet(vertex_alpha, uv) || fades_in(uv) {
        return vec3<f32>(0.0);
    }
    var texel = textureSampleLevel(trodden_field, trodden_sampler, world.xz / TRODDEN_BLOCKS, 0.0);
    let across = max(abs(world.x - eye().x), abs(world.z - eye().z));
    texel.r *= 1.0 - smoothstep(TRODDEN_FADE.x, TRODDEN_FADE.y, across);
    let far = far_trodden(world);
    texel = select(texel, far, far.r > texel.r);
    let lean = texel.gb * 2.0 - 1.0;
    let strength = texel.r * smoothstep(0.0, 0.1, length(lean));
    return vec3<f32>(strength, lean / max(length(lean), 0.0001));
}

// A trodden clump's tint, lightened toward its tip by `press` (`trodden`'s strength).
fn trodden_tint(tint: vec3<f32>, press: f32, bend: f32) -> vec3<f32> {
    return mix(tint, vec3<f32>(1.0), press * mix(TRODDEN_PALE_ROOT, TRODDEN_PALE, bend));
}

// How far a carpet vertex at `world` is pressed aside by the places `carpet::part_carpet` hands the shader,
// and by `trodden`'s `press`: aside by `give.x` of its `height` and down by `give.y`.
fn parted(world: vec3<f32>, bend: f32, height: f32, press: vec3<f32>, give: vec2<f32>) -> vec3<f32> {
    var push = vec2<f32>(0.0);
    var flattened = press.x;
    push += press.yz * press.x;
    for (var i = 0u; i < partings(); i++) {
        let p = parting(i);
        let away = world.xz - p.xy;
        let d = length(away);
        let pressed = p.w * (1.0 - smoothstep(p.z * 0.3, p.z, d));
        if pressed > 0.0 {
            // no way to lean at a press's heart, so the blades there lie flat rather than flip between sides
            push += away / max(d, 0.05) * pressed * smoothstep(0.0, p.z * 0.2, d);
            flattened = max(flattened, pressed);
        }
    }
    push /= max(length(push), 1.0);
    // by the square of how far up, so a clump of several segments curves away rather than tipping over straight
    return vec3<f32>(push.x * give.x, -flattened * give.y, push.y * give.x) * bend * bend * height;
}

// How far a plant on stems is bent aside at `world`. It depends on nothing but where that is, so a stem and the branches on it move as one.
fn plant_parted(world: vec3<f32>) -> vec3<f32> {
    var push = vec2<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < partings(); i++) {
        let p = parting(i);
        let away = world.xz - p.xy;
        let d = length(away);
        let up = world.y - parting_feet(i);
        let reach = p.z * PLANT_REACH;
        if d < reach && up > 0.0 && up < PLANT_EASE.y {
            let gap = p.z * PLANT_CLEAR * (1.0 - d / reach) * p.w * smoothstep(0.0, PLANT_BEND, up) * (1.0 - smoothstep(PLANT_EASE.x, PLANT_EASE.y, up));
            // the strongest press leads, so a trail of them pushes no further than one
            push += away / max(d, 0.05) * smoothstep(0.0, 0.5, d) * gap * gap;
            weight += gap;
        }
    }
    let aside = push / max(weight, 0.0001);
    return vec3<f32>(aside.x, -PLANT_DIP * length(aside), aside.y);
}

// Whether it's such a plant's stem, which its mesh marks in its bark cell's fraction (`trees_mesh::STEM_MARK`).
fn is_stem(vertex_alpha: f32) -> bool {
    return abs(vertex_alpha - f32(constants::BARK_CELL) - 0.25) < 0.1;
}

// Only a plant's: bark and other blocks' uvs run past 1.5 too, and are never bent as grass.
fn is_carpet(vertex_alpha: f32, uv: vec2<f32>) -> bool {
    return is_flora(vertex_alpha) && uv.x > 1.5;
}

// A carpet card that grows in from the distance its uvs' v carries, as `CARPET_FADE_STEP`s from 2 up, rather than standing from the camera out:
// a stand-in for a nearer clump that shrinks away there. It parts round nothing.
fn fades_in(uv: vec2<f32>) -> bool {
    return uv.y > 1.5;
}

// A card's own uv, 0..1, with a carpet clump's fades taken off.
fn card_uv(vertex_alpha: f32, uv: vec2<f32>) -> vec2<f32> {
    if is_carpet(vertex_alpha, uv) {
        return uv - 2.0 * floor(uv * 0.5) * vec2<f32>(1.0, select(0.0, 1.0, fades_in(uv)));
    }
    return uv;
}

// Where a vertex at `world` sways to by `time`. It depends on nothing but where the vertex
// is, so corners shared by neighbouring leaves move together and leave no cracks. Coarse LOD
// cells, whose faces span many blocks, stay still: their corners would drift apart and tear.
// Flora's tops sway, by `uv`'s v, which is 0 at a plant's tip and 1 at its roots.
// A carpet clump is also pressed by `press`, what `trodden` found at `world`.
fn swayed(world: vec3<f32>, vertex_alpha: f32, uv: vec2<f32>, coarse: bool, time: f32, press: vec3<f32>) -> vec3<f32> {
    // bending most at the tip, as a stem does
    let bend = 1.0 - clamp(card_uv(vertex_alpha, uv).y, 0.0, 1.0);
    var shrink = 0.0;
    var at = world;
    if is_carpet(vertex_alpha, uv) {
        let fade = (floor(uv.x * 0.5) - 1.0) * CARPET_FADE_STEP;
        let height = flora_height(vertex_alpha);
        let far = distance(world, eye());
        shrink = smoothstep(fade - CARPET_FADE_BAND, fade, far);
        if fades_in(uv) {
            let rise = (floor(uv.y * 0.5) - 1.0) * CARPET_FADE_STEP;
            shrink = max(shrink, 1.0 - smoothstep(rise - CARPET_FADE_BAND, rise, far));
        }
        at.y -= shrink * bend * height;
        if !fades_in(uv) {
            // a shrub's cell is the first big flora's
            let woody = i32(floor(vertex_alpha + 0.5)) == i32(constants::FIRST_BIG_FLORA_CELL);
            let give = select(vec2<f32>(PART_LEAN, PART_FLATTEN), vec2<f32>(PART_LEAN * WOODY_LEAN, PART_FLATTEN * WOODY_FLATTEN), woody);
            at += parted(world, bend, height, press, give) * (1.0 - shrink);
        }
    } else if is_branch(vertex_alpha) {
        at += plant_parted(world);
    } else if is_stem(vertex_alpha) {
        // by its middle, or its two sides go different ways and it spreads into a slab
        let to_middle = vec3<f32>(uv.x, 0.0, uv.y);
        let aside = plant_parted(world + to_middle);
        // slimmer the nearer the eye, as one there would fill the view: solid meshes discard nothing, so it can't thin by pixels
        at += aside + to_middle * (1.0 - smoothstep(STEM_NEAR.x, STEM_NEAR.y, distance((world + to_middle + aside).xz, eye().xz)));
    } else if is_flora(vertex_alpha) {
        // far off its tip sinks to its root, so the meadow thins out with no edge where flora stops being drawn
        let height = flora_height(vertex_alpha);
        shrink = flora_shrink(world, height);
        at.y -= shrink * bend * height;
    }
    // `DebugSettings::still_leaves`
@if(STILL_LEAVES) {
    return at;
}
    if coarse {
        return at;
    }
    // slow gusts roll across the land with the wind, see `gust_at`
    let toward = wind_direction();
    if is_flora(vertex_alpha) {
        let gust = gust_at(world.xz, time);
        // quicker than the boughs
        let flutter = sin(time * 3.3 + dot(world.xz, vec2<f32>(1.7, 1.1)));
        let push = (FLORA_LEAN + gust * 0.45 + flutter * 0.25) * bend * bend * FLORA_SWAY * (1.0 - shrink) * sway_kept();
        // a leaning tip dips a little, as its stem doesn't stretch
        return at + vec3<f32>(toward.x * push * 1.17, -abs(push) * 0.3, toward.y * push * 1.17);
    }
    if !is_leaf(vertex_alpha) {
        return at;
    }
    let gust = gust_at(world.xz, time);
    // with a quicker flutter on top
    let flutter = sin(time * 4.1 + dot(world, vec3<f32>(0.9, 0.7, 1.3)));
    let push = gust * 0.7 + flutter * 0.3;
    return world + vec3<f32>(toward.x * push * 1.17, flutter * 0.4, toward.y * push * 1.17) * SWAY * sway_kept();
}
