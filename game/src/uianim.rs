//! Window animation of the 2.9.x UI: `CBehaviourAnimation` states driven by the curves in `uicurves.xml`
//! (`UI::CCurves`). This is how the original plays screen transitions: `GameUI::CScreenContainer::AddScreen @003d06d0`
//! sends the state "transition-in" to a new screen, `PopScreen @003d0fc8` / `DeleteChildren @003d1434` send
//! "transition-out", and every `CBehaviourAnimation` in the screen's tree with a state of that name starts it.
//!
//! Decompiled (libABK 2.9.2, `data/decomp/anim/`):
//! - `CBehaviourAnimation::InitialiseChannel @007e3654`: a `<Channel>` has `name` (width / height / xPos / yPos /
//!   alpha / rotate), `value`, optional `startValue` (else the window's value when the channel starts), `motion`
//!   (NearestSample 0, Linear 1, Quadratic 2, Cubic 3, CatmullRom 4, anything else / absent = 5: the named curve),
//!   `duration` (default 1), `durationMult` (default 1), `delay` (0), `loop`, `curve`. With a curve the duration is the
//!   curve's total length times `durationMult` (the `duration` attribute is then ignored).
//! - `CBehaviourAnimationState::Update @007e3fa8` / `CBehaviourAnimation::UpdateCurves @007e292c`: before `delay` a
//!   channel writes nothing; then u = (t - delay) / duration and the output is start + (value - start) * f(u), f = the
//!   curve evaluated at u * curve length (motion 5), u (Linear), (1 - cos(pi u)) / 2 (2, 3, 4), or the step at 0.5.
//!   A looping channel uses t mod (delay + duration) and keeps the state running; otherwise the state stops once every
//!   channel is past delay + duration, and a finished "transition-out" lets the container delete the screen.
//! - `UI::CUICurve<float>::Evaluate @007cd3d8` + `DetermineSegmentFromTime @007cd324`: the segment holding t (a time
//!   on a boundary belongs to the earlier one, past the end = the last segment's end), u clamped to [0, 1], result =
//!   offset + scale * segment(u). Segment types (`CCurves::PopulateCurveEntry @007bb220`, compared with strcasecmp):
//!   NearestNeighbour, Linear, Cosine (start + (1 - cos(pi u)) / 2 * (end - start)), Bezier (quadratic through
//!   `mid-control`), CubicBezier; Cubic and CatmullRom are not used by any 1D curve in 2.9.2 and are not implemented.
//!
//! UNRESOLVED: the original stops advancing a state while its window is hidden (`CWindow::RecurseIsHidden`); here the
//! clock runs regardless. `rotate` is not drawn by the port (only the map's hidden starburst uses it on a transition).
use crate::uix::Node;
use std::collections::HashMap;
use std::path::Path;

/// The states a screen has received, in order, with the time each was sent; and the current time.
#[derive(Clone, Copy)]
pub struct Clock<'a> {
    pub states: &'a [(String, f32)],
    pub now: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Step,
    Linear,
    Cosine,
    Bezier,
    CubicBezier,
}

#[derive(Clone, Debug)]
struct Segment {
    kind: Kind,
    start: f32,
    end: f32,
    c1: f32,
    c2: f32,
    dur: f32,
}

#[derive(Clone, Debug)]
pub struct Curve {
    scale: f32,
    offset: f32,
    segs: Vec<Segment>,
    /// sum of the segment durations (CUICurve::Attach)
    pub total: f32,
}

impl Curve {
    /// CUICurve<float>::Evaluate at time `t` (seconds along the curve).
    pub fn eval(&self, t: f32) -> f32 {
        let Some(last) = self.segs.last() else {
            return self.offset;
        };
        let mut t = t;
        let mut seg = None;
        for s in &self.segs {
            if s.dur < t {
                t -= s.dur;
            } else {
                seg = Some(s);
                break;
            }
        }
        let s = match seg {
            Some(s) => s,
            None => {
                t = last.dur;
                last
            }
        };
        // a zero-length segment divides by zero in the original; it is only ever reached at its end
        let u = if s.dur > 0.0 { t / s.dur } else { 1.0 }.clamp(0.0, 1.0);
        let v = match s.kind {
            Kind::Step => {
                if u <= 0.5 {
                    s.start
                } else {
                    s.end
                }
            }
            Kind::Linear => (1.0 - u) * s.start + u * s.end,
            Kind::Cosine => {
                s.start + (1.0 - (u * std::f32::consts::PI).cos()) * 0.5 * (s.end - s.start)
            }
            Kind::Bezier => {
                let r = 1.0 - u;
                r * r * s.start + 2.0 * u * r * s.c1 + u * u * s.end
            }
            Kind::CubicBezier => {
                let r = 1.0 - u;
                r * r * r * s.start
                    + 3.0 * u * r * r * s.c1
                    + 3.0 * u * u * r * s.c2
                    + u * u * u * s.end
            }
        };
        self.offset + self.scale * v
    }
}

/// `uicurves.xml`: the 1D curves by lower-case name (2D curves, written as "x,y" pairs, are left out: a channel naming
/// one writes nothing).
#[derive(Default)]
pub struct Curves(HashMap<String, Curve>);

fn attr<'a>(n: roxmltree::Node<'a, 'a>, key: &str) -> Option<&'a str> {
    n.attributes()
        .find(|a| a.name().eq_ignore_ascii_case(key))
        .map(|a| a.value())
}

impl Curves {
    pub fn load(path: &Path) -> Curves {
        std::fs::read_to_string(path)
            .map(|t| Curves::parse(&t))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Curves {
        let mut out = HashMap::new();
        let Ok(doc) = roxmltree::Document::parse(text) else {
            return Curves(out);
        };
        let num = |n: roxmltree::Node, k: &str, d: f32| -> Option<f32> {
            match attr(n, k) {
                None => Some(d),
                Some(v) => v.trim().trim_end_matches('f').parse().ok(),
            }
        };
        'curve: for c in doc.root_element().children().filter(|c| c.is_element()) {
            let Some(name) = attr(c, "name") else {
                continue;
            };
            let mut curve = Curve {
                scale: num(c, "scale", 1.0).unwrap_or(1.0),
                offset: num(c, "offset", 0.0).unwrap_or(0.0),
                segs: Vec::new(),
                total: 0.0,
            };
            for s in c.children().filter(|s| s.is_element()) {
                let ty = attr(s, "type").unwrap_or("");
                let kind = match ty.to_ascii_lowercase().as_str() {
                    "nearestneighbour" => Kind::Step,
                    "linear" => Kind::Linear,
                    "cosine" => Kind::Cosine,
                    "bezier" => Kind::Bezier,
                    "cubicbezier" => Kind::CubicBezier,
                    _ => continue 'curve,
                };
                let (c1k, c2k) = match kind {
                    Kind::Bezier => ("mid-control", "mid-control"),
                    _ => ("startControl", "endControl"),
                };
                let (Some(start), Some(end), Some(dur), Some(c1), Some(c2)) = (
                    num(s, "start", 0.0),
                    num(s, "end", 0.0),
                    num(s, "duration", 0.0),
                    num(s, c1k, 0.0),
                    num(s, c2k, 0.0),
                ) else {
                    continue 'curve; // "x,y": a 2D curve
                };
                curve.total += dur;
                curve.segs.push(Segment {
                    kind,
                    start,
                    end,
                    c1,
                    c2,
                    dur,
                });
            }
            out.insert(name.to_ascii_lowercase(), curve);
        }
        Curves(out)
    }

    pub fn get(&self, name: &str) -> Option<&Curve> {
        self.0.get(&name.to_ascii_lowercase())
    }
}

fn node_attr<'n>(n: &'n Node, key: &str) -> Option<&'n str> {
    n.attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn node_num(n: &Node, key: &str) -> Option<f32> {
    node_attr(n, key).and_then(|v| v.trim().trim_end_matches('f').parse().ok())
}

/// One `<Channel>`, resolved against the curves.
struct Channel<'n> {
    start: Option<f32>,
    value: f32,
    motion: u8,
    duration: f32,
    delay: f32,
    looped: bool,
    curve: Option<&'n Curve>,
}

fn channel<'c>(ch: &Node, curves: &'c Curves) -> Channel<'c> {
    let motion = match node_attr(ch, "motion").map(|m| m.to_ascii_lowercase()) {
        None => 5,
        Some(m) => match m.as_str() {
            "nearestsample" => 0,
            "linear" => 1,
            "quadratic" => 2,
            "cubic" => 3,
            "catmullrom" => 4,
            _ => 5,
        },
    };
    let mult = node_num(ch, "durationmult").unwrap_or(1.0);
    let curve = if motion == 5 {
        node_attr(ch, "curve").and_then(|c| curves.get(c))
    } else {
        None
    };
    let duration = match curve {
        Some(c) => c.total * mult,
        None => node_num(ch, "duration").unwrap_or(1.0) * mult,
    };
    Channel {
        start: node_num(ch, "startvalue"),
        value: node_num(ch, "value").unwrap_or(0.0),
        motion,
        duration,
        delay: node_num(ch, "delay").unwrap_or(0.0),
        looped: node_attr(ch, "loop").is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1"),
        curve,
    }
}

impl Channel<'_> {
    /// The channel's output `t` seconds after its state was activated, or None before its delay (it writes nothing).
    fn at(&self, t: f32, current: f32) -> Option<f32> {
        let span = self.delay + self.duration;
        let t = if self.looped && span > 0.0 && t >= span {
            t % span
        } else {
            t
        };
        if t < self.delay {
            return None;
        }
        let start = self.start.unwrap_or(current);
        let u = if self.duration != 0.0 {
            (t - self.delay) / self.duration
        } else {
            1.0
        };
        let f = match self.motion {
            0 => {
                if u > 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            // the original evaluates past u = 1 on the frame the state ends; the overshoot of one frame is left out
            1 => u.min(1.0),
            2..=4 => 0.5 - (u.min(1.0) * std::f32::consts::PI).cos() * 0.5,
            _ => {
                let c = self.curve?;
                c.eval(u * c.total)
            }
        };
        Some(start + (self.value - start) * f)
    }

    fn end(&self) -> f32 {
        if self.looped {
            f32::INFINITY
        } else {
            self.delay + self.duration
        }
    }
}

fn states_of<'n>(behaviour: &'n Node, name: &str) -> Option<&'n Node> {
    behaviour
        .children
        .iter()
        .find(|s| node_attr(s, "name").is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

fn channels<'n>(state: &'n Node) -> impl Iterator<Item = &'n Node> {
    state
        .children
        .iter()
        .filter(|c| c.tag.eq_ignore_ascii_case("Channel"))
}

/// The animated value of `target` (width / height / xpos / ypos / alpha) of the window owning `behaviour`, given its
/// layout value `base`: each state the window's behaviour knows, in the order they were sent, continues from the value
/// the previous one had left (a state the behaviour does not have is ignored: ActivateState finds nothing). None when
/// no applicable state animates the target.
pub fn value(behaviour: &Node, target: &str, base: f32, clock: Clock, curves: &Curves) -> Option<f32> {
    let applicable: Vec<(&Node, f32)> = clock
        .states
        .iter()
        .filter_map(|(name, at)| states_of(behaviour, name).map(|s| (s, *at)))
        .collect();
    let mut current = base;
    let mut touched = false;
    for (i, (state, at)) in applicable.iter().enumerate() {
        // a state stops updating when the next one is activated
        let until = applicable.get(i + 1).map(|n| n.1).unwrap_or(clock.now);
        let t = (until - at).max(0.0);
        // APPROXIMATION: several channels on one target without a startValue all start from the value at activation
        let at_start = current;
        for ch in channels(state) {
            if !node_attr(ch, "name").is_some_and(|n| n.eq_ignore_ascii_case(target)) {
                continue;
            }
            touched = true;
            if let Some(v) = channel(ch, curves).at(t, at_start) {
                current = v;
            }
        }
    }
    touched.then_some(current)
}

/// Seconds until the behaviour's current state stops (0 when it has, or when no state it knows was sent): what
/// `CScreenContainer::Process @003d1944` waits for on a closing screen's root window.
pub fn remaining(behaviour: &Node, clock: Clock, curves: &Curves) -> f32 {
    let Some((state, at)) = clock
        .states
        .iter()
        .rev()
        .find_map(|(name, at)| states_of(behaviour, name).map(|s| (s, *at)))
    else {
        return 0.0;
    };
    let end = channels(state)
        .map(|c| channel(c, curves).end())
        .fold(0.0f32, f32::max);
    (at + end - clock.now).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURVES: &str = r#"<Curves>
        <Curve name="DropDownAnim"><Segment type="Cosine" start="0.0" end="1.12" duration="0.35"/><Segment type="Cosine" start="1.12" end="0.95" duration="0.25"/><Segment type="Cosine" start="0.95" end="1.03" duration="0.15"/><Segment type="Cosine" start="1.03" end="1.00" duration="0.15"/></Curve>
        <Curve name="ShopTransitionOut"><Segment type="Bezier" start="0.0" end="1.0" mid-control="0.85" duration="0.5"/></Curve>
        <Curve name="QuickCloseTransition"><Segment type="bezier" start="0.0" end="1" mid-control="0.3" duration="0.1"/></Curve>
        <Curve name="Circle"><Segment type="CubicBezier" start="1.0,0.0" startControl="1.0,-0.55" endControl="0.55,-1.0" end="0.0,-1.0" duration="0.25"/></Curve>
    </Curves>"#;

    fn node(tag: &str, attrs: &[(&str, &str)], children: Vec<Node>) -> Node {
        Node {
            tag: tag.into(),
            attrs: attrs
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
                .collect(),
            children,
        }
    }

    #[test]
    fn curves_follow_the_segment_formulas() {
        let c = Curves::parse(CURVES);
        let drop = c.get("dropdownanim").unwrap();
        assert!((drop.total - 0.9).abs() < 1e-6);
        assert_eq!(drop.eval(0.0), 0.0);
        // cosine half way through the first segment
        assert!((drop.eval(0.175) - 0.56).abs() < 1e-5);
        // a boundary belongs to the earlier segment; past the end = the last end
        assert!((drop.eval(0.35) - 1.12).abs() < 1e-6);
        assert!((drop.eval(5.0) - 1.0).abs() < 1e-6);
        // quadratic Bezier: 2u(1-u)*0.85 + u^2 at u = 0.2
        let out = c.get("ShopTransitionOut").unwrap();
        assert!((out.eval(0.1) - 0.312).abs() < 1e-5);
        // lower-case type names parse (strcasecmp); 2D curves are left out
        assert!(c.get("QuickCloseTransition").is_some());
        assert!(c.get("Circle").is_none());
    }

    #[test]
    fn popup_slides_in_and_the_out_state_continues_from_where_it_is() {
        let curves = Curves::parse(CURVES);
        // PopupTransitions (uiblocks.xml)
        let beh = node(
            "CBehaviourAnimation",
            &[],
            vec![
                node(
                    "State",
                    &[("name", "transition-in")],
                    vec![node(
                        "Channel",
                        &[("name", "yPos"), ("startValue", "100"), ("value", "50"), ("curve", "DropDownAnim")],
                        vec![],
                    )],
                ),
                node(
                    "State",
                    &[("name", "transition-out")],
                    vec![node(
                        "Channel",
                        &[("name", "yPos"), ("value", "150"), ("curve", "ShopTransitionOut")],
                        vec![],
                    )],
                ),
            ],
        );
        let sent_in = vec![("transition-in".to_string(), 0.0)];
        let at = |now: f32, states: &[(String, f32)]| {
            value(&beh, "ypos", 50.0, Clock { states, now }, &curves).unwrap()
        };
        assert_eq!(at(0.0, &sent_in), 100.0);
        // overshoot to 100 - 50 * 1.12 = 44 at the end of the first segment, settles on 50
        assert!((at(0.35, &sent_in) - 44.0).abs() < 1e-4);
        assert!((at(2.0, &sent_in) - 50.0).abs() < 1e-4);
        assert!((remaining(&beh, Clock { states: &sent_in, now: 0.5 }, &curves) - 0.4).abs() < 1e-5);
        // transition-out at 2 s starts from 50 (no startValue): 50 + 100 * 0.312 a tenth of a second later
        let both = vec![
            ("transition-in".to_string(), 0.0),
            ("transition-out".to_string(), 2.0),
        ];
        assert!((at(2.1, &both) - 81.2).abs() < 1e-3);
        // and from wherever the slide-in was when it is interrupted
        let early = vec![
            ("transition-in".to_string(), 0.0),
            ("transition-out".to_string(), 0.35),
        ];
        assert!((at(0.35, &early) - 44.0).abs() < 1e-3);
        // a state the behaviour does not have changes nothing
        let other = vec![("transition-in".to_string(), 0.0), ("Selected".to_string(), 1.0)];
        assert!((at(2.0, &other) - 50.0).abs() < 1e-4);
    }

    #[test]
    fn delayed_and_looping_channels() {
        let curves = Curves::parse(CURVES);
        let beh = node(
            "CBehaviourAnimation",
            &[],
            vec![node(
                "State",
                &[("name", "transition-in")],
                vec![
                    node(
                        "Channel",
                        &[("name", "alpha"), ("startValue", "0"), ("value", "1"), ("motion", "Linear"), ("duration", "2"), ("delay", "1")],
                        vec![],
                    ),
                    node(
                        "Channel",
                        &[("name", "xPos"), ("startValue", "0"), ("value", "10"), ("motion", "linear"), ("duration", "4"), ("loop", "true")],
                        vec![],
                    ),
                ],
            )],
        );
        let s = vec![("transition-in".to_string(), 0.0)];
        let v = |t: &str, now: f32| value(&beh, t, 0.7, Clock { states: &s, now }, &curves).unwrap();
        // before the delay the window keeps its own value
        assert_eq!(v("alpha", 0.5), 0.7);
        assert!((v("alpha", 2.0) - 0.5).abs() < 1e-6);
        assert!((v("xpos", 5.0) - 2.5).abs() < 1e-6);
        assert!(remaining(&beh, Clock { states: &s, now: 100.0 }, &curves).is_infinite());
    }
}
