//! Loading and validating story datadisks (see `ishtaria-protocol/schemas/datadisk.schema.json`).
//!
//! A datadisk is a directory of YAML files. Every id is local to its disk in the files and
//! becomes `<disk>:<id>` once several disks are composed into one [`Story`].

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

/// Biome names a datadisk may require, as numbered by `environment::generate`.
pub const BIOMES: [(&str, u8); 8] = [
    ("ocean", 0),
    ("lake", 1),
    ("river", 2),
    ("lowland", 3),
    ("grassland", 4),
    ("temperate_forest", 5),
    ("mountain", 6),
    ("polar", 7),
];

const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_FILES: usize = 512;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Mirrors the file format; not every field is used by the server yet.
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub requires_ruleset: String,
    pub license: String,
    pub attribution: String,
    #[serde(default)]
    pub rating: Option<String>,
    /// Image below `media/` that clients show when they connect to a server using the disk.
    #[serde(default)]
    pub cover: Option<String>,
    /// Image (png) below `media/` that the client's loading bar draws at its current value, instead of the
    /// plain colour difference of the engine.
    #[serde(default)]
    pub loading_marker: Option<String>,
    /// Track id from `music/*.yaml` played once while the cover is shown (logo jingle).
    #[serde(default)]
    pub cover_music: Option<String>,
    /// Track id played as the default background outside every place music radius.
    #[serde(default)]
    pub ambient_music: Option<String>,
    /// The character every new player of a world using this disk plays (`<pack>/<skin>` as in the
    /// character creator); players then choose only their nickname. Without it they choose a look.
    #[serde(default)]
    pub player_character: Option<String>,
    /// A glTF binary below `media/models/` (with `Idle` and `Walk` clips) that clients draw for that
    /// character instead of the pack look, which stays the fallback. Needs `player_character`.
    #[serde(default)]
    pub player_model: Option<String>,
    /// The body of that character: how tall it stands and how much more than a man it endures. Needs
    /// `player_character`.
    #[serde(default)]
    pub player_body: Option<PlayerBody>,
    /// How clients write the number of a life under one login on a memorial (`II` after a ruler's name): `roman`
    /// (the engine default when absent) or `sumerian` (cuneiform numerals, which need `ordinal_font`).
    #[serde(default)]
    pub ordinal_numerals: Option<String>,
    /// A font below `media/fonts/` with the glyphs of those numerals; clients fetch it from the disk.
    #[serde(default)]
    pub ordinal_font: Option<String>,
    /// The ground set clients draw the land with, one of `GROUND_SETS` (the default ground when absent).
    #[serde(default)]
    pub ground: Option<String>,
    /// Which ground layers each land biome (and the beach and the scree) is drawn with: the biome name (`lowland`,
    /// `grassland`, `temperate_forest`, `mountain`, `polar`), `beach` or `scree` to one to three names of
    /// `GROUND_LAYERS` (base, alternate and accent ground). Biomes left out keep the layers of the `ground` set.
    #[serde(default)]
    pub ground_layers: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// When and on which kind of planet the story happens: the tilt of the axis, the turn of the planet and the
    /// precession of the stars. Absent, the sky of today's Earth.
    #[serde(default)]
    pub astronomy: Option<Astronomy>,
    /// Granted once when a new player is created on a world that uses this disk.
    #[serde(default)]
    pub starting_items: Vec<ItemQty>,
    /// Local quest ids begun at character creation (`start_stage` of each).
    #[serde(default)]
    pub auto_start_quests: Vec<String>,
    #[serde(default = "default_languages")]
    pub languages: Vec<String>,
    #[serde(default)]
    pub requires: Vec<Requirement>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    /// The real planet a world using this disk is generated on. Only one selected
    /// disk may define it; `ishtaria-worldgen --earth` strips it onto the cube-sphere.
    #[serde(default)]
    pub world: Option<World>,
    /// The houses of the towns and villages the generator builds in a world using this disk, instead of its low-poly
    /// kit houses (the disk's own models, laid out round the plaza). Plaza, roads, trees and walls stay as they are.
    #[serde(default)]
    pub settlement_houses: Vec<HouseStyle>,
}

/// A house model of the disk for the generated settlements (`settlement_houses` of the manifest). The model is scaled
/// to a plot drawn from the ranges, its front towards the plaza, and sunk like the houses of `buildings/*.yaml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HouseStyle {
    /// A `.glb` below `media/models/` in metres, +Y up, front +Z.
    pub model: String,
    /// Width, height and depth of the model in its own units.
    pub native_m: [f64; 3],
    /// Smallest and largest width and depth of the plot in metres, and the height of the house.
    pub width_m: [f64; 2],
    pub depth_m: [f64; 2],
    pub height_m: [f64; 2],
    /// Metres the house is sunk below the lowest ground of its plot (default: the engine's).
    #[serde(default)]
    pub sink_m: Option<f64>,
}

/// Most house styles a manifest may list.
pub const MAX_HOUSE_STYLES: usize = 16;

/// The ground sets the client has textures for (`ground` of the manifest).
pub const GROUND_SETS: [&str; 1] = ["alluvial"];

/// The ground layers the client has textures for (Poly Haven, CC0, `assets/terrain/`), named by their folder.
pub const GROUND_LAYERS: [&str; 18] = [
    "grass_ground",
    "forest_ground_06",
    "gravelly_sand",
    "gravel_ground_01",
    "gray_rocks",
    "grass_path_2",
    "dry_mud_field_001",
    "aerial_sand",
    "dirt_aerial_03",
    "mud_cracked_dry_03",
    "brown_mud_leaves_01",
    "forest_leaves_02",
    "dry_ground_01",
    "red_laterite_soil_stones",
    "snow_02",
    "rocky_terrain_02",
    "coast_sand_rocks_02",
    "grass_path_3",
];

/// The keys of `ground_layers`: the land biomes, and the beach sand and the scree below cliffs.
pub const GROUND_LAYER_KEYS: [&str; 7] = [
    "lowland",
    "grassland",
    "temperate_forest",
    "mountain",
    "polar",
    "beach",
    "scree",
];

/// The sky of a disk's world (manifest `astronomy`). Every field is optional and defaults to today's Earth.
#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Astronomy {
    /// The astronomical year the story is set in (2700 BCE is -2699): the axial tilt (Laskar 2004) and the precession
    /// of the star field are those of that year. Valid from -9000 to 11000.
    pub year: Option<f64>,
    /// The tilt of the axis in degrees, instead of the one the year gives (another planet, or a chosen sky).
    pub obliquity_deg: Option<f64>,
    /// One turn of the planet against the stars in seconds (today's Earth 86164.0905).
    pub sidereal_day_seconds: Option<f64>,
}

/// Many buildings of a disk around the anchor of one of its places (`buildings/<name>.yaml`, a city's houses). Each stands
/// on the lowest ground under its plot and blocks walking over its footprint.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Buildings {
    /// The place (local id) whose anchor the positions are measured from.
    pub place: String,
    pub items: Vec<Building>,
}

/// Most buildings one file may list.
pub const MAX_BUILDINGS: usize = 6000;

/// One building of [`Buildings`].
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Building {
    /// A `.glb` below `media/models/` in metres, +Y up, its origin the middle of its footprint on the ground, front +Z.
    pub model: String,
    /// Metres east and south (the client's local x and z) of the anchor of the place.
    pub x: f64,
    pub z: f64,
    /// Compass bearing the model's front points to: 0 north, 90 east.
    pub yaw_deg: f64,
    /// Metres per model unit along the model's x (width), y (height) and z (depth).
    pub scale: [f64; 3],
    /// Width and depth of the plot in metres.
    pub footprint: [f64; 2],
    /// Metres the model is sunk below the lowest ground of its plot, instead of the engine's default. The models of
    /// 0 A.D. do not share one floor level, so a disk sets it for each model it lists.
    #[serde(default)]
    pub sink_m: Option<f64>,
    /// A thing that lies on the ground and is walked over (a tilled field): it blocks nothing and stands at the height of
    /// the ground under its middle, sunk by `sink_m` (default 0), not on the lowest ground of its plot.
    #[serde(default)]
    pub passable: bool,
}

/// A footpath a disk lays between its places (`trails/<name>.yaml`): the server routes it over the ground leg by leg, from
/// each place to the next (a leg is at most `trails::MAX_TRAIL_M` long, so a long road lists waypoint places), and draws
/// it as the stepping stones of the generated towns' footpaths.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trail {
    /// The name patrols refer to (`follow` of a movement).
    #[serde(default)]
    pub id: Option<String>,
    /// Local ids of the places the path passes, in order (two to `MAX_TRAIL_PLACES`).
    pub places: Vec<String>,
    /// Metres around the first place and around the last that are left without stones (a village square, a quay).
    #[serde(default)]
    pub start_clearance_m: Option<f64>,
    #[serde(default)]
    pub end_clearance_m: Option<f64>,
    /// A `.glb` below `media/models/` of a 4 m stretch of the trail, lying along its +Z on the ground (a worn cart track),
    /// laid every 4 m instead of the engine's stepping stones.
    #[serde(default)]
    pub model: Option<String>,
}

/// A river of the real planet a disk draws (`rivers/<name>.yaml`): a course of points from the source to the mouth, each
/// `[latitude, longitude, width_m]` (degrees, and the width of the water there), carved into the ground and drawn as
/// water wherever no landscape patch replaces the ground. The coarse map has rivers a few tens of metres wide at best, so
/// a great river (the Euphrates, 160 m wide at Uruk) is told here.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct River {
    pub id: String,
    pub points: Vec<[f64; 3]>,
    /// A built canal: its bed lies this many metres below the ground, and it is carved inside landscape patches too
    /// (the canals of a city, finer than a patch's raster). A natural river has none.
    #[serde(default)]
    pub bed_m: Option<f64>,
}

/// A `rivers/*.yaml` file: one river, or a list of them (a drainage network is thousands of short rivers).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum RiverFile {
    One(River),
    Many(Vec<River>),
}

/// Most points one river may have, how many rivers and points a disk may tell, and the narrowest and widest river.
pub const MAX_RIVER_POINTS: usize = 4000;
pub const MAX_RIVERS: usize = 6000;
pub const MAX_RIVER_POINTS_TOTAL: usize = 200_000;
/// The narrowest water a disk may tell (the client checks the same): a metre, the width of the
/// smallest irrigation ditch of the Early Dynastic canal networks, so that the survey canals can be
/// drawn at their real width instead of being widened to ten metres.
pub const MIN_RIVER_WIDTH_M: f64 = 1.0;
pub const MAX_RIVER_WIDTH_M: f64 = 400.0;
/// The shallowest and deepest bed of a built canal (`River::bed_m`).
pub const MIN_CANAL_BED_M: f64 = 0.8;
pub const MAX_CANAL_BED_M: f64 = 4.0;

impl River {
    /// The unit directions of the course, in the frame of `Geo::direction`.
    pub fn directions(&self) -> Vec<[f64; 3]> {
        self.points
            .iter()
            .map(|[latitude, longitude, _]| {
                Geo {
                    latitude_deg: *latitude,
                    longitude_deg: *longitude,
                }
                .direction()
            })
            .collect()
    }

    /// The width of the water at each point, in metres.
    pub fn widths(&self) -> Vec<f64> {
        self.points.iter().map(|point| point[2]).collect()
    }
}

/// Most places one trail may pass.
pub const MAX_TRAIL_PLACES: usize = 12;

/// The real planet of a datadisk: equirectangular relief and water mask that
/// replace the procedural noise when a world is generated with the disk.
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct World {
    pub terrain: WorldTerrain,
    /// Land biomes the disk paints over the planet; everything it leaves out the generator decides.
    #[serde(default)]
    pub biomes: Option<WorldBiomes>,
}

/// An 8-bit P5 PGM of the size of the terrain rasters (`environment::BiomeMap`): `0` leaves the biome to the
/// generator, `3..7` paints a land biome (3 lowland, 4 grassland, 5 temperate_forest, 6 mountain, 7 polar).
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorldBiomes {
    pub map: String,
}

/// Two P5 PGMs of the same size (`width == 2 * height`, row 0 at +90 degrees):
/// `heightmap` is 16-bit elevation in metres (0 is sea level, land positive,
/// bathymetry negative), `water` an 8-bit mask (0 land, 255 water) that decides
/// the coastline, holds the rivers and may reconstruct historical shorelines.
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorldTerrain {
    pub heightmap: String,
    pub water: String,
}

/// The body of the character a datadisk gives its players (a demigod is taller and tougher than a man).
#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlayerBody {
    /// Height in metres; the character creator's people are 1.8 m.
    pub height_m: f64,
    /// How many times less a fall hurts than it would hurt a man of the same size (1 = as a man).
    #[serde(default = "default_toughness")]
    pub toughness: f64,
}

fn default_toughness() -> f64 {
    1.0
}

/// Height of the people of the character creator, in metres.
pub const MAN_HEIGHT_M: f64 = 1.8;

fn default_languages() -> Vec<String> {
    vec!["en".into()]
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub disk: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Near {
    pub place: String,
    pub min_m: f64,
    pub max_m: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeightRange {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    #[serde(default)]
    pub biome: Vec<String>,
    pub height_m: Option<HeightRange>,
    pub max_slope_deg: Option<f64>,
    /// `true`: the sea is within a few hundred metres (a harbour place); `false`: it is not.
    pub coast: Option<bool>,
    #[serde(default)]
    pub near: Vec<Near>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub id: String,
    pub kind: String,
    pub name_key: String,
    pub parent: Option<String>,
    pub radius_m: Option<f64>,
    /// Minimum distance to other places of the same kind.
    pub spacing_m: Option<f64>,
    /// Buildings and props the engine builds at the place.
    pub scenery: Option<Scenery>,
    /// A model of the datadisk standing at the place (a building the engine does not generate).
    pub structure: Option<Structure>,
    /// A landscape patch anchored at the place (ADR 0013): real-world relief around the site.
    pub terrain: Option<Terrain>,
    /// New characters of the world appear here (the first such place of the first disk wins).
    #[serde(default)]
    pub spawn: bool,
    /// A fixed spot of the parent's walled town: `gate` or `alley` (see `scenery::town_spot`).
    pub at: Option<String>,
    /// Where on the planet the place lies, from another place: the real geography of a story.
    pub locate: Option<Locate>,
    /// The historical site itself on the real planet of the disk, when the disk defines one.
    pub geo: Option<Geo>,
    /// Track (id of the disk's music) that plays while the player is within `music_radius_m`.
    pub music: Option<String>,
    /// Distance from the place where its music is heard; defaults to `radius_m`.
    pub music_radius_m: Option<f64>,
    /// Historical flora and fauna catalog weights inside `wildlife.radius_m`.
    pub wildlife: Option<Wildlife>,
    #[serde(default)]
    pub requires: Requires,
}

/// Weighted scenery/fauna catalogs that replace the global biome table near a place.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wildlife {
    #[serde(default)]
    pub flora: Vec<WildlifeEntry>,
    #[serde(default)]
    pub fauna: Vec<WildlifeEntry>,
    pub radius_m: Option<f64>,
    pub density: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WildlifeEntry {
    pub id: String,
    pub weight: f64,
    /// Only spawn near patch water, a river or the sea (about 60 m).
    #[serde(default)]
    pub waterside: bool,
}

/// A place put where history says: `distance_m` from `from` in the direction `bearing_deg` of the map of `from`
/// (the frame of its landscape patch and buildings: 0 is north, up the map, 90 is east). The site is the nearest
/// that satisfies the `requires` of the place within `tolerance_m` of that point, since the planet is not
/// the Earth and its coasts and mountains lie elsewhere. A `tolerance_m` of zero is a surveyed point: the
/// place stands exactly there (its `requires` are advice for the author, logged at placement).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locate {
    pub from: String,
    pub bearing_deg: f64,
    pub distance_m: f64,
    /// How far from the exact point a site may lie; default a twentieth of the distance (at least 30 m).
    /// Zero means the survey decided: no search, the place stands exactly at the point.
    pub tolerance_m: Option<f64>,
}

impl Locate {
    pub fn tolerance(&self) -> f64 {
        self.tolerance_m
            .unwrap_or((self.distance_m / 20.0).max(30.0))
    }
}

/// A place standing at its historical site on the real planet the disk defines (`world.terrain`):
/// `latitude_deg` and `longitude_deg` in the frame of the rasters (`latitude = asin(y)`,
/// `longitude = atan2(-z, x)`). The place stands exactly there: history has already decided,
/// so `requires` is advice for the author (its violations are logged at placement), not a
/// constraint to search around. Places around it locate themselves from it as usual.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Geo {
    pub latitude_deg: f64,
    pub longitude_deg: f64,
}

impl Geo {
    /// Unit direction of the site, in the frame shared with `ishtaria-worldgen --earth`.
    pub fn direction(&self) -> [f64; 3] {
        let latitude = self.latitude_deg.to_radians();
        let longitude = self.longitude_deg.to_radians();
        [
            latitude.cos() * longitude.cos(),
            latitude.sin(),
            -latitude.cos() * longitude.sin(),
        ]
    }
}

/// A generated layout of models from the bundled Kenney kits.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenery {
    /// `town` (houses, plaza, walls; harbour when by the sea), `graveyard` or `fortress`.
    pub preset: String,
    /// `hamlet`, `village` or `town` (presets that build settlements).
    pub size: Option<String>,
}

/// A building of the datadisk itself: a glTF binary drawn at the place and walkable by its mesh.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Structure {
    /// A `.glb` below `media/models/` in metres, standing on the ground at its origin, +Y up.
    pub model: String,
    /// A simpler `.glb` used for collision and walking; defaults to `model`.
    pub collision: Option<String>,
    /// Metres per model unit (default 1).
    pub scale_m: Option<f64>,
    /// Turn about the vertical axis in degrees (default 0).
    pub yaw_deg: Option<f64>,
    /// Shift from the place's anchor, in metres east and north.
    pub offset_m: Option<[f64; 2]>,
    /// The point of the model (x and z in model units, before the turn) that stands on the ground, such as the foot of
    /// its stairs; the model's height is set by the terrain there. Defaults to the model's origin.
    pub ground_m: Option<[f64; 2]>,
    /// Distance up to which the server announces the structure (default 600).
    pub visible_m: Option<f64>,
    /// A flat way over water the structure carries, such as a footbridge over a canal: characters walk on it as on
    /// ground, and the structure gets no collider.
    #[serde(default)]
    pub deck: Option<Deck>,
    /// Metres the model is set into the ground: a bridge whose arches hang into its canal (default 0).
    #[serde(default)]
    pub sink_m: Option<f64>,
    /// Stand at mean sea level (ships, floating docks) instead of on the terrain.
    #[serde(default)]
    pub at_sea: bool,
    /// Float on the water of a landscape patch (a river, a pond) at its surface instead of standing on the bed; on dry
    /// ground it stands on the terrain. Boats and floating docks of a river; they get no collider, like `at_sea`.
    #[serde(default)]
    pub on_water: bool,
    /// A vehicle the structure is: a player boards it at the place (E), then moves with it over the water at its
    /// speed, and leaves it at a shore. A boat, a raft; other media may follow.
    #[serde(default)]
    pub vehicle: Option<Vehicle>,
    /// A knowledge card (`knowledge.yaml`) a player standing at the structure can read: an inscription, a tablet.
    pub about: Option<String>,
    /// An achievement of the disk (`achievements.yaml`) the player earns by reading `about` there.
    pub achievement: Option<String>,
}

/// The walkable deck of a bridge (`deck` of a structure): it runs along the model's X axis, centred on the model's
/// origin, and lies level with the ground at each of its two ends.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deck {
    /// Metres from one bank to the other.
    pub length_m: f64,
    /// Walkable width in metres.
    pub width_m: f64,
}

/// What makes a structure a vehicle (`vehicle` of a structure). Vehicles differ only in how fast they go and in the clip
/// the rider plays; the engine moves every one of them the same way.
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Vehicle {
    /// Metres per second over the water at full speed (a rowed fishing boat 2 to 3).
    pub speed_m_s: f64,
    /// The clip of the rider's model played while the vehicle moves (`Row`); without it, or when the model has none,
    /// the rider keeps the idle clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
}

/// A landscape patch of a datadisk place (ADR 0013): real-world relief around the site, with the
/// river returned to its historical course. Heights are relative to the anchor's placed height.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Terrain {
    /// A 16-bit greyscale `.png` below `media/terrain/`; 0x8000 is the anchor's height, other
    /// pixels decimetres above it.
    pub heightmap: String,
    /// An equally sized `.png`: 0 is dry land, other pixels the water surface in decimetres
    /// above the anchor (0x8000 = the anchor).
    pub water: Option<String>,
    /// A `.png` (any size, 8 or 16 bit greyscale) over the whole rectangle: pixels above zero are
    /// built or tilled ground (streets, houses, squares, fields) where no natural scenery stands.
    pub clear: Option<String>,
    /// A `.png` (RGBA, any size) over the same rectangle: the map of the place that the minimap draws, with its
    /// houses, streets, canals and walls (the clear mask only says where something is built).
    #[serde(default)]
    pub map: Option<String>,
    /// The size of the rectangle in the client's local x and z frame, centred on `offset_m`.
    pub extent_m: [f64; 2],
    /// The centre of the rectangle from the anchor, in metres along the local x and z axes.
    pub offset_m: Option<[f64; 2]>,
    /// Width of the margin blending the patch into the base terrain (default 100).
    pub feather_m: Option<f64>,
    /// Distance from the patch edge up to which the server announces it (default 1200).
    pub visible_m: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Character {
    pub pack: String,
    pub skin: String,
    /// A glTF binary below `media/models/` drawn instead of the pack character;
    /// `pack`/`skin` stay the fallback when a client cannot load it.
    pub model: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Mirrors the file format; not every field is used by the server yet.
pub struct Npc {
    pub id: String,
    pub name_key: String,
    pub place: String,
    pub character: Character,
    pub dialogue: String,
    pub bio_key: Option<String>,
    /// The knowledge card (`knowledge.yaml`) that "tell me about yourself" shows.
    #[serde(default)]
    pub about: Option<String>,
    /// Image below `media/` shown beside the dialogue text.
    pub portrait: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// How many times taller than the model as authored the character stands (a god towers over men).
    pub size: Option<f64>,
    /// A character that walks instead of standing at its place.
    pub movement: Option<Movement>,
    /// The character stands in the world only for a player of whom this holds (a character the story has not brought
    /// forth yet is not there, and cannot be talked to); without it the character is always there.
    #[serde(default, rename = "visible_if")]
    pub visible_if: Option<Condition>,
    /// Metres above the ground that a character without a walk stands (on the top of a ziggurat, whose stairs a player climbs).
    #[serde(default)]
    pub lift_m: Option<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MovementKind {
    /// Walks to spots near its place, standing between walks.
    Wander,
    /// Walks the loop of `waypoints`.
    Patrol,
    /// Drives a flock from its fold (the place) to the one pasture in `waypoints` and home again (`herd`). Only the
    /// settlements generated for a world have shepherds; a datadisk cannot ask for this.
    #[serde(skip_deserializing)]
    Herd,
    /// Walks a long trail between towns (`waypoints` along the road). Generated travelers only; a
    /// datadisk cannot ask for this. When they pocket a find they divert toward a merchant.
    #[serde(skip_deserializing)]
    Travel,
}

/// How a character of a datadisk walks (see `story::walking`).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Movement {
    pub kind: MovementKind,
    /// How far from its place a wanderer goes.
    #[serde(default = "default_radius")]
    pub radius_m: f64,
    #[serde(default = "default_speed")]
    pub speed_m_s: f64,
    /// How long it stands between walks.
    #[serde(default = "default_pause")]
    pub pause_s: f64,
    /// The loop of a patrol: metres east and south of the place, as `offset_m` of a building.
    #[serde(default)]
    pub waypoints: Vec<[f64; 2]>,
    /// How far into its cycle a shepherd's flock is at time zero (seconds); a herd only.
    #[serde(default)]
    pub phase_s: f64,
    /// A patrol that follows a trail of the disk (`id` of a `trails/*.yaml`) there and back again, instead of listing
    /// its waypoints: the server takes them from the road once it is laid.
    #[serde(default)]
    pub follow: Option<String>,
    /// A wanderer that sleeps at home: while the sun is down at its place it walks to the door of a house of the
    /// settlement (chosen from its id) and is not listed once it stands there; at dawn it comes out again.
    #[serde(default)]
    pub sleeps: bool,
}

fn default_radius() -> f64 {
    25.0
}

fn default_speed() -> f64 {
    1.0
}

fn default_pause() -> f64 {
    6.0
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestStageRef {
    pub quest: String,
    pub stage: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemQty {
    pub item: String,
    pub qty: Option<i64>,
}

impl ItemQty {
    pub fn quantity(&self) -> i64 {
        self.qty.unwrap_or(1)
    }
}

/// A structured condition: exactly one field is set.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub all: Option<Vec<Condition>>,
    pub any: Option<Vec<Condition>>,
    pub not: Option<Box<Condition>>,
    pub flag: Option<String>,
    pub quest_stage: Option<QuestStageRef>,
    pub has_item: Option<ItemQty>,
    pub gold_at_least: Option<i64>,
    /// A node of this dialogue the player has reached before (local id; qualified to `<dialogue>#<node>` on load).
    pub visited: Option<String>,
    /// An inscription the player has read (qualified to `<disk>:<place>` on load).
    pub read_place: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Once {
    pub key: String,
    pub effects: Vec<Effect>,
}

/// One beat of a visual duel / flourish (no damage): NPC or player plays a clip.
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlourishStep {
    /// `npc` or `player`.
    pub actor: String,
    /// Animation clip name as on the model (`box`, `kick`, …).
    pub clip: String,
}

/// Hand the player another playable body (Tablet I hunter → Šamḫat → …).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPlayable {
    /// Pack look (`retro/humanFemaleA`, …); must pass `players::valid_character`.
    pub character: String,
    /// Optional `.glb` under this disk's `media/models/`.
    pub model: Option<String>,
    /// Local NPC id to suppress while the player wears this role (qualified on load).
    pub hide_npc: Option<String>,
    /// Filled when the disk is composed; not authored in YAML.
    #[serde(skip)]
    pub disk: Option<String>,
}

/// The most places one dialogue effect may tell the player of.
pub const MAX_REVEALED_PLACES: usize = 16;

/// A structured effect: exactly one field is set.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub give_item: Option<ItemQty>,
    pub take_item: Option<ItemQty>,
    pub gold: Option<i64>,
    pub set_flag: Option<String>,
    pub set_stage: Option<QuestStageRef>,
    pub once: Option<Once>,
    /// Short visual flourish sequence returned with the dialogue reply (not persisted).
    pub flourish: Option<Vec<FlourishStep>>,
    /// Change the player's avatar and optional story model.
    pub set_playable: Option<SetPlayable>,
    /// Move the player to a placed story place (qualified on load).
    pub teleport_place: Option<String>,
    /// Tell the player of places (qualified on load): from then on they stay on the map and the compass, like the
    /// places of begun quests. An elder who names where the tablets of a legend lie.
    pub reveal_places: Option<Vec<String>>,
    /// Easter egg: a sky ship of the disk's `sky_flyers.yaml` (its id) flies low over the player, who earns the ship's
    /// achievement the first time.
    pub sky_ship: Option<String>,
}

/// A short piece of knowledge a character tells about itself or its trade (`knowledge.yaml`), shown with one
/// picture and a link to the matching Wikipedia article. Texts are string keys; the client picks the language.
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KnowledgeCard {
    pub id: String,
    pub title_key: String,
    pub text_key: String,
    /// Picture below `media/knowledge/` (png or jpg) whose author and licence `credit_key` names.
    pub image: String,
    pub credit_key: String,
    /// Title of the Wikipedia article by language (two lowercase letters); `en` is required.
    pub wikipedia: BTreeMap<String, String>,
}

/// An article title as it goes into `https://<language>.wikipedia.org/wiki/<title>`: no spaces (underscores),
/// no characters with a meaning in a URL, no control characters.
pub fn is_wiki_title(title: &str) -> bool {
    !title.is_empty()
        && title.chars().count() <= 100
        && !title.starts_with('_')
        && !title
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "#?<>[]{}|\\/%\"&=+".contains(c))
}

/// An achievement of the disk (`achievements.yaml`), shown next to the engine's own (`etc/achievements.json`).
/// The id is stable once released: it is stored with the characters who earned it and names the achievement on
/// platforms such as Steam (`achievements::steam_api_name`). Texts are string keys of the disk.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskAchievement {
    pub id: String,
    pub title_key: String,
    pub description_key: String,
    /// An item id whose inventory icon the client shows.
    pub icon: String,
    /// One of the engine's categories (default `story`).
    #[serde(default = "story_category")]
    pub category: String,
    /// A hidden achievement shows neither title nor description until it is earned.
    #[serde(default)]
    pub hidden: bool,
    /// Places of the disk with a readable structure (`about`) that the character must all have read: the
    /// achievement is earned with the last of them. Empty when something else earns it.
    #[serde(default)]
    pub read_all: Vec<String>,
}

fn story_category() -> String {
    "story".to_owned()
}

/// An achievement id of a disk: lowercase letters, digits and single underscores, so that `<disk>__<id>` is a
/// Steam API name that cannot be mistaken for another (`achievements::steam_api_name`).
pub fn is_achievement_id(text: &str) -> bool {
    is_id(text, 40) && !text.contains("__") && !text.starts_with('_') && !text.ends_with('_')
}

/// Flights of sky ships between cities (`sky_flyers.yaml` at the disk root): scenery only, drawn by clients from the
/// schedule of `GET /story/sky_flights`. Nothing about a flight is stored or changes any state.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkyFlyers {
    /// Seconds between flights: one flight per slot of this length, at a seeded moment of it.
    pub interval_s: u32,
    /// Seconds a flight takes from city to city.
    pub duration_s: u32,
    /// Height of the flight above the planet's surface, metres.
    pub altitude_m: f64,
    /// Places (local ids, qualified when composed) the ships fly between.
    pub cities: Vec<String>,
    pub ships: Vec<SkyShip>,
}

/// One kind of sky ship.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkyShip {
    pub id: String,
    /// `.glb` under `media/` (the composed story keeps `<disk>/<path>`); its front is +Z.
    pub model: String,
    /// Size factor clients draw it at.
    #[serde(default = "one")]
    pub scale: f64,
    /// Achievement (id of `achievements.yaml`) earned by the player a character shows this ship to.
    pub achievement: Option<String>,
}

fn one() -> f64 {
    1.0
}

/// Hidden animation unlock for an NPC (Easter egg). Conditions are evaluated server-side.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EasterEgg {
    pub id: String,
    /// Local NPC id (qualified when the disk is composed).
    pub npc: String,
    /// Clip name on the NPC model (`Twerk`, `Dance`, …).
    pub clip: String,
    #[serde(rename = "if")]
    pub condition: Option<EggCondition>,
}

/// Conditions for Easter eggs; extends dialogue conditions with night / known spells.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EggCondition {
    pub all: Option<Vec<EggCondition>>,
    pub any: Option<Vec<EggCondition>>,
    pub not: Option<Box<EggCondition>>,
    pub flag: Option<String>,
    pub quest_stage: Option<QuestStageRef>,
    pub has_item: Option<ItemQty>,
    pub gold_at_least: Option<i64>,
    /// True when the sun is below the horizon at the NPC.
    pub night: Option<bool>,
    /// Spell id the player has learned (`night`, `day`, …).
    pub knows_spell: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub text_key: String,
    #[serde(rename = "if")]
    pub condition: Option<Condition>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    pub goto: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    #[serde(rename = "if")]
    pub condition: Option<Condition>,
    pub goto: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub text_key: Option<String>,
    pub branch: Option<Vec<Branch>>,
    pub choices: Option<Vec<Choice>>,
    #[serde(default)]
    pub effects: Vec<Effect>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Mirrors the file format; not every field is used by the server yet.
pub struct Dialogue {
    pub id: String,
    pub status: Option<String>,
    pub generated_by: Option<String>,
    /// Track from `music/*.yaml` played during the conversation.
    pub music: Option<String>,
    pub start: String,
    pub nodes: BTreeMap<String, Node>,
}

/// Where a failed / deadly attempt at this stage sends the player (quest checkpoint).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FailRestart {
    pub stage: String,
    pub place: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub text_key: String,
    #[serde(default)]
    pub final_stage: bool,
    pub reach: Option<Reach>,
    /// Place the player is pointed to while this stage is current (defaults to the reach place).
    pub guide: Option<String>,
    /// Override quest start when the player dies or a companion fails on this stage.
    pub fail_restart: Option<FailRestart>,
}

/// Moves the quest on when the player comes within `radius_m` of a place.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reach {
    pub place: String,
    pub radius_m: f64,
    pub goto: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageFile {
    pub text_key: String,
    #[serde(rename = "final", default)]
    pub final_stage: bool,
    pub reach: Option<Reach>,
    pub guide: Option<String>,
    pub fail_restart: Option<FailRestart>,
}

/// Prologue for the client's clay-tablet UI when a quest first appears.
/// `paraphrase_key` is spoken by the narrator and shown as subtitles;
/// `akkadian_key` (Latin) is carved as Unicode cuneiform on the tablet.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QuestExcerpt {
    pub paraphrase_key: String,
    pub akkadian_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestFile {
    pub id: String,
    pub title_key: String,
    pub start_stage: String,
    /// Place where the quest begins: shown as the next story point until the quest is started.
    pub start_place: Option<String>,
    /// Places that go on the map and the compass as soon as the quest is begun and stay there: a village the story
    /// sends the player through, say, before any stage points at it.
    #[serde(default)]
    pub known_places: Vec<String>,
    /// Readable places counted as collection progress in the quest log.
    #[serde(default)]
    pub read_all: Vec<String>,
    pub excerpt: Option<QuestExcerpt>,
    pub stages: BTreeMap<String, StageFile>,
}

#[derive(Clone, Debug)]
pub struct Quest {
    pub id: String,
    pub title_key: String,
    pub start_stage: String,
    pub start_place: Option<String>,
    pub known_places: Vec<String>,
    pub read_all: Vec<String>,
    pub excerpt: Option<QuestExcerpt>,
    pub stages: BTreeMap<String, Stage>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Mirrors the file format; not every field is used by the server yet.
pub struct Lore {
    pub id: String,
    pub category: Option<String>,
    pub title_key: String,
    pub text_key: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Music {
    pub id: String,
    pub file: String,
    pub title_key: String,
    #[serde(rename = "loop", default)]
    pub looped: bool,
}

/// Largest portrait / track a datadisk may ship.
pub const MAX_PORTRAIT_BYTES: u64 = 1 << 20;
pub const MAX_MUSIC_BYTES: u64 = 8 << 20;
/// Largest character model (`.glb`) a datadisk may ship.
pub const MAX_MODEL_BYTES: u64 = 4 << 20;
/// Largest landscape patch (16-bit `.png`) a datadisk may ship.
pub const MAX_TERRAIN_BYTES: u64 = 4 << 20;
/// Largest equirectangular world raster (16-bit `.pgm`) a datadisk may ship.
pub const MAX_WORLD_TERRAIN_BYTES: u64 = 160 << 20;
/// Largest spoken line and most spoken lines per language a datadisk may ship.
pub const MAX_VOICE_BYTES: u64 = 2 << 20;
pub const MAX_VOICES_PER_LANGUAGE: usize = 4000;

/// Content type for a media path, by extension (the only types a disk may ship).
pub fn media_type(path: &str) -> Option<&'static str> {
    match path.rsplit_once('.')?.1 {
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        "ogg" => Some("audio/ogg"),
        "glb" => Some("model/gltf-binary"),
        "pgm" => Some("image/x-portable-graymap"),
        "ttf" => Some("font/ttf"),
        "otf" => Some("font/otf"),
        _ => None,
    }
}

/// Models that `etc/placeables.json` draws from this disk (`disk:<id>:media/models/…`).
/// Without them in the disk's media map the client places an invisible thing.
fn placeable_models_for(disk_id: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Thing {
        model: String,
    }
    #[derive(Deserialize)]
    struct Placeables {
        things: BTreeMap<String, Thing>,
    }
    let Ok(config) = serde_json::from_str::<Placeables>(include_str!("../../etc/placeables.json"))
    else {
        return Vec::new();
    };
    let prefix = format!("disk:{disk_id}:");
    config
        .things
        .into_values()
        .filter_map(|thing| thing.model.strip_prefix(&prefix).map(str::to_owned))
        .collect()
}

/// Parses the header of an equirectangular world raster (a binary P5 PGM of
/// `width == 2 * height`, the `maximum` maxval) and checks that the file holds
/// the whole raster. Only the header is read: `ishtaria-worldgen --earth`, not
/// the server, consumes the pixels.
fn world_pgm_header(path: &Path, maximum: u16) -> Result<(usize, usize)> {
    let name = path.display();
    let mut file = fs::File::open(path).with_context(|| format!("cannot read {name}"))?;
    let mut head = [0u8; 128];
    let read =
        std::io::Read::read(&mut file, &mut head).with_context(|| format!("cannot read {name}"))?;
    let length = fs::metadata(path)?.len();
    let mut cursor = 0usize;
    let mut tokens = Vec::with_capacity(4);
    while tokens.len() < 4 && cursor < read {
        if head[cursor] == b'#' {
            while cursor < read && head[cursor] != b'\n' {
                cursor += 1;
            }
            continue;
        }
        if (head[cursor] as char).is_ascii_whitespace() {
            cursor += 1;
            continue;
        }
        let start = cursor;
        while cursor < read && !(head[cursor] as char).is_ascii_whitespace() && head[cursor] != b'#'
        {
            cursor += 1;
        }
        tokens.push(String::from_utf8_lossy(&head[start..cursor]).into_owned());
    }
    let invalid = |message: &str| anyhow!("{name}: {message}");
    if tokens.first().map(String::as_str) != Some("P5") {
        bail!("{}", invalid("expected a binary P5 PGM"));
    }
    let (width, height, maxval): (usize, usize, u16) = match (
        tokens.get(1).and_then(|t| t.parse().ok()),
        tokens.get(2).and_then(|t| t.parse().ok()),
        tokens.get(3).and_then(|t| t.parse().ok()),
    ) {
        (Some(width), Some(height), Some(maxval)) => (width, height, maxval),
        _ => bail!("{}", invalid("invalid PGM header")),
    };
    if width == 0 || height == 0 || width != 2 * height || maxval != maximum {
        bail!(
            "{}",
            invalid(&format!(
                "equirectangular map must be width = 2 x height with maxval {maximum}"
            ))
        );
    }
    let sample = u64::from(maxval > 255) + 1;
    let offset = u64::try_from(cursor + 1).context("raster offset overflow")?;
    ensure!(
        length >= offset + width as u64 * height as u64 * sample,
        "{}",
        invalid("raster is truncated")
    );
    Ok((width, height))
}

/// A media path is `media/<dirs>/<name>.<ext>` of lowercase ASCII, with no traversal.
pub fn is_media_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("media/") else {
        return false;
    };
    media_type(path).is_some()
        && path.len() <= 160
        && !rest.is_empty()
        && rest.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
                })
        })
}

/// One disk exactly as read from its directory (ids still local).
#[derive(Clone, Debug)]
pub struct Disk {
    pub manifest: Manifest,
    pub sha256: String,
    pub places: Vec<Place>,
    pub npcs: Vec<Npc>,
    pub dialogues: Vec<Dialogue>,
    pub quests: Vec<Quest>,
    pub lore: Vec<Lore>,
    pub music: Vec<Music>,
    /// Optional Easter-egg unlocks (`easter_eggs.yaml` at the disk root).
    pub easter_eggs: Vec<EasterEgg>,
    /// Sky-ship flights between cities (`sky_flyers.yaml` at the disk root).
    pub sky_flyers: Option<SkyFlyers>,
    /// Knowledge cards of the characters (`knowledge.yaml` at the disk root).
    pub knowledge: Vec<KnowledgeCard>,
    /// Achievements of the disk (`achievements.yaml` at the disk root).
    pub achievements: Vec<DiskAchievement>,
    /// Houses and the like around the anchor of a place (`buildings/*.yaml`).
    pub buildings: Vec<Buildings>,
    /// Footpaths between the places of the disk (`trails/*.yaml`).
    pub trails: Vec<Trail>,
    /// Rivers of the real planet (`rivers/*.yaml`).
    pub rivers: Vec<River>,
    /// Media files (path below the disk -> absolute file) with their sha256.
    pub media: BTreeMap<String, (PathBuf, String)>,
    /// Spoken lines: (language, local text key) -> media path, from `media/voice/<language>/<key>.ogg`.
    pub voices: BTreeMap<(String, String), String>,
    pub strings: BTreeMap<String, BTreeMap<String, String>>,
}

fn is_id(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_egg_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 48
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.'))
}

fn is_disk_id(text: &str) -> bool {
    text.len() >= 2 && is_id(text, 32)
}

fn yaml_files(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "yaml") && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn read_limited(path: &Path, hasher: &mut Sha256, root: &Path) -> Result<String> {
    let meta = fs::metadata(path)?;
    ensure!(
        meta.len() <= MAX_FILE_BYTES,
        "{} is larger than {MAX_FILE_BYTES} bytes",
        path.display()
    );
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
    hasher.update((relative.len() as u64).to_le_bytes());
    hasher.update(relative.as_bytes());
    hasher.update((text.len() as u64).to_le_bytes());
    hasher.update(text.as_bytes());
    Ok(text)
}

fn parse<T: for<'de> Deserialize<'de>>(path: &Path, text: &str) -> Result<T> {
    serde_yaml::from_str(text).with_context(|| format!("invalid {}", path.display()))
}

impl Disk {
    /// Reads and checks one disk. `allow_draft` admits unreviewed generated dialogues.
    pub fn load(dir: &Path, allow_draft: bool) -> Result<Self> {
        let mut hasher = Sha256::new();
        let manifest_path = dir.join("datadisk.yaml");
        let manifest: Manifest = parse(
            &manifest_path,
            &read_limited(&manifest_path, &mut hasher, dir)?,
        )?;
        ensure!(is_disk_id(&manifest.id), "invalid disk id {}", manifest.id);
        parse_version(&manifest.version)?;
        let mut count = 1;
        let mut load_list = |sub: &str| -> Result<Vec<(PathBuf, String)>> {
            let mut out = Vec::new();
            for path in yaml_files(&dir.join(sub))? {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                out.push((path, text));
            }
            Ok(out)
        };
        let mut places = Vec::new();
        for (path, text) in load_list("places")? {
            places.extend(parse::<Vec<Place>>(&path, &text)?);
        }
        let mut npcs = Vec::new();
        for (path, text) in load_list("npcs")? {
            npcs.extend(parse::<Vec<Npc>>(&path, &text)?);
        }
        let mut lore = Vec::new();
        for (path, text) in load_list("lore")? {
            lore.extend(parse::<Vec<Lore>>(&path, &text)?);
        }
        let mut music = Vec::new();
        for (path, text) in load_list("music")? {
            music.extend(parse::<Vec<Music>>(&path, &text)?);
        }
        let mut dialogues = Vec::new();
        for (path, text) in load_list("dialogues")? {
            dialogues.push(parse::<Dialogue>(&path, &text)?);
        }
        let mut quests = Vec::new();
        for (path, text) in load_list("quests")? {
            let file: QuestFile = parse(&path, &text)?;
            quests.push(Quest {
                id: file.id,
                title_key: file.title_key,
                start_stage: file.start_stage,
                start_place: file.start_place,
                known_places: file.known_places,
                read_all: file.read_all,
                excerpt: file.excerpt,
                stages: file
                    .stages
                    .into_iter()
                    .map(|(id, stage)| {
                        (
                            id,
                            Stage {
                                text_key: stage.text_key,
                                final_stage: stage.final_stage,
                                reach: stage.reach,
                                guide: stage.guide,
                                fail_restart: stage.fail_restart,
                            },
                        )
                    })
                    .collect(),
            });
        }
        let easter_eggs = {
            let path = dir.join("easter_eggs.yaml");
            if path.is_file() {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                let eggs: Vec<EasterEgg> = parse(&path, &text)?;
                for egg in &eggs {
                    ensure!(is_egg_id(&egg.id), "invalid easter egg id {}", egg.id);
                    ensure!(is_id(&egg.npc, 48), "invalid easter egg npc {}", egg.npc);
                    ensure!(
                        !egg.clip.is_empty()
                            && egg.clip.len() <= 48
                            && egg
                                .clip
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_'),
                        "invalid easter egg clip {}",
                        egg.clip
                    );
                }
                eggs
            } else {
                Vec::new()
            }
        };
        let sky_flyers = {
            let path = dir.join("sky_flyers.yaml");
            if path.is_file() {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                let flyers: SkyFlyers = parse(&path, &text)?;
                ensure!(
                    (600..=86_400).contains(&flyers.interval_s),
                    "sky flyers: interval_s must be 600 to 86400"
                );
                ensure!(
                    flyers.duration_s >= 10 && flyers.duration_s <= flyers.interval_s / 2,
                    "sky flyers: duration_s must be 10 to half of the interval"
                );
                ensure!(
                    flyers.altitude_m.is_finite()
                        && (100.0..=20_000.0).contains(&flyers.altitude_m),
                    "sky flyers: altitude_m must be 100 to 20000"
                );
                ensure!(
                    (2..=16).contains(&flyers.cities.len())
                        && flyers.cities.iter().all(|city| is_id(city, 48)),
                    "sky flyers: 2 to 16 valid city ids"
                );
                ensure!(
                    (1..=8).contains(&flyers.ships.len()),
                    "sky flyers: 1 to 8 ships"
                );
                for ship in &flyers.ships {
                    ensure!(is_id(&ship.id, 48), "invalid sky ship id {}", ship.id);
                    ensure!(
                        ship.model.starts_with("media/")
                            && ship.model.ends_with(".glb")
                            && !ship.model.contains(".."),
                        "invalid sky ship model {}",
                        ship.model
                    );
                    if let Some(achievement) = &ship.achievement {
                        ensure!(
                            is_achievement_id(achievement),
                            "invalid sky ship achievement {achievement}"
                        );
                    }
                    ensure!(
                        ship.scale.is_finite() && (0.1..=100.0).contains(&ship.scale),
                        "invalid sky ship scale {}",
                        ship.id
                    );
                }
                Some(flyers)
            } else {
                None
            }
        };
        let knowledge = {
            let path = dir.join("knowledge.yaml");
            if path.is_file() {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                parse::<Vec<KnowledgeCard>>(&path, &text)?
            } else {
                Vec::new()
            }
        };
        let achievements = {
            let path = dir.join("achievements.yaml");
            if path.is_file() {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                parse::<Vec<DiskAchievement>>(&path, &text)?
            } else {
                Vec::new()
            }
        };
        let buildings = {
            let folder = dir.join("buildings");
            let mut files: Vec<PathBuf> = Vec::new();
            if folder.is_dir() {
                for entry in fs::read_dir(&folder)? {
                    let path = entry?.path();
                    if path
                        .extension()
                        .is_some_and(|extension| extension == "yaml")
                    {
                        files.push(path);
                    }
                }
                files.sort();
            }
            let mut all = Vec::new();
            for path in files {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                all.push(parse::<Buildings>(&path, &text)?);
            }
            all
        };
        let trails = {
            let folder = dir.join("trails");
            let mut files: Vec<PathBuf> = Vec::new();
            if folder.is_dir() {
                for entry in fs::read_dir(&folder)? {
                    let path = entry?.path();
                    if path
                        .extension()
                        .is_some_and(|extension| extension == "yaml")
                    {
                        files.push(path);
                    }
                }
                files.sort();
            }
            let mut all = Vec::new();
            for path in files {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                all.push(parse::<Trail>(&path, &text)?);
            }
            all
        };
        let rivers = {
            let folder = dir.join("rivers");
            let mut files: Vec<PathBuf> = Vec::new();
            if folder.is_dir() {
                for entry in fs::read_dir(&folder)? {
                    let path = entry?.path();
                    if path
                        .extension()
                        .is_some_and(|extension| extension == "yaml")
                    {
                        files.push(path);
                    }
                }
                files.sort();
            }
            let mut all = Vec::new();
            for path in files {
                count += 1;
                ensure!(count <= MAX_FILES, "too many files in the datadisk");
                let text = read_limited(&path, &mut hasher, dir)?;
                match parse::<RiverFile>(&path, &text)? {
                    RiverFile::One(river) => all.push(river),
                    RiverFile::Many(rivers) => all.extend(rivers),
                }
            }
            all
        };
        let mut strings = BTreeMap::new();
        for language in &manifest.languages {
            ensure!(
                language.len() == 2 && language.chars().all(|c| c.is_ascii_lowercase()),
                "invalid language {language}"
            );
            let path = dir.join("i18n").join(format!("{language}.yaml"));
            ensure!(path.is_file(), "i18n/{language}.yaml is missing");
            let text = read_limited(&path, &mut hasher, dir)?;
            let table: BTreeMap<String, String> = parse(&path, &text)?;
            ensure!(
                table.values().all(|value| value.len() <= 2000),
                "{language}: a string is longer than 2000 bytes"
            );
            strings.insert(language.clone(), table);
        }
        // Only files that an NPC, a track or a server placeable on this disk names are shipped;
        // they are part of the hash. Placeables (etc/placeables.json `disk:<id>:…`) are otherwise
        // invisible: the client fetches them through /story/media and a missing file is never drawn.
        let placeable_media = placeable_models_for(&manifest.id);
        let mut wanted: Vec<&str> = npcs.iter().filter_map(|n| n.portrait.as_deref()).collect();
        wanted.extend(npcs.iter().filter_map(|n| n.character.model.as_deref()));
        for structure in places.iter().filter_map(|place| place.structure.as_ref()) {
            wanted.push(structure.model.as_str());
            wanted.extend(structure.collision.as_deref());
        }
        for building in buildings.iter().flat_map(|file| file.items.iter()) {
            wanted.push(building.model.as_str());
        }
        wanted.extend(
            manifest
                .settlement_houses
                .iter()
                .map(|style| style.model.as_str()),
        );
        wanted.extend(trails.iter().filter_map(|trail| trail.model.as_deref()));
        for terrain in places.iter().filter_map(|place| place.terrain.as_ref()) {
            wanted.push(terrain.heightmap.as_str());
            wanted.extend(terrain.water.as_deref());
            wanted.extend(terrain.clear.as_deref());
            wanted.extend(terrain.map.as_deref());
        }
        wanted.extend(music.iter().map(|m| m.file.as_str()));
        wanted.extend(knowledge.iter().map(|card| card.image.as_str()));
        wanted.extend(manifest.cover.as_deref());
        wanted.extend(manifest.loading_marker.as_deref());
        wanted.extend(manifest.player_model.as_deref());
        wanted.extend(manifest.ordinal_font.as_deref());
        wanted.extend(
            sky_flyers
                .iter()
                .flat_map(|flyers| flyers.ships.iter().map(|ship| ship.model.as_str())),
        );
        wanted.extend(placeable_media.iter().map(String::as_str));
        let world_files: Vec<&str> = manifest
            .world
            .iter()
            .flat_map(|w| {
                [
                    Some(w.terrain.heightmap.as_str()),
                    Some(w.terrain.water.as_str()),
                    w.biomes.as_ref().map(|biomes| biomes.map.as_str()),
                ]
            })
            .flatten()
            .collect();
        wanted.extend(world_files.iter().copied());
        // Spoken lines: dialogue node text, and quest tablet intros (narrator paraphrase).
        let mut spoken: std::collections::BTreeSet<&str> = dialogues
            .iter()
            .flat_map(|d| d.nodes.values())
            .filter_map(|n| n.text_key.as_deref())
            .collect();
        for quest in &quests {
            if let Some(excerpt) = &quest.excerpt {
                spoken.insert(excerpt.paraphrase_key.as_str());
            }
        }
        let mut voices = BTreeMap::new();
        let mut voice_paths = Vec::new();
        for language in &manifest.languages {
            let folder = dir.join("media").join("voice").join(language);
            if !folder.is_dir() {
                continue;
            }
            for key in &spoken {
                let relative = format!("media/voice/{language}/{key}.ogg");
                if fs::symlink_metadata(dir.join(&relative)).is_ok() {
                    voices.insert((language.clone(), (*key).to_owned()), relative.clone());
                    voice_paths.push(relative);
                }
            }
            ensure!(
                voices.len() <= MAX_VOICES_PER_LANGUAGE,
                "{language}: too many spoken lines"
            );
        }
        wanted.extend(voice_paths.iter().map(String::as_str));
        wanted.sort_unstable();
        wanted.dedup();
        let mut media = BTreeMap::new();
        for relative in wanted {
            ensure!(is_media_path(relative), "invalid media path {relative}");
            let path = dir.join(relative);
            let limit = if world_files.contains(&relative) {
                MAX_WORLD_TERRAIN_BYTES
            } else if relative.starts_with("media/voice/") {
                MAX_VOICE_BYTES
            } else if relative.starts_with("media/terrain/") {
                MAX_TERRAIN_BYTES
            } else if relative.ends_with(".ogg") {
                MAX_MUSIC_BYTES
            } else if relative.ends_with(".glb") {
                MAX_MODEL_BYTES
            } else {
                MAX_PORTRAIT_BYTES
            };
            let meta = fs::symlink_metadata(&path)
                .with_context(|| format!("media file {relative} is missing"))?;
            ensure!(meta.is_file(), "media {relative} is not a regular file");
            ensure!(
                meta.len() <= limit,
                "media {relative} is larger than {limit} bytes"
            );
            let bytes = fs::read(&path)?;
            let digest = format!("{:x}", Sha256::digest(&bytes));
            // Spoken lines and 3D models are presentation (like UI language): they are served and
            // size-checked, but must not change the world's pinned datadisk identity. Otherwise
            // shipping a Piper dub or a repaired model for an already-generated world makes the
            // story unload. Walking meshes are read from the installed files at every start.
            if !relative.starts_with("media/voice/") && !relative.ends_with(".glb") {
                hasher.update((relative.len() as u64).to_le_bytes());
                hasher.update(relative.as_bytes());
                hasher.update(digest.as_bytes());
            }
            media.insert(relative.to_owned(), (path, digest));
        }
        let disk = Self {
            manifest,
            sha256: format!("{:x}", hasher.finalize()),
            places,
            npcs,
            dialogues,
            quests,
            lore,
            music,
            easter_eggs,
            sky_flyers,
            knowledge,
            achievements,
            buildings,
            trails,
            rivers,
            media,
            voices,
            strings,
        };
        disk.check(allow_draft)?;
        Ok(disk)
    }

    /// The biomes this disk paints over its planet, read and checked, when it defines any.
    pub fn world_biome_map(&self) -> Result<Option<crate::environment::BiomeMap>> {
        let Some(biomes) = self
            .manifest
            .world
            .as_ref()
            .and_then(|world| world.biomes.as_ref())
        else {
            return Ok(None);
        };
        let id = &self.manifest.id;
        let path = self
            .media
            .get(&biomes.map)
            .map(|(path, _)| path.as_path())
            .with_context(|| format!("{id}: the biome map is missing from the media list"))?;
        let bytes = fs::read(path).with_context(|| format!("{id}: cannot read the biome map"))?;
        crate::environment::BiomeMap::from_pgm(&bytes)
            .map(Some)
            .map_err(|message| anyhow!("{id}: invalid biome map: {message}"))
    }

    fn check(&self, allow_draft: bool) -> Result<()> {
        let id = &self.manifest.id;
        if let Some(flyers) = &self.sky_flyers {
            for ship in &flyers.ships {
                ensure!(
                    self.media.contains_key(&ship.model),
                    "{id}: sky ship model {} is missing from the media list",
                    ship.model
                );
            }
        }
        if let Some(world) = &self.manifest.world {
            let heightmap = world_pgm_header(
                self.media
                    .get(&world.terrain.heightmap)
                    .map(|(path, _)| path.as_path())
                    .context("the world heightmap is missing from the media list")?,
                65535,
            )
            .with_context(|| format!("{id}: invalid world heightmap"))?;
            let water = world_pgm_header(
                self.media
                    .get(&world.terrain.water)
                    .map(|(path, _)| path.as_path())
                    .context("the world water mask is missing from the media list")?,
                255,
            )
            .with_context(|| format!("{id}: invalid world water mask"))?;
            ensure!(
                heightmap == water,
                "{id}: the world water mask must match the heightmap size {}x{}",
                heightmap.0,
                heightmap.1
            );
            if let Some(map) = self.world_biome_map()? {
                ensure!(
                    (map.width, map.height) == heightmap,
                    "{id}: the biome map must match the heightmap size {}x{}",
                    heightmap.0,
                    heightmap.1
                );
            }
        }
        let places: HashSet<&str> = unique(self.places.iter().map(|p| p.id.as_str()), "place")?;
        unique(self.npcs.iter().map(|n| n.id.as_str()), "npc")?;
        let dialogues: HashSet<&str> =
            unique(self.dialogues.iter().map(|d| d.id.as_str()), "dialogue")?;
        let quests: HashMap<&str, &Quest> =
            self.quests.iter().map(|q| (q.id.as_str(), q)).collect();
        ensure!(
            quests.len() == self.quests.len(),
            "{id}: duplicate quest id"
        );
        let local = |reference: &str| !reference.contains(':');
        let key_ok = |key: &str| -> Result<()> {
            for (language, table) in &self.strings {
                ensure!(
                    table.contains_key(key),
                    "{id}: text key {key} missing in {language}"
                );
            }
            Ok(())
        };
        for place in &self.places {
            ensure!(is_id(&place.id, 48), "{id}: invalid place id {}", place.id);
            key_ok(&place.name_key)?;
            if let Some(parent) = &place.parent {
                ensure!(
                    !local(parent) || places.contains(parent.as_str()),
                    "{id}: place {} has unknown parent {parent}",
                    place.id
                );
            }
            if let Some(locate) = &place.locate {
                ensure!(
                    !local(&locate.from)
                        || (places.contains(locate.from.as_str()) && locate.from != place.id),
                    "{id}: place {} is located from unknown {}",
                    place.id,
                    locate.from
                );
                ensure!(
                    locate.bearing_deg.is_finite()
                        && (0.0..360.0).contains(&locate.bearing_deg)
                        && locate.distance_m.is_finite()
                        && (1.0..=20_000_000.0).contains(&locate.distance_m)
                        && locate
                            .tolerance_m
                            .map_or(true, |t| t.is_finite() && (0.0..=5_000_000.0).contains(&t)),
                    "{id}: place {} has an invalid location (bearing 0..360, distance 1 m to 20000 km)",
                    place.id
                );
                ensure!(
                    place.at.is_none(),
                    "{id}: place {} cannot be both located and pinned",
                    place.id
                );
            }
            if let Some(geo) = &place.geo {
                ensure!(
                    self.manifest.world.is_some(),
                    "{id}: place {} is pinned to a historical site, but the disk does not define the world's real planet",
                    place.id
                );
                ensure!(
                    geo.latitude_deg.is_finite()
                        && (-90.0..=90.0).contains(&geo.latitude_deg)
                        && geo.longitude_deg.is_finite()
                        && (-180.0..=180.0).contains(&geo.longitude_deg),
                    "{id}: place {} has an invalid historical position",
                    place.id
                );
                for (what, wrong) in [
                    ("a parent", place.parent.is_some()),
                    ("a town spot", place.at.is_some()),
                    ("a location", place.locate.is_some()),
                    ("near places", !place.requires.near.is_empty()),
                ] {
                    ensure!(
                        !wrong,
                        "{id}: a place pinned to a historical site cannot also have {what}",
                    );
                }
            }
            for near in &place.requires.near {
                ensure!(
                    !local(&near.place) || places.contains(near.place.as_str()),
                    "{id}: place {} is near unknown {}",
                    place.id,
                    near.place
                );
                ensure!(
                    near.min_m >= 0.0 && near.max_m > near.min_m && near.max_m.is_finite(),
                    "{id}: place {} has an invalid distance range",
                    place.id
                );
            }
            for biome in &place.requires.biome {
                ensure!(
                    BIOMES.iter().any(|(name, _)| name == biome),
                    "{id}: unknown biome {biome}"
                );
            }
            if let Some(scenery) = &place.scenery {
                ensure!(
                    matches!(
                        scenery.preset.as_str(),
                        "town" | "graveyard" | "fortress" | "pasture"
                    ),
                    "{id}: unknown scenery preset {}",
                    scenery.preset
                );
                ensure!(
                    scenery
                        .size
                        .as_deref()
                        .map_or(true, |size| ["hamlet", "village", "town"].contains(&size)),
                    "{id}: unknown settlement size"
                );
            }
            if let Some(structure) = &place.structure {
                ensure!(
                    place.scenery.is_none(),
                    "{id}: place {} has both scenery and a structure",
                    place.id
                );
                for path in std::iter::once(&structure.model).chain(structure.collision.iter()) {
                    ensure!(
                        path.starts_with("media/models/") && path.ends_with(".glb"),
                        "{id}: structure model {path} must be a .glb below media/models/"
                    );
                }
                if let Some(vehicle) = &structure.vehicle {
                    ensure!(
                        structure.on_water || structure.at_sea,
                        "{id}: the vehicle {} must float (on_water or at_sea)",
                        place.id
                    );
                    ensure!(
                        vehicle.speed_m_s.is_finite() && (0.2..=30.0).contains(&vehicle.speed_m_s),
                        "{id}: the vehicle {} has a speed out of range",
                        place.id
                    );
                    if let Some(clip) = &vehicle.clip {
                        ensure!(
                            !clip.is_empty()
                                && clip.len() <= 32
                                && clip.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                            "{id}: invalid vehicle clip {clip}"
                        );
                    }
                }
                let in_range = |value: Option<f64>, low: f64, high: f64| {
                    value.map_or(true, |value| {
                        value.is_finite() && (low..=high).contains(&value)
                    })
                };
                ensure!(
                    in_range(structure.scale_m, 0.05, 20.0)
                        && in_range(structure.yaw_deg, -360.0, 360.0)
                        && in_range(structure.visible_m, 50.0, 5000.0)
                        && structure.offset_m.map_or(true, |offset| offset
                            .iter()
                            .all(|v| v.is_finite() && v.abs() <= 2000.0))
                        && structure.ground_m.map_or(true, |point| point
                            .iter()
                            .all(|v| v.is_finite() && v.abs() <= 1000.0))
                        && in_range(structure.sink_m, -2.0, 10.0)
                        && structure.deck.as_ref().map_or(true, |deck| {
                            (2.0..=200.0).contains(&deck.length_m)
                                && (1.0..=20.0).contains(&deck.width_m)
                        }),
                    "{id}: place {} has a structure value out of range",
                    place.id
                );
            }
            if let Some(terrain) = &place.terrain {
                for path in std::iter::once(&terrain.heightmap)
                    .chain(terrain.water.iter())
                    .chain(terrain.clear.iter())
                    .chain(terrain.map.iter())
                {
                    ensure!(
                        path.starts_with("media/terrain/") && path.ends_with(".png"),
                        "{id}: terrain patch {path} must be a .png below media/terrain/"
                    );
                }
                let in_range = |value: f64, low: f64, high: f64| {
                    value.is_finite() && (low..=high).contains(&value)
                };
                ensure!(
                    terrain
                        .extent_m
                        .iter()
                        .all(|&v| in_range(v, 100.0, 10000.0)),
                    "{id}: place {} has a terrain extent out of range",
                    place.id
                );
                ensure!(
                    terrain
                        .offset_m
                        .map_or([0.0, 0.0], |o| o)
                        .iter()
                        .all(|&v| { v.is_finite() && v.abs() <= 5000.0 }),
                    "{id}: place {} has a terrain offset out of range",
                    place.id
                );
                let feather = terrain.feather_m.unwrap_or(100.0);
                let visible = terrain.visible_m.unwrap_or(1200.0);
                ensure!(
                    in_range(feather, 10.0, 500.0) && in_range(visible, 100.0, 5000.0),
                    "{id}: place {} has a terrain value out of range",
                    place.id
                );
                let [east, north] = terrain.offset_m.unwrap_or([0.0, 0.0]);
                ensure!(
                    (east.abs() + feather) <= terrain.extent_m[0] / 2.0
                        && (north.abs() + feather) <= terrain.extent_m[1] / 2.0,
                    "{id}: place {} keeps its anchor outside the feathered terrain core",
                    place.id
                );
            }
            if let Some(at) = &place.at {
                ensure!(
                    ["gate", "alley"].contains(&at.as_str()) && place.parent.is_some(),
                    "{id}: place {} is pinned to unknown spot {at} or has no parent town",
                    place.id
                );
            }
            ensure!(
                matches!(
                    place.kind.as_str(),
                    "city" | "building" | "graveyard" | "landmark" | "camp"
                ),
                "{id}: unknown place kind {}",
                place.kind
            );
        }
        ensure!(
            self.places.iter().filter(|place| place.spawn).count() <= 1,
            "{id}: at most one place may be the spawn point"
        );
        // Parent chains must end.
        let parent_of: HashMap<&str, &str> = self
            .places
            .iter()
            .filter_map(|p| {
                p.parent
                    .as_deref()
                    .filter(|r| local(r))
                    .map(|r| (p.id.as_str(), r))
            })
            .collect();
        for place in &self.places {
            let mut current = place.id.as_str();
            for _ in 0..=self.places.len() {
                match parent_of.get(current) {
                    Some(next) => current = next,
                    None => break,
                }
            }
            ensure!(
                !parent_of.contains_key(current),
                "{id}: place parent cycle at {}",
                place.id
            );
        }
        let mut cards = std::collections::HashSet::new();
        for card in &self.knowledge {
            ensure!(
                is_id(&card.id, 48),
                "{id}: invalid knowledge id {}",
                card.id
            );
            ensure!(
                cards.insert(card.id.as_str()),
                "{id}: duplicate knowledge card {}",
                card.id
            );
            key_ok(&card.title_key)?;
            key_ok(&card.text_key)?;
            key_ok(&card.credit_key)?;
            ensure!(
                is_media_path(&card.image)
                    && card.image.starts_with("media/knowledge/")
                    && (card.image.ends_with(".png") || card.image.ends_with(".jpg")),
                "{id}: knowledge {} image {} must be a png or jpg below media/knowledge/",
                card.id,
                card.image
            );
            ensure!(
                self.media.contains_key(&card.image),
                "{id}: knowledge {} image {} is missing",
                card.id,
                card.image
            );
            ensure!(
                card.wikipedia.contains_key("en"),
                "{id}: knowledge {} needs an English Wikipedia title",
                card.id
            );
            for (language, title) in &card.wikipedia {
                ensure!(
                    language.len() == 2 && language.bytes().all(|b| b.is_ascii_lowercase()),
                    "{id}: knowledge {} has an invalid language {language}",
                    card.id
                );
                ensure!(
                    is_wiki_title(title),
                    "{id}: knowledge {} has an invalid Wikipedia title {title}",
                    card.id
                );
            }
        }
        let mut buildings_of = HashSet::new();
        for file in &self.buildings {
            ensure!(
                self.places.iter().any(|place| place.id == file.place),
                "{id}: buildings of unknown place {}",
                file.place
            );
            ensure!(
                buildings_of.insert(file.place.as_str()),
                "{id}: a second buildings file for place {}",
                file.place
            );
            ensure!(
                file.items.len() <= MAX_BUILDINGS,
                "{id}: more than {MAX_BUILDINGS} buildings at {}",
                file.place
            );
            let finite = |value: f64, low: f64, high: f64| {
                value.is_finite() && (low..=high).contains(&value)
            };
            for item in &file.items {
                ensure!(
                    item.model.starts_with("media/models/") && item.model.ends_with(".glb"),
                    "{id}: building model {} must be a .glb below media/models/",
                    item.model
                );
                ensure!(
                    finite(item.x, -4000.0, 4000.0)
                        && finite(item.z, -4000.0, 4000.0)
                        && finite(item.yaw_deg, 0.0, 360.0)
                        && item.scale.iter().all(|value| finite(*value, 0.05, 20.0))
                        && item
                            .footprint
                            .iter()
                            .all(|value| finite(*value, 1.0, 100.0))
                        && item.sink_m.map_or(true, |sink| finite(sink, -2.0, 10.0)),
                    "{id}: a building at {} has a value out of range",
                    file.place
                );
            }
        }
        ensure!(
            self.rivers.len() <= MAX_RIVERS
                && self
                    .rivers
                    .iter()
                    .map(|river| river.points.len())
                    .sum::<usize>()
                    <= MAX_RIVER_POINTS_TOTAL,
            "{id}: too many rivers"
        );
        for river in &self.rivers {
            ensure!(
                (2..=MAX_RIVER_POINTS).contains(&river.points.len())
                    && river.points.iter().all(|[latitude, longitude, width]| {
                        latitude.abs() <= 90.0
                            && longitude.abs() <= 180.0
                            && (MIN_RIVER_WIDTH_M..=MAX_RIVER_WIDTH_M).contains(width)
                    })
                    && river
                        .bed_m
                        .map_or(true, |bed| (MIN_CANAL_BED_M..=MAX_CANAL_BED_M)
                            .contains(&bed)),
                "{id}: river {} has bad points, width or bed",
                river.id
            );
        }
        for trail in &self.trails {
            ensure!(
                (2..=MAX_TRAIL_PLACES).contains(&trail.places.len()),
                "{id}: a trail passes two to {MAX_TRAIL_PLACES} places"
            );
            for place in &trail.places {
                ensure!(
                    self.places.iter().any(|known| &known.id == place),
                    "{id}: trail through unknown place {place}"
                );
            }
            if let Some(model) = &trail.model {
                ensure!(
                    model.starts_with("media/models/") && model.ends_with(".glb"),
                    "{id}: trail model {model} must be a .glb below media/models/"
                );
            }
            for clearance in [trail.start_clearance_m, trail.end_clearance_m]
                .into_iter()
                .flatten()
            {
                ensure!(
                    clearance.is_finite() && (0.0..=200.0).contains(&clearance),
                    "{id}: a trail clearance is out of range"
                );
            }
        }
        let mut achievements = HashSet::new();
        for achievement in &self.achievements {
            ensure!(
                is_achievement_id(&achievement.id),
                "{id}: invalid achievement id {}",
                achievement.id
            );
            ensure!(
                achievements.insert(achievement.id.as_str()),
                "{id}: duplicate achievement {}",
                achievement.id
            );
            key_ok(&achievement.title_key)?;
            key_ok(&achievement.description_key)?;
            ensure!(
                is_id(&achievement.icon, 48),
                "{id}: achievement {} has an invalid icon {}",
                achievement.id,
                achievement.icon
            );
            for place in &achievement.read_all {
                ensure!(
                    is_id(place, 48),
                    "{id}: achievement {} has an invalid place {place} to read",
                    achievement.id
                );
            }
            ensure!(
                achievement.read_all.len() <= 64,
                "{id}: achievement {} lists too many places to read (at most 64)",
                achievement.id
            );
            ensure!(
                crate::achievements::CATEGORIES.contains(&achievement.category.as_str()),
                "{id}: achievement {} has an unknown category {}",
                achievement.id,
                achievement.category
            );
        }
        for place in &self.places {
            let Some(structure) = &place.structure else {
                continue;
            };
            if let Some(about) = &structure.about {
                ensure!(
                    !local(about) || cards.contains(about.as_str()),
                    "{id}: place {} has unknown knowledge card {about}",
                    place.id
                );
            }
            if let Some(achievement) = &structure.achievement {
                ensure!(
                    structure.about.is_some(),
                    "{id}: place {} grants an achievement without anything to read",
                    place.id
                );
                ensure!(
                    !local(achievement) || achievements.contains(achievement.as_str()),
                    "{id}: place {} has unknown achievement {achievement}",
                    place.id
                );
            }
        }
        for npc in &self.npcs {
            ensure!(is_id(&npc.id, 48), "{id}: invalid npc id {}", npc.id);
            key_ok(&npc.name_key)?;
            if let Some(about) = &npc.about {
                ensure!(
                    !local(about) || cards.contains(about.as_str()),
                    "{id}: npc {} has unknown knowledge card {about}",
                    npc.id
                );
            }
            if let Some(bio) = &npc.bio_key {
                key_ok(bio)?;
            }
            ensure!(
                !local(&npc.place) || places.contains(npc.place.as_str()),
                "{id}: npc {} stands at unknown place {}",
                npc.id,
                npc.place
            );
            ensure!(
                !local(&npc.dialogue) || dialogues.contains(npc.dialogue.as_str()),
                "{id}: npc {} has unknown dialogue {}",
                npc.id,
                npc.dialogue
            );
            ensure!(
                matches!(
                    npc.character.pack.as_str(),
                    "protagonists" | "retro" | "survivors"
                ),
                "{id}: unknown character pack {}",
                npc.character.pack
            );
            if let Some(model) = &npc.character.model {
                ensure!(
                    model.starts_with("media/models/") && model.ends_with(".glb"),
                    "{id}: model {model} must be a .glb below media/models/"
                );
            }
        }
        let tracks: HashSet<&str> = unique(self.music.iter().map(|m| m.id.as_str()), "music")?;
        for track in &self.music {
            key_ok(&track.title_key)?;
            ensure!(
                track.file.ends_with(".ogg"),
                "{id}: track {} must be an .ogg file",
                track.id
            );
        }
        if let Some(cover) = &self.manifest.cover {
            ensure!(
                cover.ends_with(".png") || cover.ends_with(".jpg"),
                "{id}: cover {cover} must be a png or jpg"
            );
        }
        if let Some(marker) = &self.manifest.loading_marker {
            ensure!(
                marker.ends_with(".png"),
                "{id}: loading_marker {marker} must be a png"
            );
        }
        for (label, track) in [
            ("cover_music", self.manifest.cover_music.as_deref()),
            ("ambient_music", self.manifest.ambient_music.as_deref()),
        ] {
            if let Some(track) = track {
                ensure!(
                    tracks.contains(track),
                    "{id}: {label} names unknown music {track}"
                );
            }
        }
        for place in &self.places {
            if let Some(wildlife) = &place.wildlife {
                ensure!(
                    !wildlife.flora.is_empty() || !wildlife.fauna.is_empty(),
                    "{id}: place {} wildlife needs flora or fauna entries",
                    place.id
                );
                for entry in wildlife.flora.iter().chain(wildlife.fauna.iter()) {
                    ensure!(
                        (0.0..=1000.0).contains(&entry.weight) && entry.weight > 0.0,
                        "{id}: place {} wildlife weight must be > 0 and <= 1000",
                        place.id
                    );
                }
                if let Some(radius) = wildlife.radius_m {
                    ensure!(
                        (1.0..=20000.0).contains(&radius),
                        "{id}: place {} wildlife radius_m must be 1..20000",
                        place.id
                    );
                }
                if let Some(density) = wildlife.density {
                    ensure!(
                        (0.0..=16.0).contains(&density) && density > 0.0,
                        "{id}: place {} wildlife density must be > 0 and <= 16",
                        place.id
                    );
                }
            }
        }
        if let Some(character) = &self.manifest.player_character {
            ensure!(
                crate::players::valid_character(character),
                "{id}: player_character {character} is not a character of the creator"
            );
        }
        ensure!(
            self.manifest.settlement_houses.len() <= MAX_HOUSE_STYLES,
            "{id}: more than {MAX_HOUSE_STYLES} settlement house styles"
        );
        for style in &self.manifest.settlement_houses {
            ensure!(
                style.model.starts_with("media/models/") && style.model.ends_with(".glb"),
                "{id}: settlement house model {} must be a .glb below media/models/",
                style.model
            );
            let ok = |range: [f64; 2], low: f64, high: f64| {
                range
                    .iter()
                    .all(|v| v.is_finite() && (low..=high).contains(v))
                    && range[0] <= range[1]
            };
            ensure!(
                style
                    .native_m
                    .iter()
                    .all(|v| v.is_finite() && *v > 0.01 && *v < 500.0)
                    && ok(style.width_m, 3.0, 40.0)
                    && ok(style.depth_m, 3.0, 40.0)
                    && ok(style.height_m, 2.0, 30.0)
                    && style
                        .sink_m
                        .map_or(true, |v| v.is_finite() && (-2.0..=10.0).contains(&v)),
                "{id}: a settlement house style {} has a value out of range",
                style.model
            );
        }
        if let Some(ground) = &self.manifest.ground {
            ensure!(
                GROUND_SETS.contains(&ground.as_str()),
                "{id}: ground {ground} is not a ground set of the client (one of {GROUND_SETS:?})"
            );
        }
        if let Some(layers) = &self.manifest.ground_layers {
            for (key, names) in layers {
                ensure!(
                    GROUND_LAYER_KEYS.contains(&key.as_str()),
                    "{id}: ground_layers key {key} is not one of {GROUND_LAYER_KEYS:?}"
                );
                ensure!(
                    (1..=3).contains(&names.len()),
                    "{id}: ground_layers {key} needs one to three layers"
                );
                for name in names {
                    ensure!(
                        GROUND_LAYERS.contains(&name.as_str()),
                        "{id}: ground layer {name} is not one of the client's {GROUND_LAYERS:?}"
                    );
                }
            }
        }
        if let Some(sky) = &self.manifest.astronomy {
            ensure!(
                sky.year
                    .map_or(true, |year| (-9000.0..=11000.0).contains(&year)),
                "{id}: astronomy year must be -9000..11000"
            );
            ensure!(
                sky.obliquity_deg
                    .map_or(true, |tilt| (0.0..=60.0).contains(&tilt)),
                "{id}: astronomy obliquity_deg must be 0..60"
            );
            ensure!(
                sky.sidereal_day_seconds
                    .map_or(true, |day| (3600.0..=400_000.0).contains(&day)),
                "{id}: astronomy sidereal_day_seconds must be 3600..400000"
            );
        }
        if let Some(body) = &self.manifest.player_body {
            ensure!(
                self.manifest.player_character.is_some(),
                "{id}: player_body needs player_character, the character it describes"
            );
            ensure!(
                (0.5..=8.0).contains(&body.height_m) && (1.0..=20.0).contains(&body.toughness),
                "{id}: player_body height_m must be 0.5..8 and toughness 1..20"
            );
        }
        if let Some(numerals) = &self.manifest.ordinal_numerals {
            ensure!(
                matches!(numerals.as_str(), "roman" | "sumerian"),
                "{id}: ordinal_numerals must be roman or sumerian"
            );
            ensure!(
                numerals != "sumerian" || self.manifest.ordinal_font.is_some(),
                "{id}: sumerian ordinal_numerals need an ordinal_font with cuneiform glyphs"
            );
        }
        if let Some(font) = &self.manifest.ordinal_font {
            ensure!(
                font.starts_with("media/fonts/")
                    && (font.ends_with(".ttf") || font.ends_with(".otf")),
                "{id}: ordinal_font {font} must be a .ttf or .otf below media/fonts/"
            );
        }
        if let Some(model) = &self.manifest.player_model {
            ensure!(
                self.manifest.player_character.is_some(),
                "{id}: player_model needs player_character, the look it replaces"
            );
            ensure!(
                model.starts_with("media/models/") && model.ends_with(".glb"),
                "{id}: player_model {model} must be a .glb below media/models/"
            );
        }
        for npc in &self.npcs {
            if let Some(movement) = &npc.movement {
                ensure!(
                    (1.0..=200.0).contains(&movement.radius_m)
                        && (0.2..=8.0).contains(&movement.speed_m_s)
                        && (0.0..=120.0).contains(&movement.pause_s),
                    "{id}: npc {} movement needs radius_m 1..200, speed_m_s 0.2..8 and pause_s 0..120",
                    npc.id
                );
                match movement.kind {
                    MovementKind::Patrol if movement.follow.is_some() => ensure!(
                        movement.waypoints.is_empty()
                            && self
                                .trails
                                .iter()
                                .any(|trail| trail.id.as_deref() == movement.follow.as_deref()),
                        "{id}: npc {} follows a trail the disk does not have",
                        npc.id
                    ),
                    MovementKind::Patrol => ensure!(
                        (2..=16).contains(&movement.waypoints.len())
                            && movement
                                .waypoints
                                .iter()
                                .all(|spot| spot[0].abs() <= 1000.0 && spot[1].abs() <= 1000.0),
                        "{id}: npc {} patrol needs 2 to 16 waypoints within 1000 m",
                        npc.id
                    ),
                    MovementKind::Wander => ensure!(
                        movement.waypoints.is_empty(),
                        "{id}: npc {} wanders: waypoints belong to a patrol",
                        npc.id
                    ),
                    MovementKind::Herd => ensure!(
                        movement.waypoints.len() == 1,
                        "{id}: npc {} drives a herd to exactly one pasture",
                        npc.id
                    ),
                    MovementKind::Travel => ensure!(
                        (2..=24).contains(&movement.waypoints.len())
                            && movement.waypoints.iter().all(|spot| {
                                spot[0].abs() <= super::trails::MAX_TRAIL_M
                                    && spot[1].abs() <= super::trails::MAX_TRAIL_M
                            }),
                        "{id}: npc {} travel needs 2 to 24 waypoints along a trail",
                        npc.id
                    ),
                }
                ensure!(
                    !npc.tags.iter().any(|tag| tag.starts_with("shop:")),
                    "{id}: npc {} keeps a shop and cannot walk away from it",
                    npc.id
                );
            }
            if let Some(size) = npc.size {
                ensure!(
                    (0.5..=4.0).contains(&size),
                    "{id}: npc {} size must be 0.5..4",
                    npc.id
                );
            }
            if let Some(portrait) = &npc.portrait {
                ensure!(
                    portrait.ends_with(".png") || portrait.ends_with(".jpg"),
                    "{id}: portrait {portrait} must be a png or jpg"
                );
            }
        }
        for dialogue in &self.dialogues {
            if let Some(track) = &dialogue.music {
                ensure!(
                    tracks.contains(track.as_str()),
                    "{id}: dialogue {} plays unknown music {track}",
                    dialogue.id
                );
            }
        }
        for entry in &self.lore {
            key_ok(&entry.title_key)?;
            key_ok(&entry.text_key)?;
        }
        for quest in self.quests.iter() {
            key_ok(&quest.title_key)?;
            if let Some(excerpt) = &quest.excerpt {
                key_ok(&excerpt.paraphrase_key)?;
                if let Some(akkadian) = &excerpt.akkadian_key {
                    key_ok(akkadian)?;
                }
            }
            ensure!(
                quest.stages.contains_key(&quest.start_stage),
                "{id}: quest {} has an unknown start stage",
                quest.id
            );
            for place in quest.start_place.iter().chain(quest.known_places.iter()) {
                ensure!(
                    !local(place) || places.contains(place.as_str()),
                    "{id}: quest {} starts at unknown place {place}",
                    quest.id
                );
            }
            ensure!(
                quest.read_all.len() <= 64
                    && quest.read_all.iter().collect::<HashSet<_>>().len() == quest.read_all.len(),
                "{id}: quest {} has invalid read_all places",
                quest.id
            );
            for place in &quest.read_all {
                ensure!(
                    !local(place) || places.contains(place.as_str()),
                    "{id}: quest {} reads unknown place {place}",
                    quest.id
                );
            }
            for stage in quest.stages.values() {
                key_ok(&stage.text_key)?;
                for place in stage.guide.iter() {
                    ensure!(
                        !local(place) || places.contains(place.as_str()),
                        "{id}: quest {} guides to unknown place {place}",
                        quest.id
                    );
                }
                if let Some(reach) = &stage.reach {
                    ensure!(
                        quest.stages.contains_key(&reach.goto),
                        "{id}: quest {} reaches unknown stage {}",
                        quest.id,
                        reach.goto
                    );
                    ensure!(
                        !local(&reach.place) || places.contains(reach.place.as_str()),
                        "{id}: quest {} reaches unknown place {}",
                        quest.id,
                        reach.place
                    );
                    ensure!(
                        reach.radius_m >= 5.0 && reach.radius_m <= 2000.0,
                        "{id}: quest {} has an invalid reach radius",
                        quest.id
                    );
                }
                if let Some(restart) = &stage.fail_restart {
                    ensure!(
                        quest.stages.contains_key(&restart.stage),
                        "{id}: quest {} fail_restart names unknown stage {}",
                        quest.id,
                        restart.stage
                    );
                    ensure!(
                        !local(&restart.place) || places.contains(restart.place.as_str()),
                        "{id}: quest {} fail_restart names unknown place {}",
                        quest.id,
                        restart.place
                    );
                }
            }
        }
        let stage_ok = |reference: &QuestStageRef| -> Result<()> {
            if local(&reference.quest) {
                let quest = quests
                    .get(reference.quest.as_str())
                    .ok_or_else(|| anyhow!("{id}: unknown quest {}", reference.quest))?;
                ensure!(
                    quest.stages.contains_key(&reference.stage),
                    "{id}: quest {} has no stage {}",
                    reference.quest,
                    reference.stage
                );
            }
            Ok(())
        };
        for npc in &self.npcs {
            if let Some(condition) = &npc.visible_if {
                check_condition(condition, &stage_ok)?;
            }
        }
        for dialogue in &self.dialogues {
            if dialogue.status.as_deref() == Some("draft") {
                ensure!(
                    allow_draft,
                    "{id}: dialogue {} is an unreviewed draft",
                    dialogue.id
                );
            }
            ensure!(
                dialogue.nodes.contains_key(&dialogue.start),
                "{id}: dialogue {} has an unknown start node",
                dialogue.id
            );
            ensure!(
                dialogue.nodes.len() <= 200,
                "{id}: dialogue {} has too many nodes",
                dialogue.id
            );
            let mut edges: HashMap<&str, Vec<&str>> = HashMap::new();
            for (name, node) in &dialogue.nodes {
                ensure!(is_id(name, 48), "{id}: invalid node id {name}");
                let shape = (
                    node.text_key.is_some(),
                    node.branch.is_some(),
                    node.choices.is_some(),
                );
                ensure!(
                    matches!(shape, (true, false, _) | (false, true, false)),
                    "{id}: node {}/{name} must hold either text (with optional choices) or a branch",
                    dialogue.id
                );
                if let Some(text) = &node.text_key {
                    key_ok(text)?;
                }
                let mut targets = Vec::new();
                if let Some(choices) = &node.choices {
                    ensure!(
                        !choices.is_empty() && choices.len() <= 8,
                        "{id}: node {name} needs 1-8 choices"
                    );
                    for choice in choices {
                        key_ok(&choice.text_key)?;
                        if let Some(condition) = &choice.condition {
                            check_condition(condition, &stage_ok)?;
                        }
                        check_effects(&choice.effects, &stage_ok)?;
                        targets.extend(choice.goto.as_deref());
                    }
                }
                check_effects(&node.effects, &stage_ok)?;
                if let Some(branch) = &node.branch {
                    ensure!(!branch.is_empty(), "{id}: node {name} has an empty branch");
                    ensure!(
                        branch.last().is_some_and(|entry| entry.condition.is_none()),
                        "{id}: the last branch entry of {name} needs no condition"
                    );
                    for entry in branch {
                        if let Some(condition) = &entry.condition {
                            check_condition(condition, &stage_ok)?;
                        }
                        targets.push(&entry.goto);
                    }
                }
                for target in &targets {
                    ensure!(
                        dialogue.nodes.contains_key(*target),
                        "{id}: node {name} jumps to unknown node {target}"
                    );
                }
                edges.insert(name, targets);
            }
            let mut reachable = HashSet::new();
            let mut todo = vec![dialogue.start.as_str()];
            while let Some(current) = todo.pop() {
                if reachable.insert(current) {
                    todo.extend(edges[current].iter().copied());
                }
            }
            for name in dialogue.nodes.keys() {
                ensure!(
                    reachable.contains(name.as_str()),
                    "{id}: node {}/{name} is unreachable",
                    dialogue.id
                );
            }
            // A chain of branch nodes must reach a node with text.
            for (name, node) in &dialogue.nodes {
                if node.branch.is_none() {
                    continue;
                }
                let mut seen = HashSet::new();
                let mut current = name.as_str();
                while let Some(branch) = dialogue.nodes[current].branch.as_ref() {
                    ensure!(
                        seen.insert(current),
                        "{id}: branch cycle at {}/{name}",
                        dialogue.id
                    );
                    current = &branch.last().expect("checked above").goto;
                }
            }
        }
        Ok(())
    }
}

fn unique<'a>(ids: impl Iterator<Item = &'a str>, what: &str) -> Result<HashSet<&'a str>> {
    let mut set = HashSet::new();
    for id in ids {
        ensure!(set.insert(id), "duplicate {what} id {id}");
    }
    Ok(set)
}

fn check_condition(
    condition: &Condition,
    stage_ok: &dyn Fn(&QuestStageRef) -> Result<()>,
) -> Result<()> {
    let set = [
        condition.all.is_some(),
        condition.any.is_some(),
        condition.not.is_some(),
        condition.flag.is_some(),
        condition.quest_stage.is_some(),
        condition.has_item.is_some(),
        condition.gold_at_least.is_some(),
        condition.visited.is_some(),
        condition.read_place.is_some(),
    ]
    .iter()
    .filter(|set| **set)
    .count();
    ensure!(set == 1, "a condition must have exactly one key");
    for child in condition
        .all
        .iter()
        .chain(condition.any.iter())
        .flatten()
        .chain(condition.not.as_deref())
    {
        check_condition(child, stage_ok)?;
    }
    if let Some(stage) = &condition.quest_stage {
        stage_ok(stage)?;
    }
    if let Some(item) = &condition.has_item {
        ensure!(
            (1..=1_000_000).contains(&item.quantity()),
            "invalid item quantity"
        );
    }
    if let Some(gold) = condition.gold_at_least {
        ensure!((0..=1_000_000_000).contains(&gold), "invalid gold amount");
    }
    if let Some(node) = &condition.visited {
        ensure!(
            !node.is_empty() && node.len() <= 64,
            "invalid `visited` node id"
        );
    }
    Ok(())
}

fn check_effects(
    effects: &[Effect],
    stage_ok: &dyn Fn(&QuestStageRef) -> Result<()>,
) -> Result<()> {
    for effect in effects {
        let set = [
            effect.give_item.is_some(),
            effect.take_item.is_some(),
            effect.gold.is_some(),
            effect.set_flag.is_some(),
            effect.set_stage.is_some(),
            effect.once.is_some(),
            effect.flourish.is_some(),
            effect.set_playable.is_some(),
            effect.teleport_place.is_some(),
            effect.reveal_places.is_some(),
            effect.sky_ship.is_some(),
        ]
        .iter()
        .filter(|set| **set)
        .count();
        ensure!(set == 1, "an effect must have exactly one key");
        for item in [&effect.give_item, &effect.take_item].into_iter().flatten() {
            ensure!(
                (1..=1_000_000).contains(&item.quantity()),
                "invalid item quantity"
            );
        }
        if let Some(gold) = effect.gold {
            ensure!(
                gold != 0 && gold.abs() <= 1_000_000_000,
                "invalid gold amount"
            );
        }
        if let Some(stage) = &effect.set_stage {
            stage_ok(stage)?;
        }
        if let Some(once) = &effect.once {
            ensure!(is_id(&once.key, 48), "invalid once key {}", once.key);
            ensure!(
                once.effects.iter().all(|inner| inner.once.is_none()),
                "once effects cannot nest"
            );
            check_effects(&once.effects, stage_ok)?;
        }
        if let Some(steps) = &effect.flourish {
            ensure!(
                (1..=8).contains(&steps.len()),
                "flourish must have 1..=8 steps"
            );
            for step in steps {
                ensure!(
                    matches!(step.actor.as_str(), "npc" | "player"),
                    "flourish actor must be npc or player"
                );
                ensure!(is_id(&step.clip, 32), "invalid flourish clip {}", step.clip);
            }
        }
        if let Some(playable) = &effect.set_playable {
            ensure!(
                crate::players::valid_character(&playable.character),
                "invalid playable character {}",
                playable.character
            );
            if let Some(model) = &playable.model {
                ensure!(
                    is_media_path(model)
                        && model.starts_with("media/models/")
                        && model.ends_with(".glb"),
                    "invalid playable model {model}"
                );
            }
            if let Some(npc) = &playable.hide_npc {
                ensure!(is_id(npc, 48), "invalid hide_npc {npc}");
            }
        }
        if let Some(place) = &effect.teleport_place {
            ensure!(
                is_id(place, 48) || place.contains(':'),
                "invalid teleport_place {place}"
            );
        }
        if let Some(ship) = &effect.sky_ship {
            ensure!(is_id(ship, 48), "invalid sky_ship {ship}");
        }
        if let Some(places) = &effect.reveal_places {
            ensure!(
                (1..=MAX_REVEALED_PLACES).contains(&places.len()),
                "reveal_places must name 1..={MAX_REVEALED_PLACES} places"
            );
            for place in places {
                ensure!(
                    is_id(place, 48) || place.contains(':'),
                    "invalid reveal_places entry {place}"
                );
            }
        }
    }
    Ok(())
}

pub fn parse_version(text: &str) -> Result<(u64, u64, u64)> {
    let parts: Vec<&str> = text.split('.').collect();
    if let [major, minor, patch] = parts[..] {
        if let (Ok(a), Ok(b), Ok(c)) = (major.parse(), minor.parse(), patch.parse()) {
            return Ok((a, b, c));
        }
    }
    bail!("invalid version {text}")
}

/// Orders disks by dependencies, then by id, and rejects missing dependencies,
/// conflicts, duplicates and incompatible versions.
pub fn order(disks: Vec<Disk>) -> Result<Vec<Disk>> {
    let mut by_id: BTreeMap<String, Disk> = BTreeMap::new();
    for disk in disks {
        let id = disk.manifest.id.clone();
        ensure!(
            by_id.insert(id.clone(), disk).is_none(),
            "datadisk {id} is selected twice"
        );
    }
    for disk in by_id.values() {
        let id = &disk.manifest.id;
        for requirement in &disk.manifest.requires {
            let other = by_id
                .get(&requirement.disk)
                .ok_or_else(|| anyhow!("datadisk {id} requires {}", requirement.disk))?;
            let have = parse_version(&other.manifest.version)?;
            let need = parse_version(&requirement.version)?;
            ensure!(
                have.0 == need.0 && have >= need,
                "datadisk {id} needs {} {} (same major)",
                requirement.disk,
                requirement.version
            );
        }
        for conflict in &disk.manifest.conflicts {
            ensure!(
                !by_id.contains_key(conflict),
                "datadisk {id} conflicts with {conflict}"
            );
        }
    }
    let mut ordered = Vec::new();
    let mut placed: BTreeSet<String> = BTreeSet::new();
    while ordered.len() < by_id.len() {
        let next = by_id
            .iter()
            .find(|(id, disk)| {
                !placed.contains(*id)
                    && disk
                        .manifest
                        .requires
                        .iter()
                        .all(|requirement| placed.contains(&requirement.disk))
            })
            .map(|(id, _)| id.clone())
            .ok_or_else(|| anyhow!("datadisk dependencies form a cycle"))?;
        placed.insert(next.clone());
        ordered.push(next);
    }
    Ok(ordered
        .into_iter()
        .map(|id| by_id.remove(&id).expect("listed above"))
        .collect())
}

#[cfg(test)]
mod placeable_media_tests {
    use super::placeable_models_for;

    #[test]
    fn gilgamesh_placeables_ship_the_snare_model() {
        let models = placeable_models_for("gilgamesh");
        assert!(
            models
                .iter()
                .any(|path| path == "media/models/snare_trap.glb"),
            "snare must be in the disk media map or the client draws nothing: {models:?}"
        );
    }
}
