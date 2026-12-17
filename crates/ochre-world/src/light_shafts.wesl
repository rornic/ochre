// Bevy's volumetric fog march cut to what light shafts use: even air lit by the sun. Point lights and density textures are left out, and what doesn't change along the way is worked out once, not at each step.

import package::atmosphere::{
    functions::{calculate_visible_sun_ratio, clamp_to_surface},
    bruneton_functions::transmittance_lut_r_mu_to_uv,
};
import package::render::mesh_view_bindings::{
    globals, lights, view,
    atmosphere, atmosphere_transmittance_texture, atmosphere_transmittance_sampler
};
import package::render::mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_VOLUMETRIC_BIT;
import package::render::shadow_sampling::sample_shadow_map_hardware;
import package::render::shadows::{get_cascade_index, world_to_directional_light_local};
import package::render::utils::interleaved_gradient_noise;
import package::render::view_transformations::{
    depth_ndc_to_view_z, frag_coord_to_ndc, position_ndc_to_view, position_ndc_to_world, position_view_to_world
};

// matches `VolumetricFogUniform` in bevy_pbr's `volumetric_fog/render.rs`
struct VolumetricFog {
    clip_from_local: mat4x4<f32>,
    uvw_from_world: mat4x4<f32>,
    far_planes: array<vec4<f32>, 6>,
    fog_color: vec3<f32>,
    light_tint: vec3<f32>,
    ambient_color: vec3<f32>,
    ambient_intensity: f32,
    step_count: u32,
    bounding_radius: f32,
    absorption: f32,
    scattering: f32,
    density_factor: f32,
    density_texture_offset: vec3<f32>,
    scattering_asymmetry: f32,
    light_intensity: f32,
    jitter_strength: f32,
}

@group(1) @binding(0) var<uniform> volumetric_fog: VolumetricFog;

@if(MULTISAMPLED)
@group(1) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@else
@group(1) @binding(1) var depth_texture: texture_depth_2d;

// 1 / (4π)
const FRAC_4_PI: f32 = 0.07957747154594767;

@vertex
fn vertex(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return volumetric_fog.clip_from_local * vec4<f32>(position, 1.0);
}

fn henyey_greenstein(neg_LdotV: f32) -> f32 {
    let g = volumetric_fog.scattering_asymmetry;
    let denom = 1.0 + g * g - 2.0 * g * neg_LdotV;
    return FRAC_4_PI * (1.0 - g * g) / (denom * sqrt(denom));
}

// How deep the view along `direction` (view space) leaves the box.
fn exit_depth(direction: vec3<f32>) -> f32 {
    var nearest = 1e30;
    for (var i = 0; i < 6; i++) {
        let plane = volumetric_fog.far_planes[i];
        let toward = dot(plane.xyz, direction);
        // unused planes are all zero
        if toward < 0.0 {
            nearest = min(nearest, -plane.w / toward);
        }
    }
    return select(0.0, -direction.z * nearest, nearest < 1e30);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let depth = textureLoad(depth_texture, vec2<i32>(position.xy), 0);
    let land = -position_ndc_to_view(frag_coord_to_ndc(vec4(position.xy, depth, 1.0))).z;
    let start = position_ndc_to_view(frag_coord_to_ndc(position));
    let reach = min(exit_depth(start), land) + depth_ndc_to_view_z(position.z);
    let sun = &lights.directional_lights[0];
    if reach <= 0.0 || lights.n_directional_lights == 0u || ((*sun).flags & DIRECTIONAL_LIGHT_FLAGS_VOLUMETRIC_BIT) == 0u {
        return vec4<f32>(0.0);
    }

    let step_count = volumetric_fog.step_count;
    let step_size = reach / f32(step_count);
    let ahead_ndc = vec3(frag_coord_to_ndc(position).xy, 1.0);
    let ahead_view = normalize(position_ndc_to_view(ahead_ndc));
    let ahead = normalize(position_ndc_to_world(ahead_ndc) - view.world_position);
    let jitter = interleaved_gradient_noise(position.xy, globals.frame_count) * volumetric_fog.jitter_strength;
    let origin = position_view_to_world(start) + ahead * jitter;

    let to_sun = (*sun).direction_to_light.xyz;
    let lifted = origin + (*sun).shadow_depth_bias * to_sun;
    let thickness = volumetric_fog.density_factor * (volumetric_fog.absorption + volumetric_fog.scattering);
    let kept = exp(-step_size * thickness);

    // the share of the light scattered to the eye over the steps the sun reaches, each dimmed by the air before it
    var lit = 0.0;
    var through = 1.0;
    for (var step = 0u; step < step_count; step += 1u) {
        let along = f32(step) * step_size;
        through *= kept;
        let cascade_index = get_cascade_index(0u, start.z + ahead_view.z * along);
        let at = world_to_directional_light_local(0u, cascade_index, vec4(lifted + ahead * along, 1.0));
        if at.w != 0.0 {
            lit += through * sample_shadow_map_hardware(at.xy, at.z, i32((*sun).depth_texture_base_index + cascade_index));
        }
    }

    var light = (*sun).color.rgb * volumetric_fog.fog_color * volumetric_fog.light_tint * lit
        * henyey_greenstein(dot(to_sun, ahead)) * exp(-thickness * volumetric_fog.bounding_radius)
        * volumetric_fog.scattering * volumetric_fog.density_factor * step_size * volumetric_fog.light_intensity * view.exposure;
@if(ATMOSPHERE) {
    // the air overhead is as good as the same all along the box, so it's read once, at the eye
    let above = clamp_to_surface(atmosphere, (atmosphere.world_to_atmosphere * vec4(lifted, 1.0)).xyz);
    let r = length(above);
    let mu = dot(to_sun, above / r);
    let uv = transmittance_lut_r_mu_to_uv(atmosphere, r, mu);
    light *= textureSampleLevel(atmosphere_transmittance_texture, atmosphere_transmittance_sampler, uv, 0.0).rgb
        * calculate_visible_sun_ratio(atmosphere, r, mu, (*sun).sun_disk_angular_size);
}
    let ambient = exp(-reach * (volumetric_fog.absorption + volumetric_fog.scattering)) * volumetric_fog.ambient_color * volumetric_fog.ambient_intensity;
    return vec4(light + ambient, 1.0 - through);
}
