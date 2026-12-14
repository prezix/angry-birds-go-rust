//! `CObjectSpawnAbility` (boss object-spawn weapon, `CanTriggerAtDistance` @001cd910).
//!
//! The boss holds `ObjectType` above and behind the kart, grows it from `InitialScale` to 1 over
//! `ScaleTime`, then releases it after `ReleaseTime`.
//!
//! APPROXIMATION: `TriggerAbility`'s throw body is not in the dumped decompile (only the cooldown
//! field `this+0x164 = ReleaseTime` is). The release velocity is the kart velocity plus
//! `speed * ForwardSpeedFactor` along forward, `UpwardSpeed` along up, and a lateral speed toward
//! the nearest other kart clamped by `MaxLeftSpeed` / `MaxRightSpeed` and scaled by
//! `TargetingLateralSpeed`. Spin is a unit random axis at 4 rad/s, the same construction Matilda's
//! `ThrowObject` uses.

use super::matilda::hold_point;
use super::*;

pub struct ObjectSpawnAbility {
    pub base: AbilityBase,
    object_type: String,
    type_id: u32,
    trail: String,
    min_forward: f32,
    max_forward: f32,
    min_up: f32,
    max_up: f32,
    max_left: f32,
    max_right: f32,
    targeting: f32,
    initial_scale: f32,
    scale_time: f32,
    release: f32,
    behind: f32,
    above: f32,
    min_dist_sq: f32,
    max_dist_sq: f32,
    handle: Option<u32>,
    /// Seconds of hold still left.
    held: f32,
    age: f32,
}

impl ObjectSpawnAbility {
    pub fn new(level: f32) -> ObjectSpawnAbility {
        ObjectSpawnAbility {
            base: AbilityBase::new(level),
            object_type: String::new(),
            type_id: u32::MAX,
            trail: String::new(),
            min_forward: 0.5,
            max_forward: 0.5,
            min_up: 0.0,
            max_up: 0.0,
            max_left: 0.0,
            max_right: 0.0,
            targeting: 0.0,
            initial_scale: 0.0,
            scale_time: 0.2,
            release: 0.0,
            behind: 1.5,
            above: 2.5,
            min_dist_sq: 1.0,
            max_dist_sq: 55.0 * 55.0,
            handle: None,
            held: 0.0,
            age: 0.0,
        }
    }

    fn smack_type(name: &str) -> Option<u32> {
        crate::items::smackdefs::SMACKABLES
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
            .map(|i| i as u32)
    }

    fn scale_now(&self) -> f32 {
        let t = if self.scale_time <= 0.0 {
            1.0
        } else {
            (self.age / self.scale_time).clamp(0.0, 1.0)
        };
        let s = self.initial_scale + (1.0 - self.initial_scale) * t;
        // The host treats a non-positive scale as "unset" and draws the object at 1.
        s.max(0.02)
    }

    fn hold(&mut self, kart: &KartState) {
        let Some(handle) = self.handle else { return };
        let scale = self.scale_now();
        self.base.request(WorldRequest::UpdateSmackable {
            handle,
            pos: Some(hold_point(kart, self.above, self.behind)),
            vel: Some(kart.velocity),
            ang_vel: None,
            forward_up: Some((kart.forward, kart.up)),
            scale: Some(scale),
            gravity: Some(false),
            sleep: Some(false),
        });
    }

    fn release(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        let Some(handle) = self.handle.take() else {
            return;
        };
        let r = self.base.env.rand01();
        let factor = self.min_forward + (self.max_forward - self.min_forward) * r;
        let up_speed = self.min_up + (self.max_up - self.min_up) * self.base.env.rand01();
        let right = kart.up.cross(kart.forward);
        let mut lat = 0.0;
        if let Some(other) = self
            .base
            .env
            .others
            .iter()
            .min_by(|a, b| {
                let da = (a.pos - kart.pos).length_squared();
                let db = (b.pos - kart.pos).length_squared();
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
        {
            let side = (other.pos - kart.pos).dot(right);
            let cap = if side >= 0.0 {
                self.max_right
            } else {
                self.max_left
            };
            lat = (side * self.targeting).clamp(-cap, cap);
        }
        let vel =
            kart.velocity + kart.forward * (kart.speed * factor) + kart.up * up_speed + right * lat;
        let z = self.base.env.rand01() * 2.0 - 1.0;
        let ang = (self.base.env.rand01() * 2.0 - 1.0) * std::f32::consts::PI;
        let rr = (1.0 - z * z).max(0.0).sqrt();
        let spin = Vec3::new(rr * ang.cos(), rr * ang.sin(), z) * 4.0;
        self.base.request(WorldRequest::UpdateSmackable {
            handle,
            pos: None,
            vel: Some(vel),
            ang_vel: Some(spin),
            forward_up: None,
            scale: Some(1.0),
            gravity: Some(true),
            sleep: Some(false),
        });
        self.finish(kart, out);
    }
}

impl Ability for ObjectSpawnAbility {
    fn base(&self) -> &AbilityBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut AbilityBase {
        &mut self.base
    }
    fn id(&self) -> BirdAbility {
        BirdAbility::ObjectSpawn
    }
    fn name(&self) -> &str {
        "ObjectSpawn"
    }

    fn load_values(&mut self, params: &AbilityParams) {
        base_load_values(self, params);
        self.object_type = params.scalar_str("ObjectType").unwrap_or("").to_string();
        self.type_id = Self::smack_type(&self.object_type).unwrap_or(u32::MAX);
        self.trail = params.scalar_str("TrailEffect").unwrap_or("").to_string();
        self.min_forward = params.scalar_f32("MinForwardSpeedFactor", self.min_forward);
        self.max_forward = params.scalar_f32("MaxForwardSpeedFactor", self.max_forward);
        self.min_up = params.scalar_f32("MinUpwardSpeed", 0.0);
        self.max_up = params.scalar_f32("MaxUpwardSpeed", 0.0);
        self.max_left = params.scalar_f32("MaxLeftSpeed", 0.0);
        self.max_right = params.scalar_f32("MaxRightSpeed", 0.0);
        self.targeting = params.scalar_f32("TargetingLateralSpeed", 0.0);
        self.initial_scale = params.scalar_f32("InitialScale", 0.0);
        self.scale_time = params.scalar_f32("ScaleTime", 0.2);
        self.release = params.scalar_f32("ReleaseTime", 0.0);
        self.behind = params.scalar_f32("SpawnPositionBehind", 1.5);
        self.above = params.scalar_f32("SpawnPositionAbove", 2.5);
        let min_d = params.scalar_f32("MinDistance", 1.0);
        let max_d = params.scalar_f32("MaxDistance", 55.0);
        self.min_dist_sq = min_d * min_d;
        self.max_dist_sq = max_d * max_d;
    }

    /// `CObjectSpawnAbility::CanTriggerAtDistance` @001cd910: too far is false; otherwise the boss
    /// must be ahead (`delta > 0`) and at least `MinDistance` away. Arguments are `(dist_sq, delta_s)`.
    fn can_trigger_at_distance(&mut self, dist_sq: f32, delta_s: f32) -> bool {
        if self.max_dist_sq <= dist_sq {
            return false;
        }
        delta_s > 0.0 && self.min_dist_sq <= dist_sq
    }

    fn trigger(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        if self.type_id == u32::MAX {
            return;
        }
        let handle = self.base.alloc_handle(kart.id);
        let pos = hold_point(kart, self.above, self.behind);
        let scale = self.scale_now();
        self.base.request(WorldRequest::SpawnSmackable {
            handle,
            type_id: self.type_id,
            pos,
            forward: kart.forward,
            up: kart.up,
            vel: kart.velocity,
            ang_vel: Vec3::ZERO,
            scale,
            owner: kart.id,
            gravity: false,
            ignore_owner_explode: true,
            explode_power: 0.0,
            sleep: false,
        });
        if !self.trail.is_empty() {
            out.push(CarEffect::Particle {
                name: self.trail.clone(),
                car: None,
                pos,
            });
        }
        self.handle = Some(handle);
        self.held = self.release;
        self.age = 0.0;
        base_trigger(self, kart, out);
    }

    fn on_integrate(&mut self, kart: &KartState, _out: &mut Vec<CarEffect>) {
        if self.held > 0.0 {
            self.hold(kart);
        }
    }

    /// Hold timer. `base_update` is not used: boss XML has no `Duration`, and the base timer would
    /// finish the weapon on the first frame.
    fn update(&mut self, dt: f32, kart: &KartState, out: &mut Vec<CarEffect>) {
        if self.handle.is_none() {
            return;
        }
        self.age += dt;
        self.held -= dt;
        if self.held <= 0.0 {
            self.release(kart, out);
        }
    }

    fn finish(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.handle = None;
        self.held = 0.0;
        base_finish(self, kart, out);
    }
}
