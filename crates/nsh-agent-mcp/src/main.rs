#![forbid(unsafe_code)]

use std::io;
use std::process::ExitCode;

use nsh_agent_mcp::{BridgeConfig, CliAction, McpBridge, list_live_sockets_in, parse_cli_args};

const HELP_TEXT: &str = "\
nsh-agent-mcp — Universal MCP stdio-to-Unix-socket bridge for nsh-agent/0.3 apps

USAGE:
  nsh-agent-mcp [--socket <PATH> | --app <NAME>] [--socket-dir <DIR>] [--timeout-ms <MS>]
  nsh-agent-mcp --list [--socket-dir <DIR>]

OPTIONS:
  --socket <PATH>      Explicit nsh-agent/0.3 Unix domain socket path
  --app <NAME>         Discover live socket by app name in socket directory
  --socket-dir <DIR>   Override socket discovery directory (default: per-user runtime dir)
  --list               List live discovered nsh-agent/0.3 sockets as JSON and exit
  --timeout-ms <MS>    Per-call IPC timeout in milliseconds (default: 10000)
  -h, --help           Show this help message
  -V, --version        Show version
";

fn main() -> ExitCode {
    let action = match parse_cli_args(std::env::args().skip(1)) {
        Ok(action) => action,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help => {
            print!("{HELP_TEXT}");
            ExitCode::SUCCESS
        }
        CliAction::Version => {
            println!("nsh-agent-mcp {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        CliAction::List { discovery_dir } => {
            let sockets = list_live_sockets_in(&discovery_dir);
            match serde_json::to_string_pretty(&sockets) {
                Ok(out) => {
                    println!("{out}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("nsh-agent-mcp failed to serialize sockets: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        CliAction::Run {
            socket_path,
            timeout,
            app_selector,
            discovery_dir,
        } => {
            let mut config = BridgeConfig::new(socket_path).with_timeout(timeout);
            if let Some((app, dir)) = app_selector {
                config = config.with_app_selector(app, dir);
            } else if let Some(dir) = discovery_dir {
                config = config.with_discovery_dir(dir);
            }
            let mut bridge = McpBridge::new(config);
            let stdin = io::stdin();
            let stdout = io::stdout();
            let mut reader = stdin.lock();
            let mut writer = stdout.lock();
            if let Err(err) = bridge.run_stdio(&mut reader, &mut writer) {
                eprintln!("nsh-agent-mcp stdio error: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
    }
}
