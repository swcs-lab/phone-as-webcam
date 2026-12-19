//! Desktop entry point for the `phone-as-webcam` nsh GUI.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(target_os = "windows")]
fn main() -> impl std::process::Termination {
    init_logging();
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<phone_as_webcam_ui::App>()),
        platform::AppOptions {
            title: phone_as_webcam_ui::APP_TITLE.to_owned(),
            app_id: "dev.phoneaswebcam.ui".to_owned(),
            size: (1120, 800),
            ..Default::default()
        },
    )
}

/// Preferred log file path: `%LOCALAPPDATA%\phone-as-webcam\phone-as-webcam-ui.log`
/// when `LOCALAPPDATA` is set and the directory can be created.
#[cfg(target_os = "windows")]
fn local_log_path() -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let dir = std::path::PathBuf::from(local).join("phone-as-webcam");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("phone-as-webcam-ui.log"))
}

/// Sends `log` output to the preferred log file in append mode, falling back to
/// `phone-as-webcam-ui.log` in the working directory, then to stderr.
#[cfg(target_os = "windows")]
fn init_logging() {
    let mut builder = env_logger::Builder::new();
    builder.filter_level(log::LevelFilter::Info);
    let open = |path: std::path::PathBuf| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
    };
    let file = local_log_path()
        .and_then(open)
        .or_else(|| open("phone-as-webcam-ui.log".into()));
    if let Some(file) = file {
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    let _ = builder.try_init();
}

#[cfg(not(target_os = "windows"))]
compile_error!("phone-as-webcam-ui currently targets Windows (nsh-platform-windows 0.10).");
