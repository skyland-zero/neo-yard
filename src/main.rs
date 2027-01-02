//! Native desktop entry point for Neo Yard (pure Rust, zero QuickJS).

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::init();
    let show_fps = std::env::args().any(|a| a == "--fps");
    let result = platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<neo_yard::App>()),
        platform::AppOptions {
            title: "Yard".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: "com.skyland.neoyard.app".to_owned(),
            size: (1280, 800),
            fps: show_fps,
            ..Default::default()
        },
    );
    neo_yard::shutdown_background_services();
    result
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("Neo Yard desktop binary runs on Windows, macOS, or Linux.");
