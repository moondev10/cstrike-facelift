//! Steam Audio (`phonon.dll`, CS2's own copy), loaded at run time: the binaural effect CS2's
//! voice graph renders positioned sounds through (`MainHRTF`, a
//! `CVMixSteamAudioHRTFProcessorDesc`), with the default HRTF at CS2's defaults
//! (`snd_steamaudio_default_hrtf_volume_gain` 0 dB, `snd_steamaudio_normalize_default_hrtf_volume`
//! off) and bilinear interpolation (the processor's `m_paramInterpolation`, 1).
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Arc;

use libloading::Library;

/// `STEAMAUDIO_VERSION` 4.4.0, the layout of the structures below; CS2's library takes 4.0–4.9.
const VERSION: u32 = (4 << 16) | (4 << 8);
const STATUS_SUCCESS: i32 = 0;
const SIMD_LEVEL_AVX2: i32 = 3;
const HRTF_TYPE_DEFAULT: i32 = 0;
const HRTF_NORM_NONE: i32 = 0;
const HRTF_INTERPOLATION_BILINEAR: i32 = 1;

/// `IPLContextSettings`.
#[repr(C)]
struct ContextSettings {
    version: u32,
    log_callback: *const c_void,
    allocate_callback: *const c_void,
    free_callback: *const c_void,
    simd_level: i32,
    flags: u32,
}

/// `IPLAudioSettings`.
#[repr(C)]
struct AudioSettings {
    sampling_rate: i32,
    frame_size: i32,
}

/// `IPLHRTFSettings`.
#[repr(C)]
struct HrtfSettings {
    kind: i32,
    sofa_file_name: *const c_void,
    sofa_data: *const u8,
    sofa_data_size: i32,
    volume: f32,
    norm_type: i32,
}

/// `IPLBinauralEffectSettings`.
#[repr(C)]
struct BinauralSettings {
    hrtf: *mut c_void,
}

/// `IPLBinauralEffectParams`, with room for fields of later versions left zero.
#[repr(C)]
struct BinauralParams {
    direction: [f32; 3],
    interpolation: i32,
    spatial_blend: f32,
    hrtf: *mut c_void,
    peak_delays: *mut f32,
    reserved: [u64; 4],
}

/// `IPLAudioBuffer`.
#[repr(C)]
struct AudioBuffer {
    num_channels: i32,
    num_samples: i32,
    data: *mut *mut f32,
}

type CreateContextFn = unsafe extern "C" fn(*const ContextSettings, *mut *mut c_void) -> i32;
type ReleaseFn = unsafe extern "C" fn(*mut *mut c_void);
type CreateHrtfFn = unsafe extern "C" fn(*mut c_void, *const AudioSettings, *const HrtfSettings, *mut *mut c_void) -> i32;
type CreateBinauralFn = unsafe extern "C" fn(*mut c_void, *const AudioSettings, *const BinauralSettings, *mut *mut c_void) -> i32;
type ResetFn = unsafe extern "C" fn(*mut c_void);
type ApplyFn = unsafe extern "C" fn(*mut c_void, *const BinauralParams, *const AudioBuffer, *const AudioBuffer) -> i32;

/// Copies a function pointer out of the library.
///
/// SAFETY: `T` must be the exact C signature of the exported symbol, and the pointer must not
/// outlive `lib` (every copy lives in the same `SteamAudio` as the library).
unsafe fn symbol<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, String> {
    // SAFETY: forwarded from the caller.
    unsafe { lib.get::<T>(name) }.map(|s| *s).map_err(|e| format!("{}: {e}", String::from_utf8_lossy(&name[..name.len() - 1])))
}

/// A Steam Audio context with the default HRTF at one rate and frame size.
pub struct SteamAudio {
    context: *mut c_void,
    hrtf: *mut c_void,
    audio: AudioSettings,
    release_context: ReleaseFn,
    release_hrtf: ReleaseFn,
    create_binaural: CreateBinauralFn,
    release_binaural: ReleaseFn,
    reset_binaural: ResetFn,
    apply_binaural: ApplyFn,
    /// Keeps the function pointers above valid; dropped last.
    _lib: Library,
}

// SAFETY: the context and the HRTF are created once and only read afterwards; every effect
// made from them is driven by one thread at a time (the device's callback, which owns them).
unsafe impl Send for SteamAudio {}
// SAFETY: as above: nothing mutates the shared handles after `load`.
unsafe impl Sync for SteamAudio {}

impl SteamAudio {
    /// Loads the library at `path` and makes a context and the default HRTF for `rate` and
    /// blocks of `frame` samples.
    pub fn load(path: &Path, rate: u32, frame: usize) -> Result<Arc<Self>, String> {
        let audio = AudioSettings { sampling_rate: i32::try_from(rate).map_err(|e| e.to_string())?, frame_size: i32::try_from(frame).map_err(|e| e.to_string())? };
        // SAFETY: loading Steam Audio runs only its own initializers.
        let lib = unsafe { Library::new(path) }.map_err(|e| format!("{}: {e}", path.display()))?;
        // SAFETY: the signatures match phonon.h of Steam Audio 4.4, whose structures the
        // library validates (the version above).
        unsafe {
            let create_context: CreateContextFn = symbol(&lib, b"iplContextCreate\0")?;
            let release_context: ReleaseFn = symbol(&lib, b"iplContextRelease\0")?;
            let create_hrtf: CreateHrtfFn = symbol(&lib, b"iplHRTFCreate\0")?;
            let release_hrtf: ReleaseFn = symbol(&lib, b"iplHRTFRelease\0")?;
            let settings = ContextSettings { version: VERSION, log_callback: std::ptr::null(), allocate_callback: std::ptr::null(), free_callback: std::ptr::null(), simd_level: SIMD_LEVEL_AVX2, flags: 0 };
            let mut context = null_mut();
            let status = create_context(&settings, &mut context);
            if status != STATUS_SUCCESS || context.is_null() {
                return Err(format!("iplContextCreate: {status}"));
            }
            let hrtf_settings = HrtfSettings { kind: HRTF_TYPE_DEFAULT, sofa_file_name: std::ptr::null(), sofa_data: std::ptr::null(), sofa_data_size: 0, volume: 1.0, norm_type: HRTF_NORM_NONE };
            let mut hrtf = null_mut();
            let status = create_hrtf(context, &audio, &hrtf_settings, &mut hrtf);
            if status != STATUS_SUCCESS || hrtf.is_null() {
                release_context(&mut context);
                return Err(format!("iplHRTFCreate: {status}"));
            }
            Ok(Arc::new(Self {
                context,
                hrtf,
                audio,
                release_context,
                release_hrtf,
                create_binaural: symbol(&lib, b"iplBinauralEffectCreate\0")?,
                release_binaural: symbol(&lib, b"iplBinauralEffectRelease\0")?,
                reset_binaural: symbol(&lib, b"iplBinauralEffectReset\0")?,
                apply_binaural: symbol(&lib, b"iplBinauralEffectApply\0")?,
                _lib: lib,
            }))
        }
    }

    /// A binaural effect of its own, for one voice.
    pub fn binaural(self: &Arc<Self>) -> Result<Binaural, String> {
        let settings = BinauralSettings { hrtf: self.hrtf };
        let mut effect = null_mut();
        // SAFETY: the context, the HRTF and the settings are valid for the call.
        let status = unsafe { (self.create_binaural)(self.context, &self.audio, &settings, &mut effect) };
        if status != STATUS_SUCCESS || effect.is_null() {
            return Err(format!("iplBinauralEffectCreate: {status}"));
        }
        Ok(Binaural { effect, api: Arc::clone(self) })
    }

    /// The samples of a block.
    pub fn frame(&self) -> usize {
        usize::try_from(self.audio.frame_size).unwrap_or(0)
    }
}

impl Drop for SteamAudio {
    fn drop(&mut self) {
        // SAFETY: the handles came from this library and no effect outlives the `Arc` (each
        // holds one).
        unsafe {
            (self.release_hrtf)(&mut self.hrtf);
            (self.release_context)(&mut self.context);
        }
    }
}

/// One voice's binaural effect (`IPLBinauralEffect`), which keeps the HRTF's overlap from block
/// to block.
pub struct Binaural {
    effect: *mut c_void,
    api: Arc<SteamAudio>,
}

// SAFETY: an effect is used by one thread at a time (moved with the voice that owns it).
unsafe impl Send for Binaural {}

impl Binaural {
    /// Forgets the previous blocks (a new voice).
    pub fn reset(&mut self) {
        // SAFETY: the effect is alive.
        unsafe { (self.api.reset_binaural)(self.effect) }
    }

    /// Spatializes a block of mono `input` from `direction` (the listener's space: X right,
    /// Y up, Z behind; a unit vector) into `left` and `right`. Each slice is one block long.
    pub fn apply(&mut self, direction: [f32; 3], input: &mut [f32], (left, right): (&mut [f32], &mut [f32])) {
        let frame = self.api.frame();
        if input.len() < frame || left.len() < frame || right.len() < frame {
            return;
        }
        let params = BinauralParams { direction, interpolation: HRTF_INTERPOLATION_BILINEAR, spatial_blend: 1.0, hrtf: self.api.hrtf, peak_delays: null_mut(), reserved: [0; 4] };
        let mut ins = [input.as_mut_ptr()];
        let mut outs = [left.as_mut_ptr(), right.as_mut_ptr()];
        let n = self.api.audio.frame_size;
        let in_buf = AudioBuffer { num_channels: 1, num_samples: n, data: ins.as_mut_ptr() };
        let out_buf = AudioBuffer { num_channels: 2, num_samples: n, data: outs.as_mut_ptr() };
        // SAFETY: the buffers hold `frame_size` samples a channel (checked above) and outlive the
        // call; the effect and the HRTF are alive.
        unsafe {
            (self.api.apply_binaural)(self.effect, &params, &in_buf, &out_buf);
        }
    }
}

impl Drop for Binaural {
    fn drop(&mut self) {
        // SAFETY: the effect came from this context and is released once.
        unsafe { (self.api.release_binaural)(&mut self.effect) }
    }
}
