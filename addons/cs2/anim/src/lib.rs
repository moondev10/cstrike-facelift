//! Counter-Strike 2's animation, read from the installed CS2 and played as CS2 plays it; nothing
//! here knows the game it moves in.
//!
//! - [`animgraph`]: CS2's animation graphs (`.vnmgraph`), played the way the Esoterica
//!   engine's graph runtime plays them: control parameters in, a pose and the clips' events
//!   out;
//! - [`rig`]: the skeletons a graph's pose moves (the first-person arms with a weapon's
//!   skeleton hanging from them), and a model's bones bound to a skeleton's;
//! - [`twist`]: `CTiltTwistConstraint` on a posed model.

pub mod animgraph;
pub mod rig;
pub mod twist;
