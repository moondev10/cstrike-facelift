//! What the launcher and the addons call the same; each addon's id, its crate's name.

/// CS2's look.
pub mod cs2 {
    pub const ID: &str = "cs2-plugin";
}

/// The texture upscaler (`texture-upscale`): where it keeps its files, for the launcher to put
/// them there, and what its cvars are called.
pub mod upscale {
    pub const ID: &str = "texture-upscale";
    /// The addon's directory beside the executable, and its models' in it.
    pub const DIR: &str = "upscale";
    pub const MODELS: &str = "models";
    /// ONNX Runtime and the DirectML it runs on, in [`DIR`].
    pub const RUNTIME: &str = "onnxruntime.dll";
    pub const DIRECTML: &str = "DirectML.dll";
    /// Of the upscalers tried on the game's textures, the one that makes up the least: the first
    /// UltraSharp drew carvings and letters into dust walls, the others grain or blur; its full
    /// version looks the same at six times the cost.
    pub const DEFAULT_MODEL: &str = "4x-UltraSharpV2_Lite.onnx";
    /// DeepBump's: the shapes it sees make stones stand out and letters stand up, where the
    /// brightness' slope roughens every speck.
    pub const DEFAULT_RELIEF: &str = "deepbump256.onnx";
    pub const CVAR: &str = "upscale";
    pub const MODEL_CVAR: &str = "upscale_model";
    pub const RELIEF_CVAR: &str = "upscale_relief";
    pub const RELIEF_SCALE_CVAR: &str = "upscale_relief_scale";
}
