//! In-race HUD, laid out like the 2.9.2 `libABK.so` code (decompiled with Ghidra, see `data/decomp/hud/`):
//!   `CXGSFE_HUDPlayerElements::LayoutScreen / LayoutScreenUnpaused / Process`, `CXGSFE_CompetitorProgressBar::LayoutScreen /
//!   Process / PlayerIconCustomRender`, `CHUDBarBG::Layout / GetBarLeft / GetBarRight`, `CAbilityButton::Create`,
//!   `CXGSFE_InGameScreen::LayoutScreenUnpaused`.
//!
//! Coordinates follow `CLayoutManager`: origin at the screen centre, y down. Horizontal markers 8 / 9 / 10 = left edge /
//! right edge / centre, vertical markers 8 / 9 / 10 = top / bottom / centre. Anchor 0 puts the element's left (top) side on
//! marker + offset, 1 its right (bottom) side, 2 its centre (`CABKUIElement::CalcAlignedPositionHorizontal`).
//! Sizes are fractions of the display height (`CalculateScalingToProduceSizeDisplayHeightFraction`).
//!
//! Sprites are looked up BY NAME in the game's own 2.9.2 atlases (`pak/screens/ingame_unc_alpha_16.atlas`,
//! `topbar_unc_alpha_16.atlas`), not by hard-coded rectangles.
use crate::gfx::{Draw, Instance, SpriteRenderer};
use crate::ui::{Rect, Tex, STAGE_H, STAGE_W};
use std::collections::HashMap;
use std::path::Path;

pub struct HudSprites {
    texs: Vec<Tex>,
    /// lower-case `textures/hud/arrow.png` -> (texture index, source rect)
    map: HashMap<String, (usize, Rect)>,
    pub loc: Option<crate::loc::Loc>,
}

impl HudSprites {
    pub fn load(renderer: &mut SpriteRenderer, root: &Path) -> HudSprites {
        let mut hs = HudSprites {
            texs: Vec::new(),
            map: HashMap::new(),
            loc: None,
        };
        for stem in ["ingame_unc_alpha_16", "topbar_unc_alpha_16"] {
            let atlas_path = root.join(format!("pak/screens/{stem}.atlas"));
            let png = root.join(format!("textures/screens/{stem}_1_of_1.png"));
            let Ok(bytes) = std::fs::read(&atlas_path) else {
                eprintln!("hud: {} missing", atlas_path.display());
                continue;
            };
            let Ok((id, w, h)) = renderer.load_png(&png) else {
                eprintln!("hud: {} missing", png.display());
                continue;
            };
            match abgtool::atlas::parse(&bytes, w, h) {
                Ok(parsed) => {
                    let index = hs.texs.len();
                    hs.texs.push(Tex {
                        id,
                        w: w as f32,
                        h: h as f32,
                    });
                    for s in parsed.sprites {
                        hs.map.insert(
                            s.name.to_ascii_lowercase(),
                            (index, [s.x as f32, s.y as f32, s.w as f32, s.h as f32]),
                        );
                    }
                }
                Err(e) => eprintln!("hud: {}: {e}", atlas_path.display()),
            }
        }
        // Also load uisharedatlas (stars, coins, gems) so the results screen can draw original star icons.
        let shared_atlas = root.join("pak/ui/ui_core/textures/uisharedatlas.atlas");
        if let Ok(bytes) = std::fs::read(&shared_atlas) {
            let mut page_texs = Vec::new();
            let mut sizes = Vec::new();
            for page in 1..=2 {
                let png = root.join(format!(
                    "textures/ui/ui_core/textures/uisharedatlas_{page}_of_2.png"
                ));
                if let Ok((id, w, h)) = renderer.load_png(&png) {
                    let idx = hs.texs.len();
                    hs.texs.push(Tex {
                        id,
                        w: w as f32,
                        h: h as f32,
                    });
                    page_texs.push(idx);
                    sizes.push((w, h));
                }
            }
            if !sizes.is_empty() {
                if let Ok(parsed) = abgtool::atlas::parse_pages(&bytes, &sizes) {
                    for s in parsed.sprites {
                        if let Some(&idx) = page_texs.get(s.page as usize) {
                            hs.map.insert(
                                s.name.to_ascii_lowercase(),
                                (idx, [s.x as f32, s.y as f32, s.w as f32, s.h as f32]),
                            );
                        }
                    }
                }
            }
        }
        for rel in ["loc/locdb.xlc", "pak/localisation/locdb.xlc"] {
            if let Ok(l) = crate::loc::Loc::load(&root.join(rel)) {
                hs.loc = Some(l);
                break;
            }
        }
        hs
    }

    fn key(name: &str) -> String {
        format!("textures/hud/{}.png", name.to_ascii_lowercase())
    }

    pub fn has(&self, name: &str) -> bool {
        self.map.contains_key(&Self::key(name))
    }

    /// Texel size of `hud/<name>.png`.
    pub fn size(&self, name: &str) -> Option<[f32; 2]> {
        self.map.get(&Self::key(name)).map(|(_, r)| [r[2], r[3]])
    }

    /// Texel size of any sprite by its full atlas path.
    pub fn size_path(&self, path: &str) -> Option<[f32; 2]> {
        self.map
            .get(&path.to_ascii_lowercase())
            .map(|(_, r)| [r[2], r[3]])
    }

    /// Draws `hud/<name>.png` into `dst` (stage pixels) with a straight rgba tint. `flip_x` mirrors it horizontally.
    /// `src_frac` = [u0, v0, u1, v1] sub-rectangle of the sprite in 0..1 (for clipped fills).
    pub fn draw_ex(
        &self,
        name: &str,
        dst: Rect,
        tint: [f32; 4],
        flip_x: bool,
        src_frac: [f32; 4],
        out: &mut Vec<Draw>,
    ) -> bool {
        let Some((i, src)) = self.map.get(&Self::key(name)) else {
            return false;
        };
        let t = &self.texs[*i];
        let sx0 = src[0] + 0.5 + (src[2] - 1.0) * src_frac[0];
        let sx1 = src[0] + 0.5 + (src[2] - 1.0) * src_frac[2];
        let sy0 = src[1] + 0.5 + (src[3] - 1.0) * src_frac[1];
        let sy1 = src[1] + 0.5 + (src[3] - 1.0) * src_frac[3];
        let (u0, u1) = if flip_x {
            (sx1 / t.w, sx0 / t.w)
        } else {
            (sx0 / t.w, sx1 / t.w)
        };
        let a = tint[3];
        out.push(Draw {
            tex: t.id,
            inst: Instance {
                rect: dst,
                uv: [u0, sy0 / t.h, u1, sy1 / t.h],
                tint: [tint[0] * a, tint[1] * a, tint[2] * a, a],
            },
        });
        true
    }

    /// Any sprite of the loaded atlases by its full path (`textures/results/win_race_flag.png`).
    pub fn draw_path(&self, path: &str, dst: Rect, alpha: f32, out: &mut Vec<Draw>) -> bool {
        let Some((i, src)) = self.map.get(&path.to_ascii_lowercase()) else {
            return false;
        };
        out.push(crate::ui::tinted(
            &self.texs[*i],
            *src,
            dst,
            [alpha, alpha, alpha, alpha],
        ));
        true
    }

    /// Draws an authentic 3-slice metallic Rovio pill button (`"orange"`, `"green"`, `"blue"`, `"purple"`) from `uisharedatlas`.
    pub fn draw_pill(&self, style: &str, dst: Rect, alpha: f32, out: &mut Vec<Draw>) -> bool {
        let (l, m, r) = match style {
            "green" => (
                "uishared/abk_button_pill_green_l.png",
                "uishared/abk_button_pill_green_m.png",
                "uishared/abk_button_pill_green_r.png",
            ),
            "orange" => (
                "uishared/abk_button_pill_orange_l.png",
                "uishared/abk_button_pill_orange_m.png",
                "uishared/abk_button_pill_orange_r.png",
            ),
            "purple" => (
                "uishared/abk_button_pill_purple_l.png",
                "uishared/abk_button_pill_purple_m.png",
                "uishared/abk_button_pill_purple_r.png",
            ),
            _ => (
                "uishared/abk_button_pill_blue_l.png",
                "uishared/abk_button_pill_blue_m.png",
                "uishared/abk_button_pill_blue_r.png",
            ),
        };
        let (Some((_, sl)), Some((_, _)), Some((_, sr))) = (
            self.map.get(l),
            self.map.get(m),
            self.map.get(r),
        ) else {
            return false;
        };
        let h = dst[3].max(1.0);
        let cap_l = (sl[2] / sl[3].max(1.0) * h).min(dst[2] * 0.48);
        let cap_r = (sr[2] / sr[3].max(1.0) * h).min(dst[2] * 0.48);
        let mid_w = (dst[2] - cap_l - cap_r).max(0.0);
        self.draw_path(l, [dst[0], dst[1], cap_l, h], alpha, out);
        if mid_w > 0.5 {
            self.draw_path(m, [dst[0] + cap_l - 0.5, dst[1], mid_w + 1.0, h], alpha, out);
        }
        self.draw_path(r, [dst[0] + dst[2] - cap_r, dst[1], cap_r, h], alpha, out);
        true
    }

    pub fn draw(&self, name: &str, dst: Rect, alpha: f32, out: &mut Vec<Draw>) -> bool {
        self.draw_ex(
            name,
            dst,
            [1.0, 1.0, 1.0, alpha],
            false,
            [0.0, 0.0, 1.0, 1.0],
            out,
        )
    }

    pub fn string(&self, key: &str, fallback: &'static str) -> String {
        match &self.loc {
            Some(l) => l.get(key).to_string(),
            None => fallback.to_string(),
        }
    }
}

/// Display metrics of the stage (the game's 2D layout is resolved against the 1920x1080 stage).
pub const H: f32 = STAGE_H;
pub const W: f32 = STAGE_W;

/// Centre-origin (x, y) -> stage top-left rect for an element of size (w, h) centred there.
pub fn rect_c(cx: f32, cy: f32, w: f32, h: f32) -> Rect {
    [W / 2.0 + cx - w / 2.0, H / 2.0 + cy - h / 2.0, w, h]
}

pub fn marker_x(m: u8) -> f32 {
    match m {
        8 => -W / 2.0,
        9 => W / 2.0,
        _ => 0.0,
    }
}

pub fn marker_y(m: u8) -> f32 {
    match m {
        8 => -H / 2.0,
        9 => H / 2.0,
        _ => 0.0,
    }
}

/// `CalcAlignedPositionHorizontal/Vertical`: the element centre for anchor 0 / 1 / 2.
pub fn aligned(anchor: u8, marker_pos: f32, offset: f32, size: f32) -> f32 {
    let p = marker_pos + offset;
    match anchor {
        0 => p + size / 2.0,
        1 => p - size / 2.0,
        _ => p,
    }
}

/// Size (w, h) of a sprite scaled to `frac` of the display height (by its texel height).
pub fn size_h(tex: [f32; 2], frac: f32) -> [f32; 2] {
    let s = frac * H / tex[1].max(1.0);
    [tex[0] * s, tex[1] * s]
}

/// Inputs the HUD needs from the running event.
pub struct HudState<'a> {
    /// `CGame::GetGameMode` value (`racerules::GameMode as i32`).
    pub game_mode: i32,
    /// 1-based race position of the local player.
    pub position: usize,
    pub racers: usize,
    /// Track progress 0..1 per car; index 0 = the local player.
    pub progress: Vec<f32>,
    /// Character name per car (`Red`, `King_Pig` ...), index 0 = the local player.
    pub characters: Vec<&'a str>,
    /// Ability present + charge fraction 0..1.
    pub ability: Option<f32>,
    pub in_slingshot: bool,
    /// Seconds left in the 3-2-1 countdown (`None` when not counting).
    pub countdown_left: Option<f32>,
    /// Seconds since GO.
    pub since_go: Option<f32>,
    /// Live run coin & gem counts for the top-left Rovio currency pill (`v2_fruit_splat_hud.jpg`).
    pub coins: i32,
    pub gems: i32,
    /// Fruit Splat `(collected, target)` when in SeedRush / BossFruitRush.
    pub fruit_progress: Option<(u32, u32)>,
    /// Normalized remaining timer fraction `0..1` for TimeAttack / Slalom fuse bars.
    pub timer_frac: Option<f32>,
    /// Monotonic animation time (seconds) for continuous HUD animations.
    pub elapsed: f32,
}

const POS_GREEN: [f32; 4] = [
    0xb2 as f32 / 255.0,
    0xd2 as f32 / 255.0,
    0x34 as f32 / 255.0,
    1.0,
];
const POS_OUTLINE: [f32; 4] = [
    0x3f as f32 / 255.0,
    0x77 as f32 / 255.0,
    0x0d as f32 / 255.0,
    1.0,
];

/// Text with the XGS outline colour (`CSprite` +0x98 colour / +0x9c outline): eight offset copies then the fill.
/// NOT original: the outline is faked with offset copies (the SDF outline shader is not ported).
pub fn outlined(
    font: &crate::font::Font,
    text: &str,
    cx: f32,
    cy: f32,
    scale: f32,
    fill: [f32; 4],
    outline: [f32; 4],
    out: &mut Vec<Draw>,
) {
    let o = (font.line_height * scale * 0.06).max(1.5);
    for (dx, dy) in [
        (-1.0, -1.0),
        (0.0, -1.0),
        (1.0, -1.0),
        (-1.0, 0.0),
        (1.0, 0.0),
        (-1.0, 1.0),
        (0.0, 1.0),
        (1.0, 1.0),
    ] {
        font.draw_centered(text, cx + dx * o, cy + dy * o, scale, outline, out);
    }
    font.draw_centered(text, cx, cy, scale, fill, out);
}

fn char_file(c: &str) -> String {
    c.to_ascii_lowercase()
}

fn fmt_commas_hud(n: i32) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (i, ch) in s.chars().enumerate() {
        let rem = s.len() - i;
        if i > 0 && rem % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Draws the race HUD. `font` is the body font (its `line_height` is the text sprite's texel height).
pub fn draw(hs: &HudSprites, font: &crate::font::Font, st: &HudState, out: &mut Vec<Draw>) {
    // ---- pause button: glossy metallic circle (`pause_button.png`) + white bars (`pause_off.png`) matching `v2_fruit_splat_hud.jpg`
    let pause_ring = hs
        .size("pause_button")
        .map(|s| size_h(s, 0.105))
        .unwrap_or([112.0, 112.0]);
    let pause_sz = hs
        .size("pause_off")
        .map(|s| size_h(s, 0.056))
        .unwrap_or([60.0, 60.0]);
    let px = aligned(0, marker_x(8), 0.012 * W, pause_ring[0]);
    let py = aligned(0, marker_y(8), 0.015 * H, pause_ring[1]);
    hs.draw(
        "pause_button",
        rect_c(px, py, pause_ring[0], pause_ring[1]),
        1.0,
        out,
    );
    hs.draw(
        "pause_off",
        rect_c(px, py, pause_sz[0], pause_sz[1]),
        1.0,
        out,
    );

    // ---- top-left Coin & Gem currency pill right beside the pause button (`v2_fruit_splat_hud.jpg`)
    {
        let board_h = pause_ring[1] * 0.90;
        let board_w = board_h * 2.50;
        let bx = (W / 2.0 + px + pause_ring[0] * 0.5) + 8.0;
        let by = (H / 2.0 + py) - board_h * 0.5;
        hs.draw_path(
            "textures/top_bar/topbar_currency_board.png",
            [bx, by, board_w, board_h],
            0.96,
            out,
        );
        // Aspect-preserving animated spinning coin icon + count (top row)
        let coin_f = ((st.elapsed * 14.0) as usize % 19) + 1;
        let coin_path = format!("textures/top_bar/topbar_currency_coin_{coin_f}.png");
        let coin_use = if hs.size_path(&coin_path).is_some() {
            coin_path.as_str()
        } else {
            "textures/top_bar/topbar_currency_coin.png"
        };
        let ico_h = board_h * 0.36;
        let ix_c = bx + 36.0;
        let cy1 = by + board_h * 0.28;
        let cw_ico = hs
            .size_path(coin_use)
            .map(|s| ico_h * (s[0] / s[1].max(1.0)))
            .unwrap_or(ico_h);
        hs.draw_path(
            coin_use,
            [ix_c - cw_ico * 0.5, cy1 - ico_h * 0.5, cw_ico, ico_h],
            1.0,
            out,
        );
        let num_sc = (board_h * 0.34 / font.line_height).max(0.45);
        let coin_str = fmt_commas_hud(st.coins);
        let cw = font.width(&coin_str, num_sc);
        outlined(
            font,
            &coin_str,
            ix_c + ico_h * 0.5 + 14.0 + cw * 0.5,
            cy1,
            num_sc,
            [1.0, 0.93, 0.38, 1.0],
            [0.0, 0.0, 0.0, 0.92],
            out,
        );
        // Aspect-preserving animated sparkling gem icon + count (bottom row)
        let gem_f = ((st.elapsed * 10.0) as usize % 15) + 1;
        let gem_path = format!("textures/top_bar/topbar_currency_gem_{gem_f}.png");
        let gem_use = if hs.size_path(&gem_path).is_some() {
            gem_path.as_str()
        } else {
            "textures/top_bar/topbar_currency_gem.png"
        };
        let cy2 = by + board_h * 0.72;
        let gw_ico = hs
            .size_path(gem_use)
            .map(|s| ico_h * (s[0] / s[1].max(1.0)))
            .unwrap_or(ico_h);
        hs.draw_path(
            gem_use,
            [ix_c - gw_ico * 0.5, cy2 - ico_h * 0.5, gw_ico, ico_h],
            1.0,
            out,
        );
        let gem_str = fmt_commas_hud(st.gems);
        let gw = font.width(&gem_str, num_sc);
        outlined(
            font,
            &gem_str,
            ix_c + ico_h * 0.5 + 14.0 + gw * 0.5,
            cy2,
            num_sc,
            [0.92, 0.97, 1.0, 1.0],
            [0.0, 0.0, 0.0, 0.92],
            out,
        );
    }

    // ---- steering arrows (button controls, mode != Jenga): 0.1H, left one anchor 0 @ marker 8 + pause width,
    // right one anchor 1 @ marker 9 - pause width, both centred at y = +1.4 * arrow height.
    // UNRESOLVED: the horizontal offset is the width of the sprite at HUDPlayerElements+0x15c (taken as the pause button)
    // and which arrow is mirrored (arrow.png points right; the left one is drawn mirrored).
    let arrow = hs
        .size("arrow")
        .map(|s| size_h(s, 0.1))
        .unwrap_or([68.0, 108.0]);
    let arrow_y = arrow[1] * 1.4;
    if st.game_mode != 10 {
        let lx = aligned(0, marker_x(8), pause_ring[0], arrow[0]);
        let rx = aligned(1, marker_x(9), -pause_ring[0], arrow[0]);
        hs.draw_ex(
            "arrow",
            rect_c(lx, arrow_y, arrow[0], arrow[1]),
            [1.0; 4],
            true,
            [0.0, 0.0, 1.0, 1.0],
            out,
        );
        hs.draw("arrow", rect_c(rx, arrow_y, arrow[0], arrow[1]), 1.0, out);
    }

    // ---- ability button (CAbilityButton::Create + HUDPlayerElements::LayoutScreenUnpaused): trigger_4 (empty) is
    // 0.15H WIDE; trigger_0 (full) on top filled to 0.225 + 0.775 * charge; the bird icon `trigger_<char>` at
    // (0, -0.15 * trigger height) at the same scale. Right side: anchor 1 @ marker 9 - pause width / 2; its bottom sits
    // 0.15H above the right arrow's top.
    if let Some(charge) = st.ability {
        if let Some(t4) = hs.size("trigger_4") {
            let ready = charge >= 0.99;
            let t = st.elapsed;
            let pulse = if ready { 1.0 + 0.045 * (t * 6.0).sin() } else { 1.0 };
            let s = (0.15 * H / t4[0]) * pulse;
            let (bw, bh) = (t4[0] * s, t4[1] * s);
            let bx = aligned(1, marker_x(9), -pause_ring[0] * 0.5, bw);
            let by = arrow_y - arrow[1] * 0.5 - bh * 0.5 - 0.15 * H;
            // Radiant starburst aura behind fully charged Ability button (`v2_fruit_splat_hud.jpg`)
            if ready {
                let g = bw * (1.72 + 0.18 * (t * 4.8).cos());
                let ga = 0.62 + 0.25 * (t * 4.8).sin();
                hs.draw_path("uishared/abk_starglow.png", rect_c(bx, by, g, g), ga, out);
            }
            let r = rect_c(bx, by, bw, bh);
            hs.draw("trigger_4", r, 1.0, out);
            // UNRESOLVED: CAbilityButton::UpdateClip direction; the fill is clipped from the bottom up here.
            let fill = (0.225 + 0.775 * charge.clamp(0.0, 1.0)).min(1.0);
            {
                let top = 1.0 - fill;
                hs.draw_ex(
                    "trigger_0",
                    [r[0], r[1] + r[3] * top, r[2], r[3] * fill],
                    [1.0; 4],
                    false,
                    [0.0, top, 1.0, 1.0],
                    out,
                );
            }
            let icon = format!(
                "trigger_{}",
                char_file(st.characters.first().copied().unwrap_or("red"))
            );
            if let Some(isz) = hs.size(&icon) {
                hs.draw(
                    &icon,
                    rect_c(bx, by - bh * 0.15, isz[0] * s, isz[1] * s),
                    1.0,
                    out,
                );
            }
        }
    }

    // ---- top-center mode progress bar: Fruit Splat / Time Boom / Slalom / Competitor Progress Bar
    if let Some((got, target)) = st.fruit_progress {
        // Authentic Fruit Splat bar (`v2_fruit_splat_hud.jpg`): sky-blue rail filled with tiled `fruit_fruits.png`
        // + pulsing blue-white `fruit_particle_sparkle.png` at the leading edge.
        let bar_w = 0.44 * W;
        let l = hs
            .size("vs_bar_left")
            .map(|s| size_h(s, 0.022))
            .unwrap_or([24.0, 24.0]);
        let r = hs
            .size("vs_bar_right")
            .map(|s| size_h(s, 0.022))
            .unwrap_or([24.0, 24.0]);
        let scale = hs
            .size("vs_bar_left")
            .map(|s| l[1] / s[1].max(1.0))
            .unwrap_or(1.0);
        let lcx = -bar_w * 0.5;
        let rcx = bar_w * 0.5;
        let lcy = aligned(0, marker_y(8), 0.068 * H, l[1]);
        if let Some(mid) = hs.size("vs_bar_middle") {
            let mw = mid[0] * scale;
            let (x0, x1) = (lcx + l[0] * 0.45, rcx - r[0] * 0.45);
            let mut x = x0;
            while x < x1 {
                let w = mw.min(x1 - x);
                hs.draw_ex(
                    "vs_bar_middle",
                    rect_c(x + w * 0.5, lcy, w, l[1]),
                    [0.58, 0.85, 1.0, 1.0],
                    false,
                    [0.0, 0.0, w / mw, 1.0],
                    out,
                );
                x += mw;
            }
        }
        hs.draw_ex(
            "vs_bar_left",
            rect_c(lcx, lcy, l[0], l[1]),
            [0.58, 0.85, 1.0, 1.0],
            false,
            [0.0, 0.0, 1.0, 1.0],
            out,
        );
        hs.draw_ex(
            "vs_bar_right",
            rect_c(rcx, lcy, r[0], r[1]),
            [0.58, 0.85, 1.0, 1.0],
            false,
            [0.0, 0.0, 1.0, 1.0],
            out,
        );
        let frac = if target > 0 {
            (got as f32 / target as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fill_x0 = lcx - l[0] * 0.25;
        let fill_span = (rcx + r[0] * 0.25) - fill_x0;
        let fill_end = fill_x0 + fill_span * frac;
        if frac > 0.005 {
            if let Some(fsz) = hs.size("fruit_fruits") {
                let fh = 0.072 * H;
                let fw = fsz[0] * (fh / fsz[1].max(1.0));
                let mut x = fill_x0;
                while x < fill_end {
                    let w = fw.min(fill_end - x);
                    hs.draw_ex(
                        "fruit_fruits",
                        rect_c(x + w * 0.5, lcy - 2.0, w, fh),
                        [1.0; 4],
                        false,
                        [0.0, 0.0, (w / fw).clamp(0.0, 1.0), 1.0],
                        out,
                    );
                    x += fw;
                }
            }
            if let Some(sp) = hs.size("fruit_particle_sparkle") {
                let pulse = 1.0 + 0.16 * (st.elapsed * 9.0).sin();
                let ss = size_h(sp, 0.068 * pulse);
                hs.draw(
                    "fruit_particle_sparkle",
                    rect_c(fill_end, lcy - 2.0, ss[0], ss[1]),
                    0.95,
                    out,
                );
            }
        }
        // Crisp fruit count badge centered cleanly beneath the Fruit Splat bar (zero overlap with top-right speedometer)
        let badge = format!("{got}/{target}");
        let bsc = 0.044 * H / font.line_height;
        outlined(
            font,
            &badge,
            W / 2.0,
            H / 2.0 + lcy + 0.056 * H,
            bsc,
            [1.0, 0.92, 0.34, 1.0],
            [0.0, 0.0, 0.0, 0.92],
            out,
        );
    } else if let Some(frac) = st.timer_frac {
        // Authentic Time Boom (`timetrial_bomb` + burning wick + flickering spark) or Slalom (`slalom_clock` + fuse)
        let is_slalom = st.game_mode == 13;
        let bar_w = 0.44 * W;
        let lcy = aligned(0, marker_y(8), 0.068 * H, 26.0);
        let x0 = -bar_w * 0.5;
        let x1 = bar_w * 0.5;
        let frac = frac.clamp(0.0, 1.0);
        let tip = x0 + (x1 - x0) * frac;
        let fuse_name = if is_slalom { "slalom_fuse" } else { "timetrial_wick_left" };
        if let Some(fsz) = hs.size(fuse_name) {
            let fh = 0.026 * H;
            let fw = fsz[0] * (fh / fsz[1].max(1.0));
            let mut x = x0;
            while x < tip {
                let w = fw.min(tip - x);
                hs.draw_ex(
                    fuse_name,
                    rect_c(x + w * 0.5, lcy, w, fh),
                    [1.0; 4],
                    false,
                    [0.0, 0.0, (w / fw).clamp(0.0, 1.0), 1.0],
                    out,
                );
                x += fw;
            }
        }
        let icon_name = if is_slalom { "slalom_clock" } else { "timetrial_bomb" };
        if let Some(isz) = hs.size(icon_name) {
            let urgent = if frac < 0.25 {
                1.0 + 0.10 * (st.elapsed * 12.0).sin().abs()
            } else {
                1.0
            };
            let ss = size_h(isz, 0.082 * urgent);
            hs.draw(icon_name, rect_c(x0 - ss[0] * 0.28, lcy - 2.0, ss[0], ss[1]), 1.0, out);
        }
        if frac > 0.01 {
            if let Some(sp) = hs.size("timetrial_spark") {
                let flick = 0.92 + 0.22 * (st.elapsed * 18.0).sin();
                let ss = size_h(sp, 0.065 * flick);
                hs.draw("timetrial_spark", rect_c(tip, lcy - 2.0, ss[0], ss[1]), 1.0, out);
            }
        }
    } else if let Some(left) = hs.size("vs_bar_left") {
        let bar_w = 0.55 * W;
        let l = size_h(left, 0.02);
        let scale = l[1] / left[1];
        let lcx = aligned(2, 0.0, -bar_w * 0.5, l[0]);
        let lcy = aligned(0, marker_y(8), l[1] * 4.0, l[1]);
        let flag = hs
            .size("vs_bar_flag")
            .map(|s| size_h(s, 0.095))
            .unwrap_or([90.0, 100.0]);
        let fcx = bar_w + lcx + l[0] * 0.5 + flag[0] * 0.5;
        let fcy = lcy + l[1] * 0.5 - flag[1] * 0.5;
        // middle: tiled between the left cap's right edge and the flag's left edge
        if let Some(mid) = hs.size("vs_bar_middle") {
            let mw = mid[0] * scale;
            let (x0, x1) = (lcx + l[0] * 0.5, fcx - flag[0] * 0.5);
            let mut x = x0;
            while x < x1 {
                let w = mw.min(x1 - x);
                hs.draw_ex(
                    "vs_bar_middle",
                    rect_c(x + w * 0.5, lcy, w, l[1]),
                    [1.0; 4],
                    false,
                    [0.0, 0.0, w / mw, 1.0],
                    out,
                );
                x += mw;
            }
        }
        hs.draw("vs_bar_left", rect_c(lcx, lcy, l[0], l[1]), 1.0, out);
        hs.draw("vs_bar_flag", rect_c(fcx, fcy, flag[0], flag[1]), 1.0, out);
        let bar_left = lcx - l[0] * 0.4;
        let bar_right = fcx - flag[0] * 0.31;
        let span = bar_right - bar_left;
        let race = st.game_mode == 4;
        let arrow_sz = hs
            .size("vs_arrow")
            .map(|s| size_h(s, 0.08))
            .unwrap_or([65.0, 86.0]);
        let marker = |i: usize, out: &mut Vec<Draw>| {
            let p = st.progress.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            let x = bar_left + span * p;
            let ch = char_file(st.characters.get(i).copied().unwrap_or("red"));
            if i != 0 && race {
                // others in a RACE: `Race_marker_<char>` at the middle piece's scale, on the bar
                let name = format!("race_marker_{ch}");
                if let Some(m) = hs.size(&name) {
                    hs.draw(&name, rect_c(x, lcy, m[0] * scale, m[1] * scale), 1.0, out);
                }
            } else {
                // vs_arrow (0.08H) with its bottom on the bar centre + the `bosses/boss_<char>` portrait:
                // a square of 0.85 * arrow width, top at arrow centre - 0.45 * arrow height (PlayerIconCustomRender).
                // UNRESOLVED: the tints 0xfffa363a / 0xff08b4ff are only set when CGame+0x32bc == 1; untinted here.
                let ay = lcy - arrow_sz[1] * 0.5;
                hs.draw(
                    "vs_arrow",
                    rect_c(x, ay, arrow_sz[0], arrow_sz[1]),
                    1.0,
                    out,
                );
                let side = arrow_sz[0] * 0.85;
                let name = format!("bosses/boss_{ch}");
                hs.draw(
                    &name,
                    [
                        W / 2.0 + x - side * 0.5,
                        H / 2.0 + ay - arrow_sz[1] * 0.45,
                        side,
                        side,
                    ],
                    1.0,
                    out,
                );
            }
        };
        for i in 1..st.progress.len() {
            marker(i, out);
        }
        marker(0, out);
    }

    // ---- race position: text "8" 0.1H high at x 0, centre y = -H/2 + 0.15H + h/2; fill 0xffb2d234, outline 0xff3f770d;
    // the ordinal suffix at half scale right of it (x + 0.35 * number width + suffix width / 2, y - 0.25 * h).
    if st.racers > 1 && st.position >= 1 && !st.in_slingshot {
        let scale = 0.1 * H / font.line_height;
        let h = font.line_height * scale;
        let cy = -H / 2.0 + 0.15 * H + h * 0.5;
        let num = format!("{}", st.position);
        let nw = font.width(&num, scale);
        outlined(
            font,
            &num,
            W / 2.0,
            H / 2.0 + cy,
            scale,
            POS_GREEN,
            POS_OUTLINE,
            out,
        );
        let key = match st.position {
            1 => "ORDINAL_SUFFIX_ST",
            2 => "ORDINAL_SUFFIX_ND",
            3 => "ORDINAL_SUFFIX_RD",
            _ => "ORDINAL_SUFFIX_TH",
        };
        let fallback = match st.position {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        };
        let suffix = hs.string(key, fallback);
        let sw = font.width(&suffix, scale * 0.5);
        outlined(
            font,
            &suffix,
            W / 2.0 + nw * 0.35 + sw * 0.5,
            H / 2.0 + cy - 0.25 * h,
            scale * 0.5,
            POS_GREEN,
            POS_OUTLINE,
            out,
        );
    }

    // ---- slingshot: PULL_BACK text, 0.1H, centred, y = -0.2H, alpha 0.7
    if st.in_slingshot {
        let scale = 0.1 * H / font.line_height;
        let t = hs.string("PULL_BACK", "PULL BACK");
        outlined(
            font,
            &t,
            W / 2.0,
            H / 2.0 - 0.2 * H,
            scale,
            [1.0, 1.0, 1.0, 0.7],
            [0.0, 0.0, 0.0, 0.7],
            out,
        );
    }

    // ---- countdown: countdown_3/2/1 are 0.2H high, centred at y = -0.2H; countdown_go 0.1H with the Process "pop"
    // scale (|v| * 0.5 + 1). UNRESOLVED: the pop curves (InGameScreen state +0x1ad0); a 0.35 s ease is used here.
    if let Some(left) = st.countdown_left {
        let n = left.ceil() as i32;
        if (1..=3).contains(&n) {
            let name = format!("countdown_{n}");
            if let Some(sz) = hs.size(&name) {
                let frac = left - (n - 1) as f32; // 1 -> 0 within the second
                let pop = 1.0 + 0.25 * ((frac - 0.65).max(0.0) / 0.35);
                let s = size_h(sz, 0.2 * pop);
                hs.draw(&name, rect_c(0.0, -0.2 * H, s[0], s[1]), 1.0, out);
            }
        }
    }
    if let Some(t) = st.since_go {
        if t < 1.0 {
            if let Some(sz) = hs.size("countdown_go") {
                let v = (1.0 - t / 1.0).max(0.0);
                let s = size_h(sz, 0.1 * (v * 0.5 + 1.0));
                hs.draw(
                    "countdown_go",
                    rect_c(0.0, -0.2 * H, s[0], s[1]),
                    (1.0 - (t - 0.7).max(0.0) / 0.3).clamp(0.0, 1.0),
                    out,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_match_calc_aligned_position() {
        // anchor 0: left side on marker + offset
        assert_eq!(aligned(0, -960.0, 10.0, 100.0), -960.0 + 10.0 + 50.0);
        // anchor 1: right side on marker + offset
        assert_eq!(aligned(1, 960.0, -10.0, 100.0), 960.0 - 10.0 - 50.0);
        // anchor 2: centre
        assert_eq!(aligned(2, 0.0, 5.0, 100.0), 5.0);
    }

    #[test]
    fn display_height_fraction_scaling() {
        let s = size_h([134.0, 212.0], 0.1);
        assert!((s[1] - 108.0).abs() < 1e-3);
        assert!((s[0] - 134.0 * 108.0 / 212.0).abs() < 1e-3);
    }
}
