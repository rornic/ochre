// The sun, sky and cloud light on a point, for the land (`world.wesl`) and any game material lit as the land is.

import bevy_pbr::render::{
    mesh_view_bindings as view_bindings,
    mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT,
    shadow_sampling::sample_shadow_map_hardware,
    shadows::{fetch_directional_shadow, get_cascade_index, world_to_directional_light_local},
    view_transformations::position_world_to_view,
};
import super::lighting::{direct_moon, open_sky, sun_radiance};
import super::painterly::{FAR_VISIBILITY, Painterly, painterly_relief_light, shadow_matters};
import super::sky::SUN_LIGHT;
import super::cloud_shadow::cloud_shadow;
import super::curvature::uncurved;
import super::hash::value_noise;

// All that's left with no sky light at all, so caves aren't pitch black.
const CAVE_AMBIENT: vec3<f32> = vec3<f32>(0.02, 0.02, 0.025);
// Above 1, light falls away quickly at first under cover, then more slowly.
const SKY_LIGHT_CURVE: f32 = 2.0;
// Shadow maps only reach so far, so beyond them sunlight is kept out of caves by sky
// light instead: none gets in below this much of it.
const SUN_SKY_GATE: f32 = 0.3;
// Shadows fade out over this last part of their reach, instead of stopping at a line.
const SHADOW_FADE_START: f32 = 0.8;

// Light from the sky for sky light 0..1, see `light.rs`.
fn sky_ambient(sky: f32, normal: vec3<f32>) -> vec3<f32> {
    return CAVE_AMBIENT + open_sky(normal) * pow(clamp(sky, 0.0, 1.0), SKY_LIGHT_CURVE);
}

// The normal bias is a share of a cascade's texel size, so a far shadow's edge moves by blocks: it eases down here
const FAR_NORMAL_BIAS: f32 = 0.33;
const NORMAL_BIAS_FADE: vec2<f32> = vec2<f32>(60.0, 400.0);

// Ground facets are about a block across and tilted, so a face the sun grazes is shadowed by neighbours in teeth
// that jump as the sun steps: the lookup is lifted toward the sun by this many blocks, past the facets.
const FACET_LIFT: f32 = 0.6;

// A world-anchored brush of this size and reach, in blocks, moves shadow outlines, so they wobble and hold still.
const BRUSH: f32 = 2.5;
const BRUSH_REACH: f32 = 0.45;
// Shade this near the light, plus a share of distance, lifts to `HALF_TONE`: a band in blobs as the brush turns it.
const BAND: f32 = 1.1;
const BAND_GROWTH: f32 = 0.01;
const HALF_TONE: f32 = 0.5;
// The band's two extra lookups are paid only this near, in blocks, fading out over the range: past it a shadow keeps its wobbled edge alone.
const BAND_REACH: vec2<f32> = vec2<f32>(64.0, 128.0);

// `offset` slid onto the face's plane, so a moved lookup doesn't sink into a slope and shadow itself.
fn along_face(offset: vec2<f32>, normal: vec3<f32>) -> vec4<f32> {
    let flat_offset = vec3<f32>(offset.x, 0.0, offset.y);
    return vec4<f32>(flat_offset - normal * dot(flat_offset, normal), 0.0);
}

// As `fetch_directional_shadow` with one tap a cascade for its nine: enough to find whether light is near, not to draw an edge.
fn light_near(at: vec4<f32>, normal: vec3<f32>, view_z: f32) -> f32 {
    let sun = &view_bindings::lights.directional_lights[SUN_LIGHT];
    let first = get_cascade_index(SUN_LIGHT, view_z);
    let bound = (*sun).cascades[first].far_bound;
    let overlap = (1.0 - (*sun).cascades_overlap_proportion) * bound;
    let next = saturate((-view_z - overlap) / (bound - overlap));
    var lit = 0.0;
    for (var i = 0u; i < 2u; i++) {
        let cascade = first + i;
        let share = select(1.0 - next, next, i == 1u);
        if share <= 0.0 || cascade >= (*sun).num_cascades {
            continue;
        }
        let offset = normal * (*sun).shadow_normal_bias * (*sun).cascades[cascade].texel_size + (*sun).direction_to_light * (*sun).shadow_depth_bias;
        let local = world_to_directional_light_local(SUN_LIGHT, cascade, vec4<f32>(at.xyz + offset, at.w));
        // off the map's edge is lit, as `fetch_directional_shadow` has it
        lit += share * select(1.0, sample_shadow_map_hardware(local.xy, local.z, i32((*sun).depth_texture_base_index + cascade)), local.w > 0.0);
    }
    return lit;
}

fn painted_shadow(world_position: vec4<f32>, normal: vec3<f32>, view_z: f32, frag_coord: vec2<f32>) -> f32 {
    let xz = world_position.xz / BRUSH;
    let wobble = vec2<f32>(value_noise(xz), value_noise(xz + 17.3)) - 0.5;
    let at = world_position + along_face(wobble * 2.0 * BRUSH_REACH, normalize(normal));
    let core = fetch_directional_shadow(SUN_LIGHT, at, normal, view_z, frag_coord);
    let near = 1.0 - smoothstep(BAND_REACH.x, BAND_REACH.y, -view_z);
    if core > 0.99 || near <= 0.0 {
        return core;
    }
    let turn = value_noise(xz * 0.5 + 41.7) * 6.2832;
    let reach = (BAND + BAND_GROWTH * -view_z) * vec2<f32>(cos(turn), sin(turn));
    let side = along_face(reach, normalize(normal));
    var near_light = light_near(at + side, normal, view_z);
    // past 0.7 it counts as full light below
    if near_light < 0.7 {
        near_light = max(near_light, light_near(at - side, normal, view_z));
    }
    return mix(core, max(core, HALF_TONE), smoothstep(0.3, 0.7, near_light) * near);
}

fn sun_shadow(world_position: vec4<f32>, normal: vec3<f32>, frag_coord: vec2<f32>) -> f32 {
    let sun = &view_bindings::lights.directional_lights[SUN_LIGHT];
    if ((*sun).flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u {
        return 1.0;
    }
    let view_z = position_world_to_view(world_position.xyz).z;
    let reach = (*sun).cascades[(*sun).num_cascades - 1u].far_bound;
    if -view_z >= reach {
        return FAR_VISIBILITY;
    }
    let lifted = vec4<f32>(world_position.xyz + (*sun).direction_to_light * FACET_LIFT, world_position.w);
    let shadow = painted_shadow(lifted, normal * mix(1.0, FAR_NORMAL_BIAS, smoothstep(NORMAL_BIAS_FADE.x, NORMAL_BIAS_FADE.y, -view_z)), view_z, frag_coord);
    return mix(shadow, FAR_VISIBILITY, smoothstep(reach * SHADOW_FADE_START, reach, -view_z));
}

// The light on a face, shadowed by land and clouds, plus unshadowed moonlight kept out of caves by sky light.
fn painterly_world_light(world_position: vec4<f32>, normal: vec3<f32>, shaded: vec3<f32>, sky: f32, frag_coord: vec2<f32>, leaf: bool) -> Painterly {
    return painterly_world_relief_light(world_position, normal, shaded, sky, frag_coord, leaf, 0.0);
}

// As `painterly_world_light`, for a face of the land `relief` of the way to a cliff's (`painterly_relief_light`).
fn painterly_world_relief_light(world_position: vec4<f32>, normal: vec3<f32>, shaded: vec3<f32>, sky: f32, frag_coord: vec2<f32>, leaf: bool, relief: f32) -> Painterly {
    let gate = smoothstep(0.0, SUN_SKY_GATE, sky);
    var to_sun = vec3<f32>(0.0, 1.0, 0.0);
    var sun = vec3<f32>(0.0);
    var visibility = 0.0;
    if view_bindings::lights.n_directional_lights > 0u {
        to_sun = view_bindings::lights.directional_lights[SUN_LIGHT].direction_to_light;
        sun = sun_radiance(uncurved(world_position.xyz)) * gate;
        if any(sun > vec3<f32>(0.0)) && shadow_matters(dot(shaded, to_sun), leaf, relief) {
            visibility = sun_shadow(world_position, normal, frag_coord) * cloud_shadow(uncurved(world_position.xyz));
        }
    }
    return painterly_relief_light(shaded, to_sun, sun, visibility, sky_ambient(sky, shaded), direct_moon(shaded) * gate, leaf, relief);
}
