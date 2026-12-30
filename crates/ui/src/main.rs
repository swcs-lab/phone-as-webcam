//! Desktop entry point for the `phone-as-webcam` nsh GUI.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

/// P.A.W. theme tokens, fonts and window icon for the nsh runtime.
const BRAND_THEME: &str = include_str!("../assets/brand-theme.json");
const FONT_SPACE_GROTESK_MEDIUM: &[u8] =
    include_bytes!("../../../brand/fonts/SpaceGrotesk-Medium.ttf");
const FONT_SPACE_GROTESK_BOLD: &[u8] = include_bytes!("../../../brand/fonts/SpaceGrotesk-Bold.ttf");
const FONT_JETBRAINS_MONO_MEDIUM: &[u8] =
    include_bytes!("../../../brand/fonts/JetBrainsMono-Medium.ttf");
const FONT_JETBRAINS_MONO_SEMIBOLD: &[u8] =
    include_bytes!("../../../brand/fonts/JetBrainsMono-SemiBold.ttf");
const APP_ICON: &[u8] = include_bytes!("../assets/app.ico");

#[cfg(target_os = "windows")]
fn main() -> impl std::process::Termination {
    init_logging();
    let theme = match nsh_base::Theme::from_json(BRAND_THEME) {
        Ok(theme) => theme,
        Err(error) => {
            log::warn!("brand theme could not be parsed, using the default theme: {error}");
            nsh_base::Theme::default()
        }
    };
    let root = platform::Root::of::<phone_as_webcam_ui::App>()
        .tokens(theme.into())
        .font(FONT_SPACE_GROTESK_MEDIUM)
        .font(FONT_SPACE_GROTESK_BOLD)
        .font(FONT_JETBRAINS_MONO_MEDIUM)
        .font(FONT_JETBRAINS_MONO_SEMIBOLD)
        .appearance(platform::Appearance::Light);
    platform::run_app(
        platform::AppSource::Rust(root),
        platform::AppOptions {
            title: phone_as_webcam_ui::APP_TITLE.to_owned(),
            app_id: "dev.phoneaswebcam.ui".to_owned(),
            size: (1120, 800),
            icon: materialize_app_icon(),
            appearance: platform::Appearance::Light,
            // A second launch forwards to the running instance and fires
            // `reopen`, which shows/focuses the existing window.
            single_instance: true,
            ..Default::default()
        },
    )
}

/// `%LOCALAPPDATA%\phone-as-webcam` when `LOCALAPPDATA` is set and creatable.
#[cfg(target_os = "windows")]
fn local_app_dir() -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let dir = std::path::PathBuf::from(local).join("phone-as-webcam");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Preferred log file path: `%LOCALAPPDATA%\phone-as-webcam\phone-as-webcam-ui.log`.
#[cfg(target_os = "windows")]
fn local_log_path() -> Option<std::path::PathBuf> {
    Some(local_app_dir()?.join("phone-as-webcam-ui.log"))
}

/// nsh takes the window/taskbar icon as an `.ico` path; write the embedded
/// P.A.W. icon into the app data folder so window, taskbar and notifications
/// carry the brand mark even when the executable itself has no embedded icon.
#[cfg(target_os = "windows")]
fn materialize_app_icon() -> Option<std::path::PathBuf> {
    let path = local_app_dir()?.join("phone-as-webcam.ico");
    if std::fs::read(&path).ok().as_deref() != Some(APP_ICON) {
        if let Err(error) = std::fs::write(&path, APP_ICON) {
            log::warn!("could not write app icon {}: {error}", path.display());
            return None;
        }
    }
    Some(path)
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
