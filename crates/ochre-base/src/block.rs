#[derive(Debug, Default, PartialEq, Eq, Copy, Clone, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BlockType {
    #[default]
    Air,
    // stone as the terrain rules lay it, before `rocked` turns it into the rock the geology has there
    Rock,
    Grass,
    Sand,
    Water,
    Snow,
    Log,
    Leaves,
    Dirt,
    Gravel,
    Ice,
    Sandstone,
    // ground flora, drawn as two crossed quads, see `BlockType::is_flora`
    TallGrass,
    Fern,
    Poppy,
    Dandelion,
    ShortGrass,
    SeedGrass,
    // bigger plants, up to two blocks across, see `mesh_flora`
    Shrub,
    Heath,
    // stone packed hard under the ground, which only explosives break
    CompactedRock,
    // the rocks of the geology, see `TerrainSource::rock`, each with a compacted form
    Limestone,
    Clay,
    Basalt,
    Marble,
    CompactedLimestone,
    CompactedClay,
    CompactedBasalt,
    CompactedMarble,
    CompactedSandstone,
    Granite,
    Shale,
    CompactedGranite,
    CompactedShale,
    // the steppe's grass and flower, flora like the rest: last so no stored block's number moves
    FeatherGrass,
    SteppeFlower,
    // the jungle's tall ferns and the savanna's long grass, drawn at a larger size: last again
    BigFern,
    LongGrass,
    // blocks a game names and paints itself, see `GameBlock`: last so no stored block's number moves
    Game0, Game1, Game2, Game3, Game4, Game5, Game6, Game7, Game8, Game9, Game10, Game11, Game12, Game13, Game14, Game15,
}

impl BlockType {
    pub fn occlusion_weight(&self) -> f32 {
        match self {
            BlockType::Air => 0.0,
            _ if self.is_flora() => 0.0,
            BlockType::Water => 0.4,
            BlockType::Leaves => 0.3,
            _ => 1.0,
        }
    }

    // How many levels of sky light this block takes from light passing through it, all of it if opaque.
    pub fn light_opacity(&self) -> u8 {
        match self {
            BlockType::Air => 0,
            _ if self.is_flora() => 0,
            BlockType::Leaves => 1,
            BlockType::Water => 2,
            _ => crate::MAX_LIGHT,
        }
    }

    // Whether the player is kept out of it: grass and flowers are walked through.
    pub fn is_solid(&self) -> bool {
        !matches!(self, BlockType::Air | BlockType::Water) && !self.is_flora()
    }

    // Whether the faces of blocks behind this one are hidden by it. Leaves have holes.
    pub fn is_opaque(&self) -> bool {
        self.light_opacity() == crate::MAX_LIGHT
    }

    // Whether the player can point at it: looks through air, water and leaves (drawn as cards) to what's past.
    pub fn is_targetable(&self) -> bool {
        !matches!(self, BlockType::Air | BlockType::Water | BlockType::Leaves)
    }

    // Whether the player can break it. Compacted rock only gives way to explosives.
    pub fn is_breakable(&self) -> bool {
        self.is_targetable() && !self.is_compacted()
    }

    pub fn is_compacted(&self) -> bool {
        matches!(
            self,
            BlockType::CompactedRock
                | BlockType::CompactedLimestone
                | BlockType::CompactedClay
                | BlockType::CompactedBasalt
                | BlockType::CompactedMarble
                | BlockType::CompactedSandstone
                | BlockType::CompactedGranite
                | BlockType::CompactedShale
        )
    }

    // This rock packed hard, as it lies deep under the ground.
    pub fn compacted(&self) -> BlockType {
        match self {
            BlockType::Rock => BlockType::CompactedRock,
            BlockType::Limestone => BlockType::CompactedLimestone,
            BlockType::Clay => BlockType::CompactedClay,
            BlockType::Basalt => BlockType::CompactedBasalt,
            BlockType::Marble => BlockType::CompactedMarble,
            BlockType::Sandstone => BlockType::CompactedSandstone,
            BlockType::Granite => BlockType::CompactedGranite,
            BlockType::Shale => BlockType::CompactedShale,
            other => *other,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            BlockType::Air => "air",
            BlockType::Rock => "rock",
            BlockType::Grass => "grass",
            BlockType::Sand => "sand",
            BlockType::Water => "water",
            BlockType::Snow => "snow",
            BlockType::Log => "log",
            BlockType::Leaves => "leaves",
            BlockType::Dirt => "dirt",
            BlockType::Gravel => "gravel",
            BlockType::Ice => "ice",
            BlockType::Sandstone => "sandstone",
            BlockType::TallGrass => "tall grass",
            BlockType::Fern => "fern",
            BlockType::Poppy => "poppy",
            BlockType::Dandelion => "dandelion",
            BlockType::ShortGrass => "short grass",
            BlockType::SeedGrass => "seed grass",
            BlockType::Shrub => "shrub",
            BlockType::Heath => "heath",
            BlockType::FeatherGrass => "feather grass",
            BlockType::SteppeFlower => "steppe flower",
            BlockType::BigFern => "big fern",
            BlockType::LongGrass => "long grass",
            BlockType::CompactedRock => "compacted rock",
            BlockType::Limestone => "limestone",
            BlockType::Clay => "clay",
            BlockType::Basalt => "basalt",
            BlockType::Marble => "marble",
            BlockType::CompactedLimestone => "compacted limestone",
            BlockType::CompactedClay => "compacted clay",
            BlockType::CompactedBasalt => "compacted basalt",
            BlockType::CompactedMarble => "compacted marble",
            BlockType::CompactedSandstone => "compacted sandstone",
            BlockType::Granite => "granite",
            BlockType::Shale => "shale",
            BlockType::CompactedGranite => "compacted granite",
            BlockType::CompactedShale => "compacted shale",
            game => game.game_slot().and_then(game_block).map_or("game block", |b| b.name),
        }
    }

    // Plants on the ground: two crossed quads, not a cube, hiding and shading nothing.
    pub fn is_flora(&self) -> bool {
        matches!(
            self,
            BlockType::TallGrass
                | BlockType::Fern
                | BlockType::Poppy
                | BlockType::Dandelion
                | BlockType::ShortGrass
                | BlockType::SeedGrass
                | BlockType::FeatherGrass
                | BlockType::SteppeFlower
                | BlockType::Shrub
                | BlockType::Heath
                | BlockType::BigFern
                | BlockType::LongGrass
        ) || self.game_slot().and_then(game_block).is_some_and(|b| b.flora)
    }
}

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum Face {
    Top,
    Side,
    Bottom,
}

impl Face {
    pub fn of_normal_y(y: f32) -> Self {
        if y > 0.5 {
            Face::Top
        } else if y < -0.5 {
            Face::Bottom
        } else {
            Face::Side
        }
    }
}

// The tiles, in `generate.py`'s `TILES` order. A tile's cell is its id in mesh vertex alpha and the shaders' tables.
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
#[repr(u8)]
pub enum Tile {
    Stone,
    GrassTop,
    Sand,
    Water,
    Snow,
    LogBark,
    Leaves,
    GrassSide,
    Dirt,
    LogEnd,
    Gravel,
    Ice,
    SandstoneSide,
    SandstoneTop,
    SnowSide,
    CompactedStone,
    Limestone,
    Clay,
    Basalt,
    Marble,
    CompactedLimestone,
    CompactedClay,
    CompactedBasalt,
    CompactedMarble,
    CompactedSandstone,
    Granite,
    Shale,
    CompactedGranite,
    CompactedShale,
    SteppeTop,
    // mud and dead leaves under a forest's thickets, which grass ground draws there as it does the steppe's
    ForestFloor,
    TallGrass,
    Fern,
    Poppy,
    Dandelion,
    ShortGrass,
    SeedGrass,
    FeatherGrass,
    SteppeFlower,
    Shrub,
    Heath,
    // leafy branches held out from a thicket's stems, which no block draws, see `Tile::FIRST_SPRAY`
    Spray,
    SprayWide,
    // one per game block, drawing its game's material, after the flora so no engine tile moves
    Game0, Game1, Game2, Game3, Game4, Game5, Game6, Game7, Game8, Game9, Game10, Game11, Game12, Game13, Game14, Game15,
}

pub const TILE_COUNT: usize = 43;

// The painted materials in layer order, each `assets/textures/materials/<name>.png`; placeholder stone draws shale's.
pub const MATERIAL_FILES: [&str; 37] = [
    "dirt",
    "grass_top",
    "sand",
    "snow",
    "limestone",
    "clay",
    "basalt",
    "marble",
    "granite",
    "shale",
    "sandstone_top",
    "gravel",
    "ice",
    "log_bark",
    "log_end",
    "compacted_limestone",
    "compacted_clay",
    "compacted_basalt",
    "compacted_marble",
    "compacted_sandstone",
    "compacted_granite",
    "compacted_shale",
    // RGBA, drawn across a tile's own uv instead of by world position, see `Tile::foliage_layer`
    "leaves",
    "tall_grass",
    "fern",
    "poppy",
    "dandelion",
    "short_grass",
    "seed_grass",
    "feather_grass",
    "steppe_flower",
    "shrub",
    "heath",
    "spray",
    "spray_wide",
    // ground again, last so no layer above moves: the steppe's, drawn by `steppe_ground.py`
    "steppe_top",
    // and the forest's under its thickets, drawn by `forest_floor.py`
    "forest_floor",
];
pub const MATERIAL_LAYERS: usize = MATERIAL_FILES.len();

impl Tile {
    // The painted material layer a face draws instead of its atlas tile, if it has one.
    pub fn material_layer(self) -> Option<u8> {
        match self {
            Tile::Dirt => Some(0),
            Tile::GrassTop | Tile::GrassSide => Some(1),
            Tile::Sand => Some(2),
            Tile::Snow | Tile::SnowSide => Some(3),
            Tile::Limestone => Some(4),
            Tile::Clay => Some(5),
            Tile::Basalt => Some(6),
            Tile::Marble => Some(7),
            Tile::Granite => Some(8),
            // the placeholder rock draws as shale, whose flagstone was stone's
            Tile::Shale | Tile::Stone => Some(9),
            Tile::SandstoneTop | Tile::SandstoneSide => Some(10),
            Tile::Gravel => Some(11),
            Tile::Ice => Some(12),
            Tile::LogBark => Some(13),
            Tile::LogEnd => Some(14),
            // each compacted rock is its rock's layer packed darker, see `materials.py`
            Tile::CompactedLimestone => Some(15),
            Tile::CompactedClay => Some(16),
            Tile::CompactedBasalt => Some(17),
            Tile::CompactedMarble => Some(18),
            Tile::CompactedSandstone => Some(19),
            Tile::CompactedGranite => Some(20),
            Tile::CompactedShale | Tile::CompactedStone => Some(21),
            Tile::SteppeTop => Some(35),
            Tile::ForestFloor => Some(36),
            // a game's plant draws its layer as a sprite, see `foliage_layer`
            game if game.game_flora() => None,
            game if game as u8 >= Tile::Game0 as u8 => Some(MATERIAL_LAYERS as u8 + game as u8 - Tile::Game0 as u8),
            _ => None,
        }
    }

    // The RGBA layer a leaf or plant draws over its own uv, not its atlas tile; flora layers follow `FIRST_FLORA`.
    pub fn foliage_layer(self) -> Option<u8> {
        match self {
            Tile::Leaves => Some(Self::LEAVES_LAYER),
            flora if (Self::FIRST_FLORA as u8..Self::FIRST_GAME as u8).contains(&(flora as u8)) => {
                Some(Self::FIRST_FLORA_LAYER + flora as u8 - Self::FIRST_FLORA as u8)
            }
            game if game.game_flora() => Some(MATERIAL_LAYERS as u8 + game as u8 - Self::FIRST_GAME as u8),
            _ => None,
        }
    }

    // Whether it is a game block's tile its game made flora.
    fn game_flora(self) -> bool {
        self as u8 >= Self::FIRST_GAME as u8 && (game_flora_slots() >> (self as u8 - Self::FIRST_GAME as u8)) & 1 == 1
    }

    pub const LEAVES_LAYER: u8 = 22;
    pub const FIRST_FLORA_LAYER: u8 = 23;

    // What meshes carry in vertex alpha for `block_texture.wesl`.
    pub fn atlas_cell(self) -> f32 {
        self as u8 as f32
    }

    // Greyscale tiles that vertex colours tint to the climate's grass. Heath keeps its own colour.
    pub fn tinted(self) -> bool {
        matches!(
            self,
            Tile::GrassTop
                | Tile::GrassSide
                | Tile::SteppeTop
                | Tile::Leaves
                | Tile::TallGrass
                | Tile::Fern
                | Tile::ShortGrass
                | Tile::SeedGrass
                | Tile::FeatherGrass
                | Tile::Shrub
                | Tile::Spray
                | Tile::SprayWide
        )
    }

    // Coloured heads over greyscale stems and leaves: the vertex tint colours the stems, the heads keep their own colour.
    pub fn stem_tinted(self) -> bool {
        matches!(self, Tile::Poppy | Tile::Dandelion | Tile::SteppeFlower)
    }

    // The flora sprites whose coloured texels keep their colour under the tint, a bit each from the first flora's cell up: the `stem_tinted` flowers' heads, and the shrub's and sprays' woody stems under their tinted leaves.
    pub fn stem_tinted_flora() -> u32 {
        [Tile::Poppy, Tile::Dandelion, Tile::SteppeFlower, Tile::Shrub, Tile::Spray, Tile::SprayWide].iter().fold(0, |mask, t| mask | 1 << (*t as u8 - Tile::FIRST_FLORA as u8))
    }

    // The first of the flora sprites, which run up to the game blocks' tiles, see `BlockType::is_flora`.
    pub const FIRST_FLORA: Tile = Tile::TallGrass;
    // The first of the branches held up off the ground, flora that neither shrinks into its root with distance nor goes without a shadow, see `is_spray` in `foliage.wesl`.
    pub const FIRST_SPRAY: Tile = Tile::Spray;
    pub const FIRST_GAME: Tile = Tile::Game0;
}

impl BlockType {
    // The tile a face of this block draws. Flora draws its one sprite on both its quads.
    pub fn tile(&self, face: Face) -> Tile {
        match (self, face) {
            (BlockType::Air, _) => Tile::Stone, // never drawn
            (BlockType::Rock, _) => Tile::Stone,
            (BlockType::CompactedRock, _) => Tile::CompactedStone,
            (BlockType::Limestone, _) => Tile::Limestone,
            (BlockType::Clay, _) => Tile::Clay,
            (BlockType::Basalt, _) => Tile::Basalt,
            (BlockType::Marble, _) => Tile::Marble,
            (BlockType::CompactedLimestone, _) => Tile::CompactedLimestone,
            (BlockType::CompactedClay, _) => Tile::CompactedClay,
            (BlockType::CompactedBasalt, _) => Tile::CompactedBasalt,
            (BlockType::CompactedMarble, _) => Tile::CompactedMarble,
            (BlockType::CompactedSandstone, _) => Tile::CompactedSandstone,
            (BlockType::Granite, _) => Tile::Granite,
            (BlockType::Shale, _) => Tile::Shale,
            (BlockType::CompactedGranite, _) => Tile::CompactedGranite,
            (BlockType::CompactedShale, _) => Tile::CompactedShale,
            (BlockType::Grass, Face::Top) => Tile::GrassTop,
            (BlockType::Grass, Face::Side) => Tile::GrassSide,
            (BlockType::Grass, Face::Bottom) => Tile::Dirt,
            (BlockType::Sand, _) => Tile::Sand,
            (BlockType::Water, _) => Tile::Water,
            (BlockType::Snow, _) => Tile::Snow,
            (BlockType::Log, Face::Side) => Tile::LogBark,
            (BlockType::Log, _) => Tile::LogEnd,
            (BlockType::Leaves, _) => Tile::Leaves,
            (BlockType::Dirt, _) => Tile::Dirt,
            (BlockType::Gravel, _) => Tile::Gravel,
            (BlockType::Ice, _) => Tile::Ice,
            (BlockType::Sandstone, Face::Side) => Tile::SandstoneSide,
            (BlockType::Sandstone, _) => Tile::SandstoneTop,
            (BlockType::TallGrass, _) => Tile::TallGrass,
            (BlockType::Fern, _) => Tile::Fern,
            (BlockType::Poppy, _) => Tile::Poppy,
            (BlockType::Dandelion, _) => Tile::Dandelion,
            (BlockType::ShortGrass, _) => Tile::ShortGrass,
            (BlockType::SeedGrass, _) => Tile::SeedGrass,
            (BlockType::FeatherGrass, _) => Tile::FeatherGrass,
            (BlockType::SteppeFlower, _) => Tile::SteppeFlower,
            (BlockType::Shrub, _) => Tile::Shrub,
            (BlockType::Heath, _) => Tile::Heath,
            (BlockType::BigFern, _) => Tile::Fern,
            (BlockType::LongGrass, _) => Tile::TallGrass,
            (game, _) => GAME_TILES[game.game_slot().expect("every other block has its tile") as usize],
        }
    }

    // The one tile coarse LODs draw all of a block's faces with: grass stays green on hillsides.
    pub fn lod_tile(&self) -> Tile {
        match self {
            BlockType::Grass => Tile::GrassTop,
            _ => self.tile(Face::Side),
        }
    }
}


/// How many blocks a game may add.
pub const GAME_BLOCKS: usize = 16;
const GAME_SLOTS: [BlockType; GAME_BLOCKS] = [BlockType::Game0, BlockType::Game1, BlockType::Game2, BlockType::Game3, BlockType::Game4, BlockType::Game5, BlockType::Game6, BlockType::Game7, BlockType::Game8, BlockType::Game9, BlockType::Game10, BlockType::Game11, BlockType::Game12, BlockType::Game13, BlockType::Game14, BlockType::Game15];
const GAME_TILES: [Tile; GAME_BLOCKS] = [Tile::Game0, Tile::Game1, Tile::Game2, Tile::Game3, Tile::Game4, Tile::Game5, Tile::Game6, Tile::Game7, Tile::Game8, Tile::Game9, Tile::Game10, Tile::Game11, Tile::Game12, Tile::Game13, Tile::Game14, Tile::Game15];

/// A block a game adds: solid and opaque as stone, drawn with the painted material `assets/textures/materials/<material>.png`, and glinting in the sun and mirroring the sky if `glossy`.
/// With `flora` it is a plant instead, walked through and drawn as the ground flora are: crossed cards cut out of its RGBA material, lit, swayed and faded with distance as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameBlock {
    pub name: &'static str,
    pub material: &'static str,
    pub glossy: bool,
    pub flora: bool,
}

static GAME_BLOCK_TABLE: std::sync::RwLock<[Option<GameBlock>; GAME_BLOCKS]> = std::sync::RwLock::new([None; GAME_BLOCKS]);

/// The game's block in `slot`, if it has registered one.
pub fn game_block(slot: u8) -> Option<GameBlock> {
    GAME_BLOCK_TABLE.read().unwrap().get(slot as usize).copied().flatten()
}

impl BlockType {
    /// The block a game adds in `slot`, 0 to `GAME_BLOCKS - 1`.
    pub const fn game(slot: u8) -> BlockType {
        GAME_SLOTS[slot as usize]
    }

    /// Which game slot this block is, if it is a game's.
    pub fn game_slot(self) -> Option<u8> {
        (self as u8).checked_sub(BlockType::Game0 as u8)
    }

    /// Names and paints this game block; register every one before the world's materials load, the same on every peer.
    pub fn register(self, block: GameBlock) {
        let slot = self.game_slot().expect("only a game block can be registered");
        GAME_BLOCK_TABLE.write().unwrap()[slot as usize] = Some(block);
    }
}

/// Which game slots are glossy, a bit each from slot 0 up.
pub fn game_glossy_slots() -> u32 {
    GAME_BLOCK_TABLE.read().unwrap().iter().enumerate().filter(|(_, b)| b.is_some_and(|b| b.glossy)).fold(0, |mask, (i, _)| mask | 1 << i)
}

/// Which game slots are flora, a bit each from slot 0 up.
pub fn game_flora_slots() -> u32 {
    GAME_BLOCK_TABLE.read().unwrap().iter().enumerate().filter(|(_, b)| b.is_some_and(|b| b.flora)).fold(0, |mask, (i, _)| mask | 1 << i)
}

/// The materials the game blocks draw, in slot order to the last registered, `None` for a slot in between with none.
pub fn game_materials() -> Vec<Option<&'static str>> {
    let table = GAME_BLOCK_TABLE.read().unwrap();
    let last = table.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
    table[..last].iter().map(|b| b.map(|b| b.material)).collect()
}

#[cfg(test)]
mod tests {
    use super::{BlockType, Face, Tile, MATERIAL_FILES, MATERIAL_LAYERS, TILE_COUNT};

    #[test]
    fn a_registered_game_block_is_named_and_draws_its_own_layer_after_the_engines() {
        let block = BlockType::game(15);
        assert_eq!(block.game_slot(), Some(15));
        assert_eq!(BlockType::Marble.game_slot(), None);
        block.register(super::GameBlock { name: "chert", material: "chert", glossy: true, flora: false });
        assert_eq!(super::game_glossy_slots() & (1 << 15), 1 << 15);
        assert_eq!(block.name(), "chert");
        assert!(block.is_solid() && block.is_opaque() && block.is_breakable() && !block.is_flora());
        let tile = block.tile(Face::Top);
        assert_eq!(tile.material_layer(), Some(MATERIAL_LAYERS as u8 + 15));
        assert_eq!(tile.foliage_layer(), None);
        assert_eq!(super::game_materials().last(), Some(&Some("chert")));
        assert_eq!(super::game_materials().len(), 16);
    }

    #[test]
    fn a_game_flora_block_is_a_plant_drawing_its_own_layer_as_foliage() {
        let block = BlockType::game(14);
        block.register(super::GameBlock { name: "reed", material: "reed", glossy: false, flora: true });
        assert!(block.is_flora() && !block.is_solid() && !block.is_opaque() && block.is_breakable());
        assert_eq!((block.light_opacity(), block.occlusion_weight()), (0, 0.0));
        assert_eq!(super::game_flora_slots() & (1 << 14), 1 << 14);
        assert_eq!(block.tile(Face::Side).foliage_layer(), Some(MATERIAL_LAYERS as u8 + 14));
        assert_eq!(block.tile(Face::Side).material_layer(), None);
        assert_eq!(BlockType::game(13).tile(Face::Side).foliage_layer(), None);
    }

    #[test]
    fn test_tile_count_matches_the_last_tile() {
        assert_eq!(TILE_COUNT, Tile::SprayWide as usize + 1);
        // the shaders take every cell from the shrub's on as a big plant's, see `block_alpha_at`
        assert_eq!(Tile::SprayWide as usize, Tile::Shrub as usize + 3);
    }

    // `GrassTop` as `grass_top`.
    fn file_name(tile: Tile) -> String {
        let mut name = String::new();
        for (i, c) in format!("{tile:?}").chars().enumerate() {
            if c.is_uppercase() && i > 0 {
                name.push('_');
            }
            name.extend(c.to_lowercase());
        }
        name
    }

    #[test]
    fn test_material_layers_follow_the_file_list() {
        for tile in [
            Tile::Dirt,
            Tile::GrassTop,
            Tile::Sand,
            Tile::Snow,
            Tile::Limestone,
            Tile::Clay,
            Tile::Basalt,
            Tile::Marble,
            Tile::Granite,
            Tile::Shale,
            Tile::SandstoneTop,
            Tile::Gravel,
            Tile::Ice,
            Tile::LogBark,
            Tile::LogEnd,
            Tile::CompactedLimestone,
            Tile::CompactedClay,
            Tile::CompactedBasalt,
            Tile::CompactedMarble,
            Tile::CompactedSandstone,
            Tile::CompactedGranite,
            Tile::CompactedShale,
            Tile::SteppeTop,
            Tile::ForestFloor,
        ] {
            let layer = tile.material_layer().unwrap() as usize;
            assert_eq!(file_name(tile), MATERIAL_FILES[layer]);
        }
        assert_eq!(
            Tile::GrassTop.material_layer(),
            Tile::GrassSide.material_layer()
        );
        assert_eq!(
            Tile::SandstoneTop.material_layer(),
            Tile::SandstoneSide.material_layer()
        );
        assert_eq!(Tile::Snow.material_layer(), Tile::SnowSide.material_layer());
        // the placeholder rock has no layer of its own, and draws as shale
        assert_eq!(Tile::Shale.material_layer(), Tile::Stone.material_layer());
        assert_eq!(
            Tile::CompactedShale.material_layer(),
            Tile::CompactedStone.material_layer()
        );
        assert!(Tile::Dirt.material_layer().unwrap() < MATERIAL_LAYERS as u8);
        for tile in [
            Tile::Leaves,
            Tile::Water,
            Tile::TallGrass,
            Tile::SeedGrass,
        ] {
            assert_eq!(None, tile.material_layer());
        }
    }

    #[test]
    fn test_foliage_layers_follow_the_file_list() {
        for tile in [
            Tile::Leaves,
            Tile::TallGrass,
            Tile::Fern,
            Tile::Poppy,
            Tile::Dandelion,
            Tile::ShortGrass,
            Tile::SeedGrass,
            Tile::FeatherGrass,
            Tile::SteppeFlower,
            Tile::Shrub,
            Tile::Heath,
            Tile::Spray,
            Tile::SprayWide,
        ] {
            let layer = tile.foliage_layer().unwrap() as usize;
            assert_eq!(file_name(tile), MATERIAL_FILES[layer]);
        }
        assert_eq!(None, Tile::Water.foliage_layer());
        assert_eq!(None, Tile::Stone.foliage_layer());
        // every layer is a world-space material or a foliage layer, so none is orphaned: steppe and forest ground follow foliage
        assert_eq!(
            MATERIAL_LAYERS,
            Tile::FIRST_FLORA_LAYER as usize + (Tile::SprayWide as usize - Tile::FIRST_FLORA as usize) + 1 + 2
        );
        assert_eq!(Some(MATERIAL_LAYERS as u8 - 1), Tile::ForestFloor.material_layer());
    }

    #[test]
    fn test_blocks_pick_their_tile_by_face() {
        assert_eq!(Tile::GrassTop, BlockType::Grass.tile(Face::Top));
        assert_eq!(Tile::GrassSide, BlockType::Grass.tile(Face::Side));
        assert_eq!(Tile::Dirt, BlockType::Grass.tile(Face::Bottom));
        assert_eq!(Tile::LogEnd, BlockType::Log.tile(Face::Bottom));
        assert_eq!(Tile::LogBark, BlockType::Log.tile(Face::Side));
        assert_eq!(Tile::GrassTop, BlockType::Grass.lod_tile());
        assert_eq!(Tile::LogBark, BlockType::Log.lod_tile());
    }

    #[test]
    fn test_snow_is_full_snow_on_every_face_not_snow_over_dirt() {
        for face in [Face::Top, Face::Side, Face::Bottom] {
            assert_eq!(Tile::Snow, BlockType::Snow.tile(face));
        }
        assert_eq!(Tile::Snow, BlockType::Snow.lod_tile());
    }

    #[test]
    fn test_ice_is_opaque_and_solid() {
        assert!(BlockType::Ice.is_opaque());
        assert_eq!(1.0, BlockType::Ice.occlusion_weight());
    }

    #[test]
    fn test_flora_hides_and_shades_nothing() {
        for flora in [
            BlockType::TallGrass,
            BlockType::Fern,
            BlockType::Poppy,
            BlockType::Dandelion,
            BlockType::ShortGrass,
            BlockType::SeedGrass,
            BlockType::FeatherGrass,
            BlockType::SteppeFlower,
            BlockType::Shrub,
            BlockType::Heath,
            BlockType::BigFern,
            BlockType::LongGrass,
        ] {
            assert!(flora.is_flora() && !flora.is_opaque());
            assert_eq!(0, flora.light_opacity());
            assert_eq!(0.0, flora.occlusion_weight());
            assert!(flora.tile(Face::Side) as u8 >= Tile::FIRST_FLORA as u8);
        }
        assert!(!BlockType::Grass.is_flora() && !BlockType::Leaves.is_flora());
        // the shaders take every tile from the first flora's on as a plant's, see `foliage.wesl`
        assert_eq!(12, TILE_COUNT - Tile::FIRST_FLORA as usize);
    }

    #[test]
    fn test_occlusion_weights() {
        assert_eq!(0.0, BlockType::Air.occlusion_weight());
        assert_eq!(1.0, BlockType::Rock.occlusion_weight());
        let w = BlockType::Water.occlusion_weight();
        assert!(w > 0.0 && w < 1.0);
    }

    #[test]
    fn test_compacted_stone_air_water_and_leaves_cannot_be_broken() {
        assert!(BlockType::Rock.is_breakable());
        assert!(BlockType::Poppy.is_breakable());
        assert!(!BlockType::CompactedRock.is_breakable());
        // it can still be pointed at, to see what it is
        assert!(BlockType::CompactedRock.is_targetable());
        for passed_through in [BlockType::Air, BlockType::Water, BlockType::Leaves] {
            assert!(!passed_through.is_targetable() && !passed_through.is_breakable());
        }
    }

    #[test]
    fn test_every_rock_has_a_compacted_form_that_cannot_be_broken() {
        for rock in [
            BlockType::Rock,
            BlockType::Limestone,
            BlockType::Clay,
            BlockType::Basalt,
            BlockType::Marble,
            BlockType::Sandstone,
            BlockType::Granite,
            BlockType::Shale,
        ] {
            let packed = rock.compacted();
            assert!(rock.is_breakable() && !rock.is_compacted());
            assert!(packed.is_compacted() && !packed.is_breakable() && packed.is_targetable());
            assert_ne!(rock.tile(Face::Side), packed.tile(Face::Side));
        }
    }

    #[test]
    fn test_only_solid_blocks_are_opaque() {
        assert!(BlockType::Rock.is_opaque());
        assert!(BlockType::Log.is_opaque());
        assert!(!BlockType::Leaves.is_opaque());
        assert!(!BlockType::Water.is_opaque());
        assert!(!BlockType::Air.is_opaque());
    }
}
