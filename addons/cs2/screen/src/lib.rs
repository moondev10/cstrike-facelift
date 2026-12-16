//! A Panorama document's elements on the screen: what its drawing thread builds (each element's
//! display lists and the texture changes they need) drawn on the GPU (`cs2_panorama::gpu`) into
//! canvases the overlay draws in linear light as Panorama blends — the blurred world under each
//! element, then what blends, then what adds.

use cs2_panorama::Drawn;
use cs2_panorama::gpu::Target;
use gs_draw::{Image, Screen};
use gs_render::Renderer;

pub struct Frames {
    device: wgpu::Device,
    queue: wgpu::Queue,
    gpu: cs2_panorama::gpu::Renderer,
    /// Per element: the overlay slots of its normal, additive and blur-mask canvases, with the
    /// canvas each shows.
    slots: Vec<[Option<(u32, u64)>; 3]>,
    /// The elements in the order they paint ([`Drawn::order`]).
    order: Vec<usize>,
}

impl Frames {
    /// `elements` elements drawn with `device`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, elements: usize) -> Frames {
        let mut gpu = cs2_panorama::gpu::Renderer::new(device, queue);
        // A particle panel's first particles a moment later, not a frame held for its pipeline.
        gpu.build_off_frame();
        Frames { device: device.clone(), queue: queue.clone(), gpu, slots: vec![[None; 3]; elements], order: (0..elements).collect() }
    }

    /// Draws `drawn`'s canvases (after its texture changes) and puts them at the elements'
    /// overlay slots.
    pub fn receive(&mut self, renderer: &mut Renderer, drawn: Drawn) {
        if !drawn.order.is_empty() {
            self.order = drawn.order;
        }
        self.gpu.update(&self.device, &self.queue, drawn.reset, &drawn.textures, drawn.canvases);
        for (k, slots) in self.slots.iter_mut().enumerate() {
            let Some(e) = self.gpu.element(k) else { continue };
            for (slot, target) in slots.iter_mut().zip([&e.normal, &e.additive, &e.blur]) {
                let Some(t) = target else { continue };
                if slot.is_none_or(|(_, generation)| generation != t.generation) {
                    let at = renderer.replace_overlay_view(slot.map_or(u32::MAX, |(s, _)| s), &t.view);
                    *slot = Some((at, t.generation));
                }
            }
        }
    }

    /// The elements in `order` as last drawn: the blurred world under each, then what blends,
    /// then what adds.
    pub fn draw(&self, screen: &mut Screen, order: impl Iterator<Item = usize>) {
        for k in order {
            let (Some(e), Some(slots)) = (self.gpu.element(k), self.slots.get(k)) else { continue };
            let image = |n: usize, t: &Option<Target>| match (t, slots[n]) {
                (Some(t), Some((slot, generation))) if generation == t.generation => Some(Image { texture: slot, width: t.width, height: t.height }),
                _ => None,
            };
            if let Some(mask) = image(2, &e.blur) {
                screen.draw_blurred_world(mask, e.x, e.y, mask.width as i32, mask.height as i32);
            }
            if let Some(normal) = image(0, &e.normal) {
                screen.draw_linear(normal, (e.x, e.y), false);
            }
            if let Some(additive) = image(1, &e.additive) {
                screen.draw_linear(additive, (e.x, e.y), true);
            }
        }
    }

    /// Element `k`'s box on the screen (`x y w h`, pixels) as last drawn, its particle scenes
    /// (drawing only while an effect plays) left out; `None` showing nothing else.
    pub fn bounds(&self, k: usize) -> Option<[i32; 4]> {
        let e = self.gpu.element(k)?;
        [&e.normal, &e.additive, &e.blur].into_iter().flatten().next()?;
        e.solid
    }

    /// How many elements the document has.
    pub fn elements(&self) -> usize {
        self.slots.len()
    }

    /// The elements in the order they paint.
    pub fn order(&self) -> &[usize] {
        &self.order
    }
}
