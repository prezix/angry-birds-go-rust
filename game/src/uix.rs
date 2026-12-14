//! Interpreter for the 2.9.1 screen layouts (`xml/ui/*.xml`, decoded by abgtool).
//!
//! Units follow the game's UI system: `pt` = 1/100 of the screen height, `%` = percent of the parent window,
//! positions name a pivot point inside the parent, `Include block=` expands a parameterised block from `uiblocks.xml`
//! (`_name` in an attribute value is replaced by the parameter), `style=` supplies default attributes.
use crate::gfx::{Draw, SpriteRenderer, TextureId};
use crate::loc::Loc;
use crate::sdf::SdfFont;
use crate::ui::{solid, tinted, Rect, Tex, STAGE_H, STAGE_W};
use crate::uianim::{self, Clock, Curves};
use abgtool::atlas;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub type Attrs = Vec<(String, String)>;

#[derive(Clone, Debug)]
pub struct Node {
    pub tag: String,
    pub attrs: Attrs,
    pub children: Vec<Node>,
}

impl Node {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// `CWindow_Container` -> `Container`: the instance name after the class prefix.
    pub fn name(&self) -> &str {
        self.tag.split_once('_').map(|(_, n)| n).unwrap_or("")
    }

    pub fn id(&self) -> &str {
        self.attr("id").unwrap_or_else(|| self.name())
    }
}

fn convert(n: roxmltree::Node) -> Node {
    Node {
        tag: n.tag_name().name().to_string(),
        attrs: n
            .attributes()
            .map(|a| (a.name().to_ascii_lowercase(), a.value().to_string()))
            .collect(),
        children: n
            .children()
            .filter(|c| c.is_element())
            .map(convert)
            .collect(),
    }
}

fn parse_file(path: &Path) -> Result<Node, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc = roxmltree::Document::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(convert(doc.root_element()))
}

struct Block {
    params: Vec<String>,
    children: Vec<Node>,
}

/// Styles and blocks shared by every screen.
struct Defs {
    styles: HashMap<String, Attrs>,
    blocks: HashMap<String, Block>,
}

impl Defs {
    fn load(ui_dir: &Path) -> Result<Defs, String> {
        let mut defs = Defs {
            styles: HashMap::new(),
            blocks: HashMap::new(),
        };
        for style in parse_file(&ui_dir.join("uistyles.xml"))?.children {
            if let Some(name) = style.attr("name") {
                defs.styles.insert(
                    name.to_ascii_lowercase(),
                    style
                        .attrs
                        .iter()
                        .filter(|(k, _)| k != "name")
                        .cloned()
                        .collect(),
                );
            }
        }
        for block in parse_file(&ui_dir.join("uiblocks.xml"))?.children {
            if let Some(name) = block.attr("name") {
                let params = block
                    .attr("parameters")
                    .map(|p| {
                        p.split(',')
                            .map(|s| s.trim().to_ascii_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                defs.blocks.insert(
                    name.to_ascii_lowercase(),
                    Block {
                        params,
                        children: block.children,
                    },
                );
            }
        }
        Ok(defs)
    }

    fn expand(
        &self,
        node: &Node,
        params: &HashMap<String, String>,
        out: &mut Vec<Node>,
        depth: u32,
    ) {
        if depth > 16 {
            return;
        }
        let sub = |v: &str| -> String {
            match v
                .strip_prefix('_')
                .and_then(|p| params.get(&p.to_ascii_lowercase()))
            {
                Some(value) => value.clone(),
                None => v.to_string(),
            }
        };
        // tag names are case-insensitive to the XGS loader: 14 layouts write `<include block=..>` (e.g. the map's GO button)
        if node.tag.eq_ignore_ascii_case("Include") {
            let Some(block) = node
                .attr("block")
                .and_then(|b| self.blocks.get(&b.to_ascii_lowercase()))
            else {
                return;
            };
            let mut inner: HashMap<String, String> = HashMap::new();
            for p in &node.children {
                if p.tag.eq_ignore_ascii_case("Parameter") {
                    if let (Some(id), Some(value)) = (p.attr("id"), p.attr("value")) {
                        inner.insert(id.to_ascii_lowercase(), sub(value));
                    }
                }
            }
            for name in &block.params {
                inner.entry(name.clone()).or_default();
            }
            // CXMLParser::Traverse @007d9090: the Include node is handed down with the block; every window created at
            // the block's top level gets the Include's own attributes (except `block`) parsed over its own
            // (CTreeNodeData::CopyDataFrom), and the Include's non-Parameter children traversed into it before the
            // block's own children. A top-level Include inside the block gets nothing (it passes its own node on).
            let extra_attrs: Vec<(String, String)> = node
                .attrs
                .iter()
                .filter(|(k, _)| k != "block")
                .map(|(k, v)| (k.clone(), sub(v)))
                .collect();
            let extra_children: Vec<&Node> = node
                .children
                .iter()
                .filter(|c| !c.tag.eq_ignore_ascii_case("Parameter"))
                .collect();
            let mut chained = params.clone();
            chained.extend(inner.iter().map(|(k, v)| (k.clone(), v.clone())));
            for child in &block.children {
                let start = out.len();
                self.expand(child, &inner, out, depth + 1);
                if child.tag.eq_ignore_ascii_case("Include")
                    || (extra_attrs.is_empty() && extra_children.is_empty())
                {
                    continue;
                }
                for top in out[start..].iter_mut() {
                    for (k, v) in &extra_attrs {
                        match top.attrs.iter_mut().find(|(tk, _)| tk == k) {
                            Some(slot) => slot.1 = v.clone(),
                            None => top.attrs.push((k.clone(), v.clone())),
                        }
                    }
                    let mut first = Vec::new();
                    for c in &extra_children {
                        self.expand(c, &chained, &mut first, depth + 1);
                    }
                    first.append(&mut top.children);
                    top.children = first;
                }
            }
            return;
        }
        let mut copy = Node {
            tag: node.tag.clone(),
            attrs: node
                .attrs
                .iter()
                .map(|(k, v)| (k.clone(), sub(v)))
                .collect(),
            children: Vec::new(),
        };
        for child in &node.children {
            self.expand(child, params, &mut copy.children, depth + 1);
        }
        out.push(copy);
    }
}

/// Atlases that also get a greyscale copy: the locked campaign map nodes are drawn desaturated.
const GREY_ATLASES: [&str; 1] = ["uimapscreen"];

/// Everything loaded onto the GPU that screens refer to by name.
pub struct Resources {
    atlas_tex: Vec<Tex>,
    /// greyscale copies of some atlases (atlas texture index -> grey texture), see `GREY_ATLASES`
    grey_tex: HashMap<usize, Tex>,
    /// lower-case sprite path (`uishared/abk_gem.png`) -> (atlas texture index, pixel rect)
    sprites: HashMap<String, (usize, Rect)>,
    files: HashMap<String, Tex>,
    fonts: Vec<SdfFont>,
    white: TextureId,
    pub loc: Loc,
}

pub struct Hit {
    pub rect: Rect,
    pub action: String,
    pub sound: Option<String>,
    pub id: String,
}

pub struct Screen {
    pub root: Node,
}

pub struct UiSystem {
    defs: Defs,
    res: Resources,
    root_dir: PathBuf,
    screens: HashMap<String, Screen>,
    /// `uicurves.xml`, for the windows' CBehaviourAnimation states (screen transitions)
    curves: Curves,
}

impl UiSystem {
    pub fn new(renderer: &mut SpriteRenderer, root: &Path) -> Result<UiSystem, String> {
        let defs = Defs::load(&root.join("xml/xml/ui"))?;
        let mut res = Resources {
            atlas_tex: Vec::new(),
            grey_tex: HashMap::new(),
            sprites: HashMap::new(),
            files: HashMap::new(),
            fonts: Vec::new(),
            white: renderer.white_pixel(),
            loc: Loc::load(&root.join("loc/locdb.xlc"))?,
        };
        for font in [
            "bold_ab_sdf_32",
            "regular_ab_sdf_32",
            "plain_ab_sdf_32",
            "opensans_regular_sdf_32",
        ] {
            res.fonts.push(SdfFont::load(renderer, root, font)?);
        }
        for group in ["ui_core", "ui_tournaments"] {
            let dir = root.join(format!("pak/ui/{group}/textures"));
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in read.flatten() {
                let path = item.path();
                if path.extension().and_then(|e| e.to_str()) != Some("atlas") {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                // every page: `<stem>_1_of_1.png`, or `<stem>_1_of_N.png` .. `<stem>_N_of_N.png` (record field +4)
                let mut pages: Vec<(TextureId, u32, u32, std::path::PathBuf)> = Vec::new();
                let single = root.join(format!("textures/ui/{group}/textures/{stem}_1_of_1.png"));
                let files: Vec<std::path::PathBuf> = if single.is_file() {
                    vec![single]
                } else {
                    (2..=8)
                        .find(|n| {
                            root.join(format!("textures/ui/{group}/textures/{stem}_1_of_{n}.png"))
                                .is_file()
                        })
                        .map(|n| {
                            (1..=n)
                                .map(|i| {
                                    root.join(format!(
                                        "textures/ui/{group}/textures/{stem}_{i}_of_{n}.png"
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };
                for png in files {
                    let Ok((id, w, h)) = renderer.load_png(&png) else {
                        break;
                    };
                    pages.push((id, w, h, png));
                }
                if pages.is_empty() {
                    continue;
                }
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let sizes: Vec<(u32, u32)> = pages.iter().map(|p| (p.1, p.2)).collect();
                let parsed = atlas::parse_pages(&bytes, &sizes)?;
                let base = res.atlas_tex.len();
                for (i, (id, w, h, png)) in pages.iter().enumerate() {
                    res.atlas_tex.push(Tex {
                        id: *id,
                        w: *w as f32,
                        h: *h as f32,
                    });
                    if GREY_ATLASES.contains(&stem.as_str()) {
                        if let Ok((gid, _, _)) = renderer.load_png_greyscale(png) {
                            res.grey_tex.insert(
                                base + i,
                                Tex {
                                    id: gid,
                                    w: *w as f32,
                                    h: *h as f32,
                                },
                            );
                        }
                    }
                }
                for s in parsed.sprites {
                    let index = base + (s.page as usize).min(pages.len() - 1);
                    res.sprites.insert(
                        s.name.to_ascii_lowercase(),
                        (index, [s.x as f32, s.y as f32, s.w as f32, s.h as f32]),
                    );
                }
            }
        }
        Ok(UiSystem {
            defs,
            res,
            root_dir: root.to_path_buf(),
            screens: HashMap::new(),
            curves: Curves::load(&root.join("xml/xml/ui/uicurves.xml")),
        })
    }

    /// Loads `xml/ui/<name>.xml` (e.g. `uilandingscreen`), expanding blocks and preloading its stand-alone textures.
    pub fn load_screen(&mut self, renderer: &mut SpriteRenderer, name: &str) -> Result<(), String> {
        let raw = parse_file(&self.root_dir.join(format!("xml/xml/ui/{name}.xml")))?;
        let mut out = Vec::new();
        self.defs.expand(&raw, &HashMap::new(), &mut out, 0);
        let root = out.pop().ok_or("empty screen")?;
        let mut files = HashSet::new();
        collect_files(&root, &mut files);
        for file in files {
            self.res.load_file(renderer, &self.root_dir, &file);
        }
        self.screens.insert(name.to_string(), Screen { root });
        Ok(())
    }

    pub fn has_screen(&self, name: &str) -> bool {
        self.screens.contains_key(name)
    }

    /// Draws a loaded screen over the whole stage. `show` names windows (by id or instance name) that the game code
    /// makes visible although the layout starts them hidden.
    pub fn draw(
        &self,
        name: &str,
        show: &[&str],
        texts: &HashMap<String, String>,
        out: &mut Vec<Draw>,
        hits: &mut Vec<Hit>,
    ) -> Option<usize> {
        self.draw_animated(name, show, texts, out, hits, None, &mut Vec::new())
    }

    /// `draw` with the screen's CBehaviourAnimation states applied (see `uianim`): `clock` lists the states the screen
    /// was sent ("transition-in", "transition-out") and when. `moved` receives, for every window with an id that the
    /// animation displaced (itself or through an ancestor), that displacement in stage pixels: content the game code
    /// draws inside such a window (the shop's item cards) moves with it.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_animated(
        &self,
        name: &str,
        show: &[&str],
        texts: &HashMap<String, String>,
        out: &mut Vec<Draw>,
        hits: &mut Vec<Hit>,
        clock: Option<Clock>,
        moved: &mut Vec<(String, [f32; 2])>,
    ) -> Option<usize> {
        let Some(screen) = self.screens.get(name) else {
            return None;
        };
        let mut cx = Ctx {
            defs: &self.defs,
            res: &self.res,
            unit: STAGE_H / 100.0,
            show,
            texts,
            out,
            hits,
            alpha: 1.0,
            split: None,
            auto_pos: None,
            curves: &self.curves,
            clock,
            offset: [0.0, 0.0],
            moved: Vec::new(),
        };
        cx.node(&screen.root, [0.0, 0.0, STAGE_W, STAGE_H], true);
        moved.extend(cx.moved);
        cx.split
    }

    /// CScreenContainer::Process @003d1944: a closing screen is deleted once the FIRST CBehaviourAnimation of its root
    /// window has no running state; seconds until then (0: delete now, also when the root has no animation).
    pub fn transition_remaining(&self, name: &str, clock: Clock) -> f32 {
        self.screens
            .get(name)
            .and_then(|s| s.root.children.iter().find(|c| c.tag == "CBehaviourAnimation"))
            .map(|b| uianim::remaining(b, clock, &self.curves))
            .unwrap_or(0.0)
    }

    /// The sounds the screen's CBehaviourSound windows play on `state` (PopupTransitions: ABY_ui_slide_in / _out);
    /// windows hidden in the layout are left out unless named in `show`.
    pub fn state_sounds(&self, name: &str, state: &str, show: &[&str]) -> Vec<String> {
        fn walk(n: &Node, state: &str, show: &[&str], root: bool, out: &mut Vec<String>) {
            let hidden = n.attr("visibility").is_some_and(|v| {
                v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("hidetree")
            });
            let shown = show
                .iter()
                .any(|s| s.eq_ignore_ascii_case(n.id()) || s.eq_ignore_ascii_case(n.name()));
            if hidden && !root && !shown {
                return;
            }
            for c in &n.children {
                if c.tag == "CBehaviourSound" {
                    for st in &c.children {
                        if st.tag == "State"
                            && st.attr("name").is_some_and(|s| s.eq_ignore_ascii_case(state))
                        {
                            if let Some(sound) = st.attr("sound") {
                                out.push(sound.to_string());
                            }
                        }
                    }
                } else if !c.tag.starts_with("CBehaviour") {
                    walk(c, state, show, false, out);
                }
            }
        }
        let mut out = Vec::new();
        if let Some(s) = self.screens.get(name) {
            walk(&s.root, state, show, true, &mut out);
        }
        out
    }
}

fn collect_files(n: &Node, into: &mut HashSet<String>) {
    for (k, v) in &n.attrs {
        if k.starts_with("texture") || k == "paneltexture" || k == "innertexture" {
            if let Some(path) = v.strip_prefix("file:") {
                into.insert(path.to_string());
            }
        }
    }
    for c in &n.children {
        collect_files(c, into);
    }
}

impl Resources {
    fn load_file(&mut self, renderer: &mut SpriteRenderer, root: &Path, spec: &str) {
        // `UIPAK:Textures/NonAtlased/X.png` -> textures/ui/ui_core/nonatlased/x.png
        let rel = spec
            .split_once(':')
            .map(|(_, r)| r)
            .unwrap_or(spec)
            .to_ascii_lowercase();
        let rel = rel.strip_prefix("textures/").unwrap_or(&rel).to_string();
        let path = root.join("textures/ui/ui_core").join(&rel);
        if let Ok((id, w, h)) = renderer.load_png(&path) {
            self.files.insert(
                spec.to_ascii_lowercase(),
                Tex {
                    id,
                    w: w as f32,
                    h: h as f32,
                },
            );
        } else {
            eprintln!("ui: missing texture file {}", path.display());
        }
    }

    /// Resolves `shared:UIShared/ABK_Gem.png`, `UITopBar/Red.png` or `file:UIPAK:...` to (texture, source rect).
    fn texture(&self, spec: &str) -> Option<(Tex, Rect)> {
        if let Some(path) = spec.strip_prefix("file:") {
            let t = self.files.get(&path.to_ascii_lowercase())?;
            return Some((
                Tex {
                    id: t.id,
                    w: t.w,
                    h: t.h,
                },
                [0.0, 0.0, t.w, t.h],
            ));
        }
        let name = spec
            .split_once(':')
            .map(|(_, n)| n)
            .unwrap_or(spec)
            .to_ascii_lowercase();
        let &(index, rect) = self.sprites.get(&name)?;
        let t = &self.atlas_tex[index];
        Some((
            Tex {
                id: t.id,
                w: t.w,
                h: t.h,
            },
            rect,
        ))
    }
}

struct Ctx<'a> {
    defs: &'a Defs,
    res: &'a Resources,
    unit: f32,
    show: &'a [&'a str],
    texts: &'a HashMap<String, String>,
    out: &'a mut Vec<Draw>,
    hits: &'a mut Vec<Hit>,
    alpha: f32,
    /// Index in `out` where the first 3D render-callback window sits.
    split: Option<usize>,
    /// Set by a CAutoLayout parent for the next child: (horizontal axis, position in % of the parent).
    auto_pos: Option<(bool, f32)>,
    curves: &'a Curves,
    /// the states the screen was sent, for its windows' CBehaviourAnimation (None: drawn as laid out)
    clock: Option<Clock<'a>>,
    /// displacement the animation gave the current window's ancestors (stage pixels)
    offset: [f32; 2],
    moved: Vec<(String, [f32; 2])>,
}

/// UI::LayoutEvenly @007bf4a8: centres (in %) of `count` children each `c` % long: gap = max(0, 100 - count*c) /
/// (count + 1), child i at gap + c/2 + i*(c + gap).
fn even_positions(count: usize, c: f32) -> Vec<f32> {
    let n = count as f32;
    let gap = (100.0 - n * c).max(0.0) / (n + 1.0);
    (0..count)
        .map(|i| gap + c * 0.5 + i as f32 * (c + gap))
        .collect()
}

/// Clips the axis-aligned quads `out[from..]` to `clip`, moving their uv edges by the same fractions (works for
/// flipped uv rects too); quads left with no area are removed.
fn clip_draws(out: &mut Vec<Draw>, from: usize, clip: Rect) {
    let (cx0, cy0, cx1, cy1) = (clip[0], clip[1], clip[0] + clip[2], clip[1] + clip[3]);
    let mut i = from;
    while i < out.len() {
        let d = &mut out[i];
        let [x, y, w, h] = d.inst.rect;
        let (x0, y0, x1, y1) = (x.max(cx0), y.max(cy0), (x + w).min(cx1), (y + h).min(cy1));
        if x1 <= x0 || y1 <= y0 || w <= 0.0 || h <= 0.0 {
            out.remove(i);
            continue;
        }
        let [u0, v0, u1, v1] = d.inst.uv;
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        d.inst.uv = [
            lerp(u0, u1, (x0 - x) / w),
            lerp(v0, v1, (y0 - y) / h),
            lerp(u0, u1, (x1 - x) / w),
            lerp(v0, v1, (y1 - y) / h),
        ];
        d.inst.rect = [x0, y0, x1 - x0, y1 - y0];
        i += 1;
    }
}

/// Attribute lookup: the window's own value first, then its style's.
fn get<'n>(defs: &'n Defs, n: &'n Node, key: &str) -> Option<&'n str> {
    n.attr(key).or_else(|| {
        let style = n.attr("style")?;
        defs.styles
            .get(&style.to_ascii_lowercase())?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    })
}

/// `0xRRGGBBAA`; a bare `0` is fully transparent.
fn parse_colour(v: &str) -> Option<[f32; 4]> {
    let v = v.trim();
    let n = if let Some(hex) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        v.parse::<u32>().ok()?
    };
    Some([
        (n >> 24) as f32 / 255.0,
        ((n >> 16) & 255) as f32 / 255.0,
        ((n >> 8) & 255) as f32 / 255.0,
        (n & 255) as f32 / 255.0,
    ])
}

fn parse_bool(v: Option<&str>, default: bool) -> bool {
    match v {
        Some(s) => s.eq_ignore_ascii_case("true") || s == "1",
        None => default,
    }
}

impl<'a> Ctx<'a> {
    /// A length with its unit, against `parent` (the parent's size on the axis the value belongs to).
    fn dim(&self, v: &str, parent: f32) -> f32 {
        let v = v.trim();
        let number = |s: &str| s.trim().parse::<f32>().unwrap_or(0.0);
        if let Some(p) = v.strip_suffix("%t") {
            number(p) / 100.0 * parent
        } else if let Some(p) = v.strip_suffix('%') {
            number(p) / 100.0 * parent
        } else if let Some(p) = v.strip_suffix("pt") {
            number(p) * self.unit
        } else if let Some(p) = v.strip_suffix("px") {
            number(p) * self.unit / 10.0
        } else {
            number(v) * self.unit
        }
    }

    /// State set by game code through `texts["@state:<id>"]` (`CStateWindow::SetState`), if any.
    fn state_of(&self, n: &Node) -> Option<usize> {
        if n.id().is_empty() {
            return None;
        }
        self.texts
            .get(&format!("@state:{}", n.id()))
            .and_then(|v| v.trim().parse().ok())
    }

    fn texture_of(&self, n: &Node) -> Option<(Tex, Rect)> {
        // `texts["@texture:<id>"]`: the game code replaced the texture (CCharacterIcon::SetCharacter, CKartIcon::SetKart)
        if !n.id().is_empty() {
            if let Some(spec) = self.texts.get(&format!("@texture:{}", n.id())) {
                if let Some(t) = self.res.texture(spec) {
                    return Some(t);
                }
            }
        }
        let state = self.state_of(n).unwrap_or(0);
        let spec = get(self.defs, n, &format!("texture{state}"))
            .or_else(|| get(self.defs, n, "texture"))
            .or_else(|| get(self.defs, n, "texture0"))?;
        self.res.texture(spec)
    }

    fn node(&mut self, n: &Node, parent: Rect, is_root: bool) {
        let auto_pos = self.auto_pos.take();
        let tag = n.tag.as_str();
        if tag.starts_with("CBehaviour") || tag == "CRenderOrder" || tag == "Parameter" {
            return;
        }
        // `texts["@hide:<id>"]`: the game code hid this window (e.g. an empty reward row)
        if !n.id().is_empty() && self.texts.contains_key(&format!("@hide:{}", n.id())) {
            return;
        }
        // `!Id` in the show list: a template the game code lays out itself (e.g. the map's `SourcePath` tile, which
        // CCampaignMapWindow::LayoutCampaignMap clones once per tile and repositions), so the layout pass skips it
        if !n.id().is_empty()
            && self.show.iter().any(|s| {
                s.strip_prefix('!')
                    .is_some_and(|s| s.eq_ignore_ascii_case(n.id()))
            })
        {
            return;
        }
        let forced = self
            .show
            .iter()
            .any(|s| s.eq_ignore_ascii_case(n.id()) || s.eq_ignore_ascii_case(n.name()));
        let hidden = get(self.defs, n, "visibility")
            .map(|v| v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("hidetree"))
            .unwrap_or(false);
        // CBehaviourAnimation: the running states overwrite the numbers of width / height / xPos / yPos (keeping the
        // attribute's unit) and the alpha; CLayout::DoLayout then lays the window out with them
        let animated = self.animated(n);
        let attr_of = |key: &str| -> Option<String> {
            let base = get(self.defs, n, key);
            match animated.iter().find(|(k, _)| *k == key) {
                Some((_, v)) => {
                    let unit = base
                        .map(|b| b.trim().trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
                        .unwrap_or("%");
                    Some(format!("{v}{unit}"))
                }
                None => base.map(|b| b.to_string()),
            }
        };
        let own_alpha: f32 = attr_of("alpha")
            .and_then(|v| v.trim_end_matches('%').parse().ok())
            .unwrap_or(1.0);
        if own_alpha <= 0.0 && !forced {
            return;
        }
        if hidden && !forced && !is_root {
            return;
        }
        let saved_alpha = self.alpha;
        self.alpha *= own_alpha;
        let tex = self.texture_of(n);
        let aspect = tex.as_ref().map(|(_, r)| r[2] / r[3].max(1.0));
        let width = attr_of("width").map(|v| self.dim(&v, parent[2]));
        let height = attr_of("height").map(|v| self.dim(&v, parent[3]));
        let (w, h) = match (width, height, aspect) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some(a)) => (w, w / a),
            (None, Some(h), Some(a)) => (h * a, h),
            (Some(w), None, None) => (w, parent[3]),
            (None, Some(h), None) => (parent[2], h),
            (None, None, _) => (parent[2], parent[3]),
        };
        let pivot = get(self.defs, n, "pivot")
            .unwrap_or("topleft")
            .to_ascii_lowercase();
        let centred = pivot.contains("centre") || pivot.contains("center");
        let px = if pivot.contains("left") {
            0.0
        } else if pivot.contains("right") {
            1.0
        } else if centred || pivot == "top" || pivot == "bottom" {
            0.5
        } else {
            0.0
        };
        let py = if pivot.contains("top") {
            0.0
        } else if pivot.contains("bottom") {
            1.0
        } else if centred || pivot == "left" || pivot == "right" {
            0.5
        } else {
            0.0
        };
        let mut x = attr_of("xpos")
            .map(|v| self.dim(&v, parent[2]))
            .unwrap_or(0.0);
        let mut y = attr_of("ypos")
            .map(|v| self.dim(&v, parent[3]))
            .unwrap_or(0.0);
        match auto_pos {
            Some((true, pct)) => x = pct / 100.0 * parent[2],
            Some((false, pct)) => y = pct / 100.0 * parent[3],
            None => {}
        }
        // how far the animation moved this window from its laid-out place (positions only)
        let saved_offset = self.offset;
        if !is_root && animated.iter().any(|(k, _)| *k == "xpos" || *k == "ypos") {
            let bx = get(self.defs, n, "xpos")
                .map(|v| self.dim(v, parent[2]))
                .unwrap_or(0.0);
            let by = get(self.defs, n, "ypos")
                .map(|v| self.dim(v, parent[3]))
                .unwrap_or(0.0);
            if auto_pos.is_none() {
                self.offset = [self.offset[0] + x - bx, self.offset[1] + y - by];
            }
        }
        if self.offset != [0.0, 0.0] && !n.id().is_empty() {
            self.moved.push((n.id().to_string(), self.offset));
        }
        let rect = [parent[0] + x - px * w, parent[1] + y - py * h, w, h];

        // CKartTintWindow and other state windows: `tint<state>` replaces the colour once the game code set a state
        let colour = self
            .state_of(n)
            .and_then(|st| get(self.defs, n, &format!("tint{st}")))
            .and_then(parse_colour)
            .or_else(|| get(self.defs, n, "colour").and_then(parse_colour));
        // CPriceLabel derives from CTextLabel (CStaticType<CPriceLabel, CTextLabel>)
        if tag.starts_with("CTextLabel") || tag.starts_with("CPriceLabel") {
            self.text(n, rect);
        } else if tag.starts_with("CPanelWindow") {
            {
                let mut c = colour.unwrap_or([1.0; 4]);
                c[3] *= self.alpha;
                self.panel(n, rect, c)
            };
        } else if let Some((t, src)) = tex {
            let c = colour.unwrap_or([1.0; 4]);
            let a = c[3] * self.alpha;
            let mut d = tinted(&t, src, rect, [c[0] * a, c[1] * a, c[2] * a, a]);
            if parse_bool(get(self.defs, n, "hflip"), false) {
                d.inst.uv.swap(0, 2);
            }
            if parse_bool(get(self.defs, n, "vflip"), false) {
                d.inst.uv.swap(1, 3);
            }
            self.out.push(d);
        } else if tag.starts_with("CValueDrivenBar") {
            let segs = get(self.defs, n, "segments")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            if segs > 0 {
                let val: f32 = if !n.id().is_empty() {
                    self.texts
                        .get(&format!("@value:{}", n.id()))
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                let pip_w = get(self.defs, n, "pipwidth")
                    .map(|v| self.dim(v, rect[2]))
                    .unwrap_or(rect[2] / segs as f32);
                let pip_h = get(self.defs, n, "pipheight")
                    .map(|v| self.dim(v, rect[3]))
                    .unwrap_or(rect[3]);
                let active_tex = get(self.defs, n, "textureactive")
                    .and_then(|t| self.res.texture(t));
                let inactive_tex = get(self.defs, n, "textureinactive")
                    .and_then(|t| self.res.texture(t));
                let ca = get(self.defs, n, "colouractive")
                    .and_then(parse_colour)
                    .unwrap_or([1.0; 4]);
                let ci = get(self.defs, n, "colourinactive")
                    .and_then(parse_colour)
                    .unwrap_or([1.0; 4]);
                let total_w = pip_w * segs as f32;
                let step = if segs > 1 && total_w > rect[2] {
                    (rect[2] - pip_w) / (segs - 1) as f32
                } else {
                    pip_w
                };
                let start_x = rect[0] + (rect[2] - (pip_w + step * (segs - 1) as f32)).max(0.0) * 0.5;
                let py = rect[1] + (rect[3] - pip_h) * 0.5;
                for i in 0..segs {
                    let active = (i as f32) < val;
                    let sprite = if active {
                        active_tex.as_ref()
                    } else {
                        inactive_tex.as_ref()
                    };
                    let c = if active { ca } else { ci };
                    if let Some((t, src)) = sprite {
                        let a = c[3] * self.alpha;
                        self.out.push(tinted(
                            t,
                            *src,
                            [start_x + i as f32 * step, py, pip_w, pip_h],
                            [c[0] * a, c[1] * a, c[2] * a, a],
                        ));
                    }
                }
            }
        } else if tag.starts_with("CRenderCallbackWindow") {
            // filled by game code (the 3D kart view): everything drawn after this point goes over it
            self.split.get_or_insert(self.out.len());
        } else if let Some(c) = colour {
            // a CWindow with only a colour is a flat rectangle; the 1/255-alpha ones are invisible sort anchors
            if c[3] > 0.01 && width.is_some() && height.is_some() {
                self.out.push(solid(
                    self.res.white,
                    rect,
                    [c[0], c[1], c[2]],
                    c[3] * self.alpha,
                ));
            }
        }

        // click targets declared by a CBehaviourTouchInput child, with the click sound of a CBehaviourSound child
        for child in &n.children {
            if child.tag == "CBehaviourTouchInput" {
                let action = child
                    .attr("onclickedglobalstate")
                    .or_else(|| child.attr("ontappedglobalstate"));
                if let Some(action) = action {
                    let sound = n
                        .children
                        .iter()
                        .find(|c| c.tag == "CBehaviourSound")
                        .and_then(|c| c.children.first())
                        .and_then(|i| i.attr("onpressedstatesound"))
                        .map(|s| s.to_string());
                    self.hits.push(Hit {
                        rect,
                        action: action.to_string(),
                        sound,
                        id: n.id().to_string(),
                    });
                }
            }
        }
        let first_child_draw = self.out.len();
        let laid_out = if tag.starts_with("CAutoLayout") {
            self.layout_evenly(n, rect)
        } else {
            Vec::new()
        };
        for (i, child) in n.children.iter().enumerate() {
            if let Some(&(_, pos)) = laid_out.iter().find(|(k, _)| *k == i) {
                self.auto_pos = Some(pos);
            }
            self.node(child, rect, false);
            self.auto_pos = None;
        }
        // CScissorWindow: its subtree is clipped to its own rectangle (the top bar's portrait and kart are 150% tall)
        if tag.starts_with("CScissorWindow") {
            clip_draws(&mut self.out, first_child_draw, rect);
        }
        self.alpha = saved_alpha;
        self.offset = saved_offset;
    }

    /// The window's CBehaviourAnimation outputs under the screen's clock: (attribute, number). Base values are the
    /// numbers of the window's own attributes (alpha 1, a missing size 100, a missing position 0).
    fn animated(&self, n: &Node) -> Vec<(&'static str, f32)> {
        let Some(clock) = self.clock else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for b in n.children.iter().filter(|c| c.tag == "CBehaviourAnimation") {
            for (key, default) in [
                ("width", 100.0),
                ("height", 100.0),
                ("xpos", 0.0),
                ("ypos", 0.0),
                ("alpha", 1.0),
            ] {
                let base = out
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| *v)
                    .unwrap_or_else(|| {
                        get(self.defs, n, key)
                            .map(|v| {
                                v.trim()
                                    .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%')
                                    .parse()
                                    .unwrap_or(default)
                            })
                            .unwrap_or(default)
                    });
                if let Some(v) = uianim::value(b, key, base, clock, self.curves) {
                    out.retain(|(k, _)| *k != key);
                    out.push((key, v));
                }
            }
        }
        out
    }

    /// CAutoLayout::LayoutChildren @003bb978 + UI::LayoutEvenly @007bf4a8: the window children (all of them, or only
    /// the visible ones with `visibleOnly`) are spread evenly along `axis` (Horizontal / Vertical): with c = the FIRST
    /// child's size in % of the layout, gap = max(0, 100 - n*c) / (n + 1), child i is positioned at gap + c/2 +
    /// i*(c + gap) % (its xPos / yPos is overwritten; the declared ones are ignored). Returns (child index, position).
    fn layout_evenly(&self, n: &Node, rect: Rect) -> Vec<(usize, (bool, f32))> {
        let horizontal =
            !get(self.defs, n, "axis").is_some_and(|a| a.eq_ignore_ascii_case("vertical"));
        let visible_only = parse_bool(get(self.defs, n, "visibleonly"), false);
        let windows: Vec<usize> = n
            .children
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                !(c.tag.starts_with("CBehaviour")
                    || c.tag == "CRenderOrder"
                    || c.tag == "Parameter")
            })
            .filter(|(_, c)| {
                !visible_only
                    || !(get(self.defs, c, "visibility").is_some_and(|v| {
                        v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("hidetree")
                    }) || (!c.id().is_empty()
                        && self.texts.contains_key(&format!("@hide:{}", c.id()))))
            })
            .map(|(i, _)| i)
            .collect();
        let Some(&first) = windows.first() else {
            return Vec::new();
        };
        let (key, extent) = if horizontal {
            ("width", rect[2])
        } else {
            ("height", rect[3])
        };
        let size = get(self.defs, &n.children[first], key)
            .map(|v| self.dim(v, extent))
            .unwrap_or(extent);
        let spots = even_positions(windows.len(), size / extent.max(1e-6) * 100.0);
        windows
            .into_iter()
            .zip(spots)
            .map(|(k, pos)| (k, (horizontal, pos)))
            .collect()
    }

    fn panel(&mut self, n: &Node, rect: Rect, c: [f32; 4]) {
        let Some(spec) = get(self.defs, n, "paneltexture") else {
            return;
        };
        let (prefix, base) = spec
            .split_once(':')
            .map(|(a, b)| (format!("{a}:"), b))
            .unwrap_or((String::new(), spec));
        // allowTextureFlipping: a missing piece is its mirror image (R = L flipped horizontally, B = T vertically,
        // TR/BL/BR from TL). Inferred from the attribute name and the atlases, which ship e.g. only
        // `ABK_pill_panel_basic_l/_m` (CPanelWindow itself not decompiled yet: UNVERIFIED).
        let flipping = parse_bool(get(self.defs, n, "allowtextureflipping"), false);
        let own = |suffix: &str| {
            self.res
                .texture(&format!("{prefix}{base}{suffix}.png"))
                .map(|(t, src)| (t, src, false, false))
        };
        let piece = |suffix: &str| {
            own(suffix).or_else(|| {
                if !flipping {
                    return None;
                }
                let (from, hf, vf) = match suffix {
                    "R" => ("L", true, false),
                    "B" => ("T", false, true),
                    "TR" => ("TL", true, false),
                    "BL" => ("TL", false, true),
                    "BR" => ("TL", true, true),
                    _ => return None,
                };
                own(from).map(|(t, src, _, _)| (t, src, hf, vf))
            })
        };
        let tinted = |p: &(Tex, Rect, bool, bool), dst: Rect, tint: [f32; 4]| {
            let mut d = tinted(&p.0, p.1, dst, tint);
            if p.2 {
                d.inst.uv.swap(0, 2);
            }
            if p.3 {
                d.inst.uv.swap(1, 3);
            }
            d
        };
        let tint = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
        let bw = get(self.defs, n, "panel_borderwidth").map(|v| self.dim(v, rect[2]));
        let bh = get(self.defs, n, "panel_borderheight").map(|v| self.dim(v, rect[3]));
        if let (
            Some(tl),
            Some(t),
            Some(tr),
            Some(l),
            Some(m),
            Some(r),
            Some(bl),
            Some(b),
            Some(br),
        ) = (
            piece("TL"),
            piece("T"),
            piece("TR"),
            piece("L"),
            piece("M"),
            piece("R"),
            piece("BL"),
            piece("B"),
            piece("BR"),
        ) {
            let bw = bw.unwrap_or(rect[3] * 0.2).min(rect[2] / 2.0);
            let bh = bh.unwrap_or(bw).min(rect[3] / 2.0);
            let [x, y, w, h] = rect;
            let (ix, iy, iw, ih) = (
                x + bw,
                y + bh,
                (w - 2.0 * bw).max(0.0),
                (h - 2.0 * bh).max(0.0),
            );
            let parts = [
                (&tl, [x, y, bw, bh]),
                (&t, [ix, y, iw, bh]),
                (&tr, [ix + iw, y, bw, bh]),
                (&l, [x, iy, bw, ih]),
                (&m, [ix, iy, iw, ih]),
                (&r, [ix + iw, iy, bw, ih]),
                (&bl, [x, iy + ih, bw, bh]),
                (&b, [ix, iy + ih, iw, bh]),
                (&br, [ix + iw, iy + ih, bw, bh]),
            ];
            for (p, dst) in parts {
                self.out.push(tinted(p, dst, tint));
            }
        } else if let (Some(l), Some(m), Some(r)) = (piece("L"), piece("M"), piece("R")) {
            // horizontal three-slice (the pill buttons): the caps keep their aspect at the full height
            let [x, y, w, h] = rect;
            let cap = |p: &(Tex, Rect, bool, bool)| (h * p.1[2] / p.1[3].max(1.0)).min(w / 2.0);
            let (lw, rw) = (cap(&l), cap(&r));
            self.out.push(tinted(&l, [x, y, lw, h], tint));
            self.out
                .push(tinted(&m, [x + lw, y, (w - lw - rw).max(0.0), h], tint));
            self.out.push(tinted(&r, [x + w - rw, y, rw, h], tint));
        }
    }

    fn text(&mut self, n: &Node, rect: Rect) {
        // CPriceLabel (CPriceLabel::RenderImpl @003dbf20, ConfigureComponent): the type's icon (`types.xml` <Images
        // Medium>) is iconHeightPercent (default 1.0) x the label height, vertically centred; the text keeps the whole
        // label rect. The icon's x is rect.x - (iconOffset + icon), moved by (w - textW) for right-aligned text or by
        // (w - textW)/2 + (iconOffset + icon)/2 for centred text (which itself shifts right by (iconOffset + icon)/2),
        // then by 2*iconOffset + icon + textW when iconRightAligned (bit 0x40) - i.e. just after the text.
        // iconOffset defaults to 5.0 render units (applied here as stage pixels: the device scaling is UNRESOLVED).
        let mut rect = rect;
        let mut price_icon: Option<(Tex, Rect, f32, f32, bool, f32)> = None;
        let mut hide_text = false;
        if n.tag.starts_with("CPriceLabel") {
            if let Some((t, src)) = self
                .texts
                .get(&format!("@icon:{}", n.id()))
                .and_then(|spec| self.res.texture(spec))
            {
                let ih = rect[3]
                    * get(self.defs, n, "iconheightpercent")
                        .and_then(|v| v.parse::<f32>().ok())
                        .unwrap_or(1.0);
                let iw = ih * src[2] / src[3].max(1.0);
                let right = parse_bool(get(self.defs, n, "iconrightaligned"), false);
                let gap = get(self.defs, n, "iconoffset")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(5.0);
                price_icon = Some((t, src, iw, ih, right, gap));
            }
            hide_text = parse_bool(get(self.defs, n, "hidetextforsingleitem"), false)
                && self
                    .texts
                    .get(n.id())
                    .map(|v| v.trim() == "1")
                    .unwrap_or(false);
        }
        let align = get(self.defs, n, "alignment")
            .unwrap_or("left")
            .to_ascii_lowercase();
        let centred = matches!(align.as_str(), "centre" | "center");
        let label = rect;
        let price_icon_draw = |ctx: &mut Self, tw: f32| {
            if let Some((t, src, iw, ih, right, gap)) = &price_icon {
                let mut ix = label[0] - (gap + iw);
                match align.as_str() {
                    "right" => ix += label[2] - tw,
                    "centre" | "center" => ix += (label[2] - tw) * 0.5 + (gap + iw) * 0.5,
                    _ => {}
                }
                if *right {
                    ix += 2.0 * gap + iw + tw;
                }
                let a = ctx.alpha;
                ctx.out.push(tinted(
                    t,
                    *src,
                    [ix, label[1] + (label[3] - ih) / 2.0, *iw, *ih],
                    [a, a, a, a],
                ));
            }
        };
        if hide_text {
            price_icon_draw(self, 0.0);
            return;
        }
        if centred {
            if let Some((_, _, iw, _, _, gap)) = &price_icon {
                rect[0] += (gap + iw) * 0.5;
            }
        }
        let over = self.texts.get(n.id());
        let Some(raw) = over
            .map(|s| s.as_str())
            .or_else(|| get(self.defs, n, "text"))
        else {
            return;
        };
        let localise = over.is_none() && parse_bool(get(self.defs, n, "localise"), true);
        let mut s = if localise {
            self.res.loc.get(raw).to_string()
        } else {
            raw.to_string()
        };
        if parse_bool(get(self.defs, n, "forceuppercase"), true) {
            s = s.to_uppercase();
        }
        let font_id = get(self.defs, n, "fontid")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0)
            .min(self.res.fonts.len() - 1);
        let font = &self.res.fonts[font_id];
        // CTextLabel::CalculateBaseScale @003ed604: glyph scale = fontSize(px) * 0.8 / (GetTextDimensionsf("|") extent
        // + GetMaxAscenderHeight). That denominator is taken as the font's line height here (APPROXIMATION: the exact
        // extent of "|" comes from CXGSFont::GetTextDimensionsf, not decompiled; checked against the map screenshots,
        // cap height ~0.53 x fontSize vs ~0.48-0.55 measured). `em` below is the font's nominal size in pixels.
        let field = get(self.defs, n, "fontsize")
            .map(|v| self.dim(v, rect[3]))
            .unwrap_or(rect[3]);
        let mut em = field * 0.8 * font.size / font.line_height.max(1.0);
        // `texts["@colour:<id>"]`: CTextLabel colour set by game code (difficulty-coloured CC, red energy cost)
        let mut colour = self
            .texts
            .get(&format!("@colour:{}", n.id()))
            .and_then(|v| parse_colour(v))
            .or_else(|| get(self.defs, n, "textcolour").and_then(parse_colour))
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        colour[3] *= self.alpha;
        let wrap = get(self.defs, n, "wrapmode")
            .map(|v| v.eq_ignore_ascii_case("wrap"))
            .unwrap_or(false);
        // lines: wrapped at the window width when asked, otherwise one line shrunk to fit
        let mut lines: Vec<String> = Vec::new();
        if wrap {
            let mut line = String::new();
            for word in s.split_whitespace() {
                let trial = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{line} {word}")
                };
                if font.width(&trial, em) > rect[2] && !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    line = word.to_string();
                } else {
                    line = trial;
                }
            }
            lines.push(line);
        } else {
            let width = font.width(&s, em);
            if width > rect[2] && width > 0.0 {
                em *= rect[2] / width;
            }
            lines.push(s);
        }
        let line_h = font.line_height / font.size * em;
        let total = line_h * lines.len() as f32;
        let mut y = rect[1] + (rect[3] - total) / 2.0;
        let mut text_w: f32 = 0.0;
        for line in lines {
            let w = font.width(&line, em);
            text_w = text_w.max(w);
            let x = match align.as_str() {
                "centre" | "center" => rect[0] + (rect[2] - w) / 2.0,
                "right" => rect[0] + rect[2] - w,
                _ => rect[0],
            };
            font.draw(&line, x, y, em, colour, self.out);
            y += line_h;
        }
        price_icon_draw(self, text_w);
    }
}

impl UiSystem {
    /// True when `name` resolves to a loaded atlas sprite or file texture.
    pub fn has_sprite(&self, name: &str) -> bool {
        self.res.texture(name).is_some()
    }

    /// Flat solid-colour quad using the UI renderer's white pixel.
    pub fn solid(&self, rect: Rect, rgb: [f32; 3], alpha: f32) -> Draw {
        solid(self.res.white, rect, rgb, alpha)
    }

    /// One atlas sprite (`UIMapScreen/ABK_Map_Race.png`) stretched into `rect`.
    pub fn sprite(&self, name: &str, rect: Rect, alpha: f32) -> Option<Draw> {
        let (t, src) = self.res.texture(name)?;
        Some(tinted(&t, src, rect, [alpha, alpha, alpha, alpha]))
    }

    /// One atlas sprite stretched into `rect` with straight-alpha RGBA colour modulation.
    /// Passing `[0.0, 0.0, 0.0, 0.94]` renders an exact opaque black silhouette.
    pub fn sprite_tint(&self, name: &str, rect: Rect, rgba: [f32; 4]) -> Option<Draw> {
        let (t, src) = self.res.texture(name)?;
        let a = rgba[3];
        Some(tinted(&t, src, rect, [rgba[0] * a, rgba[1] * a, rgba[2] * a, a]))
    }

    /// One atlas sprite fitted into `rect` while preserving its aspect ratio (centred).
    pub fn sprite_fit(&self, name: &str, rect: Rect, alpha: f32) -> Option<Draw> {
        self.sprite_fit_tint(name, rect, [1.0, 1.0, 1.0, alpha])
    }

    /// Aspect-fitted atlas sprite with straight-alpha RGBA tint (e.g. `[0, 0, 0, 0.94]` for silhouettes).
    pub fn sprite_fit_tint(&self, name: &str, rect: Rect, rgba: [f32; 4]) -> Option<Draw> {
        let (t, src) = self.res.texture(name)?;
        let aspect = src[2] / src[3].max(1.0);
        let box_aspect = rect[2] / rect[3].max(1.0);
        let (w, h) = if aspect > box_aspect {
            (rect[2], rect[2] / aspect)
        } else {
            (rect[3] * aspect, rect[3])
        };
        let dst = [
            rect[0] + (rect[2] - w) * 0.5,
            rect[1] + (rect[3] - h) * 0.5,
            w,
            h,
        ];
        let a = rgba[3];
        Some(tinted(&t, src, dst, [rgba[0] * a, rgba[1] * a, rgba[2] * a, a]))
    }

    /// Authentic 3-slice Rovio metallic pill button (`"green"`, `"orange"`, `"purple"`, `"blue"`, `"gold"`).
    pub fn pill_button(&self, style: &str, rect: Rect, alpha: f32, out: &mut Vec<Draw>) -> bool {
        let (l, m, r) = match style {
            "green" => (
                "UIShared/ABK_button_pill_green_L.png",
                "UIShared/ABK_button_pill_green_M.png",
                "UIShared/ABK_button_pill_green_R.png",
            ),
            "orange" => (
                "UIShared/ABK_button_pill_orange_L.png",
                "UIShared/ABK_button_pill_orange_M.png",
                "UIShared/ABK_button_pill_orange_R.png",
            ),
            "purple" => (
                "UIShared/ABK_button_pill_purple_L.png",
                "UIShared/ABK_button_pill_purple_M.png",
                "UIShared/ABK_button_pill_purple_R.png",
            ),
            "gold" => (
                "UIKartSelect/ABK_button_pill_gold_L.png",
                "UIKartSelect/ABK_button_pill_gold_M.png",
                "UIKartSelect/ABK_button_pill_gold_R.png",
            ),
            _ => (
                "UIShared/ABK_button_pill_blue_L.png",
                "UIShared/ABK_button_pill_blue_M.png",
                "UIShared/ABK_button_pill_blue_R.png",
            ),
        };
        let (Some((tl, sl)), Some((tm, sm)), Some((tr, sr))) = (
            self.res.texture(l),
            self.res.texture(m),
            self.res.texture(r),
        ) else {
            return false;
        };
        let h = rect[3].max(1.0);
        let cap_l = (sl[2] / sl[3].max(1.0) * h).min(rect[2] * 0.48);
        let cap_r = (sr[2] / sr[3].max(1.0) * h).min(rect[2] * 0.48);
        let mid_w = (rect[2] - cap_l - cap_r).max(0.0);
        let t = [alpha, alpha, alpha, alpha];
        out.push(tinted(&tl, sl, [rect[0], rect[1], cap_l, h], t));
        if mid_w > 0.5 {
            out.push(tinted(&tm, sm, [rect[0] + cap_l - 0.5, rect[1], mid_w + 1.0, h], t));
        }
        out.push(tinted(&tr, sr, [rect[0] + rect[2] - cap_r, rect[1], cap_r, h], t));
        true
    }

    /// Subtle glowing pill halo (for pulsing primary actions like UPGRADE / GO!).
    pub fn pill_glow(&self, rect: Rect, alpha: f32, out: &mut Vec<Draw>) {
        if alpha <= 0.01 {
            return;
        }
        let (Some((tl, sl)), Some((tm, sm)), Some((tr, sr))) = (
            self.res.texture("UIShared/ABK_pillglowL.png"),
            self.res.texture("UIShared/ABK_pillglowM.png"),
            self.res.texture("UIShared/ABK_pillglowR.png"),
        ) else {
            return;
        };
        let h = rect[3].max(1.0);
        let cap_l = (sl[2] / sl[3].max(1.0) * h).min(rect[2] * 0.48);
        let cap_r = (sr[2] / sr[3].max(1.0) * h).min(rect[2] * 0.48);
        let mid_w = (rect[2] - cap_l - cap_r).max(0.0);
        let t = [alpha, alpha, alpha, alpha];
        out.push(tinted(&tl, sl, [rect[0], rect[1], cap_l, h], t));
        if mid_w > 0.5 {
            out.push(tinted(&tm, sm, [rect[0] + cap_l - 0.5, rect[1], mid_w + 1.0, h], t));
        }
        out.push(tinted(&tr, sr, [rect[0] + rect[2] - cap_r, rect[1], cap_r, h], t));
    }

    /// Draw a runtime label with crisp dark drop shadow (matches Angry Birds Go!'s bold arcade typography).
    pub fn label_shadow(
        &self,
        text: &str,
        rect: Rect,
        size: f32,
        colour: [f32; 4],
        out: &mut Vec<Draw>,
    ) {
        let off = (size * 0.10).clamp(1.5, 4.0);
        self.label(
            text,
            [rect[0] + off, rect[1] + off, rect[2], rect[3]],
            size,
            [0.04, 0.08, 0.14, 0.72 * colour[3]],
            out,
        );
        self.label(text, rect, size, colour, out);
    }

    /// Like `sprite`, from the greyscale copy of its atlas (only the `GREY_ATLASES`), tinted by `shade`.
    pub fn sprite_grey(&self, name: &str, rect: Rect, shade: f32) -> Option<Draw> {
        let key = name
            .split_once(':')
            .map(|(_, n)| n)
            .unwrap_or(name)
            .to_ascii_lowercase();
        let &(index, src) = self.res.sprites.get(&key)?;
        let t = self.res.grey_tex.get(&index)?;
        Some(tinted(
            &Tex {
                id: t.id,
                w: t.w,
                h: t.h,
            },
            src,
            rect,
            [shade, shade, shade, 1.0],
        ))
    }

    /// Draw a runtime label for code-created UI entries (shop cards cloned by the original game code at runtime).
    pub fn label(&self, text: &str, rect: Rect, size: f32, colour: [f32; 4], out: &mut Vec<Draw>) {
        let Some(font) = self.res.fonts.first() else {
            return;
        };
        let mut em = size;
        let width = font.width(text, em);
        if width > rect[2] && width > 0.0 {
            em *= rect[2] / width;
        }
        let width = font.width(text, em);
        let line_h = font.line_height / font.size * em;
        font.draw(
            text,
            rect[0] + (rect[2] - width) * 0.5,
            rect[1] + (rect[3] - line_h) * 0.5,
            em,
            colour,
            out,
        );
    }

    pub fn string(&self, key: &str) -> String {
        self.res.loc.get(key).to_string()
    }

    /// The height of one `pt` on the stage.
    pub fn unit(&self) -> f32 {
        STAGE_H / 100.0
    }
}

#[cfg(test)]
mod scissor_tests {
    use super::*;
    use crate::gfx::{Instance, TextureId};

    #[test]
    fn clip_moves_uv_with_the_rect_and_drops_outside_quads() {
        let quad = |rect: Rect, uv: [f32; 4]| Draw {
            tex: TextureId(0),
            inst: Instance {
                rect,
                uv,
                tint: [1.0; 4],
            },
        };
        let mut out = vec![
            quad([0.0, 0.0, 100.0, 100.0], [0.0, 0.0, 1.0, 1.0]),
            quad([0.0, 0.0, 100.0, 100.0], [1.0, 0.0, 0.0, 1.0]),
            quad([500.0, 0.0, 10.0, 10.0], [0.0; 4]),
        ];
        clip_draws(&mut out, 0, [25.0, 50.0, 100.0, 100.0]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].inst.rect, [25.0, 50.0, 75.0, 50.0]);
        assert_eq!(out[0].inst.uv, [0.25, 0.5, 1.0, 1.0]);
        // horizontally flipped uv: the left cut removes the right end of the texture
        assert_eq!(out[1].inst.uv, [0.75, 0.5, 0.0, 1.0]);
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    fn xml(text: &str) -> Node {
        convert(roxmltree::Document::parse(text).unwrap().root_element())
    }

    #[test]
    fn include_attributes_and_children_go_onto_the_block_window() {
        // CXMLParser::Traverse: the Include's attributes override the block window's, its children come first
        let block =
            xml(r#"<B><CWindow_OK xPos="50%" texture="a.png"><CWindow_Own/></CWindow_OK></B>"#);
        let mut defs = Defs {
            styles: HashMap::new(),
            blocks: HashMap::new(),
        };
        defs.blocks.insert(
            "round".into(),
            Block {
                params: vec!["x".into()],
                children: block.children,
            },
        );
        let screen = xml(
            r#"<S><Include block="Round" xPos="10%"><Parameter id="X" value="1"/><CWindow_Icon/></Include></S>"#,
        );
        let mut out = Vec::new();
        defs.expand(&screen, &HashMap::new(), &mut out, 0);
        let ok = &out[0].children[0];
        assert_eq!(ok.tag, "CWindow_OK");
        assert_eq!(ok.attr("xpos"), Some("10%"));
        assert_eq!(ok.attr("texture"), Some("a.png"));
        let tags: Vec<&str> = ok.children.iter().map(|c| c.tag.as_str()).collect();
        assert_eq!(tags, ["CWindow_Icon", "CWindow_Own"]);
    }

    #[test]
    fn layout_evenly_spreads_children_with_equal_gaps() {
        // six 16pt buttons in a 99pt row (the settings screen): c = 16.16%, gap = 0.4545%
        let c = 16.0 / 99.0 * 100.0;
        let p = even_positions(6, c);
        let gap = (100.0 - 6.0 * c) / 7.0;
        assert!((p[0] - (gap + c / 2.0)).abs() < 1e-4);
        assert!((p[5] - (100.0 - gap - c / 2.0)).abs() < 1e-3);
        // children wider than the layout: no negative gap, they just abut from 0
        let q = even_positions(3, 50.0);
        assert_eq!(q, vec![25.0, 75.0, 125.0]);
    }
}
