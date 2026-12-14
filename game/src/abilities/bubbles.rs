//! Bubbles: `CBubblesInflateAbility` (orange boulder) and `CBubblesBossAbility`.
//!
//! The class body is not in the decompile tree. Tags from `char_009.xml`: Duration 3, EffectDuration 3, BoostDuration 1.66,
//! BoostStrength 5500, CamBehindMod 6, CamBehindTime 3, ShieldRadius 5, ShieldInvulnTime 20, ShieldElevation 1,
//! ShieldForce 2000, ShieldSideForceFactor 9. The boost itself is the base `OnCarIntegrate` force. The visual is
//! `bubblesbolder.xgm`. `ShieldInvulnTime` is stored and not applied as a 20 s window (it outlives Duration 3);
//! the inflate grants damage immunity while it is active. UNRESOLVED: the original invuln timer.

use super::stella::push_out_of_shield;
use super::*;

const BUBBLES_MESH: &str = "effects/fx_mesh/bubblesbolder.xgm";

pub struct BubblesInflateAbility {
    pub base: AbilityBase,
    pub shield_radius: f32,
    pub shield_invuln_time: f32,
    pub shield_elevation: f32,
    pub shield_force: f32,
    pub shield_side_factor: f32,
    pub cam_behind_time: f32,
    handle: u32,
    owner: u32,
    shield_pos: Vec3,
}

impl BubblesInflateAbility {
    pub fn new(level: f32) -> BubblesInflateAbility {
        let mut base = AbilityBase::new(level);
        let handle = base.alloc_handle(0);
        BubblesInflateAbility {
            base,
            shield_radius: 5.0,
            shield_invuln_time: 20.0,
            shield_elevation: 1.0,
            shield_force: 2000.0,
            shield_side_factor: 9.0,
            cam_behind_time: 3.0,
            handle,
            owner: 0,
            shield_pos: Vec3::ZERO,
        }
    }

    fn place(&mut self, kart: &KartState) {
        self.owner = kart.id as u32;
        self.shield_pos = kart.pos + kart.up * self.shield_elevation;
    }
}

impl Ability for BubblesInflateAbility {
    fn base(&self) -> &AbilityBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut AbilityBase {
        &mut self.base
    }
    fn id(&self) -> BirdAbility {
        BirdAbility::BubblesInflate
    }
    fn name(&self) -> &str {
        "BubblesInflateAbility"
    }

    fn load_values(&mut self, p: &AbilityParams) {
        let lvl = self.base.level;
        self.shield_radius = p.float_for_level("ShieldRadius", self.shield_radius, lvl);
        self.shield_invuln_time =
            p.float_for_level("ShieldInvulnTime", self.shield_invuln_time, lvl);
        self.shield_elevation = p.float_for_level("ShieldElevation", self.shield_elevation, lvl);
        self.shield_force = p.float_for_level("ShieldForce", self.shield_force, lvl);
        self.shield_side_factor =
            p.float_for_level("ShieldSideForceFactor", self.shield_side_factor, lvl);
        self.cam_behind_time = p.float_for_level("CamBehindTime", self.cam_behind_time, lvl);
        base_load_values(self, p);
    }

    fn trigger(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.base.immune_damage = true;
        self.base.immune_explosions = true;
        self.place(kart);
        out.push(CarEffect::CameraBehind {
            car: kart.id,
            modifier: self.base.cam_behind_mod,
            time: self.cam_behind_time,
        });
        base_trigger(self, kart, out);
    }

    fn finish(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.base.immune_damage = false;
        self.base.immune_explosions = false;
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
                model: BUBBLES_MESH.into(),
            }]
        } else {
            vec![WorldRequest::RemoveShield {
                handle: self.handle,
            }]
        }
    }
}

pub struct BubblesBossAbility {
    inner: BubblesInflateAbility,
}

impl BubblesBossAbility {
    pub fn new(level: f32) -> BubblesBossAbility {
        let mut inner = BubblesInflateAbility::new(level);
        inner.base.is_boss = true;
        BubblesBossAbility { inner }
    }
}

impl Ability for BubblesBossAbility {
    fn base(&self) -> &AbilityBase {
        self.inner.base()
    }
    fn base_mut(&mut self) -> &mut AbilityBase {
        self.inner.base_mut()
    }
    fn id(&self) -> BirdAbility {
        BirdAbility::BubblesBoss
    }
    fn name(&self) -> &str {
        "BubblesBossAbility"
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
