//! NOT original. Local debug / automation server used by the test benches and the MCP bridge (`tools/abg_mcp.py`).
//!
//! Protocol: TCP on 127.0.0.1:<port> (`--debug-port N`), one text command per line, exactly one JSON line back per
//! command. Commands run on the game's main thread between frames (see `App::poll_debug` in main.rs); a `bench` reply
//! arrives only when the scenario has finished, so clients should allow minutes for it.
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Receiver, Sender};

pub struct Request {
    pub line: String,
    pub reply: Sender<String>,
}

/// Binds the port and serves every connection on its own thread; requests are handed to the main loop through the
/// returned receiver.
pub fn start(port: u16) -> Result<Receiver<Request>, String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("debug server on port {port}: {e}"))?;
    let (tx, rx) = channel::<Request>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let Ok(read) = stream.try_clone() else { return };
                let mut out = stream;
                for line in BufReader::new(read).lines().map_while(Result::ok) {
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    let (rtx, rrx) = channel();
                    if tx.send(Request { line, reply: rtx }).is_err() {
                        return;
                    }
                    let Ok(reply) = rrx.recv() else { return };
                    if writeln!(out, "{reply}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    eprintln!("debug server listening on 127.0.0.1:{port}");
    Ok(rx)
}

/// JSON string literal (quotes included).
pub fn js(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

pub fn ok(fields: &str) -> String {
    if fields.is_empty() {
        "{\"ok\":true}".to_string()
    } else {
        format!("{{\"ok\":true,{fields}}}")
    }
}

pub fn err(msg: &str) -> String {
    format!("{{\"ok\":false,\"error\":{}}}", js(msg))
}

/// Per-frame timings since the last reset: wall time between presented frames, CPU time of the simulation step and
/// CPU time of building + submitting + presenting the frame.
/// Page faults (soft + hard) of this process so far; a spike frame with thousands of them was stalled on memory, not code.
#[cfg(windows)]
pub fn page_faults() -> u32 {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        rest: [usize; 8],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(
            process: isize,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    let mut c = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        page_fault_count: 0,
        rest: [0; 8],
    };
    // SAFETY: plain Win32 call writing into a correctly sized PROCESS_MEMORY_COUNTERS
    unsafe {
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) == 0 {
            return 0;
        }
    }
    c.page_fault_count
}

#[cfg(not(windows))]
pub fn page_faults() -> u32 {
    0
}

/// Frame phases timed by `App` (main.rs), in frame order.
pub const PHASES: [&str; 9] = [
    "sim", "audio", "debug", "draws", "acquire", "world", "render3d", "sprites", "present",
];
/// Frames at least this long are logged with their phase breakdown (a normal frame here is ~1.5 ms).
pub const SPIKE_MS: f32 = 12.0;
const MAX_SPIKES: usize = 64;

#[derive(Default)]
pub struct FrameStats {
    frame_ms: Vec<f32>,
    update_ms: Vec<f32>,
    render_ms: Vec<f32>,
    spikes: Vec<String>,
    spike_count: usize,
    /// Page faults per frame (to compare a spike's count against the usual).
    faults: Vec<u32>,
}

impl FrameStats {
    pub fn reset(&mut self) {
        self.frame_ms.clear();
        self.update_ms.clear();
        self.render_ms.clear();
        self.spikes.clear();
        self.spike_count = 0;
        self.faults.clear();
    }

    /// Logs one long frame: wall time, the time of every phase and what the game was doing.
    pub fn push_spike(
        &mut self,
        t: f32,
        frame_ms: f32,
        phases: &[f32],
        faults: u32,
        context: &str,
    ) {
        self.spike_count += 1;
        if self.spikes.len() >= MAX_SPIKES {
            return;
        }
        let accounted: f32 = phases.iter().sum();
        let parts: Vec<String> = PHASES
            .iter()
            .zip(phases)
            .map(|(n, v)| format!("{}:{v:.2}", js(n)))
            .collect();
        self.spikes.push(format!(
            "{{\"t\":{t:.2},\"frame_ms\":{frame_ms:.2},\"page_faults\":{faults},\"unaccounted_ms\":{:.2},{},\"context\":{}}}",
            frame_ms - accounted,
            parts.join(","),
            js(context)
        ));
    }

    /// JSON object body (without braces) with the logged long frames.
    pub fn spike_fields(&self) -> String {
        let mut f = self.faults.clone();
        f.sort_unstable();
        let p = |q: f32| {
            if f.is_empty() {
                0
            } else {
                f[((f.len() - 1) as f32 * q) as usize]
            }
        };
        format!(
            "\"page_faults_per_frame\":{{\"p50\":{},\"p99\":{},\"max\":{}}},\"spike_count\":{},\"spikes\":[{}]",
            p(0.5),
            p(0.99),
            f.last().copied().unwrap_or(0),
            self.spike_count,
            self.spikes.join(",")
        )
    }

    pub fn push(&mut self, frame_ms: f32, update_ms: f32, render_ms: f32) {
        // ~30 minutes at 1000 fps before trimming
        if self.frame_ms.len() >= 2_000_000 {
            self.reset();
        }
        self.frame_ms.push(frame_ms);
        self.update_ms.push(update_ms);
        self.render_ms.push(render_ms);
    }

    pub fn push_faults(&mut self, faults: u32) {
        self.faults.push(faults);
    }

    pub fn count(&self) -> usize {
        self.frame_ms.len()
    }

    fn pct(sorted: &[f32], p: f32) -> f32 {
        if sorted.is_empty() {
            return 0.0;
        }
        let i = ((sorted.len() - 1) as f32 * p).round() as usize;
        sorted[i.min(sorted.len() - 1)]
    }

    fn mean(v: &[f32]) -> f32 {
        if v.is_empty() {
            0.0
        } else {
            v.iter().sum::<f32>() / v.len() as f32
        }
    }

    /// JSON object body (without braces) with the summary.
    pub fn summary_fields(&self) -> String {
        let mut f = self.frame_ms.clone();
        f.sort_by(|a, b| a.total_cmp(b));
        let mut u = self.update_ms.clone();
        u.sort_by(|a, b| a.total_cmp(b));
        let mut r = self.render_ms.clone();
        r.sort_by(|a, b| a.total_cmp(b));
        let total: f32 = f.iter().sum();
        let avg_fps = if total > 0.0 {
            1000.0 * f.len() as f32 / total
        } else {
            0.0
        };
        let p99 = Self::pct(&f, 0.99);
        format!(
            "\"frames\":{},\"seconds\":{:.2},\"avg_fps\":{:.1},\"low1_fps\":{:.1},\"frame_ms\":{{\"p50\":{:.2},\"p95\":{:.2},\"p99\":{:.2},\"max\":{:.2}}},\"update_ms\":{{\"avg\":{:.3},\"p99\":{:.3},\"max\":{:.3}}},\"render_ms\":{{\"avg\":{:.3},\"p99\":{:.3},\"max\":{:.3}}}",
            f.len(),
            total / 1000.0,
            avg_fps,
            if p99 > 0.0 { 1000.0 / p99 } else { 0.0 },
            Self::pct(&f, 0.5),
            Self::pct(&f, 0.95),
            p99,
            f.last().copied().unwrap_or(0.0),
            Self::mean(&u),
            Self::pct(&u, 0.99),
            u.last().copied().unwrap_or(0.0),
            Self::mean(&r),
            Self::pct(&r, 0.99),
            r.last().copied().unwrap_or(0.0),
        )
    }
}

/// One step of a benchmark scenario, run by the main loop frame by frame.
#[derive(Clone, Debug)]
pub enum Step {
    /// A command line, run exactly like a debug-server command (its reply is dropped).
    Cmd(String),
    /// Let the game run for this many seconds.
    Wait(f32),
    /// Reset the frame stats, run for `secs`, then record the summary under `label`.
    /// `ability_every`: tap the ability key with this period; `orbit`: fly the camera around the player's kart.
    Measure {
        label: String,
        secs: f32,
        ability_every: Option<f32>,
        orbit: bool,
    },
}

/// Characters with a bird ability in 2.9.2 (`xml/characters/charxml/char_001..014`), one ability each.
pub const ABILITY_CHARACTERS: &[&str] = &[
    "Red",
    "Black",
    "Pink",
    "Big_Red",
    "Blue",
    "King_Pig",
    "White",
    "Moustache_Pig",
    "Orange",
    "Helmet_Pig",
    "Green",
    "Yellow",
    "Senna",
    "SennaHelmet",
];

/// Builds the step list of a named scenario. `event` is the campaign event index, `secs` the length of each measurement.
pub fn scenario(name: &str, event: usize, secs: f32) -> Result<Vec<Step>, String> {
    let cmd = |s: String| Step::Cmd(s);
    let measure = |label: &str, secs: f32| Step::Measure {
        label: label.to_string(),
        secs,
        ability_every: None,
        orbit: false,
    };
    let race_start = |ev: usize| {
        vec![
            cmd("character off".into()),
            cmd("autopilot on".into()),
            cmd(format!("event {ev}")),
            Step::Wait(4.0),
        ]
    };
    Ok(match name {
        "menus" => vec![
            cmd("goto landing".into()),
            Step::Wait(1.0),
            measure("landing", secs),
            cmd("goto map".into()),
            Step::Wait(1.0),
            measure("map", secs),
            cmd("goto settings".into()),
            Step::Wait(1.0),
            measure("settings", secs),
        ],
        "race" => {
            let mut v = race_start(event);
            v.push(measure(&format!("race event {event}"), secs));
            v
        }
        "flycam" => {
            let mut v = race_start(event);
            v.push(Step::Measure {
                label: format!("camera fly-around event {event}"),
                secs,
                ability_every: None,
                orbit: true,
            });
            v.push(cmd("cam off".into()));
            v
        }
        "abilities" => {
            let mut v = Vec::new();
            for c in ABILITY_CHARACTERS {
                v.push(cmd(format!("character {c}")));
                v.push(cmd("autopilot on".into()));
                v.push(cmd(format!("event {event}")));
                v.push(Step::Wait(4.0));
                v.push(Step::Measure {
                    label: format!("ability {c}"),
                    secs,
                    ability_every: Some(2.0),
                    orbit: false,
                });
            }
            v.push(cmd("character off".into()));
            v
        }
        "all" => {
            let mut v = scenario("menus", event, secs.min(5.0))?;
            v.extend(scenario("race", event, secs)?);
            v.extend(scenario("flycam", event, secs)?);
            v.extend(scenario("abilities", event, secs.min(6.0))?);
            for ev in [4usize, 11, 19] {
                v.extend(scenario("race", ev, secs)?);
            }
            v
        }
        other => {
            return Err(format!(
                "unknown scenario {other:?} (menus, race, flycam, abilities, all)"
            ))
        }
    })
}
