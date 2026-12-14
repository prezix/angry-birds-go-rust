//! Screen flow of the front end, driven by the global-state names the 2.9.1 layouts emit
//! (`onClickedGlobalState` / `onTappedGlobalState`).
use crate::gfx::{Draw, SpriteRenderer};
use crate::ui::contains;
use crate::ui::{Rect, STAGE_H, STAGE_W};
use crate::uix::{Hit, UiSystem};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

const SCREENS: [&str; 7] = [
    "uilandingscreen",
    "uimapscreen",
    "uitopbar",
    "uisettingsscreen",
    "uishopscreen",
    "uikartgaragescreen",
    "uikartselectscreen",
];

#[derive(Clone, Debug, PartialEq)]
pub enum FlowEvent {
    None,
    StartDrive,
    StartEvent(usize),
    StartEventFile { path: String, crown: bool },
}

struct ShopCard {
    sku: String,
    title: String,
    subtitle: String,
    amount: String,
    price: String,
    price_sub: String,
    price_icon: String,
    icon: String,
    action: String,
    affordable: bool,
    highlight: bool,
}

/// A screen in the container (CScreenContainer entry, 0x60 bytes at +0x140).
struct Entry {
    /// the layers drawn together (e.g. map + top bar)
    layers: Vec<&'static str>,
    /// the states the container sent to it, with the time: "transition-in" by AddScreen, "transition-out" by
    /// PopScreen / DeleteChildren (CManager::SendStateChange to the screen and its whole tree)
    states: Vec<(String, f32)>,
    /// entry +0x198: popped / replaced, still drawn (without input) until its root animation stops
    closing: bool,
}

pub struct UiFlow {
    ui: UiSystem,
    /// Screens in the container, bottom first, including closing ones.
    stack: Vec<Entry>,
    /// the frame clock (seconds), for the transition animations
    now: f32,
    /// sounds started by screen states (transition-in / -out), for the window layer to play
    sounds: Vec<String>,
    hits: RefCell<Vec<Hit>>,
    pressed: Option<String>,
    split: std::cell::Cell<usize>,
    pub notice: Option<String>,
    /// CSettingsScreen::OnSoundSelected @0042a990: the settings flag (+0x43c, 1 = on) toggled by SoundSelected, shown
    /// as the SoundToggle state, applied as Mute/Unmute, and persisted in `Profile.settings`.
    pub sound_on: bool,
    /// CShopScreen::SetPendingTab: the active tab (0 gems, 1 coins, 2 parts, 3 bundle, 4 gacha).
    pub shop_tab: i32,
    /// Garage sub-tab: 0 = karts, 1 = racers, 2 = upgrades.
    pub garage_tab: i32,
    /// Selected episode theme filter in the garage (0..=4: Seedway, RockyRoad, Air, Stunt, SubZero).
    pub garage_theme: i32,
    /// Kart currently previewed/selected in the garage.
    pub garage_kart: String,
    /// Profile, economy and progression (assets292 definitions + the save file).
    pub meta: Option<crate::meta::Meta>,
    /// Campaign map (`campaignmapdefinition.xml`): the tile grid and its chapters; `page` is the chapter shown.
    map: CampaignMap,
    page: usize,
    transaction_seq: u64,
    /// Interactive Special Modes & Daily Races modal (`Daily 42`, `Jenga 3`, `Bots MP & Intro`, `Crown & Telepods`).
    pub special_modes_open: bool,
    pub special_tab: usize,
    pub daily_page: usize,
    daily_files: Vec<String>,
}

impl UiFlow {
    pub fn new(renderer: &mut SpriteRenderer, root: &Path) -> Result<UiFlow, String> {
        let mut ui = UiSystem::new(renderer, root)?;
        for name in SCREENS {
            if let Err(e) = ui.load_screen(renderer, name) {
                eprintln!("ui: could not load {name}: {e}");
            }
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let meta = match root
            .parent()
            .map(|p| p.join("assets292"))
            .map(|r| crate::meta::Meta::open(&r, Some(crate::meta::default_save_path()), now))
        {
            Some(Ok(m)) => Some(m),
            Some(Err(e)) => {
                eprintln!("meta game unavailable: {e}");
                None
            }
            None => None,
        };
        let map = load_campaign_map(&root.join("xml/xml/global/campaignmapdefinition.xml"));
        let sound_on = meta
            .as_ref()
            .map(|m| m.profile.settings.music_volume > 0.0 || m.profile.settings.sfx_volume > 0.0)
            .unwrap_or(true);
        let garage_kart = meta
            .as_ref()
            .map(|m| m.profile.selected_kart.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "SSKM".to_string());
        let garage_theme = meta
            .as_ref()
            .and_then(|m| m.data.kart(&garage_kart))
            .map(|k| k.theme_index.clamp(0, 4))
            .unwrap_or(0);
        let mut daily_files: Vec<String> = Vec::new();
        let der_dir = root.join("xml_gameplay").join("eventdef_other");
        if let Ok(entries) = std::fs::read_dir(&der_dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with("eventdef_der_") && name.ends_with(".xml") {
                    daily_files.push(format!("eventdef_other/{name}"));
                }
            }
            daily_files.sort();
        }
        Ok(UiFlow {
            ui,
            stack: Vec::new(),
            now: 0.0,
            sounds: Vec::new(),
            hits: RefCell::new(Vec::new()),
            pressed: None,
            split: std::cell::Cell::new(usize::MAX),
            notice: None,
            sound_on,
            shop_tab: 0,
            garage_tab: 0,
            garage_theme,
            garage_kart,
            meta,
            map,
            page: 0,
            transaction_seq: 0,
            special_modes_open: false,
            special_tab: 0,
            daily_page: 0,
            daily_files,
        })
    }

    pub fn open_landing(&mut self) {
        self.goto_screens(&[&["uilandingscreen"]]);
    }

    pub fn open_map(&mut self) {
        if let Some(m) = &self.meta {
            let next = m.next_campaign_level();
            if let Some(ch_idx) = self
                .map
                .chapters
                .iter()
                .position(|c| c.tiles.iter().any(|t| t.event == Some(next)))
            {
                self.page = ch_idx;
            }
        }
        self.goto_screens(&[&["uimapscreen", "uitopbar"]]);
    }

    /// Geometry folder for the kart currently previewed in the garage (or selected in the profile).
    pub fn preview_kart_folder(&self) -> Option<String> {
        let m = self.meta.as_ref()?;
        let id = if self.garage_kart.is_empty() {
            m.profile.selected_kart.as_str()
        } else {
            self.garage_kart.as_str()
        };
        let kv = m.kart_view(id)?;
        crate::eventrun::kart_folder_for_visual_model(&kv.visual_model)
    }

    /// CGameUICoordinator::GotoScreen: CScreenContainer::DeleteChildren @003d1434 sends "transition-out" to every
    /// screen and keeps the ones whose root animation is now running (flag +0x198) until it stops, deleting the rest;
    /// then AddScreen type 0 (new screens go after the closing ones, so they draw over them).
    fn goto_screens(&mut self, screens: &[&[&'static str]]) {
        let live: Vec<usize> = (0..self.stack.len())
            .filter(|&i| !self.stack[i].closing)
            .collect();
        for i in live {
            self.close(i);
        }
        for layers in screens {
            self.add(layers);
        }
        self.pressed = None;
        self.prune();
    }

    /// AddScreen @003d06d0: the screen enters the container and is sent "transition-in".
    fn add(&mut self, layers: &[&'static str]) {
        for layer in layers {
            let sounds = self.ui.state_sounds(layer, "transition-in", Self::show_list(layer));
            self.sounds.extend(sounds);
        }
        self.stack.push(Entry {
            layers: layers.to_vec(),
            states: vec![("transition-in".to_string(), self.now)],
            closing: false,
        });
    }

    /// PopScreen @003d0fc8: "transition-out" and the closing flag (a screen already closing is left alone).
    fn close(&mut self, i: usize) {
        let now = self.now;
        let Some(e) = self.stack.get_mut(i) else {
            return;
        };
        if e.closing {
            return;
        }
        e.closing = true;
        e.states.push(("transition-out".to_string(), now));
        let layers = e.layers.clone();
        for layer in layers {
            let sounds = self.ui.state_sounds(layer, "transition-out", Self::show_list(layer));
            self.sounds.extend(sounds);
        }
    }

    /// CScreenContainer::Process @003d1944: closing screens whose root animation has stopped are deleted.
    fn prune(&mut self) {
        let now = self.now;
        let ui = &self.ui;
        self.stack.retain(|e| {
            !e.closing
                || e.layers.iter().any(|l| {
                    ui.transition_remaining(
                        l,
                        crate::uianim::Clock {
                            states: &e.states,
                            now,
                        },
                    ) > 0.0
                })
        });
    }

    /// The frame clock: advances the transition animations and deletes screens that finished closing.
    pub fn set_time(&mut self, now: f32) {
        self.now = now;
        self.prune();
    }

    /// Sounds the screens' transition states started since the last call.
    pub fn take_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.sounds)
    }

    /// The top screen that is not closing (the one taking input).
    fn top(&self) -> Option<&Entry> {
        self.stack.iter().rev().find(|e| !e.closing)
    }

    fn live_count(&self) -> usize {
        self.stack.iter().filter(|e| !e.closing).count()
    }

    pub fn screen(&self) -> &'static str {
        self.top()
            .and_then(|e| e.layers.first())
            .copied()
            .unwrap_or("")
    }

    /// Esc / hardware back (CGameUICoordinator::BackButtonPressed): a pushed overlay (settings, shop) is dismissed;
    /// on the kart select the top bar's back is simulated (SimulateTopBarBackButton -> CKartSelectScreen::OnBack);
    /// false at the bottom of the stack (the map), where the window layer decides.
    pub fn back(&mut self) -> bool {
        if self
            .top()
            .is_some_and(|e| e.layers.contains(&"uikartselectscreen"))
        {
            self.act("topbarBackButton");
            return true;
        }
        if self.live_count() > 1 {
            if let Some(i) = self.stack.iter().rposition(|e| !e.closing) {
                self.close(i);
                self.prune();
            }
            true
        } else {
            false
        }
    }

    fn show_list(layer: &str) -> &'static [&'static str] {
        // windows the game code reveals although their layout starts them hidden
        match layer {
            "uilandingscreen" => &["Container"],
            // the Notification badges start visible in the layout; CMapScreen::UpdateDailyRaceNotification /
            // UpdateTournamentNotification and CTopBar show them only when there is something to report, which offline
            // there never is (the shop's free-toolbox badge condition is UNRESOLVED, so it stays hidden too)
            "uimapscreen" => &[
                "MapLayoutWindow",
                "!SourcePath",
                "!TournamentNotification",
                "!DailyRaceNotification",
                "!ShopNotification",
                "!NewsNotification",
                "ContextualPanel",
                "!DailyRacePanel",
                "!TournamentPanel",
                "!ChallengesPanel",
                "!EventPanel",
                "!LeaderboardPanel",
                "!GachaPanel",
            ],
            "uitopbar" => &["!NewCharacterNotification", "!UpgradeNotification"],
            "uishopscreen" => &["ShopLightPanel", "!ItemSource"],
            _ => &[],
        }
    }

    pub fn draws(&self) -> Vec<Draw> {
        let mut out = Vec::new();
        let mut all_hits = Vec::new();
        let mut split = None;
        // input goes to the top screen that is not closing
        let top = self.stack.iter().rposition(|e| !e.closing);
        for (depth, entry) in self.stack.iter().enumerate() {
            let clock = crate::uianim::Clock {
                states: &entry.states,
                now: self.now,
            };
            for layer in &entry.layers {
                let mut hits = Vec::new();
                let mut texts = HashMap::new();
                if *layer == "uitopbar" {
                    if matches!(self.screen(), "uishopscreen" | "uikartselectscreen") {
                        // Hide the central bird+kart loadout pill while shop/garage tabs are open so tabs stay unobstructed.
                        texts.insert("@hide:Loadout".to_string(), String::new());
                    }
                    if let Some(m) = &self.meta {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let t = m.topbar(now);
                        texts.insert("CoinLabel".to_string(), t.coins.to_string());
                        texts.insert("GemLabel".to_string(), t.gems.to_string());
                        texts.insert(
                            "EnergyLabel".to_string(),
                            format!("{}/{}", t.energy, t.energy_max),
                        );
                        texts.insert("RankLabel".to_string(), t.rank.to_string());
                        texts.insert("TokenLabel".to_string(), t.tickets.to_string());
                        // CTopBar::OnCCChanged: sprintf("%d%s", GetKartCC(selected kart), CLoc::String("CC"))
                        if t.kart_cc >= 0 {
                            texts.insert(
                                "KartCC".to_string(),
                                format!("{}{}", t.kart_cc, self.ui.string("CC")),
                            );
                        }
                        // CKartTintWindow::OnKartThemeChanged: tint = tint<GetActiveKartTheme()>
                        texts.insert(
                            "@state:UpgradePickupTarget".to_string(),
                            t.kart_theme.clamp(0, 4).to_string(),
                        );
                        // CCharacterIcon::SetCharacter with iconType="Full": the whole bird (ABK_head_<character>), not the
                        // square `character_<id>` portrait the layout names as a placeholder
                        let ch = if m.profile.selected_character.is_empty() {
                            "red"
                        } else {
                            m.profile.selected_character.as_str()
                        };
                        texts.insert(
                            "@texture:CharacterIcon".to_string(),
                            format!("character:UICharacters/ABK_head_{ch}.png"),
                        );
                    }
                }
                if *layer == "uimapscreen" {
                    self.campaign_panel_texts(&mut texts);
                    texts.insert(
                        "PageNumber".to_string(),
                        format!("{}/{}", self.page + 1, self.map.chapters.len().max(1)),
                    );
                    // CCampaignMapWindow's Title / ProgressionLabel links resolve inside its own window, where the 2.9.2 layout
                    // has no such labels, so the chapter title is not shown (an earlier "Title" text leaked into the
                    // contextual panel's title)
                }
                if *layer == "uisettingsscreen" {
                    // CSettingsScreen::PostCreateFixup: SoundToggle state = the sound flag; ControlsToggle state = the
                    // tilt-controls flag, always touch (0) here since the port has no motion steering
                    texts.insert(
                        "@state:SoundToggle".to_string(),
                        (self.sound_on as i32).to_string(),
                    );
                    texts.insert("@state:ControlsToggle".to_string(), "0".to_string());
                }
                if *layer == "uishopscreen" {
                    self.shop_texts(&mut texts);
                }
                if *layer == "uikartgaragescreen" {
                    self.garage_info_texts(&mut texts);
                }
                if *layer == "uikartselectscreen" {
                    self.garage_select_texts(&mut texts);
                }
                let at = out.len();
                let mut moved = Vec::new();
                if let Some(s) = self.ui.draw_animated(
                    layer,
                    Self::show_list(layer),
                    &texts,
                    &mut out,
                    &mut hits,
                    Some(clock),
                    &mut moved,
                ) {
                    // Tint the workshop's GO! pattern backdrop to match the selected episode's palette
                    // (Seedway crimson, Rocky Road amber, Air sky-blue, Stunt purple, Sub Zero ice-cyan)
                    // just like Angry Birds Go! 2.9.2 (`v2_workshop_kart`, `v2_kart_upgrade`).
                    if *layer == "uikartgaragescreen" && s > at {
                        let tint = match self.garage_theme {
                            1 => [0.92, 0.48, 0.18],
                            2 => [0.24, 0.62, 0.88],
                            3 => [0.58, 0.26, 0.74],
                            4 => [0.22, 0.70, 0.84],
                            _ => [0.86, 0.26, 0.19],
                        };
                        for d in &mut out[at..s] {
                            d.inst.tint[0] *= tint[0];
                            d.inst.tint[1] *= tint[1];
                            d.inst.tint[2] *= tint[2];
                        }
                    }
                    split.get_or_insert(s);
                }
                if *layer == "uilandingscreen" {
                    // Pulsing radiant starburst aura around the green GO! button so the landing screen feels alive
                    if let Some(go_hit) = hits
                        .iter()
                        .find(|h| h.action.eq_ignore_ascii_case("LandingScreen_NewUser"))
                    {
                        let r = go_hit.rect;
                        let cx = r[0] + r[2] * 0.5;
                        let cy = r[1] + r[3] * 0.5;
                        let pulse = 1.0 + 0.08 * (self.now * 3.8).sin();
                        let gs = r[2].max(r[3]) * 1.65 * pulse;
                        let ga = 0.36 + 0.16 * (self.now * 3.8).cos();
                        if let Some(d) = self.ui.sprite(
                            "UIShared/abk_starglow.png",
                            [cx - gs * 0.5, cy - gs * 0.5, gs, gs],
                            ga,
                        ) {
                            // Insert right after the background sky/stripes so it glows cleanly behind the GO! button
                            let pos = (at + 3).min(out.len());
                            out.insert(pos, d);
                        }
                    }
                }
                if *layer == "uimapscreen" {
                    self.campaign_markers(&mut out, &mut hits);
                }
                if *layer == "uikartselectscreen" {
                    self.garage_panel(&mut out, &mut hits);
                }
                if *layer == "uishopscreen" {
                    let (d0, h0) = (out.len(), hits.len());
                    self.shop_cards(&mut out, &mut hits);
                    // the cards are clones inside the shop's panelContainer (in Background) in the original, so they
                    // slide with it when the screen transitions out
                    if let Some((_, [dx, dy])) = moved
                        .iter()
                        .find(|(id, _)| id.eq_ignore_ascii_case("panelContainer"))
                        .or_else(|| moved.iter().find(|(id, _)| id.eq_ignore_ascii_case("Background")))
                    {
                        for d in &mut out[d0..] {
                            d.inst.rect[0] += dx;
                            d.inst.rect[1] += dy;
                        }
                        for h in &mut hits[h0..] {
                            h.rect[0] += dx;
                            h.rect[1] += dy;
                        }
                    }
                }
                if Some(depth) == top {
                    all_hits.extend(hits);
                }
            }
        }
        if self.special_modes_open {
            let mut modal_hits = Vec::new();
            self.special_modes_modal(&mut out, &mut modal_hits);
            all_hits = modal_hits;
        }
        *self.hits.borrow_mut() = all_hits;
        self.split.set(split.unwrap_or(usize::MAX));
        out
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<(String, Option<String>)> {
        self.hits
            .borrow()
            .iter()
            .rev()
            .find(|h| contains(h.rect, x, y) && h.action != "showTooltip")
            .map(|h| (h.action.clone(), h.sound.clone()))
    }

    pub fn pointer(&self, x: f32, y: f32) -> bool {
        self.hit_at(x, y).is_some()
    }

    pub fn press(&mut self, x: f32, y: f32) {
        self.pressed = self.hit_at(x, y).map(|h| h.0);
    }

    /// Returns the sound to play and what the window layer should do.
    pub fn release(&mut self, x: f32, y: f32) -> (Option<String>, FlowEvent) {
        let target = self.hit_at(x, y);
        let pressed = self.pressed.take();
        let Some((action, sound)) = target else {
            return (None, FlowEvent::None);
        };
        if pressed.as_deref() != Some(action.as_str()) {
            return (None, FlowEvent::None);
        }
        let event = self.act(&action);
        (sound, event)
    }

    /// CEventPushScreen: AddScreen type 2, over the screens below.
    fn push(&mut self, layers: &[&'static str]) {
        self.add(layers);
    }

    /// The layouts' own state names, translated the way each screen's HandleStateChange does before the coordinator
    /// sees them (decompiled: CMapScreen::HandleStateChange / OnGachaSelected, CTopBar::HandleStateChange,
    /// CSettingsScreen::HandleStateChange / OnCloseWindow, CShopScreen::HandleStateChange, CKartSelectScreen::OnBack).
    fn translate(&mut self, action: &str) -> Option<String> {
        let top = self.screen();
        Some(
            match action {
                "settings" => "settingsScreen",
                // CMapScreen::OnGachaSelected: CShopScreen::SetPendingTab(4) + "shopScreen"
                "gacha" => {
                    self.shop_tab = 4;
                    "shopScreen"
                }
                // CTopBar: "coinShop" -> SetPendingTab(1) + "shopScreen"
                "coinShop" => {
                    self.shop_tab = 1;
                    "shopScreen"
                }
                // CTopBar GemBuy `+` sends "shopScreen" directly -> open on Gems tab (0).
                "shopScreen" => {
                    self.shop_tab = 0;
                    "shopScreen"
                }
                // CTopBar: "charSelect" opens the garage on the Racers tab; "GarageButton" / "kartGarage" on Karts.
                "charSelect" => {
                    self.garage_tab = 1;
                    self.sync_garage_from_profile();
                    "kartGarage"
                }
                "GarageButton" | "kartGarage" => {
                    self.garage_tab = 0;
                    self.sync_garage_from_profile();
                    "kartGarage"
                }
                "CloseSettingsScreen" => "dismissSettingsScreen",
                "CloseShopScreen" => "dismissShopScreen",
                // both popups' TapOutsideWindow block
                "TapOutsideWindow" if top == "uisettingsscreen" => "dismissSettingsScreen",
                "TapOutsideWindow" if top == "uishopscreen" => "dismissShopScreen",
                // CKartSelectScreen::OnBack -> "mapScreen"; from upgrades back returns to karts; on shop dismisses shop.
                "topbarBackButton" if top == "uishopscreen" => "dismissShopScreen",
                "topbarBackButton"
                    if self
                        .top()
                        .is_some_and(|e| e.layers.contains(&"uikartselectscreen")) =>
                {
                    if self.garage_tab == 2 {
                        "GarageBackToKarts"
                    } else {
                        "mapScreen"
                    }
                }
                "topbarBackButton" => return None,
                other => other,
            }
            .to_string(),
        )
    }

    /// GameUI::CGameUICoordinator's state table (constructor @003c5838, decoded by `scripts/coordinator_states.py`):
    /// CEventGotoScreen = CGameUICoordinator::GotoScreen (CScreenContainer::DeleteChildren then AddScreen type 0: the
    /// screens below are gone), CEventPushScreen = AddScreen type 2 (drawn over the ones below, CScreenContainer::Render
    /// draws them all), CEventPopScreen = FindScreen + PopScreen. Returns false for states it does not know.
    fn coordinator(&mut self, state: &str) -> bool {
        match state {
            "mapScreen" => self.open_map(),
            "landingScreen" => self.open_landing(),
            // goto EScreen 13; CKartGarageScreen::PostCreateFixup then pushes "kartSelect" (or "kartUpgrade" in screen
            // mode 1, not reachable here)
            "kartGarage" => {
                self.goto_screens(&[&["uikartgaragescreen"], &["uikartselectscreen", "uitopbar"]]);
            }
            "shopScreen" => {
                if self.screen() != "uishopscreen" {
                    self.push(&["uishopscreen", "uitopbar"]);
                }
            }
            "settingsScreen" => {
                if self.screen() != "uisettingsscreen" {
                    self.push(&["uisettingsscreen"]);
                }
            }
            "dismissShopScreen" => self.pop_screen("uishopscreen"),
            "dismissSettingsScreen" => self.pop_screen("uisettingsscreen"),
            "dismissKartSelect" | "dismissKartGarage" => self.pop_screen("uikartselectscreen"),
            _ => return false,
        }
        true
    }

    /// CEventPopScreen: removes the named screen if it is in the container (and whatever was pushed over it).
    fn pop_screen(&mut self, layer: &str) {
        let found = self
            .stack
            .iter()
            .rposition(|e| !e.closing && e.layers.first() == Some(&layer));
        if let Some(i) = found {
            if i > 0 {
                // and whatever was pushed over it
                for j in (i..self.stack.len()).rev() {
                    self.close(j);
                }
                self.prune();
            }
        }
    }

    fn act(&mut self, action: &str) -> FlowEvent {
        let Some(action) = self.translate(action) else {
            return FlowEvent::None;
        };
        if self.coordinator(&action) {
            return FlowEvent::None;
        }
        match action.as_str() {
            "LandingScreen_NewUser" | "ExistingUser" => self.open_map(),
            "NextCampaignPage" => self.page = (self.page + 1) % self.map.chapters.len().max(1),
            "PreviousCampaignPage" => {
                self.page = (self.page + self.map.chapters.len().max(1) - 1)
                    % self.map.chapters.len().max(1)
            }
            // the campaign map: choosing an event or clicking GO! starts the campaign race
            a if a.starts_with("CampaignMarkerSelected:") => {
                return FlowEvent::StartEvent(
                    a["CampaignMarkerSelected:".len()..].parse().unwrap_or(0),
                )
            }
            "CampaignRaceSelected" => {
                let idx = self
                    .meta
                    .as_ref()
                    .map(|m| m.next_campaign_level())
                    .unwrap_or(0);
                return FlowEvent::StartEvent(idx);
            }
            "RaceModeSelected" | "OpenSpecialModes" => {
                self.special_modes_open = true;
            }
            "CloseSpecialModes" => {
                self.special_modes_open = false;
            }
            a if a.starts_with("SpecialTab:") => {
                self.special_tab = a["SpecialTab:".len()..].parse::<usize>().unwrap_or(0).min(3);
            }
            "DailyPagePrev" => {
                let pages = (self.daily_files.len().max(1) + 5) / 6;
                self.daily_page = (self.daily_page + pages - 1) % pages;
            }
            "DailyPageNext" => {
                let pages = (self.daily_files.len().max(1) + 5) / 6;
                self.daily_page = (self.daily_page + 1) % pages;
            }
            a if a.starts_with("StartEventFile:") => {
                self.special_modes_open = false;
                return FlowEvent::StartEventFile {
                    path: a["StartEventFile:".len()..].to_string(),
                    crown: false,
                };
            }
            a if a.starts_with("StartCrownFile:") => {
                self.special_modes_open = false;
                return FlowEvent::StartEventFile {
                    path: a["StartCrownFile:".len()..].to_string(),
                    crown: true,
                };
            }
            "CampaignMapPressed" => {}
            "SoundSelected" => {
                self.sound_on = !self.sound_on;
                let now = crate::meta::now_secs();
                if let Some(m) = self.meta.as_mut() {
                    let vol = if self.sound_on { 1.0 } else { 0.0 };
                    m.profile.settings.music_volume = vol;
                    m.profile.settings.sfx_volume = vol;
                    let _ = m.save(now);
                }
            }
            "CloseSettingsScreen" => self.pop_screen("uisettingsscreen"),
            "ControlsSelected" => {
                self.notice = Some(
                    "PC CONTROLS: ARROWS/AD STEER - DOWN BRAKE - E ABILITY - R RESPAWN - ESC PAUSE"
                        .into(),
                );
            }
            "AchievementSelected" => {
                if let Some(m) = &self.meta {
                    let stars: i32 = m.profile.campaign.iter().map(|c| c.best_stars).sum();
                    let cleared = m.profile.campaign.iter().filter(|c| c.completed).count();
                    let racers = m
                        .profile
                        .characters
                        .values()
                        .filter(|c| c.unlocked)
                        .count()
                        .max(1);
                    let karts = m.profile.karts.len();
                    self.notice = Some(format!(
                        "RANK {} - CLEARED {}/55 - STARS {}/165 - KARTS {} - RACERS {}/12",
                        m.rank_display(),
                        cleared,
                        stars,
                        karts,
                        racers
                    ));
                }
            }
            "CreditsSelected" => {
                self.notice =
                    Some("ANGRY BIRDS GO! RUST HYBRID PORT - NATIVE WGPU + OPUS AUDIO".into());
            }
            "GemsTab" => self.shop_tab = 0,
            "CoinsTab" => self.shop_tab = 1,
            "PartsTab" => self.shop_tab = 2,
            "BundleTab" => self.shop_tab = 3,
            "GachaTab" => self.shop_tab = 4,
            "KartTab" => self.garage_tab = 0,
            "CharTab" => self.garage_tab = 1,
            "GoToUpgradeScreen" => self.open_garage_upgrades(),
            "GoToBuyKartScreen" => self.buy_garage_kart(),
            "GarageBackToKarts" => self.garage_tab = 0,
            "GarageTierUp" => self.upgrade_garage_tier(),
            a if a.starts_with("GarageTheme:") => {
                if let Ok(t) = a["GarageTheme:".len()..].parse::<i32>() {
                    self.select_garage_theme(t);
                }
            }
            a if a.starts_with("GarageKart:") => {
                let id = a["GarageKart:".len()..].to_string();
                self.select_garage_kart(&id);
            }
            a if a.starts_with("GarageChar:") => {
                let ch = a["GarageChar:".len()..].to_string();
                self.select_garage_character(&ch);
            }
            a if a.starts_with("GarageUpgrade:") => {
                let stat = a["GarageUpgrade:".len()..].to_string();
                self.upgrade_garage_stat(&stat);
            }
            "energyInfo" => self.show_topbar_info("energy"),
            "coinInfo" => self.show_topbar_info("coins"),
            "gemInfo" => self.show_topbar_info("gems"),
            "tokenInfo" => self.show_topbar_info("tickets"),
            "rankInfo" => self.show_topbar_info("rank"),
            "blueprintInfo" => self.show_topbar_info("blueprints"),
            action if action.starts_with("ShopBuy:") => self.buy_shop_card(action),
            other => self.notice = Some(format!("{other}: NOT AVAILABLE OFFLINE")),
        }
        FlowEvent::None
    }
}

impl UiFlow {
    fn show_topbar_info(&mut self, kind: &str) {
        let Some(m) = &self.meta else { return };
        let now = crate::meta::now_secs();
        let t = m.topbar(now);
        self.notice = Some(match kind {
            "energy" => {
                if t.energy >= t.energy_max {
                    format!("ENERGY FULL ({}/{})", t.energy, t.energy_max)
                } else {
                    let mins = t.energy_next_secs / 60;
                    let secs = t.energy_next_secs % 60;
                    format!(
                        "ENERGY {}/{} - NEXT IN {}M {:02}S",
                        t.energy, t.energy_max, mins, secs
                    )
                }
            }
            "coins" => format!("COINS: {}", format_commas(t.coins)),
            "gems" => format!("GEMS: {}", format_commas(t.gems)),
            "tickets" => format!("TOOLBOX TICKETS: {}", format_commas(t.tickets)),
            "rank" => format!(
                "RANK {} - XP {}/{}",
                t.rank,
                format_commas(t.xp_total),
                format_commas(t.rank_max_xp)
            ),
            "blueprints" => format!("BLUEPRINTS: {}", format_commas(m.token_count("BLUE0001"))),
            _ => return,
        });
    }

    fn show_daily_race_status(&mut self) {
        let Some(m) = &self.meta else { return };
        let now = crate::meta::now_secs();
        let req_rank = m.data.economy.daily_race_unlock_rank;
        if m.rank_display() < req_rank {
            self.notice = Some(format!("DAILY RACES UNLOCK AT RANK {req_rank}"));
            return;
        }
        if let Some((idx, _cycle)) = m.daily_reward_now(now) {
            let day = &m.data.daily_races.rewards[idx];
            self.notice = Some(format!(
                "DAILY RACE ACTIVE: {} MILESTONES (RANK {})",
                day.milestones.len(),
                m.rank_display()
            ));
        } else {
            self.notice = Some("NO ACTIVE DAILY RACE SCHEDULED".into());
        }
    }

    fn sync_garage_from_profile(&mut self) {
        if let Some(m) = &self.meta {
            if !m.profile.selected_kart.is_empty() {
                self.garage_kart = m.profile.selected_kart.clone();
            }
            if let Some(def) = m.data.kart(&self.garage_kart) {
                self.garage_theme = def.theme_index.clamp(0, 4);
            }
        }
    }

    fn garage_info_texts(&self, texts: &mut HashMap<String, String>) {
        let Some(m) = &self.meta else { return };
        let id = if self.garage_kart.is_empty() {
            m.profile.selected_kart.as_str()
        } else {
            self.garage_kart.as_str()
        };
        if let Some(kv) = m.kart_view(id) {
            texts.insert("KartName".to_string(), self.loc_or(&kv.name_key, &kv.id));
            texts.insert("CurrentCC".to_string(), format!("{}CC", kv.cc));
            let max_cc = m
                .data
                .kart(id)
                .map(|def| {
                    let mut cc = def.base_cc;
                    if let Some(tiers) = m.data.upgrade_levels.get(id) {
                        for (t, tl) in tiers.iter().enumerate() {
                            if let Some(td) = def.tiers.get(t) {
                                for s in crate::meta::Stat::ALL {
                                    cc += td.cc_increase[s.idx()] * tl.stats[s.idx()].len() as i32;
                                }
                            }
                        }
                    }
                    cc
                })
                .unwrap_or(kv.cc);
            texts.insert("MaxCC".to_string(), format!("MAX {max_cc}"));
            texts.insert("@value:KartStars".to_string(), kv.stars.max(0).to_string());
        }
    }

    fn garage_select_texts(&self, texts: &mut HashMap<String, String>) {
        // Hide unpopulated template placeholders and static buy/upgrade templates; garage_panel draws live widgets.
        for id in [
            "KartSource",
            "CharSource",
            "EpisodeKart",
            "KartScroller",
            "CharScroller",
            "EpisodeSelect",
            "BuyButton",
            "UpgradeButton",
            "UpgradeButtonCompleted",
            "AbilityIconContainer",
            "AbilityInfo",
            "ThemeIcon",
        ] {
            texts.insert(format!("@hide:{id}"), String::new());
        }
        texts.insert(
            "@state:KartTab".to_string(),
            if self.garage_tab != 1 { "1" } else { "0" }.into(),
        );
        texts.insert(
            "@state:CharTab".to_string(),
            if self.garage_tab == 1 { "1" } else { "0" }.into(),
        );
        if let Some(m) = &self.meta {
            if self.garage_tab == 1 {
                let ch = if m.profile.selected_character.is_empty() {
                    "red"
                } else {
                    m.profile.selected_character.as_str()
                };
                let lvl = m
                    .profile
                    .characters
                    .get(ch)
                    .map(|c| c.level)
                    .unwrap_or(1);
                texts.insert(
                    "KartName".to_string(),
                    format!("{}  LVL {lvl}", character_display_name(ch)),
                );
            } else {
                // Match v2_workshop_kart.jpg & v2_kart_upgrade.jpg: the kart name/CC/stars live in the
                // bottom-right badge, leaving the upper-right clean for the Silver & Gold parts pill.
                texts.insert("@hide:KartName".to_string(), String::new());
                texts.insert("@hide:RacerAbilityPanel".to_string(), String::new());
            }
        }
    }

    fn kart_icon_sprite(&self, m: &crate::meta::Meta, k: &crate::meta::KartView) -> String {
        if let Some(img) = m.data.type_images.get(&("Kart".to_string(), k.id.clone())) {
            if self.ui.has_sprite(img) {
                return img.to_string();
            }
        }
        let vm = format!("UIKarts/{}.png", k.visual_model.to_ascii_lowercase());
        if self.ui.has_sprite(&vm) {
            return vm;
        }
        "UIKarts/kart_unknown.png".to_string()
    }

    fn garage_panel(&self, out: &mut Vec<Draw>, hits: &mut Vec<Hit>) {
        let Some(m) = &self.meta else { return };
        let u = STAGE_H / 100.0;
        let pulse = 0.5 + 0.5 * (self.now * 4.2).sin();
        // Episode metadata matching v2_workshop_kart.jpg (card back + episode emblem logo)
        let themes = [
            (0, "UIKartSelect/kart_back_seedway.png", "UIKartSelect/logo_seedway.png"),
            (1, "UIKartSelect/kart_back_rockyroad.png", "UIKartSelect/logo_rocky.png"),
            (2, "UIKartSelect/kart_back_air.png", "UIKartSelect/logo_air.png"),
            (3, "UIKartSelect/kart_back_stunt.png", "UIKartSelect/logo_stunt.png"),
            (4, "UIKartSelect/kart_back_subzero.png", "UIKartSelect/logo_snow.png"),
        ];
        let (_, active_card_back, active_logo) = themes[self.garage_theme.clamp(0, 4) as usize];

        // Left episode rail with real episode logos & glowing green selected border (v2_workshop_kart.jpg)
        if self.garage_tab != 1 {
            for (idx, (_, card_bg, logo)) in themes.iter().enumerate() {
                let r = [
                    1.4 * u,
                    18.4 * u + idx as f32 * 13.6 * u,
                    11.8 * u,
                    12.2 * u,
                ];
                let active = self.garage_theme == idx as i32;
                if active {
                    if let Some(d) = self.ui.sprite(card_bg, r, 1.0) {
                        out.push(d);
                    }
                    let grow = 0.6 * u + 0.25 * u * pulse;
                    if let Some(d) = self.ui.sprite(
                        "UIKarts/kart_back_select.png",
                        [r[0] - grow, r[1] - grow, r[2] + grow * 2.0, r[3] + grow * 2.0],
                        1.0,
                    ) {
                        out.push(d);
                    }
                } else if let Some(d) = self.ui.sprite_tint(
                    "UIKartSelect/kart_back_char.png",
                    r,
                    [0.72, 0.76, 0.82, 0.94],
                ) {
                    out.push(d);
                }
                if let Some(d) = self.ui.sprite_fit_tint(
                    logo,
                    [r[0] + 0.7 * u, r[1] + 0.9 * u, r[2] - 1.4 * u, r[3] - 1.8 * u],
                    if active {
                        [1.0, 1.0, 1.0, 1.0]
                    } else {
                        [0.85, 0.88, 0.92, 0.95]
                    },
                ) {
                    out.push(d);
                }
                hits.push(Hit {
                    rect: r,
                    action: format!("GarageTheme:{idx}"),
                    sound: Some("ABY_ui_forward".into()),
                    id: format!("garage_theme_{idx}"),
                });
            }
        }

        // Top-right area above the 3D turntable:
        // - Racer tab: ability description pill + circular metallic Ability Icon badge (`v2_workshop_racer.jpg`)
        // - Kart / Upgrade tabs: Silver & Gold Parts Inventory Pill (`v2_workshop_kart.jpg` & `v2_kart_upgrade.jpg`)
        let pill = [STAGE_W * 0.75 - 21.0 * u, 21.5 * u, 42.0 * u, 8.2 * u];
        if self.garage_tab == 1 {
            let ch = if m.profile.selected_character.is_empty() {
                "red"
            } else {
                m.profile.selected_character.as_str()
            };
            self.ui.label(
                character_ability_label(ch),
                pill,
                16.0,
                [0.10, 0.24, 0.44, 1.0],
                out,
            );
            // Circular metallic Ability Badge on far upper-right (`v2_workshop_racer.jpg`)
            let ab_sz = 14.5 * u * (1.0 + 0.025 * pulse);
            let ab_r = [STAGE_W - ab_sz - 3.2 * u, 14.5 * u, ab_sz, ab_sz];
            if let Some(d) = self.ui.sprite_fit("UIKartSelect/AbilityBorder.png", ab_r, 1.0) {
                out.push(d);
            }
            let ab_icon = format!("character:UICharacters/ability_{ch}.png");
            let pad = ab_sz * 0.16;
            if let Some(d) = self.ui.sprite_fit(
                &ab_icon,
                [ab_r[0] + pad, ab_r[1] + pad, ab_r[2] - pad * 2.0, ab_r[3] - pad * 2.0],
                1.0,
            ) {
                out.push(d);
            }
        } else {
            // Silver & Gold part counts for the selected kart (`v2_workshop_kart.jpg` / `v2_kart_upgrade.jpg`)
            let common_tok = format!("{}0000", self.garage_kart);
            let rare_tok = format!("{}0001", self.garage_kart);
            let silver_n = m.token_count(&common_tok);
            let gold_n = m.token_count(&rare_tok);
            let parts_pill = [STAGE_W - 47.0 * u, 13.5 * u, 44.0 * u, 11.4 * u];
            self.ui.pill_button("blue", parts_pill, 0.96, out);
            let tok_sz = 8.4 * u;
            let s_rect = [parts_pill[0] + 4.8 * u, parts_pill[1] + 1.5 * u, tok_sz, tok_sz];
            if let Some(d) = self.ui.sprite_fit("UIKartUpgrade/abk_pip_common.png", s_rect, 1.0) {
                out.push(d);
            }
            self.ui.label_shadow(
                &format!("{silver_n}"),
                [s_rect[0] + tok_sz + 0.5 * u, parts_pill[1], 8.5 * u, parts_pill[3]],
                23.0,
                [1.0; 4],
                out,
            );
            let g_rect = [parts_pill[0] + 22.8 * u, parts_pill[1] + 1.5 * u, tok_sz, tok_sz];
            if let Some(d) = self.ui.sprite_fit("UIKartUpgrade/abk_pip_rare.png", g_rect, 1.0) {
                out.push(d);
            }
            self.ui.label_shadow(
                &format!("{gold_n}"),
                [g_rect[0] + tok_sz + 0.5 * u, parts_pill[1], 8.5 * u, parts_pill[3]],
                23.0,
                [1.0; 4],
                out,
            );
        }

        let px = 30.8 * u;
        let py = 21.8 * u;
        let pw = 58.6 * u;
        let ph = 56.5 * u;

        if self.garage_tab == 0 {
            // 3x3 rounded-card kart grid with real kart portraits & black silhouettes for locked karts (`v2_workshop_kart.jpg`)
            let karts = m.kart_list(self.garage_theme);
            let cols = 3usize;
            let rows = 3usize;
            let gap = 1.8 * u;
            let cw = (pw - gap * (cols as f32 - 1.0)) / cols as f32;
            let ch = (ph - gap * (rows as f32 - 1.0)) / rows as f32;
            let bp = m.token_count("BLUE0001");
            for (i, k) in karts.iter().take(9).enumerate() {
                let col = i % cols;
                let row = i / cols;
                let rect = [
                    px + col as f32 * (cw + gap),
                    py + row as f32 * (ch + gap),
                    cw,
                    ch,
                ];
                let is_preview = self.garage_kart == k.id;
                let is_equipped = m.profile.selected_kart == k.id;
                if let Some(d) = self.ui.sprite(active_card_back, rect, 1.0) {
                    out.push(d);
                }
                if is_preview {
                    let grow = 0.7 * u + 0.3 * u * pulse;
                    if let Some(d) = self.ui.sprite(
                        "UIKarts/kart_back_select.png",
                        [
                            rect[0] - grow,
                            rect[1] - grow,
                            rect[2] + grow * 2.0,
                            rect[3] + grow * 2.0,
                        ],
                        1.0,
                    ) {
                        out.push(d);
                    }
                }
                let icon_name = self.kart_icon_sprite(m, k);
                let pad_x = cw * 0.08;
                let pad_y = ch * 0.08;
                let icon_r = [rect[0] + pad_x, rect[1] + pad_y, cw - pad_x * 2.0, ch - pad_y * 2.2];
                // Owned karts render vibrant full-color; locked karts render crisp black silhouette (v2_workshop_kart.jpg)
                let icon_tint = if k.owned {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.0, 0.0, 0.0, 0.94]
                };
                if let Some(d) = self.ui.sprite_fit_tint(&icon_name, icon_r, icon_tint) {
                    out.push(d);
                }
                // Subtle CC or lock badge along bottom edge of tile
                if k.owned {
                    let tag = if is_equipped {
                        format!("{}CC", k.cc)
                    } else {
                        format!("{}CC", k.cc)
                    };
                    self.ui.label_shadow(
                        &tag,
                        [rect[0] + 0.5 * u, rect[1] + rect[3] - 3.6 * u, rect[2] - 1.0 * u, 3.2 * u],
                        13.0,
                        if is_equipped {
                            [0.65, 1.0, 0.65, 1.0]
                        } else {
                            [1.0, 1.0, 1.0, 0.95]
                        },
                        out,
                    );
                } else if !k.rank_unlocked {
                    self.ui.label_shadow(
                        &format!("R{}", k.unlock_rank),
                        [rect[0] + 0.5 * u, rect[1] + rect[3] - 3.5 * u, rect[2] - 1.0 * u, 3.0 * u],
                        12.0,
                        [1.0, 0.92, 0.6, 0.95],
                        out,
                    );
                }
                hits.push(Hit {
                    rect,
                    action: format!("GarageKart:{}", k.id),
                    sound: Some("ABY_ui_forward".into()),
                    id: format!("garage_kart_{}", k.id),
                });
            }
            // Episode emblem logo in empty bottom-right space of the 3x3 grid (`v2_workshop_kart.jpg`)
            if karts.len() <= 7 {
                let logo_r = [
                    px + 1.0 * (cw + gap),
                    py + 2.0 * (ch + gap) + 1.0 * u,
                    cw * 2.0 + gap,
                    ch - 1.6 * u,
                ];
                if let Some(d) = self.ui.sprite_fit(active_logo, logo_r, 0.98) {
                    out.push(d);
                }
            }

            // Bottom primary glossy metallic 3-slice pill button (`UPGRADE` green / `BUY` purple)
            let btn = [px + 5.0 * u, 81.8 * u, pw - 10.0 * u, 11.4 * u];
            if let Some(kv) = m.kart_view(&self.garage_kart) {
                if kv.owned {
                    let glow_pad = 1.2 * u;
                    self.ui.pill_glow(
                        [
                            btn[0] - glow_pad,
                            btn[1] - glow_pad * 0.6,
                            btn[2] + glow_pad * 2.0,
                            btn[3] + glow_pad * 1.2,
                        ],
                        0.45 + 0.35 * pulse,
                        out,
                    );
                    self.ui.pill_button("green", btn, 1.0, out);
                    self.ui.label_shadow("UPGRADE", btn, 26.0, [1.0; 4], out);
                    hits.push(Hit {
                        rect: btn,
                        action: "GoToUpgradeScreen".into(),
                        sound: Some("ABY_ui_forward".into()),
                        id: "garage_upgrade_btn".into(),
                    });
                } else {
                    let can_buy = kv.rank_unlocked && bp >= kv.unlock_cost;
                    self.ui.pill_button(
                        if can_buy { "purple" } else { "blue" },
                        btn,
                        if can_buy { 1.0 } else { 0.85 },
                        out,
                    );
                    let label = if !kv.rank_unlocked {
                        format!("LOCKED - RANK {}", kv.unlock_rank)
                    } else {
                        format!("BUY ({} BP)", kv.unlock_cost)
                    };
                    self.ui.label_shadow(&label, btn, 21.0, [1.0; 4], out);
                    hits.push(Hit {
                        rect: btn,
                        action: "GoToBuyKartScreen".into(),
                        sound: Some("ABY_ui_forward".into()),
                        id: "garage_buy_btn".into(),
                    });
                }
            }
        } else if self.garage_tab == 1 {
            // Racers grid (12 story characters) on rounded sky-blue tiles with silhouettes (`v2_workshop_racer.jpg`)
            let chars = [
                "red",
                "black",
                "pink",
                "orange",
                "white",
                "moustache_pig",
                "king_pig",
                "blue",
                "big_red",
                "green",
                "helmet_pig",
                "yellow",
            ];
            let cols = 4usize;
            let rows = 3usize;
            let gap = 1.4 * u;
            let gx = px + 0.4 * u;
            let gw = pw - 0.8 * u;
            let cw = (gw - gap * (cols as f32 - 1.0)) / cols as f32;
            let ch = (ph - gap * (rows as f32 - 1.0)) / rows as f32;
            for (i, ch_id) in chars.iter().enumerate() {
                let col = i % cols;
                let row = i / cols;
                let rect = [
                    gx + col as f32 * (cw + gap),
                    py + row as f32 * (ch + gap),
                    cw,
                    ch,
                ];
                let st = m.profile.characters.get(*ch_id);
                let unlocked = st.map(|c| c.unlocked).unwrap_or(*ch_id == "red");
                let lvl = st.map(|c| c.level).unwrap_or(1);
                let selected = m.profile.selected_character.eq_ignore_ascii_case(ch_id)
                    || (m.profile.selected_character.is_empty() && *ch_id == "red");
                if let Some(d) = self.ui.sprite("UIKartSelect/kart_back_char.png", rect, 1.0) {
                    out.push(d);
                }
                if selected {
                    let grow = 0.6 * u + 0.28 * u * pulse;
                    if let Some(d) = self.ui.sprite(
                        "UIKarts/kart_back_select.png",
                        [
                            rect[0] - grow,
                            rect[1] - grow,
                            rect[2] + grow * 2.0,
                            rect[3] + grow * 2.0,
                        ],
                        1.0,
                    ) {
                        out.push(d);
                    }
                }
                let head = format!(
                    "character:UICharacters/ABK_head_{}.png",
                    character_head_slug(ch_id)
                );
                let head_tint = if unlocked {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.0, 0.0, 0.0, 0.94]
                };
                if let Some(d) = self.ui.sprite_fit_tint(
                    &head,
                    [
                        rect[0] + rect[2] * 0.14,
                        rect[1] + rect[3] * 0.08,
                        rect[2] * 0.72,
                        rect[3] * 0.62,
                    ],
                    head_tint,
                ) {
                    out.push(d);
                }
                self.ui.label_shadow(
                    character_display_name(ch_id),
                    [rect[0] + 0.4 * u, rect[1] + rect[3] * 0.68, rect[2] - 0.8 * u, 3.0 * u],
                    13.0,
                    if unlocked {
                        [1.0; 4]
                    } else {
                        [0.85, 0.90, 0.96, 0.92]
                    },
                    out,
                );
                if unlocked {
                    self.ui.label_shadow(
                        &format!("LVL {lvl}"),
                        [rect[0] + 0.4 * u, rect[1] + rect[3] * 0.83, rect[2] - 0.8 * u, 2.5 * u],
                        11.5,
                        [0.7, 1.0, 0.72, 1.0],
                        out,
                    );
                }
                hits.push(Hit {
                    rect,
                    action: format!("GarageChar:{ch_id}"),
                    sound: Some("ABY_ui_forward".into()),
                    id: format!("garage_char_{ch_id}"),
                });
            }
            // Pagination indicator dots below grid (`v2_workshop_racer.jpg`)
            let dot = 2.0 * u;
            let mid_x = gx + gw * 0.5;
            if let Some(d) = self.ui.sprite(
                "overlay:UISharedOverlays/indicator_on.png",
                [mid_x - dot * 1.4, 80.5 * u, dot, dot],
                1.0,
            ) {
                out.push(d);
            }
            if let Some(d) = self.ui.sprite(
                "overlay:UISharedOverlays/indicator_off.png",
                [mid_x + dot * 0.4, 80.5 * u, dot, dot],
                0.85,
            ) {
                out.push(d);
            }
        } else {
            // Upgrades panel (`v2_kart_upgrade.jpg`): 5 sleek horizontal stat bars with real stat icons,
            // checkmark / part-hex / dashed pips, and circular metallic green/grey/gold upgrade buttons!
            let Some(kv) = m.kart_view(&self.garage_kart) else {
                return;
            };
            let row_h = 10.0 * u;
            let gap = 1.4 * u;
            for (i, st) in kv.stats.iter().enumerate() {
                let rect = [px + 0.8 * u, py + 0.4 * u + i as f32 * (row_h + gap), pw - 1.6 * u, row_h];
                let (stat_name, stat_icon) = match st.stat {
                    crate::meta::Stat::TopSpeed => ("TOP SPEED", "UIShared/ABK_icon_acceleration.png"),
                    crate::meta::Stat::Handling => ("HANDLING", "UIShared/ABK_icon_handling.png"),
                    crate::meta::Stat::Strength => ("STRENGTH", "UIShared/ABK_icon_strength.png"),
                    crate::meta::Stat::Acceleration => {
                        ("ACCELERATION", "UIShared/ABK_icon_topspeed.png")
                    }
                    crate::meta::Stat::Grip => ("GRIP", "UIShared/ABK_icon_grip.png"),
                };
                // Dark blue horizontal track bar
                let bar_r = [rect[0] + 2.0 * u, rect[1] + 0.8 * u, rect[2] - 4.0 * u, rect[3] - 1.6 * u];
                if let Some(d) = self.ui.sprite("UIKartUpgrade/abk_bar_base.png", bar_r, 0.96) {
                    out.push(d);
                } else {
                    out.push(self.ui.solid(bar_r, [0.16, 0.28, 0.45], 0.95));
                }
                // Left circular white metallic stat icon (`v2_kart_upgrade.jpg`)
                let ico_sz = row_h * 0.92;
                let ico_r = [rect[0] + 0.4 * u, rect[1] + (row_h - ico_sz) * 0.5, ico_sz, ico_sz];
                if let Some(d) = self.ui.sprite_fit("UIShared/ABK_upgrade_icon_back.png", ico_r, 1.0) {
                    out.push(d);
                }
                let ip = ico_sz * 0.16;
                if let Some(d) = self.ui.sprite_fit(
                    stat_icon,
                    [ico_r[0] + ip, ico_r[1] + ip, ico_r[2] - ip * 2.0, ico_r[3] - ip * 2.0],
                    1.0,
                ) {
                    out.push(d);
                }
                // Upgrade step pips: green checkmark (done), part hex (next), dashed hollow (future)
                let total_pips = st.levels_in_tier.clamp(1, 7) as usize;
                let done = (st.level_in_tier + 1).clamp(0, total_pips as i32) as usize;
                let pip_sz = 5.4 * u;
                let pip_step = (pip_sz + 0.9 * u).min((rect[2] - 24.0 * u) / total_pips as f32);
                let pip_x0 = ico_r[0] + ico_sz + 1.6 * u;
                let pip_y = rect[1] + (row_h - pip_sz) * 0.5 - 0.6 * u;
                for p in 0..total_pips {
                    let pr = [pip_x0 + p as f32 * pip_step, pip_y, pip_sz, pip_sz];
                    let pip_spr = if p < done {
                        "UIKartUpgrade/abk_pip_full.png"
                    } else if p == done {
                        if st.next.as_ref().is_some_and(|(id, _, _)| id.ends_with("0002")) {
                            "UIKartUpgrade/abk_pip_epic.png"
                        } else if st.next.as_ref().is_some_and(|(id, _, _)| id.ends_with("0001")) {
                            "UIKartUpgrade/abk_pip_rare.png"
                        } else {
                            "UIKartUpgrade/abk_pip_common.png"
                        }
                    } else {
                        "UIKartUpgrade/abk_pip_empty.png"
                    };
                    if let Some(d) = self.ui.sprite_fit(pip_spr, pr, 1.0) {
                        out.push(d);
                    }
                }
                // Compact cost hint beneath pips
                if let Some((tok_id, tok_cost, coin_cost)) = &st.next {
                    let have_tok = m.token_count(tok_id);
                    self.ui.label(
                        &format!(
                            "{stat_name}  •  {}C + {have_tok}/{tok_cost} PARTS",
                            format_commas(*coin_cost)
                        ),
                        [pip_x0, rect[1] + row_h - 3.0 * u, rect[2] - 24.0 * u, 2.6 * u],
                        11.5,
                        [0.86, 0.94, 1.0, 0.95],
                        out,
                    );
                } else {
                    self.ui.label(
                        &format!("{stat_name}  •  MAXED"),
                        [pip_x0, rect[1] + row_h - 3.0 * u, rect[2] - 24.0 * u, 2.6 * u],
                        11.5,
                        [1.0, 0.92, 0.45, 1.0],
                        out,
                    );
                }
                // Right circular metallic upgrade button (`v2_kart_upgrade.jpg`)
                let btn_sz = row_h * 0.94;
                let btn = [
                    rect[0] + rect[2] - btn_sz - 0.6 * u,
                    rect[1] + (row_h - btn_sz) * 0.5,
                    btn_sz,
                    btn_sz,
                ];
                if st.next.is_some() {
                    let can = st.can_upgrade;
                    let scale = if can { 1.0 + 0.045 * pulse } else { 1.0 };
                    let bsz = btn_sz * scale;
                    let br = [
                        btn[0] + (btn_sz - bsz) * 0.5,
                        btn[1] + (btn_sz - bsz) * 0.5,
                        bsz,
                        bsz,
                    ];
                    let bg_spr = if can {
                        "UIShared/ABK_button_round_green.png"
                    } else {
                        "UIShared/ABK_button_round_grey.png"
                    };
                    if let Some(d) = self.ui.sprite_fit(bg_spr, br, 1.0) {
                        out.push(d);
                    }
                    let ap = bsz * 0.22;
                    if let Some(d) = self.ui.sprite_fit(
                        "UIShared/ABK_icon_upgrade.png",
                        [br[0] + ap, br[1] + ap, br[2] - ap * 2.0, br[3] - ap * 2.0],
                        1.0,
                    ) {
                        out.push(d);
                    }
                    hits.push(Hit {
                        rect: btn,
                        action: format!("GarageUpgrade:{stat_name}"),
                        sound: Some("ABY_ui_forward".into()),
                        id: format!("garage_upg_{i}"),
                    });
                } else {
                    if let Some(d) = self.ui.sprite_fit("UIShared/ABK_button_round_max.png", btn, 1.0) {
                        out.push(d);
                    }
                    let ap = btn_sz * 0.22;
                    if let Some(d) = self.ui.sprite_fit(
                        "UIShared/ABK_icon_tick.png",
                        [btn[0] + ap, btn[1] + ap, btn[2] - ap * 2.0, btn[3] - ap * 2.0],
                        1.0,
                    ) {
                        out.push(d);
                    }
                }
            }

            // Bottom row: authentic metallic 3-slice KARTS + TIER UP pills
            let back_btn = [px, 82.0 * u, pw * 0.36, 10.6 * u];
            self.ui.pill_button("blue", back_btn, 1.0, out);
            self.ui.label_shadow("KARTS", back_btn, 20.0, [1.0; 4], out);
            hits.push(Hit {
                rect: back_btn,
                action: "GarageBackToKarts".into(),
                sound: Some("ABY_ui_back".into()),
                id: "garage_back_karts".into(),
            });

            let tier_btn = [px + pw * 0.40, 82.0 * u, pw * 0.60, 10.6 * u];
            let style = if kv.can_upgrade_tier { "gold" } else { "blue" };
            self.ui.pill_button(style, tier_btn, if kv.can_upgrade_tier { 1.0 } else { 0.78 }, out);
            let tier_lbl = if kv.tier + 1 >= kv.tier_count {
                "MAX TIER".into()
            } else {
                format!("TIER UP ({} BP)", kv.tier_token_cost)
            };
            self.ui.label_shadow(&tier_lbl, tier_btn, 18.0, [1.0; 4], out);
            hits.push(Hit {
                rect: tier_btn,
                action: "GarageTierUp".into(),
                sound: Some("ABY_ui_forward".into()),
                id: "garage_tier_up".into(),
            });
        }
    }

    fn select_garage_theme(&mut self, theme: i32) {
        self.garage_theme = theme.clamp(0, 4);
        if let Some(m) = &self.meta {
            let list = m.kart_list(self.garage_theme);
            if !list.iter().any(|k| k.id == self.garage_kart) {
                if let Some(first) = list.iter().find(|k| k.owned).or(list.first()) {
                    self.garage_kart = first.id.clone();
                }
            }
        }
    }

    fn select_garage_kart(&mut self, id: &str) {
        self.garage_kart = id.to_string();
        let now = crate::meta::now_secs();
        if let Some(m) = self.meta.as_mut() {
            if m.select_kart(id) {
                let _ = m.save(now);
                let name = m
                    .kart_view(id)
                    .map(|k| self.loc_or(&k.name_key, &k.id))
                    .unwrap_or_else(|| id.to_string());
                self.notice = Some(format!("SELECTED KART: {name}"));
            } else if let Some(k) = m.kart_view(id) {
                self.notice = Some(format!(
                    "{}: NEEDS {} BLUEPRINTS (RANK {})",
                    self.loc_or(&k.name_key, &k.id),
                    k.unlock_cost,
                    k.unlock_rank
                ));
            }
        }
    }

    fn select_garage_character(&mut self, ch: &str) {
        let now = crate::meta::now_secs();
        if let Some(m) = self.meta.as_mut() {
            let unlocked = m
                .profile
                .characters
                .get(ch)
                .map(|c| c.unlocked)
                .unwrap_or(ch == "red");
            if unlocked {
                m.profile.selected_character = ch.to_string();
                let _ = m.save(now);
                self.notice = Some(format!("SELECTED RACER: {}", character_display_name(ch)));
            } else {
                self.notice = Some(format!(
                    "{} IS LOCKED - DEFEAT THEIR CHAPTER BOSS!",
                    character_display_name(ch)
                ));
            }
        }
    }

    fn open_garage_upgrades(&mut self) {
        let owned = self
            .meta
            .as_ref()
            .is_some_and(|m| m.is_kart_owned(&self.garage_kart));
        if owned {
            self.garage_tab = 2;
        } else {
            self.notice = Some("BUY THIS KART FIRST TO UPGRADE IT".into());
        }
    }

    fn buy_garage_kart(&mut self) {
        let now = crate::meta::now_secs();
        let id = self.garage_kart.clone();
        let Some(m) = self.meta.as_mut() else { return };
        match m.purchase_kart(&id) {
            Ok(()) => {
                m.select_kart(&id);
                let _ = m.save(now);
                self.notice = Some(format!("UNLOCKED AND EQUIPPED KART {id}!"));
            }
            Err(e) => self.notice = Some(e.to_string().to_uppercase()),
        }
    }

    fn upgrade_garage_stat(&mut self, stat_name: &str) {
        let stat = match stat_name {
            "ACCELERATION" => crate::meta::Stat::Acceleration,
            "HANDLING" => crate::meta::Stat::Handling,
            "TOP SPEED" => crate::meta::Stat::TopSpeed,
            "STRENGTH" => crate::meta::Stat::Strength,
            "GRIP" => crate::meta::Stat::Grip,
            _ => return,
        };
        let now = crate::meta::now_secs();
        let id = self.garage_kart.clone();
        let Some(m) = self.meta.as_mut() else { return };
        match m.upgrade_stat(&id, stat, now) {
            Ok(res) => {
                let _ = m.save(now);
                self.notice = Some(format!(
                    "UPGRADED {stat_name} TO LVL {} (+{} XP)",
                    res.new_level, res.xp_gained
                ));
            }
            Err(e) => self.notice = Some(e.to_string().to_uppercase()),
        }
    }

    fn upgrade_garage_tier(&mut self) {
        let now = crate::meta::now_secs();
        let id = self.garage_kart.clone();
        let Some(m) = self.meta.as_mut() else { return };
        match m.upgrade_tier(&id, now) {
            Ok(()) => {
                let _ = m.save(now);
                self.notice = Some(format!("KART {id} TIER UPGRADED!"));
            }
            Err(e) => self.notice = Some(e.to_string().to_uppercase()),
        }
    }

    fn loc_or(&self, key: &str, fallback: &str) -> String {
        let s = self.ui.string(key);
        if s.is_empty() || s == key {
            fallback.to_string()
        } else {
            s.to_ascii_uppercase()
        }
    }

    fn shop_texts(&self, texts: &mut HashMap<String, String>) {
        // These are templates/badges populated by CShopScreen at runtime in the original. The port renders
        // catalog-backed cards below, so the static placeholders and idle offer timers must not overlap them.
        for id in [
            "GemsWindow",
            "GachaItem",
            "BundleWindow",
            "PartsShopRotation",
            "GachaLightPanels",
            "ItemScroller",
            "TabNotification",
            "OfferIcon",
        ] {
            texts.insert(format!("@hide:{id}"), String::new());
        }
        let selected = match self.shop_tab {
            1 => "CoinsTab",
            2 => "PartsTab",
            3 => "BundleTab",
            4 => "GachaTab",
            _ => "GemsTab",
        };
        for tab in ["GemsTab", "CoinsTab", "PartsTab", "BundleTab", "GachaTab"] {
            texts.insert(
                format!("@state:{tab}"),
                if tab == selected { "1" } else { "0" }.into(),
            );
        }
    }

    fn shop_cards(&self, out: &mut Vec<Draw>, hits: &mut Vec<Hit>) {
        let Some(meta) = &self.meta else { return };
        let mut cards = Vec::new();
        if matches!(self.shop_tab, 0 | 1 | 3) {
            let category = match self.shop_tab {
                1 => "COINS",
                3 => "BUNDLE",
                _ => "GEMS",
            };
            for entry in meta.data.store.catalog(category).into_iter().take(5) {
                let (title, highlight) = match &entry.badge {
                    Some(badge) => (
                        self.loc_or(badge, &badge.replace('_', " ")),
                        true,
                    ),
                    None => (pack_display_title(&entry.sku, category), false),
                };
                let (amount, subtitle) = if category == "BUNDLE" {
                    bundle_summary(&entry.rewards)
                } else {
                    let bonus = if entry.free_display_amount > 0 {
                        format!("+{} FREE", format_commas(entry.free_display_amount))
                    } else {
                        String::new()
                    };
                    (reward_summary(&entry.rewards), bonus)
                };
                let (price, price_sub, price_icon, affordable, action) = match entry.price {
                    crate::meta::store::CatalogPrice::InGame { currency, amount } => {
                        let affordable = match currency.as_str() {
                            "Gems" => meta.profile.gems >= amount,
                            "Coins" => meta.profile.coins >= amount,
                            _ => false,
                        };
                        let icon = match currency.as_str() {
                            "Gems" => "shared:UIShared/ABK_Gem.png",
                            "Coins" => "shared:UIShared/ABK_Coin.png",
                            _ => "",
                        };
                        (
                            format!("{} {}", format_commas(amount), currency.to_ascii_uppercase()),
                            if affordable {
                                "TAP TO BUY".into()
                            } else {
                                format!("NEED {}", currency.to_ascii_uppercase())
                            },
                            icon.to_string(),
                            affordable,
                            format!("ShopBuy:store:{}", entry.sku),
                        )
                    }
                    crate::meta::store::CatalogPrice::ReceiptOnly { display_price, .. } => {
                        let price = display_price
                            .map(|p| format!("${p:.2}"))
                            .unwrap_or_else(|| "REAL IAP".into());
                        (
                            price,
                            "IAP OFFLINE".into(),
                            "UIShopScreen/NoConnection.png".into(),
                            false,
                            format!("ShopBuy:iap:{}", entry.sku),
                        )
                    }
                };
                let icon = if self.ui.has_sprite(&entry.thumbnail) {
                    entry.thumbnail
                } else {
                    fallback_shop_icon(&entry.sku, category)
                };
                cards.push(ShopCard {
                    sku: entry.sku,
                    title,
                    subtitle,
                    amount,
                    price,
                    price_sub,
                    price_icon,
                    icon,
                    action,
                    affordable,
                    highlight,
                });
            }
        } else if self.shop_tab == 2 {
            let tier_index = meta.data.store.best_parts_tier(meta.rank());
            if let Some(tier) = meta.data.store.parts_tiers.get(tier_index) {
                for (rarity, ids) in &tier.slots {
                    let Some(sku) = ids.first() else { continue };
                    let price = meta.parts_shop_price(rarity).unwrap_or(0);
                    let icon = meta
                        .data
                        .type_images
                        .get(&("Token".to_string(), sku.clone()))
                        .cloned()
                        .unwrap_or_default();
                    let owned = meta.profile.token(sku);
                    let kart_id = sku.get(0..4).unwrap_or(sku);
                    let kart_name = meta
                        .data
                        .kart(kart_id)
                        .map(|k| self.loc_or(&k.base_name, kart_id))
                        .unwrap_or_else(|| kart_id.to_string());
                    let affordable = price > 0 && meta.profile.coins >= price;
                    cards.push(ShopCard {
                        sku: sku.clone(),
                        title: format!("{} PART", rarity.to_ascii_uppercase()),
                        subtitle: kart_name,
                        amount: format!("1X PART (OWN: {})", format_commas(owned)),
                        price: format!("{} COINS", format_commas(price)),
                        price_sub: if affordable {
                            "TAP TO BUY".into()
                        } else {
                            "NEED COINS".into()
                        },
                        price_icon: "shared:UIShared/ABK_Coin.png".into(),
                        icon,
                        action: format!("ShopBuy:part:{rarity}:{sku}"),
                        affordable,
                        highlight: rarity.eq_ignore_ascii_case("Epic"),
                    });
                }
            }
        } else {
            let ticket = if meta.data.gacha.token_type.is_empty() {
                "GACH0000"
            } else {
                &meta.data.gacha.token_type
            };
            let ticket_have = meta.profile.token(ticket);
            if let Some(index) = meta.active_toolbox("Gacha") {
                let toolbox = &meta.data.gacha.toolboxes[index];
                let box_name = self.loc_or(&toolbox.name, &toolbox.name.replace('_', " "));
                let ticket_ok = toolbox.token_cost > 0 && ticket_have >= toolbox.token_cost;
                cards.push(ShopCard {
                    sku: format!("TICKET-{index}"),
                    title: box_name.clone(),
                    subtitle: format!("TICKETS: {}", format_commas(ticket_have)),
                    amount: "1 TOOLBOX".into(),
                    price: format!("{} TICKET", toolbox.token_cost),
                    price_sub: if ticket_ok {
                        "TAP TO OPEN".into()
                    } else {
                        "NEED TICKET".into()
                    },
                    price_icon: "gacha:UIGacha/ABK_gacha_token_icon.png".into(),
                    icon: toolbox.image.clone(),
                    action: format!("ShopBuy:ticket:{index}:1"),
                    affordable: ticket_ok,
                    highlight: false,
                });
                let gem_ok = toolbox.gem_cost > 0 && meta.profile.gems >= toolbox.gem_cost;
                cards.push(ShopCard {
                    sku: format!("TOOLBOX-{index}"),
                    title: box_name,
                    subtitle: "SINGLE SPIN".into(),
                    amount: "1 TOOLBOX".into(),
                    price: format!("{} GEMS", format_commas(toolbox.gem_cost)),
                    price_sub: if gem_ok {
                        "TAP TO OPEN".into()
                    } else {
                        "NEED GEMS".into()
                    },
                    price_icon: "shared:UIShared/ABK_Gem.png".into(),
                    icon: toolbox.image.clone(),
                    action: format!("ShopBuy:toolbox:{index}:single"),
                    affordable: gem_ok,
                    highlight: false,
                });
            }
            if let Some(p_idx) = meta.active_toolbox("Premium") {
                let prem = &meta.data.gacha.toolboxes[p_idx];
                let prem_title = self.loc_or("PREMIUM_TOOLBOX", "PREMIUM TOOLBOX");
                let single_ok = prem.gem_cost > 0 && meta.profile.gems >= prem.gem_cost;
                cards.push(ShopCard {
                    sku: format!("PREMIUM-{p_idx}"),
                    title: prem_title,
                    subtitle: "RARE + BLUEPRINTS".into(),
                    amount: "1 PREMIUM BOX".into(),
                    price: format!("{} GEMS", format_commas(prem.gem_cost)),
                    price_sub: if single_ok {
                        "TAP TO OPEN".into()
                    } else {
                        "NEED GEMS".into()
                    },
                    price_icon: "shared:UIShared/ABK_Gem.png".into(),
                    icon: prem.image.clone(),
                    action: format!("ShopBuy:toolbox:{p_idx}:single"),
                    affordable: single_ok,
                    highlight: false,
                });
                let multi_n = prem.multi_spin_amount.max(1);
                let multi_ok =
                    prem.gem_multi_spin_cost > 0 && meta.profile.gems >= prem.gem_multi_spin_cost;
                cards.push(ShopCard {
                    sku: format!("MULTI-{p_idx}"),
                    title: self.loc_or("BEST_VALUE", "BEST VALUE"),
                    subtitle: "MULTI PREMIUM".into(),
                    amount: format!("{multi_n} PREMIUM BOXES"),
                    price: format!("{} GEMS", format_commas(prem.gem_multi_spin_cost)),
                    price_sub: if multi_ok {
                        "TAP TO OPEN".into()
                    } else {
                        "NEED GEMS".into()
                    },
                    price_icon: "shared:UIShared/ABK_Gem.png".into(),
                    icon: prem.image.clone(),
                    action: format!("ShopBuy:toolbox:{p_idx}:multi"),
                    affordable: multi_ok,
                    highlight: true,
                });
            }
        }

        let u = STAGE_H / 100.0;
        let panel_w = 114.0 * u;
        let top = 31.5 * u;
        let height = 58.0 * u;
        if cards.is_empty() {
            self.ui.label(
                "NO ITEMS AVAILABLE",
                [(STAGE_W - panel_w) * 0.5, top, panel_w, height],
                28.0,
                [1.0; 4],
                out,
            );
            return;
        }
        let count = cards.len().min(5);
        let gap = if count <= 3 { 2.8 * u } else { 1.5 * u };
        let max_w = if count <= 3 { 29.0 * u } else { 26.5 * u };
        let width = ((panel_w - gap * (count.saturating_sub(1) as f32)) / count as f32).min(max_w);
        let row_w = width * count as f32 + gap * (count.saturating_sub(1) as f32);
        let left = (STAGE_W - row_w) * 0.5;

        let pulse = 0.5 + 0.5 * (self.now * 3.8).sin();
        for (i, card) in cards.into_iter().take(5).enumerate() {
            let rect = [left + i as f32 * (width + gap), top, width, height];
            let bg = if card.affordable {
                "overlay:UISharedOverlays/ABK_shop_item_button_Green.png"
            } else {
                "overlay:UISharedOverlays/ABK_shop_item_button_Blue.png"
            };
            if let Some(draw) = self.ui.sprite(bg, rect, 1.0) {
                out.push(draw);
            }
            if card.highlight {
                if let Some(d) = self.ui.sprite(
                    "overlay:UISharedOverlays/ABK_sale_ribbon_M.png",
                    [rect[0] + 4.0, rect[1] + 5.0, rect[2] - 8.0, rect[3] * 0.13],
                    0.96,
                ) {
                    out.push(d);
                } else {
                    out.push(self.ui.solid(
                        [rect[0] + 4.0, rect[1] + 5.0, rect[2] - 8.0, rect[3] * 0.13],
                        [0.95, 0.65, 0.08],
                        0.90,
                    ));
                }
            }
            self.ui.label_shadow(
                &card.title,
                [
                    rect[0] + 7.0,
                    rect[1] + 5.0,
                    rect[2] - 14.0,
                    rect[3] * 0.13,
                ],
                20.0,
                [1.0; 4],
                out,
            );
            let icon_rect = [
                rect[0] + rect[2] * 0.12,
                rect[1] + rect[3] * 0.16,
                rect[2] * 0.76,
                rect[3] * 0.39,
            ];
            // Pulsing radiant starburst behind highlighted offers, toolboxes & premium crates (`v2_shop_toolbox.jpg`)
            if card.highlight || self.shop_tab == 4 {
                let g = 1.08 + 0.08 * pulse;
                let gw = icon_rect[2] * g;
                let gh = icon_rect[3] * g;
                if let Some(d) = self.ui.sprite_fit_tint(
                    "gacha:UIGacha/ABK_gacha_glow.png",
                    [
                        icon_rect[0] + (icon_rect[2] - gw) * 0.5,
                        icon_rect[1] + (icon_rect[3] - gh) * 0.5,
                        gw,
                        gh,
                    ],
                    [1.0, 0.96, 0.75, 0.55 + 0.25 * pulse],
                ) {
                    out.push(d);
                }
            }
            // Parts Shop (`v2_shop_parts.jpg`): draw the metallic Silver/Gold/Epic hexagonal backing plate + real kart icon
            if self.shop_tab == 2 {
                let hex_spr = if card.title.starts_with("EPIC") {
                    "UIKartUpgrade/abk_pip_epic.png"
                } else if card.title.starts_with("RARE") {
                    "UIKartUpgrade/abk_pip_rare.png"
                } else {
                    "UIKartUpgrade/abk_pip_common.png"
                };
                if let Some(d) = self.ui.sprite_fit(hex_spr, icon_rect, 1.0) {
                    out.push(d);
                }
                let kart_id = card.sku.get(0..4).unwrap_or("");
                if let Some(kv) = meta.kart_view(kart_id) {
                    let ks = self.kart_icon_sprite(meta, &kv);
                    let kp = icon_rect[2] * 0.08;
                    if let Some(d) = self.ui.sprite_fit(
                        &ks,
                        [
                            icon_rect[0] + kp,
                            icon_rect[1] + kp * 0.6,
                            icon_rect[2] - kp * 2.0,
                            icon_rect[3] - kp * 1.2,
                        ],
                        1.0,
                    ) {
                        out.push(d);
                    }
                }
            } else if !card.icon.is_empty() {
                let bob = if self.shop_tab == 4 {
                    (self.now * 3.0 + i as f32 * 0.9).sin() * 0.55 * u
                } else {
                    0.0
                };
                if let Some(draw) = self.ui.sprite_fit(
                    &card.icon,
                    [icon_rect[0], icon_rect[1] + bob, icon_rect[2], icon_rect[3]],
                    if card.affordable { 1.0 } else { 0.92 },
                ) {
                    out.push(draw);
                }
            }
            let amount_px = if card.amount.len() > 15 { 15.0 } else { 20.0 };
            self.ui.label_shadow(
                &card.amount,
                [
                    rect[0] + 7.0,
                    rect[1] + rect[3] * 0.55,
                    rect[2] - 14.0,
                    rect[3] * 0.11,
                ],
                amount_px,
                [1.0; 4],
                out,
            );
            if !card.subtitle.is_empty() {
                self.ui.label_shadow(
                    &card.subtitle,
                    [
                        rect[0] + 7.0,
                        rect[1] + rect[3] * 0.66,
                        rect[2] - 14.0,
                        rect[3] * 0.09,
                    ],
                    15.0,
                    [1.0, 0.95, 0.6, 1.0],
                    out,
                );
            }
            // Authentic 3-slice metallic Rovio pill button at bottom of card (`v2_shop_parts.jpg` / `v2_shop_toolbox.jpg`)
            let pill = [
                rect[0] + 8.0,
                rect[1] + rect[3] * 0.77,
                rect[2] - 16.0,
                rect[3] * 0.19,
            ];
            let pill_style = if self.shop_tab == 4 {
                "purple"
            } else if card.affordable {
                "green"
            } else {
                "blue"
            };
            if !self.ui.pill_button(
                pill_style,
                pill,
                if card.affordable { 1.0 } else { 0.85 },
                out,
            ) {
                let pill_rgb = if card.affordable {
                    [0.09, 0.44, 0.12]
                } else {
                    [0.08, 0.22, 0.38]
                };
                out.push(self.ui.solid(pill, pill_rgb, 0.85));
            }
            let icon_pad = if !card.price_icon.is_empty() && self.ui.has_sprite(&card.price_icon) {
                let sz = (pill[3] * 0.50).min(pill[2] * 0.22);
                if let Some(d) = self.ui.sprite_fit(
                    &card.price_icon,
                    [pill[0] + 10.0, pill[1] + (pill[3] - sz) * 0.5, sz, sz],
                    1.0,
                ) {
                    out.push(d);
                }
                sz + 14.0
            } else {
                8.0
            };
            if card.price_sub.is_empty() {
                self.ui.label_shadow(
                    &card.price,
                    [pill[0] + icon_pad, pill[1], pill[2] - icon_pad - 8.0, pill[3]],
                    19.0,
                    [1.0; 4],
                    out,
                );
            } else {
                self.ui.label_shadow(
                    &card.price,
                    [
                        pill[0] + icon_pad,
                        pill[1] + pill[3] * 0.16,
                        pill[2] - icon_pad - 8.0,
                        pill[3] * 0.40,
                    ],
                    18.0,
                    [1.0; 4],
                    out,
                );
                self.ui.label_shadow(
                    &card.price_sub,
                    [
                        pill[0] + icon_pad,
                        pill[1] + pill[3] * 0.52,
                        pill[2] - icon_pad - 8.0,
                        pill[3] * 0.28,
                    ],
                    11.5,
                    if card.affordable {
                        [0.85, 1.0, 0.85, 1.0]
                    } else {
                        [0.88, 0.94, 1.0, 0.95]
                    },
                    out,
                );
            }
            hits.push(Hit {
                rect,
                action: card.action,
                sound: Some("ABY_ui_select".into()),
                id: card.sku,
            });
        }
    }

    fn buy_shop_card(&mut self, action: &str) {
        let now = crate::meta::now_secs();
        self.transaction_seq = self.transaction_seq.wrapping_add(1);
        let id = format!("offline-{now}-{}", self.transaction_seq);
        let fields: Vec<&str> = action.split(':').collect();
        let result = match fields.as_slice() {
            ["ShopBuy", "iap", sku] => {
                let verified = self
                    .meta
                    .as_ref()
                    .ok_or_else(|| crate::meta::MetaError::NotAvailableOffline("profile".into()))
                    .and_then(|m| m.verify_receipt(sku, &[], None));
                match verified {
                    Ok(receipt) => self
                        .meta
                        .as_mut()
                        .unwrap()
                        .purchase_verified_receipt(receipt, now),
                    Err(error) => Err(error),
                }
            }
            ["ShopBuy", "store", sku] => self
                .meta
                .as_mut()
                .ok_or_else(|| crate::meta::MetaError::NotAvailableOffline("profile".into()))
                .and_then(|m| {
                    m.purchase(
                        crate::meta::PurchaseRequest {
                            transaction_id: id.clone(),
                            sku: (*sku).into(),
                            kind: crate::meta::PurchaseKind::StoreItem,
                        },
                        now,
                    )
                }),
            ["ShopBuy", "part", rarity, sku] => self
                .meta
                .as_mut()
                .ok_or_else(|| crate::meta::MetaError::NotAvailableOffline("profile".into()))
                .and_then(|m| {
                    m.purchase(
                        crate::meta::PurchaseRequest {
                            transaction_id: id.clone(),
                            sku: (*sku).into(),
                            kind: crate::meta::PurchaseKind::PartsItem {
                                rarity: (*rarity).into(),
                            },
                        },
                        now,
                    )
                }),
            ["ShopBuy", "toolbox", index, mode] => index
                .parse::<usize>()
                .map_err(|_| crate::meta::MetaError::InvalidTransaction("toolbox index".into()))
                .and_then(|index| {
                    self.meta
                        .as_mut()
                        .ok_or_else(|| {
                            crate::meta::MetaError::NotAvailableOffline("profile".into())
                        })
                        .and_then(|m| {
                            m.purchase(
                                crate::meta::PurchaseRequest {
                                    transaction_id: id.clone(),
                                    sku: format!("toolbox-{index}-{mode}"),
                                    kind: crate::meta::PurchaseKind::Toolbox {
                                        toolbox: index,
                                        multi: *mode == "multi",
                                    },
                                },
                                now,
                            )
                        })
                }),
            ["ShopBuy", "ticket", index, count] => count
                .parse::<i32>()
                .map_err(|_| crate::meta::MetaError::InvalidTransaction("ticket count".into()))
                .and_then(|count| {
                    self.meta
                        .as_mut()
                        .ok_or_else(|| {
                            crate::meta::MetaError::NotAvailableOffline("profile".into())
                        })
                        .and_then(|m| {
                            m.purchase(
                                crate::meta::PurchaseRequest {
                                    transaction_id: id.clone(),
                                    sku: format!("ticket-{index}-{count}"),
                                    kind: crate::meta::PurchaseKind::TicketSpins { count },
                                },
                                now,
                            )
                        })
                }),
            _ => Err(crate::meta::MetaError::InvalidTransaction(
                "unknown shop action".into(),
            )),
        };
        self.notice = Some(match result {
            Ok(result) => {
                let gained = purchase_rewards_notice(&result.rewards);
                if result.replayed {
                    format!("ALREADY GRANTED {}: {gained}", result.sku.to_ascii_uppercase())
                } else {
                    format!("PURCHASED {}: +{gained}", result.sku.to_ascii_uppercase())
                }
            }
            Err(error) => error.to_string().to_uppercase(),
        });
    }
}

fn format_commas(n: i32) -> String {
    let neg = n < 0;
    let digits = (n as i64).abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        let rem = digits.len() - i;
        if i > 0 && rem % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn pack_display_title(sku: &str, category: &str) -> String {
    match sku {
        "SP01" => "SEEDWAY PACK".into(),
        "SP02" => "ROCKY ROAD PACK".into(),
        "SP03" => "AIR PACK".into(),
        "SP04" => "STUNT PACK".into(),
        "SP05" => "SUB ZERO PACK".into(),
        "SC01" => "COIN POUCH".into(),
        "SC02" => "COIN SACK".into(),
        "SC03" => "COIN BOX".into(),
        "SC04" => "COIN BARREL".into(),
        "SC05" => "COIN TROPHY".into(),
        "HC02" => "GEM HANDFUL".into(),
        "HC03" => "GEM POUCH".into(),
        "HC04" => "GEM BOX".into(),
        "HC05" => "GEM BARREL".into(),
        "HC06" => "GEM TROPHY".into(),
        _ => match category {
            "COINS" => "COIN PACK".into(),
            "GEMS" => "GEM PACK".into(),
            "BUNDLE" => "SPECIAL BUNDLE".into(),
            _ => sku.to_ascii_uppercase(),
        },
    }
}

fn fallback_shop_icon(sku: &str, category: &str) -> String {
    match sku {
        "SP01" => "UIMapScreen/ABK_map_Seedway.png".into(),
        "SP02" => "UIMapScreen/ABK_map_RockyRoad.png".into(),
        "SP03" => "UIMapScreen/ABK_map_Air.png".into(),
        "SP04" => "UIMapScreen/ABK_map_Stunt.png".into(),
        "SP05" => "UIMapScreen/ABK_map_SubZero.png".into(),
        _ => match category {
            "COINS" => "UIShopScreen/coins_1.png".into(),
            "GEMS" => "UIShopScreen/gems_1.png".into(),
            _ => "UIShopScreen/box.png".into(),
        },
    }
}

fn bundle_summary(rewards: &[crate::meta::Reward]) -> (String, String) {
    let mut coins = 0i32;
    let mut gems = 0i32;
    let mut parts = 0i32;
    for r in rewards {
        match (r.kind.as_str(), r.sub.as_str()) {
            ("Currency", "Coins") => coins += r.quantity,
            ("Currency", "Gems") => gems += r.quantity,
            ("Token", _) => parts += r.quantity,
            _ => {}
        }
    }
    let primary = match (gems > 0, coins > 0) {
        (true, true) => format!("{} GEMS + {} COINS", format_commas(gems), format_commas(coins)),
        (true, false) => format!("{} GEMS", format_commas(gems)),
        (false, true) => format!("{} COINS", format_commas(coins)),
        (false, false) => format!("{} ITEM BUNDLE", rewards.len()),
    };
    let secondary = if parts > 0 {
        format!("+{} KART PART", format_commas(parts))
    } else {
        String::new()
    };
    (primary, secondary)
}

fn reward_summary(rewards: &[crate::meta::Reward]) -> String {
    if rewards.len() == 1 {
        format!(
            "{} {}",
            format_commas(rewards[0].quantity),
            rewards[0].sub.to_ascii_uppercase()
        )
    } else {
        bundle_summary(rewards).0
    }
}

fn purchase_rewards_notice(rewards: &[crate::meta::Reward]) -> String {
    let mut coins = 0i32;
    let mut gems = 0i32;
    let mut blueprints = 0i32;
    let mut parts = 0i32;
    let mut other = 0i32;
    for r in rewards {
        match (r.kind.as_str(), r.sub.as_str()) {
            ("Currency", "Coins") => coins += r.quantity,
            ("Currency", "Gems") => gems += r.quantity,
            ("Token", "BLUE0001") => blueprints += r.quantity,
            ("Token", _) => parts += r.quantity,
            _ => other += r.quantity,
        }
    }
    let mut items = Vec::new();
    if coins > 0 {
        items.push(format!("{} COINS", format_commas(coins)));
    }
    if gems > 0 {
        items.push(format!("{} GEMS", format_commas(gems)));
    }
    if blueprints > 0 {
        items.push(format!("{} BLUEPRINTS", format_commas(blueprints)));
    }
    if parts > 0 {
        items.push(format!("{} PARTS", format_commas(parts)));
    }
    if other > 0 && items.is_empty() {
        items.push(format!("{} ITEMS", format_commas(other)));
    }
    if items.is_empty() {
        "REWARD".into()
    } else {
        items.join(", ")
    }
}

/// One `<MapTile>` (`CCampaignMapManager::ReadMapTileXML @000e6008`): grid cell, path texture `ABK_Map_<texIndex>`
/// (the state is stored as texIndex - 1), rotation in degrees (read x 0.017453292 = pi/180), hFlip / vFlip and the
/// campaign event standing on it.
#[derive(Clone, Debug, Default)]
pub struct MapTile {
    pub x: i32,
    pub y: i32,
    pub tex_index: i32,
    pub rotation: f32,
    pub h_flip: bool,
    pub v_flip: bool,
    pub event: Option<usize>,
}

fn character_ability_label(id: &str) -> &'static str {
    match id {
        "red" => "ABILITY: TURBO SPEED BOOST",
        "black" => "ABILITY: SHOCKWAVE BOMB",
        "pink" => "ABILITY: BUBBLE SHIELD",
        "orange" => "ABILITY: INFLATE SMASH",
        "white" => "ABILITY: EGG BOMB LAUNCH",
        "moustache_pig" => "ABILITY: TNT BARRAGE",
        "king_pig" => "ABILITY: ROYAL BALLOON LIFT",
        "blue" => "ABILITY: TRIPLE MINI BOOST",
        "big_red" => "ABILITY: THUNDER CHARGE",
        "green" => "ABILITY: BOOMERANG TORNADO",
        "helmet_pig" => "ABILITY: HELMET SHIELD",
        "yellow" => "ABILITY: SUPERSONIC DASH",
        _ => "ABILITY: SPECIAL POWER",
    }
}

fn character_head_slug(id: &str) -> &str {
    match id {
        "moustache_pig" => "moustache",
        "king_pig" => "king",
        "big_red" => "terence",
        "helmet_pig" => "helmet",
        other => other,
    }
}

fn character_display_name(id: &str) -> &'static str {
    match id {
        "red" => "RED",
        "black" => "BOMB",
        "pink" => "STELLA",
        "orange" => "BUBBLES",
        "white" => "MATILDA",
        "moustache_pig" => "FOREMAN PIG",
        "king_pig" => "KING PIG",
        "blue" => "THE BLUES",
        "big_red" => "TERENCE",
        "green" => "HAL",
        "helmet_pig" => "CORPORAL PIG",
        "yellow" => "CHUCK",
        _ => "RACER",
    }
}

#[derive(Clone, Debug, Default)]
pub struct Chapter {
    pub title: String,
    pub tiles: Vec<MapTile>,
}

/// `<CampaignMap width=9 height=4>`: every chapter is laid out on this grid inside `CWindow_CampaignMapPath`.
#[derive(Clone, Debug, Default)]
pub struct CampaignMap {
    pub width: i32,
    pub height: i32,
    pub chapters: Vec<Chapter>,
}

pub fn load_campaign_map(path: &Path) -> CampaignMap {
    let Ok(text) = std::fs::read_to_string(path) else {
        return CampaignMap::default();
    };
    parse_campaign_map(&text)
}

pub fn parse_campaign_map(text: &str) -> CampaignMap {
    let Ok(doc) = roxmltree::Document::parse(text) else {
        return CampaignMap::default();
    };
    let root = doc.root_element();
    let int =
        |n: roxmltree::Node, k: &str| n.attribute(k).and_then(|v| v.trim().parse::<i32>().ok());
    let chapters = root
        .children()
        .filter(|c| c.has_tag_name("Chapter"))
        .map(|c| Chapter {
            title: c.attribute("title").unwrap_or("").to_string(),
            tiles: c
                .children()
                .filter(|t| t.has_tag_name("MapTile"))
                .map(|t| MapTile {
                    x: int(t, "x").unwrap_or(0),
                    y: int(t, "y").unwrap_or(0),
                    tex_index: int(t, "texIndex").unwrap_or(1),
                    rotation: int(t, "rotation").unwrap_or(0) as f32,
                    h_flip: t
                        .attribute("hFlip")
                        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1"),
                    v_flip: t
                        .attribute("vFlip")
                        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1"),
                    event: t
                        .children()
                        .find(|e| e.has_tag_name("EventMarker"))
                        .and_then(|e| int(e, "campaignIndex"))
                        .and_then(|v| usize::try_from(v).ok()),
                })
                .collect(),
        })
        .collect();
    CampaignMap {
        width: int(root, "width").unwrap_or(9).max(1),
        height: int(root, "height").unwrap_or(4).max(1),
        chapters,
    }
}

/// `CRaceTypeIcon` with `innerTexture="true"`: the white glyph inside a map node, by the event's game mode.
/// The atlas names are swapped against their art: `ABK_mapinner_boss` holds the "VS" glyph the boss nodes show.
fn inner_icon(game_mode: &str) -> &'static str {
    match game_mode {
        "TimeAttack" => "UIMapScreen/ABK_mapinner_timeattack.png",
        "FruitRush" => "UIMapScreen/ABK_mapinner_fruitrush.png",
        "BossBattle" => "UIMapScreen/ABK_mapinner_boss.png",
        // Race; Slalom has no inner texture of its own in the atlas (UNRESOLVED which one SetRaceType picks)
        _ => "UIMapScreen/ABK_mapinner_race.png",
    }
}

impl UiFlow {
    /// `CCampaignMapWindow::LayoutCampaignMap @003f6728` for the current chapter: one `SourcePath` clone per tile, sized
    /// 1/width x 1/height of the path window and centred on its cell ((x + 0.5) / width, (y + 0.5) / height), then one
    /// `SourceEvent` clone per EventMarker on the same cell centre, drawn after the path.
    fn campaign_markers(&self, out: &mut Vec<Draw>, hits: &mut Vec<Hit>) {
        let Some(chapter) = self.map.chapters.get(self.page) else {
            return;
        };
        let u = STAGE_H / 100.0;
        // CWindow_MapLayoutWindow: pivot left, 5pt in, 55% down the 85pt CWindow_MapImage that starts 8pt from the top,
        // 30% of it tall and 57.5% of the stage wide; CWindow_CampaignMapPath fills it
        let layout: Rect = [
            5.0 * u,
            8.0 * u + 0.55 * 85.0 * u - 0.15 * 85.0 * u,
            0.575 * STAGE_W,
            0.30 * 85.0 * u,
        ];
        let (cw, ch) = (
            layout[2] / self.map.width as f32,
            layout[3] / self.map.height as f32,
        );
        let centre = |t: &MapTile| {
            (
                layout[0] + (t.x as f32 + 0.5) * cw,
                layout[1] + (t.y as f32 + 0.5) * ch,
            )
        };
        for t in &chapter.tiles {
            let (cx, cy) = centre(t);
            let Some(mut d) = self.ui.sprite(
                &format!("UIMapScreen/ABK_Map_{}.png", t.tex_index),
                [cx - cw / 2.0, cy - ch / 2.0, cw, ch],
                1.0,
            ) else {
                continue;
            };
            // the definition only uses 0 and 180 degrees; 180 is the uv rect flipped on both axes
            let half_turn = (t.rotation - 180.0).abs() < 0.5;
            if half_turn != t.h_flip {
                d.inst.uv.swap(0, 2);
            }
            if half_turn != t.v_flip {
                d.inst.uv.swap(1, 3);
            }
            out.push(d);
        }
        let selected = self.meta.as_ref().map(|m| m.next_campaign_level());
        // Display story chapter title & progress above the page indicator so the 11-chapter boss progression is clear.
        let chapter_done = chapter
            .tiles
            .iter()
            .filter_map(|t| t.event)
            .filter(|&idx| {
                self.meta
                    .as_ref()
                    .and_then(|m| m.profile.campaign.get(idx))
                    .map(|c| c.completed)
                    .unwrap_or(false)
            })
            .count();
        let chapter_total = chapter.tiles.iter().filter(|t| t.event.is_some()).count();
        let boss_name = self.loc_or(&chapter.title, &chapter.title);
        let banner_rect = [5.0 * u, 16.5 * u, 50.0 * u, 5.2 * u];
        out.push(self.ui.solid(banner_rect, [0.08, 0.22, 0.42], 0.72));
        self.ui.label(
            &format!(
                "CHAPTER {}: {}  ({chapter_done}/{chapter_total})",
                self.page + 1,
                boss_name
            ),
            banner_rect,
            18.0,
            [1.0, 0.96, 0.78, 1.0],
            out,
        );
        for t in &chapter.tiles {
            let Some(index) = t.event else { continue };
            let (cx, cy) = centre(t);
            let info = self.meta.as_ref().and_then(|m| m.map_event(index));
            // LayoutCampaignMap: locked = GetNextCampaignLevel() < campaignIndex
            let locked = info.as_ref().map(|e| !e.unlocked).unwrap_or(false);
            let stars = info.as_ref().map(|e| e.stars).unwrap_or(0);
            let episode = info
                .as_ref()
                .map(|e| e.episode.as_str())
                .filter(|e| !e.is_empty())
                .unwrap_or("Seedway");
            let mode = info
                .as_ref()
                .map(|e| e.game_mode.as_str())
                .unwrap_or("Race");
            // MapItemSelected: the selected marker's EpisodeIcon grows from minDimensions 11pt to maxDimensions 16pt
            // with smooth breathing animation
            let is_selected = selected == Some(index) && !locked;
            let breathe = if is_selected {
                1.0 + 0.045 * (self.now * 3.8).sin()
            } else {
                1.0
            };
            let icon = if is_selected { 16.0 * u * breathe } else { 11.0 * u };
            let rect = [cx - icon / 2.0, cy - icon / 2.0, icon, icon];
            if is_selected {
                // MapItemSelectedStarburst: pulsing ABK_StarGlow animated smoothly on self.now
                let pulse = 1.0 + 0.16 * (self.now * 3.5).sin();
                let glow_alpha = 0.78 + 0.22 * (self.now * 3.5).cos();
                let g = 18.5 * u * pulse;
                if let Some(d) = self.ui.sprite(
                    "shared:UIShared/ABK_StarGlow.png",
                    [cx - g / 2.0, cy - g / 2.0, g, g],
                    glow_alpha,
                ) {
                    out.push(d);
                }
            }
            // Floating bobbing Chapter Boss portrait hovering above the Boss VS node (`v2_map_campaign_75cc.jpg`)
            if mode == "BossBattle" || mode == "BossFruitRush" {
                let boss_slug = match self.page {
                    0 => "black",
                    1 => "pink",
                    2 => "orange",
                    3 => "white",
                    4 => "moustache",
                    5 => "king",
                    6 => "blue",
                    7 => "terence",
                    8 => "green",
                    9 => "helmet",
                    _ => "yellow",
                };
                let bob = (self.now * 3.2).sin() * 1.1 * u;
                let bsz = 12.6 * u;
                let head = format!("character:UICharacters/ABK_head_{boss_slug}.png");
                if let Some(d) = self.ui.sprite_fit_tint(
                    &head,
                    [cx - bsz * 0.5, cy - icon * 0.5 - bsz * 0.88 + bob, bsz, bsz],
                    if locked {
                        [0.85, 0.85, 0.90, 0.75]
                    } else {
                        [1.0, 1.0, 1.0, 1.0]
                    },
                ) {
                    out.push(d);
                }
            }
            // locked: EpisodeIcon field +300 is set from a constant (0xffff when unlocked), race icon and stars hidden
            // (+0x11c = 2). What +300 selects is UNRESOLVED; the reference screenshots (v2_map_episode1) show the badge
            // desaturated with its white rim kept, so a greyscale copy darkened to 0.8 stands in (NOT original).
            let badge = format!("UIMapScreen/ABK_map_{episode}.png");
            let d = if locked {
                self.ui
                    .sprite_grey(&badge, rect, 0.8)
                    .or_else(|| self.ui.sprite(&badge, rect, 1.0))
            } else {
                self.ui.sprite(&badge, rect, 1.0)
            };
            out.extend(d);
            if locked {
                continue;
            }
            // CRaceTypeIcon_RaceIcon: 60% of the icon height, kept square
            let inner = icon * 0.6;
            if let Some(d) = self.ui.sprite(
                inner_icon(mode),
                [cx - inner / 2.0, cy - inner / 2.0, inner, inner],
                1.0,
            ) {
                out.push(d);
            }
            // CStateWindow_StarIcon1..3: 33% squares centred at x 16.7 / 50 / 83.3 %, y 115 % of the icon
            for s in 0..3 {
                let star = icon * 0.33;
                let sx = rect[0] + icon * [0.1666667, 0.5, 0.8333333][s as usize];
                let sy = rect[1] + icon * 1.15;
                let star_name = if s < stars {
                    "shared:UIShared/ABK_StarOn.png"
                } else {
                    "shared:UIShared/ABK_StarOff.png"
                };
                if let Some(d) = self.ui.sprite(
                    star_name,
                    [sx - star / 2.0, sy - star / 2.0, star, star],
                    1.0,
                ) {
                    out.push(d);
                }
            }
            hits.push(Hit {
                rect,
                action: format!("CampaignMarkerSelected:{index}"),
                sound: Some("ABY_ui_forward".to_string()),
                id: format!("event{index}"),
            });
        }

        // Sleek golden-orange pill button on the Campaign Map to open the Special Modes & Daily Races modal
        let sm_btn = [20.5 * u, 87.2 * u, 35.0 * u, 8.2 * u];
        self.ui.pill_button("orange", sm_btn, 1.0, out);
        self.ui
            .label_shadow("MODES & DAILY", sm_btn, 21.0, [1.0, 0.98, 0.88, 1.0], out);
        hits.push(Hit {
            rect: sm_btn,
            action: "OpenSpecialModes".to_string(),
            sound: Some("ABY_ui_forward".to_string()),
            id: "open_special_modes".to_string(),
        });
    }

    /// Interactive modal for launching Jenga, all 42 Daily Races, Offline Bots Multiplayer (QMR/TMR/LMR),
    /// Tutorial Intro, Telepods Challenges, and the revived cut Rovio mode `CAPTURE THE CROWN!`.
    fn special_modes_modal(&self, out: &mut Vec<Draw>, hits: &mut Vec<Hit>) {
        let u = STAGE_H / 100.0;
        // Full-screen dark scrim
        out.push(self.ui.solid([0.0, 0.0, STAGE_W, STAGE_H], [0.02, 0.04, 0.08], 0.80));

        // Centered midnight-navy modal card with golden border
        let px = 11.0 * u;
        let py = 7.5 * u;
        let pw = STAGE_W - 22.0 * u;
        let ph = STAGE_H - 15.0 * u;
        out.push(self.ui.solid([px - 3.0, py - 3.0, pw + 6.0, ph + 6.0], [1.0, 0.84, 0.24], 0.96));
        out.push(self.ui.solid([px, py, pw, ph], [0.07, 0.11, 0.19], 0.96));
        out.push(self.ui.solid([px, py, pw, 10.5 * u], [0.10, 0.16, 0.28], 0.98));

        // Header title + Close button
        self.ui.label_shadow(
            "SPECIAL MODES & DAILY RACES",
            [px + 3.0 * u, py + 1.5 * u, pw - 26.0 * u, 7.5 * u],
            28.0,
            [1.0, 0.92, 0.45, 1.0],
            out,
        );
        let close_r = [px + pw - 20.0 * u, py + 1.8 * u, 17.0 * u, 6.8 * u];
        self.ui.pill_button("orange", close_r, 1.0, out);
        self.ui.label_shadow("CLOSE", close_r, 20.0, [1.0; 4], out);
        hits.push(Hit {
            rect: close_r,
            action: "CloseSpecialModes".into(),
            sound: Some("ABY_ui_back".into()),
            id: "special_close".into(),
        });

        // 4 Tab pills
        let tabs = [
            format!("DAILY RACES ({})", self.daily_files.len()),
            "JENGA (3)".to_string(),
            "BOTS MP & INTRO".to_string(),
            "CROWN & TELEPODS".to_string(),
        ];
        let tab_gap = 1.6 * u;
        let tab_w = (pw - 6.0 * u - 3.0 * tab_gap) / 4.0;
        let tab_y = py + 12.2 * u;
        let tab_h = 6.8 * u;
        for (i, label) in tabs.iter().enumerate() {
            let rx = px + 3.0 * u + i as f32 * (tab_w + tab_gap);
            let rect = [rx, tab_y, tab_w, tab_h];
            let style = if self.special_tab == i { "green" } else { "blue" };
            self.ui.pill_button(style, rect, if self.special_tab == i { 1.0 } else { 0.82 }, out);
            self.ui.label_shadow(
                label,
                rect,
                17.5,
                if self.special_tab == i { [1.0, 1.0, 1.0, 1.0] } else { [0.85, 0.90, 0.98, 0.95] },
                out,
            );
            hits.push(Hit {
                rect,
                action: format!("SpecialTab:{i}"),
                sound: Some("ABY_ui_forward".into()),
                id: format!("special_tab_{i}"),
            });
        }

        // Card grid area
        let gx = px + 3.0 * u;
        let gy = py + 21.5 * u;
        let gw = pw - 6.0 * u;
        let gh = ph - 32.0 * u;

        struct ModeCard {
            title: String,
            sub: String,
            badge: String,
            action: String,
            gold: bool,
        }

        let mut cards: Vec<ModeCard> = Vec::new();
        match self.special_tab {
            0 => {
                // Daily Races (42 events, 6 per page)
                let start = self.daily_page * 6;
                for rel in self.daily_files.iter().skip(start).take(6) {
                    let stem = rel
                        .rsplit('/')
                        .next()
                        .unwrap_or(rel)
                        .trim_start_matches("eventdef_der_")
                        .trim_end_matches(".xml");
                    let parts: Vec<&str> = stem.split('_').collect();
                    let theme_name = match parts.first().copied().unwrap_or("00") {
                        "00" => "SEEDWAY",
                        "01" => "ROCKY ROAD",
                        "02" => "AIR",
                        "03" => "STUNT",
                        "04" => "SUB ZERO",
                        _ => "DAILY",
                    };
                    let run_id = parts.get(1).copied().unwrap_or("00");
                    let tier = match parts.get(2).copied().unwrap_or("01") {
                        "01" => "TIER 1 • EASY",
                        "02" => "TIER 2 • MED",
                        _ => "TIER 3 • HARD",
                    };
                    cards.push(ModeCard {
                        title: format!("{theme_name} #{run_id}"),
                        sub: tier.to_string(),
                        badge: "DAILY".to_string(),
                        action: format!("StartEventFile:{rel}"),
                        gold: false,
                    });
                }
            }
            1 => {
                cards.push(ModeCard {
                    title: "JENGA TOWER 1".into(),
                    sub: "4 TRIES • PIRATE PIG WOOD TOWER".into(),
                    badge: "JENGA".into(),
                    action: "StartEventFile:eventdef_other/eventdef_jenga_1.xml".into(),
                    gold: true,
                });
                cards.push(ModeCard {
                    title: "JENGA TOWER 2".into(),
                    sub: "4 TRIES • REINFORCED FORTRESS".into(),
                    badge: "JENGA".into(),
                    action: "StartEventFile:eventdef_other/eventdef_jenga_2.xml".into(),
                    gold: true,
                });
                cards.push(ModeCard {
                    title: "JENGA TOWER 3".into(),
                    sub: "4 TRIES • MASTER KING PIG TOWER".into(),
                    badge: "JENGA".into(),
                    action: "StartEventFile:eventdef_other/eventdef_jenga_3.xml".into(),
                    gold: true,
                });
            }
            2 => {
                for (title, sub, badge, file) in [
                    ("QUICK RACE (4 BOTS)", "SEEDWAY • OFFLINE QMR PACK", "QMR", "eventdef_other/eventdef_qmr_00_00.xml"),
                    ("TEAM RACE (6 BOTS)", "SEEDWAY • 3V3 TEAM POINTS", "TMR", "eventdef_other/eventdef_tmr_00_00.xml"),
                    ("LOCAL VERSUS (2 BOTS)", "SEEDWAY • HEAD-TO-HEAD LMR", "LMR", "eventdef_other/eventdef_lmr_00_00.xml"),
                    ("ROCKY QUICK RACE", "ROCKY ROAD • 4 BOTS PACK", "QMR", "eventdef_other/eventdef_qmr_01_00.xml"),
                    ("STUNT TEAM RACE", "STUNT • 6 BOTS TEAM PACK", "TMR", "eventdef_other/eventdef_tmr_03_00.xml"),
                    ("TUTORIAL INTRO", "SEEDWAY • AUTO-LAUNCH INTRO", "INTRO", "eventdef_other/eventdef_intro.xml"),
                ] {
                    cards.push(ModeCard {
                        title: title.into(),
                        sub: sub.into(),
                        badge: badge.into(),
                        action: format!("StartEventFile:{file}"),
                        gold: false,
                    });
                }
            }
            _ => {
                for (title, sub, badge, action, gold) in [
                    ("CAPTURE THE CROWN!", "SEEDWAY • RAM TO STEAL GOLDEN CROWN", "CROWN", "StartCrownFile:eventdef_other/eventdef_qmr_00_00.xml", true),
                    ("CROWN: ROCKY ROAD", "ROCKY ROAD • 4 BOTS CROWN HUNT", "CROWN", "StartCrownFile:eventdef_other/eventdef_qmr_01_00.xml", true),
                    ("CROWN: SUB ZERO", "SUB ZERO • ICY CROWN BRAWL", "CROWN", "StartCrownFile:eventdef_other/eventdef_qmr_04_00.xml", true),
                    ("TELEPODS CHALLENGE 1", "BONUS TELEPODS EVENT #1", "TELEPODS", "StartEventFile:eventdef_other/eventdef_telepods_0.xml", false),
                    ("TELEPODS CHALLENGE 2", "BONUS TELEPODS EVENT #2", "TELEPODS", "StartEventFile:eventdef_other/eventdef_telepods_1.xml", false),
                    ("TELEPODS CHALLENGE 3", "BONUS TELEPODS EVENT #3", "TELEPODS", "StartEventFile:eventdef_other/eventdef_telepods_2.xml", false),
                ] {
                    cards.push(ModeCard {
                        title: title.into(),
                        sub: sub.into(),
                        badge: badge.into(),
                        action: action.into(),
                        gold,
                    });
                }
            }
        }

        let cols = 3usize;
        let rows = 2usize;
        let cgap = 2.0 * u;
        let cw = (gw - (cols - 1) as f32 * cgap) / cols as f32;
        let ch = (gh - (rows - 1) as f32 * cgap) / rows as f32;
        for (i, c) in cards.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let cx = gx + col as f32 * (cw + cgap);
            let cy = gy + row as f32 * (ch + cgap);
            let rim = if c.gold { [1.0, 0.86, 0.22] } else { [0.32, 0.56, 0.88] };
            let bg = if c.gold { [0.22, 0.16, 0.05] } else { [0.11, 0.17, 0.29] };
            out.push(self.ui.solid([cx - 2.0, cy - 2.0, cw + 4.0, ch + 4.0], rim, 0.90));
            out.push(self.ui.solid([cx, cy, cw, ch], bg, 0.96));
            // Badge pill at top-left
            out.push(self.ui.solid([cx + 1.5 * u, cy + 1.4 * u, 13.0 * u, 3.6 * u], rim, 0.92));
            self.ui.label_shadow(
                &c.badge,
                [cx + 1.5 * u, cy + 1.4 * u, 13.0 * u, 3.6 * u],
                13.5,
                [0.08, 0.08, 0.08, 1.0],
                out,
            );
            // Title & subtitle
            self.ui.label_shadow(
                &c.title,
                [cx + 1.5 * u, cy + 6.0 * u, cw - 3.0 * u, 5.2 * u],
                20.0,
                if c.gold { [1.0, 0.94, 0.52, 1.0] } else { [1.0, 1.0, 1.0, 1.0] },
                out,
            );
            self.ui.label_shadow(
                &c.sub,
                [cx + 1.5 * u, cy + 11.4 * u, cw - 3.0 * u, 4.2 * u],
                13.5,
                [0.80, 0.88, 0.98, 0.92],
                out,
            );
            // Play button
            let play_r = [cx + 4.0 * u, cy + ch - 7.4 * u, cw - 8.0 * u, 5.8 * u];
            self.ui.pill_button(if c.gold { "orange" } else { "green" }, play_r, 1.0, out);
            self.ui.label_shadow("PLAY", play_r, 18.0, [1.0; 4], out);
            hits.push(Hit {
                rect: [cx, cy, cw, ch],
                action: c.action.clone(),
                sound: Some("ABY_ui_forward".into()),
                id: format!("special_card_{i}"),
            });
        }

        // Bottom pager for Daily Races tab (or Director's Cut footer banner on other tabs)
        let foot_y = py + ph - 8.2 * u;
        if self.special_tab == 0 {
            let pages = (self.daily_files.len().max(1) + 5) / 6;
            let prev_r = [gx, foot_y, 18.0 * u, 6.2 * u];
            let next_r = [gx + gw - 18.0 * u, foot_y, 18.0 * u, 6.2 * u];
            self.ui.pill_button("blue", prev_r, 1.0, out);
            self.ui.label_shadow("< PREV", prev_r, 18.0, [1.0; 4], out);
            hits.push(Hit {
                rect: prev_r,
                action: "DailyPagePrev".into(),
                sound: Some("ABY_ui_forward".into()),
                id: "daily_prev".into(),
            });
            self.ui.pill_button("blue", next_r, 1.0, out);
            self.ui.label_shadow("NEXT >", next_r, 18.0, [1.0; 4], out);
            hits.push(Hit {
                rect: next_r,
                action: "DailyPageNext".into(),
                sound: Some("ABY_ui_forward".into()),
                id: "daily_next".into(),
            });
            self.ui.label_shadow(
                &format!("PAGE {} / {}  •  42 DAILY CHALLENGE TRACKS", self.daily_page + 1, pages),
                [gx + 20.0 * u, foot_y, gw - 40.0 * u, 6.2 * u],
                18.0,
                [0.92, 0.96, 1.0, 0.95],
                out,
            );
        } else {
            self.ui.label_shadow(
                "DIRECTOR'S CUT — CLICK ANY EVENT CARD TO RACE IMMEDIATELY!",
                [gx, foot_y, gw, 6.2 * u],
                17.0,
                [1.0, 0.90, 0.45, 0.92],
                out,
            );
        }
    }
}

/// `CMapScreenContextualPanel` difficulty colours (`uimapscreen.xml` veryEasyColour .. veryHardColour), indexed by
/// `CGame::CalcDifficultyAdjustEnum`, and `noEnergyTextColour` / `energyTextColour`.
const CC_COLOURS: [&str; 5] = [
    "0x00b400ff",
    "0xe3c600ff",
    "0xffc000ff",
    "0xff8000ff",
    "0xe02121ff",
];
const NO_ENERGY_COLOUR: &str = "0xff0000ff";
const ENERGY_COLOUR: &str = "0xffffffff";

impl UiFlow {
    /// `CMapScreenContextualPanel::LayoutCampaignPanel @004020xx` for the selected campaign event (the next one to play).
    fn campaign_panel_texts(&self, texts: &mut HashMap<String, String>) {
        let Some(m) = &self.meta else { return };
        let index = m.next_campaign_level();
        let Some(ev) = m.map_event(index) else { return };
        // SetupCCTextLabel @00406984: sprintf("%d%s", campaignCC, CLoc::String("CC")), colour by difficulty
        texts.insert(
            "CampaignCC".to_string(),
            format!("{}{}", ev.cc, self.ui.string("CC")),
        );
        texts.insert(
            "@colour:CampaignCC".to_string(),
            CC_COLOURS[(ev.difficulty as usize).min(4)].to_string(),
        );
        // SetupEnergyCostTextLabel @00406a78: sprintf("%d", GetRaceEnergyCost), red when the energy level is below it
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let energy = m.topbar(now).energy;
        texts.insert("EnergyLabel".to_string(), ev.energy_cost.to_string());
        texts.insert(
            "@colour:EnergyLabel".to_string(),
            if energy < ev.energy_cost {
                NO_ENERGY_COLOUR
            } else {
                ENERGY_COLOUR
            }
            .to_string(),
        );
        // rewards: GetFirstReward(1 << RewardType) for OneStar / TwoStar / ThreeStar; no reward hides the row
        for (star, row, label) in [
            (0u8, "OneStar", "OneStarReward"),
            (1, "TwoStar", "TwoStarReward"),
            (2, "ThreeStar", "ThreeStarReward"),
        ] {
            match ev.rewards.iter().find(|r| r.star == star) {
                Some(r) => {
                    texts.insert(label.to_string(), r.quantity.to_string());
                    if let Some(img) = m.data.type_images.get(&(r.kind.clone(), r.sub.clone())) {
                        texts.insert(format!("@icon:{label}"), img.clone());
                    }
                }
                None => {
                    texts.insert(format!("@hide:{row}"), String::new());
                }
            }
        }
    }
}

#[cfg(test)]
mod map_tests {
    use super::*;

    #[test]
    fn campaign_map_tiles_follow_the_definition() {
        let m = parse_campaign_map(
            r#"<CampaignMap width="9" height="4"><Chapter title="CHARACTER_BLACK"><MapTile x="0" y="1" texIndex="1" rotation="0"><EventMarker campaignIndex="0"/></MapTile><MapTile x="1" y="1" texIndex="5" rotation="0"/><MapTile x="8" y="1" texIndex="1" rotation="180"><EventMarker campaignIndex="4"/></MapTile></Chapter></CampaignMap>"#,
        );
        assert_eq!((m.width, m.height, m.chapters.len()), (9, 4, 1));
        let t = &m.chapters[0].tiles;
        assert_eq!(t.len(), 3);
        assert_eq!(
            (t[0].x, t[0].y, t[0].tex_index, t[0].event),
            (0, 1, 1, Some(0))
        );
        assert_eq!((t[1].tex_index, t[1].event), (5, None));
        assert_eq!((t[2].rotation, t[2].event), (180.0, Some(4)));
    }

    #[test]
    fn shipped_definition_has_eleven_chapters_of_five_events() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assets292/xml/xml/global/campaignmapdefinition.xml");
        if !path.is_file() {
            return;
        }
        let m = load_campaign_map(&path);
        assert_eq!(m.chapters.len(), 11);
        assert!(m
            .chapters
            .iter()
            .all(|c| c.tiles.iter().filter(|t| t.event.is_some()).count() == 5));
    }
}

impl UiFlow {
    /// Screenshot mode: jump to a screen by its global-state name (`settings`, `shopScreen`, `kartGarage`, ...).
    /// A comma-separated chain is played in order from the map (`kartGarage,topbarBackButton`); `@0.2` in the chain
    /// lets 0.2 s pass (to catch a transition half way). Without any `@` step, 5 s pass at the end so every transition
    /// has finished.
    pub fn goto(&mut self, state: &str) {
        let start = self.now;
        let mut timed = false;
        match state {
            "landing" => self.open_landing(),
            "map" => self.open_map(),
            other => {
                self.open_map();
                for step in other.split(',').map(str::trim) {
                    if let Some(t) = step.strip_prefix('@').and_then(|t| t.parse::<f32>().ok()) {
                        timed = true;
                        self.set_time(self.now + t);
                    } else {
                        self.act(step);
                    }
                }
            }
        }
        if !timed {
            self.set_time(start + 5.0);
        }
    }
}

impl UiFlow {
    /// Index of the first draw that goes over a 3D view (the kart in the garage), `usize::MAX` when the screen has none.
    pub fn split(&self) -> usize {
        self.split.get()
    }
}
