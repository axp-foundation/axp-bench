use std::collections::HashSet;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axp_cu_core::a11y_delta::{CompactA11yNode, CompactA11ySnapshot};
use axp_cu_core::{InputCoordSpace, PixelFormat, RawFrame, WindowInfo};
use axp_cu_reactive::{
    ActionCandidate, ActionPolicy, BoxFuture, ExecutionTier, GroundingError, LabelMatchPolicy,
    PolicyDecision, PolicyState, ScoredAction, TieredConfig, TieredController, TieredOutcome,
    TrajectoryRecord, candidates_from_a11y, sanitize_prob,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::engine::Stats;
use crate::llm::GeminiClient;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier1Kind {
    #[default]
    Local,
    Gemini,
    Remote,
}

#[derive(Debug, Clone)]
pub struct TieredBenchConfig {
    pub tier1: Tier1Kind,
    pub steps: usize,
    pub seed: u64,
    pub min_action_prob: f32,
    pub max_escalate_prob: f32,
    pub model: String,
    pub api_key_env: String,
    pub base_url: Option<String>,
    pub no_thinking: bool,
    pub tier2_llm: bool,
    pub trajectory_out: Option<PathBuf>,
    pub json: bool,
}

impl Default for TieredBenchConfig {
    fn default() -> Self {
        Self {
            tier1: Tier1Kind::Local,
            steps: 60,
            seed: 42,
            min_action_prob: 0.65,
            max_escalate_prob: 0.35,
            model: "gemini-4-hydrogen".to_string(),
            api_key_env: "GEMINI_API_KEY".to_string(),
            base_url: None,
            no_thinking: true,
            tier2_llm: false,
            trajectory_out: None,
            json: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierStatsReport {
    pub tier: String,
    pub count: usize,
    pub share_pct: f64,
    pub hits: usize,
    pub accuracy_pct: f64,
    pub stats: Stats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TieredBenchReport {
    pub tier1: Tier1Kind,
    pub steps: usize,
    pub seed: u64,
    pub min_action_prob: f32,
    pub max_escalate_prob: f32,
    pub tier2_llm: bool,
    pub overall_hits: usize,
    pub overall_accuracy_pct: f64,
    pub offload_pct: f64,
    pub escalation_pct: f64,
    pub trajectory_records_written: usize,
    pub trajectory_out: Option<PathBuf>,
    pub tiers: Vec<TierStatsReport>,
}

#[derive(Debug, Clone)]
struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = self.gen_range(i + 1);
            slice.swap(i, j);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Regime {
    AExact,
    BSynonym,
    CEscalate,
}

struct ScenarioTemplate {
    window_title: &'static str,
    app_name: &'static str,
    goal: &'static str,
    target_role: &'static str,
    target_label: &'static str,
    distractors: &'static [(&'static str, &'static str)],
}

const REGIME_A_TEMPLATES: &[ScenarioTemplate] = &[
    ScenarioTemplate {
        window_title: "Document1.docx — Export",
        app_name: "writer",
        goal: "Click Export PDF",
        target_role: "button",
        target_label: "Export PDF",
        distractors: &[
            ("button", "Cancel"),
            ("button", "Print"),
            ("button", "Settings"),
            ("button", "Help"),
            ("checkbox", "Include bookmarks"),
            ("checkbox", "Embed fonts"),
            ("dropdown", "Page range"),
            ("textbox", "Output filename"),
            ("button", "Browse folder"),
            ("button", "Reset defaults"),
        ],
    },
    ScenarioTemplate {
        window_title: "Release Notes — Chromium",
        app_name: "chromium",
        goal: "Click Reload Page",
        target_role: "button",
        target_label: "Reload Page",
        distractors: &[
            ("button", "Navigate Back"),
            ("button", "New Tab"),
            ("button", "Bookmarks"),
            ("button", "Extensions"),
            ("searchbox", "Address bar"),
            ("button", "Downloads"),
            ("button", "History"),
            ("button", "Zoom In"),
            ("button", "Close Window"),
        ],
    },
    ScenarioTemplate {
        window_title: "main.rs — Code Studio",
        app_name: "code",
        goal: "Click Run Tests",
        target_role: "button",
        target_label: "Run Tests",
        distractors: &[
            ("button", "Build Project"),
            ("button", "Format File"),
            ("button", "Terminal"),
            ("button", "Debugger"),
            ("button", "Source Control"),
            ("textbox", "Find symbol"),
            ("button", "Split Pane"),
            ("button", "Problems"),
            ("checkbox", "Auto Save"),
        ],
    },
    ScenarioTemplate {
        window_title: "System Settings — Wi-Fi",
        app_name: "settings",
        goal: "Click Forget Network",
        target_role: "button",
        target_label: "Forget Network",
        distractors: &[
            ("button", "Renew Lease"),
            ("checkbox", "Auto Join"),
            ("checkbox", "Metered Connection"),
            ("button", "Diagnostics"),
            ("textbox", "DNS Server"),
            ("button", "Cancel"),
            ("button", "Apply Changes"),
            ("dropdown", "IPv6 Mode"),
            ("button", "Help"),
        ],
    },
    ScenarioTemplate {
        window_title: "New Message — Thunderbird",
        app_name: "thunderbird",
        goal: "Click Attach File",
        target_role: "button",
        target_label: "Attach File",
        distractors: &[
            ("button", "Send Now"),
            ("button", "Save Draft"),
            ("button", "Discard"),
            ("textbox", "Recipient"),
            ("textbox", "Subject line"),
            ("button", "Spelling"),
            ("button", "Encryption"),
            ("checkbox", "Request receipt"),
            ("button", "Formatting"),
        ],
    },
    ScenarioTemplate {
        window_title: "Q4_Budget.xlsx — Calc",
        app_name: "calc",
        goal: "Click Freeze Panes",
        target_role: "button",
        target_label: "Freeze Panes",
        distractors: &[
            ("button", "Sort Ascending"),
            ("button", "Insert Chart"),
            ("button", "Pivot Table"),
            ("button", "AutoSum"),
            ("textbox", "Formula bar"),
            ("dropdown", "Number format"),
            ("button", "Merge Cells"),
            ("button", "Conditional Format"),
            ("button", "Print Preview"),
        ],
    },
    ScenarioTemplate {
        window_title: "Audio Mixer — PipeWire",
        app_name: "pavucontrol",
        goal: "Click Mute Microphone",
        target_role: "button",
        target_label: "Mute Microphone",
        distractors: &[
            ("slider", "Master Volume"),
            ("dropdown", "Output Device"),
            ("dropdown", "Input Profile"),
            ("button", "Test Speakers"),
            ("checkbox", "Echo Cancel"),
            ("button", "Reset Levels"),
            ("button", "Preferences"),
            ("button", "Close"),
        ],
    },
    ScenarioTemplate {
        window_title: "archive.tar.gz — File Roller",
        app_name: "file-roller",
        goal: "Click Extract Here",
        target_role: "button",
        target_label: "Extract Here",
        distractors: &[
            ("button", "Add Files"),
            ("button", "Test Integrity"),
            ("button", "Properties"),
            ("textbox", "Filter archive"),
            ("checkbox", "Preserve permissions"),
            ("checkbox", "Overwrite existing"),
            ("button", "Create New"),
            ("button", "Cancel"),
        ],
    },
    ScenarioTemplate {
        window_title: "Connections — Terminal",
        app_name: "terminal",
        goal: "Click Copy Public Key",
        target_role: "button",
        target_label: "Copy Public Key",
        distractors: &[
            ("button", "New Session"),
            ("button", "Disconnect"),
            ("textbox", "Hostname"),
            ("textbox", "Username"),
            ("checkbox", "Forward Agent"),
            ("button", "Clear Scrollback"),
            ("button", "Preferences"),
            ("button", "Help"),
        ],
    },
    ScenarioTemplate {
        window_title: "Software Updater",
        app_name: "updater",
        goal: "Click Install Updates",
        target_role: "button",
        target_label: "Install Updates",
        distractors: &[
            ("button", "Check Again"),
            ("button", "Remind Later"),
            ("button", "Release Notes"),
            ("checkbox", "Security patches only"),
            ("button", "Configure Sources"),
            ("button", "View Changelog"),
            ("textbox", "Search packages"),
            ("button", "Quit"),
        ],
    },
];

const REGIME_B_TEMPLATES: &[ScenarioTemplate] = &[
    ScenarioTemplate {
        window_title: "Report.odt — Writer",
        app_name: "writer",
        goal: "Save document to disk",
        target_role: "button",
        target_label: "Write File",
        distractors: &[
            ("button", "Cancel"),
            ("button", "Print"),
            ("button", "Revert"),
            ("button", "Share"),
            ("textbox", "Document title"),
            ("checkbox", "Compress"),
            ("button", "Help"),
            ("button", "Preview"),
        ],
    },
    ScenarioTemplate {
        window_title: "Order Checkout — Store",
        app_name: "chromium",
        goal: "Confirm purchase",
        target_role: "button",
        target_label: "Buy Now",
        distractors: &[
            ("button", "Empty Cart"),
            ("button", "Back"),
            ("textbox", "Promo code"),
            ("checkbox", "Gift wrap"),
            ("button", "Compare"),
            ("button", "Wishlist"),
            ("button", "Details"),
            ("button", "Support"),
        ],
    },
    ScenarioTemplate {
        window_title: "Notification Alert",
        app_name: "desktop",
        goal: "Close dialog",
        target_role: "button",
        target_label: "Dismiss",
        distractors: &[
            ("button", "Retry"),
            ("button", "Learn More"),
            ("button", "Copy Error"),
            ("checkbox", "Do not ask again"),
            ("button", "Details"),
            ("button", "Apply"),
            ("button", "Reset"),
            ("button", "Help"),
        ],
    },
    ScenarioTemplate {
        window_title: "Files — Documents",
        app_name: "nautilus",
        goal: "Remove selected item",
        target_role: "button",
        target_label: "Trash",
        distractors: &[
            ("button", "Duplicate"),
            ("button", "Rename"),
            ("button", "Inspect"),
            ("button", "Archive"),
            ("textbox", "Filter"),
            ("button", "Upload"),
            ("button", "Sort"),
            ("button", "Cancel"),
        ],
    },
    ScenarioTemplate {
        window_title: "Media Player",
        app_name: "vlc",
        goal: "Begin media playback",
        target_role: "button",
        target_label: "Play",
        distractors: &[
            ("button", "Pause"),
            ("button", "Rewind"),
            ("button", "Shuffle"),
            ("button", "Repeat"),
            ("slider", "Volume"),
            ("button", "Playlist"),
            ("button", "Captions"),
            ("button", "Fullscreen"),
        ],
    },
    ScenarioTemplate {
        window_title: "Documentation Viewer",
        app_name: "chromium",
        goal: "Locate text in page",
        target_role: "searchbox",
        target_label: "Find",
        distractors: &[
            ("button", "Bookmark"),
            ("button", "Share"),
            ("button", "History"),
            ("button", "Zoom"),
            ("button", "Print"),
            ("button", "Back"),
            ("button", "Forward"),
            ("button", "Home"),
        ],
    },
    ScenarioTemplate {
        window_title: "Account Portal",
        app_name: "chromium",
        goal: "Sign out of account",
        target_role: "button",
        target_label: "Logout",
        distractors: &[
            ("button", "Profile"),
            ("button", "Billing"),
            ("button", "Notifications"),
            ("button", "Security"),
            ("textbox", "Display name"),
            ("button", "Help"),
            ("button", "Dashboard"),
            ("button", "Upgrade"),
        ],
    },
    ScenarioTemplate {
        window_title: "Workspace Explorer",
        app_name: "nautilus",
        goal: "Create fresh folder",
        target_role: "button",
        target_label: "New Directory",
        distractors: &[
            ("button", "Upload"),
            ("button", "Properties"),
            ("button", "Permissions"),
            ("button", "Refresh"),
            ("textbox", "Path"),
            ("button", "Unmount"),
            ("button", "Sort"),
            ("button", "Cancel"),
        ],
    },
    ScenarioTemplate {
        window_title: "Transfer Queue",
        app_name: "curl-gui",
        goal: "Halt background transfer",
        target_role: "button",
        target_label: "Abort",
        distractors: &[
            ("button", "Resume"),
            ("button", "Queue"),
            ("button", "Bandwidth"),
            ("button", "Logs"),
            ("checkbox", "Verify hash"),
            ("button", "Minimize"),
            ("button", "History"),
            ("button", "Settings"),
        ],
    },
    ScenarioTemplate {
        window_title: "Feedback Survey",
        app_name: "chromium",
        goal: "Send form data",
        target_role: "button",
        target_label: "Submit",
        distractors: &[
            ("button", "Clear"),
            ("button", "Draft"),
            ("button", "Preview"),
            ("textbox", "Comments"),
            ("checkbox", "Subscribe"),
            ("button", "Back"),
            ("button", "Reset"),
            ("button", "FAQ"),
        ],
    },
];

const REGIME_C_TEMPLATES: &[ScenarioTemplate] = &[
    ScenarioTemplate {
        window_title: "Settings — Network Proxy",
        app_name: "settings",
        goal: "Route traffic through a local SSH tunnel",
        target_role: "checkbox",
        target_label: "SOCKS v5",
        distractors: &[
            ("textbox", "Gateway"),
            ("button", "Auto Detect"),
            ("button", "Bypass"),
            ("button", "Cancel"),
            ("button", "Help"),
            ("button", "Defaults"),
            ("button", "Apply"),
        ],
    },
    ScenarioTemplate {
        window_title: "Deploy Pipeline — Production",
        app_name: "deploy-ui",
        goal: "Roll back to the previous immutable release",
        target_role: "button",
        target_label: "Snapshot v14",
        distractors: &[
            ("button", "Action A"),
            ("button", "Action B"),
            ("button", "Canary 5%"),
            ("button", "Drain"),
            ("button", "Logs"),
            ("button", "Abort"),
            ("button", "Help"),
        ],
    },
    ScenarioTemplate {
        window_title: "Disk Utility — /dev/nvme0n1",
        app_name: "gnome-disks",
        goal: "Prepare drive for Linux root filesystem",
        target_role: "button",
        target_label: "ext4",
        distractors: &[
            ("button", "NTFS"),
            ("button", "FAT32"),
            ("button", "exFAT"),
            ("button", "Check"),
            ("button", "Mount"),
            ("button", "Info"),
            ("button", "Close"),
        ],
    },
    ScenarioTemplate {
        window_title: "Compiler Flags — x86_64",
        app_name: "ide",
        goal: "Emit debug symbols without optimization",
        target_role: "button",
        target_label: "-O0 -g",
        distractors: &[
            ("button", "-O3"),
            ("button", "-Os"),
            ("button", "-Ofast"),
            ("button", "Clean"),
            ("button", "Cancel"),
            ("button", "Help"),
            ("button", "Export"),
        ],
    },
    ScenarioTemplate {
        window_title: "Two-Factor Recovery",
        app_name: "auth-panel",
        goal: "Use hardware security key instead of SMS",
        target_role: "button",
        target_label: "FIDO2 Token",
        distractors: &[
            ("button", "Text Code"),
            ("button", "Backup Sheet"),
            ("button", "Voice Call"),
            ("button", "Cancel"),
            ("button", "Resend"),
            ("button", "Help"),
            ("textbox", "Nickname"),
        ],
    },
    ScenarioTemplate {
        window_title: "Workflow Rule Builder",
        app_name: "automation",
        goal: "Trigger secondary handler",
        target_role: "button",
        target_label: "Action B",
        distractors: &[
            ("button", "Action A"),
            ("button", "Cancel"),
            ("button", "Details"),
            ("button", "Help"),
            ("checkbox", "Remember"),
            ("textbox", "Tag"),
            ("button", "Refresh"),
        ],
    },
];

const EXTRA_DISTRACTORS: &[(&str, &str)] = &[
    ("button", "About App"),
    ("button", "Keyboard Shortcuts"),
    ("checkbox", "Dark Theme"),
    ("button", "Status Bar"),
    ("button", "Telemetry"),
    ("button", "Workspace"),
    ("button", "Feedback"),
    ("button", "Check Quota"),
];

#[derive(Debug, Clone)]
struct BenchmarkScenario {
    goal: String,
    window: WindowInfo,
    snapshot: CompactA11ySnapshot,
    frame: RawFrame,
    expected_id: String,
    expected_label: String,
    expected_escalate: bool,
}

fn build_scenarios(steps: usize, seed: u64) -> Vec<BenchmarkScenario> {
    let mut rng = XorShift64::new(seed);
    let mut regimes = Vec::with_capacity(steps);

    let count_c = if steps >= 3 {
        ((steps * 15 + 50) / 100).clamp(1, steps)
    } else {
        0
    };
    let remaining = steps.saturating_sub(count_c);
    let count_b = if remaining >= 2 {
        ((steps * 35 + 50) / 100).clamp(1, remaining)
    } else {
        0
    };
    let count_a = steps.saturating_sub(count_b + count_c);

    regimes.extend(std::iter::repeat_n(Regime::AExact, count_a));
    regimes.extend(std::iter::repeat_n(Regime::BSynonym, count_b));
    regimes.extend(std::iter::repeat_n(Regime::CEscalate, count_c));
    rng.shuffle(&mut regimes);

    let mut scenarios = Vec::with_capacity(steps);
    for (step_idx, regime) in regimes.into_iter().enumerate() {
        let templates = match regime {
            Regime::AExact => REGIME_A_TEMPLATES,
            Regime::BSynonym => REGIME_B_TEMPLATES,
            Regime::CEscalate => REGIME_C_TEMPLATES,
        };
        let tmpl = &templates[rng.gen_range(templates.len())];

        let target_total = 8 + rng.gen_range(9); // 8..=16 controls
        let mut items: Vec<(bool, &str, &str)> = Vec::with_capacity(target_total);
        let mut seen_labels = HashSet::new();

        items.push((true, tmpl.target_role, tmpl.target_label));
        seen_labels.insert(tmpl.target_label.to_ascii_lowercase());

        for &(role, label) in tmpl.distractors {
            if items.len() >= target_total {
                break;
            }
            if seen_labels.insert(label.to_ascii_lowercase()) {
                items.push((false, role, label));
            }
        }
        for &(role, label) in EXTRA_DISTRACTORS {
            if items.len() >= target_total {
                break;
            }
            if seen_labels.insert(label.to_ascii_lowercase()) {
                items.push((false, role, label));
            }
        }

        rng.shuffle(&mut items);

        let mut nodes = Vec::with_capacity(items.len());
        let mut expected_id = String::new();
        for (idx, (is_target, role, label)) in items.into_iter().enumerate() {
            let col = (idx % 4) as i32;
            let row = (idx / 4) as i32;
            let node_id = format!("s{step_idx}_n{idx}");
            if is_target {
                expected_id = format!("a11y:{node_id}");
            }
            nodes.push(CompactA11yNode {
                id: node_id,
                role: role.to_string(),
                name: label.to_string(),
                text: String::new(),
                bounds: [40 + col * 190, 72 + row * 52, 164, 36],
                editable: false,
                focused: false,
            });
        }

        let snapshot = CompactA11ySnapshot {
            total_nodes: nodes.len(),
            nodes,
            truncated: false,
            generation: 0,
        };

        let mut rgb = vec![0u8; 32 * 32 * 3];
        let base_r = (rng.next_u64() & 0xff) as u8;
        let base_g = ((rng.next_u64() >> 8) & 0xff) as u8;
        let base_b = ((rng.next_u64() >> 16) & 0xff) as u8;
        for (px_idx, chunk) in rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let delta = ((px_idx + step_idx) & 0x1f) as u8;
            chunk[0] = base_r.wrapping_add(delta);
            chunk[1] = base_g.wrapping_add(delta.wrapping_mul(2));
            chunk[2] = base_b.wrapping_add(delta.wrapping_mul(3));
        }
        let frame = RawFrame {
            width: 32,
            height: 32,
            format: PixelFormat::Rgb8,
            bytes: rgb,
            display: None,
        };

        let window = WindowInfo {
            title: tmpl.window_title.to_string(),
            bounds: None,
            focused: true,
            coord_space: InputCoordSpace::PhysicalPixels,
            window_id: Some(format!("0x{:08x}", step_idx + 1)),
            app_name: Some(tmpl.app_name.to_string()),
            pid: Some(1000 + step_idx as u32),
            process_start_time_ms: None,
        };

        scenarios.push(BenchmarkScenario {
            goal: tmpl.goal.to_string(),
            window,
            snapshot,
            frame,
            expected_id,
            expected_label: tmpl.target_label.to_string(),
            expected_escalate: regime == Regime::CEscalate,
        });
    }

    scenarios
}

fn canonical_concept(token: &str) -> Option<&'static str> {
    match token {
        "save" | "write" | "store" | "persist" => Some("save"),
        "document" | "doc" | "file" | "page" => Some("file"),
        "disk" | "storage" => Some("disk"),
        "confirm" | "buy" | "purchase" | "checkout" | "order" | "pay" => Some("purchase"),
        "close" | "dismiss" | "hide" | "exit" | "quit" => Some("close"),
        "dialog" | "modal" | "popup" | "prompt" | "alert" => Some("dialog"),
        "remove" | "delete" | "trash" | "discard" | "erase" => Some("delete"),
        "begin" | "start" | "play" | "playback" | "launch" => Some("start"),
        "locate" | "find" | "search" | "lookup" | "query" => Some("find"),
        "logout" | "logoff" | "signout" => Some("logout"),
        "create" | "new" | "add" | "make" => Some("new"),
        "folder" | "directory" | "dir" => Some("dir"),
        "halt" | "stop" | "abort" | "terminate" => Some("stop"),
        "send" | "submit" | "post" | "dispatch" => Some("submit"),
        "copy" | "duplicate" | "clone" => Some("copy"),
        "mute" | "silence" => Some("mute"),
        _ => None,
    }
}

fn is_stop_word(token: &str) -> bool {
    matches!(
        token,
        "the"
            | "a"
            | "an"
            | "to"
            | "of"
            | "in"
            | "on"
            | "for"
            | "and"
            | "or"
            | "with"
            | "from"
            | "into"
            | "through"
            | "instead"
            | "click"
            | "press"
            | "tap"
            | "select"
    )
}

fn tokenize_concepts(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let raw_tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();

    let mut out = Vec::with_capacity(raw_tokens.len());
    let mut i = 0;
    while i < raw_tokens.len() {
        let tok = raw_tokens[i];
        if i + 1 < raw_tokens.len() && tok == "sign" && raw_tokens[i + 1] == "out" {
            out.push("logout".to_string());
            i += 2;
            continue;
        }
        if !is_stop_word(tok) {
            if let Some(canon) = canonical_concept(tok) {
                out.push(canon.to_string());
            } else {
                out.push(tok.to_string());
            }
        }
        i += 1;
    }
    out.sort();
    out.dedup();
    out
}

fn role_bonus(goal_lower: &str, role: Option<&str>) -> f32 {
    let Some(r) = role else {
        return 0.0;
    };
    let r_lower = r.to_ascii_lowercase();
    let wants_input = ["locate", "find", "search", "type", "enter", "input", "fill"]
        .iter()
        .any(|kw| goal_lower.contains(kw));
    if wants_input
        && matches!(
            r_lower.as_str(),
            "searchbox" | "textbox" | "text" | "entry" | "combobox" | "edit"
        )
    {
        return 0.12;
    }
    if !wants_input && r_lower == "button" {
        return 0.08;
    }
    0.0
}

#[derive(Debug, Clone, Default)]
pub struct LocalFeaturePolicy;

impl LocalFeaturePolicy {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl ActionPolicy for LocalFeaturePolicy {
    fn decide<'a>(
        &'a self,
        state: &'a PolicyState<'a>,
        candidates: &'a [ActionCandidate],
    ) -> BoxFuture<'a, Result<PolicyDecision, GroundingError>> {
        Box::pin(async move {
            let started = Instant::now();
            let goal_trimmed = state.goal.trim();
            if goal_trimmed.is_empty() || candidates.is_empty() {
                return Ok(PolicyDecision {
                    ranked_actions: Vec::new(),
                    goal_completed: 0.0,
                    escalate_prob: 1.0,
                    latency_ms: started.elapsed().as_millis() as u64,
                });
            }

            let goal_lower = goal_trimmed.to_ascii_lowercase();
            let goal_concepts = tokenize_concepts(&goal_lower);
            if goal_concepts.is_empty() {
                return Ok(PolicyDecision {
                    ranked_actions: Vec::new(),
                    goal_completed: 0.0,
                    escalate_prob: 1.0,
                    latency_ms: started.elapsed().as_millis() as u64,
                });
            }

            let mut scored: Vec<(String, f32, f32)> = Vec::with_capacity(candidates.len());
            for c in candidates {
                let label = c.label.as_deref().unwrap_or("").trim();
                let label_lower = label.to_ascii_lowercase();
                let label_concepts = tokenize_concepts(&label_lower);

                let lexical_score = if label_lower.is_empty() || label_concepts.is_empty() {
                    0.0
                } else if label_lower == goal_lower {
                    1.0
                } else {
                    let hits = label_concepts
                        .iter()
                        .filter(|t| goal_concepts.contains(t))
                        .count();
                    if hits == 0 {
                        0.0
                    } else {
                        let precision = hits as f32 / label_concepts.len() as f32;
                        let recall = hits as f32 / goal_concepts.len() as f32;
                        let f1 = (2.0 * precision * recall) / (precision + recall);
                        (0.45 * precision + 0.55 * f1).clamp(0.0, 0.98)
                    }
                };

                let r_bonus = if lexical_score > 0.0 {
                    role_bonus(&goal_lower, c.role.as_deref())
                } else {
                    0.0
                };
                let total = (lexical_score + r_bonus).clamp(0.0, 1.0);
                scored.push((c.id.clone(), total, lexical_score));
            }

            scored.sort_by(|a, b| b.1.total_cmp(&a.1));

            let (top_score, top_lex) = scored.first().map_or((0.0, 0.0), |s| (s.1, s.2));
            let second_score = scored.get(1).map_or(0.0, |s| s.1);
            let margin = (top_score - second_score).max(0.0);

            let (confidence_scale, escalate_prob) = if top_lex <= 0.0 {
                (0.25, 0.92)
            } else if margin < 0.15 {
                (0.45, 0.78)
            } else {
                let conf =
                    (0.72 + 0.24 * top_score.min(1.0) + 0.04 * margin.min(1.0)).clamp(0.70, 0.98);
                let esc = (0.28 - 0.22 * margin.min(1.0)).clamp(0.04, 0.28);
                (conf, esc)
            };

            let ranked_actions = scored
                .into_iter()
                .map(|(id, raw_score, _)| {
                    let prob = if top_score > 0.0 {
                        ((raw_score / top_score) * confidence_scale).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    ScoredAction {
                        candidate_id: id,
                        probability: prob,
                        predicted_success: Some(prob),
                    }
                })
                .collect();

            Ok(PolicyDecision {
                ranked_actions,
                goal_completed: 0.0,
                escalate_prob,
                latency_ms: started.elapsed().as_millis() as u64,
            }
            .sanitized())
        })
    }
}

enum RemoteBackend {
    Gemini {
        client: Mutex<GeminiClient>,
    },
    OpenAiCompat {
        http: reqwest::Client,
        endpoint: String,
        model: String,
        api_key: Option<String>,
    },
}

pub struct RemoteCandidatePolicy {
    backend: RemoteBackend,
}

impl RemoteCandidatePolicy {
    pub fn gemini(
        api_key: String,
        model: String,
        no_thinking: bool,
    ) -> Result<Self, GroundingError> {
        let client = GeminiClient::new(api_key, model, no_thinking)
            .map_err(|e| GroundingError::Transport(e.to_string()))?;
        Ok(Self {
            backend: RemoteBackend::Gemini {
                client: Mutex::new(client),
            },
        })
    }

    pub fn openai_compat(
        base_url: String,
        model: String,
        api_key: Option<String>,
    ) -> Result<Self, GroundingError> {
        let base = base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(GroundingError::InvalidInput(
                "remote policy base_url must not be empty".to_string(),
            ));
        }
        if model.trim().is_empty() {
            return Err(GroundingError::InvalidInput(
                "remote policy model must not be empty".to_string(),
            ));
        }
        let http = reqwest::Client::builder()
            .tcp_nodelay(true)
            .pool_max_idle_per_host(4)
            .build()
            .map_err(|e| GroundingError::Transport(e.to_string()))?;
        Ok(Self {
            backend: RemoteBackend::OpenAiCompat {
                http,
                endpoint: format!("{base}/chat/completions"),
                model,
                api_key,
            },
        })
    }
}

fn format_candidate_prompt(state: &PolicyState<'_>, candidates: &[ActionCandidate]) -> String {
    let mut prompt = String::with_capacity(128 + candidates.len() * 48);
    if let Some(win) = state.active_window {
        prompt.push_str("Window: ");
        prompt.push_str(&win.title);
        prompt.push('\n');
    }
    prompt.push_str("Goal: ");
    prompt.push_str(state.goal);
    prompt.push_str("\nCandidates (id | role | label | bbox):\n");
    for c in candidates {
        let role = c.role.as_deref().unwrap_or("-");
        let label = c.label.as_deref().unwrap_or("-");
        let bbox = c.bbox.map_or_else(
            || "-".to_string(),
            |b| format!("{:.0},{:.0},{:.0}x{:.0}", b.x, b.y, b.width, b.height),
        );
        prompt.push_str(&format!("{} | {} | {} | {}\n", c.id, role, label, bbox));
    }
    prompt
}

const REMOTE_SYSTEM_INSTRUCTION: &str = "You are a System-1 desktop action policy. \
Given a goal and candidate UI controls (id | role | label | bbox), choose the single best candidate_id. \
If the screen is genuinely ambiguous or lacks a clear match, set escalate_prob >= 0.7 and probability <= 0.3. \
Respond ONLY with JSON: {\"candidate_id\": \"<id>\", \"probability\": <0..1>, \"escalate_prob\": <0..1>, \"goal_completed\": <0..1>}.";

const TIER2_SYSTEM_INSTRUCTION: &str = "You are a System-2 desktop reasoning planner resolving an escalated UI step. \
Use the window title, goal, and semantic domain knowledge over the candidate UI controls (id | role | label | bbox) to pick the best candidate_id. \
Respond ONLY with JSON: {\"candidate_id\": \"<id>\", \"probability\": <0..1>, \"escalate_prob\": <0..1>, \"goal_completed\": <0..1>}.";

fn candidate_policy_schema() -> Value {
    json!({
        "type": "OBJECT",
        "properties": {
            "candidate_id": { "type": "STRING" },
            "probability": { "type": "NUMBER" },
            "escalate_prob": { "type": "NUMBER" },
            "goal_completed": { "type": "NUMBER" }
        },
        "required": ["candidate_id", "probability", "escalate_prob", "goal_completed"]
    })
}

#[derive(Debug, Deserialize)]
struct RemotePolicyPayload {
    #[serde(default)]
    candidate_id: Option<String>,
    #[serde(default)]
    probability: Option<f32>,
    #[serde(default)]
    escalate_prob: Option<f32>,
    #[serde(default)]
    goal_completed: Option<f32>,
}

fn strip_json_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        if let Some(inner) = rest.trim().strip_suffix("```") {
            return inner.trim();
        }
    }
    trimmed
}

fn parse_policy_response(raw: &str, latency_ms: u64) -> Result<PolicyDecision, GroundingError> {
    let cleaned = strip_json_fences(raw);
    let json_slice = if let (Some(start), Some(end)) = (cleaned.find('{'), cleaned.rfind('}')) {
        &cleaned[start..=end]
    } else {
        cleaned
    };

    let payload: RemotePolicyPayload =
        serde_json::from_str(json_slice).map_err(|e| GroundingError::Parse(e.to_string()))?;

    let chosen = payload
        .candidate_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let prob = sanitize_prob(payload.probability.unwrap_or(0.0));
    let escalate_prob =
        sanitize_prob(
            payload
                .escalate_prob
                .unwrap_or(if chosen.is_some() { 0.0 } else { 1.0 }),
        );
    let goal_completed = sanitize_prob(payload.goal_completed.unwrap_or(0.0));

    let ranked_actions = match chosen {
        Some(id) => vec![ScoredAction {
            candidate_id: id,
            probability: prob,
            predicted_success: Some(prob),
        }],
        None => Vec::new(),
    };

    Ok(PolicyDecision {
        ranked_actions,
        goal_completed,
        escalate_prob,
        latency_ms,
    }
    .sanitized())
}

#[derive(Debug, Deserialize)]
struct ChatCompletionsResp {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    content: Option<String>,
}

impl ActionPolicy for RemoteCandidatePolicy {
    fn decide<'a>(
        &'a self,
        state: &'a PolicyState<'a>,
        candidates: &'a [ActionCandidate],
    ) -> BoxFuture<'a, Result<PolicyDecision, GroundingError>> {
        Box::pin(async move {
            let started = Instant::now();
            if state.goal.trim().is_empty() || candidates.is_empty() {
                return Ok(PolicyDecision {
                    ranked_actions: Vec::new(),
                    goal_completed: 0.0,
                    escalate_prob: 1.0,
                    latency_ms: 0,
                });
            }
            let prompt = format_candidate_prompt(state, candidates);

            match &self.backend {
                RemoteBackend::Gemini { client } => {
                    let mut guard = client.lock().await;
                    let res = guard
                        .generate_structured(
                            REMOTE_SYSTEM_INSTRUCTION,
                            vec![json!({ "role": "user", "parts": [{ "text": prompt }] })],
                            candidate_policy_schema(),
                            1024,
                        )
                        .await
                        .map_err(|e| GroundingError::Transport(e.to_string()))?;
                    let latency_ms = started.elapsed().as_millis() as u64;
                    parse_policy_response(&res.text, latency_ms)
                }
                RemoteBackend::OpenAiCompat {
                    http,
                    endpoint,
                    model,
                    api_key,
                } => {
                    let body = json!({
                        "model": model,
                        "temperature": 0.0,
                        "messages": [
                            { "role": "system", "content": REMOTE_SYSTEM_INSTRUCTION },
                            { "role": "user", "content": prompt }
                        ]
                    });
                    let mut req = http.post(endpoint).json(&body);
                    if let Some(key) = api_key {
                        req = req.bearer_auth(key);
                    }
                    let resp = req
                        .send()
                        .await
                        .map_err(|e| GroundingError::Transport(e.to_string()))?;
                    let status = resp.status();
                    if !status.is_success() {
                        let text = resp.text().await.unwrap_or_default();
                        return Err(GroundingError::Transport(format!("HTTP {status}: {text}")));
                    }
                    let payload: ChatCompletionsResp = resp
                        .json()
                        .await
                        .map_err(|e| GroundingError::Parse(e.to_string()))?;
                    let content = payload
                        .choices
                        .into_iter()
                        .next()
                        .and_then(|c| c.message.content)
                        .ok_or_else(|| {
                            GroundingError::Parse("missing choice message content".to_string())
                        })?;
                    let latency_ms = started.elapsed().as_millis() as u64;
                    parse_policy_response(&content, latency_ms)
                }
            }
        })
    }
}

#[derive(Default)]
struct TierAccum {
    count: usize,
    hits: usize,
    latencies_ns: Vec<u64>,
}

impl TierAccum {
    fn record(&mut self, hit: bool, latency_ns: u64) {
        self.count += 1;
        if hit {
            self.hits += 1;
        }
        self.latencies_ns.push(latency_ns);
    }

    fn into_report(self, name: &str, total_steps: usize) -> TierStatsReport {
        let share_pct = if total_steps > 0 {
            (self.count as f64 / total_steps as f64) * 100.0
        } else {
            0.0
        };
        let accuracy_pct = if self.count > 0 {
            (self.hits as f64 / self.count as f64) * 100.0
        } else {
            0.0
        };
        TierStatsReport {
            tier: name.to_string(),
            count: self.count,
            share_pct,
            hits: self.hits,
            accuracy_pct,
            stats: Stats::from_nanos(self.latencies_ns),
        }
    }
}

fn require_env(var_name: &str) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let val = std::env::var(var_name)
        .map_err(|_| format!("environment variable `{var_name}` is not set"))?;
    if val.trim().is_empty() {
        return Err(format!("environment variable `{var_name}` is empty").into());
    }
    Ok(val)
}

pub async fn run_tiered(
    cfg: &TieredBenchConfig,
) -> Result<TieredBenchReport, Box<dyn std::error::Error + Send + Sync>> {
    let tier1_policy: Arc<dyn ActionPolicy> = match cfg.tier1 {
        Tier1Kind::Local => Arc::new(LocalFeaturePolicy::new()),
        Tier1Kind::Gemini => {
            let api_key = require_env(&cfg.api_key_env)?;
            Arc::new(RemoteCandidatePolicy::gemini(
                api_key,
                cfg.model.clone(),
                cfg.no_thinking,
            )?)
        }
        Tier1Kind::Remote => {
            let base_url = cfg.base_url.clone().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "--base-url is required when --tier1 remote is selected",
                )
            })?;
            let api_key = std::env::var(&cfg.api_key_env)
                .ok()
                .filter(|v| !v.trim().is_empty());
            Arc::new(RemoteCandidatePolicy::openai_compat(
                base_url,
                cfg.model.clone(),
                api_key,
            )?)
        }
    };

    let mut tier2_client = if cfg.tier2_llm {
        let api_key = require_env(&cfg.api_key_env)?;
        Some(GeminiClient::new(
            api_key,
            cfg.model.clone(),
            cfg.no_thinking,
        )?)
    } else {
        None
    };

    let mut traj_writer = if let Some(path) = &cfg.trajectory_out {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::File::create(path)?;
        Some(BufWriter::new(file))
    } else {
        None
    };

    let tiered_cfg = TieredConfig {
        min_action_prob: cfg.min_action_prob,
        max_escalate_prob: cfg.max_escalate_prob,
        ..TieredConfig::default()
    };

    let controller = TieredController::new(tiered_cfg)
        .with_tier0(Arc::new(LabelMatchPolicy::new()))
        .with_tier1(tier1_policy);

    let scenarios = build_scenarios(cfg.steps, cfg.seed);
    let mut t0_acc = TierAccum::default();
    let mut t1_acc = TierAccum::default();
    let mut t2_acc = TierAccum::default();
    let mut records_written = 0usize;

    for (step_idx, scenario) in scenarios.iter().enumerate() {
        let candidates = candidates_from_a11y(&scenario.snapshot, None);
        let state = PolicyState::new(&scenario.goal)
            .with_a11y(&scenario.snapshot)
            .with_frame(&scenario.frame)
            .with_active_window(&scenario.window);

        let step_t0 = Instant::now();
        let outcome = controller.step(&state, &candidates).await?;
        let mut step_ns = step_t0.elapsed().as_nanos() as u64;

        let mut tier2_chosen_id: Option<String> = None;
        let hit = match &outcome {
            TieredOutcome::Act {
                tier, candidate, ..
            } => {
                let matched = !scenario.expected_escalate
                    && (candidate.id == scenario.expected_id
                        || candidate.label.as_deref() == Some(scenario.expected_label.as_str()));
                match tier {
                    ExecutionTier::Tier0Rule => t0_acc.record(matched, step_ns),
                    ExecutionTier::Tier1Policy => t1_acc.record(matched, step_ns),
                    ExecutionTier::Tier2Escalate => t2_acc.record(matched, step_ns),
                }
                matched
            }
            TieredOutcome::Done { tier, .. } => {
                match tier {
                    ExecutionTier::Tier0Rule => t0_acc.record(false, step_ns),
                    ExecutionTier::Tier1Policy => t1_acc.record(false, step_ns),
                    ExecutionTier::Tier2Escalate => t2_acc.record(false, step_ns),
                }
                false
            }
            TieredOutcome::Escalate { .. } => {
                let matched = if let Some(client) = tier2_client.as_mut() {
                    let t2_start = Instant::now();
                    let prompt = format_candidate_prompt(&state, &candidates);
                    let res = client
                        .generate_structured(
                            TIER2_SYSTEM_INSTRUCTION,
                            vec![json!({ "role": "user", "parts": [{ "text": prompt }] })],
                            candidate_policy_schema(),
                            1024,
                        )
                        .await?;
                    let t2_ns = t2_start.elapsed().as_nanos() as u64;
                    step_ns = step_ns.saturating_add(t2_ns);
                    match parse_policy_response(&res.text, t2_ns / 1_000_000) {
                        Ok(decision) => {
                            let chosen_id = decision.top_action().map(|a| a.candidate_id.clone());
                            let is_hit = chosen_id.as_deref()
                                == Some(scenario.expected_id.as_str())
                                || chosen_id.as_deref().is_some_and(|cid| {
                                    candidates.iter().any(|c| {
                                        c.id == cid
                                            && c.label.as_deref()
                                                == Some(scenario.expected_label.as_str())
                                    })
                                });
                            tier2_chosen_id = chosen_id;
                            is_hit
                        }
                        Err(_) => false,
                    }
                } else {
                    scenario.expected_escalate
                };
                t2_acc.record(matched, step_ns);
                matched
            }
        };

        let mut record: TrajectoryRecord = TieredController::build_trajectory_record(
            step_idx as u64,
            &state,
            &candidates,
            &outcome,
            Some(hit),
            None,
        );
        if let Some(cid) = tier2_chosen_id {
            record.chosen_id = Some(cid);
            record.latency_ms = step_ns / 1_000_000;
        }

        if let Some(writer) = traj_writer.as_mut() {
            serde_json::to_writer(&mut *writer, &record)?;
            writer.write_all(b"\n")?;
            records_written += 1;
        }
    }

    if let Some(mut writer) = traj_writer {
        writer.flush()?;
    }

    let total_steps = scenarios.len();
    let offload_count = t0_acc.count + t1_acc.count;
    let esc_count = t2_acc.count;
    let overall_hits = t0_acc.hits + t1_acc.hits + t2_acc.hits;

    let overall_accuracy_pct = if total_steps > 0 {
        (overall_hits as f64 / total_steps as f64) * 100.0
    } else {
        0.0
    };
    let offload_pct = if total_steps > 0 {
        (offload_count as f64 / total_steps as f64) * 100.0
    } else {
        0.0
    };
    let escalation_pct = if total_steps > 0 {
        (esc_count as f64 / total_steps as f64) * 100.0
    } else {
        0.0
    };

    let tiers = vec![
        t0_acc.into_report("Tier0Rule", total_steps),
        t1_acc.into_report("Tier1Policy", total_steps),
        t2_acc.into_report("Tier2Escalate", total_steps),
    ];

    Ok(TieredBenchReport {
        tier1: cfg.tier1,
        steps: total_steps,
        seed: cfg.seed,
        min_action_prob: cfg.min_action_prob,
        max_escalate_prob: cfg.max_escalate_prob,
        tier2_llm: cfg.tier2_llm,
        overall_hits,
        overall_accuracy_pct,
        offload_pct,
        escalation_pct,
        trajectory_records_written: records_written,
        trajectory_out: cfg.trajectory_out.clone(),
        tiers,
    })
}

pub fn print_tiered_table(report: &TieredBenchReport) {
    println!(
        "{:<15} {:>6} {:>7} {:>7} {:>9} {:>9} {:>9}",
        "Tier", "Count", "Share%", "Acc%", "Mean(ms)", "p50(ms)", "p95(ms)"
    );
    for t in &report.tiers {
        println!(
            "{:<15} {:>6} {:>6.1}% {:>6.1}% {:>9.3} {:>9.3} {:>9.3}",
            t.tier,
            t.count,
            t.share_pct,
            t.accuracy_pct,
            t.stats.mean_ms,
            t.stats.p50_ms,
            t.stats.p95_ms
        );
    }
    println!(
        "\nSummary: steps={}, hits={}/{} ({:.1}%), Tier-0/1 offload={:.1}%, Tier-2 escalation={:.1}%, trajectory_records={}",
        report.steps,
        report.overall_hits,
        report.steps,
        report.overall_accuracy_pct,
        report.offload_pct,
        report.escalation_pct,
        report.trajectory_records_written,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    #[tokio::test]
    async fn offline_tiered_benchmark_fires_all_tiers_and_writes_valid_trajectory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let traj_path = dir.path().join("nested").join("trajectory.jsonl");

        let cfg = TieredBenchConfig {
            tier1: Tier1Kind::Local,
            steps: 30,
            seed: 42,
            trajectory_out: Some(traj_path.clone()),
            ..TieredBenchConfig::default()
        };

        let report = run_tiered(&cfg).await.expect("run_tiered");
        assert_eq!(report.steps, 30);
        assert_eq!(report.trajectory_records_written, 30);

        let t0 = &report.tiers[0];
        let t1 = &report.tiers[1];
        let t2 = &report.tiers[2];
        assert_eq!(t0.tier, "Tier0Rule");
        assert_eq!(t1.tier, "Tier1Policy");
        assert_eq!(t2.tier, "Tier2Escalate");
        assert!(t0.count > 0, "expected Tier0Rule count > 0");
        assert!(t1.count > 0, "expected Tier1Policy count > 0");
        assert!(t2.count > 0, "expected Tier2Escalate count > 0");

        let tier01_count = t0.count + t1.count;
        let tier01_hits = t0.hits + t1.hits;
        let tier01_acc = (tier01_hits as f64 / tier01_count as f64) * 100.0;
        assert!(
            tier01_acc >= 85.0,
            "expected Tier 0+1 accuracy >= 85%, got {tier01_acc:.1}%"
        );

        let file = std::fs::File::open(&traj_path).expect("open trajectory");
        let lines: Vec<String> = BufReader::new(file)
            .lines()
            .collect::<Result<_, _>>()
            .expect("read lines");
        assert_eq!(lines.len(), 30);

        let mut saw_t0 = false;
        let mut saw_t1 = false;
        let mut saw_t2 = false;
        for (idx, line) in lines.iter().enumerate() {
            let rec: TrajectoryRecord =
                serde_json::from_str(line).expect("deserialize TrajectoryRecord");
            assert_eq!(rec.step, idx as u64);
            assert!(rec.frame_hash.is_some());
            assert_eq!(rec.frame_dims, Some((32, 32)));
            assert!(!rec.candidates.is_empty());
            match rec.tier {
                ExecutionTier::Tier0Rule => {
                    saw_t0 = true;
                    assert!(!rec.escalated);
                    assert!(rec.chosen_id.is_some());
                }
                ExecutionTier::Tier1Policy => {
                    saw_t1 = true;
                    assert!(!rec.escalated);
                    assert!(rec.chosen_id.is_some());
                }
                ExecutionTier::Tier2Escalate => {
                    saw_t2 = true;
                    assert!(rec.escalated);
                    assert!(rec.chosen_id.is_none());
                }
            }
        }
        assert!(saw_t0 && saw_t1 && saw_t2);
    }

    #[test]
    fn parse_policy_response_handles_fences_and_clamps() {
        let raw = "```json\n{\"candidate_id\": \"a11y:2\", \"probability\": 1.4, \"escalate_prob\": -0.2, \"goal_completed\": 0.0}\n```";
        let dec = parse_policy_response(raw, 12).expect("parse");
        assert_eq!(dec.escalate_prob, 0.0);
        assert_eq!(dec.goal_completed, 0.0);
        assert_eq!(dec.latency_ms, 12);
        let top = dec.top_action().expect("top");
        assert_eq!(top.candidate_id, "a11y:2");
        assert_eq!(top.probability, 1.0);
    }
}
