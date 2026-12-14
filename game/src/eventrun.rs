//! One campaign event on its real track: the race rules (`racerules`), the AI drivers (`raceai`) on real `CarSim` karts, the
//! item world (`items`: coins, boost pads, smackables, slalom gates ...), the game-mode objects (`modes/*`), the HUD and the
//! results screen that applies the rewards to the profile (`meta`).
//!
//! The player's physics, slingshot input and chase camera are the existing `Drive`; this struct wraps it.
//!
//! NOT original (listed in PORT_STATUS.md Update 9): the 3-2-1-GO countdown before every event (the original shows it only for
//! multiplayer / the first-race FTUE, `CGame::ShouldDoCountdownStart @0011b158`), the HUD / results layouts, the AI kart choice,
//! the automatic respawn key, kart-kart collisions (carsim has no chassis contact), the player-finished "brake to a stop" driver.
use crate::carsim::{CModSpec, CarInput, CarSim, CarSpec};
use crate::drive::{self, Drive, DriveAssets};
use crate::eventextras::{character_of_kart_folder, PlayerExtras};
use crate::fullkart::FullKart;
use crate::gfx::Draw;
use crate::items::{ItemEvent, ItemWorld};
use crate::meta::Meta;
use crate::modes::eventdef::{EventHeader, ModeParams};
use crate::modes::types::{
    CarEffect, GameModeRules, KartState as ModeKart, ModeEvent, ModeInput, ModeState,
};
use crate::race::Keys;
use crate::raceai::{
    AiCtx, AiParams, AiTarget, AiTargetKind, AiTweaks, CarObs, CarSpecAi, Neighbor,
    Obstacle, PlayerObs, RaceAi,
};
use crate::racerules::{
    self as rr, CarState, GameMode, KartObs, RaceEvent, RaceState, RaceTrack, RulesConfig,
};
use crate::render3d::{Draw3d, Scene3d, World};
use crate::trackworld::TrackWorld;
use crate::ui::{solid, Textures, STAGE_H, STAGE_W};
use crate::xmodel::XModel;
#[path = "abilityrun.rs"]
mod abilityrun;
use abilityrun::AbilityHost;
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::path::Path;

/// Seconds the 3-2-1 countdown runs before the race clock starts (`countdown_3/2/1` HUD textures, 1 s each).
const COUNTDOWN_SECONDS: f32 = 3.0;
/// Seconds between the game-over condition and the results screen (the original's finish camera / fireworks timing is UNRESOLVED).
const FINISH_DELAY: f32 = 2.5;
/// Everything further than this from the camera is not drawn (items).
const ITEM_DRAW_RANGE: f32 = 450.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Countdown,
    Racing,
    /// The game-over condition is met; stragglers keep driving until the results show.
    Finishing,
    Results,
}

/// An AI driver: a real `CarSim` kart, its textured model and the ported `CRaceAI`.
struct AiKart {
    id: usize,
    name: String,
    /// Character (`Red`, `King_Pig` ...) for the HUD markers.
    character: String,
    car: CarSim,
    model: Option<FullKart>,
    ai: RaceAi,
    /// Still in the slingshot (not stepped; sits on its grid slot).
    in_sling: bool,
    sling_offset: Vec3,
    wheel_spin: f32,
    air_time: f32,
    /// Grid slot pose, used by the respawn.
    grid: (Vec3, f32),
    boss: bool,
    off_world: f32,
    pad_boost: bool,
    /// Countdown (>0 while recently bumped by kart 0, fed into `CarObs::bumped_by_player`).
    bumped_by_player_timer: f32,
}

/// What the results screen shows (computed once when the results appear).
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub success: bool,
    pub position: i32,
    pub stars: u8,
    pub score: i32,
    pub coins_collected: i32,
    pub bonus_coins: i32,
    pub reward_coins: i32,
    pub char_xp: i32,
    pub char_level_up: Option<(String, i32, i32)>,
    pub time_s: Option<f32>,
    pub rewards: Vec<String>,
    pub rank_up: Option<(i32, i32)>,
    pub first_clear: bool,
    pub saved: bool,
    pub lines: Vec<String>,
}

pub struct EventRun {
    pub rs: RaceState,
    pub stage: Stage,
    pub paused: bool,
    pub stage_time: f32,
    pub player: Drive,
    ai: Vec<AiKart>,
    pub items: ItemWorld,
    item_models: HashMap<String, Option<XModel>>,
    /// Cable cars, wheels and other helpers that name an `.xga` (`propanim`).
    props: Vec<crate::propanim::TrackProp>,
    mode: Option<Box<dyn GameModeRules>>,
    /// Dedicated typed Jenga tower-smash controller (`modes/jenga.rs`), active for `GameMode::Jenga`.
    jenga: Option<crate::modes::jenga::JengaMode>,
    jenga_pilot_timer: f32,
    player_grid: (Vec3, f32),
    pub mode_note: String,
    mode_timer: Option<f32>,
    pub campaign_index: Option<usize>,
    pub event_name: String,
    pub coins: i32,
    pub boost_pad: bool,
    /// Test aid (NOT original): the ported CRaceAI drives the player's kart and fires its slingshot.
    pub autopilot: bool,
    player_ai: Option<RaceAi>,
    pub summary: Option<Summary>,
    /// The player's ability, bodywork damage and power-ups.
    pub extras: PlayerExtras,
    /// Abilities of every kart (player slot lives in `extras`), their world objects and effects (`abilityrun.rs`).
    abil: AbilityHost,
    /// Test aid: press the ability button when the race clock reaches this time.
    pub test_ability_at: Option<f32>,
    results_applied: bool,
    pub sounds: Vec<String>,
    /// Active `CarEffect::CameraBehind` pull-back modifier and remaining seconds.
    pub(crate) cam_behind_mod: f32,
    pub(crate) cam_behind_timer: f32,
    /// Rate limiter for kart-vs-kart bump audio/FX.
    collision_sfx_cd: f32,
    /// XGS particles of this race (crate::particles) and what feeds them.
    pub fx: crate::particles::ParticleSystem,
    /// `ModelName` meshes uploaded for the live particles (`pak/` + the path from `mesh_instances`).
    fx_models: HashMap<String, Option<XModel>>,
    /// track vfxlist: position, ActivationRadius, effect name, live instance
    fx_ambient: Vec<(Vec3, f32, String, Option<u32>)>,
    /// effects that follow a kart (MoveEffect every frame): car, instance
    fx_follow: Vec<(usize, u32)>,
    fx_prev_phase: Option<drive::Phase>,
    fx_feathers: Option<String>,
    fx_drift: Option<u32>,
    fx_slip: Option<u32>,
    fx_dust_timer: f32,
    fx_finish_fired: bool,
    skids: Vec<SkidMark>,
    skid_timer: f32,
    top_speed_time: f32,
    accel_time: f32,
    min_speed: f32,
    finish_banner: f32,
    pub log: Vec<String>,
    wheel_aspect: f32,
    dbg_t: f32,
    off_world: f32,
    rng: rr::Rng,
    /// v1 style/aggression bonus score (`Ram`, `Scrape`, `Opponent Trashed`, `Crown Steal`).
    pub style_score: i32,
    style_popups: Vec<StylePopup>,
    scrape_style_cd: f32,
    ram_style_cd: f32,
    /// Revived cut Rovio mode: `CAPTURE THE CROWN!`.
    crown: Option<CrownState>,
}

struct StylePopup {
    label: String,
    points: i32,
    color: [f32; 3],
    age: f32,
    max_age: f32,
}

struct CrownState {
    /// Kart index currently wearing the Golden Crown (`0` = player, `1..` = AI).
    holder: usize,
    /// Total seconds the player has held the crown.
    player_hold_s: f32,
    /// Total seconds each kart has held the crown.
    hold_times: Vec<f32>,
    /// Cooldown preventing instant ping-pong transfers during one collision.
    transfer_cd: f32,
    /// Number of times the player stole the crown.
    steals: u32,
    /// 3D Golden Crown mesh handle uploaded to `Scene3d`.
    mesh: MeshId,
    /// Spinning animation phase in radians.
    spin: f32,
    /// Periodic golden sparkle timer.
    sparkle_cd: f32,
}

/// Pure testable crown transfer rule for `CAPTURE THE CROWN!`: if either colliding kart wears
/// the crown and cooldown has elapsed, the crown jumps to the other kart.
pub fn crown_try_transfer(holder: usize, a: usize, b: usize, cooldown: f32) -> Option<usize> {
    if cooldown > 0.0 || a == b {
        return None;
    }
    if holder == a {
        Some(b)
    } else if holder == b {
        Some(a)
    } else {
        None
    }
}

struct SkidMark {
    model: Mat4,
    age: f32,
    max_age: f32,
    alpha: f32,
    color: [f32; 3],
}

/// NOT original. Test hook (debug server `character <name>`): drive the next started event with this character, so every
/// bird ability can be exercised regardless of the profile. `None` = the profile's / kart's character as in the game.
pub static TEST_CHARACTER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// `KART_RED1` (the profile's `visualModel`) -> the geometry folder `kart_red_upgrade1`.
pub fn kart_folder_for_visual_model(visual: &str) -> Option<String> {
    let v = visual.to_ascii_lowercase();
    let body = v.strip_prefix("kart_")?;
    let split = body.rfind(|c: char| !c.is_ascii_digit())? + 1;
    let (name, level) = body.split_at(split);
    if level.is_empty() {
        return None;
    }
    Some(format!("kart_{name}_upgrade{level}"))
}

/// Folder names to try for a `visualModel`, first match that exists on disk wins.
///
/// `KART_RED1` is `kart_red_upgrade1`. A few tier-5 models have no `_upgradeN` directory:
/// `KART_CHUCKSNOW_LTD5` is `kart_chucksnow_ltd`, and the target karts drop the suffix
/// (`KART_TARGET_AIR5` -> `kart_target_air`). `KART_TARGET_SUBZERO5` is the theme006 folder
/// `kart_target_snow` (the file name says snow, the visual model says subzero).
pub fn kart_folder_candidates(visual: &str) -> Vec<String> {
    let Some(primary) = kart_folder_for_visual_model(visual) else {
        return Vec::new();
    };
    let mut out = vec![primary.clone()];
    if let Some((bare, _)) = primary.rsplit_once("_upgrade") {
        out.push(bare.to_string());
    }
    if visual.eq_ignore_ascii_case("KART_TARGET_SUBZERO5") {
        out.push("kart_target_snow".to_string());
    }
    out
}

/// The eventdef file of campaign event `index`: `campaign[index].eventIndex` -> `<Event index>` row (episode, event, stage).
pub fn eventdef_file_for_campaign(
    meta: &Meta,
    root: &Path,
    index: usize,
) -> Option<std::path::PathBuf> {
    let ce = meta.data.events.campaign.get(index)?;
    let row = meta
        .data
        .events
        .events
        .iter()
        .find(|e| e.index == ce.event_index)?;
    let ep = rr::EPISODE_NAMES.iter().position(|n| *n == row.episode)?;
    let name = format!(
        "eventdef_episode{ep:02}_event{:02}_stage{:02}",
        row.event, row.stage
    );
    let p = root.join(format!("xml_gameplay/eventdef_episode{ep:02}/{name}.xml"));
    p.is_file().then_some(p)
}

fn track_of_event(xml: &str) -> Result<(String, String), String> {
    let path = xml
        .split("<Environment pathname=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .ok_or("event definition names no track")?
        .replace('\\', "/");
    let parts: Vec<&str> = path.split('/').collect();
    Ok((
        parts.get(1).copied().unwrap_or("theme002").to_string(),
        parts.get(3).copied().unwrap_or("run000").to_string(),
    ))
}

pub fn track_of_eventdef(xml: &str) -> Result<(String, String), String> {
    track_of_event(xml)
}

fn spec_ai(spec: &CarSpec) -> CarSpecAi {
    CarSpecAi {
        mass: spec.m_fMass,
        down_force: spec.m_fDownForce,
        wheel_peak_grip: spec.wheels.iter().map(|w| w.fPeakGrip).collect(),
        min_desired_speed: spec.m_fMinDesiredSpeed,
        steering_speed_scale: spec.m_fSteeringSpeedScale,
        airborne_steer_scale: spec.m_fAirborneSteerScale,
        ..CarSpecAi::default()
    }
}

/// Ground height under a spline point (the race lines float above the surface).
fn grid_pose(track: &TrackWorld, point: Vec3, dir: Vec3) -> (Vec3, f32) {
    use crate::carsim::Ground;
    let (h, _) = track.ground.height_normal(point + Vec3::Y * 1.0);
    let y = if h > -1.0e3 { h } else { point.y };
    (Vec3::new(point.x, y, point.z), dir.x.atan2(dir.z))
}

/// Boost pads, hotspots and pickups the tactical AI can steer toward.
fn ai_item_targets(items: &ItemWorld, mode: GameMode) -> Vec<AiTarget> {
    use crate::items::world::ItemKind;
    let fruit_mode = matches!(mode, GameMode::SeedRush | GameMode::BossFruitRush);
    let mut out = Vec::new();
    for it in &items.items {
        if !it.active || it.picked {
            continue;
        }
        let (kind, priority) = match it.kind {
            ItemKind::BoostPad => (AiTargetKind::BoostPad, 1.45),
            ItemKind::AiHotspot { .. } => (AiTargetKind::Hotspot, 1.0),
            ItemKind::Coin => (AiTargetKind::Pickup, 0.35),
            ItemKind::MegaCoin => (AiTargetKind::Pickup, 1.1),
            ItemKind::SeedToken { .. } | ItemKind::SeedTokenLarge => (
                AiTargetKind::Pickup,
                if fruit_mode { 1.50 } else { 0.85 },
            ),
            ItemKind::Gem | ItemKind::GiftBox => (AiTargetKind::Pickup, 0.95),
            _ => continue,
        };
        out.push(AiTarget {
            pos: it.pos(),
            radius: it.radius.max(1.0),
            kind,
            priority,
        });
    }
    out
}

/// Active intact track hazards (TNT crates, boulders, walls, heavy smackables) that the AI dodges.
fn ai_item_obstacles(items: &ItemWorld) -> Vec<Obstacle> {
    use crate::items::smackables::SmackState;
    use crate::items::smackdefs::SMACKABLES;
    let mut out = Vec::new();
    for sm in &items.smackables {
        if sm.state == SmackState::Smashed {
            continue;
        }
        let def = SMACKABLES.get(sm.type_id as usize);
        let explosive = def.map_or(false, |d| d.explosion > 0.0);
        let heavy = def.map_or(false, |d| d.mass > 12.0 || d.smash_threshold > 180.0);
        // Dodge TNT/explosives with wide margin, heavy stone walls firmly, light props lightly
        let extra = if explosive {
            0.95
        } else if heavy {
            0.55
        } else {
            0.10
        };
        let pos = sm.world.w_axis.truncate();
        out.push(Obstacle {
            pos,
            radius: (sm.radius.max(0.75) + extra).min(3.5),
        });
    }
    out
}

impl EventRun {
    /// Paths of live mesh particles that have not been uploaded yet.
    pub fn pending_fx_meshes(&self) -> Vec<String> {
        let mut out = Vec::new();
        for m in self.fx.mesh_instances() {
            if !self.fx_models.contains_key(&m.path) && !out.contains(&m.path) {
                out.push(m.path);
            }
        }
        for path in self
            .abil
            .shields
            .values()
            .map(|s| s.model.as_str())
            .chain(self.abil.visuals.values().map(|v| v.model.as_str()))
        {
            if !path.is_empty() && !self.fx_models.contains_key(path) && !out.iter().any(|p| p == path)
            {
                out.push(path.to_string());
            }
        }
        out
    }

    pub fn store_fx_mesh(&mut self, path: String, model: Option<XModel>) {
        self.fx_models.insert(path, model);
    }

    /// Clip for kart `id`: countdown intro, results outro, spin dizzy, active ability powerup, otherwise the race idle.
    pub fn pilot_gesture(&self, id: usize) -> crate::pilotanim::PilotGesture {
        use crate::pilotanim::PilotGesture;
        if self.stage == Stage::Countdown {
            return PilotGesture::Intro;
        }
        if self.stage == Stage::Results {
            let place = self.rs.cars.get(id).map(|c| c.position).unwrap_or(0);
            return if place == 1 {
                PilotGesture::OutroWin
            } else {
                PilotGesture::OutroLose
            };
        }
        if self
            .abil
            .spins
            .get(id)
            .and_then(|s| *s)
            .is_some_and(|s| s.left > 0.0)
        {
            return PilotGesture::Dizzy;
        }
        let active = if id == 0 {
            self.extras.ability.is_active()
        } else {
            self.abil
                .slots
                .get(id)
                .and_then(|s| s.as_ref())
                .is_some_and(|s| s.is_active())
        };
        if active {
            PilotGesture::Powerup
        } else {
            PilotGesture::Drive
        }
    }

    /// Skin every AI driver for this frame. The player's bird lives on `DriveAssets::full`.
    pub fn pose_ai_pilots(&mut self, scene: &Scene3d, queue: &wgpu::Queue, now: f32) {
        let plan: Vec<_> = (0..self.ai.len())
            .map(|i| {
                let id = self.ai[i].id;
                let steer = self.ai[i].car.steer_angle();
                let sling = self.ai[i].in_sling;
                (steer, sling, self.pilot_gesture(id))
            })
            .collect();
        for (a, (steer, sling, gesture)) in self.ai.iter_mut().zip(plan) {
            if let Some(k) = a.model.as_mut() {
                k.pose_pilot_gesture(scene, queue, now, steer, sling, gesture);
            }
        }
    }

    /// Builds the whole event: rules, grid, AI karts, items, mode.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        scene: &mut Scene3d,
        assets: &mut DriveAssets,
        assets_dir: &Path,
        track: &TrackWorld,
        event_xml: &str,
        file_stem: &str,
        campaign_index: Option<usize>,
        meta: Option<&Meta>,
        autopilot: bool,
    ) -> Result<EventRun, String> {
        let root = assets_dir
            .parent()
            .ok_or("no parent folder")?
            .join("assets292");
        let cfg = RulesConfig::load(&root)?;
        let ev = rr::EventDef::parse(event_xml)?;
        let mode = ev.mode;
        if matches!(mode, GameMode::Unknown) {
            return Err("Unknown game mode in event definition".into());
        }
        let rtrack = RaceTrack::from_stm(&track.stm.pvs, &track.track_xml, Some(&ev));
        let main = rtrack.main_line().ok_or("the track has no race line")?;

        // the player's kart from the profile (model folder, spec, mods) - one profile for everything
        let (kart_id, kart_cc, mods, folder) = match meta {
            Some(m) => {
                let id = m.profile.selected_kart.clone();
                let view = m.kart_view(&id);
                let folder = view
                    .as_ref()
                    .map(|v| kart_folder_candidates(&v.visual_model))
                    .unwrap_or_default();
                let ms = m.mod_spec(&id);
                (
                    id.clone(),
                    m.kart_cc(&id),
                    Some(CModSpec {
                        grip: ms.grip,
                        fragility: ms.fragility,
                        thrust: ms.thrust,
                        drag: ms.drag,
                        sliding_ang_vel: ms.sliding_ang_vel,
                        min_speed: ms.min_speed,
                    }),
                    folder,
                )
            }
            None => ("SSKM".to_string(), 54, None, Vec::new()),
        };
        let mut found_kart = false;
        for f in &folder {
            if assets.select_folder(scene, assets_dir, f) {
                found_kart = true;
                break;
            }
        }
        if !folder.is_empty() && !found_kart {
            eprintln!(
                "event: kart folder {} not found, keeping {}",
                folder.join(" / "),
                assets.folders[assets.index]
            );
        }
        let player_folder = assets.folders[assets.index].clone();
        let player_spec = drive::build_car_spec_with(assets_dir, &player_folder, mods)?;

        // difficulty adjust / cc
        let event_index_row = cfg.events.event_index_for_file(file_stem);
        let event_cc = event_index_row
            .and_then(|i| cfg.events.campaign_event(i))
            .map(|c| c.campaign_cc)
            .unwrap_or(kart_cc);
        let adj = cfg.economy.difficulty_adjust_enum(event_cc, kart_cc);
        let kart_count = ev
            .kart_count
            .filter(|n| *n > 0)
            .map(|n| n as usize)
            // UNRESOLVED: the default when `kartcount` is absent (CGame+0x31b8) was not read; solo modes get 1, a boss battle 2, others 4
            .unwrap_or(match mode {
                GameMode::TimeAttack | GameMode::Slalom | GameMode::Jenga => 1,
                GameMode::BossBattle | GameMode::BossFruitRush | GameMode::Versus | GameMode::Lmr => 2,
                GameMode::Tmr => 6,
                _ => 4,
            });
        let ai_range = cfg
            .events
            .ai_skill_range(event_index_row, mode, &cfg.economy);
        let economy = cfg.economy.clone();
        let tweaks = AiTweaks::default();
        let mut rs = RaceState::from_event(ev.clone(), rtrack, cfg, kart_count, adj);
        rs.bind_campaign_event(file_stem);
        rs.score_inputs.kart_cc = kart_cc;
        if let (Some(m), Some(i)) = (meta, campaign_index) {
            rs.stars_before = m
                .profile
                .campaign
                .get(i)
                .map(|c| c.best_stars.max(0) as u8)
                .unwrap_or(0);
        }
        rs.cars[0].is_player = true;
        rs.cars[0].is_local = true;

        // grid slots (CCar::Respawn(slot): slot 1 = the local player)
        let radii = vec![1.2f32; kart_count];
        let grid = rs.grid(main, &radii);
        let mut slot_pose = Vec::new();
        for g in &grid {
            let pose = match g {
                Some((_, _, point, dir)) => grid_pose(track, *point, *dir),
                None => track
                    .start
                    .map(|(p, d)| (p, d.x.atan2(d.z)))
                    .ok_or("no start pose")?,
            };
            slot_pose.push(pose);
        }
        let player = Drive::new_with_spec(
            assets,
            player_spec.clone(),
            Some(slot_pose[0]),
            Some(&track.ground as &dyn crate::carsim::Ground),
        );
        {
            let pos: Vec<Vec3> = slot_pose.iter().map(|p| p.0).collect();
            rs.reset_trackers(&pos);
        }

        // AI karts: roster choice is mine (original: CGameMode::GetAICharacter, not ported)
        let mut rng = rr::Rng::new(
            0x5eed_0000 ^ (campaign_index.unwrap_or(0) as u32).wrapping_mul(2654435761),
        );
        let mut roster: Vec<String> = [
            "kart_yellowrocket_upgrade1",
            "kart_bluebird_upgrade1",
            "kart_pink_upgrade1",
            "kart_black_upgrade1",
            "kart_red_upgrade1",
            "kart_helmetpig_upgrade1",
            "kart_white_upgrade1",
            "kart_orange_upgrade1",
            "kart_green_upgrade1",
            "kart_moustache_upgrade1",
            "kart_terrence_upgrade1",
            "kart_kingpig_upgrade1",
        ]
        .iter()
        .map(|s| s.to_string())
        .filter(|f| *f != player_folder && assets.folders.contains(f))
        .collect();
        if roster.is_empty() {
            roster.push(player_folder.clone());
        }
        // boss battles: the boss file names the kart, the pilot and the boss weapons (`CGameModeBossBattle::GetAIKart / GetAICharacter`)
        let boss_def: Option<(crate::modes::boss::BossDef, String)> =
            if matches!(mode, GameMode::BossBattle | GameMode::BossFruitRush) {
                crate::modes::boss::BossEventDef::from_xml(event_xml)
                    .ok()
                    .and_then(|d| {
                        let def = crate::modes::boss::BossDef::load(&root, d.bosslevel).ok()?;
                        let xml = std::fs::read_to_string(crate::modes::boss::BossDef::path(
                            &root,
                            d.bosslevel,
                        ))
                        .ok()?;
                        Some((def, xml))
                    })
            } else {
                None
            };
        let mut ai_chars: Vec<(usize, String, bool)> = Vec::new();
        let grip = |_: i32| 1.0f32;
        let mut ai_karts = Vec::new();
        for id in 1..kart_count {
            let boss = matches!(mode, GameMode::BossBattle | GameMode::BossFruitRush);
            let folder = match (&boss_def, boss) {
                (Some((def, _)), true) => {
                    let base = def
                        .kart_name_string_id
                        .trim_start_matches("KART_")
                        .to_ascii_lowercase();
                    [
                        format!("kart_{base}_upgrade{}", def.kart_upgrade_level),
                        format!("kart_{base}_upgrade1"),
                    ]
                    .into_iter()
                    .find(|f| assets.folders.contains(f))
                    .unwrap_or_else(|| "kart_kingpig_upgrade1".to_string())
                }
                (None, true) => "kart_kingpig_upgrade1".to_string(),
                _ => roster[(id - 1) % roster.len()].clone(),
            };
            let folder = if assets.folders.contains(&folder) {
                folder
            } else {
                roster[0].clone()
            };
            let ai_char = match (&boss_def, boss) {
                (Some((def, _)), true) => def.pilot_name.clone(),
                _ => character_of_kart_folder(&folder).to_string(),
            };
            ai_chars.push((id, ai_char.clone(), boss));
            let model = assets.load_other_kart(scene, assets_dir, &folder);
            // UNRESOLVED: the AI karts' mods (CGame::AddAI) - they use the player's ratios here
            let spec = drive::build_car_spec_with(assets_dir, &folder, mods)
                .unwrap_or_else(|_| player_spec.clone());
            let hubs = model.as_ref().map(DriveAssets::hubs_of).unwrap_or_else(|| {
                [
                    Vec3::new(0.6, 0.27, 0.78),
                    Vec3::new(-0.6, 0.27, 0.78),
                    Vec3::new(-0.65, 0.35, -0.79),
                    Vec3::new(0.65, 0.35, -0.79),
                ]
            });
            let pose = slot_pose[id];
            let mut car =
                CarSim::new_on_ground(spec.clone(), &hubs, pose.0.x, pose.0.z, pose.0.y, pose.1);
            drive::snap_car_to_ground(&mut car, pose, &track.ground);
            let skill = crate::raceai::ai_skill(&economy, adj, ai_range, &mut rng);
            let catchup = crate::raceai::catchup_enabled(
                mode,
                &economy,
                adj,
                event_index_row
                    .and_then(|i| rs.cfg.events.campaign_event(i))
                    .map(|c| c.disable_catchup),
            );
            let strength = crate::raceai::catchup_strength(id - 1, &mut rng);
            let spline = rs.track.pick_ai_spline(skill, &mut rng);
            let spline = if spline >= 0 { spline as usize } else { main };
            rs.set_ai_spline(id, spline);
            let ai = RaceAi::new(
                AiParams {
                    skill,
                    boss,
                    catchup,
                    catchup_strength: strength,
                    spline_id: spline,
                    seed: rng.next_u32(),
                    personality: crate::raceai::AiPersonality::for_character(&ai_char, boss),
                },
                &rs.track,
                spec_ai(&spec),
                &tweaks,
                &grip,
            );
            ai_karts.push(AiKart {
                id,
                character: ai_char,
                name: folder
                    .trim_start_matches("kart_")
                    .split('_')
                    .next()
                    .unwrap_or("AI")
                    .to_uppercase(),
                car,
                model,
                ai,
                in_sling: true,
                sling_offset: Vec3::ZERO,
                wheel_spin: 0.0,
                air_time: 0.0,
                grid: pose,
                boss,
                off_world: 0.0,
                pad_boost: false,
                bumped_by_player_timer: 0.0,
            });
        }
        {
            let pos: Vec<Vec3> = slot_pose.iter().map(|p| p.0).collect();
            rs.reset_trackers(&pos);
        }

        // items on the real track
        let mut items = ItemWorld::build_with_assets(event_xml, &track.stm, Some(&root))?;
        items.replace_markers(0x1234 ^ campaign_index.unwrap_or(0) as u32, 0);
        if matches!(mode, GameMode::SeedRush | GameMode::BossFruitRush) {
            items.token_goal = Some(rs.cars[0].fruit_target.max(0) as u32);
        }
        let mut item_models: HashMap<String, Option<XModel>> = HashMap::new();
        for need in items.required_models() {
            let m = assets.load_xmodel(scene, assets_dir, &format!("pak/{}", need.model));
            item_models.insert(need.model.clone(), m);
        }
        // models of the objects the abilities spawn at run time (smackables that are not on the track)
        for name in abilityrun::ABILITY_OBJECT_MODELS {
            let need = items.smackable_model_need(name);
            if !item_models.contains_key(&need.model) {
                let m = assets.load_xmodel(scene, assets_dir, &format!("pak/{}", need.model));
                item_models.insert(need.model.clone(), m);
            }
        }

        // mode object (modes/*); racerules stays the authority for the finish, score and stars (except Jenga)
        let (mode_obj, mut mode_note) = build_mode(
            event_xml,
            &rs,
            kart_count,
            kart_cc,
            event_cc,
            campaign_index,
            &root,
            &economy,
        );
        let jenga = if mode == GameMode::Jenga {
            let def = crate::modes::jenga::JengaEventDef::from_xml(event_xml).unwrap_or_else(|_| {
                crate::modes::jenga::JengaEventDef {
                    environment: String::new(),
                    character: "red".into(),
                    difficulty_level: ev.difficulty.level,
                    stars: ev.stars,
                }
            });
            let helper_refs: Vec<(&str, Vec3)> = track
                .stm
                .pvs
                .helpers
                .iter()
                .map(|h| {
                    (
                        h.name.as_str(),
                        Vec3::new(h.matrix[12], h.matrix[13], h.matrix[14]),
                    )
                })
                .collect();
            let mut tower = crate::modes::jenga::TowerBounds::from_helpers(&helper_refs);
            // Spawn any Jenga tower blocks placed as track.stm helpers.
            for h in &track.stm.pvs.helpers {
                if let Some(tid) = crate::modes::jenga::type_id_from_name(&h.name) {
                    let mat = Mat4::from_cols_array(&h.matrix);
                    items.spawn_smackable(tid as u32, mat);
                }
            }
            // If the shipped track.stm has no embedded tower helpers, construct an authentic
            // multi-story Jenga block + TNT + Pirate Pig tower at the landing zone past the ramp!
            let has_jenga_blocks = items
                .smackables
                .iter()
                .any(|s| crate::modes::jenga::block_index(s.type_id as i32).is_some());
            if !has_jenga_blocks {
                let (base, fwd, right) = if tower.min.x <= tower.max.x {
                    (
                        Vec3::new(tower.centre.x, tower.min.y, tower.centre.z),
                        Vec3::NEG_Z,
                        Vec3::X,
                    )
                } else {
                    let sp = &rs.track.splines[main];
                    let end = sp.nodes.last().unwrap_or(&sp.nodes[0]);
                    let p = end.pos + end.dir * 26.0;
                    use crate::carsim::Ground;
                    let (gy, _) = track.ground.height_normal(p + Vec3::Y * 40.0);
                    let y = if gy > -1.0e3 { gy } else { end.pos.y };
                    (Vec3::new(p.x, y, p.z), end.dir, end.side)
                };
                // 3-tier destructible Jenga tower: stone/wood base, glass+TNT mid, Pirate Pigs perched on top
                let layout: &[(i32, f32, f32, f32)] = &[
                    (0x2d, -3.2, 1.5, 0.0),  // stone 3m
                    (0x2f, 0.0, 1.5, 0.0),   // wood 3m
                    (0x2d, 3.2, 1.5, 0.0),   // stone 3m
                    (0x2f, -3.2, 1.5, 3.2),  // wood 3m
                    (0x30, 0.0, 1.5, 3.2),   // TNT 3m (8000 pts!)
                    (0x2f, 3.2, 1.5, 3.2),   // wood 3m
                    (0x2e, -3.2, 4.6, 0.0),  // glass 3m
                    (0x32, 0.0, 4.6, 0.0),   // PiratePig1 (5000 pts!)
                    (0x2e, 3.2, 4.6, 0.0),   // glass 3m
                    (0x2f, -1.8, 4.6, 3.2),  // wood 3m
                    (0x33, 1.8, 4.6, 3.2),   // PiratePig2 (5000 pts!)
                    (0x32, 0.0, 7.7, 1.6),   // top PiratePig1 (5000 pts!)
                ];
                for &(tid, sx, sy, sz) in layout {
                    let wp = base + right * sx + Vec3::Y * sy + fwd * sz;
                    let idx = items.spawn_smackable(tid as u32, Mat4::from_translation(wp));
                    // Keep tower blocks steady until the kart or blast hits them.
                    items.smackables[idx].asleep = true;
                    items.smackables[idx].no_gravity = true;
                }
            }
            // Preload 3D models for every Jenga block/pig/TNT type spawned above.
            for &name in &crate::modes::jenga::BLOCK_TYPE_NAMES {
                let need = items.smackable_model_need(name);
                if !item_models.contains_key(&need.model) {
                    let m = assets.load_xmodel(scene, assets_dir, &format!("pak/{}", need.model));
                    item_models.insert(need.model.clone(), m);
                }
            }
            let blocks: Vec<crate::modes::jenga::JengaBlock> = items
                .smackables
                .iter()
                .filter(|s| crate::modes::jenga::block_index(s.type_id as i32).is_some())
                .map(|s| crate::modes::jenga::JengaBlock {
                    type_id: s.type_id as i32,
                    pos: s.center(),
                    radius: s.radius.max(1.0),
                    active: !s.asleep && s.state != crate::items::smackables::SmackState::Smashed,
                })
                .collect();
            if tower.min.x > tower.max.x && !blocks.is_empty() {
                let mut bmin = Vec3::splat(f32::MAX);
                let mut bmax = Vec3::splat(f32::MIN);
                for b in &blocks {
                    bmin = bmin.min(b.pos - Vec3::splat(b.radius));
                    bmax = bmax.max(b.pos + Vec3::splat(b.radius));
                }
                let centre = (bmin + bmax) * 0.5;
                tower = crate::modes::jenga::TowerBounds {
                    min: bmin,
                    max: bmax,
                    centre,
                    half: bmax - centre,
                    plane1: Vec3::new(bmin.x, bmin.y, bmin.z + 25.0),
                    plane2: Vec3::new(bmin.x, bmin.y, bmin.z + 10.0),
                    plane_normal: Vec3::new(0.0, 0.0, 1.0),
                };
            }
            let mut jm = crate::modes::jenga::JengaMode::new(def, tower);
            jm.initialise_counts(&blocks);
            jm.blocks = blocks;
            mode_note = format!(
                "modes/jenga ({} tries, {} tracked blocks)",
                jm.tries,
                jm.blocks.len()
            );
            Some(jm)
        } else {
            None
        };

        let character = TEST_CHARACTER
            .lock()
            .ok()
            .and_then(|c| c.clone())
            .or_else(|| {
                meta.map(|m| m.profile.selected_character.clone())
                    .filter(|c| !c.is_empty())
            })
            .unwrap_or_else(|| character_of_kart_folder(&player_folder).to_string());
        let level = meta
            .map(|m| m.mod_spec(&kart_id).character_level_ratio)
            .unwrap_or(0.0);
        let extras = PlayerExtras::new(&root, &character, player_spec.m_fFragility, level);
        let mut abil = AbilityHost::new(kart_count, extras.economy.clone());
        abil.add_meshes(scene);
        abil.chars[0] = crate::eventextras::character_file_indexed(&root, &character)
            .map(|(_, i)| i)
            .unwrap_or(0);
        abil.names[0] = extras.ability_name.clone();
        for (id, ch, boss) in &ai_chars {
            let boss_xml = if *boss {
                boss_def.as_ref().map(|(_, x)| x.as_str())
            } else {
                None
            };
            let (slot, name, cidx, bmap) =
                crate::eventextras::build_ability_slot(&root, ch, level, false, boss_xml);
            abil.install(*id, slot, name, cidx, bmap, player_spec.m_fFragility);
        }
        let player_ai = if autopilot {
            Some(RaceAi::new(
                AiParams {
                    skill: 0.1,
                    boss: false,
                    catchup: false,
                    catchup_strength: 0.0,
                    spline_id: main,
                    seed: 99,
                    personality: crate::raceai::AiPersonality::for_character(&character, false),
                },
                &rs.track,
                spec_ai(&player_spec),
                &tweaks,
                &grip,
            ))
        } else {
            None
        };
        let mut fx = crate::particles::ParticleSystem::new(crate::particles::EffectLib::load(&root));
        let ambient = crate::particles::track_ambient(&root, &track.name);
        fx.lib.add_names(&ambient);
        let fx_ambient = ambient
            .iter()
            .filter_map(|e| {
                let p = crate::particles::placed_effect_pos(e, |name| {
                    track.stm.pvs.helpers.iter().find_map(|h| {
                        if h.name.eq_ignore_ascii_case(name) {
                            Some(Mat4::from_cols_array(&h.matrix).transform_point3(Vec3::ZERO))
                        } else {
                            None
                        }
                    })
                })?;
                Some((p, e.radius, e.name.clone(), None))
            })
            .collect();
        let fx_feathers = crate::particles::launch_feathers(&root, &extras.character);
        let mut run = EventRun {
            fx,
            fx_models: HashMap::new(),
            fx_ambient,
            fx_follow: Vec::new(),
            fx_prev_phase: None,
            fx_feathers,
            fx_drift: None,
            fx_slip: None,
            fx_dust_timer: 0.0,
            fx_finish_fired: false,
            skids: Vec::new(),
            skid_timer: 0.0,
            rs,
            stage: Stage::Racing,
            paused: false,
            stage_time: 0.0,
            player,
            ai: ai_karts,
            items,
            item_models,
            props: crate::propanim::load_track_props(scene, assets, assets_dir, track),
            mode: mode_obj,
            jenga,
            jenga_pilot_timer: 0.0,
            player_grid: slot_pose[0],
            mode_note,
            mode_timer: None,
            campaign_index,
            event_name: if ev.title.is_empty() {
                ev.tag.clone()
            } else {
                ev.title.clone()
            },
            coins: 0,
            boost_pad: false,
            autopilot,
            player_ai,
            summary: None,
            extras,
            abil,
            test_ability_at: None,
            results_applied: false,
            sounds: Vec::new(),
            cam_behind_mod: 0.0,
            cam_behind_timer: 0.0,
            collision_sfx_cd: 0.0,
            top_speed_time: 0.0,
            accel_time: 0.0,
            min_speed: player_spec.m_fMinDesiredSpeed,
            finish_banner: 0.0,
            log: Vec::new(),
            wheel_aspect: 1.0,
            dbg_t: 0.0,
            off_world: 0.0,
            rng: rr::Rng::new(7),
            style_score: 0,
            style_popups: Vec::new(),
            scrape_style_cd: 0.0,
            ram_style_cd: 0.0,
            crown: None,
        };
        run.log.push(format!(
            "event {} [{file_stem}] ({:?}): stars {:?}, kart {} (profile {kart_id}, mods {mods:?}), {} karts, cc {event_cc}/{kart_cc}, difficulty adjust {adj}, {} items, mode: {}",
            run.event_name,
            mode,
            run.rs.event.stars,
            player_folder,
            kart_count,
            run.items.items.len(),
            run.mode_note
        ));
        let begin = run.rs.begin_grid();
        let _ = begin;
        Ok(run)
    }

    pub fn ai_count(&self) -> usize {
        self.ai.len()
    }

    /// Award v1 style / aggression bonus points (`RAM!`, `SCRAPE!`, `OPPONENT TRASHED!`, `CROWN STOLEN!`)
    /// with a floating animated HUD popup.
    pub fn award_style(&mut self, label: &str, points: i32, color: [f32; 3]) {
        self.style_score += points;
        self.style_popups.push(StylePopup {
            label: label.to_string(),
            points,
            color,
            age: 0.0,
            max_age: 1.75,
        });
        if self.style_popups.len() > 5 {
            self.style_popups.remove(0);
        }
    }

    /// Activates the revived cut Rovio mode **`CAPTURE THE CROWN!`** on this event run:
    /// uploads the 3D Golden Crown mesh, places it on the lead opponent (or player if solo),
    /// and updates the event display name & mode subtitle.
    pub fn enable_crown_mode(&mut self, scene: &mut Scene3d) {
        let mesh = scene.upload_mesh(&crate::models::golden_crown());
        let total = 1 + self.ai.len();
        let start_holder = if self.ai.is_empty() { 0 } else { 1 };
        self.crown = Some(CrownState {
            holder: start_holder,
            player_hold_s: 0.0,
            hold_times: vec![0.0; total],
            transfer_cd: 0.0,
            steals: 0,
            mesh,
            spin: 0.0,
            sparkle_cd: 0.0,
        });
        self.event_name = format!("CAPTURE THE CROWN — {}", self.event_name);
        self.mode_note = "CAPTURE THE CROWN! Ram the holder to steal the Golden Crown!".into();
    }

    pub fn is_crown_mode(&self) -> bool {
        self.crown.is_some()
    }

    fn player_obs(&self) -> KartObs {
        let car = &self.player.car;
        let mut k = KartObs::new(0, car.rb.pos);
        k.vel = car.rb.vel;
        k.forward = car.forward();
        k.speed = car.speed();
        k.is_player = true;
        k.is_local = true;
        let c = &self.rs.cars[0];
        k.running = c.running && !c.race_completed;
        k.launched = self.player.phase == drive::Phase::Driving;
        k.in_slingshot = self.player.phase == drive::Phase::Slingshot;
        k.fruit = self.items.fruit_count as i32;
        k
    }

    fn kart_obs_ai(&self, a: &AiKart) -> KartObs {
        let mut k = KartObs::new(a.id, a.car.rb.pos);
        k.vel = a.car.rb.vel;
        k.forward = a.car.forward();
        k.speed = a.car.speed();
        let c = &self.rs.cars[a.id];
        k.running = c.running && !c.race_completed;
        k.launched = !a.in_sling;
        k.in_slingshot = a.in_sling;
        k
    }

    fn car_obs(
        &self,
        car: &CarSim,
        id: usize,
        in_sling: bool,
        offset: Vec3,
        air: f32,
        is_player: bool,
        bumped_by_player: bool,
    ) -> CarObs {
        let (_, up, _) = car.rb.axes();
        let forward = car.forward();
        let right = forward.cross(up).normalize_or_zero();
        let c = &self.rs.cars[id];
        let (sid, spos) = (c.tracker.spline_id, c.tracker.pos);
        let lateral = self
            .rs
            .track
            .splines
            .get(sid)
            .map(|s| s.lateral_offset(spos, car.rb.pos))
            .unwrap_or(0.0);
        CarObs {
            pos: car.rb.pos,
            vel: car.rb.vel,
            forward,
            right,
            up,
            orientation: car.rb.rot,
            ang_vel: car.rb.ang_vel,
            speed: car.speed(),
            forward_speed: car.forward_speed(),
            steer_angle: car.steer_angle(),
            air_time: air,
            wheels_on_ground: car.wheels_on_ground() as i32,
            in_slingshot: in_sling,
            running: c.running && !c.race_completed,
            pilot_detached: false,
            is_competitor: true,
            is_player,
            radius: 1.2,
            bumped_by_player,
            spline_id: sid,
            spline_pos: spos,
            lateral,
            slingshot_axes: if in_sling {
                Some([-right, up, -forward])
            } else {
                None
            },
            slingshot_offset: offset,
            ability: None,
        }
    }

    /// The player's kart as `abilities.rs` / `damage.rs` / `powerups.rs` see it.
    fn player_kart_state(&self) -> ModeKart {
        let car = &self.player.car;
        let (_, up, _) = car.rb.axes();
        let c = &self.rs.cars[0];
        ModeKart {
            id: 0,
            is_player: true,
            character: 0,
            pos: car.rb.pos,
            forward: car.forward(),
            up,
            velocity: car.rb.vel,
            speed: car.speed(),
            wheels_on_ground: car.wheels_on_ground() as u32,
            race_position: c.position.max(0) as u32,
            spline_distance: c.tracker.distance_from_start(&self.rs.track),
            lap: 0,
            race_time: c.time_s,
        }
    }

    /// The ability button (`CCar::TriggerAbility`): only while driving.
    pub fn trigger_ability(&mut self) {
        if self.paused
            || self.stage != Stage::Racing
            || self.player.phase != drive::Phase::Driving
            || self.rs.cars[0].race_completed
        {
            return;
        }
        let _ = self.trigger_car(0, None);
    }

    /// Test aid: the power-up is chosen before the race (the original takes it from the shop selection).
    pub fn choose_powerup(&mut self, p: crate::powerups::EPowerup) {
        self.extras.activate_powerup(p);
        self.player.car.launch.power_up_scale = Some(self.extras.launch_scale());
        self.log.push(format!("power-up chosen: {p:?}"));
    }

    /// Interactive pre-race power-up toggle (1: KingSling, 2: AutoRepair, 3: SpeedBooster)
    /// while on the slingshot/grid before launch.
    pub fn toggle_powerup(&mut self, p: crate::powerups::EPowerup) {
        if self.player.phase == drive::Phase::Driving {
            return;
        }
        let on = self.extras.toggle_powerup(p);
        self.player.car.launch.power_up_scale = Some(self.extras.launch_scale());
        self.sounds.push(if on {
            "ABY_ui_button_click".into()
        } else {
            "ABY_ui_button_back".into()
        });
    }

    /// Player position in the race (1 = leading).
    pub fn position(&self) -> i32 {
        self.rs.cars[0].position
    }

    pub fn kart_count(&self) -> usize {
        self.rs.cars.len()
    }

    /// Respawn on the race line (`CCar::Respawn(-1)` analogue; counts as a death for the score).
    pub fn respawn_player(&mut self, track: &TrackWorld) {
        if self.stage != Stage::Racing || self.player.phase != drive::Phase::Driving {
            return;
        }
        let c = &self.rs.cars[0];
        let Some(s) = self.rs.track.splines.get(c.tracker.spline_id) else {
            return;
        };
        let (point, dir) = s.info(c.tracker.pos, 0.0);
        let pose = grid_pose(track, point, dir);
        self.player.respawn_on(pose, &track.ground, 18.0);
        self.spawn_fx("KartRespawn", Some(0), Vec3::ZERO);
        self.sounds.push("ABY_general_respawn".into());
        self.rs.score_inputs.deaths += 1;
        self.log.push(format!(
            "player respawned at spline {:.1} (deaths {})",
            self.rs.cars[0].tracker.pos, self.rs.score_inputs.deaths
        ));
    }

    // ------------------------------------------------------------------------------------------------ per frame

    pub fn update(&mut self, dt: f32, keys: &Keys, track: &TrackWorld) {
        if self.paused {
            return;
        }
        let dt = dt.min(0.1) * self.abil.time_scale();
        self.stage_time += dt;
        self.update_fx(dt, track);
        match self.stage {
            Stage::Countdown => {
                // karts held on the grid; the player's camera settles
                self.player.update(dt, &Keys::default(), &track.ground);
                let t = self.stage_time;
                if t >= COUNTDOWN_SECONDS {
                    let _ = self.rs.go();
                    self.stage = Stage::Racing;
                    self.stage_time = 0.0;
                }
                return;
            }
            Stage::Results => {
                self.player.update(dt, &Keys::default(), &track.ground);
                return;
            }
            _ => {}
        }
        let started = self.player.phase == drive::Phase::Driving;
        // single player start (CGame::ShouldDoCountdownStart is false): the grid holds until the local player lets go of the slingshot
        if started && self.rs.phase == rr::Phase::Grid {
            let _ = self.rs.go();
        }
        if let Some(t) = self.test_ability_at {
            if self.rs.clock_s >= t {
                self.test_ability_at = None;
                self.trigger_ability();
            }
        }
        if self.autopilot {
            self.dbg_t += dt;
            if self.dbg_t >= 2.0 {
                self.dbg_t = 0.0;
                let c = &self.rs.cars[0];
                let lat = self
                    .rs
                    .track
                    .splines
                    .get(c.tracker.spline_id)
                    .map(|s| s.lateral_offset(c.tracker.pos, self.player.pos()))
                    .unwrap_or(0.0);
                self.log.push(format!("t={:.0}s [boost {} ability_active {} charged {:.2} damage {:.2} hits {}] player pos {:.0},{:.0},{:.0} speed {:.1} spline {}:{:.1} lateral {:.1} wheels {} phase {:?}", self.rs.clock_s, self.extras.boost, self.extras.ability.is_active(), self.extras.ability.charged_fraction_cache, self.extras.damage_level(), self.extras.hits, self.player.pos().x, self.player.pos().y, self.player.pos().z, self.player.speed(), c.tracker.spline_id, c.tracker.pos, lat, self.player.car.wheels_on_ground(), self.player.phase));
                if let Some(a) = self.ai.first() {
                    let c = &self.rs.cars[a.id];
                    let lat = self
                        .rs
                        .track
                        .splines
                        .get(c.tracker.spline_id)
                        .map(|s| s.lateral_offset(c.tracker.pos, a.car.rb.pos))
                        .unwrap_or(0.0);
                    self.log.push(format!("t={:.0}s ai1 pos {:.0},{:.0},{:.0} speed {:.1} spline {}:{:.1} lateral {:.1} sling {}", self.rs.clock_s, a.car.rb.pos.x, a.car.rb.pos.y, a.car.rb.pos.z, a.car.speed(), c.tracker.spline_id, c.tracker.pos, lat, a.in_sling));
                }
            }
        }

        // ---- the player
        if self.autopilot && self.player.phase == drive::Phase::Slingshot && self.stage_time > 0.4 {
            self.player.launch_with(0.9);
        }
        let player_done = self.rs.cars[0].race_completed;
        if self.player.phase == drive::Phase::Driving {
            // direction of the race spline at the car (`CarInput::track_direction`): the real spline node, not a guess
            let c = &self.rs.cars[0];
            if let Some(s) = self.rs.track.splines.get(c.tracker.spline_id) {
                self.player.track_dir =
                    Some(s.nodes[(c.tracker.pos as usize).min(s.count() - 1)].dir);
            }
            if player_done {
                // finished: brake to a stop (NOT original: the original hands the kart to the AI)
                self.player.auto_steer = Some(0.0);
                self.player.auto_brake = Some(1.0);
            } else if self.autopilot {
                // test aid: the ported CRaceAI drives the player's kart (the same driver the opponents use)
                let obs = self.car_obs(&self.player.car, 0, false, Vec3::ZERO, 0.0, false, false);
                let eco = self.rs.cfg.economy.clone();
                let grip = |_: i32| 1.0f32;
                let targets = ai_item_targets(&self.items, self.rs.mode);
                let obstacles = ai_item_obstacles(&self.items);
                let ctx = AiCtx {
                    phase: self.rs.phase,
                    mode: self.rs.mode,
                    episode: self.rs.score_inputs.episode,
                    race_clock_s: self.rs.clock_s,
                    human_count: 1,
                    countdown_time: 0.0,
                    countdown_go_time: 0.0,
                    player: None,
                    neighbors: &[],
                    obstacles: &obstacles,
                    targets: &targets,
                    tweaks: AiTweaks::default(),
                    economy: &eco,
                    grip_scale: &grip,
                };
                let mut want_respawn = false;
                if let Some(ai) = self.player_ai.as_mut() {
                    let out = ai.update(dt, &obs, &self.rs.track, &ctx);
                    want_respawn = out.respawn;
                    self.player.auto_steer = Some(-out.input.steer);
                    self.player.auto_brake = Some(out.input.brake);
                    for (a, b) in &out.accelerations {
                        self.player.car.apply_acceleration(*a, *b);
                    }
                }
                if want_respawn {
                    // `CRaceAI` stuck detection (the autopilot only; a human uses the R key)
                    self.respawn_player(track);
                }
            }
        }
        let _ = started;
        self.collision_sfx_cd = (self.collision_sfx_cd - dt).max(0.0);
        if self.cam_behind_timer > 0.0 {
            self.cam_behind_timer = (self.cam_behind_timer - dt).max(0.0);
        }
        let abil_cam = (self.cam_behind_timer > 0.0).then_some(self.cam_behind_mod);
        let boost_cam = self.extras.speed_boost_cam_behind(self.player.speed());
        self.player.cam_behind_boost = match (abil_cam, boost_cam) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let keys = if player_done { Keys::default() } else { *keys };
        self.player.pad_boost = self.boost_pad;
        self.player.boost = self.extras.boost;
        self.player.steer_mul = self.extras.steer_multiplier;
        self.player.cam_impact_shake = self.extras.bodywork.cam_shake_mod();
        self.player.update(dt, &keys, &track.ground);
        if self.player.phase == drive::Phase::Driving {
            let kart = self.player_kart_state();
            let wear: f32 = self
                .player
                .car
                .wheels
                .iter()
                .filter(|w| w.on_ground)
                .map(|w| crate::carsim::phys_material(w.material).wear_rate[0])
                .sum();
            let pu_fx = self
                .extras
                .update(dt, &kart, &mut self.player.car, wear, false);
            if !pu_fx.is_empty() {
                self.apply_effects(0, pu_fx, dt);
            }
        }
        if self.player.phase == drive::Phase::Driving && !player_done {
            use crate::carsim::Ground;
            self.off_world = if track.ground.height_normal(self.player.pos()).0 < -1.0e3 {
                self.off_world + dt
            } else {
                0.0
            };
            if self.off_world > 1.5 {
                self.off_world = 0.0;
                self.respawn_player(track);
            }
        }
        // score telemetry (CScoreCounterTopSpeed / Acceleration inputs)
        if self.player.phase == drive::Phase::Driving && !player_done {
            if self.player.speed() >= self.min_speed * self.rs.cfg.score.top_speed_threshold {
                self.top_speed_time += dt;
            }
            if !keys.down {
                self.accel_time += dt;
            }
        }
        self.rs.score_inputs.top_speed_seconds = self.top_speed_time;
        self.rs.score_inputs.accel_seconds = self.accel_time;

        // ---- the AI karts
        self.update_ai(dt, track);

        // ---- chassis-to-chassis kart collisions & spline guardrail wall deflection
        self.scrape_style_cd = (self.scrape_style_cd - dt).max(0.0);
        self.ram_style_cd = (self.ram_style_cd - dt).max(0.0);
        for p in &mut self.style_popups {
            p.age += dt;
        }
        self.style_popups.retain(|p| p.age < p.max_age);
        self.resolve_kart_collisions(dt);
        self.resolve_wall_contacts();

        // ---- CAPTURE THE CROWN! hold clock, spin & golden trail sparkles
        let mut crown_sparkle: Option<Vec3> = None;
        if let Some(c) = self.crown.as_mut() {
            c.spin = (c.spin + dt * 2.6) % std::f32::consts::TAU;
            c.transfer_cd = (c.transfer_cd - dt).max(0.0);
            c.sparkle_cd -= dt;
            if self.player.phase == drive::Phase::Driving && !player_done {
                if let Some(slot) = c.hold_times.get_mut(c.holder) {
                    *slot += dt;
                }
                if c.holder == 0 {
                    c.player_hold_s += dt;
                }
                if c.sparkle_cd <= 0.0 {
                    c.sparkle_cd = 0.28;
                    let h = c.holder;
                    let hp = if h == 0 {
                        self.player.car.rb.pos
                    } else {
                        self.ai
                            .get(h - 1)
                            .map(|a| a.car.rb.pos)
                            .unwrap_or(self.player.car.rb.pos)
                    };
                    crown_sparkle = Some(hp + Vec3::Y * 2.35);
                }
            }
        }
        if let Some(pos) = crown_sparkle {
            self.spawn_fx("Gold_Added", None, pos);
        }

        // ---- bird abilities of every kart (`CCar::Update` ability part: clocks, OnCarUpdate, per-step integrate, effects).
        self.update_abilities(dt, track);
        let ai_reqs: Vec<usize> = self.abil.ai_requests.drain(..).collect();
        for id in ai_reqs {
            let _ = self.trigger_car(id, None);
        }
        let boss_reqs: Vec<(usize, usize)> = self.abil.boss_requests.drain(..).collect();
        for (id, boss_idx) in boss_reqs {
            let _ = self.trigger_car(id, Some(boss_idx));
        }
        self.ability_contacts(dt);
        for id in 0..self.rs.cars.len() {
            self.apply_spin(id);
        }

        // ---- race rules
        let mut obs = vec![self.player_obs()];
        obs.extend(self.ai.iter().map(|a| self.kart_obs_ai(a)));
        let events = self.rs.update(dt, &obs);
        for e in events {
            match e {
                RaceEvent::Finished {
                    id,
                    position,
                    time_s,
                    state,
                } => {
                    self.log.push(format!(
                        "kart {id} finished: position {position}, time {time_s:.1}s, {state:?}"
                    ));
                    if id == 0 && self.jenga.is_none() {
                        self.finish_banner = 3.0;
                    }
                    if let Some(m) = self.mode.as_mut() {
                        let mut ev = Vec::new();
                        m.on_input(
                            &ModeInput::KartFinished {
                                car: id,
                                time: time_s,
                            },
                            &mut ev,
                        );
                    }
                }
                RaceEvent::GameOver => {
                    // Jenga ends via JengaMode::check_game_over (4 tries / all pigs cleared), not the ramp end spline.
                    if self.jenga.is_none() {
                        self.log
                            .push("game over condition: every human kart is done".into());
                        self.stage = Stage::Finishing;
                        self.stage_time = 0.0;
                    }
                }
                RaceEvent::TimerWarning { .. } => self.sounds.push("ABY_ui_countdown_beep".into()),
                RaceEvent::PhaseChanged(_) => {}
            }
        }

        // ---- items
        self.update_items(dt);

        // ---- mode object
        self.update_mode(dt);
        self.update_jenga(dt, track);

        if self.stage == Stage::Finishing && self.stage_time >= FINISH_DELAY {
            let _ = self.rs.show_results();
            self.stage = Stage::Results;
            self.stage_time = 0.0;
        }
        self.finish_banner = (self.finish_banner - dt).max(0.0);
    }

    fn update_ai(&mut self, dt: f32, track: &TrackWorld) {
        let n = self.rs.cars.len();
        let player_started = self.player.phase == drive::Phase::Driving || self.player.pull > 0.0;
        let eco = self.rs.cfg.economy.clone();
        let tweaks = AiTweaks::default();
        let grip = |_: i32| 1.0f32;
        // snapshot of everybody for the neighbour lists
        let snap: Vec<(Vec3, Vec3, Vec3, f32, usize, f32, f32, bool)> = (0..n)
            .map(|i| {
                let (car, is_player) = if i == 0 {
                    (&self.player.car, true)
                } else {
                    (&self.ai[i - 1].car, false)
                };
                let c = &self.rs.cars[i];
                let lat = self
                    .rs
                    .track
                    .splines
                    .get(c.tracker.spline_id)
                    .map(|s| s.lateral_offset(c.tracker.pos, car.rb.pos))
                    .unwrap_or(0.0);
                (
                    car.rb.pos,
                    car.rb.vel,
                    car.forward(),
                    car.speed(),
                    c.tracker.spline_id,
                    c.tracker.pos,
                    lat,
                    is_player,
                )
            })
            .collect();
        let pl = &self.rs.cars[0];
        let player_obs = PlayerObs {
            speed: self.player.speed(),
            spline_pos: pl.tracker.pos,
            spline_id: pl.tracker.spline_id,
            pos: self.player.pos(),
            started: player_started,
        };
        let phase = self.rs.phase;
        let clock = self.rs.clock_s;
        let mode = self.rs.mode;
        let episode = self.rs.score_inputs.episode;
        let targets = ai_item_targets(&self.items, mode);
        let obstacles = ai_item_obstacles(&self.items);
        let boost_pads: Vec<Vec3> = targets
            .iter()
            .filter(|t| t.kind == AiTargetKind::BoostPad)
            .map(|t| t.pos)
            .collect();
        let mut pad_fx: Vec<usize> = Vec::new();
        for k in 0..self.ai.len() {
            let id = self.ai[k].id;
            let neighbors: Vec<Neighbor> = (0..n)
                .filter(|&j| j != id && (snap[j].0 - snap[id].0).length_squared() < 90.0 * 90.0)
                .map(|j| Neighbor {
                    id: j,
                    pos: snap[j].0,
                    vel: snap[j].1,
                    forward: snap[j].2,
                    speed: snap[j].3,
                    spline_id: snap[j].4,
                    spline_pos: snap[j].5,
                    lateral: snap[j].6,
                    radius: 1.2,
                    noncollide_timer: 0.0,
                    is_competitor: true,
                    is_player: snap[j].7,
                })
                .collect();
            let (in_sling, sling_offset, air_time, bumped) = {
                let a = &mut self.ai[k];
                a.bumped_by_player_timer = (a.bumped_by_player_timer - dt).max(0.0);
                (
                    a.in_sling,
                    a.sling_offset,
                    a.air_time,
                    a.bumped_by_player_timer > 0.0,
                )
            };
            let obs = self.car_obs(
                &self.ai[k].car,
                id,
                in_sling,
                sling_offset,
                air_time,
                false,
                bumped,
            );
            let ctx = AiCtx {
                phase,
                mode,
                episode,
                race_clock_s: clock,
                human_count: 1,
                countdown_time: 0.0,
                countdown_go_time: 0.0,
                player: Some(player_obs.clone()),
                neighbors: &neighbors,
                obstacles: &obstacles,
                targets: &targets,
                tweaks: tweaks.clone(),
                economy: &eco,
                grip_scale: &grip,
            };
            let out = self.ai[k].ai.update(dt, &obs, &self.rs.track, &ctx);
            let a = &mut self.ai[k];
            if let Some(s) = out.set_spline {
                self.rs.set_ai_spline(id, s);
            }
            if out.trigger_ability {
                self.abil.ai_requests.push(id);
            }
            if out.frozen {
                continue;
            }
            if a.in_sling {
                if let Some(cmd) = out.slingshot {
                    a.sling_offset = cmd.offset;
                    if cmd.release {
                        let (_, up, fwd) = a.car.rb.axes();
                        let cam_fwd = (fwd * 6.4 + up * -1.6).normalize_or_zero();
                        let off = if a.sling_offset.length() > 0.01 {
                            a.sling_offset
                        } else {
                            -fwd * 4.0
                        };
                        a.car.rb.vel = a.car.slingshot_release(off, cam_fwd);
                        a.in_sling = false;
                        a.sling_offset = Vec3::ZERO;
                    }
                }
                continue;
            }
            // Check real boost-pad overlap for AI karts so boost-pad hunting delivers genuine speed bursts!
            let p = a.car.rb.pos;
            let on_pad = boost_pads.iter().any(|bp| {
                let dx = p.x - bp.x;
                let dz = p.z - bp.z;
                (dx * dx + dz * dz) < 3.4 * 3.4 && (p.y - bp.y).abs() < 2.6
            });
            if on_pad && !a.pad_boost {
                pad_fx.push(id);
            }
            a.pad_boost = on_pad;
            // the AI steers with the original sign convention (+1 = right); the car frame is mirrored (see `Drive::update`)
            let input = CarInput {
                steer: -out.input.steer,
                brake: out.input.brake,
                track_direction: out.input.track_direction,
                boost: false,
                steer_angle: out.input.steer_angle,
                pad_boost: a.pad_boost,
            };
            a.car.step(dt, &input, &track.ground);
            for (acc, b) in &out.accelerations {
                a.car.apply_acceleration(*acc, *b);
            }
            a.wheel_spin += a.car.forward_speed() * dt / 0.3;
            a.air_time = if a.car.wheels_on_ground() == 0 {
                a.air_time + dt
            } else {
                0.0
            };
            {
                use crate::carsim::Ground;
                a.off_world = if track.ground.height_normal(a.car.rb.pos).0 < -1.0e3 {
                    a.off_world + dt
                } else {
                    0.0
                };
            }
            if out.respawn || a.off_world > 1.5 {
                a.off_world = 0.0;
                let c = &self.rs.cars[id];
                if let Some(s) = self.rs.track.splines.get(c.tracker.spline_id) {
                    let (point, dir) = s.info(c.tracker.pos, 0.0);
                    let pose = grid_pose(track, point, dir);
                    let spec = a.car.spec.clone();
                    let hubs = a.model.as_ref().map(DriveAssets::hubs_of).unwrap_or([
                        Vec3::new(0.6, 0.27, 0.78),
                        Vec3::new(-0.6, 0.27, 0.78),
                        Vec3::new(-0.65, 0.35, -0.79),
                        Vec3::new(0.65, 0.35, -0.79),
                    ]);
                    let mut car =
                        CarSim::new_on_ground(spec, &hubs, pose.0.x, pose.0.z, pose.0.y, pose.1);
                    drive::snap_car_to_ground(&mut car, pose, &track.ground);
                    car.rb.vel = car.forward() * 18.0;
                    a.car = car;
                }
            }
        }
        for id in pad_fx {
            self.spawn_fx("SpeedBoost", Some(id), Vec3::ZERO);
        }
    }

    /// Resolves pairwise horizontal chassis-to-chassis collisions between all active driving karts.
    /// Separates overlapping karts, exchanges elastic-arcade velocity impulses, updates
    /// `bumped_by_player_timer` for AI reactive logic, and triggers impact FX, sound, camera shake,
    /// and bodywork collision damage on significant hits.
    fn resolve_kart_collisions(&mut self, _dt: f32) {
        const MIN_DIST: f32 = 2.25;
        let total = 1 + self.ai.len();
        if total < 2 {
            return;
        }
        let mut driving = vec![false; total];
        driving[0] = self.player.phase == drive::Phase::Driving;
        for (k, a) in self.ai.iter().enumerate() {
            driving[k + 1] = !a.in_sling;
        }

        let mut spark_fx: Vec<Vec3> = Vec::new();
        let mut play_bump_sfx = false;

        for i in 0..total {
            if !driving[i] {
                continue;
            }
            for j in (i + 1)..total {
                if !driving[j] {
                    continue;
                }
                let (pa, va, ma, up_a, rot_a) = {
                    let c = self.car_ref(i);
                    let (_, up, _) = c.rb.axes();
                    (c.rb.pos, c.rb.vel, c.spec.m_fMass, up, c.rb.rot)
                };
                let (pb, vb, mb) = {
                    let c = self.car_ref(j);
                    (c.rb.pos, c.rb.vel, c.spec.m_fMass)
                };
                let Some(col) = kart_pair_collision(pa, va, ma, pb, vb, mb, MIN_DIST) else {
                    continue;
                };

                {
                    let ca = self.car_mut(i);
                    ca.rb.pos += col.dp_a;
                    ca.rb.vel += col.dv_a;
                    if col.closing > 4.0 {
                        let (_, up, fwd) = ca.rb.axes();
                        let side = (pb - pa).cross(fwd).dot(up).signum();
                        ca.rb.ang_vel += up * (side * (col.closing * 0.09).min(1.6));
                    }
                }
                {
                    let cb = self.car_mut(j);
                    cb.rb.pos += col.dp_b;
                    cb.rb.vel += col.dv_b;
                    if col.closing > 4.0 {
                        let (_, up, fwd) = cb.rb.axes();
                        let side = (pa - pb).cross(fwd).dot(up).signum();
                        cb.rb.ang_vel += up * (side * (col.closing * 0.09).min(1.6));
                    }
                }

                // Mark AI kart as recently bumped by the player so CRaceAI reacts immediately.
                if i == 0 && j >= 1 {
                    self.ai[j - 1].bumped_by_player_timer = 0.5;
                }

                // CAPTURE THE CROWN! transfer on kart-to-kart ram
                let crown_new = self
                    .crown
                    .as_ref()
                    .and_then(|c| crown_try_transfer(c.holder, i, j, c.transfer_cd));
                if let Some(new_holder) = crown_new {
                    if let Some(c) = self.crown.as_mut() {
                        c.holder = new_holder;
                        c.transfer_cd = 1.25;
                        if new_holder == 0 {
                            c.steals += 1;
                        }
                    }
                    spark_fx.push(col.mid + Vec3::Y * 1.8);
                    if new_holder == 0 {
                        self.award_style("CROWN STOLEN!", 500, [1.0, 0.86, 0.16]);
                        self.sounds.push("ABY_general_coin_pickup".into());
                    } else if i == 0 {
                        self.award_style("CROWN LOST!", 0, [1.0, 0.35, 0.28]);
                    }
                }

                if col.closing > 3.5 {
                    spark_fx.push(col.mid);
                    play_bump_sfx = true;
                    if i == 0 {
                        let other_h = (pb - pa).dot(up_a);
                        let _ = self.extras.on_kart_hit(
                            col.dv_a, col.mid, pa, up_a, rot_a, ma, other_h,
                        );
                        if self.ram_style_cd <= 0.0 {
                            self.ram_style_cd = 1.2;
                            if col.closing > 8.0 {
                                self.award_style("OPPONENT TRASHED!", 750, [1.0, 0.34, 0.20]);
                            } else {
                                self.award_style("RAM!", 250, [1.0, 0.72, 0.18]);
                            }
                        }
                    }
                }
            }
        }

        if play_bump_sfx && self.collision_sfx_cd <= 0.0 {
            self.sounds.push("ABY_breakables_wood_smash_01".into());
            self.collision_sfx_cd = 0.22;
        }
        for pos in spark_fx {
            self.spawn_fx("wood_impact", None, pos);
        }
    }

    /// Gently deflects grounded driving karts off the outer spline corridor guardrails so karts
    /// scrape and bounce back onto the track instead of sliding off cliffs on sharp turns.
    fn resolve_wall_contacts(&mut self) {
        let total = 1 + self.ai.len();
        for id in 0..total {
            let driving = if id == 0 {
                self.player.phase == drive::Phase::Driving
            } else {
                !self.ai[id - 1].in_sling
            };
            if !driving {
                continue;
            }
            let (pos, vel, on_ground) = {
                let c = self.car_ref(id);
                (c.rb.pos, c.rb.vel, c.wheels_on_ground() > 0)
            };
            if !on_ground {
                continue;
            }
            let tracker = &self.rs.cars[id].tracker;
            let Some(spline) = self.rs.track.splines.get(tracker.spline_id) else {
                continue;
            };
            if spline.nodes.is_empty() {
                continue;
            }
            let idx = (tracker.pos.max(0.0) as usize).min(spline.nodes.len() - 1);
            let node = &spline.nodes[idx];
            // Generous shoulder margin over the raw spline width so racing lines & curb-cuts stay free.
            let lat = (pos - node.pos).dot(node.side);
            let half_w = (if lat >= 0.0 {
                node.width_right
            } else {
                node.width_left
            })
            .max(5.5)
                + 1.4;
            if let Some((dp, dv)) = corridor_wall_deflect(pos, vel, node.pos, node.side, half_w) {
                let speed = vel.length();
                let c = self.car_mut(id);
                c.rb.pos += dp;
                c.rb.vel += dv;
                // v1 Scrape style bonus for high-speed guardrail wall grazing
                if id == 0 && speed > 22.0 && self.scrape_style_cd <= 0.0 {
                    self.scrape_style_cd = 1.6;
                    self.award_style("SCRAPE!", 150, [0.40, 0.88, 1.0]);
                }
            }
        }
    }

    fn update_items(&mut self, dt: f32) {
        let mut karts = Vec::with_capacity(1 + self.ai.len());
        let p = &self.player.car;
        karts.push(crate::items::KartState {
            pos: p.rb.pos,
            vel: p.rb.vel,
            radius: 1.2,
            is_ai: false,
            has_player: true,
            time_left: self.rs.cars[0].timer_remaining,
            ..Default::default()
        });
        for a in &self.ai {
            karts.push(crate::items::KartState {
                pos: a.car.rb.pos,
                vel: a.car.rb.vel,
                radius: 1.2,
                is_ai: true,
                has_player: false,
                ..Default::default()
            });
        }
        // items only react once the player is on the track (the grid / slingshot phase keeps everything still)
        let events = self.items.update_karts(dt, &karts);
        self.boost_pad = false;
        let mut item_fx: Vec<(String, Option<usize>, Vec3)> = Vec::new();
        for e in events {
            match e {
                ItemEvent::CoinCollected { item, value }
                | ItemEvent::TokenCoin { item, value } => {
                    self.coins += value;
                    if let Some(it) = self.items.items.get(item) {
                        item_fx.push(("Gold_Added".into(), None, it.pos()));
                    }
                    self.sounds.push("ABY_general_coin_pickup".into());
                }
                ItemEvent::MegaCoinCollected { item, value } => {
                    self.coins += value;
                    if let Some(it) = self.items.items.get(item) {
                        item_fx.push(("Gold_Added".into(), None, it.pos()));
                        item_fx.push(("GiftBoxCelebration".into(), None, it.pos()));
                    }
                    self.sounds.push("ABY_general_coin_pickup".into());
                }
                ItemEvent::GemCollected { item } => {
                    if let Some(it) = self.items.items.get(item) {
                        item_fx.push(("Diamonds_Added".into(), None, it.pos()));
                    }
                    self.sounds.push("ABY_general_gem_pickup".into());
                    self.log.push("gem collected".into());
                }
                ItemEvent::GiftBoxCollected { item, .. } => {
                    if let Some(it) = self.items.items.get(item) {
                        item_fx.push(("GiftBoxCelebration".into(), None, it.pos()));
                    }
                    self.sounds.push("ABY_general_gem_pickup".into());
                }
                ItemEvent::TokenCollected {
                    item,
                    fruit,
                    count,
                    goal_reached,
                } => {
                    if let Some(it) = self.items.items.get(item) {
                        let fx_name = crate::powerups::seed_token_particle_name(fruit)
                            .unwrap_or("MelonDestroyed");
                        item_fx.push((fx_name.into(), None, it.pos()));
                    }
                    self.sounds.push("ABY_general_fruit_pickup_01".into());
                    if let Some(m) = self.mode.as_mut() {
                        let mut ev = Vec::new();
                        m.on_input(&ModeInput::SeedCollected { car: 0, count: 1 }, &mut ev);
                    }
                    if goal_reached {
                        self.log
                            .push(format!("seed rush goal reached ({count} fruit)"));
                    }
                }
                ItemEvent::TokenLargeCollected { item, count } => {
                    if let Some(it) = self.items.items.get(item) {
                        item_fx.push(("MelonDestroyed".into(), None, it.pos()));
                        item_fx.push(("Gold_Added".into(), None, it.pos()));
                    }
                    self.sounds.push("ABY_general_fruit_pickup_01".into());
                    let _ = count;
                }
                ItemEvent::BoostPadHit { rising, .. } => {
                    self.boost_pad = true;
                    if rising {
                        item_fx.push(("SpeedBoost".into(), Some(0), Vec3::ZERO));
                        item_fx.push(("KartLaunchBoost".into(), Some(0), Vec3::ZERO));
                        self.sounds.push("ABY_general_boost".into());
                    }
                }
                ItemEvent::SmackableSmashed {
                    type_id,
                    pos,
                    explosion,
                    ..
                } => {
                    let def = crate::items::smackdefs::SMACKABLES.get(type_id as usize);
                    let fx_name = if explosion > 0.0 {
                        self.sounds.push("ABY_breakables_tnt_explosion_01".into());
                        def.map(|d| d.explosion_fx)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("tnt_explosion")
                    } else {
                        match def.map(|d| d.sound_type).unwrap_or(4) {
                            1 => {
                                self.sounds.push("ABY_breakables_stone_smash_01".into());
                                "glass_2msquare_destroyed"
                            }
                            2 | 3 => {
                                self.sounds.push("ABY_breakables_stone_smash_01".into());
                                "stone_2msquare_destroyed"
                            }
                            5 | 6 => {
                                self.sounds.push("ABY_breakables_tnt_explosion_01".into());
                                "tnt_explosion"
                            }
                            8 => {
                                self.sounds.push("ABY_general_coin_pickup".into());
                                "coinbox_impact"
                            }
                            _ => {
                                self.sounds.push("ABY_breakables_wood_smash_01".into());
                                def.map(|d| d.smash_fx)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("wood_2msquare_destroyed")
                            }
                        }
                    };
                    item_fx.push((fx_name.into(), None, pos));
                }
                ItemEvent::Explosion { pos, .. } => {
                    item_fx.push(("tnt_explosion".into(), None, pos));
                    self.sounds.push("ABY_breakables_tnt_explosion_01".into());
                }
                ItemEvent::PowerBoxSmashed { pos } => {
                    item_fx.push(("coinbox_impact".into(), None, pos));
                    item_fx.push(("GiftBoxCelebration".into(), None, pos));
                    self.sounds.push("ABY_general_coin_pickup".into());
                }
                ItemEvent::SmackableHit {
                    kart_dv,
                    smashed,
                    type_id,
                    kart_pos,
                    ..
                } => {
                    if !smashed {
                        item_fx.push(("wood_impact".into(), None, kart_pos));
                    }
                    self.log.push(format!("t={:.1} smackable {type_id} hit, smashed {smashed}, kart_dv {:?}, speed {:.1}", self.rs.clock_s, kart_dv, self.player.speed()));
                    self.player.car.rb.vel += kart_dv;
                    {
                        let (_, up, fwd) = self.player.car.rb.axes();
                        let ejected = self.extras.on_smackable_hit(
                            kart_dv,
                            type_id,
                            self.player.car.rb.pos,
                            fwd,
                            up,
                            self.player.car.rb.rot,
                            self.player.car.spec.m_fMass,
                        );
                        if ejected {
                            self.log.push("pilot ejected by damage".into());
                        }
                    }
                    if smashed {
                        let sm_name = crate::items::smackdefs::SMACKABLES
                            .get(type_id as usize)
                            .map(|d| d.name.to_string())
                            .unwrap_or_else(|| format!("smackable{type_id}"));
                        if let Some(m) = self.mode.as_mut() {
                            let mut ev = Vec::new();
                            m.on_input(
                                &ModeInput::Smashed {
                                    car: 0,
                                    object: sm_name,
                                },
                                &mut ev,
                            );
                        }
                        if let Some(j) = self.jenga.as_mut() {
                            let mut jfx = Vec::new();
                            let mut jev = Vec::new();
                            j.on_block_smashed(type_id as i32, &mut jfx, &mut jev, kart_pos);
                            j.pending_effects.extend(jfx);
                        }
                    }
                }
                ItemEvent::GateMissed { penalty, .. } => {
                    if self.rs.mode == GameMode::Slalom {
                        self.rs.cars[0].timer_remaining -= penalty;
                        self.log.push(format!("slalom gate missed: -{penalty:.1}s"));
                    }
                }
                ItemEvent::GatePassed { gate } => {
                    if let Some(m) = self.mode.as_mut() {
                        let mut ev = Vec::new();
                        m.on_input(
                            &ModeInput::GatePassed {
                                car: 0,
                                gate: gate as u32,
                                clean: true,
                            },
                            &mut ev,
                        );
                    }
                }
                _ => {}
            }
        }
        for (name, car, pos) in item_fx {
            self.spawn_fx(&name, car, pos);
        }
        if !self.player_started_ok() {
            // nothing: the world still animates
        }
    }

    fn player_started_ok(&self) -> bool {
        self.player.phase == drive::Phase::Driving
    }

    fn update_mode(&mut self, dt: f32) {
        let Some(m) = self.mode.as_mut() else { return };
        let mut karts = Vec::new();
        for i in 0..self.rs.cars.len() {
            let (car, is_player) = if i == 0 {
                (&self.player.car, true)
            } else {
                (&self.ai[i - 1].car, false)
            };
            let c = &self.rs.cars[i];
            let launched = if i == 0 {
                self.player.phase == drive::Phase::Driving
            } else {
                !self.ai[i - 1].in_sling
            };
            let (_, up, _) = car.rb.axes();
            karts.push(ModeKart {
                id: i,
                is_player,
                character: 0,
                pos: car.rb.pos,
                forward: car.forward(),
                up,
                velocity: car.rb.vel,
                speed: car.speed(),
                wheels_on_ground: car.wheels_on_ground() as u32,
                race_position: c.position.max(0) as u32,
                spline_distance: c.tracker.distance_from_start(&self.rs.track),
                lap: 0,
                race_time: if launched { c.time_s.max(1e-3) } else { 0.0 },
            });
        }
        let mut effects: Vec<CarEffect> = Vec::new();
        let mut events: Vec<ModeEvent> = Vec::new();
        let in_sling = self.player.phase == drive::Phase::Slingshot;
        m.on_input(
            &ModeInput::Other {
                tag: "player_in_slingshot",
                car: Some(0),
                value: if in_sling { 1.0 } else { 0.0 },
            },
            &mut events,
        );
        m.update(dt, &karts, &mut effects, &mut events);
        for e in events {
            if let ModeEvent::Timer { remaining } = e {
                self.mode_timer = Some(remaining);
            }
        }
        let mut extra_fx: Vec<CarEffect> = Vec::new();
        for fx in effects {
            match fx {
                CarEffect::Other {
                    tag: "TriggerBossAbility",
                    car: Some(id),
                    vals,
                    ..
                } => {
                    self.abil.boss_requests.push((id, vals[0].max(0.0) as usize));
                }
                CarEffect::Other {
                    tag: "TriggerAbility",
                    car: Some(id),
                    ..
                } => {
                    self.abil.ai_requests.push(id);
                }
                CarEffect::Other {
                    tag: "IntroCancelSlingshot",
                    car: Some(0),
                    ..
                } => {
                    // CGameModeIntro::Update cancels the slingshot so the tutorial car launches straight onto the track.
                    if self.player.phase == drive::Phase::Slingshot {
                        self.player.launch_with(0.65);
                    }
                }
                CarEffect::Sound { name, .. } => {
                    if !name.is_empty() {
                        self.sounds.push(name);
                    }
                }
                other @ (CarEffect::Repair { .. }
                | CarEffect::SlowMo { .. }
                | CarEffect::Particle { .. }
                | CarEffect::CameraBehind { .. }) => {
                    extra_fx.push(other);
                }
                _ => {}
            }
        }
        if !extra_fx.is_empty() {
            self.apply_effects(0, extra_fx, dt);
        }
    }

    /// Drives `modes/jenga::JengaMode`: tracks tower blocks & pirate pigs, triggers slow-motion planes,
    /// scores smashed/fallen blocks, respawns the kart onto the slingshot between tries (4 launches),
    /// and concludes the event on win (all pigs cleared) or loss (out of tries).
    fn update_jenga(&mut self, dt: f32, track: &TrackWorld) {
        if self.jenga.is_none() || self.stage != Stage::Racing {
            return;
        }
        let detached = self.extras.pilot_detached();
        if detached {
            self.jenga_pilot_timer += dt;
        } else {
            self.jenga_pilot_timer = 0.0;
        }
        let blocks: Vec<crate::modes::jenga::JengaBlock> = self
            .items
            .smackables
            .iter()
            .filter(|s| {
                s.state != crate::items::smackables::SmackState::Smashed
                    && crate::modes::jenga::block_index(s.type_id as i32).is_some()
            })
            .map(|s| crate::modes::jenga::JengaBlock {
                type_id: s.type_id as i32,
                pos: s.center(),
                radius: s.radius.max(1.0),
                active: !s.asleep,
            })
            .collect();
        let c0 = &self.rs.cars[0];
        let spline_end = self
            .rs
            .track
            .splines
            .get(c0.tracker.spline_id)
            .map(|s| s.finish_dist)
            .unwrap_or(f32::MAX);
        let lateral = self
            .rs
            .track
            .splines
            .get(c0.tracker.spline_id)
            .map(|s| s.lateral_offset(c0.tracker.pos, self.player.car.rb.pos).abs())
            .unwrap_or(0.0);
        let jcar = crate::modes::jenga::JengaCar {
            pos: self.player.car.rb.pos,
            race_total_dist: c0.tracker.distance_from_start(&self.rs.track),
            spline_end_dist: spline_end,
            in_slingshot: self.player.phase == drive::Phase::Slingshot,
            launch_power: if self.player.phase == drive::Phase::Driving {
                (self.player.speed() / 35.0).clamp(0.0, 1.0)
            } else {
                0.0
            },
            out_of_corridor: lateral > 18.0 && self.player.phase == drive::Phase::Driving,
            pilot_detached: detached,
            pilot_timer: self.jenga_pilot_timer,
            car_488: 0.0,
            player_234: 0.0,
        };
        let mut fx: Vec<CarEffect> = Vec::new();
        let mut ev: Vec<ModeEvent> = Vec::new();
        let outcome = {
            let j = self.jenga.as_mut().unwrap();
            fx.append(&mut j.pending_effects);
            j.blocks = blocks.clone();
            j.update_car(dt, &jcar, &mut fx, &mut ev);
            j.check_game_over(&jcar, &blocks, self.rs.clock_s, &mut fx, &mut ev)
        };
        if !fx.is_empty() {
            self.apply_effects(0, fx, dt);
        }
        match outcome {
            crate::modes::jenga::JengaGameOver::NotOver => {}
            crate::modes::jenga::JengaGameOver::Retry => {
                self.player
                    .respawn_to_slingshot(self.player_grid, &track.ground);
                let mut dev = Vec::new();
                self.extras.bodywork.repair_fraction(1.0, 0, &mut dev);
                self.jenga_pilot_timer = 0.0;
                self.sounds.push("ABY_general_respawn".into());
                let tries = self.jenga.as_ref().map(|j| j.tries).unwrap_or(0);
                self.log
                    .push(format!("jenga retry: respawned to slingshot ({tries} tries left)"));
            }
            crate::modes::jenga::JengaGameOver::Over { won } => {
                self.rs.cars[0].state = if won {
                    CarState::Success
                } else {
                    CarState::Failed
                };
                self.rs.cars[0].race_completed = true;
                self.stage = Stage::Finishing;
                self.stage_time = 0.0;
                self.finish_banner = 3.0;
                let (score, stars) = self
                    .jenga
                    .as_ref()
                    .map(|j| (j.score as i32, j.stars()))
                    .unwrap_or((0, 0));
                self.log.push(format!(
                    "jenga over: won {won}, score {score}, stars {stars}"
                ));
            }
        }
    }

    /// Applies the finished event to the profile and saves it (called once when the results are on screen).
    pub fn apply_results(&mut self, meta: Option<&mut Meta>, now: u64, save: bool) {
        if self.results_applied || self.stage != Stage::Results {
            return;
        }
        self.results_applied = true;
        let mut s = if let Some(j) = self.jenga.as_ref() {
            let won = j.state() == ModeState::Won;
            Summary {
                success: won,
                position: if won { 1 } else { 2 },
                stars: j.stars(),
                score: j.score as i32,
                coins_collected: self.coins,
                bonus_coins: if won { 50 } else { 0 },
                time_s: Some(self.rs.clock_s),
                ..Default::default()
            }
        } else {
            let Some(res) = self.rs.results().and_then(|r| r.player.clone()) else {
                return;
            };
            let mut success = res.success;
            let mut stars = res.stars;
            let mut score = res.score.total + self.style_score;
            let mut bonus_coins = res.bonus_coins;
            if let Some(c) = self.crown.as_ref() {
                let hold_pts = (c.player_hold_s * 100.0).round() as i32;
                let finish_crown = c.holder == 0;
                let best_ai_hold = c
                    .hold_times
                    .iter()
                    .skip(1)
                    .copied()
                    .fold(0.0_f32, f32::max);
                let crown_win = finish_crown || c.player_hold_s > best_ai_hold;
                success = crown_win;
                score += hold_pts + if finish_crown { 2500 } else { 0 };
                if crown_win {
                    stars = stars.max(if finish_crown { 3 } else { 2 });
                    bonus_coins += 120;
                }
            }
            Summary {
                success,
                position: res.position,
                stars,
                score,
                coins_collected: self.coins,
                bonus_coins,
                time_s: res.time_s,
                ..Default::default()
            }
        };
        if let Some(m) = meta {
            if s.bonus_coins + self.coins > 0 {
                m.add_coins(self.coins + s.bonus_coins);
            }
            // Award character XP for every completed race so racers level up through play.
            let ch_name = if m.profile.selected_character.is_empty() {
                "red".to_string()
            } else {
                m.profile.selected_character.clone()
            };
            let char_xp = (s.stars as i32 * 25) + if s.success { 25 } else { 10 };
            let prev_lvl = m
                .profile
                .characters
                .get(&ch_name)
                .map(|c| c.level)
                .unwrap_or(1);
            m.add_character_xp(&ch_name, char_xp);
            s.char_xp = char_xp;
            let new_lvl = m
                .profile
                .characters
                .get(&ch_name)
                .map(|c| c.level)
                .unwrap_or(prev_lvl);
            if new_lvl > prev_lvl {
                s.char_level_up = Some((ch_name.replace('_', " ").to_ascii_uppercase(), prev_lvl, new_lvl));
            }
            if let (true, Some(i)) = (s.success, self.campaign_index) {
                match m.complete_campaign_event(i, s.stars as i32, s.score, now) {
                    Ok(out) => {
                        s.first_clear = out.first_clear;
                        for r in &out.rewards {
                            if r.is("Currency", "Coins") {
                                s.reward_coins += r.quantity;
                            }
                            s.rewards.push(format_event_reward(r));
                        }
                        s.rank_up = out.rank_up.as_ref().map(|r| (r.from, r.to));
                    }
                    Err(e) => s.lines.push(format!("profile update failed: {e:?}")),
                }
            } else {
                m.profile.total_races += 1;
            }
            if save {
                match m.save(now) {
                    Ok(()) => s.saved = true,
                    Err(e) => s.lines.push(format!("save failed: {e}")),
                }
            }
        } else {
            s.lines.push("no profile loaded: nothing saved".into());
        }
        self.log.push(format!(
            "results: success {} position {} stars {} score {} coins {}+{} rewards {:?} rank_up {:?} saved {}",
            s.success, s.position, s.stars, s.score, s.coins_collected, s.bonus_coins, s.rewards, s.rank_up, s.saved
        ));
        self.summary = Some(s);
        let _ = &mut self.rng;
    }

    // ------------------------------------------------------------------------------------------------ particles

    fn car_matrix(&self, car: usize) -> Mat4 {
        let c = if car == 0 {
            &self.player.car
        } else {
            match self.ai.get(car - 1) {
                Some(a) => &a.car,
                None => &self.player.car,
            }
        };
        Mat4::from_rotation_translation(c.rb.rot, c.rb.pos)
    }

    /// Spawns `name` on kart `car` (follows it) or at `pos`.
    pub fn spawn_fx(&mut self, name: &str, car: Option<usize>, pos: Vec3) {
        let m = match car {
            Some(c) => self.car_matrix(c),
            None => Mat4::from_translation(pos),
        };
        if let Some(id) = self.fx.spawn(name, m) {
            if let Some(c) = car {
                self.fx_follow.push((c, id));
            }
        }
    }

    /// `CXGSParticleEffectManager::RemoveEffect` of the effects following kart `car`.
    pub fn remove_car_fx(&mut self, car: usize) {
        for &(c, id) in &self.fx_follow {
            if c == car {
                self.fx.remove(id);
            }
        }
    }

    fn update_fx(&mut self, dt: f32, track: &TrackWorld) {
        use crate::carsim::Ground;
        // Age and cull dynamic road tire skid marks
        for s in &mut self.skids {
            s.age += dt;
        }
        self.skids.retain(|s| s.age < s.max_age);
        // CCar::PlayLaunchEffects @0018e4d8 when the slingshot lets go: "KartLaunchBoost" + the character's
        // <LaunchFeathers>, both at the kart's rigid-body matrix.
        let phase = self.player.phase;
        if self.fx_prev_phase == Some(drive::Phase::Slingshot) && phase == drive::Phase::Driving {
            self.spawn_fx("KartLaunchBoost", Some(0), Vec3::ZERO);
            if let Some(f) = self.fx_feathers.clone() {
                self.spawn_fx(&f, Some(0), Vec3::ZERO);
            }
        }
        self.fx_prev_phase = Some(phase);
        // Live driving VFX: drift sparks + smoke when cornering hard, high-speed SlipStream wind streaks,
        // periodic surface-matched rear tire dust, and WinFireworks on crossing the finish line.
        let driving = self.stage == Stage::Racing && phase == drive::Phase::Driving;
        let speed = self.player.speed().abs();
        let grounded = self.player.car.wheels_on_ground() >= 2;
        let drifting = driving && grounded && speed > 12.0 && self.player.car.steer_angle().abs() > 0.09;
        match (drifting, self.fx_drift) {
            (true, None) => {
                let m = self.car_matrix(0);
                if let Some(id) = self.fx.spawn("kart_drift", m) {
                    self.fx_follow.push((0, id));
                    self.fx_drift = Some(id);
                }
            }
            (false, Some(id)) => {
                self.fx.remove(id);
                self.fx_drift = None;
            }
            (true, Some(id)) if !self.fx.alive(id) => {
                self.fx_drift = None;
            }
            _ => {}
        }
        let fast = driving && (self.boost_pad || speed > 36.0);
        match (fast, self.fx_slip) {
            (true, None) => {
                let m = self.car_matrix(0);
                if let Some(id) = self.fx.spawn("SlipStream", m) {
                    self.fx_follow.push((0, id));
                    self.fx_slip = Some(id);
                }
            }
            (false, Some(id)) => {
                self.fx.remove(id);
                self.fx_slip = None;
            }
            (true, Some(id)) if !self.fx.alive(id) => {
                self.fx_slip = None;
            }
            _ => {}
        }
        if driving && grounded && speed > 12.0 {
            self.fx_dust_timer += dt;
            if self.fx_dust_timer >= 0.22 {
                self.fx_dust_timer = 0.0;
                let dust_fx = match self.rs.event.theme {
                    6 => "kartcontact_snow",
                    5 => "kartcontact_sand",
                    3 => "kartcontact_dust",
                    _ => "kartcontact_dirt",
                };
                let (_, _, fwd) = self.player.car.rb.axes();
                let rear = self.player.car.rb.pos - fwd * 1.15;
                self.spawn_fx(dust_fx, None, rear);
            }
            // Stamp persistent twin rear tire skid / track marks during hard turns, boosts, or high speed
            let hard_turn = self.player.car.steer_angle().abs() > 0.065;
            let intense = hard_turn || self.boost_pad || speed > 31.0;
            if intense {
                self.skid_timer += dt;
                let interval = if hard_turn || self.boost_pad { 0.026 } else { 0.042 };
                if self.skid_timer >= interval {
                    self.skid_timer = 0.0;
                    let (right_k, _, fwd_k) = self.player.car.rb.axes();
                    let base = self.player.car.rb.pos - fwd_k * 0.92;
                    let (color, alpha, width) = if self.boost_pad {
                        ([0.42, 0.14, 0.04], 0.44, 0.40)
                    } else if self.rs.event.theme == 6 {
                        ([0.46, 0.62, 0.80], 0.34, 0.36)
                    } else if self.rs.event.theme == 5 {
                        ([0.28, 0.20, 0.11], 0.34, 0.36)
                    } else {
                        ([0.07, 0.06, 0.06], if hard_turn { 0.40 } else { 0.24 }, 0.34)
                    };
                    let seg_len = (speed * interval * 1.55).clamp(0.55, 2.35);
                    for side in [-0.62f32, 0.62f32] {
                        let wp = base + right_k * side;
                        let (gh, n) = track.ground.height_normal(wp + Vec3::Y * 0.5);
                        if gh > -900.0 && (wp.y - gh).abs() < 1.8 {
                            let n = n.normalize_or_zero();
                            let n = if n.length_squared() < 0.1 { Vec3::Y } else { n };
                            let fwd = (fwd_k - n * fwd_k.dot(n)).normalize_or_zero();
                            let fwd = if fwd.length_squared() < 0.1 { Vec3::Z } else { fwd };
                            let r = n.cross(fwd).normalize_or_zero();
                            let basis = Mat4::from_cols(
                                r.extend(0.0),
                                n.extend(0.0),
                                fwd.extend(0.0),
                                Vec3::new(wp.x, gh, wp.z).extend(1.0) + (n * 0.035).extend(0.0),
                            );
                            self.skids.push(SkidMark {
                                model: basis * Mat4::from_scale(Vec3::new(width, 1.0, seg_len)),
                                age: 0.0,
                                max_age: 3.4,
                                alpha,
                                color,
                            });
                        }
                    }
                    if self.skids.len() > 180 {
                        let drop = self.skids.len() - 180;
                        self.skids.drain(0..drop);
                    }
                }
            }
        }
        if self.stage == Stage::Results && !self.fx_finish_fired {
            self.fx_finish_fired = true;
            let base = self.player.car.rb.pos;
            self.spawn_fx("WinFireworks", None, base + Vec3::new(-4.0, 4.0, 5.0));
            self.spawn_fx("WinFireworks", None, base + Vec3::new(4.0, 5.0, 6.0));
        }
        // track ambient effects inside their activation radius
        let eye = self.player.car.rb.pos;
        for i in 0..self.fx_ambient.len() {
            let (p, r, ref name, live) = self.fx_ambient[i];
            let inside = r <= 0.0 || (p - eye).length() < r;
            match (inside, live) {
                (true, None) => {
                    let name = name.clone();
                    self.fx_ambient[i].3 = self.fx.spawn(&name, Mat4::from_translation(p));
                }
                (false, Some(id)) => {
                    self.fx.remove(id);
                    self.fx_ambient[i].3 = None;
                }
                (true, Some(id)) if !self.fx.alive(id) => {
                    // a one-shot ambient effect finished: it fires again
                    self.fx_ambient[i].3 = None;
                }
                _ => {}
            }
        }
        let follow = std::mem::take(&mut self.fx_follow);
        for &(car, id) in &follow {
            let m = self.car_matrix(car);
            self.fx.move_effect(id, m);
        }
        self.fx_follow = follow;
        self.fx.update_world(dt, &|p| {
            let (h, n) = track.ground.height_normal(p);
            if h.is_finite() && h > -1.0e4 {
                Some((h, n))
            } else {
                None
            }
        });
        let fx = &self.fx;
        self.fx_follow.retain(|&(_, id)| fx.alive(id));
    }

    // ------------------------------------------------------------------------------------------------ drawing

    pub fn world(&self, assets: &DriveAssets, track: &TrackWorld, aspect: f32) -> World {
        let mut w = self.player.world(assets, Some(track), aspect);
        let eye = w.camera.eye;
        // AI karts
        for a in &self.ai {
            let back = if a.in_sling {
                a.sling_offset
            } else {
                Vec3::ZERO
            };
            let body = Mat4::from_translation(a.car.rb.pos + back) * Mat4::from_quat(a.car.rb.rot);
            match &a.model {
                Some(m) => m.draws(&mut w.draws, body, a.car.steer_angle(), a.wheel_spin),
                None => assets.kart.draws(
                    &mut w.draws,
                    body,
                    [0.7, 0.7, 0.7],
                    a.car.steer_angle(),
                    a.wheel_spin,
                ),
            }
            if let Some(sh) =
                drive::kart_shadow_draw(assets.shadow, a.car.rb.pos + back, a.car.rb.rot, Some(track))
            {
                w.draws.push(sh);
            }
        }
        // items (+ grounded contact shadows for nearby floating fruits, coins & gems)
        for inst in self.items.draw_instances() {
            let p = inst.world.w_axis.truncate();
            let d2 = (p - eye).length_squared();
            if d2 > ITEM_DRAW_RANGE * ITEM_DRAW_RANGE {
                continue;
            }
            if let Some(Some(model)) = self.item_models.get(&inst.model) {
                model.draws(&mut w.draws, inst.world, inst.tint);
                if d2 < 55.0 * 55.0 {
                    let ml = inst.model.to_ascii_lowercase();
                    if ml.contains("fruit")
                        || ml.contains("banana")
                        || ml.contains("melon")
                        || ml.contains("straw")
                        || ml.contains("coin")
                        || ml.contains("gem")
                        || ml.contains("ice")
                    {
                        let rad = if ml.contains("melon") { 1.45 } else { 1.05 };
                        if let Some(sh) = drive::item_shadow_draw(assets.shadow, p, track, rad) {
                            w.draws.push(sh);
                        }
                    }
                }
            }
        }
        let prop_time = self.stage_time;
        for p in &self.props {
            let origin = p.world.w_axis.truncate();
            if (origin - eye).length_squared() > ITEM_DRAW_RANGE * ITEM_DRAW_RANGE {
                continue;
            }
            p.model
                .draws_posed(&mut w.draws, p.world, [1.0; 4], &p.clip, prop_time);
        }
        // Dynamic road tire skid / boost scorch decals
        for s in &self.skids {
            let fade = (1.0 - s.age / s.max_age).clamp(0.0, 1.0);
            let a = s.alpha * fade * fade;
            if a > 0.01 {
                w.draws.push(Draw3d {
                    mesh: assets.shadow,
                    model: s.model,
                    tint: [s.color[0], s.color[1], s.color[2], a],
                });
            }
        }
        // ability visuals (explosions, shields, bubbles)
        self.ability_draws(&mut w.draws);
        // CAPTURE THE CROWN! 3D spinning Golden Crown floating above the current holder
        if let Some(c) = self.crown.as_ref() {
            let hp = if c.holder == 0 {
                self.player.car.rb.pos
            } else {
                self.ai
                    .get(c.holder - 1)
                    .map(|a| a.car.rb.pos)
                    .unwrap_or(self.player.car.rb.pos)
            };
            let bob = (c.spin * 1.5).sin() * 0.22;
            let world = Mat4::from_translation(hp + Vec3::Y * (2.35 + bob))
                * Mat4::from_rotation_y(c.spin)
                * Mat4::from_scale(Vec3::splat(1.35));
            w.draws.push(crate::scene3d::Draw3d {
                mesh: c.mesh,
                tex: self.fx_tex,
                model: world,
                tint: [1.0, 0.92, 0.35, 1.0],
            });
        }
        let (right, up, fwd) = crate::particles::camera_axes(w.camera.view_proj);
        w.particles = self.fx.batches(right, up, fwd);
        for inst in self.fx.mesh_instances() {
            if let Some(Some(model)) = self.fx_models.get(&inst.path) {
                model.draws(&mut w.draws, inst.world, inst.tint);
            }
        }
        // Dynamic post-processing boost intensity (radial speed zoom-blur & bloom surge)
        let speed_kmh = self.player.speed().abs() * 3.6;
        let speed_fx = ((speed_kmh - 118.0) / 72.0).clamp(0.0, 0.70);
        let pad_fx = if self.boost_pad { 0.88 } else { 0.0 };
        let abil_fx = if self.extras.ability.is_active() {
            0.72
        } else {
            0.0
        };
        w.boost_fx = if self.stage == Stage::Racing && self.player.phase == drive::Phase::Driving {
            speed_fx.max(pad_fx).max(abil_fx)
        } else {
            0.0
        };
        let _ = self.wheel_aspect;
        w
    }

    fn shadow(
        font: &crate::font::Font,
        text: &str,
        cx: f32,
        cy: f32,
        scale: f32,
        color: [f32; 4],
        out: &mut Vec<Draw>,
    ) {
        font.draw_centered(
            text,
            cx + 2.5 * scale,
            cy + 2.5 * scale,
            scale,
            [0.0, 0.0, 0.0, 0.65 * color[3]],
            out,
        );
        font.draw_centered(text, cx, cy, scale, color, out);
    }

    fn clock_text(t: f32) -> String {
        let t = t.max(0.0);
        format!("{}:{:05.2}", (t / 60.0) as u32, t % 60.0)
    }

    pub fn hud(&self, tx: &Textures) -> Vec<Draw> {
        let mut out = Vec::new();
        // Sleek subtle peripheral speed streaks during boost / ability / high-speed racing
        if self.stage == Stage::Racing && self.player.phase == drive::Phase::Driving {
            let speed_kmh = self.player.speed().abs() * 3.6;
            let boost_k = if self.boost_pad {
                0.88
            } else if self.extras.ability.is_active() {
                0.78
            } else {
                ((speed_kmh - 115.0) / 55.0).clamp(0.0, 0.65)
            };
            if boost_k > 0.05 {
                let t = self.stage_time;
                for i in 0..10 {
                    let fi = i as f32;
                    let phase = (t * (5.5 + (fi % 3.0) * 1.4) + fi * 0.37).fract();
                    let y = 110.0 + ((fi * 97.0) % (STAGE_H - 220.0));
                    let len = 90.0 + 130.0 * phase * boost_k;
                    let thick = 2.5 + 2.0 * boost_k;
                    let alpha = (0.28 * boost_k * (1.0 - (phase * 2.0 - 1.0).abs())).clamp(0.0, 0.32);
                    let col = if self.boost_pad {
                        [1.0, 0.92, 0.58]
                    } else {
                        [1.0, 1.0, 1.0]
                    };
                    if i % 2 == 0 {
                        out.push(solid(tx.white, [0.0, y, len, thick], col, alpha));
                    } else {
                        out.push(solid(tx.white, [STAGE_W - len, y, len, thick], col, alpha));
                    }
                }
            }
        }
        let c0 = &self.rs.cars[0];
        // The original in-race HUD (crate::hud, from the decompiled CXGSFE_HUDPlayerElements & co).
        let progress: Vec<f32> = self
            .rs
            .cars
            .iter()
            .map(|c| c.tracker.progress_fraction(&self.rs.track))
            .collect();
        let mut characters: Vec<&str> = vec![self.extras.character.as_str()];
        for i in 1..self.rs.cars.len() {
            characters.push(
                self.ai
                    .iter()
                    .find(|a| a.id == i)
                    .map(|a| a.character.as_str())
                    .unwrap_or("Red"),
            );
        }
        let slingshot = matches!(self.player.phase, crate::drive::Phase::Slingshot);
        let fruit_progress = matches!(self.rs.mode, GameMode::SeedRush | GameMode::BossFruitRush)
            .then_some((self.items.fruit_count as u32, c0.fruit_target.max(1) as u32));
        let timer_frac = if self.rs.mode.has_timer() {
            let max_t = c0.timer_duration.max(c0.timer_remaining).max(1.0);
            Some((c0.timer_remaining / max_t).clamp(0.0, 1.0))
        } else {
            None
        };
        let st = crate::hud::HudState {
            game_mode: self.rs.mode as i32,
            position: c0.position.max(1) as usize,
            racers: self.rs.cars.len(),
            progress,
            characters,
            ability: self
                .extras
                .has_ability()
                .then(|| self.extras.ability.charged_fraction_cache),
            in_slingshot: slingshot && self.stage != Stage::Results,
            countdown_left: (self.stage == Stage::Countdown)
                .then(|| COUNTDOWN_SECONDS - self.stage_time),
            since_go: (self.stage == Stage::Racing).then_some(self.stage_time),
            coins: self.coins,
            gems: 0,
            fruit_progress,
            timer_frac,
            elapsed: self.stage_time,
        };
        if self.stage != Stage::Results {
            crate::hud::draw(&tx.hud, &tx.body_font, &st, &mut out);
            let scale = 0.08 * crate::hud::H / tx.body_font.line_height;
            let h = tx.body_font.line_height * scale;
            let mut right_y = STAGE_H / 2.0
                + crate::hud::aligned(0, crate::hud::marker_y(8), 0.1 * crate::hud::H * 0.37, h)
                + 34.0;
            let right_x = |txt: &str, sc: f32| {
                let w = tx.body_font.width(txt, sc);
                STAGE_W / 2.0 + crate::hud::aligned(1, crate::hud::marker_x(9), -w * 0.5, w)
            };
            if self.rs.mode.has_timer() || matches!(self.rs.mode, GameMode::Slalom) {
                let t = if self.rs.mode.has_timer() {
                    c0.timer_remaining
                } else {
                    c0.time_s
                }
                .max(0.0);
                let txt = format!(
                    "{}:{:02}.{}",
                    (t / 60.0) as u32,
                    (t % 60.0) as u32,
                    ((t % 1.0) * 10.0) as u32
                );
                let low = self.rs.mode.has_timer() && c0.timer_remaining < 10.0;
                crate::hud::outlined(
                    &tx.body_font,
                    &txt,
                    right_x(&txt, scale),
                    right_y,
                    scale,
                    if low {
                        [1.0, 0.35, 0.3, 1.0]
                    } else {
                        [1.0, 1.0, 1.0, 1.0]
                    },
                    [0.0, 0.0, 0.0, 1.0],
                    &mut out,
                );
                right_y += h * 1.05;
            }
            // Live speedometer (top-right slot; coins & fruit are now drawn authentically in the Rovio top-left pill & top-center bar)
            {
                let sc = scale * 0.60;
                let kmh = (self.player.speed() * 3.6).round() as i32;
                let spd_txt = format!("{kmh} KM/H");
                crate::hud::outlined(
                    &tx.body_font,
                    &spd_txt,
                    right_x(&spd_txt, sc),
                    right_y,
                    sc,
                    [0.92, 0.96, 1.0, 0.92],
                    [0.0, 0.0, 0.0, 0.92],
                    &mut out,
                );
                right_y += h * 0.72;
            }
            // Dedicated HUD readout for Jenga (tries, remaining pigs, score) and special modes
            if let Some(j) = &self.jenga {
                let sc = scale * 0.56;
                let tries_txt = format!("JENGA  TRIES {}/{}", j.tries, crate::modes::jenga::TRIES);
                crate::hud::outlined(
                    &tx.body_font,
                    &tries_txt,
                    right_x(&tries_txt, sc),
                    right_y,
                    sc,
                    [1.0, 0.88, 0.30, 0.96],
                    [0.0, 0.0, 0.0, 0.95],
                    &mut out,
                );
                right_y += h * 0.65;
                let score_txt = format!("SCORE {}", j.score as i64);
                crate::hud::outlined(
                    &tx.body_font,
                    &score_txt,
                    right_x(&score_txt, sc),
                    right_y,
                    sc,
                    [0.55, 1.0, 0.65, 0.96],
                    [0.0, 0.0, 0.0, 0.95],
                    &mut out,
                );
            } else {
                let badge = match self.rs.mode {
                    GameMode::Intro | GameMode::Intro2 | GameMode::Intro3 => Some("TUTORIAL RACE"),
                    GameMode::Lmr => Some("LOCAL VERSUS"),
                    GameMode::Qmr => Some("QUICK RACE (BOTS)"),
                    GameMode::Tmr => Some("TEAM RACE (BOTS)"),
                    _ => None,
                };
                if let Some(txt) = badge {
                    let sc = scale * 0.50;
                    crate::hud::outlined(
                        &tx.body_font,
                        txt,
                        right_x(txt, sc),
                        right_y,
                        sc,
                        [1.0, 0.88, 0.40, 0.92],
                        [0.0, 0.0, 0.0, 0.90],
                        &mut out,
                    );
                }
            }
            // CAPTURE THE CROWN! top-center golden status banner
            if let Some(c) = self.crown.as_ref() {
                let holding = c.holder == 0;
                let bw = 460.0;
                let bh = 52.0;
                let bx = (STAGE_W - bw) * 0.5;
                let by = 24.0;
                let bg = if holding {
                    [0.92, 0.68, 0.08]
                } else {
                    [0.10, 0.13, 0.22]
                };
                let rim = [1.0, 0.90, 0.30];
                out.push(solid(
                    tx.white,
                    [bx - 3.0, by - 3.0, bw + 6.0, bh + 6.0],
                    rim,
                    0.95,
                ));
                out.push(solid(tx.white, [bx, by, bw, bh], bg, 0.92));
                let status = if holding {
                    format!("YOU HOLD THE CROWN!   {:.1}s", c.player_hold_s)
                } else {
                    format!("STEAL THE CROWN!   YOUR HOLD {:.1}s", c.player_hold_s)
                };
                let col = if holding {
                    [0.12, 0.07, 0.01, 1.0]
                } else {
                    [1.0, 0.92, 0.42, 1.0]
                };
                tx.body_font
                    .draw_centered(&status, STAGE_W * 0.5, by + 13.0, 0.62, col, &mut out);
            }
            // Floating v1 Style / Aggression Popups (`RAM! +250`, `SCRAPE! +150`, `OPPONENT TRASHED! +750`, `CROWN STOLEN! +500`)
            for (idx, p) in self.style_popups.iter().enumerate() {
                let t = (p.age / p.max_age).clamp(0.0, 1.0);
                let alpha = if t < 0.7 { 1.0 } else { (1.0 - t) / 0.3 };
                let py = STAGE_H * 0.30 - t * 62.0 - idx as f32 * 44.0;
                let txt = if p.points > 0 {
                    format!("{}  +{}", p.label, p.points)
                } else {
                    p.label.clone()
                };
                let sc = 0.92 + (1.0 - t).min(0.25) * 0.6;
                crate::hud::outlined(
                    &tx.title_font,
                    &txt,
                    STAGE_W * 0.5 - tx.title_font.measure(&txt, sc) * 0.5,
                    py,
                    sc,
                    [p.color[0], p.color[1], p.color[2], alpha],
                    [0.0, 0.0, 0.0, alpha * 0.92],
                    &mut out,
                );
            }
            // Pre-race Power-Up toggle pills while on the slingshot ([1] KingSling, [2] AutoRepair, [3] SpeedBooster)
            if slingshot {
                let pills = [
                    (0usize, "[1] KING SLING"),
                    (1usize, "[2] AUTO REPAIR"),
                    (2usize, "[3] SPEED BOOST"),
                ];
                let pw = 250.0;
                let ph = 42.0;
                let gap = 16.0;
                let total_w = 3.0 * pw + 2.0 * gap;
                let x0 = (STAGE_W - total_w) * 0.5;
                let py = STAGE_H - 94.0;
                for (i, (idx, label)) in pills.iter().enumerate() {
                    let active = self.extras.powerups.chosen[*idx];
                    let x = x0 + i as f32 * (pw + gap);
                    let bg = if active { [0.96, 0.72, 0.10] } else { [0.06, 0.09, 0.16] };
                    let border = if active { [1.0, 0.96, 0.65] } else { [0.45, 0.55, 0.70] };
                    out.push(solid(tx.white, [x - 2.0, py - 2.0, pw + 4.0, ph + 4.0], border, if active { 0.95 } else { 0.45 }));
                    out.push(solid(tx.white, [x, py, pw, ph], bg, if active { 0.95 } else { 0.78 }));
                    let sc = 0.54;
                    let col = if active { [0.12, 0.08, 0.02, 1.0] } else { [0.92, 0.95, 1.0, 0.90] };
                    tx.body_font.draw_centered(label, x + pw * 0.5, py + 10.0, sc, col, &mut out);
                }
            }
            // NOT original: keyboard help for the PC port (the original is touch / tilt only).
            let help = if slingshot {
                "HOLD DOWN / DRAG TO LAUNCH    [1-3] POWER-UPS    ESC PAUSE"
            } else {
                "LEFT / RIGHT STEER   DOWN BRAKE   E ABILITY   R RESPAWN   ESC PAUSE"
            };
            tx.body_font.draw_centered(
                help,
                STAGE_W / 2.0 + 1.5,
                STAGE_H - 22.0 + 1.5,
                0.5,
                [0.0, 0.0, 0.0, 0.6],
                &mut out,
            );
            tx.body_font.draw_centered(
                help,
                STAGE_W / 2.0,
                STAGE_H - 22.0,
                0.5,
                [1.0, 1.0, 1.0, 0.75],
                &mut out,
            );
        }

        // finish banner / results
        match self.stage {
            Stage::Countdown => {}
            Stage::Racing | Stage::Finishing => {
                if self.finish_banner > 0.0 || self.stage == Stage::Finishing {
                    Self::shadow(
                        &tx.title_font,
                        "FINISH!",
                        STAGE_W / 2.0,
                        STAGE_H * 0.36,
                        1.6,
                        [1.0, 0.9, 0.3, 1.0],
                        &mut out,
                    );
                }
            }
            Stage::Results => self.results_panel(tx, &mut out),
        }
        if self.paused && self.stage != Stage::Results {
            self.pause_panel(tx, &mut out);
        }
        out
    }

    pub const PAUSE_ICON_BTN: [f32; 4] = [0.0, 0.0, 120.0, 120.0];
    pub const ABILITY_ICON_BTN: [f32; 4] = [STAGE_W - 210.0, 260.0, 210.0, 210.0];
    pub const PAUSE_RESUME_BTN: [f32; 4] = [710.0, 380.0, 500.0, 84.0];
    pub const PAUSE_RESTART_BTN: [f32; 4] = [710.0, 490.0, 500.0, 84.0];
    pub const PAUSE_EXIT_BTN: [f32; 4] = [710.0, 600.0, 500.0, 84.0];

    fn pause_panel(&self, tx: &Textures, out: &mut Vec<Draw>) {
        out.push(solid(tx.white, [0.0, 0.0, STAGE_W, STAGE_H], [0.0, 0.0, 0.0], 0.62));
        let panel = [620.0, 210.0, 680.0, 535.0];
        // Sleek dark translucent Rovio glass modal with subtle golden rim
        out.push(solid(tx.white, panel, [0.06, 0.09, 0.16], 0.90));
        out.push(solid(tx.white, [panel[0], panel[1], panel[2], 6.0], [1.0, 0.82, 0.22], 0.95));
        out.push(solid(tx.white, [panel[0], panel[1] + panel[3] - 4.0, panel[2], 4.0], [1.0, 0.82, 0.22], 0.55));
        out.push(solid(tx.white, [panel[0], panel[1], 3.0, panel[3]], [1.0, 0.82, 0.22], 0.45));
        out.push(solid(tx.white, [panel[0] + panel[2] - 3.0, panel[1], 3.0, panel[3]], [1.0, 0.82, 0.22], 0.45));
        Self::shadow(
            &tx.title_font,
            "PAUSED",
            STAGE_W / 2.0,
            292.0,
            1.28,
            [1.0, 1.0, 1.0, 1.0],
            out,
        );
        let btns = [
            (Self::PAUSE_RESUME_BTN, "green", "RESUME"),
            (Self::PAUSE_RESTART_BTN, "orange", "RESTART"),
            (Self::PAUSE_EXIT_BTN, "blue", "EXIT TO MAP"),
        ];
        for (rect, style, label) in btns {
            if !tx.hud.draw_pill(style, rect, 1.0, out) {
                out.push(solid(tx.white, rect, [0.16, 0.52, 0.22], 0.96));
            }
            Self::shadow(
                &tx.body_font,
                label,
                rect[0] + rect[2] * 0.5,
                rect[1] + rect[3] * 0.51,
                0.86,
                [1.0, 1.0, 1.0, 1.0],
                out,
            );
        }
    }

    /// Click target in `Scene::Event`: pause menu buttons, results buttons, or HUD pause / ability icons.
    pub fn ui_hit(&self, x: f32, y: f32) -> Option<&'static str> {
        if self.stage == Stage::Results {
            return self.results_hit(x, y);
        }
        if self.paused {
            if crate::ui::contains(Self::PAUSE_RESUME_BTN, x, y) {
                return Some("resume");
            }
            if crate::ui::contains(Self::PAUSE_RESTART_BTN, x, y) {
                return Some("restart");
            }
            if crate::ui::contains(Self::PAUSE_EXIT_BTN, x, y) {
                return Some("exit");
            }
            return None;
        }
        if crate::ui::contains(Self::PAUSE_ICON_BTN, x, y) {
            return Some("pause");
        }
        if self.extras.has_ability() && crate::ui::contains(Self::ABILITY_ICON_BTN, x, y) {
            return Some("ability");
        }
        None
    }

    /// Original 2.9.2 music atom for the current race / boss / results state.
    pub fn music_track(&self) -> &'static str {
        if self.stage == Stage::Results {
            if self.summary.as_ref().is_some_and(|s| s.success) {
                return "ABY_music_win_race";
            }
            return "ABY_music_lose_race";
        }
        if matches!(self.rs.mode, GameMode::BossBattle | GameMode::BossFruitRush) {
            return "ABY_music_boss_battle";
        }
        match self.rs.event.theme {
            3 => "ABY_music_rocky_road",
            4 => "ABY_music_aerie_peaks",
            5 => "ABY_music_stunt",
            6 => "ABY_music_DLC_1",
            _ => "ABY_music_Cobalt",
        }
    }

    fn format_score_commas(n: i32) -> String {
        let s = n.abs().to_string();
        let mut out = String::new();
        for (i, ch) in s.chars().rev().enumerate() {
            if i > 0 && i % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        if n < 0 {
            out.push('-');
        }
        out.chars().rev().collect()
    }

    fn results_panel(&self, tx: &Textures, out: &mut Vec<Draw>) {
        let Some(res) = self.rs.results() else { return };
        let player = res.player.as_ref();
        // When captured on the exact frame results appear (`stage_time == 0.0`), render the settled
        // celebration state so screenshots show all earned stars & score; during live play (`dt > 0`),
        // `stage_time` advances smoothly through the elastic star pop-in and score count-up!
        let t = if self.stage_time < 0.005 {
            1.4
        } else {
            self.stage_time
        };
        let success = player.map(|p| p.success).unwrap_or(false);
        let cx = STAGE_W * 0.5;

        // Sleek centered translucent dark vertical victory column (`v2_results_event_cleared.jpg`)
        // over the live 3D victory track + exploding WinFireworks!
        let col_w = 1040.0;
        let col_x = cx - col_w * 0.5;
        out.push(solid(tx.white, [0.0, 0.0, STAGE_W, STAGE_H], [0.0, 0.0, 0.0], 0.28));
        out.push(solid(tx.white, [col_x, 0.0, col_w, STAGE_H], [0.04, 0.05, 0.08], 0.80));
        // Subtle vertical silver/gold accent lines framing the column
        let rim_col = if success { [1.0, 0.82, 0.22] } else { [0.95, 0.35, 0.30] };
        out.push(solid(tx.white, [col_x, 0.0, 4.0, STAGE_H], rim_col, 0.45));
        out.push(solid(tx.white, [col_x + col_w - 4.0, 0.0, 4.0, STAGE_H], rim_col, 0.45));

        // Bold display title (`EVENT CLEARED!` / `TRY AGAIN!`) with subtle slide-in
        let title_y = 88.0 - (1.0 - (t * 4.5).clamp(0.0, 1.0)) * 28.0;
        Self::shadow(
            &tx.title_font,
            if success { "EVENT CLEARED!" } else { "TRY AGAIN!" },
            cx,
            title_y,
            1.42,
            if success { [1.0, 1.0, 1.0, 1.0] } else { [1.0, 0.52, 0.42, 1.0] },
            out,
        );

        // Animated green XP gain callout right under the title (`v2_results_event_cleared.jpg`)
        let xp = self.summary.as_ref().map(|s| s.char_xp).unwrap_or(0);
        if xp > 0 {
            let xp_a = ((t - 0.12) * 4.0).clamp(0.0, 1.0);
            Self::shadow(
                &tx.title_font,
                &format!("XP +{xp}"),
                cx,
                168.0,
                0.86,
                [0.36, 0.96, 0.38, xp_a],
                out,
            );
        }

        // 3 huge golden 3D stars with sequential elastic pop-in + glowing rays + coin rewards directly below!
        if let Some(p) = player {
            let star_rewards = [200, 300, 500];
            let spacing = 265.0;
            let base_sz = 168.0;
            let star_cy = 298.0;
            for i in 0..3usize {
                let sx = cx + (i as f32 - 1.0) * spacing;
                let earned = (i as u8) < p.stars;
                // Elastic overshoot pop-in staggered per star (settles completely by t = 1.2s)
                let delay = 0.18 + i as f32 * 0.28;
                let prog = ((t - delay) * 3.4).clamp(0.0, 1.0);
                let pop = if earned {
                    if prog < 1.0 {
                        // Smooth cubic overshoot
                        let inv = 1.0 - prog;
                        1.0 - inv * inv * inv + (prog * std::f32::consts::PI).sin() * 0.28 * inv
                    } else {
                        1.0 + 0.03 * (t * 3.8 + i as f32 * 0.9).sin()
                    }
                } else {
                    1.0
                };
                // Always show the hollow star socket underneath so empty & pending stars read cleanly
                tx.hud.draw_path(
                    "uishared/abk_staroff.png",
                    [sx - base_sz * 0.5, star_cy - base_sz * 0.5, base_sz, base_sz],
                    0.9,
                    out,
                );
                if earned && prog > 0.01 {
                    let gsz = base_sz * (1.42 + 0.10 * (t * 3.2 + i as f32).cos()) * pop;
                    tx.hud.draw_path(
                        "uishared/abk_starglow.png",
                        [sx - gsz * 0.5, star_cy - gsz * 0.5, gsz, gsz],
                        0.60 * prog,
                        out,
                    );
                    let sz = base_sz * pop.max(0.01);
                    tx.hud.draw_path(
                        "uishared/abk_staron.png",
                        [sx - sz * 0.5, star_cy - sz * 0.5, sz, sz],
                        1.0,
                        out,
                    );
                }
                // Real Rovio coin icon + star reward amount underneath each star (`v2_results_event_cleared.jpg`)
                let coin_sz = 68.0;
                let coin_y = 408.0;
                let c_alpha = if earned { 1.0 } else { 0.35 };
                tx.hud.draw_path(
                    "uishared/abk_coin.png",
                    [sx - coin_sz * 0.5, coin_y, coin_sz, coin_sz],
                    c_alpha,
                    out,
                );
                Self::shadow(
                    &tx.body_font,
                    &format!("{}", star_rewards[i]),
                    sx,
                    coin_y + coin_sz + 24.0,
                    0.88,
                    if earned {
                        [1.0, 1.0, 1.0, 1.0]
                    } else {
                        [0.65, 0.68, 0.75, 0.55]
                    },
                    out,
                );
            }

            // Animated score count-up (`SCORE 16,976` matching `v2_results_event_cleared.jpg`)
            let score_prog = (t / 1.05).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - score_prog) * (1.0 - score_prog);
            let shown_score = (p.score.total as f32 * eased).round() as i32;
            Self::shadow(
                &tx.body_font,
                "SCORE",
                cx,
                554.0,
                0.92,
                [0.88, 0.92, 1.0, 0.95],
                out,
            );
            Self::shadow(
                &tx.title_font,
                &Self::format_score_commas(shown_score),
                cx,
                618.0,
                1.38,
                [1.0, 1.0, 1.0, 1.0],
                out,
            );
        }

        // Compact position / coin / rank-up / level-up summary strip
        let place = player.map(|p| p.position.max(1) as usize).unwrap_or(1);
        let suffix = match place {
            1 => "ST",
            2 => "ND",
            3 => "RD",
            _ => "TH",
        };
        if let Some(s) = &self.summary {
            let total_coins = s.coins_collected + s.bonus_coins + s.reward_coins;
            let mut tags = vec![format!("{place}{suffix} PLACE"), format!("+{total_coins} COINS")];
            if s.first_clear {
                tags.push("FIRST CLEAR!".into());
            }
            if let Some((a, b)) = s.rank_up {
                tags.push(format!("RANK {a} -> {b}!"));
            }
            if let Some((name, a, b)) = &s.char_level_up {
                tags.push(format!("{name} LVL {a} -> {b}!"));
            }
            Self::shadow(
                &tx.body_font,
                &tags.join("   •   "),
                cx,
                694.0,
                0.76,
                [1.0, 0.90, 0.42, 1.0],
                out,
            );
        }

        // Compact 3-row race standings readout
        for (i, row) in res.rows.iter().enumerate().take(3) {
            let y = 744.0 + i as f32 * 36.0;
            let (x0, x1) = (col_x + 150.0, col_x + col_w - 150.0);
            if row.is_player {
                out.push(solid(
                    tx.white,
                    [x0 - 16.0, y - 16.0, x1 - x0 + 32.0, 32.0],
                    [1.0, 0.80, 0.20],
                    0.22,
                ));
            }
            let color = if row.is_player {
                [1.0, 0.92, 0.45, 1.0]
            } else {
                [0.92, 0.94, 0.98, 0.88]
            };
            let name = if row.id == 0 {
                "YOU".to_string()
            } else {
                self.ai
                    .get(row.id - 1)
                    .map(|a| pretty_racer_name(&a.name))
                    .unwrap_or_default()
            };
            tx.body_font.draw(&format!("{}.", row.position), x0, y - 12.0, 0.72, color, out);
            tx.body_font.draw(&name, x0 + 48.0, y - 12.0, 0.72, color, out);
            let time = match row.time_s {
                Some(tm) => Self::clock_text(tm),
                None => "DNF".to_string(),
            };
            let w = tx.body_font.width(&time, 0.72);
            tx.body_font.draw(&time, x1 - w, y - 12.0, 0.72, color, out);
        }

        // Authentic 3-slice metallic Rovio pill buttons (`RETRY` blue + `CONTINUE` glowing orange, `v2_results_event_cleared.jpg`)
        let retry_btn = Self::RESULTS_RETRY_BTN;
        let cont_btn = Self::RESULTS_CONTINUE_BTN;
        if !tx.hud.draw_pill("blue", retry_btn, 1.0, out) {
            out.push(solid(tx.white, retry_btn, [0.18, 0.42, 0.68], 0.95));
        }
        Self::shadow(
            &tx.body_font,
            "RETRY",
            retry_btn[0] + retry_btn[2] * 0.5,
            retry_btn[1] + retry_btn[3] * 0.5,
            0.96,
            [1.0, 1.0, 1.0, 1.0],
            out,
        );
        let cont_pulse = 1.0 + 0.025 * (t * 4.5).sin();
        let cw = cont_btn[2] * cont_pulse;
        let ch = cont_btn[3] * cont_pulse;
        let cont_draw = [
            cont_btn[0] + (cont_btn[2] - cw) * 0.5,
            cont_btn[1] + (cont_btn[3] - ch) * 0.5,
            cw,
            ch,
        ];
        if !tx.hud.draw_pill("orange", cont_draw, 1.0, out) {
            out.push(solid(tx.white, cont_draw, [0.92, 0.48, 0.08], 0.95));
        }
        Self::shadow(
            &tx.body_font,
            "CONTINUE",
            cont_btn[0] + cont_btn[2] * 0.5,
            cont_btn[1] + cont_btn[3] * 0.5,
            1.0,
            [1.0, 1.0, 1.0, 1.0],
            out,
        );
    }

    pub const RESULTS_RETRY_BTN: [f32; 4] = [520.0, 875.0, 340.0, 72.0];
    pub const RESULTS_CONTINUE_BTN: [f32; 4] = [1060.0, 875.0, 340.0, 72.0];

    pub fn results_hit(&self, x: f32, y: f32) -> Option<&'static str> {
        if self.stage != Stage::Results {
            return None;
        }
        if crate::ui::contains(Self::RESULTS_CONTINUE_BTN, x, y) {
            Some("continue")
        } else if crate::ui::contains(Self::RESULTS_RETRY_BTN, x, y) {
            Some("retry")
        } else {
            None
        }
    }

    /// One line per kart for the capture log.
    pub fn standings_text(&self) -> String {
        let mut s = String::new();
        for c in &self.rs.cars {
            s += &format!(
                "  kart {} pos {} spline {:.0}/{:.0} state {:?} t {:.1}\n",
                c.id,
                c.position,
                c.tracker.pos,
                self.rs
                    .track
                    .splines
                    .get(c.tracker.spline_id)
                    .map(|x| x.finish_pos)
                    .unwrap_or(0.0),
                c.state,
                c.time_s
            );
        }
        let _ = CarState::Racing;
        s
    }

    pub fn mode_state_text(&self) -> String {
        if let Some(j) = &self.jenga {
            return format!(
                "Jenga {:?} tries {}/{} score {} stars {}",
                j.state(),
                j.tries,
                crate::modes::jenga::TRIES,
                j.score as i64,
                j.stars()
            );
        }
        match &self.mode {
            Some(m) => format!(
                "{:?} {:?} score {} stars {}",
                m.kind(),
                m.state(),
                m.score(),
                m.stars()
            ),
            None => format!("no modes/* object ({})", self.mode_note),
        }
    }

    pub fn mode_state(&self) -> Option<ModeState> {
        self.jenga
            .as_ref()
            .map(|j| j.state())
            .or_else(|| self.mode.as_ref().map(|m| m.state()))
    }

    pub fn is_boss_kart(&self, id: usize) -> bool {
        id > 0 && self.ai.get(id - 1).map(|a| a.boss).unwrap_or(false)
    }

    pub fn draw_count_hint(&self) -> usize {
        self.item_models.len()
    }

    pub fn ai_grid(&self) -> Vec<(Vec3, f32)> {
        self.ai.iter().map(|a| a.grid).collect()
    }

    pub fn mode_timer(&self) -> Option<f32> {
        self.mode_timer
    }

    pub fn _unused(&self, _d: Draw3d) {}
}

/// Mode objects of `modes/*` for the event's game mode. They run beside `racerules` (which decides finish / score / stars).
#[allow(clippy::too_many_arguments)]
fn build_mode(
    event_xml: &str,
    rs: &RaceState,
    kart_count: usize,
    kart_cc: i32,
    event_cc: i32,
    campaign_index: Option<usize>,
    root: &Path,
    economy: &rr::Economy,
) -> (Option<Box<dyn GameModeRules>>, String) {
    use crate::modes::{boss, seedrush, timeattack, versus};
    let Some(header) = EventHeader::from_xml(event_xml) else {
        return (None, "event header not parsed by modes/eventdef".into());
    };
    let params = ModeParams {
        kart_count,
        kart_cc,
        event_cc,
        event_index: campaign_index.map(|i| i as i32).unwrap_or(-1),
        relative_cc: economy.relative_cc,
        ..ModeParams::default()
    };
    match rs.mode {
        GameMode::TimeAttack => (
            Some(Box::new(timeattack::TimeAttackMode::new(&header, params))),
            "modes/timeattack".into(),
        ),
        GameMode::SeedRush => {
            let mut m = seedrush::SeedRushMode::new(&header, params);
            m.set_player(0, true);
            (Some(Box::new(m)), "modes/seedrush".into())
        }
        GameMode::Versus => (
            Some(Box::new(versus::VersusMode::new(&header, params))),
            "modes/versus".into(),
        ),
        GameMode::BossBattle | GameMode::BossFruitRush => {
            match boss::BossEventDef::from_xml(event_xml)
                .and_then(|d| boss::BossBattle::from_eventdef(root, d))
            {
                Ok(b) => (
                    Some(Box::new(b)),
                    "modes/boss (boss abilities active)".into(),
                ),
                Err(e) => (None, format!("modes/boss not built: {e}")),
            }
        }
        GameMode::Slalom => (
            None,
            "slalom: items/slalom gates + racerules timer (modes/slalom is not driven)".into(),
        ),
        GameMode::Intro | GameMode::Intro2 | GameMode::Intro3 => {
            use crate::modes::intro::{IntroMode, IntroVariant};
            let variant = match rs.mode {
                GameMode::Intro => IntroVariant::Intro,
                GameMode::Intro2 => IntroVariant::Intro2,
                _ => IntroVariant::Intro3,
            };
            (
                Some(Box::new(IntroMode::new(variant, rs.event.stars))),
                format!("modes/intro ({variant:?} tutorial rules)"),
            )
        }
        GameMode::Lmr | GameMode::Qmr | GameMode::Tmr => {
            use crate::modes::multiplayer::{MpEventDef, MpKind, MpRankConfig, MultiplayerRaceMode};
            let rank = [
                root.join("xml/xml/global/mprank_config.xml"),
                root.join("xml_gameplay/misc/mprank_config.xml"),
            ]
            .into_iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .and_then(|x| MpRankConfig::from_xml(&x).ok());
            let kind = match rs.mode {
                GameMode::Lmr => MpKind::Lmr,
                GameMode::Qmr => MpKind::Qmr,
                _ => MpKind::Tmr,
            };
            let def = MpEventDef::from_xml(event_xml).unwrap_or(MpEventDef {
                kind,
                kart_count: kart_count as u32,
                environment: String::new(),
                difficulty_level: rs.event.difficulty.level,
                level_index: 0,
                tier: None,
                stars: rs.event.stars,
                splines: Vec::new(),
                difficulty_adjust: [0.0; 5],
                track_items: 0,
            });
            (
                Some(Box::new(MultiplayerRaceMode::new(def, rank, 0))),
                format!("modes/multiplayer ({kind:?} offline bots, {kart_count} karts)"),
            )
        }
        GameMode::Jenga => (None, "modes/jenga (typed host controller)".into()),
        GameMode::Race => (None, "race: racerules only (no mode object)".into()),
        m => (None, format!("{m:?}: racerules only")),
    }
}

fn pretty_racer_name(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "red" => "RED".into(),
        "black" => "BOMB".into(),
        "pink" => "STELLA".into(),
        "orange" => "BUBBLES".into(),
        "white" => "MATILDA".into(),
        "moustache_pig" | "moustache" => "FOREMAN PIG".into(),
        "king_pig" | "king" => "KING PIG".into(),
        "blue" | "blues" => "THE BLUES".into(),
        "big_red" | "terence" => "TERENCE".into(),
        "green" | "hal" => "HAL".into(),
        "helmet_pig" | "helmet" => "CORPORAL PIG".into(),
        "yellow" | "chuck" => "CHUCK".into(),
        "minion_pig" | "minion" => "MINION PIG".into(),
        other => other.to_ascii_uppercase(),
    }
}

fn format_event_reward(r: &crate::meta::Reward) -> String {
    match (r.kind.as_str(), r.sub.as_str()) {
        ("Currency", "Coins") => format!("+{} COINS", r.quantity),
        ("Currency", "Gems") => format!("+{} GEMS", r.quantity),
        ("Statistic", "XP") => format!("+{} XP", r.quantity),
        ("Token", "BLUE0001") => format!("+{} BLUEPRINTS", r.quantity),
        ("Token", "GACH0000") => format!("+{} TOOLBOX TICKET", r.quantity),
        ("Token", tok) => format!("+{} PART ({})", r.quantity, tok.to_ascii_uppercase()),
        ("Character", ch) => {
            let nice = match ch.to_ascii_lowercase().as_str() {
                "black" => "BOMB",
                "pink" => "STELLA",
                "orange" => "BUBBLES",
                "white" => "MATILDA",
                "blue" => "THE BLUES",
                "big_red" => "TERENCE",
                "green" => "HAL",
                "yellow" => "CHUCK",
                "red" => "RED",
                other => return format!("UNLOCKED {}!", other.replace('_', " ").to_ascii_uppercase()),
            };
            format!("UNLOCKED RACER: {nice}!")
        }
        ("Kart", k) => format!("UNLOCKED KART: {}!", k.to_ascii_uppercase()),
        (k, s) => format!("+{} {} {}", r.quantity, k.to_ascii_uppercase(), s.to_ascii_uppercase()),
    }
}

/// Output of a pairwise horizontal kart-vs-kart collision resolution.
#[derive(Clone, Copy, Debug)]
struct KartCollision {
    dp_a: Vec3,
    dp_b: Vec3,
    dv_a: Vec3,
    dv_b: Vec3,
    closing: f32,
    mid: Vec3,
}

/// Pairwise horizontal cylinder collision between two driving karts (`min_dist` = sum of radii).
/// Returns `None` if separated horizontally or vertically (`|dy| >= 1.65 m`, e.g. jump clearance).
fn kart_pair_collision(
    pos_a: Vec3,
    vel_a: Vec3,
    mass_a: f32,
    pos_b: Vec3,
    vel_b: Vec3,
    mass_b: f32,
    min_dist: f32,
) -> Option<KartCollision> {
    let delta = pos_b - pos_a;
    if delta.y.abs() >= 1.65 {
        return None;
    }
    let horiz = Vec3::new(delta.x, 0.0, delta.z);
    let dist_sq = horiz.length_squared();
    if dist_sq >= min_dist * min_dist {
        return None;
    }
    let (dist, normal) = if dist_sq > 1e-6 {
        let d = dist_sq.sqrt();
        (d, horiz / d)
    } else {
        (0.0, Vec3::X)
    };
    let pen = min_dist - dist;
    let inv_a = 1.0 / mass_a.max(1.0);
    let inv_b = 1.0 / mass_b.max(1.0);
    let inv_sum = inv_a + inv_b;
    let dp_a = -normal * (pen * inv_a / inv_sum);
    let dp_b = normal * (pen * inv_b / inv_sum);

    let closing = (vel_a - vel_b).dot(normal);
    let (dv_a, dv_b) = if closing > 0.0 {
        const RESTITUTION: f32 = 0.42;
        let j = (1.0 + RESTITUTION) * closing / inv_sum;
        (-normal * (j * inv_a), normal * (j * inv_b))
    } else {
        (Vec3::ZERO, Vec3::ZERO)
    };
    Some(KartCollision {
        dp_a,
        dp_b,
        dv_a,
        dv_b,
        closing,
        mid: (pos_a + pos_b) * 0.5,
    })
}

/// Guardrail / outer-corridor boundary deflection for a grounded kart against its track spline node.
/// Only engages within the shoulder band `(half_w, half_w + 3.5]` so off-spline shortcuts and ramps stay free.
fn corridor_wall_deflect(
    pos: Vec3,
    vel: Vec3,
    node_pos: Vec3,
    node_side: Vec3,
    half_w: f32,
) -> Option<(Vec3, Vec3)> {
    let side = Vec3::new(node_side.x, 0.0, node_side.z).normalize_or_zero();
    if side.length_squared() < 0.5 {
        return None;
    }
    let lat = (pos - node_pos).dot(side);
    let abs_lat = lat.abs();
    if abs_lat <= half_w || abs_lat > half_w + 3.5 {
        return None;
    }
    let out_n = side * lat.signum();
    let dp = -out_n * (abs_lat - half_w);
    let v_out = vel.dot(out_n);
    let dv = if v_out > 0.0 {
        const WALL_RESTITUTION: f32 = 0.30;
        let mut reflected = vel - out_n * (v_out * (1.0 + WALL_RESTITUTION));
        if v_out > 2.5 {
            // Light guardrail friction scrub on hard scrapes without stopping the kart.
            let tang = reflected - out_n * reflected.dot(out_n);
            reflected -= tang * 0.04;
        }
        reflected - vel
    } else {
        Vec3::ZERO
    };
    Some((dp, dv))
}

#[cfg(test)]
mod kart_skin_tests {
    use super::*;
    use std::path::Path;

    fn chassis(root: &Path, folder: &str) -> bool {
        std::iter::once(root.join(format!("pak/cargeom/{folder}")))
            .chain(
                [
                    "telepod", "theme002", "theme003", "theme004", "theme005", "theme006",
                ]
                .into_iter()
                .map(|t| root.join(format!("pak/cars/{t}/cargeom/{folder}"))),
            )
            .any(|d| d.join("chassis_l02.xgm").is_file())
    }

    #[test]
    fn known_visual_models_map_to_upgrade_folders() {
        assert_eq!(
            kart_folder_for_visual_model("KART_RED1").as_deref(),
            Some("kart_red_upgrade1")
        );
        assert_eq!(
            kart_folder_for_visual_model("KART_KINGPIG5").as_deref(),
            Some("kart_kingpig_upgrade5")
        );
        assert!(kart_folder_candidates("KART_CHUCKSNOW_LTD5")
            .iter()
            .any(|f| f == "kart_chucksnow_ltd"));
        assert!(kart_folder_candidates("KART_TARGET_SUBZERO5")
            .iter()
            .any(|f| f == "kart_target_snow"));
    }

    #[test]
    fn every_tier_visual_model_has_a_chassis() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets292");
        if !root.join("xml/xml/global").is_dir() {
            return;
        }
        let mut missing = Vec::new();
        let mut n = 0usize;
        let rd = std::fs::read_dir(root.join("xml/xml/global")).unwrap();
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("kartdefinition") {
                continue;
            }
            let xml = std::fs::read_to_string(e.path()).unwrap();
            let doc = roxmltree::Document::parse(&xml).unwrap();
            for tier in doc.descendants().filter(|n| n.has_tag_name("Tier")) {
                let Some(vm) = tier.attribute("visualModel") else {
                    continue;
                };
                n += 1;
                if !kart_folder_candidates(vm).iter().any(|f| chassis(&root, f)) {
                    missing.push(vm.to_string());
                }
            }
        }
        assert!(
            missing.is_empty(),
            "{} of {n} visual models have no chassis: {missing:?}",
            missing.len()
        );
    }

    #[test]
    fn kart_pair_collision_separates_and_exchanges_impulse() {
        let a_pos = Vec3::new(0.0, 0.0, 0.0);
        let b_pos = Vec3::new(1.5, 0.0, 0.0);
        let a_vel = Vec3::new(10.0, 0.0, 0.0);
        let b_vel = Vec3::new(0.0, 0.0, 0.0);
        let col = kart_pair_collision(a_pos, a_vel, 100.0, b_pos, b_vel, 100.0, 2.25)
            .expect("overlapping karts must collide");
        // Separation should restore full min_dist = 2.25m
        let new_dist = ((b_pos + col.dp_b) - (a_pos + col.dp_a)).length();
        assert!((new_dist - 2.25).abs() < 1e-4, "new_dist={new_dist}");
        // Momentum conserved for equal masses: dv_a == -dv_b, A slows down and B accelerates
        assert!(col.dv_a.x < -5.0 && col.dv_b.x > 5.0);
        assert!((col.dv_a + col.dv_b).length() < 1e-4);
        assert!((col.closing - 10.0).abs() < 1e-4);

        // Vertical jump clearance ignores collision
        assert!(
            kart_pair_collision(a_pos, a_vel, 100.0, Vec3::new(1.0, 2.5, 0.0), b_vel, 100.0, 2.25)
                .is_none()
        );
        // Separated karts ignore collision
        assert!(
            kart_pair_collision(a_pos, a_vel, 100.0, Vec3::new(3.0, 0.0, 0.0), b_vel, 100.0, 2.25)
                .is_none()
        );
    }

    #[test]
    fn corridor_wall_deflect_bounces_shoulder_and_leaves_interior_and_far_free() {
        let node = Vec3::ZERO;
        let side = Vec3::X;
        let half_w = 7.0;
        // Inside corridor: untouched
        assert!(corridor_wall_deflect(Vec3::new(5.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 20.0), node, side, half_w).is_none());
        // Pushing past right guardrail: pushed back to x=7.0 and outward X velocity reflected inward
        let (dp, dv) = corridor_wall_deflect(Vec3::new(8.2, 0.0, 0.0), Vec3::new(6.0, 0.0, 20.0), node, side, half_w)
            .expect("should engage guardrail");
        assert!((8.2 + dp.x - 7.0).abs() < 1e-4);
        let new_vel = Vec3::new(6.0, 0.0, 20.0) + dv;
        assert!(new_vel.x < -1.0, "expected inward bounce, got {new_vel:?}");
        assert!(new_vel.z > 18.0, "forward speed should be mostly preserved, got {new_vel:?}");
        // Far off-spline shortcut: untouched
        assert!(corridor_wall_deflect(Vec3::new(14.0, 0.0, 0.0), Vec3::new(6.0, 0.0, 20.0), node, side, half_w).is_none());
    }

    #[test]
    fn ability_object_models_all_resolve_in_smackdefs() {
        assert!(!abilityrun::ABILITY_OBJECT_MODELS.is_empty());
        for &name in abilityrun::ABILITY_OBJECT_MODELS {
            assert!(
                crate::items::smackdefs::SMACKABLES
                    .iter()
                    .any(|s| s.name.eq_ignore_ascii_case(name)),
                "ability model {name} missing from SMACKABLES"
            );
        }
    }

    #[test]
    fn build_mode_supports_intro_and_offline_multiplayer_variants() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets292");
        if !root.join("xml_gameplay").is_dir() {
            return;
        }
        let cfg = RulesConfig::load(&root).unwrap();
        let eco = cfg.economy.clone();
        let empty_track = RaceTrack::default();
        for (mode_name, karts, expect_note) in [
            ("INTRO", 1usize, "modes/intro"),
            ("INTRO2", 1, "modes/intro"),
            ("INTRO3", 1, "modes/intro"),
            ("LMR", 2, "modes/multiplayer"),
            ("QMR", 4, "modes/multiplayer"),
            ("TMR", 6, "modes/multiplayer"),
        ] {
            let xml = format!(
                r#"<EventDefinition><Name tag="TEST" title="Test"/><Environment pathname="environments\theme002\tracks\run000" config="1"/><Character name="red"/><GameMode name="{mode_name}" kartcount="{karts}"/><Difficulty level="0.2"/><Stars Star1="1000" Star2="2000" Star3="3000"/></EventDefinition>"#
            );
            let rs = RaceState::new(&xml, empty_track.clone(), cfg.clone(), karts, 0).unwrap();
            let (m, note) = build_mode(&xml, &rs, karts, 50, 50, None, &root, &eco);
            assert!(m.is_some(), "{mode_name} should construct a GameModeRules object");
            assert!(
                note.contains(expect_note),
                "{mode_name} note {note:?} should mention {expect_note:?}"
            );
        }
    }

    #[test]
    fn crown_transfer_respects_holder_and_cooldown() {
        assert_eq!(crown_try_transfer(1, 0, 1, 0.0), Some(0));
        assert_eq!(crown_try_transfer(0, 0, 2, 0.0), Some(2));
        assert_eq!(crown_try_transfer(1, 0, 1, 0.4), None);
        assert_eq!(crown_try_transfer(2, 0, 1, 0.0), None);
        let mesh = crate::models::golden_crown();
        assert!(!mesh.vertices.is_empty());
        assert!(!mesh.indices.is_empty());
        assert_eq!(mesh.indices.len() % 3, 0);
    }
}
