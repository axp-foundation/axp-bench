use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use axp_bench::adapters::gui::serve_gui;
use axp_bench::engine::SquareEngine;
use axp_bench::llm::{LlmBenchConfig, LlmMode, print_llm_table, run_llm_bench};
use axp_bench::osworld::{OsworldBenchConfig, OsworldMode, print_osworld_table, run_osworld_bench};
use axp_bench::runner::{BenchMode, ReactiveConfig, run_reactive};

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
        } => {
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
    };

    if let Err(e) = res {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}
