//! What a bullet throws up where it hits, in place of the engine's sparks and wall puffs:
//! CS2's system for the surface (client.dll's `Impact` effect, `sub_180B8EB70`), its control
//! points about the hit. The system is the surface's full one always: the `effect_simplified`
//! beside it takes a flag nothing in client.dll passes; under load each system's own fallback
//! stands in (`Flashes::strike`).

use cs_plugin::Strike;
use glam::Vec3;

use crate::blood::vectors;
use crate::flashes::Placed;

const CONCRETE: &str = "particles/impact_fx/impact_concrete.vpcf";
const METAL: &str = "particles/impact_fx/impact_metal.vpcf";
const GRATE: &str = "particles/impact_fx/impact_metal_grate.vpcf";
const VENT: &str = "particles/impact_fx/impact_metal_vent.vpcf";
const DIRT: &str = "particles/impact_fx/impact_dirt.vpcf";
const TILE: &str = "particles/impact_fx/impact_tile.vpcf";
const WOOD: &str = "particles/impact_fx/impact_wood.vpcf";
const COMPUTER: &str = "particles/impact_fx/impact_computer.vpcf";
const GLASS: &str = "particles/impact_fx/impact_glass.vpcf";
const SNOW: &str = "particles/impact_fx/impact_snow.vpcf";
const WET: &str = "particles/impact_fx/impact_concrete_wet.vpcf";
/// Every system an impact may start.
pub const SYSTEMS: [&str; 11] = [CONCRETE, METAL, GRATE, VENT, DIRT, TILE, WOOD, COMPUTER, GLASS, SNOW, WET];

/// How far from the eye they are drawn (their `m_flMaxDrawDistance`; dirt's has none).
pub const REACH: f32 = 3000.0;

/// The system of an impact on a surface of 1.6 texture type `t`: the `effect` of the CS2 surface
/// property it is (`scripts/surfaceproperties_impact_effects.txt`), concrete's for the rest as
/// there (`default`).
pub(crate) fn system(t: u8) -> &'static str {
    match t {
        b'M' => METAL,
        b'G' => GRATE,
        b'V' => VENT,
        b'D' => DIRT,
        b'T' => TILE,
        b'W' => WOOD,
        b'P' => COMPUTER,
        b'Y' => GLASS,
        b'N' => SNOW,
        b'S' => WET,
        _ => CONCRETE,
    }
}

/// An impact's control points (`sub_180B8EB70`, `r_impacts_alt_orientation` on as by default):
/// 0, 1 and 2 at the hit, the up axis of each along the surface's normal, the way the bullet
/// would glance off and the way it came (the other two as `sub_180B83D30` lays them: across it,
/// a mirrored set); 3 and 4 (1, 1, 1); 5 where the shooter is, by whose distance the dust is the
/// thick one of a near hit or the thin one of a far, a bullet's coming out of a wall too.
pub(crate) fn control_points(s: &Strike) -> [Placed; 6] {
    let (at, normal, from) = (Vec3::from(s.origin), Vec3::from(s.normal), Vec3::from(s.from));
    let way = (at - from).normalize_or(-normal);
    let up = |v: Vec3| {
        let (right, over) = vectors(v);
        [over.to_array(), (-right).to_array(), v.to_array()]
    };
    let still = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    [
        (0, s.origin, up(normal)),
        (1, s.origin, up(way - normal * 2.0 * way.dot(normal))),
        (2, s.origin, up(-way)),
        (3, [1.0; 3], still),
        (4, [1.0; 3], still),
        (5, s.fired, still),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bullet_s_sparks_glance_off_the_surface_it_hit() {
        // Down onto a floor at 45 degrees along X: the sparks' axis goes on along X, up.
        let s = Strike { origin: [100.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], from: [0.0, 0.0, 100.0], fired: [0.0, 0.0, 100.0], texture_type: b'M' };
        let points = control_points(&s);
        let half = 0.5f32.sqrt();
        let near = |a: [f32; 3], b: [f32; 3]| Vec3::from(a).distance(Vec3::from(b)) < 1e-5;
        let up = |cp: usize| points[cp].2[2];
        assert!(near(up(0), [0.0, 0.0, 1.0]) && near(up(1), [half, 0.0, half]) && near(up(2), [-half, 0.0, half]), "{points:?}");
        // Nor do its chips lean: the other two axes lie in the surface, on a floor and a wall.
        for (_, _, [f, l, u]) in &points[..3] {
            assert!(Vec3::from(*f).dot(Vec3::from(*u)).abs() < 1e-5 && Vec3::from(*l).dot(Vec3::from(*u)).abs() < 1e-5, "{f:?} {l:?} {u:?}");
        }
    }
}
