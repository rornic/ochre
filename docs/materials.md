# Painted materials

Terrain faces whose tile has a painted material draw it from a 512px layer sampled by world position, so one texture covers many blocks and ignores block edges. Leaves and flora draw RGBA layers of the same array across their tile's own uv (see Foliage below). Water has no texture, and is a constant in `water.wesl`. Design: `docs/designs/painted-world-space-materials.md`.

## What is painted

`Tile::material_layer` (`ochre-base/src/block.rs`) maps a tile to a layer, and `MATERIAL_FILES` lists the layers in order, each `assets/textures/materials/<name>.png`, 512x512 opaque sRGB. Painted: Stone, Dirt, GrassTop, Sand, Snow, Limestone, Clay, Basalt, Marble, Granite, Shale, SandstoneTop, Gravel, Ice, LogBark, LogEnd and the eight compacted rocks. Grass sides draw the GrassTop layer, as the top does, tinted the same, sandstone sides draw SandstoneTop and snow sides draw Snow. The steppe's ground, `steppe_top` (`Tile::SteppeTop`), is the last layer, after the foliage so no layer number moves: grass tops on steppe draw it instead of GrassTop, see `docs/climate.md` (Steppe). It is grey at grass's mean like GrassTop, with sparse small coloured pebbles and no cracks, and `.claude/skills/block-textures/steppe_ground.py` makes it. Each compacted rock has its own layer, its rock's layer at 85% brightness, made by `materials.py` so it stays recognisably packed harder. `BlockType::Rock` (drawn with `Tile::Stone`, which has no layer of its own and draws shale's) is a placeholder, not a rock: the terrain rules lay it wherever there is rock, and `rocked()` in `generator/terrain.rs` turns it into the rock the geology has there, so a finished world has none (on two seeds sampled, none of the surface or the rock 25 blocks down). Boulders and outcrops take the rock at their foot as well. `BlockType::CompactedRock` is the same for the packed rock under the ground, drawn with compacted shale's layer. `MATERIAL_LAYER_TABLE` in `block_texture.wesl` is the shader's copy by atlas cell, and a test in `material.rs` checks it against `material_layer`.

LogBark is brush strokes, not SDXL: `bark.py` in the block-textures skill paints long raised ridges between warm dark-brown furrows that run up the trunk and part and join round them, never as lone slits, each ridge lit down one edge and laid in a few flat tones. A ridge is about a side of a trunk across, and the furrows are dark enough to read on a side but never near black, so any side shows a patch of bark, not a stray mark. Each side of a trunk takes its own tone of it, 0.7 to 1 of the layer, and each log's quads stray a little more (`FACET_TONE` and `QUAD_STRAY` in `trees_mesh.rs`), so its facets read as strokes, and its corners are pushed in or out by a tenth of its radius (`ROUGH`). The tones ride in the vertex colour, so no vertex is added. A far trunk takes their mean.

GrassTop is greyscale at the mean `GRASS_TEXTURE_MEAN` assumes, because the biome tint multiplies it. `block_mean` rows for painted tiles come from their layers (`materials.py`), and a test checks every row against its texture.

## Foliage

Leaves and ground flora are the last painted tiles: `Tile::foliage_layer` maps them to RGBA layers 22 to 34 of the materials array (`leaves`, then `tall_grass`, `fern`, `poppy`, `dandelion`, `short_grass`, `seed_grass`, `feather_grass`, `steppe_flower`, `shrub`, `heath`, `spray`, `spray_wide`, in `FIRST_FLORA` order). `steppe_top`, the steppe's ground, follows them as layer 35. A small plant goes before `shrub`, since the shaders take every tile from the shrub on as a big plant. They aren't projected by world position: the depth and shadow passes have no normals to choose a plane by, and they must cut holes exactly as the main pass does. So they keep their tile uv. The leaves layer is seamless and repeats every block, its holes the painted gaps between leaf clumps; a plant's sprite is drawn once across its quad, clamped half a texel in.

- Alpha is cut in `block_alpha_at` (`block_texture.wesl`), by the main pass, the depth prepass and the sun's shadow pass alike, at a mip level that depends on distance, `foliage_level` for the camera's view and a blurrier one for shadow maps (`cut_level` in `world_prepass.wesl`). A 512px sprite is far finer than a pixel past a block or two, so cut at full detail it would shimmer. `foliage_cut` scales alpha up as the level climbs so thin leaves and stems still pass the 0.5 cut when blurred: a meadow stays a meadow a few blocks off, and distant crowns go solid, as the shadows already did.
- Colour mips are alpha weighted (`mip_tiles`), so a hole doesn't darken what's left, and a mip texel with no cover under it keeps the plain average of the colour painted there. Clear texels carry the colour of the nearest drawn one, all the way out (`bleed` in `foliage.py`), so bilinear lookups near an edge find colour. Without both, big sprites had a black rim at a distance, since a blurred alpha cut draws texels past an edge and the mips and the fill gave them black.
- Rock layers are tinted too, in the cold only: the mesher multiplies marble, limestone, granite, shale, basalt and `Rock` faces by a plain grey vertex colour (`GrassTint::weathered_at`, `docs/climate.md`), the same vertex colour that tints grass. The shader multiplies a painted layer by it, then by `ROCK_COOL` for the neutral rocks.
- The tinted layers (leaves, grass, short grass, seed grass, fern, shrub) are greyscale at the mean the climate tint assumes: 0.25 linear for leaves (`LEAF_TEXTURE_MEAN`), 0.5 for the grasses, 0.3 for the fern, 0.27 for the shrub. Heath keeps its colour, a muted deep reddish brown. Poppy, dandelion and steppe flower are coloured heads over greyscale stems and leaves at the grass's 0.5, and `stem_tint` in `foliage.wesl` gives the vertex tint to the texels with a saturation under about 0.1 to 0.3 and none to the heads, so the stems take the climate's tint as the grass round them does (`Tile::stem_tinted`, `foliage.py:level_stems`). Keep a head's colour saturated past that, or it goes green.
- Shrubs and heath are cut at no more than mip level 5 and at a coverage of 0.3, not the 0.1 that keeps thin grass from vanishing (`BIG_FLORA_*` in `block_texture.wesl`, `FIRST_BIG_FLORA_CELL`). Past level 7, from about 70 blocks, one mip texel is half the sprite, and its average passes a 0.1 cut whole, so the quad above the mound would be drawn solid, a flat slab (half of a heath's quad from 70 blocks, all of a shrub's from 135). A test replays the cut on the layers.
- Shrubs and heath are plants up to three blocks across: one to a block, drawn as six planes in a star, 30 degrees apart, that reach past it (`SHRUB_HALF_WIDTH` and the rest in `mesh.rs`). Plants cast no sun shadow (`world_prepass.wesl`). Tests check the sprites' clear top and sides, and the leaves' coverage.
- `foliage.py` makes them: leaves from an SDXL candidate with holes cut where it is darkest, plants as brush strokes drawn at 2x and filled with a painting's tone, since SD can't draw a lone plant on transparency.
- `block_mean` rows come from the layers.

## How it draws

- The vertex shader (`world.wesl`) picks the plane from the normal (top faces use world xz, sides xz or zy with up as the texture's up) and writes block-unit coordinates into `uv`. They are the local position plus the chunk origin reduced modulo the period, which is exact in f32 because the period is a power of two. Atlas faces keep tile counts in `uv`. Coarse LOD cells draw their mean, and tree boxes their leaves layer.
- The fragment shader takes one array sample per painted fragment, or the layer's mean once a block is under a pixel (`MEAN_BLOCK_RATE`). Slow world-space noise (`drift`) shifts brightness and warmth to hide the repeat, with no extra sample.
- The mesher and vertex attributes are unchanged, so `bench` vertex counts do not move.

## Lighting

`assets/shaders/terrain_detail.wesl` is a hook a game replaces with a file of the same path: it is given where a painted surface pixel is, its colour, its layer, its baked occlusion and how both step per pixel, and returns the normal to light by and a colour multiplier. The engine's own is the identity.

Every face, painted or not, is lit by the painterly model (`painterly.wesl`): wrapped sun, painted two-tone shadows that keep a surface's hue, an Oklab chroma grade and a gentler AO, with a warmer haze and grade. It is described in `docs/designs/painterly-lighting.md`.

Gravel is tiled three times over (`SCALE` in `materials.py`), since its painted cobbles were a block or more across: the features are that much smaller, and still seamless. Shale is painted as slate, dark blue-grey and split along thin parallel cleavage, and compacted shale is that at 85%. There is no stone layer, as the placeholder rock draws shale's, see `NO_LAYER` in `materials.py`. `python materials.py Shale` installs named layers only, keeping the rest as committed. Gravel is also pulled halfway to grey (`DESATURATE`), as its orange cobbles read as bright pink scree.

## Settings

`[renderer]` in `assets/settings.toml`: `material_period` (blocks before the texture repeats, a power of two up to 64, default 8) and `material_anisotropy` (1 to 16, default 8). Both need a restart. The sandbox reads `OCHRE_RESOLUTION=WxH` and `OCHRE_NOVSYNC=1` to read frame times at a fixed size.

## The fps gate

A change passes if the median frame time at spawn stays at 16.7 ms or lower (60fps) at 1920x1080 on the RTX 2060. Run `OCHRE_SEED=1692045686 OCHRE_RESOLUTION=1920x1080 OCHRE_NOVSYNC=1 OCHRE_STATS=1` for 80 s, three runs, and log the overlay's median in `docs/terrain-perf.md` next to the baseline. If it fails, lower anisotropy first, then paint off for LOD cells beyond a distance.

## Open

- The mesher and `block_mean` still index tiles by their old atlas cell (`Tile::atlas_cell`), now only an id. Renaming it needs no renumbering.
- A log's end grain is a world-space layer, so its rings aren't centred on the trunk, and a chamfered trunk top blends the end grain, not the bark, into the wall at its rim.
- Leaves repeat per block, so a faint block grid shows in near canopies, and tree crowns are still cubes. Painting them in world space needs normals in the shadow pass or a mesher change.
- Blended material boundaries are not built, and the biome is not available to the shaders, so painterly constants can't vary per biome yet. The one thing they know of it is the frost factor of the biome under the camera (`docs/climate.md`).
