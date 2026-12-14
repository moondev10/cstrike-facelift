//! CS2's intro movie as the game starts at its main menu (`CSGOIntroMovie`: `intromovie.vxml`,
//! `intromovie.vcss`, `intromovie.ts`): the screen black, the movie 1920 × 1080 of the layout's
//! units in its middle, its sound event `UIPanorama.IntroLogo` started with it; Enter, Space or
//! Escape ends it, as its end does, and the menu under it shows. The movie is the script's
//! `intro.webm` (VP9, 3840 × 2160), its frames at half that size on a screen no taller; where
//! it cannot be played, the install's `intro720p.webm` (VP8). `-novid` leaves it out, as in
//! CS2. Its frames are decoded on a thread of their own, a few ahead.

use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::Instant;

use cs2_assets::video::{Picture, Player};
use gs_draw::{Image, Screen};
use gs_render::Renderer;

/// The movie `intromovie.ts` sets, and the smaller one beside it.
const MOVIES: [&str; 2] = ["panorama/videos/intro.webm", "panorama/videos/intro720p.webm"];
/// The sound event `intromovie.ts` starts with the movie.
pub(crate) const SOUND: &str = "UIPanorama.IntroLogo";
/// The movie's box in the layout's units (`#IntroMoviePlayer`), which are 1080 to the screen's
/// height.
const BOX: (f32, f32) = (1920.0, 1080.0);
/// Frames decoded ahead of the one shown.
const AHEAD: usize = 4;

pub(crate) struct Intro {
    frames: Receiver<(f32, Picture)>,
    /// When its first frame showed, and the movie's rate.
    started: Option<(Instant, f32)>,
    /// Frames taken off the decoder so far.
    taken: usize,
    /// The frame showing: its texture, its place among the overlay's images and its size.
    showing: Option<(wgpu::Texture, u32, (u32, u32))>,
    over: bool,
}

impl Intro {
    /// The movie for a screen `height` pixels tall, its decoding started; `None` with `-novid`,
    /// or when the game's install has no movie.
    pub(crate) fn start(height: u32) -> Option<Intro> {
        if std::env::args().any(|a| a.eq_ignore_ascii_case("-novid")) {
            return None;
        }
        let files: Vec<_> = MOVIES.iter().filter_map(|m| cs2_assets::install::content_file(m)).collect();
        if files.is_empty() {
            return None;
        }
        let (send, frames) = sync_channel(AHEAD);
        let decode = move || {
            // The first of them that opens.
            let opened = files.iter().find_map(|file| std::fs::read(file).map_err(|e| e.to_string()).and_then(Player::open).map_err(|e| log::warn!("CS2 intro movie {}: {e}", file.display())).ok());
            let Some(mut player) = opened else { return };
            player.fit(height);
            loop {
                match player.picture() {
                    Ok(Some(picture)) => {
                        // The menu took the movie off: nothing more to decode.
                        if send.send((player.fps, picture)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => return,
                    Err(e) => return log::warn!("CS2 intro movie: {e}"),
                }
            }
        };
        std::thread::Builder::new().name("cs2 intro movie".to_owned()).spawn(decode).map_err(|e| log::warn!("CS2 intro movie: {e}")).ok()?;
        Some(Intro { frames, started: None, taken: 0, showing: None, over: false })
    }

    /// It still plays.
    pub(crate) fn playing(&self) -> bool {
        !self.over
    }

    /// Ended by a key (`SkipIntroMovie`).
    pub(crate) fn skip(&mut self) {
        self.over = true;
    }

    /// The frame due now over the screen; whether this is its first (its sound starts then).
    pub(crate) fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, renderer: &mut Renderer, screen: &mut Screen) -> bool {
        if self.over {
            return false;
        }
        // The frame due by the clock: those before it are passed over.
        let due = self.started.map_or(0, |(at, fps)| (at.elapsed().as_secs_f32() * fps) as usize);
        let mut newest = None;
        while self.taken <= due {
            match self.frames.try_recv() {
                Ok(frame) => {
                    self.taken += 1;
                    newest = Some(frame);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The last frame stays for its time, then the movie is over.
                    self.over = self.taken <= due;
                    break;
                }
            }
        }
        let first = newest.is_some() && self.started.is_none();
        if let Some((fps, picture)) = newest {
            self.started.get_or_insert((Instant::now(), fps.max(1.0)));
            self.show(device, queue, renderer, &picture);
        }
        let info = screen.screen_info();
        let (w, h) = (info.width as i32, info.height as i32);
        screen.fill_rgba_blend(0, 0, w, h, 0, 0, 0, 255);
        if let Some((_, slot, size)) = &self.showing {
            let scale = h as f32 / BOX.1;
            let (bw, bh) = ((BOX.0 * scale).round() as i32, (BOX.1 * scale).round() as i32);
            screen.draw_image(Image { texture: *slot, width: size.0, height: size.1 }, (w - bw) / 2, (h - bh) / 2, bw, bh, [255; 4]);
        }
        first
    }

    /// `picture` into the texture shown (made at the first, or for another size).
    fn show(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, renderer: &mut Renderer, picture: &Picture) {
        let size = (picture.width, picture.height);
        let extent = wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 };
        if self.showing.as_ref().is_none_or(|(_, _, s)| *s != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("cs2 intro movie"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let slot = renderer.replace_overlay_view(self.showing.as_ref().map_or(u32::MAX, |(_, slot, _)| *slot), &texture.create_view(&Default::default()));
            self.showing = Some((texture, slot, size));
        }
        if let Some((texture, ..)) = &self.showing {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &picture.rgba,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * size.0), rows_per_image: Some(size.1) },
                extent,
            );
        }
    }
}
