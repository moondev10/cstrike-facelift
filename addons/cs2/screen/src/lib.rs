//! A Panorama document's elements on the screen: what its drawing thread builds (each element's
//! display lists and the texture changes they need) drawn on the GPU (`cs2_panorama::gpu`) into
//! canvases the overlay draws in linear light as Panorama blends — the blurred world under each
//! element, then what blends, then what adds.

use cs2_panorama::Drawn;
use cs2_panorama::gpu::{Element, Painted, Target};
use gs_draw::{Image, Screen};
use gs_render::Renderer;

/// A document whose elements are drawn on the GPU as they come, by the thread that shows them.
pub struct Frames {
    device: wgpu::Device,
    queue: wgpu::Queue,
    gpu: cs2_panorama::gpu::Renderer,
    shown: Shown,
}

impl Frames {
    /// `elements` elements drawn with `device`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, elements: usize) -> Frames {
        let mut gpu = cs2_panorama::gpu::Renderer::new(device, queue);
        // A particle panel's first particles a moment later, not a frame held for its pipeline.
        gpu.build_off_frame();
        Frames { device: device.clone(), queue: queue.clone(), gpu, shown: Shown::new(elements) }
    }

    /// Draws `drawn`'s canvases (after its texture changes) and puts them at the elements'
    /// overlay slots.
    pub fn receive(&mut self, renderer: &mut Renderer, mut drawn: Drawn) {
        let painted = self.gpu.paint(&self.device, &self.queue, &mut drawn);
        self.shown.receive(renderer, painted);
    }

    /// Lets go what only drawing the canvases takes once they have not been drawn for a while:
    /// for every frame, whether the elements show or not.
    pub fn trim(&mut self) {
        self.gpu.trim();
    }

    /// [`Shown::draw`].
    pub fn draw(&self, screen: &mut Screen, order: impl Iterator<Item = usize>) {
        self.shown.draw(screen, order);
    }

    /// How many elements the document has.
    pub fn elements(&self) -> usize {
        self.shown.slots.len()
    }
}

/// A document's elements as last drawn, in the overlay.
pub struct Shown {
    elements: Vec<Element>,
    /// Per element: the overlay slots of its normal, additive and blur-mask canvases, with the
    /// canvas each shows.
    slots: Vec<[Option<(u32, u64)>; 3]>,
    /// The elements in the order they paint ([`Drawn::order`]).
    order: Vec<usize>,
}

impl Shown {
    pub fn new(elements: usize) -> Shown {
        Shown { elements: vec![Element::default(); elements], slots: vec![[None; 3]; elements], order: (0..elements).collect() }
    }

    /// `painted`'s elements at their overlay slots.
    pub fn receive(&mut self, renderer: &mut Renderer, painted: Painted) {
        if !painted.order.is_empty() {
            self.order = painted.order;
        }
        if painted.reset {
            self.elements.fill(Element::default());
        }
        for (k, element) in painted.elements {
            if let Some(e) = self.elements.get_mut(k) {
                *e = element;
            }
        }
        for (e, slots) in self.elements.iter().zip(&mut self.slots) {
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
            let (Some(e), Some(slots)) = (self.elements.get(k), self.slots.get(k)) else { continue };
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
        let e = self.elements.get(k)?;
        [&e.normal, &e.additive, &e.blur].into_iter().flatten().next()?;
        e.solid
    }

    /// The elements in the order they paint.
    pub fn order(&self) -> &[usize] {
        &self.order
    }
}
