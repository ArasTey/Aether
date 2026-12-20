//! The standalone engine process the Android Auto check runs for each connection method.
//!
//! The engine keeps its settings in process-wide statics, so candidates cannot share one
//! process. `android/build-engine.sh` ships this helper as `libaether_engine.so` beside the
//! app's other native libraries, and `auto_check` gives each child its own environment,
//! identity files and SOCKS port.

#[cfg(target_os = "android")]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    use std::time::Duration;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Error: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(aether::run_with(args));
    runtime.shutdown_timeout(Duration::from_secs(2));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {}", error.detail());
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "android"))]
fn main() -> std::process::ExitCode {
    eprintln!("aether-engine is the Android Auto check helper.");
    std::process::ExitCode::from(2)
}
