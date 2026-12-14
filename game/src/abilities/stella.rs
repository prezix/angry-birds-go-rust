//! Stella: `CStellaDefenceAbility` (pink bubble) and `CStellaBossAbility`.
//!
//! The class body is not in the decompile tree (Ghidra was not running). The behaviour below follows the tags in
//! `char_003.xml` and the effect types already named for this bird (`SetGravityMultiplier`, `SetDownforceMultiplier`,
//! `WorldRequest::SetShield` = `CStellaDefenceShield`). Anything not pinned by a tag is marked APPROXIMATION.
//!
//! Shipped numbers (`char_003.xml`, both levels equal): Duration 4, EffectDuration 3.48, CamBehindMod 4, CamBehindTime 4,
//! BoostStrength 1250, BoostDuration 4, FloatHeight 3, FloatTime 0.52, ShieldRadius 4.7, ShieldInvulnTime 20,
//! ShieldElevation 1, ShieldForce 2000, ShieldSideForceFactor 9, GravityMultiplier 0.75, DownforceMultiplier 0.5.

use super::*;

/// `pak/effects/fx_mesh/stellashieldbubble.xgm`.
const STELLA_MESH: &str = "effects/fx_mesh/stellashieldbubble.xgm";
/// `BodyworkSpec fMass` of `char_003.xml`. The lift impulse needs a mass; `KartState` does not carry the rigid-body mass.
const BODY_MASS: f32 = 50.0;

/// Push every hittable car that sits inside the shield.
/// APPROXIMATION: the impulse is `ShieldForce * dt` along the separation, with the component perpendicular to the
/// owner's forward scaled by `ShieldSideForceFactor` (the tag name). The original blend was not decompiled.
pub(super) fn push_out_of_shield(
    kart: &KartState,
    center: Vec3,
    radius: f32,
    force: f32,
    side_factor: f32,
    dt: f32,
    others: &[OtherCar],
    out: &mut Vec<CarEffect>,
) {
    if radius <= 0.0 || force == 0.0 || dt <= 0.0 {
        return;
    }
    for o in others {
        if o.id == kart.id || !o.hittable {
            continue;
        }
        let d = o.pos - center;
        let dist = d.length();
        if dist >= radius || dist < 1e-3 {
            continue;
        }
        let n = d / dist;
        let along = kart.forward * n.dot(kart.forward);
        let side = n - along;
        let dir = (along + side * side_factor).normalize_or_zero();
        if dir == Vec3::ZERO {
            continue;
        }
        out.push(CarEffect::WorldForce {
            car: o.id,
            force: dir * (force * dt),
            at: o.pos,
        });
    }
}

/// `CStellaDefenceAbility`.
pub struct StellaDefenceAbility {
    pub base: AbilityBase,
    pub float_height: f32,
    pub float_time: f32,
    pub shield_radius: f32,
    /// Stored. While the bubble is up the owner is immune; a 20 s window would outlive `Duration` 4.
    /// UNRESOLVED: whether `ShieldInvulnTime` is seconds after the bubble pops.
    pub shield_invuln_time: f32,
    pub shield_elevation: f32,
    pub shield_force: f32,
    pub shield_side_factor: f32,
    pub gravity_mul: f32,
    pub downforce_mul: f32,
    pub cam_behind_time: f32,
    handle: u32,
    owner: u32,
    shield_pos: Vec3,
    float_floor: f32,
}

impl StellaDefenceAbility {
    pub fn new(level: f32) -> StellaDefenceAbility {
        let mut base = AbilityBase::new(level);
        let handle = base.alloc_handle(0);
        StellaDefenceAbility {
            base,
            float_height: 3.0,
            float_time: 0.52,
            shield_radius: 4.7,
            shield_invuln_time: 20.0,
            shield_elevation: 1.0,
            shield_force: 2000.0,
            shield_side_factor: 9.0,
            gravity_mul: 0.75,
            downforce_mul: 0.5,
            cam_behind_time: 4.0,
            handle,
            owner: 0,
            shield_pos: Vec3::ZERO,
            float_floor: 0.0,
        }
    }

    fn place(&mut self, kart: &KartState) {
        self.owner = kart.id as u32;
        self.shield_pos = kart.pos + kart.up * self.shield_elevation;
    }

    fn lift(&self, kart: &KartState, out: &mut Vec<CarEffect>) {
        if self.float_time <= 0.0 {
            return;
        }
        let age = (self.duration() - self.base.time_remaining).max(0.0);
        if age >= self.float_time {
            return;
        }
        let target_vy = self.float_height / self.float_time;
        let vy = kart.velocity.dot(kart.up);
        if vy >= target_vy || kart.pos.y >= self.float_floor + self.float_height {
            return;
        }
        out.push(CarEffect::WorldForce {
            car: kart.id,
            force: kart.up * (BODY_MASS * (target_vy - vy)),
            at: kart.pos,
        });
    }
}

impl Ability for StellaDefenceAbility {
    fn base(&self) -> &AbilityBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut AbilityBase {
        &mut self.base
    }
    fn id(&self) -> BirdAbility {
        BirdAbility::StellaDefence
    }
    fn name(&self) -> &str {
        "StellaDefence"
    }

    fn load_values(&mut self, p: &AbilityParams) {
        let lvl = self.base.level;
        self.float_height = p.float_for_level("FloatHeight", self.float_height, lvl);
        self.float_time = p.float_for_level("FloatTime", self.float_time, lvl);
        self.shield_radius = p.float_for_level("ShieldRadius", self.shield_radius, lvl);
        self.shield_invuln_time =
            p.float_for_level("ShieldInvulnTime", self.shield_invuln_time, lvl);
        self.shield_elevation = p.float_for_level("ShieldElevation", self.shield_elevation, lvl);
        self.shield_force = p.float_for_level("ShieldForce", self.shield_force, lvl);
        self.shield_side_factor =
            p.float_for_level("ShieldSideForceFactor", self.shield_side_factor, lvl);
        self.gravity_mul = p.float_for_level("GravityMultiplier", self.gravity_mul, lvl);
        self.downforce_mul = p.float_for_level("DownforceMultiplier", self.downforce_mul, lvl);
        self.cam_behind_time = p.float_for_level("CamBehindTime", self.cam_behind_time, lvl);
        base_load_values(self, p);
    }

    fn trigger(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.float_floor = kart.pos.y;
        self.base.immune_damage = true;
        self.place(kart);
        out.push(CarEffect::SetGravityMultiplier {
            car: kart.id,
            mul: self.gravity_mul,
        });
        out.push(CarEffect::SetDownforceMultiplier {
            car: kart.id,
            mul: self.downforce_mul,
        });
        out.push(CarEffect::CameraBehind {
            car: kart.id,
            modifier: self.base.cam_behind_mod,
            time: self.cam_behind_time,
        });
        base_trigger(self, kart, out);
    }

    fn finish(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.base.immune_damage = false;
        out.push(CarEffect::SetGravityMultiplier {
            car: kart.id,
            mul: 1.0,
        });
        out.push(CarEffect::SetDownforceMultiplier {
            car: kart.id,
            mul: 1.0,
        });
        // Post-shield invulnerability window from XML `ShieldInvulnTime`
        if self.shield_invuln_time > 0.0 {
            out.push(CarEffect::SetInvulnerable {
                car: kart.id,
                seconds: self.shield_invuln_time,
            });
        }
        base_finish(self, kart, out);
    }

    fn on_integrate(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        if self.base.active {
            self.place(kart);
            self.lift(kart, out);
            let others = self.base.env.others.clone();
            push_out_of_shield(
                kart,
                self.shield_pos,
                self.shield_radius,
                self.shield_force,
                self.shield_side_factor,
                self.base.env.physics_dt,
                &others,
                out,
            );
        }
        base_on_integrate(self, kart, out);
    }

    fn absorb_damage(
        &mut self,
        damage: f32,
        _from_explosion: bool,
        _kart: &KartState,
        _out: &mut Vec<CarEffect>,
    ) -> f32 {
        if self.base.active {
            0.0
        } else {
            damage
        }
    }

    fn render_visuals(&self) -> Vec<WorldRequest> {
        if self.base.is_active() {
            vec![WorldRequest::SetShield {
                handle: self.handle,
                owner: self.owner as usize,
                pos: self.shield_pos,
                radius: self.shield_radius,
                enabled: true,
                model: STELLA_MESH.into(),
            }]
        } else {
            vec![WorldRequest::RemoveShield {
                handle: self.handle,
            }]
        }
    }
}

/// Boss bubble. Same shield contract; the boss xml (when present) overwrites the numbers through `load_values`.
pub struct StellaBossAbility {
    inner: StellaDefenceAbility,
}

impl StellaBossAbility {
    pub fn new(level: f32) -> StellaBossAbility {
        let mut inner = StellaDefenceAbility::new(level);
        inner.base.is_boss = true;
        StellaBossAbility { inner }
    }
}

impl Ability for StellaBossAbility {
    fn base(&self) -> &AbilityBase {
        self.inner.base()
    }
    fn base_mut(&mut self) -> &mut AbilityBase {
        self.inner.base_mut()
    }
    fn id(&self) -> BirdAbility {
        BirdAbility::StellaBossAbility
    }
    fn name(&self) -> &str {
        "StellaBossAbility"
    }
    fn load_values(&mut self, p: &AbilityParams) {
        self.inner.load_values(p);
        self.inner.base.is_boss = true;
    }
    fn trigger(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.inner.trigger(kart, out);
    }
    fn finish(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.inner.finish(kart, out);
    }
    fn on_integrate(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.inner.on_integrate(kart, out);
    }
    fn absorb_damage(
        &mut self,
        damage: f32,
        from_explosion: bool,
        kart: &KartState,
        out: &mut Vec<CarEffect>,
    ) -> f32 {
        self.inner.absorb_damage(damage, from_explosion, kart, out)
    }
    fn render_visuals(&self) -> Vec<WorldRequest> {
        self.inner.render_visuals()
    }
}
