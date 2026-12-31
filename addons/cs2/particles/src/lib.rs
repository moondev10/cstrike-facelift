//! Counter-Strike 2's particle systems (`.vpcf`), read from the installed CS2 and run as CS2
//! runs them: a system and its children on their control points ([`system`]: emitters,
//! initializers, operators, forces, constraints, the renderers' inputs), their sprites, trails
//! and ropes drawn by CS2's own `spritecard` shaders ([`cards`]) from textures on the GPU
//! ([`textures`]). Two things run them: a UI panel's scene (`cs2-panorama`'s
//! `ParticleScenePanel`, through [`system::Scene`]), and the game's world ([`world`]: effects
//! on control points the game places, drawn into its frame, with the models and projected
//! materials some throw for the game to draw).

pub mod cards;
pub mod system;
pub mod textures;
pub mod threads;
pub mod world;
