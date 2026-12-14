//! Minion (helmet pig): `CMinionDefenceAbility`.
//!
//! The class body is not in the decompile tree. Tags from `char_010.xml`: Duration 15, ShieldCount 3 (the base loader
//! already gives this id 3 charges), ShieldHealth 11.25, ShieldRadius 2.3, ShieldElevation 0.49, ShieldForce 1500,
//! DamageToOpponent 1, DamageToShield 6, Spins 1, SpinTime 2, MaxSpinTimeToHit 0.5, BoostStrength 1500, BoostDuration 2.
//! A hit subtracts `DamageToShield` from the helmet's health and, at most once per `MaxSpinTimeToHit`, damages and spins
//! the nearest hittable car inside the radius. APPROXIMATION: the original picks the collider from the contact callback;
//! here the nearest car inside the sphere stands in for that contact. The visual is `minionpighelmet.xgm`.

use super::stella::push_out_of_shield;
use super::*;

const MINION_MESH: &str = "effects/fx_mesh/minionpighelmet.xgm";

pub struct MinionDefenceAbility {
    pub base: AbilityBase,
    pub shield_health_max: f32,
    pub health: f32,
    pub shield_radius: f32,
    pub shield_elevation: f32,
    pub shield_force: f32,
    pub shield_speed: f32,
    pub orbit_angle: f32,
    pub damage_to_opponent: f32,
    pub damage_to_shield: f32,
    pub spins: f32,
    pub spin_time: f32,
    pub hit_gap: f32,
    hit_wait: f32,
    handle: u32,
    owner: u32,
    shield_pos: Vec3,
}

impl MinionDefenceAbility {
    pub fn new(level: f32) -> MinionDefenceAbility {
        let mut base = AbilityBase::new(level);
        let handle = base.alloc_handle(0);
        MinionDefenceAbility {
            base,
            shield_health_max: 11.25,
            health: 11.25,
            shield_radius: 2.3,
            shield_elevation: 0.49,
            shield_force: 1500.0,
            shield_speed: 600.0,
            orbit_angle: 0.0,
            damage_to_opponent: 1.0,
            damage_to_shield: 6.0,
            spins: 1.0,
            spin_time: 2.0,
            hit_gap: 0.5,
            hit_wait: 0.0,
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

impl Ability for MinionDefenceAbility {
    fn base(&self) -> &AbilityBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut AbilityBase {
        &mut self.base
    }
    fn id(&self) -> BirdAbility {
        BirdAbility::MinionDefence
    }
    fn name(&self) -> &str {
        "MinionDefence"
    }

    fn load_values(&mut self, p: &AbilityParams) {
        let lvl = self.base.level;
        self.shield_health_max = p.float_for_level("ShieldHealth", self.shield_health_max, lvl);
        self.shield_radius = p.float_for_level("ShieldRadius", self.shield_radius, lvl);
        self.shield_elevation = p.float_for_level("ShieldElevation", self.shield_elevation, lvl);
        self.shield_force = p.float_for_level("ShieldForce", self.shield_force, lvl);
        self.shield_speed = p.float_for_level("ShieldSpeed", self.shield_speed, lvl);
        self.damage_to_opponent = p.float_for_level("DamageToOpponent", self.damage_to_opponent, lvl);
        self.damage_to_shield = p.float_for_level("DamageToShield", self.damage_to_shield, lvl);
        self.spins = p.float_for_level("Spins", self.spins, lvl);
        self.spin_time = p.float_for_level("SpinTime", self.spin_time, lvl);
        self.hit_gap = p.float_for_level("MaxSpinTimeToHit", self.hit_gap, lvl);
        base_load_values(self, p);
    }

    fn trigger(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.health = self.shield_health_max;
        self.hit_wait = 0.0;
        self.base.immune_damage = false;
        self.place(kart);
        base_trigger(self, kart, out);
    }

    fn finish(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        self.health = 0.0;
        base_finish(self, kart, out);
    }

    fn on_integrate(&mut self, kart: &KartState, out: &mut Vec<CarEffect>) {
        if self.base.active && self.health > 0.0 {
            self.place(kart);
            self.orbit_angle = (self.orbit_angle
                + self.shield_speed.to_radians() * self.base.env.physics_dt)
                % std::f32::consts::TAU;
            self.hit_wait = (self.hit_wait - self.base.env.physics_dt).max(0.0);
            let others = self.base.env.others.clone();
            push_out_of_shield(
                kart,
                self.shield_pos,
                self.shield_radius,
                self.shield_force,
                1.0,
                self.base.env.physics_dt,
                &others,
                out,
            );
            if self.hit_wait <= 0.0 {
                if let Some(hit) = others.iter().filter(|o| o.hittable && o.id != kart.id).min_by(|a, b| {
                    let da = (a.pos - self.shield_pos).length_squared();
                    let db = (b.pos - self.shield_pos).length_squared();
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                }) {
                    if (hit.pos - self.shield_pos).length() < self.shield_radius {
                        self.hit_wait = self.hit_gap;
                        out.push(CarEffect::Damage {
                            car: hit.id,
                            amount: self.damage_to_opponent,
                            source: Some(kart.id),
                        });
                        out.push(CarEffect::SpinOut {
                            car: hit.id,
                            time: self.spin_time,
                            spins: self.spins,
                        });
                    }
                }
            }
        }
        base_on_integrate(self, kart, out);
    }

    fn absorb_damage(
        &mut self,
        damage: f32,
        _from_explosion: bool,
        kart: &KartState,
        out: &mut Vec<CarEffect>,
    ) -> f32 {
        if !self.base.active || self.health <= 0.0 {
            return damage;
        }
        self.health -= self.damage_to_shield;
        if self.health <= 0.0 {
            self.finish(kart, out);
        }
        0.0
    }

    fn render_visuals(&self) -> Vec<WorldRequest> {
        if self.base.is_active() && self.health > 0.0 {
            vec![WorldRequest::SetShield {
                handle: self.handle,
                owner: self.owner as usize,
                pos: self.shield_pos,
                radius: self.shield_radius,
                enabled: true,
                model: MINION_MESH.into(),
            }]
        } else {
            vec![WorldRequest::RemoveShield {
                handle: self.handle,
            }]
        }
    }
}
