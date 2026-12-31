//! What a player's step throws up where the surface has something to: CS2's footstep systems, on
//! the ground under the player or on the water they are in. [INFERENCE: which of them on which
//! ground, and where: nothing in the installed CS2 names them any more.] CS2 has none for snow:
//! the pale puff of its grass one stands in.

use cs2_level::Scene;
use glam::Vec3;

const DIRT: &str = "particles/footstep_fx/footstep_dirt.vpcf";
const WET: &str = "particles/footstep_fx/footstep_wet.vpcf";
const PUDDLE: &str = "particles/footstep_fx/footstep_puddle.vpcf";
const SNOW: &str = "particles/footstep_fx/footstep_grass.vpcf";
/// Every system a step may start.
pub(crate) const SYSTEMS: [&str; 4] = [DIRT, WET, PUDDLE, SNOW];

/// A standing player's feet under their origin, and how far under it the ground is looked for
/// (off a step's edge).
const FEET: f32 = 36.0;
const REACH: f32 = 54.0;
/// The knees of a standing player under their origin (`PM_UpdateStepSound`: where water makes
/// it wading).
const KNEES: f32 = 21.6;
/// Water this far over the knees or the feet is swum in, not stepped.
const DEEP: f32 = 72.0;

/// The system of a step on CS2 surface `surface`, as the sounds name it (`Water` feet in it,
/// `wade` knees in it).
pub(crate) fn system(surface: &str) -> Option<&'static str> {
    match surface {
        "Dirt" => Some(DIRT),
        "Snow" => Some(SNOW),
        "Water" => Some(WET),
        "wade" => Some(PUDDLE),
        _ => None,
    }
}

/// Where the step of a player at `origin` throws it up: on the water their feet are in, else on
/// the ground under them in `world`; and the normal there. `None` deep in water.
pub(crate) fn place(origin: Vec3, world: &Scene) -> Option<(Vec3, Vec3)> {
    let feet = origin - Vec3::Z * FEET;
    // The knees first: under a ducked player's feet is no water but ground.
    let water = [KNEES, FEET - 1.0].into_iter().map(|down| origin - Vec3::Z * down).find_map(|p| Some((p, world.solids().water_over(p.to_array(), DEEP)?)));
    if let Some((p, over)) = water {
        return (over < DEEP).then_some((p + Vec3::Z * over, Vec3::Z));
    }
    let down = Vec3::Z * REACH;
    Some(world.hit(origin.to_array(), (origin - down).to_array()).map_or((feet, Vec3::Z), |(f, normal)| (origin - down * f, Vec3::from(normal))))
}
