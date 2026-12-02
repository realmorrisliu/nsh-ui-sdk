use std::io;
use std::process::ExitCode;

use nsh_agent_mcp::{BridgeConfig, CliAction, McpBridge, parse_cli_args};

const HELP_TEXT: &str = "\
nsh-agent-mcp — Universal MCP stdio-to-Unix-socket bridge for nsh-agent/0.3 apps

USAGE:
  nsh-agent-mcp [--socket <PATH> | --app <PRESET>] [--timeout-ms <MS>]

OPTIONS:
  --socket <PATH>      Explicit nsh-agent/0.3 Unix domain socket path
  --app <PRESET>       Preset socket lookup (supported: m3)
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
        CliAction::Run {
            socket_path,
            timeout,
        } => {
            let mut bridge = McpBridge::new(BridgeConfig::new(socket_path).with_timeout(timeout));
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
