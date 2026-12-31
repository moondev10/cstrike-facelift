//! CS2's auto exposure. On the GPU (client.dll's `CHistogramRenderer`, `histogram_cs`): the
//! frame's luminance histogram (256 bins of log2 luminance over [−8, 5], counted by the resolve,
//! `post.wgsl`'s `cs_resolve`) and its mean back to an average luminance, read back a frame or
//! more later. On the CPU (scenesystem.dll's `CTonemapSystem`, `sub_18018D440`): the target scale
//! 0.18 over it, the last ten targets weighted, held in the volume's limits, by its
//! compensation, and the scale walked toward it in stops per second. Another scene (other
//! settings: the main menu's after a level or an inspected item's) starts it over, as a new view
//! starts CS2's, and the one before it goes on where it was left; a read back that never lands
//! (its frame dropped) is given up after a while.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::shadows::AutoExposure;

/// The histogram's log2 luminance range (`CHistogramRenderer`'s constants: −8, 13).
pub const MIN_LOG: f32 = -8.0;
pub const RANGE: f32 = 13.0;
/// The luminance the scale brings the average to (`0.18 / average`).
const KEY: f32 = 0.18;
/// How many targets are weighted.
const HISTORY: usize = 10;
/// A read back not landed after this long is given up (a new buffer reads the next).
const STALLED: Duration = Duration::from_secs(1);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    size: [u32; 2],
    min_log: f32,
    range: f32,
}

/// The tonemap system's state: the targets so far, the target and the scale.
#[derive(Debug)]
struct Tonemap {
    history: Vec<f32>,
    target: f32,
    scale: Option<f32>,
    last: Option<Instant>,
    /// The settings it adapts by: another scene's start it over.
    auto: Option<AutoExposure>,
}

impl Tonemap {
    fn new(auto: Option<AutoExposure>) -> Tonemap {
        Tonemap { history: Vec::new(), target: 1.0, scale: None, last: None, auto }
    }

    /// The state of the scene shown under `auto`: this one goes on, or it is put by in `left`
    /// for the one left there, when that is the scene's, or a new one (a level's scale is there
    /// again after an item was inspected, held or not).
    fn start(&mut self, auto: AutoExposure, left: &mut Option<Tonemap>) {
        if self.auto != Some(auto) {
            let back = left.take().filter(|t| t.auto == Some(auto));
            let next = back.map_or_else(|| Tonemap::new(Some(auto)), |t| Tonemap { last: None, ..t });
            *left = Some(std::mem::replace(self, next));
        }
    }

    /// `CTonemapSystem`'s update with the frame's average luminance `average`, `dt` seconds on.
    fn update(&mut self, average: f32, auto: AutoExposure, dt: f32) -> f32 {
        // Its first scale: halfway between the limits (`sub_18018D400`).
        let mut scale = self.scale.unwrap_or((auto.min + auto.max) * 0.5);
        let goal = KEY / average;
        if goal.is_finite() {
            if self.history.len() == HISTORY {
                self.history.remove(0);
            }
            self.history.push(goal);
            let held = |v: f32| if auto.min <= v { auto.max.min(v) } else { auto.min };
            let target = if self.history.len() == HISTORY {
                // Weighted |5 − i| × 0.2 (i from the oldest).
                let (sum, weights) = self.history.iter().enumerate().fold((0.0, 0.0), |(s, w), (i, t)| {
                    let k = (5 - i as i32).unsigned_abs() as f32 * 0.2;
                    (s + k * t, w + k)
                });
                held(sum / weights)
            } else {
                held(goal)
            };
            if target.is_finite() {
                self.target = target;
            }
        }
        if auto.compensation > 0.0 {
            self.target *= auto.compensation;
        }
        let target = self.target;
        if auto.up == 0.0 {
            scale = target;
        } else {
            let mut speed = if scale > target { auto.down } else { auto.up };
            let gap = (target.log2() - scale.log2()).abs();
            if auto.smoothing > gap {
                speed = speed.min(gap * 0.5);
            }
            if scale > target {
                speed = -speed;
            }
            let next = (scale.log2() + speed * dt.max(0.0)).exp2();
            scale = if speed >= 0.0 { next.min(target) } else { next.max(target) };
            if !scale.is_finite() {
                scale = target;
            }
        }
        self.scale = Some(scale);
        scale
    }
}

/// The frame's histogram and its read back average, and the scale they drive.
#[derive(Debug)]
pub struct Exposure {
    device: wgpu::Device,
    layout: wgpu::BindGroupLayout,
    average: wgpu::ComputePipeline,
    /// The average's constants by frame size.
    params: Mutex<Option<((u32, u32), wgpu::Buffer)>>,
    bins: wgpu::Buffer,
    result: wgpu::Buffer,
    readback: Mutex<Readback>,
    /// The read back that ended: its generation + 1 shifted up a bit, the bit set when it was
    /// mapped (0: none).
    landed: Arc<AtomicU64>,
    /// The state of the scene shown, and of the one shown before it.
    tonemap: Mutex<(Tonemap, Option<Tonemap>)>,
}

/// The buffer the average is read back into, its generation, and since when a read back into
/// it is in flight.
#[derive(Debug)]
struct Readback {
    buffer: wgpu::Buffer,
    generation: u64,
    since: Option<Instant>,
}

impl Exposure {
    pub fn new(device: &wgpu::Device) -> Exposure {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 exposure"), source: wgpu::ShaderSource::Wgsl(shader!("exposure.wgsl").into()) });
        let compute = wgpu::ShaderStages::COMPUTE;
        let storage = |binding| wgpu::BindGroupLayoutEntry { binding, visibility: compute, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 exposure"),
            entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: compute, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }, storage(1), storage(2)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 exposure"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let average = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("cs2 exposure"), layout: Some(&pipeline_layout), module: &shader, entry_point: Some("cs_average"), compilation_options: Default::default(), cache: None });
        let buffer = |label: &str, size: u64, usage: wgpu::BufferUsages| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false });
        Exposure {
            device: device.clone(),
            average,
            layout,
            params: Mutex::new(None),
            bins: buffer("cs2 exposure bins", 256 * 4, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST),
            result: buffer("cs2 exposure average", 4, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC),
            readback: Mutex::new(Readback { buffer: readback_buffer(device), generation: 0, since: None }),
            landed: Arc::new(AtomicU64::new(0)),
            tonemap: Mutex::new((Tonemap::new(None), None)),
        }
    }

    /// The 256 bins the resolve counts the frame's luminances into.
    pub fn bins(&self) -> &wgpu::Buffer {
        &self.bins
    }

    /// Takes in the average a past frame read back, if it has landed, and returns the scale
    /// under `auto` (before the first, halfway between its limits: `sub_18018D400`), as it was
    /// while it is `held`.
    pub fn scale(&self, auto: AutoExposure, held: bool) -> f32 {
        let mut tonemaps = self.tonemap.lock().unwrap_or_else(PoisonError::into_inner);
        let (tonemap, left) = &mut *tonemaps;
        tonemap.start(auto, left);
        let mut readback = self.readback.lock().unwrap_or_else(PoisonError::into_inner);
        let landed = self.landed.load(Ordering::Acquire);
        // This buffer's read back ended (a given up one's is let be).
        if landed != 0 && (landed >> 1) == readback.generation + 1 {
            self.landed.store(0, Ordering::Release);
            readback.since = None;
            let average = (landed & 1 != 0)
                .then(|| {
                    let average = readback.buffer.slice(..).get_mapped_range().ok().and_then(|view| view.get(..4).and_then(|b| b.try_into().ok()).map(f32::from_le_bytes));
                    readback.buffer.unmap();
                    average
                })
                .flatten();
            if let Some(average) = average {
                let now = Instant::now();
                let dt = tonemap.last.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
                tonemap.last = Some(now);
                if !held {
                    let scale = tonemap.update(average, auto, dt);
                    log::trace!("CS2 exposure: average luminance {average}, target {}, scale {scale}", tonemap.target);
                }
            }
        }
        tonemap.scale.unwrap_or((auto.min + auto.max) * 0.5)
    }

    /// Clears the bins before the resolve counts this frame's.
    pub fn clear(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.clear_buffer(&self.bins, 0, None);
    }

    /// Records the average of the bins the resolve counted (a frame of `size`) and its read
    /// back, when none is in flight.
    pub fn average(&self, encoder: &mut wgpu::CommandEncoder, size: (u32, u32)) {
        let mut readback = self.readback.lock().unwrap_or_else(PoisonError::into_inner);
        match readback.since {
            Some(since) if since.elapsed() < STALLED => return,
            // Never landed (its frame was not submitted): read into a new buffer.
            Some(_) => {
                readback.buffer = readback_buffer(&self.device);
                readback.generation += 1;
            }
            None => {}
        }
        let mut params = self.params.lock().unwrap_or_else(PoisonError::into_inner);
        if params.as_ref().is_none_or(|(s, _)| *s != size) {
            use wgpu::util::DeviceExt;
            let p = Params { size: [size.0, size.1], min_log: MIN_LOG, range: RANGE };
            *params = Some((size, self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 exposure params"), contents: bytemuck::bytes_of(&p), usage: wgpu::BufferUsages::UNIFORM })));
        }
        let Some((_, params)) = params.as_ref() else { return };
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 exposure"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.bins.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.result.as_entire_binding() },
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("cs2 exposure average"), timestamp_writes: None });
            pass.set_bind_group(0, &group, &[]);
            pass.set_pipeline(&self.average);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.result, 0, &readback.buffer, 0, 4);
        readback.since = Some(Instant::now());
        let (landed, tag) = (Arc::clone(&self.landed), (readback.generation + 1) << 1);
        encoder.map_buffer_on_submit(&readback.buffer, wgpu::MapMode::Read, .., move |r| landed.store(tag | u64::from(r.is_ok()), Ordering::Release));
    }
}

/// A buffer the average is read back into.
fn readback_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 exposure readback"), size: 4, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_scene_starts_the_scale_over_and_the_same_keeps_it() {
        let dark = AutoExposure { min: 0.5, max: 8.0, compensation: -1.0, up: 0.0, down: 0.0, smoothing: 0.0 };
        let (mut t, mut left) = (Tonemap::new(None), None);
        t.start(dark, &mut left);
        assert_eq!(t.update(0.01, dark, 0.1), 8.0, "a dark frame: up to the limit at once");
        t.start(dark, &mut left);
        assert_eq!(t.scale, Some(8.0), "the same scene goes on");
        t.start(AutoExposure { min: 1.0, max: 2.0, ..dark }, &mut left);
        assert_eq!((t.scale, t.history.len()), (None, 0), "another starts over (halfway between its limits)");
        t.start(dark, &mut left);
        assert_eq!((t.scale, t.history.len()), (Some(8.0), 1), "and the first goes on where it was left");
    }
}
