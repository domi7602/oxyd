#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod shared;

fn main() -> Result<(), &'static str> {
    // Supervisor fuer private Sitzungen bzw. Tor muss vor CEF-Initialisierung laufen.
    match shared::session::supervise() {
        Ok(Some(code)) => std::process::exit(code),
        Err(error) => {
            eprintln!("Oxyd: {error}");
            std::process::exit(1);
        }
        Ok(None) => {}
    }
    let _library = shared::load_cef();

    let args = cef::args::Args::new();
    let Some(cmd_line) = args.as_cmd_line() else {
        return Err("Failed to parse command line arguments");
    };

    // Die Agent-Steuerleitung (OXYD_AGENT_PORT / --agent-port) wird im
    // App-Callback on_before_command_line_processing gesetzt -- nur dort
    // landet der Switch in der echten CEF-Command-Line des Browser-Prozesses.
    shared::run_main(args.as_main_args(), &cmd_line);
    Ok(())
}
