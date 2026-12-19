use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use axp_bench::adapters::gui::serve_gui;
use axp_bench::browser::{
    AxpCoreAdapter, BrowserAdapter, BrowserManifest, CdpAdapter, RunConfig, probe_environment,
    run_browser_suite, serve_portal,
};
use axp_bench::engine::SquareEngine;
use axp_bench::llm::{GrounderChoice, LlmBenchConfig, LlmMode, print_llm_table, run_llm_bench};
use axp_bench::osworld::{OsworldBenchConfig, OsworldMode, print_osworld_table, run_osworld_bench};
use axp_bench::runner::{BenchMode, ReactiveConfig, run_reactive};
use axp_bench::tiered::{Tier1Kind, TieredBenchConfig, print_tiered_table, run_tiered};
use axp_cu_reactive::{OnnxGrounderConfig, OnnxOutputLayout, RemoteGrounderConfig};

#[derive(Debug, Parser)]
#[command(name = "axp-bench", about = "Local AXP 16x16 reactive benchmark suite")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run the fixed-window Skydive-style 16x16 reactive square-clicking benchmark
    Reactive {
        #[arg(long, value_enum, default_value_t = CliMode::All)]
        mode: CliMode,
        #[arg(long, default_value_t = 60)]
        duration_secs: u64,
        #[arg(long, default_value_t = 5)]
        warmup_hits: usize,
        #[arg(long, default_value_t = 1)]
        runs: usize,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Start the 16x16 visual benchmark UI backed by SquareEngine
    Gui {
        #[arg(long, default_value = "127.0.0.1:8787")]
        addr: SocketAddr,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Run live LLM-in-the-loop 60s Skydive comparison (axp-agent vs mcp-agent vs visual-agent)
    Llm {
        #[arg(long, value_enum, default_value_t = CliLlmMode::All)]
        mode: CliLlmMode,
        #[arg(long, default_value = "gemini-4-hydrogen")]
        model: String,
        #[arg(long, default_value = "GEMINI_API_KEY")]
        api_key_env: String,
        #[arg(long, default_value_t = 60)]
        duration_secs: u64,
        #[arg(long, default_value_t = 2)]
        warmup_hits: usize,
        #[arg(long, default_value_t = 50)]
        catalog_tools: usize,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        no_thinking: bool,
        #[arg(long, default_value_t = false)]
        json: bool,
        #[arg(long)]
        trace_out: Option<PathBuf>,
        #[arg(long)]
        html_out: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliGrounderKind::Grid)]
        grounder: CliGrounderKind,
        #[arg(long)]
        grounder_base_url: Option<String>,
        #[arg(long)]
        grounder_model: Option<String>,
        #[arg(long)]
        grounder_api_key_env: Option<String>,
        #[arg(long)]
        grounder_model_path: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliOnnxLayout::Yolov8)]
        grounder_onnx_layout: CliOnnxLayout,
        #[arg(long, default_value_t = 640)]
        grounder_input_width: u32,
        #[arg(long, default_value_t = 640)]
        grounder_input_height: u32,
        #[arg(long, default_value_t = 0.25)]
        grounder_confidence: f32,
    },
    /// Run OSWorld 2.1 semantic-control benchmark (axp-agent vs mcp-agent)
    Osworld {
        #[arg(long, value_enum, default_value_t = CliOsworldMode::All)]
        mode: CliOsworldMode,
        #[arg(long, default_value = "gemini-4-hydrogen")]
        model: String,
        #[arg(long, default_value = "GEMINI_API_KEY")]
        api_key_env: String,
        #[arg(long, default_value_t = 50)]
        catalog_tools: usize,
        #[arg(long, default_value_t = 8)]
        max_turns: usize,
        #[arg(long, default_value_t = 10)]
        tasks: usize,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        no_thinking: bool,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Run tiered System-0 / System-1 / System-2 escalation benchmark
    Tiered {
        #[arg(long, value_enum, default_value_t = CliTier1Kind::Local)]
        tier1: CliTier1Kind,
        #[arg(long, default_value_t = 60)]
        steps: usize,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, default_value_t = 0.65)]
        min_action_prob: f32,
        #[arg(long, default_value_t = 0.35)]
        max_escalate_prob: f32,
        #[arg(long, default_value = "gemini-4-hydrogen")]
        model: String,
        #[arg(long, default_value = "GEMINI_API_KEY")]
        api_key_env: String,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        no_thinking: bool,
        #[arg(long, default_value_t = false)]
        tier2_llm: bool,
        #[arg(long)]
        trajectory_out: Option<PathBuf>,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Browser benchmark harness (`R0`): supplier portal, manifest validation, and env probing
    Browser {
        #[command(subcommand)]
        action: BrowserAction,
    },
}

#[derive(Debug, Subcommand)]
enum BrowserAction {
    /// Start the resettable local supplier portal (`B01`-`B03`)
    Portal {
        #[arg(long, default_value = "127.0.0.1:8788")]
        addr: SocketAddr,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Validate a pinned browser benchmark manifest JSON file
    CheckManifest {
        #[arg(long, default_value = "browser/manifest.json")]
        path: PathBuf,
    },
    /// Probe baseline executable availability and cgroup v2 writability
    ProbeEnv {
        #[arg(long, default_value = "browser/manifest.json")]
        manifest: PathBuf,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Run a browser benchmark baseline against the local supplier portal
    Run {
        #[arg(long, default_value = "browser/manifest.json")]
        manifest: PathBuf,
        #[arg(long)]
        baseline: String,
        #[arg(long, default_value = "B01,B02,B03")]
        fixtures: String,
        #[arg(long)]
        repetitions: Option<usize>,
        #[arg(long)]
        warmups: Option<usize>,
        #[arg(long)]
        binary: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
        /// Fail closed if any trial runs without cgroup v2 isolation
        #[arg(long, default_value_t = false)]
        require_cgroup: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliMode {
    Native,
    AxpInproc,
    AxpUds,
    AxpUdsSse,
    AxpTcp,
    AxpTcpSse,
    McpHttp,
    All,
}

impl From<CliMode> for BenchMode {
    fn from(m: CliMode) -> Self {
        match m {
            CliMode::Native => Self::Native,
            CliMode::AxpInproc => Self::AxpInproc,
            CliMode::AxpUds => Self::AxpUds,
            CliMode::AxpUdsSse => Self::AxpUdsSse,
            CliMode::AxpTcp => Self::AxpTcp,
            CliMode::AxpTcpSse => Self::AxpTcpSse,
            CliMode::McpHttp => Self::McpHttp,
            CliMode::All => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliGrounderKind {
    Grid,
    Remote,
    Onnx,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliOnnxLayout {
    Yolov8,
    XyxyScore,
}

impl From<CliOnnxLayout> for OnnxOutputLayout {
    fn from(layout: CliOnnxLayout) -> Self {
        match layout {
            CliOnnxLayout::Yolov8 => Self::YoloV8,
            CliOnnxLayout::XyxyScore => Self::XyxyScore,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliLlmMode {
    AxpAgent,
    McpAgent,
    VisualAgent,
    AxpCuLocalVisual,
    DualSpeed,
    All,
}

impl From<CliLlmMode> for LlmMode {
    fn from(m: CliLlmMode) -> Self {
        match m {
            CliLlmMode::AxpAgent => Self::AxpAgent,
            CliLlmMode::McpAgent => Self::McpAgent,
            CliLlmMode::VisualAgent => Self::VisualAgent,
            CliLlmMode::AxpCuLocalVisual => Self::AxpCuLocalVisual,
            CliLlmMode::DualSpeed => Self::DualSpeed,
            CliLlmMode::All => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliOsworldMode {
    AxpAgent,
    McpAgent,
    All,
}

impl From<CliOsworldMode> for OsworldMode {
    fn from(m: CliOsworldMode) -> Self {
        match m {
            CliOsworldMode::AxpAgent => Self::AxpAgent,
            CliOsworldMode::McpAgent => Self::McpAgent,
            CliOsworldMode::All => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliTier1Kind {
    Local,
    Gemini,
    Remote,
}

impl From<CliTier1Kind> for Tier1Kind {
    fn from(k: CliTier1Kind) -> Self {
        match k {
            CliTier1Kind::Local => Self::Local,
            CliTier1Kind::Gemini => Self::Gemini,
            CliTier1Kind::Remote => Self::Remote,
        }
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let res = match cli.command {
        Commands::Reactive {
            mode,
            duration_secs,
            warmup_hits,
            runs,
            seed,
            json,
        } => {
            let cfg = ReactiveConfig {
                mode: mode.into(),
                duration_secs,
                warmup_hits,
                runs,
                seed,
                json,
            };
            run_reactive(&cfg).await.map(|_| ())
        }
        Commands::Gui { addr, seed } => {
            let engine = SquareEngine::new(seed);
            serve_gui(addr, engine).await
        }
        Commands::Llm {
            mode,
            model,
            api_key_env,
            duration_secs,
            warmup_hits,
            catalog_tools,
            seed,
            no_thinking,
            json,
            trace_out,
            html_out,
            grounder,
            grounder_base_url,
            grounder_model,
            grounder_api_key_env,
            grounder_model_path,
            grounder_onnx_layout,
            grounder_input_width,
            grounder_input_height,
            grounder_confidence,
        } => {
            let grounder_choice = match grounder {
                CliGrounderKind::Grid => GrounderChoice::Grid,
                CliGrounderKind::Remote => {
                    let Some(base_url) = grounder_base_url else {
                        eprintln!(
                            "Error: --grounder-base-url is required when --grounder remote is selected"
                        );
                        std::process::exit(2);
                    };
                    let g_model = grounder_model.unwrap_or_else(|| model.clone());
                    let mut rc = match RemoteGrounderConfig::new(base_url, g_model) {
                        Ok(cfg) => cfg,
                        Err(e) => {
                            eprintln!("Error: {e}");
                            std::process::exit(2);
                        }
                    };
                    if let Some(env_name) = grounder_api_key_env {
                        rc.api_key = std::env::var(&env_name).ok();
                    }
                    GrounderChoice::Remote(rc)
                }
                CliGrounderKind::Onnx => {
                    let Some(model_path) = grounder_model_path else {
                        eprintln!(
                            "Error: --grounder-model-path is required when --grounder onnx is selected"
                        );
                        std::process::exit(2);
                    };
                    GrounderChoice::Onnx(OnnxGrounderConfig {
                        model_path,
                        input_width: grounder_input_width,
                        input_height: grounder_input_height,
                        confidence_threshold: grounder_confidence,
                        output_layout: grounder_onnx_layout.into(),
                    })
                }
            };
            let cfg = LlmBenchConfig {
                mode: mode.into(),
                model,
                api_key_env,
                duration_secs,
                warmup_hits,
                catalog_tools,
                seed,
                no_thinking,
                json,
                trace_out,
                html_out,
                grounder: grounder_choice,
            };
            match run_llm_bench(&cfg).await {
                Ok(reports) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&reports).unwrap());
                    } else {
                        print_llm_table(&reports);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        Commands::Osworld {
            mode,
            model,
            api_key_env,
            catalog_tools,
            max_turns,
            tasks,
            no_thinking,
            json,
        } => {
            let cfg = OsworldBenchConfig {
                mode: mode.into(),
                model,
                api_key_env,
                catalog_tools,
                max_turns,
                tasks,
                no_thinking,
                json,
            };
            match run_osworld_bench(&cfg).await {
                Ok(reports) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&reports).unwrap());
                    } else {
                        print_osworld_table(&reports);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        Commands::Tiered {
            tier1,
            steps,
            seed,
            min_action_prob,
            max_escalate_prob,
            model,
            api_key_env,
            base_url,
            no_thinking,
            tier2_llm,
            trajectory_out,
            json,
        } => {
            let cfg = TieredBenchConfig {
                tier1: tier1.into(),
                steps,
                seed,
                min_action_prob,
                max_escalate_prob,
                model,
                api_key_env,
                base_url,
                no_thinking,
                tier2_llm,
                trajectory_out,
                json,
            };
            match run_tiered(&cfg).await {
                Ok(report) => {
                    if json {
                        match serde_json::to_string_pretty(&report) {
                            Ok(rendered) => {
                                println!("{rendered}");
                                Ok(())
                            }
                            Err(e) => Err(e.into()),
                        }
                    } else {
                        print_tiered_table(&report);
                        Ok(())
                    }
                }
                Err(e) => Err(e),
            }
        }
        Commands::Browser { action } => match action {
            BrowserAction::Portal { addr, seed } => serve_portal(addr, seed)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>),
            BrowserAction::CheckManifest { path } => match BrowserManifest::load(&path) {
                Ok(manifest) => {
                    println!(
                        "OK: {} (schema {}, {} fixtures, {} baselines)",
                        manifest.suite,
                        manifest.schema_version,
                        manifest.fixtures.len(),
                        manifest.baselines.len()
                    );
                    Ok(())
                }
                Err(e) => Err(Box::new(e) as Box<dyn std::error::Error + Send + Sync>),
            },
            BrowserAction::ProbeEnv { manifest, json } => match BrowserManifest::load(&manifest) {
                Ok(loaded) => {
                    let report = probe_environment(&loaded);
                    if json {
                        match serde_json::to_string_pretty(&report) {
                            Ok(rendered) => {
                                println!("{rendered}");
                                Ok(())
                            }
                            Err(e) => Err(e.into()),
                        }
                    } else {
                        println!(
                            "cgroup_v2_writable: {} ({})",
                            report.cgroup_v2_writable,
                            report
                                .cgroup_v2_parent
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| "none".to_owned())
                        );
                        for b in &report.baselines {
                            println!(
                                "baseline {:<22} binary={:<22} detected={:?} path={}",
                                b.id,
                                b.binary,
                                b.detected_status,
                                b.resolved_path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "-".to_owned())
                            );
                        }
                        Ok(())
                    }
                }
                Err(e) => Err(Box::new(e) as Box<dyn std::error::Error + Send + Sync>),
            },
            BrowserAction::Run {
                manifest,
                baseline,
                fixtures,
                repetitions,
                warmups,
                binary,
                out,
                require_cgroup,
            } => {
                run_browser_action(BrowserRunArgs {
                    manifest,
                    baseline,
                    fixtures,
                    repetitions,
                    warmups,
                    binary,
                    out,
                    require_cgroup,
                })
                .await
            }
        },
    };

    if let Err(e) = res {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

struct BrowserRunArgs {
    manifest: PathBuf,
    baseline: String,
    fixtures: String,
    repetitions: Option<usize>,
    warmups: Option<usize>,
    binary: Option<PathBuf>,
    out: PathBuf,
    require_cgroup: bool,
}

async fn run_browser_action(
    args: BrowserRunArgs,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let loaded = BrowserManifest::load(&args.manifest)?;
    let Some(spec) = loaded.baselines.iter().find(|b| b.id == args.baseline) else {
        return Err(format!(
            "baseline '{}' not found in {}",
            args.baseline,
            args.manifest.display()
        )
        .into());
    };
    let fixture_list: Vec<String> = args
        .fixtures
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let cfg = RunConfig {
        baseline: spec.id.clone(),
        fixtures: fixture_list,
        repetitions: args.repetitions.unwrap_or(loaded.policy.repetitions),
        warmups: args.warmups.unwrap_or(loaded.policy.warmups),
        seed: loaded.policy.seed,
        viewport_width: loaded.policy.viewport_width,
        viewport_height: loaded.policy.viewport_height,
        memory_cap_mib: loaded.policy.memory_cap_mib,
        binary_path: args.binary,
        out_path: args.out.clone(),
        timeout_ms: 30_000,
        require_cgroup: args.require_cgroup,
    };
    let adapter: Box<dyn BrowserAdapter> = match spec.id.as_str() {
        "google-chrome" | "chrome-headless-shell" => {
            Box::new(CdpAdapter::new(&spec.id, &spec.binary))
        }
        "axp-browser-core" => Box::new(AxpCoreAdapter::new(&spec.id, &spec.binary)),
        other => return Err(format!("no adapter implemented for baseline '{other}'").into()),
    };
    let records = run_browser_suite(&cfg, adapter.as_ref()).await?;
    let passed = records.iter().filter(|r| r.passed).count();
    println!(
        "wrote {} records to {} (passed={passed}/{})",
        records.len(),
        args.out.display(),
        records.len()
    );
    Ok(())
}
