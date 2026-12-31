//! `simrig-plugin-vrs`: the adapter of the VRS plugin (runs with the app).

use std::process::ExitCode;
use std::sync::Arc;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

fn main() -> ExitCode {
    // Ctrl+C and a logout reach the adapter together with the app. Stopped in the middle of an
    // operation, it would leave the base locked for every program. It ends by itself when the app is
    // gone, so it only has to survive the signal: a flag that nobody reads does that.
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        if let Err(e) = signal_hook::flag::register(signal, Arc::default()) {
            eprintln!("signal {signal} is not handled: {e}");
        }
    }
    simrig_plugin_sdk::run(simrig_plugin_vrs::adapter::VrsAdapter::from_args())
}
