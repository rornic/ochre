//! The trodden field: how far, and which way, the grass carpet is pressed down in a square of ground round the camera.
//!
//! A game writes it with `TroddenField::stamp` and decides how fast it rises with `decay_per_second`. The field is toroidal:
//! each texel belongs to the world cell it wraps to, so a moving camera only clears the rows and columns it comes into.
//! `FarTrodden` is a wider, coarser one that takes over past its edge, for a track seen from a hill.

use std::ops::Range;

use bevy::{
    asset::{Assets, Handle, RenderAssetUsages},
    camera::Camera3d,
    ecs::{
        query::With,
        resource::Resource,
        system::{Commands, Query, Res, ResMut},
    },
    image::{Image, ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor},
    math::{Vec2, Vec3},
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    time::Time,
    transform::components::GlobalTransform,
};

/// Texels across the field, both ways.
pub const FIELD_TEXELS: usize = 256;
/// Blocks a texel spans.
pub const TEXEL_BLOCKS: f32 = 0.5;
/// Blocks across the field, which `foliage.wesl` wraps its lookups by.
pub const FIELD_BLOCKS: f32 = FIELD_TEXELS as f32 * TEXEL_BLOCKS;

/// The same of the far field.
pub const FAR_TEXELS: usize = 512;
pub const FAR_TEXEL_BLOCKS: f32 = 2.0;
pub const FAR_BLOCKS: f32 = FAR_TEXELS as f32 * FAR_TEXEL_BLOCKS;

// Strength 0, direction 0 (the middle of a byte).
const CLEAR: [u8; 4] = [0, 128, 128, 0];
// A stamp is full strength out to this share of its radius, then eases out to nothing.
const CORE: f32 = 0.4;

/// How a stamp meets what the field already holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampMode {
    /// A texel keeps the stronger of its own press and the stamp's.
    Max,
    /// A texel moves toward the stamp's strength and direction by the stamp's weight there.
    Blend,
}

/// The press on the carpet round the camera, one texel per `TEXEL_BLOCKS` of ground (`FAR_TEXEL_BLOCKS` in `FarTrodden`).
/// A texel holds strength in red (1 lies flat and pale, 0 stands) and the unit direction the grass leans along in green and blue.
#[derive(Resource)]
pub struct TroddenField {
    texels: Vec<[u8; 4]>,
    // texels across, and the blocks each spans
    across: usize,
    texel_blocks: f32,
    // the cell the window is centred on, in texels of world
    centre: [i64; 2],
    dirty: bool,
    carry: f32,
    /// How much strength every texel loses a second; 0 keeps a press for good.
    pub decay_per_second: f32,
    /// The strength a moving carpet body (`CarpetBodies`) presses at as it passes; 0 stamps nothing.
    pub body_press: f32,
}

impl Default for TroddenField {
    fn default() -> Self {
        Self { decay_per_second: 1.0 / 60.0, body_press: 0.5, ..Self::blank(FIELD_TEXELS, TEXEL_BLOCKS) }
    }
}

/// The press past the near field, out to `FAR_BLOCKS / 2` from the camera: it pales grass ground and the carpet on it, and lays the carpet flat. Its texels are coarse, so stamp tracks 2 blocks or more in radius. Nothing presses it or decays it but the game.
#[derive(Resource)]
pub struct FarTrodden(pub TroddenField);

impl Default for FarTrodden {
    fn default() -> Self {
        Self(TroddenField::blank(FAR_TEXELS, FAR_TEXEL_BLOCKS))
    }
}

fn encode(direction: Vec2) -> [u8; 2] {
    [direction.x, direction.y].map(|d| ((d * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8)
}

fn decode(texel: [u8; 4]) -> Vec2 {
    Vec2::new(texel[1] as f32, texel[2] as f32) / 255.0 * 2.0 - 1.0
}

impl TroddenField {
    fn blank(across: usize, texel_blocks: f32) -> Self {
        Self { texels: vec![CLEAR; across * across], across, texel_blocks, centre: [0; 2], dirty: true, carry: 0.0, decay_per_second: 0.0, body_press: 0.0 }
    }

    fn cell(&self, at: f32) -> i64 {
        (at / self.texel_blocks).floor() as i64
    }

    // The index of the texel the cell wraps to.
    fn index(&self, x: i64, z: i64) -> usize {
        let slot = |cell: i64| cell.rem_euclid(self.across as i64) as usize;
        slot(z) * self.across + slot(x)
    }

    /// Presses a disc of ground `radius` blocks wide at `at` (x, z), full strength at its heart and easing out to nothing at its edge.
    /// `direction` is the way the grass leans, any length but zero. Ground off the field is skipped.
    pub fn stamp(&mut self, at: Vec2, radius: f32, strength: f32, direction: Vec2, mode: StampMode) {
        let direction = direction.normalize_or_zero();
        let strength = strength.clamp(0.0, 1.0);
        if direction == Vec2::ZERO || strength == 0.0 {
            return;
        }
        let radius = radius.max(self.texel_blocks);
        let (low, high) = ((at - radius) / self.texel_blocks, (at + radius) / self.texel_blocks);
        for z in (low.y.floor() as i64)..=(high.y.floor() as i64) {
            for x in (low.x.floor() as i64)..=(high.x.floor() as i64) {
                if !self.holds([x, z]) {
                    continue;
                }
                let heart = (Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * self.texel_blocks).distance(at) / radius;
                if heart >= 1.0 {
                    continue;
                }
                let edge = ((heart - CORE) / (1.0 - CORE)).clamp(0.0, 1.0);
                let weight = 1.0 - edge * edge * (3.0 - 2.0 * edge);
                let index = self.index(x, z);
                let texel = &mut self.texels[index];
                let held = texel[0] as f32 / 255.0;
                match mode {
                    StampMode::Max => {
                        if strength * weight > held {
                            let [dx, dz] = encode(direction);
                            *texel = [(strength * weight * 255.0).round() as u8, dx, dz, 0];
                        }
                    }
                    StampMode::Blend => {
                        let towards = (decode(*texel).normalize_or_zero() * held * (1.0 - weight) + direction * strength * weight).normalize_or_zero();
                        let [dx, dz] = encode(if towards == Vec2::ZERO { direction } else { towards });
                        *texel = [((held + (strength - held) * weight) * 255.0).round() as u8, dx, dz, 0];
                    }
                }
                self.dirty = true;
            }
        }
    }

    /// The press at `at` (x, z) as its texel holds it: strength and the unit direction the grass leans along. Zero off the field.
    pub fn sample(&self, at: Vec2) -> (f32, Vec2) {
        let (x, z) = (self.cell(at.x), self.cell(at.y));
        if !self.holds([x, z]) {
            return (0.0, Vec2::ZERO);
        }
        let texel = self.texels[self.index(x, z)];
        (texel[0] as f32 / 255.0, if texel[0] == 0 { Vec2::ZERO } else { decode(texel).normalize_or_zero() })
    }

    /// Takes `amount` of strength off every texel, which is how a press rises.
    pub fn decay(&mut self, amount: f32) {
        let levels = (amount.clamp(0.0, 1.0) * 255.0).round() as u8;
        if levels == 0 {
            return;
        }
        for texel in &mut self.texels {
            if texel[0] > 0 {
                *texel = if texel[0] <= levels { CLEAR } else { [texel[0] - levels, texel[1], texel[2], 0] };
                self.dirty = true;
            }
        }
    }

    /// Clears every press.
    pub fn clear(&mut self) {
        self.texels.fill(CLEAR);
        self.dirty = true;
    }

    /// Centres the field on ground at `eye`, clearing the texels that wrap onto ground the move brought into view.
    pub fn recentre(&mut self, eye: Vec3) {
        let (now, cells) = ([self.cell(eye.x), self.cell(eye.z)], self.across as i64);
        for axis in 0..2 {
            let (old, new) = (self.centre[axis], now[axis]);
            if (new - old).abs() >= cells {
                self.clear();
            } else if new > old {
                self.clear_cells(axis, old + cells / 2..new + cells / 2);
            } else {
                self.clear_cells(axis, new - cells / 2..old - cells / 2);
            }
        }
        self.centre = now;
    }

    // Clears the columns (axis 0) or rows (axis 1) the cells wrap onto. Ground that was clear already is no change, so a blank field isn't copied up as the camera moves.
    fn clear_cells(&mut self, axis: usize, cells: Range<i64>) {
        for c in cells {
            for other in 0..self.across as i64 {
                let index = if axis == 0 { self.index(c, other) } else { self.index(other, c) };
                self.dirty |= self.texels[index][0] > 0;
                self.texels[index] = CLEAR;
            }
        }
    }

    // Whether the cell is in the window round the centre, the only ground the field holds.
    fn holds(&self, cell: [i64; 2]) -> bool {
        let half = self.across as i64 / 2;
        (0..2).all(|axis| (self.centre[axis] - half..self.centre[axis] + half).contains(&cell[axis]))
    }

    /// The field's texels, rows along x, as the texture holds them.
    pub fn texels(&self) -> &[[u8; 4]] {
        &self.texels
    }

    /// Whether the field changed since this last said so.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

// Scrolls the fields with the camera and lets presses rise at `decay_per_second`.
pub(crate) fn tend_field(mut field: ResMut<TroddenField>, mut far: ResMut<FarTrodden>, camera: Query<&GlobalTransform, With<Camera3d>>, time: Res<Time>) {
    if let Ok(camera) = camera.single() {
        field.recentre(camera.translation());
        far.0.recentre(camera.translation());
    }
    // a level is a 255th, so a slow decay is saved up until a whole level is due
    field.carry += field.decay_per_second * time.delta_secs();
    let levels = (field.carry * 255.0).floor();
    if levels >= 1.0 {
        field.carry -= levels / 255.0;
        field.decay(levels / 255.0);
    }
}

/// The fields as textures the land's shaders sample, the near one and the far one, copied up when they change.
#[derive(Resource)]
pub struct TroddenTextures {
    pub near: Handle<Image>,
    pub far: Handle<Image>,
}

pub(crate) fn make_textures(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let mut blank = |across: usize| {
        let mut image = Image::new(
            Extent3d { width: across as u32, height: across as u32, depth_or_array_layers: 1 },
            TextureDimension::D2,
            CLEAR.repeat(across * across),
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::default(),
        );
        // wrapping addresses are what make the field toroidal
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            ..Default::default()
        });
        images.add(image)
    };
    commands.insert_resource(TroddenTextures { near: blank(FIELD_TEXELS), far: blank(FAR_TEXELS) });
}

pub(crate) fn upload_fields(mut near: ResMut<TroddenField>, mut far: ResMut<FarTrodden>, textures: Option<Res<TroddenTextures>>, mut images: ResMut<Assets<Image>>) {
    let Some(textures) = textures else { return };
    for (field, texture) in [(&mut *near, &textures.near), (&mut far.0, &textures.far)] {
        if !field.take_dirty() {
            continue;
        }
        if let Some(mut image) = images.get_mut(texture) {
            image.data = Some(field.texels().as_flattened().to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::app::{App, Update};

    fn field_at(eye: Vec3) -> TroddenField {
        let mut field = TroddenField::default();
        field.recentre(eye);
        field
    }

    #[test]
    fn a_stamp_presses_the_ground_it_covers_and_eases_out_to_its_edge() {
        let mut field = field_at(Vec3::ZERO);
        field.stamp(Vec2::new(3.0, 3.0), 2.0, 1.0, Vec2::new(0.0, 5.0), StampMode::Max);
        let (heart, direction) = field.sample(Vec2::new(3.1, 3.1));
        assert!(heart > 0.95, "{heart}");
        assert!(direction.distance(Vec2::Y) < 0.02, "{direction}");
        let (rim, _) = field.sample(Vec2::new(4.6, 3.0));
        assert!(rim > 0.0 && rim < heart, "{rim}");
        assert_eq!(0.0, field.sample(Vec2::new(5.5, 3.0)).0);
        assert_eq!((0.0, Vec2::ZERO), field.sample(Vec2::new(-20.0, 7.0)));
    }

    #[test]
    fn max_keeps_the_stronger_press_and_blend_moves_toward_the_new_one() {
        let mut field = field_at(Vec3::ZERO);
        let at = Vec2::new(1.0, 1.0);
        field.stamp(at, 1.0, 0.8, Vec2::X, StampMode::Max);
        field.stamp(at, 1.0, 0.3, Vec2::Y, StampMode::Max);
        let (strength, direction) = field.sample(at);
        assert!((strength - 0.8).abs() < 0.01 && direction.distance(Vec2::X) < 0.02, "{strength} {direction}");
        // a stamp's rim takes only part of the way
        field.stamp(at + Vec2::X * 0.7, 1.0, 0.2, Vec2::Y, StampMode::Blend);
        let (blended, turned) = field.sample(at);
        assert!(blended < strength && blended > 0.25, "{blended}");
        assert!(turned.y > 0.1 && turned.x > 0.1, "{turned}");
    }

    #[test]
    fn decay_takes_strength_off_and_clears_what_runs_out() {
        let mut field = field_at(Vec3::ZERO);
        let at = Vec2::new(2.0, 2.0);
        field.stamp(at, 1.0, 0.5, Vec2::X, StampMode::Max);
        let before = field.sample(at).0;
        field.decay(0.2);
        assert!((before - field.sample(at).0 - 0.2).abs() < 0.01);
        field.decay(0.4);
        assert_eq!((0.0, Vec2::ZERO), field.sample(at));
    }

    #[test]
    fn a_slow_decay_is_saved_up_until_a_level_is_due() {
        let mut app = App::new();
        app.insert_resource(TroddenField { decay_per_second: 0.01, ..Default::default() });
        app.init_resource::<Time>().init_resource::<FarTrodden>();
        app.add_systems(Update, tend_field);
        app.world_mut().resource_mut::<TroddenField>().stamp(Vec2::ONE, 1.0, 1.0, Vec2::X, StampMode::Max);
        for _ in 0..100 {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(50));
            app.update();
        }
        // five seconds at 0.01 a second, though each frame's share is far under a level
        let held = app.world().resource::<TroddenField>().sample(Vec2::ONE).0;
        assert!((held - 0.95).abs() < 0.015, "{held}");
    }

    #[test]
    fn presses_stay_on_their_ground_as_the_camera_moves_and_wrapped_ground_comes_in_clear() {
        let mut field = field_at(Vec3::ZERO);
        let here = Vec2::new(10.0, -4.0);
        field.stamp(here, 1.0, 1.0, Vec2::X, StampMode::Max);
        field.recentre(Vec3::new(30.0, 0.0, 12.0));
        assert!(field.sample(here).0 > 0.9, "a small move keeps what it leaves behind");
        // a field's width on, the press is off the field, and the ground its texels wrapped onto came in clear
        field.recentre(Vec3::new(10.0 + FIELD_BLOCKS, 0.0, -4.0));
        assert_eq!(0.0, field.sample(here).0);
        assert_eq!(0.0, field.sample(here + Vec2::X * FIELD_BLOCKS).0);
        // and it stays clear coming back
        field.recentre(Vec3::new(10.0, 0.0, -4.0));
        assert_eq!(0.0, field.sample(here).0);
    }

    #[test]
    fn a_stamp_at_the_windows_edge_stops_there_and_never_wraps_onto_the_far_side() {
        let mut field = field_at(Vec3::new(0.0, 0.0, 0.0));
        // the window's last column is slot 127, and slot 128 is the far side's first, which the stamp must not reach
        let edge = Vec2::new(FIELD_BLOCKS * 0.5 - TEXEL_BLOCKS, 0.25);
        field.stamp(edge, 0.5, 1.0, Vec2::X, StampMode::Max);
        assert!(field.sample(edge).0 > 0.5);
        assert_eq!(0.0, field.sample(edge + Vec2::X * 2.0 * TEXEL_BLOCKS).0, "past the window is off the field");
        let marked = field.texels().iter().filter(|t| t[0] > 0).count();
        assert!((1..=9).contains(&marked), "{marked}");
        field.recentre(Vec3::new(FIELD_BLOCKS, 0.0, 0.0));
        assert!(field.texels().iter().all(|t| t[0] == 0), "a full width on, all that was there is gone");
    }

    #[test]
    fn a_big_jump_clears_everything() {
        let mut field = field_at(Vec3::ZERO);
        field.stamp(Vec2::ONE, 4.0, 1.0, Vec2::X, StampMode::Max);
        field.recentre(Vec3::new(5000.0, 0.0, 0.0));
        assert!(field.texels().iter().all(|t| t[0] == 0));
    }

    #[test]
    fn the_far_field_holds_a_track_hundreds_of_blocks_off_and_is_copied_up_only_when_one_changes() {
        let mut far = FarTrodden::default().0;
        far.take_dirty();
        far.recentre(Vec3::new(40.0, 0.0, 0.0));
        assert!(!far.take_dirty(), "blank ground scrolled in is no change");
        far.decay(0.1);
        assert!(!far.take_dirty(), "nothing pressed has nothing to rise");
        let off = Vec2::new(440.0, -300.0);
        far.stamp(off, 3.0, 0.6, Vec2::X, StampMode::Max);
        assert!(far.take_dirty() && far.sample(off).0 > 0.3, "{:?}", far.sample(off));
        far.recentre(Vec3::new(-300.0, 0.0, 0.0));
        assert!(far.take_dirty() && far.sample(off).0 == 0.0, "left behind");
    }

    #[test]
    fn the_shader_wraps_by_the_fields_width() {
        let shader = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/shaders/foliage.wesl")).unwrap();
        assert!(shader.contains(&format!("const TRODDEN_BLOCKS: f32 = {FIELD_BLOCKS:?};")), "{FIELD_BLOCKS:?}");
        assert!(shader.contains(&format!("const FAR_TRODDEN_BLOCKS: f32 = {FAR_BLOCKS:?};")), "{FAR_BLOCKS:?}");
    }
}
