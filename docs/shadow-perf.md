# Shadow pass performance

Findings from reading Bevy 0.20's shadow path and counting what the sun's cascades are handed. No GPU was available, so every number below is a CPU-side submission count (triangles in meshes that pass each cascade's frustum), not a GPU time. The A/B list at the end settles which costs dominate on a real card.

Tool: `cargo run --release --example shadow_cull -- [shadow distance in blocks] [cascades] [camera pitch]`. It loads the start area headless, builds the cascades with Bevy's own `build_directional_light_cascades` for 15 sun positions (5 to 85 degrees up, ahead, beside and behind the camera), and applies `check_dir_light_mesh_visibility`'s test to every terrain mesh. Seed 1, spawn in jungle, 90 degree vertical fov, 16:9. Build with `--ignore-rust-version` if the toolchain is 1.97.0.

## Implemented options 1 and 3

**Option 1, the swept-hull pruning, was removed (2026-11-02).** A rendered A/B (RTX 2060, three views, `OCHRE_NO_PRUNE`) gave a shadow pass of 2.78 / 2.64 / 2.56 ms with it and 2.79 / 2.65 / 2.55 ms without, and main-world CPU of 1.50 ms with it and 1.49 without. It trimmed the CPU-side caster list but neither GPU nor CPU time moved. `ochre-world::shadow` and `CasterHull` are gone, and `shadow_cull` now counts what Bevy's frustum test hands each cascade. The text below is history.

`ochre-world::shadow::prune_shadow_casters` runs after Bevy's light visibility check. Each cascade
keeps terrain intersecting its camera slice swept indefinitely toward the fitted shadow sun.
The unbounded sweep also covers very low sunlight and casters above the configured world height.
Camera-relative plane offsets avoid precision loss far from the origin. The hull is expanded by
four shadow texels, the light's receiver biases, and 0.3 blocks for foliage sway. Unknown casters
and explicit culling opt-outs keep Bevy's result. When `WORLD_CURVE.is_flat_at` becomes false
(100 blocks above sea), the system keeps Bevy's whole list.

Terrain meshes are split before GPU packing, after the existing generation and group merge.
Leaf holes and flora go to a cutout child mesh; ground and already-solid coarse leaves use a
`non_cutout` material. This classification survives camera fade material swaps. Its orthographic
shadow pipeline omits the fragment stage on GPUs with native depth-clip control. GPUs requiring
`UNCLIPPED_DEPTH_ORTHO_EMULATION` retain the fragment depth write. Camera passes remain masked,
including with `solid_leaves`, so their LOD fade still discards the same pixels. The material
binding remains necessary for vertex curvature and sway. This optimization removes fragment
work, not the material binding. Splitting adds a draw for mixed ground/foliage meshes; splitting
and packing both run on the terrain worker tasks, including LOD tasks.

Headless check on 2026-10-26, `OCHRE_SEED=1 cargo run --release --example shadow_cull -- 512 3 0`,
with the current settings (16 full-detail chunks, LOD base 16) and the cached seed-1 map:

| Mean over 15 sun positions | Triangles |
|---|---:|
| Camera view | 1.799M |
| Bevy shadow visibility | 2.365M |
| After swept hull | 1.083M (54% fewer) |
| Retained geometry eligible for no fragment stage | 1.054M (97.3%) |

These are submission counts, not GPU timings. They use the runtime hull implementation and include
cutout children and visible inner leaves. They are not directly comparable with the earlier jungle
counts below, which used different settings and world data. GPU frame-time p99 and visual checks
of low sun, LOD swaps, and the curvature transition remain required on a rendered run.

`bench` generation vertex counts match exactly before and after: 620,695 chunk vertices and 311,077
LOD vertices, with every level unchanged. Tests cover the split's attributes and triangle winding,
solid coarse leaves, fade classification, native/emulated shadow specialization, swept bounds,
and the runtime curved-world fallback. The prepass compiles through Bevy's WESL processor for
both material classes in camera, native-shadow and emulated-shadow configurations.

The settings test now matches the checked-in full-detail distance of 16 chunks and covers the
new cloud resolution presets. All 353 workspace unit tests, doc tests and release Clippy pass.
`lod_sim` at seed 1 flags one persistent surface chunk after stopping on
both the original branch code and the changed code; it is an existing coverage issue, not
evidence of a new gap from this split.

## Plants on the ground leave the shadow pass (2026-12-17)

Plants cast no shadow, but the vertex shader only collapsed them, so every blade of the carpet and every fern was still fetched and swayed in all four cascades. `shadow_mesh::split_casters` now puts them in a mesh of their own marked `NotShadowCaster`. Branches held up on a plant's stem still cast.

On an RTX 2060 at 3440x1440 the pass fell from 6.5 ms to 5.8 at a spawn on open grass (medians of three runs each, ranges 6.4 to 7.0 and 5.8 to 6.0, scaled to one clock) and by 13% in a thicket (three toggled pairs, none overlapping). Cutting no holes in leaves' shadows saved nothing, so the pass is bound by vertices and draws, not fragments. Three cascades in place of four saved a further 1.3 to 1.6 ms and 512 blocks in place of 1024 saved 0.6 to 0.8, both visible.

The lit faces' lookups of the map are cut too. A face turned far enough from the sun skips them (`shadow_matters`), as the map can't change its light. The sun's half-tone lookups (`light_near` in `world_light.wesl`) take one tap a cascade where the shadow's edge takes nine, and the second is skipped once the first finds light. Together they took the opaque pass from 3.2 to 2.6 times the fixed-work passes in a thicket, about 2 ms, and 0.3 to 0.5 ms on open grass, with no difference in stills.

## Original baseline

Defaults (1024 blocks, 3 cascades, 2048 maps): bounds 20 / 143 / 1024, texels 0.04 / 0.29 / 2.04 blocks.

| | triangles (mean over 15 suns) |
|---|---|
| camera view (drawn twice, depth prepass and main) | 2.6M |
| cascade 0 | 0.10M (61% leaves or flora) |
| cascade 1 | 1.58M (50%) |
| cascade 2 | 3.96M (24%) |
| shadows in all | 5.6M, 2.2x the view |

- Cascade 2's light-space square is 4177 blocks wide (the far plane's diagonal), over 9x the area of the slice it serves. It always contains the whole full-detail disc (1.96M triangles, every triangle of it) plus LOD levels 1 to 4, much of it behind or beside the camera.
- At 2.04 blocks a texel, everything drawn at full detail or level 1 in cascade 2 is under a texel across. About 2.4M of its 4.4M triangles (side sun) add almost nothing.
- Near cascades are mostly leaves and flora, which are alpha tested.
- Cascade count costs a lot: 2 cascades 4.1M, 3 cascades 5.6M, 4 cascades 7.1M.
- Bevy culls casters against each cascade's box with near-plane culling off, so nothing limits them to what can shadow the view.

## Options, best first

These are the original proposals. Options 1 and 3 are implemented as described above.

1. **Swept-hull caster culling (CPU only, no visual change).** A caster matters only if it lies in the hull of the cascade's view slice and that slice swept toward the sun up to `WORLD_HEIGHT`. Pruning `CascadesVisibleEntities` after `SimulationLightSystems::CheckLightVisibility` with it cut shadow triangles 5.6M to 2.8M (1.07x the view). It cut 43 to 51% at pitch -35, 0 and 20. Cascade 1 loses most (1.58M to 0.61M). Needs a fallback to Bevy's list when the curve bends the land (camera over about 100 blocks above sea, see `curvature.rs`), as flat AABBs stop matching drawn positions there. Low sun sweeps far, so the gain shrinks at 5 degrees (about 20%).
2. **Settings, visual trade.** Shadow distance 64 to 32 chunks: 4.2M (1.6x), hull 2.2M. 24 chunks: 3.7M. Shadows already fade from 80% of reach, so the loss is far hill shadows. Fewer cascades hurt near shadows (a 2 cascade split puts 2 block texels at 20 blocks). Combine with 1 for 512 blocks and 3 cascades at 0.84x the view.
3. **Drop the fragment stage for non-cutout geometry.** `ChunkMaterial` is `AlphaMode::Mask` with custom prepass shaders, so every shadow draw runs the fragment shader (discard, late depth write) and binds the material, even for ground. `prepass_reads_material()` rules out Bevy's depth-only fast path, but `specialize` can set `descriptor.fragment = None` for orthographic views on a material flagged non-cutout. That needs the mesher to split leaves and flora into their own mesh (`inner_leaves` already shows the pattern) and fading to stay `Mask` in the camera prepass. Bench vertex totals must not change.
4. **Cascade-aware shadow proxies or caching.** Cascade 2 could draw coarse LOD geometry instead of the full-detail disc, using render layers (light sees layers 0 and 1, camera only 0) and a per-cascade filter on the visible lists. Re-rendering cascade 2 only every few frames needs a patched `bevy_pbr` shadow node. Both are large. Try 1 to 3 first.
5. **Smaller things.** Fading-out meshes could be `NotShadowCaster` once shadows stop dithering (see below), saving the doubled geometry during the 1.5 s swap. `DirectionalLightShadowMap::size` is not exposed. Dropping it to 1024 cuts shadow fill 4x if fill matters.

## Fade guard correction

The fade dither and depth push now use `!VIEW_PROJECTION_ORTHOGRAPHIC`. Their previous guard,
`!UNCLIPPED_DEPTH_ORTHO_EMULATION`, disabled them only on GPUs requiring depth-clamp emulation,
so native desktop shadow views also dithered and pushed their depth. This correction keeps
camera fading while allowing non-cutout shadows to omit their fragment stage safely.

## A/B on a GPU

Read the per pass GPU ms in the debug overlay (`OCHRE_STATS=1`). Change one thing at a time in `assets/settings.toml`:

- `shadow_cascades = 2`, `shadow_distance = 32`: how far geometry scales the cost.
- `[debug] solid_leaves = true`: removes leaf holes, to isolate alpha-cutout cost (flora still has holes).
- `still_leaves = true`: vertex sway cost, expected small.

If `solid_leaves` moves the shadow pass little, the pass is geometry bound and options 1 and 2 are the work. If it moves it a lot, option 3 comes first.

## Flicker from the sun's movement

Shadow edges crawl a texel at a time as the sun moves, since turning the light moves every texel's footprint on the ground, even though Bevy snaps each cascade's centre to whole texels so camera movement doesn't swim them. The sun turns 0.0167 degrees a second, so a texel is crossed about every 7 s per edge. The near cascade's texels are about 0.04 blocks, several pixels wide, the middle one's 0.3 and the far one's 2. Two changes, neither measured with a meter, only checked by eye:

- The camera uses `ShadowFilteringMethod::Gaussian`. `Temporal` relies on TAA to average its jitter, which it can't while the camera moves, so far edges fizzed. Gaussian is unjittered and its wider kernel suits the painted shadows.
- The shadow map's sun angle holds for `SHADOW_STEP_TICKS` (3 s) and jumps to the next, with no slide. The earlier 20 Hz step moved 0.0008 degrees at a time, which is effectively continuous and so never held a shadow still. Between steps the maps are static. A step is a pop of about 0.4 texel in the near cascade, and under 1 in the far one.

If flicker remains, the options still open are 4096 maps or tighter cascades (about 1 ms for 4096 on the RTX 2060), prefiltered shadow maps, and replacing the far cascades with a horizon map from the world heightmap, one sample per far fragment. Leaf shadows (alpha cut at a distance-dependent mip) and low-sun slope acne are separate causes this doesn't touch.

## A shadow that changes shape as the camera nears it

Bevy scales both shadow biases by a cascade's texel size, so its defaults (depth 0.02, normal 1.8) pushed a far shadow's edge blocks off, and the shadow came out a different shape once the camera was near enough for a finer cascade. The same two-texel-wide shapes also differed between cascades at 7x steps in texel size.

Measured on seed 11's canyon plateau, 1 s stills of the shadow mask looking straight down from 30, 80 and 250 blocks, each against a 4 cascade 8192 map with biases 0.5 and 0.01 (mean absolute difference over the frame, 0 to 255):

| config | 30 | 80 | 250 | GPU ms (savanna, 1080p, RTX 2060) |
|---|---:|---:|---:|---:|
| 3 cascades, 2048, Bevy biases (before) | 18.0 | 13.8 | 22.4 | 12.6 |
| 4 cascades, 2048, biases 0.6 and 0.01, overlap 0.4 (tried, striped) | 7.0 | 8.9 | 11.9 | 13.5 |
| the same at 4096 (`shadow_resolution = 4096`) | 4.2 | 5.3 | 7.6 | 16.9 |
| 3 cascades, biases only | 9.4 | 5.4 | 13.2 | |
| 4 cascades, biases 0.3 and 0.005 | 9.6 | 9.8 | 12.5 | |

What did not matter, from frame to frame change over a slow camera path with and without shadow maps: the filtering method (Temporal, Gaussian, Hardware2x2), map size, cascade count and overlap, and the sun's 3 s stepping each moved it under 2%. Grass tufts' shadows account for all of the shadow-driven change over savanna, but that is moving content, not crawl. Lower biases (0.3, 0.005) came out worse than 0.6 and 0.01.

Those low biases left fine stripes of self-shadowing over gentle sand slopes within about 100 blocks. Raising the depth bias to 0.06 or 0.1 barely helped, and a normal bias of 1.0 left some, so only Bevy's 1.8 cleared them. The sun's biases are Bevy's again, and `world_light.wesl` scales the normal passed to the shadow lookup down to a third of itself between 60 and 400 blocks, where a texel is wide enough for the bias to move an edge by blocks. The cascades are four, overlapping by 40%, as measured above.

The stripes that stayed were along shadow edges on faces the sun grazes: teeth about a block wide, which jumped each time the sun stepped. They are the ground mesh's own facets (about a block across, tilted a little differently) shadowing each other, so a lift in texels did nothing, and a lift in blocks did. `FACET_LIFT` in `world_light.wesl` moves the lookup 0.6 blocks toward the sun. Teeth in a 1920x1080 crop at the canyon, mean absolute step between neighbouring pixels (lower is smoother): 1.36 with no lift, 1.21 at 0.3, 1.15 at 0.6, 1.10 at 1.0, which also shrank shadows visibly.

Run the sandbox from the target directory `cargo metadata` names, not `target/` in a worktree, which can hold a stale binary.
