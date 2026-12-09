// A hook for a game to add fine detail to the land's surface: it replaces this file, at the same path, with one that returns more.

struct SurfaceDetail {
    // the normal the surface is lit by, in place of the one its mesh gives
    normal: vec3<f32>,
    // multiplies its painted colour
    shade: vec3<f32>,
}

// `position` and `eye_distance` (from the camera) say where the pixel is, `albedo` is its painted colour, `layer` its painted material or -1, `occlusion` the baked occlusion (1 is open), `across` and `down` how position steps a pixel along the screen's x and y, and `rise` how albedo's luma does.
fn surface_detail(position: vec3<f32>, eye_distance: f32, normal: vec3<f32>, albedo: vec3<f32>, layer: i32, occlusion: f32, across: vec3<f32>, down: vec3<f32>, rise: vec2<f32>) -> SurfaceDetail {
    return SurfaceDetail(normal, vec3<f32>(1.0));
}
