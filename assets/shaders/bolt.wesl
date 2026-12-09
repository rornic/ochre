// A bolt of lightning (`weather::BoltMaterial`): light added to the view, dimmed by the haze, veils and rain between

import bevy_pbr::render::{forward_io::VertexOutput, mesh_view_bindings as view_bindings};
import super::fog::fogged;

// x: how hard it rains at the camera, 0..1.
@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> bolt: vec4<f32>;

const LIGHT: vec3<f32> = vec3<f32>(4.0, 4.4, 6.0);
// Matches `RAIN_VEIL` in `weather.rs`: blocks of the heaviest rain that hide all but 1/e of a bolt.
const RAIN_VEIL: f32 = 1500.0;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // the fog is linear in what's behind it, so a white and a black thing seen through it differ by its clearness
    let white = fogged(vec4<f32>(1.0), in.world_position.xyz, in.position.xy);
    let black = fogged(vec4<f32>(0.0, 0.0, 0.0, 1.0), in.world_position.xyz, in.position.xy);
    let across = in.world_position.xz - view_bindings::view.world_position.xz;
    // squared: the light is far brighter than the tonemap's white, so it must lose most of it before it is seen to fade
    let clearness = clamp(white.r - black.r, 0.0, 1.0);
    let clear = clearness * clearness * exp(-bolt.x * length(across) / RAIN_VEIL);
    return vec4<f32>(LIGHT * clear, 0.0);
}
