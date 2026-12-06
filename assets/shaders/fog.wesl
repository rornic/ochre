// Fog for ChunkMaterial, WaterMaterial and CloudMaterial, which replace Bevy's PBR fragment stage; see `horizon.wesl`

import bevy_pbr::render::{mesh_view_bindings as view_bindings, pbr_functions::apply_fog};
import super::curvature::{cold, fog_layer, haze_toward, uncurved};
import super::dither::dither_threshold;
import super::hash::value_noise;
import super::horizon::horizon_haze;
import super::lighting::{open_sky, sun_radiance};
import super::sky::{sky_colour, SUN_LIGHT};

// Over this last share of the way to the fog's end, land fades into the haze so the farthest LOD nodes' edge hides.
const EDGE_FADE_START: f32 = 0.9;

// The haze thickens as 1 - exp(-d / scale), `FOG_SCALE` of the way to the fog's end per e-fold, stretched to reach
// full at the end; a quadratic ramp left all but the last stretch crisp.
const FOG_SCALE: f32 = 0.16;

// The haze is pale grey at the horizon, so over land it gets more colour, easing to the sky's by the fog's end.
const HAZE_SATURATION: f32 = 1.6;

// The haze is warmed toward the sun, more as it sinks: how much of the haze's brightness the glow adds there.
const SUN_HAZE: f32 = 0.08;
const SUN_HAZE_COLOUR: vec3<f32> = vec3<f32>(1.0, 0.62, 0.32);

// Where a country leans its nearer haze blue (`fog_layer(3u).x`), the blue is the sky's this slope up, kept this near the haze's brightness.
const AERIAL_RISE: f32 = 0.3;
const AERIAL_KEEP: f32 = 0.6;
// Where it is set, a pale blue veil also lies over the land, `AERIAL_MOST` at most, an e-fold thicker every `AERIAL_SCALE` blocks out and gone into the haze by its end, so each ridge is a step paler than the one in front.
const AERIAL_MOST: f32 = 0.8;
const AERIAL_SCALE: f32 = 1000.0;
// More of it pools at a cliff's foot: `AERIAL_FOOT` at the low ground, an e-fold thinner every `AERIAL_FOOT_RISE` blocks up, reaching full `AERIAL_FOOT_SCALE` blocks out, so cliffs rise out of a bed.
const AERIAL_FOOT: f32 = 0.35;
const AERIAL_FOOT_RISE: f32 = 25.0;
const AERIAL_FOOT_SCALE: f32 = 250.0;
// With the sun low the veil is this much thicker and warmer toward it, cliffs against the sun going to silhouette, and thinner away from it, so sunlit faces glow through.
const AERIAL_SUN: f32 = 0.6;
// How much of the light's own colour the veil takes with the sun low, where a bank takes all of it (`mist_light`).
const VEIL_LIT: f32 = 0.6;

// The haze thins as the camera climbs: from `THIN_FROM` over the sea it eases to `THIN_TO` by `THIN_FULL`.
const THIN_FROM: f32 = 150.0;
const THIN_FULL: f32 = 500.0;
const THIN_TO: f32 = 0.25;

// Looking steeply down from well above the ground the air is thin: haze fades over these slopes to `DOWN_TO`.
const DOWN_SLOPE: vec2<f32> = vec2<f32>(0.08, 0.5);
const DOWN_DROP: vec2<f32> = vec2<f32>(60.0, 250.0);
const DOWN_TO: f32 = 0.2;

// Mist over the fog where the camera's ground can frost (`frost.wesl`): `MIST_PER_BLOCK` at the ground,
// an e-fold thinner every `MIST_HEIGHT` blocks up; hides at most `MIST_MAX`; the haze goes `MIST_PALE` white.
const MIST_PER_BLOCK: f32 = 0.02;
const MIST_HEIGHT: f32 = 28.0;
const MIST_MAX: f32 = 0.85;
const MIST_PALE: f32 = 0.5;
const MIST_COLOUR: vec3<f32> = vec3<f32>(0.80, 0.87, 0.95);

// How misty the air at `view_position` is, 0 to 1: none with frost off, not thinned by the biome's thaw.
fn mist(view_position: vec3<f32>) -> f32 {
    let about = cold();
    let ground = about.camera.x - (view_position.y - f32(constants::WATER_LEVEL)) / about.rule.x;
    return (1.0 - smoothstep(about.rule.y, about.rule.y + about.rule.z, ground)) * step(0.5, about.camera.z);
}

// How much of the view a layer of fog hides over `across` blocks from the eye's height to `height`: `per_block` at
// `floor` and below, an e-fold thinner every `rise` blocks up, hiding at most `most`; its mean density along the way
fn layer_hides(eye_height: f32, height: f32, across: f32, per_block: f32, floor: f32, rise: f32, most: f32) -> f32 {
    return most * (1.0 - exp(-per_block * across * layer_mean(eye_height, height, floor, rise)));
}

// The mean share of a layer's density along a straight way between two heights, as `layer_hides`
fn layer_mean(eye_height: f32, height: f32, floor: f32, rise: f32) -> f32 {
    let up_here = max(eye_height - floor, 0.0) / rise;
    let up_there = max(height - floor, 0.0) / rise;
    let climb = up_there - up_here;
    // level, the density at the eye, else the mean of exp(-up) between the two heights
    return select((exp(-up_here) - exp(-up_there)) / select(climb, 1.0, abs(climb) < 0.01), exp(-up_here), abs(climb) < 0.01);
}

// How much of the view the mist hides over `across` blocks to the real `height` (`chill` is `mist`)
fn mist_hides(view_position: vec3<f32>, height: f32, across: f32, chill: f32) -> f32 {
    // lower ground than the camera's has its own mist on it: from a ridge the lowlands aren't under a sheet of it
    return layer_hides(view_position.y, height, across, MIST_PER_BLOCK * chill, min(cold().camera.w, height), MIST_HEIGHT, MIST_MAX);
}

// Mist banks (`fog_layer(1u)`, `(2u)`, `ochre_world::ambience::MistBanks`) lie under a top that rises and falls with slow drifting noise, thinning to nothing over `BANK_SOFT` blocks.
const BANK_SOFT: f32 = 8.0;
// The view is marched through them in this many steps, as far as `BANK_REACH`; past it they count as an even layer.
const BANK_STEPS: u32 = 10u;
const BANK_REACH: f32 = 1600.0;
// A bank is the haze's brightness lifted by `BANK_LIFT` in a warm cream, `BANK_PALE` of the way from the haze, and glows this much more toward the sun.
const BANK_PALE: f32 = 0.85;
const BANK_LIFT: f32 = 1.75;
const BANK_CREAM: vec3<f32> = vec3<f32>(1.0, 0.94, 0.84);
const BANK_GLOW: f32 = 1.4;
// A bank's paint lightens and darkens this much, in patches this many blocks across, so its top isn't one flat sheet.
const BANK_MOTTLE: f32 = 0.14;
const BANK_MOTTLE_SIZE: f32 = 45.0;
// Long streaks slide through the banks with the wind (`fog_layer(3u).zw`), this many blocks along it and across, this much faster than the banks drift, thinning and thickening them by `BANK_STREAK`.
const STREAK_SIZE: vec2<f32> = vec2<f32>(140.0, 22.0);
const STREAK_SPEED: f32 = 8.0;
const BANK_STREAK: f32 = 0.7;

// How fully low ground mist and the far veil take the light's own colour: all of it with the sun below `LIT_LOW.x`, none above `LIT_LOW.y`, so the day's cream holds, and how far a hue goes from grey, past the light's own so a painted dawn reads.
const LIT_LOW: vec2<f32> = vec2<f32>(0.1, 0.65);
const LIT_SATURATION: f32 = 1.3;
// The share of the low sun's colour a mist takes on the side away from the sun, which otherwise takes the sky's.
const LIT_AWAY: f32 = 0.3;

// `colour` as a hue at grey's brightness, `LIT_SATURATION` of the way from grey.
fn hue(colour: vec3<f32>) -> vec3<f32> {
    return max(mix(vec3<f32>(1.0), colour / max(dot(colour, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4), LIT_SATURATION), vec3<f32>(0.0));
}

// The hue light gives mist at `seen` looked at from `toward` (1 into the sun, -1 away): the low sun's light as the land gets it toward it, the open sky's away from it, in shade and at night; and in w how much of it to take, none with the sun high.
fn mist_light(seen: vec3<f32>, toward: f32) -> vec4<f32> {
    let sky = hue(open_sky(vec3<f32>(0.0, 1.0, 0.0)));
    if view_bindings::lights.n_directional_lights == 0u {
        return vec4<f32>(sky, 1.0);
    }
    let sun_height = view_bindings::lights.directional_lights[SUN_LIGHT].direction_to_light.y;
    let sunlit = smoothstep(-0.06, 0.04, sun_height) * mix(LIT_AWAY, 1.0, toward * 0.5 + 0.5);
    let lit = mix(sky, hue(sun_radiance(seen)), sunlit);
    return vec4<f32>(lit, 1.0 - smoothstep(LIT_LOW.x, LIT_LOW.y, sun_height));
}

// The height of the mist's top at `xz`, as `MistBanks::top`.
fn bank_top(xz: vec2<f32>, banks: vec4<f32>, motion: vec4<f32>) -> f32 {
    return banks.y + banks.z * (value_noise((xz - motion.xy) / motion.w) - motion.z);
}

// How much of the view from `eye` to `seen` the mist banks hide, marched under their highest top.
fn banks_hide(eye: vec3<f32>, seen: vec3<f32>, frag_coord: vec2<f32>) -> f32 {
    let banks = fog_layer(1u);
    let motion = fog_layer(2u);
    let ceiling = banks.y + banks.z * (1.0 - motion.z) + BANK_SOFT;
    if banks.x <= 0.0 || (eye.y > ceiling && seen.y > ceiling) {
        return 0.0;
    }
    let whole = distance(eye.xz, seen.xz);
    let reach = min(whole, BANK_REACH) / max(whole, 1e-3);
    // only the stretch of the view under the ceiling, and within reach, is marched
    let climb = seen.y - eye.y;
    var start = 0.0;
    var stop = reach;
    if eye.y > ceiling {
        start = (eye.y - ceiling) / -climb;
    } else if seen.y > ceiling {
        stop = min(stop, (ceiling - eye.y) / climb);
    }
    var depth = 0.0;
    var streak = 1.0;
    let span = distance(eye, seen);
    if stop > start {
        let step = (stop - start) / f32(BANK_STEPS);
        let jitter = dither_threshold(frag_coord);
        var middle = vec2<f32>(0.0);
        for (var i = 0u; i < BANK_STEPS; i++) {
            let p = mix(eye, seen, start + (f32(i) + jitter) * step);
            let here = smoothstep(0.0, BANK_SOFT, bank_top(p.xz, banks, motion) - p.y);
            depth += here;
            middle += here * p.xz;
        }
        // the streaks are read once, where the mist along the view mostly lies
        if depth > 0.0 {
            let wind = fog_layer(3u).zw;
            let q = middle / depth - motion.xy * STREAK_SPEED;
            let along = vec2<f32>(dot(q, wind), dot(q, vec2<f32>(-wind.y, wind.x))) / STREAK_SIZE;
            streak = 1.0 + BANK_STREAK * (2.0 * value_noise(along) - 1.0);
        }
        depth *= step * span;
    }
    // past reach, half the density under the banks' mean top
    if reach < 1.0 {
        let mean_top = banks.y + banks.z * (0.5 - motion.z);
        depth += 0.5 * span * (1.0 - reach) * layer_mean(mix(eye.y, seen.y, reach), seen.y, mean_top, BANK_SOFT);
    }
    return banks.w * (1.0 - exp(-banks.x * depth * streak));
}

// `color` at `world_position` behind the fog: above water it thickens across the land only, so high flight
// doesn't grey the ground. Underwater, Bevy's linear murk closes in every way. `WATER_LEVEL` comes from `specialize`.
fn fogged(color: vec4<f32>, world_position: vec3<f32>, frag_coord: vec2<f32>) -> vec4<f32> {
    let fog = view_bindings::fog;
    let view_position = view_bindings::view.world_position.xyz;
    // under a river or lake too, over the sea's level: only the underwater fog starts at the camera
    if view_position.y < f32(constants::WATER_LEVEL) || fog.be.x <= 0.0 {
        return apply_fog(fog, color, world_position, view_position, frag_coord);
    }
    let end = max(fog.be.y, fog.be.x + 1.0);
    let across = world_position.xz - view_position.xz;
    let distance = length(across);
    var sky = horizon_haze(across);
    // each country's own haze, from `ochre_world::atmosphere`: tinted, and thicker or thinner
    let country = haze_toward(across, distance);
    sky = sky * country.rgb;
    let haze_grey = dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722));
    sky = mix(vec3<f32>(haze_grey), sky, mix(HAZE_SATURATION, 1.0, smoothstep(0.6, 0.95, distance / end)));
    let scale = end * FOG_SCALE / country.w;
    let air = fog_layer(3u);
    var sun_glow = 0.0;
    var sun_side = 0.0;
    var facing_sun = 0.0;
    if view_bindings::lights.n_directional_lights > 0u {
        let to_sun = view_bindings::lights.directional_lights[SUN_LIGHT].direction_to_light;
        let facing = dot(normalize(across), normalize(to_sun.xz + vec2<f32>(1e-5)));
        facing_sun = facing;
        let toward = max(facing, 0.0);
        let low = 1.0 - smoothstep(0.0, 0.6, to_sun.y);
        sun_side = facing * low * smoothstep(-0.1, 0.1, to_sun.y);
        let glow = toward * toward * toward * (0.25 + 0.75 * low) * smoothstep(-0.1, 0.1, to_sun.y);
        sun_glow = glow;
        sky += SUN_HAZE * (1.0 + air.y) * glow * SUN_HAZE_COLOUR * dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722));
    }
    let amount = (1.0 - exp(-distance / scale)) / (1.0 - exp(-end / scale));
    // thin haze takes the blue of the sky above, thick haze the horizon's, so ridges step back in bluer, then paler, bands; dust and ash keep the haze's own colour (`fog_layer(4u).x`)
    let warm = fog_layer(4u).x;
    var blue = sky;
    if air.x > 0.0 {
        let level = across / max(distance, 1e-6);
        blue = mix(sky_colour(normalize(vec3<f32>(level.x, AERIAL_RISE, level.y))) * country.rgb, sky, warm);
        let lift = pow(dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722)) / max(dot(blue, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4), AERIAL_KEEP);
        sky = mix(sky, blue * lift, air.x * (1.0 - amount));
    }
    let chill = mist(view_position);
    sky = mix(sky, MIST_COLOUR * dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722)), MIST_PALE * chill);
    let thin = mix(1.0, THIN_TO, smoothstep(THIN_FROM, THIN_FULL, view_position.y - f32(constants::WATER_LEVEL)));
    let drop = view_position.y - uncurved(world_position).y;
    let down = smoothstep(DOWN_SLOPE.x, DOWN_SLOPE.y, drop / max(distance, 1.0)) * smoothstep(DOWN_DROP.x, DOWN_DROP.y, drop);
    let fog_opacity = mix(amount * fog.base_color.a * thin * mix(1.0, DOWN_TO, down), 1.0, smoothstep(EDGE_FADE_START, 1.0, distance / end));
    let height = uncurved(world_position).y;
    let mist_opacity = mist_hides(view_position, height, distance, chill);
    // fog over the low ground (`Curvature::fog_layers`): a bed that thins with height, then mist lying in banks
    let bed = fog_layer(0u);
    // where the cold's mist lies it is the bed, so the two aren't doubled
    let bed_opacity = layer_hides(view_position.y, height, distance, bed.x * (1.0 - chill), bed.y, bed.z, bed.w);
    let opacity = 1.0 - (1.0 - fog_opacity) * (1.0 - mist_opacity) * (1.0 - bed_opacity);
    let bank_opacity = banks_hide(view_position, vec3<f32>(world_position.x, height, world_position.z), frag_coord);
    // one light for the veil and the banks
    var light = vec4<f32>(0.0);
    if air.x > 0.0 || bank_opacity > 0.0 {
        light = mist_light(vec3<f32>(world_position.x, height, world_position.z), facing_sun);
    }
    // the pale blue veil over far land, pooled at the foot of each cliff
    var veil = 0.0;
    var veil_colour = sky;
    if air.x > 0.0 {
        let lum = dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722));
        let cool = blue * lum / max(dot(blue, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
        veil_colour = mix(cool, sky * (1.0 + SUN_HAZE_COLOUR * 0.5), max(sun_side, 0.0));
        veil_colour = mix(veil_colour, light.rgb * dot(veil_colour, vec3<f32>(0.2126, 0.7152, 0.0722)), light.w * VEIL_LIT);
        let up = max(height - bed.y, 0.0);
        let foot = AERIAL_FOOT * exp(-up / AERIAL_FOOT_RISE) * (1.0 - exp(-distance / AERIAL_FOOT_SCALE));
        let far = AERIAL_MOST * (1.0 - exp(-distance / AERIAL_SCALE));
        veil = air.x * clamp((1.0 - (1.0 - far) * (1.0 - foot)) * (1.0 + AERIAL_SUN * sun_side), 0.0, AERIAL_MOST) * (1.0 - smoothstep(0.6, 0.95, distance / end));
    }
    var shown = mix(mix(color.rgb, sky, opacity), veil_colour, veil);
    // with the sun low the banks take its colour where it lights them and the sky's in their shade, at the brightness they had
    if bank_opacity > 0.0 {
        let mottle = 1.0 + BANK_MOTTLE * (value_noise((world_position.xz - fog_layer(2u).xy) / BANK_MOTTLE_SIZE) - 0.5);
        var pale = mix(sky, BANK_CREAM * dot(sky, vec3<f32>(0.2126, 0.7152, 0.0722)) * BANK_LIFT, BANK_PALE) * (1.0 + BANK_GLOW * sun_glow * SUN_HAZE_COLOUR) * mottle;
        pale = mix(pale, light.rgb * dot(pale, vec3<f32>(0.2126, 0.7152, 0.0722)), light.w);
        shown = mix(shown, pale, bank_opacity);
    }
    return vec4<f32>(shown, color.a);
}
