//! The world's wind as CS2 runs a map's `env_wind`: client.dll's `C_EnvWind` steps its shared
//! wind (`CEnvWindShared`, `sub_180B8D460` starts it, `sub_180B94800` steps it) every frame and
//! hands it to worldrenderer (`CWorldRendererMgr` slot 49, `sub_1800284F0`), which turns the
//! world's wind towards it (slot 42, `sub_18002A960`) for the views (slot 51,
//! `sub_180028660`).

use glam::Vec3;

/// An `env_wind`'s keys: the calm and gust speeds (`minwind`/`maxwind`, `mingust`/`maxgust`),
/// the calm's length (`mingustdelay` + up to `maxgustdelay` seconds), the gust's
/// (`gustduration`), how far a gust turns (`gustdirchange` degrees either way), and where it
/// blows (its yaw).
#[derive(Debug, Clone, Copy)]
pub struct EnvWind {
    pub wind: (i32, i32),
    pub gust: (i32, i32),
    pub min_gust_delay: f32,
    pub max_gust_delay: f32,
    pub gust_duration: f32,
    pub gust_dir_change: i32,
    pub yaw: f32,
}

/// worldrenderer's frame of the world wind's turn [INFERENCE: its per-frame step runs at a
/// 64 Hz frame when the wind is caught up to a later time at once].
const FRAME: f32 = 1.0 / 64.0;

/// An `env_wind` as the client runs it from its spawn, and the world's wind it leads.
#[derive(Debug, Clone)]
pub struct Wind {
    env: EnvWind,
    stream: UniformStream,
    yaw: f32,
    speed: f32,
    sim: f32,
    switch: f32,
    target_speed: f32,
    target_yaw: f32,
    gusting: bool,
    /// The wind's velocity (speed towards the yaw), as last stepped.
    vector: Vec3,
    /// The world's wind: towards (unit), strength, and the time it was last stepped to.
    towards: Vec3,
    strength: f32,
    time: f32,
}

impl Wind {
    /// `env` spawned at time 0 (`sub_180B8D460`: its random stream seeded 0 — `sub_180B12DB0`'s
    /// call — at its yaw, still, a gust just over).
    pub fn new(env: EnvWind) -> Self {
        Self {
            env,
            stream: UniformStream::new(0),
            yaw: env.yaw,
            speed: 0.0,
            sim: 0.0,
            switch: 0.0,
            target_speed: 0.0,
            target_yaw: env.yaw,
            gusting: true,
            vector: Vec3::ZERO,
            towards: Vec3::ZERO,
            strength: 0.0,
            time: 0.0,
        }
    }

    /// The world's wind at `time` (seconds since the map started; back in time starts it over):
    /// [towards xyz, strength] as the views get it (client.dll's per-view csgo constants +272,
    /// +288).
    pub fn at(&mut self, time: f32) -> [f32; 4] {
        if time < self.time {
            *self = Self::new(self.env);
        }
        while self.time < time {
            let next = (self.time + FRAME).min(time);
            self.frame(next, next - self.time);
            self.time = next;
        }
        [self.towards.x, self.towards.y, self.towards.z, self.strength]
    }

    /// A frame at `time`, `dt` after the last: the wind stepped, then handed to the world
    /// (`sub_1800284F0`: towards its direction, at its speed over 100) and the world's turned
    /// towards it (`sub_18002A960`: by at most a tenth of a unit a second, kept unit; the
    /// strength at once, `r_world_wind_smooth_time` 0).
    fn frame(&mut self, time: f32, dt: f32) {
        self.step(time);
        let target = self.vector.normalize_or_zero();
        self.strength = self.vector.length() / 100.0;
        let delta = target - self.towards;
        let distance = delta.length();
        if distance > 0.0 {
            self.towards = (self.towards + delta / distance * (dt * 0.1).min(distance)).normalize_or_zero();
        }
    }

    /// `CEnvWindShared`'s step to `time` (`sub_180B94800`): the speed after its target (up 100 a
    /// second, down 10), the yaw after its (`sub_18173C5C0`, 30); at each switch a calm (a
    /// speed of the calm's, its own yaw, for the gust delay) or a gust (a gust's speed, turned,
    /// for the gust's length) in turn.
    fn step(&mut self, time: f32) {
        loop {
            let total = self.switch - self.sim;
            let elapsed = time - self.sim;
            let done = elapsed >= total;
            let dt = if done { total } else { elapsed };
            if self.target_speed > self.speed {
                self.speed = self.target_speed.min(self.speed + dt * 100.0);
            } else if self.target_speed < self.speed {
                self.speed = self.target_speed.max(self.speed - dt * 10.0);
            }
            if self.target_yaw != self.yaw {
                self.yaw = approach(self.yaw, self.target_yaw, 30.0, dt);
            }
            if !done {
                break;
            }
            self.sim = self.switch;
            if self.env.gust_duration <= 0.0 {
                self.switch += 1.0;
                return;
            }
            if self.gusting {
                self.target_speed = self.stream.int(self.env.wind.0, self.env.wind.1) as f32;
                self.gusting = false;
                self.target_yaw = self.env.yaw;
                self.switch += self.stream.float(0.0, self.env.max_gust_delay) + self.env.min_gust_delay;
            } else {
                self.target_speed = self.stream.int(self.env.gust.0, self.env.gust.1) as f32;
                let turn = self.stream.int(-self.env.gust_dir_change, self.env.gust_dir_change);
                self.gusting = true;
                self.target_yaw = turn as f32 + self.env.yaw;
                self.switch += self.env.gust_duration;
            }
        }
        self.sim = time;
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        self.vector = Vec3::new(cos, sin, 0.0) * self.speed;
    }
}

/// client.dll's `sub_18173C5C0`: `value` after `target` as if it fell the rest of the way as
/// `rate` × s², s cut by `dt`.
fn approach(value: f32, target: f32, rate: f32, dt: f32) -> f32 {
    let rest = target - value;
    let rate = rate.max(f32::MIN_POSITIVE) * if rest < 0.0 { -1.0 } else { 1.0 };
    let s = (rest / rate).max(0.0).sqrt();
    let left = dt.min(s) - s;
    target - left * left * rate
}

/// Source's uniform random stream (`CUniformRandomStream`, ran1) [INFERENCE: tier0's
/// `CUniformRandomStreamImpl`, not in the copy, is Source SDK's].
#[derive(Debug, Clone)]
pub(super) struct UniformStream {
    idum: i32,
    iy: i32,
    iv: [i32; 32],
}

impl UniformStream {
    const IA: i32 = 16807;
    const IM: i32 = 2_147_483_647;
    const IQ: i32 = 127_773;
    const IR: i32 = 2836;
    const NDIV: i32 = 1 + (Self::IM - 1) / 32;

    pub(super) fn new(seed: i32) -> Self {
        Self { idum: if seed < 0 { seed } else { seed.wrapping_neg() }, iy: 0, iv: [0; 32] }
    }

    fn turn(idum: i32) -> i32 {
        let k = idum / Self::IQ;
        let next = Self::IA.wrapping_mul(idum - k * Self::IQ).wrapping_sub(Self::IR.wrapping_mul(k));
        if next < 0 { next.wrapping_add(Self::IM) } else { next }
    }

    fn next(&mut self) -> i32 {
        if self.idum <= 0 || self.iy == 0 {
            self.idum = if self.idum.wrapping_neg() < 1 { 1 } else { self.idum.wrapping_neg() };
            for j in (0..32 + 8).rev() {
                self.idum = Self::turn(self.idum);
                if j < 32 {
                    self.iv[j] = self.idum;
                }
            }
            self.iy = self.iv[0];
        }
        self.idum = Self::turn(self.idum);
        let j = ((self.iy / Self::NDIV) as usize) % 32;
        self.iy = self.iv[j];
        self.iv[j] = self.idum;
        self.iy
    }

    pub(super) fn float(&mut self, low: f32, high: f32) -> f32 {
        const RNMX: f32 = 1.0 - 1.2e-7;
        let f = ((1.0 / Self::IM as f64) * self.next() as f64) as f32;
        f.min(RNMX) * (high - low) + low
    }

    fn int(&mut self, low: i32, high: i32) -> i32 {
        const MAX: u32 = 0x7FFF_FFFF;
        let x = high.wrapping_sub(low).wrapping_add(1) as u32;
        if x <= 1 || MAX < x - 1 {
            return low;
        }
        let max_acceptable = MAX - ((MAX + 1) % x);
        loop {
            let n = self.next() as u32;
            if n <= max_acceptable {
                return low.wrapping_add((n % x) as i32);
            }
        }
    }
}
