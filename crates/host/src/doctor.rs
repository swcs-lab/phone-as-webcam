//! `phone-as-webcam doctor` diagnostics for the Windows virtual-camera stack.
//!
//! The doctor checks the OS build, installed Media Foundation virtual-camera
//! components, COM registration, cross-session IPC directory, per-user virtual
//! camera registration/visibility, and optional legacy `DirectShow` state. It
//! prints Flutter-style check lines and can attempt an unelevated repair of the
//! per-user camera registration with `--fix`.

use std::fmt::Write as _;

use crate::args::DoctorOptions;

const MF_VCAM_CLSID: &str = "{6D8E2A4C-1F5B-4A7E-9C3D-2B8F1E7A5C90}";
const LEGACY_DS_CLSID: &str = "{0F241BBE-9594-467C-8A75-FC7EB34C4E83}";
const DEFAULT_PROGRAM_FILES: &str = r"C:\Program Files";
const DEFAULT_SHM_DIR: &str = r"C:\ProgramData\phone-as-webcam\shm";
const VCAM_DIR_NAME: &str = "phone-as-webcam";
const VCAM_DLL_NAME: &str = "phone_as_webcam_mf_vcam.dll";
const VCAM_REGISTRAR_NAME: &str = "phone-as-webcam-vcam-mf.exe";
const VCAM_READER_NAME: &str = "mf-vcam-reader.exe";

/// Severity/state of one doctor check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoctorStatus {
    Ok,
    Warn,
    Fail,
    Info,
}

impl DoctorStatus {
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Ok => "[✓]",
            Self::Warn => "[!]",
            Self::Fail => "[✗]",
            Self::Info => "[i]",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Info => "info",
        }
    }
}

/// One doctor check line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    pub label: String,
    pub status: DoctorStatus,
    pub detail: String,
    pub fix: Option<String>,
    pub fixed: bool,
}

impl DoctorCheck {
    fn new(label: &str, status: DoctorStatus, detail: impl Into<String>) -> Self {
        Self {
            label: label.to_owned(),
            status,
            detail: detail.into(),
            fix: None,
            fixed: false,
        }
    }

    fn with_fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    fn repaired(mut self) -> Self {
        self.fixed = true;
        self
    }
}

/// Complete doctor report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    #[must_use]
    pub fn failures(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == DoctorStatus::Fail)
            .count()
    }

    #[must_use]
    pub fn warnings(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == DoctorStatus::Warn)
            .count()
    }

    #[must_use]
    pub fn all_ok(&self) -> bool {
        self.failures() == 0 && self.warnings() == 0
    }

    /// Flutter-style human-readable report.
    #[must_use]
    pub fn format_text(&self) -> String {
        let mut out = String::from("phone-as-webcam doctor\n\n");
        for check in &self.checks {
            let _ = writeln!(
                out,
                "{} {} — {}",
                check.status.symbol(),
                check.label,
                check.detail
            );
            if check.fixed {
                let _ = writeln!(out, "    repaired: the check passed after `--fix`.");
            }
            if let Some(fix) = &check.fix {
                let _ = writeln!(out, "    fix: {fix}");
            }
        }
        let failures = self.failures();
        let warnings = self.warnings();
        out.push('\n');
        if failures == 0 && warnings == 0 {
            out.push_str("No issues found.\n");
        } else {
            let _ = writeln!(
                out,
                "{failures} issue(s), {warnings} warning(s). Run `phone-as-webcam doctor --fix` to attempt the automatic per-user camera repair."
            );
        }
        out
    }

    /// Stable machine-readable JSON representation.
    #[must_use]
    pub fn format_json(&self) -> String {
        let mut out = String::from("{\"checks\":[");
        for (index, check) in self.checks.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"label\":\"{}\",\"status\":\"{}\",\"detail\":\"{}\",\"fix\":{},\"fixed\":{}}}",
                json_escape(&check.label),
                check.status.label(),
                json_escape(&check.detail),
                check.fix.as_deref().map_or_else(
                    || "null".to_owned(),
                    |fix| format!("\"{}\"", json_escape(fix))
                ),
                check.fixed
            );
        }
        out.push_str("]}");
        out
    }
}

fn json_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(escaped, "\\u{:04x}", u32::from(c));
            }
            c => escaped.push(c),
        }
    }
    escaped
}

/// Run the doctor and return the report. `fix` attempts the per-user virtual
/// camera re-registration when the camera is not visible.
#[must_use]
pub fn run_doctor(options: &DoctorOptions) -> DoctorReport {
    #[cfg(windows)]
    {
        windows_doctor(options.fix)
    }
    #[cfg(not(windows))]
    {
        let _ = options;
        DoctorReport {
            checks: vec![DoctorCheck::new(
                "Windows virtual camera stack",
                DoctorStatus::Info,
                "virtual-camera diagnostics are only available on Windows",
            )],
        }
    }
}

/// Run the doctor CLI, printing either text or JSON and returning an exit code.
#[must_use]
pub fn run_doctor_cli(options: &DoctorOptions) -> i32 {
    let report = run_doctor(options);
    if options.json {
        println!("{}", report.format_json());
    } else {
        print!("{}", report.format_text());
    }
    i32::from(report.failures() != 0)
}

#[cfg(windows)]
fn windows_doctor(fix: bool) -> DoctorReport {
    use std::path::Path;

    let mut checks = Vec::new();
    let program_files = program_files_dir();
    let vcam_dir = program_files.join(VCAM_DIR_NAME);
    let dll_path = vcam_dir.join(VCAM_DLL_NAME);
    let registrar = vcam_dir.join(VCAM_REGISTRAR_NAME);
    let reader = vcam_dir.join(VCAM_READER_NAME);
    let shm_dir = shm_dir();

    // 1. Windows build / MF virtual camera capability.
    let version = query_windows_version();
    match &version {
        Some((build, display)) => {
            if *build >= 22_000 {
                checks.push(DoctorCheck::new(
                    "Windows build",
                    DoctorStatus::Ok,
                    format!(
                        "Windows 11 build {build}{} — Media Foundation virtual cameras supported",
                        display.as_deref().map_or_else(String::new, |v| format!(" ({v})"))
                    ),
                ));
            } else {
                checks.push(
                    DoctorCheck::new(
                        "Windows build",
                        DoctorStatus::Warn,
                        format!(
                            "build {build} — Media Foundation virtual cameras require build 22000+ (Windows 11); use the legacy DirectShow camera on Windows 10"
                        ),
                    )
                    .with_fix(
                        "Register the legacy DirectShow camera with sinks\\win-vcam\\register.ps1 (per-user, no admin).",
                    ),
                );
            }
        }
        None => checks.push(
            DoctorCheck::new(
                "Windows build",
                DoctorStatus::Warn,
                "could not read the Windows build from the registry",
            )
            .with_fix("Run `reg query \"HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\" /v CurrentBuildNumber` to inspect the build."),
        ),
    }

    // 2. Installed files.
    let files_present = dll_path.is_file() && registrar.is_file() && reader.is_file();
    if files_present {
        checks.push(DoctorCheck::new(
            "Virtual camera files",
            DoctorStatus::Ok,
            format!("installed in {}", vcam_dir.display()),
        ));
    } else {
        let mut missing = Vec::new();
        for (path, name) in [
            (&dll_path, VCAM_DLL_NAME),
            (&registrar, VCAM_REGISTRAR_NAME),
            (&reader, VCAM_READER_NAME),
        ] {
            if !path.is_file() {
                missing.push(name);
            }
        }
        checks.push(
            DoctorCheck::new(
                "Virtual camera files",
                DoctorStatus::Fail,
                format!(
                    "missing in {}: {}",
                    vcam_dir.display(),
                    missing.join(", ")
                ),
            )
            .with_fix(
                "Build and register the Media Foundation virtual camera as Administrator:\n         powershell -ExecutionPolicy Bypass -File sinks\\win-vcam-mf\\register.ps1",
            ),
        );
    }

    // 3. COM registration in HKLM under the source CLSID.
    let com_key = format!(r"HKLM\Software\Classes\CLSID\{MF_VCAM_CLSID}\InprocServer32");
    let com_path = reg_query_default(&com_key);
    let com_ok = com_path.as_deref().is_some_and(|path| {
        paths_equal_ignore_case(Path::new(path), &dll_path) && dll_path.is_file()
    });
    if com_ok {
        checks.push(DoctorCheck::new(
            "COM registration",
            DoctorStatus::Ok,
            format!(
                "present — {}",
                com_path.as_deref().unwrap_or(DEFAULT_PROGRAM_FILES)
            ),
        ));
    } else if let Some(path) = &com_path {
        checks.push(
            DoctorCheck::new(
                "COM registration",
                DoctorStatus::Fail,
                format!("points to a missing or unexpected DLL: {path}"),
            )
            .with_fix(
                "Re-run the elevated virtual-camera registration (sinks\\win-vcam-mf\\register.ps1) as Administrator.",
            ),
        );
    } else {
        checks.push(
            DoctorCheck::new(
                "COM registration",
                DoctorStatus::Fail,
                "CLSID InprocServer32 is not registered under HKLM",
            )
            .with_fix(
                "Run sinks\\win-vcam-mf\\register.ps1 once as Administrator (installs the DLL + COM class under Program Files).",
            ),
        );
    }

    // 4. Cross-session IPC directory.
    if shm_dir.is_dir() {
        let probe = shm_dir.join(format!(
            "phone-as-webcam-doctor-probe-{}.tmp",
            std::process::id()
        ));
        let writable = std::fs::write(&probe, b"probe").is_ok();
        if writable {
            let _ = std::fs::remove_file(&probe);
            checks.push(DoctorCheck::new(
                "Cross-session IPC directory",
                DoctorStatus::Ok,
                format!("{} (present and writable)", shm_dir.display()),
            ));
        } else {
            checks.push(
                DoctorCheck::new(
                    "Cross-session IPC directory",
                    DoctorStatus::Fail,
                    format!("{} exists but is not writable by this user", shm_dir.display()),
                )
                .with_fix(
                    "Run sinks\\win-vcam-mf\\register.ps1 as Administrator to recreate the IPC directory ACLs.",
                ),
            );
        }
    } else {
        checks.push(
            DoctorCheck::new(
                "Cross-session IPC directory",
                DoctorStatus::Fail,
                format!("{} does not exist", shm_dir.display()),
            )
            .with_fix(
                "Run sinks\\win-vcam-mf\\register.ps1 as Administrator to create the IPC directory.",
            ),
        );
    }

    // 5. Per-user virtual-camera registration/visibility via the installed registrar.
    let status_output = if registrar.is_file() {
        run_program(&registrar, &["status"])
    } else {
        None
    };
    let mut visible = status_output
        .as_deref()
        .is_some_and(output_has_visible_camera);
    if files_present && !visible {
        if fix && registrar.is_file() {
            let first = run_program(&registrar, &["register-camera"]);
            if first.as_deref().is_some_and(output_success) {
                if let Some(output) = run_program(&registrar, &["status"]) {
                    visible = output_has_visible_camera(&output);
                }
            }
            if !visible {
                let _ = run_program(&registrar, &["unregister-camera"]);
                let _ = run_program(&registrar, &["register-camera"]);
                if let Some(output) = run_program(&registrar, &["status"]) {
                    visible = output_has_visible_camera(&output);
                }
            }
            if visible {
                checks.push(
                    DoctorCheck::new(
                        "Per-user virtual camera registration",
                        DoctorStatus::Ok,
                        "phone-as-webcam (Windows Virtual Camera) visible — re-registered by --fix",
                    )
                    .repaired(),
                );
            } else {
                checks.push(
                    DoctorCheck::new(
                        "Per-user virtual camera registration",
                        DoctorStatus::Fail,
                        "phone-as-webcam (Windows Virtual Camera) is not visible after re-registration",
                    )
                    .with_fix(
                        "Close camera apps (Discord/Camera/OBS), reboot Windows, then run `phone-as-webcam-vcam-mf.exe register-camera`; check the Microsoft-Windows-MF-FrameServer event log for errors.",
                    ),
                );
            }
        } else {
            checks.push(
                DoctorCheck::new(
                    "Per-user virtual camera registration",
                    DoctorStatus::Fail,
                    "phone-as-webcam (Windows Virtual Camera) is not visible to Media Foundation",
                )
                .with_fix(
                    "Run `phone-as-webcam doctor --fix` (or `phone-as-webcam-vcam-mf.exe register-camera` as this user); the camera registration is per-user and does not need Administrator.",
                ),
            );
        }
    } else if files_present && visible {
        checks.push(DoctorCheck::new(
            "Per-user virtual camera registration",
            DoctorStatus::Ok,
            "phone-as-webcam (Windows Virtual Camera) visible to Media Foundation",
        ));
    } else {
        checks.push(DoctorCheck::new(
            "Per-user virtual camera registration",
            DoctorStatus::Info,
            "skipped: virtual-camera components are not installed",
        ));
    }

    // 6. Legacy DirectShow fallback state (optional; duplicate entries warning).
    let legacy_registered =
        reg_key_exists(&format!(r"HKCU\Software\Classes\CLSID\{LEGACY_DS_CLSID}"))
            || reg_key_exists(&format!(r"HKLM\Software\Classes\CLSID\{LEGACY_DS_CLSID}"));
    if legacy_registered && visible {
        checks.push(
            DoctorCheck::new(
                "Legacy DirectShow camera",
                DoctorStatus::Warn,
                "both Media Foundation and legacy DirectShow cameras are registered; apps may show two phone-as-webcam entries",
            )
            .with_fix(
                "If you only need the Media Foundation camera, remove the legacy filter with sinks\\win-vcam\\unregister.ps1.",
            ),
        );
    } else if legacy_registered {
        checks.push(DoctorCheck::new(
            "Legacy DirectShow camera",
            DoctorStatus::Info,
            "legacy DirectShow filter registered (phone-as-webcam Virtual Camera)",
        ));
    } else {
        checks.push(DoctorCheck::new(
            "Legacy DirectShow camera",
            DoctorStatus::Ok,
            "not registered (optional fallback)",
        ));
    }

    DoctorReport { checks }
}

#[cfg(windows)]
fn program_files_dir() -> std::path::PathBuf {
    use std::path::PathBuf;
    for key in ["ProgramW6432", "ProgramFiles"] {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
    }
    PathBuf::from(DEFAULT_PROGRAM_FILES)
}

#[cfg(windows)]
fn shm_dir() -> std::path::PathBuf {
    use std::path::PathBuf;
    if let Some(value) = std::env::var_os("PHONE_AS_WEBCAM_CROSS_SHM_DIR") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    PathBuf::from(DEFAULT_SHM_DIR)
}

#[cfg(windows)]
fn hidden_command(program: &std::ffi::OsStr) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    let _ = cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(windows)]
fn run_program(program: &std::path::Path, args: &[&str]) -> Option<String> {
    let mut cmd = hidden_command(program.as_os_str());
    cmd.args(args);
    let output = cmd.output().ok()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Some(text)
}

#[cfg(windows)]
fn run_reg(args: &[&str]) -> Option<String> {
    let mut cmd = hidden_command(std::ffi::OsStr::new("reg"));
    cmd.args(args);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(windows)]
fn reg_query_default(key: &str) -> Option<String> {
    let output = run_reg(&["query", key, "/ve"])?;
    parse_reg_after(&output, "REG_SZ")
}

#[cfg(windows)]
fn reg_key_exists(key: &str) -> bool {
    let mut cmd = hidden_command(std::ffi::OsStr::new("reg"));
    cmd.args(["query", key]);
    cmd.output().is_ok_and(|output| output.status.success())
}

#[cfg(windows)]
fn reg_query_value(key: &str, value: &str) -> Option<String> {
    let output = run_reg(&["query", key, "/v", value])?;
    parse_reg_after(&output, "REG_SZ")
}

#[cfg(windows)]
fn query_windows_version() -> Option<(u32, Option<String>)> {
    let key = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build_text = reg_query_value(key, "CurrentBuildNumber")
        .or_else(|| reg_query_value(key, "CurrentBuild"))?;
    let build = build_text.trim().parse::<u32>().ok()?;
    let display = reg_query_value(key, "DisplayVersion");
    Some((build, display))
}

#[cfg(windows)]
fn paths_equal_ignore_case(left: &std::path::Path, right: &std::path::Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

#[cfg(windows)]
fn output_has_visible_camera(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.contains("phone-as-webcam MF virtual camera visible: YES"))
}

#[cfg(windows)]
fn output_success(output: &str) -> bool {
    output.contains("Virtual camera started") || output.contains("visible: YES")
}

/// Parse the data column of a `reg query` line for a given value type.
fn parse_reg_after(output: &str, type_tag: &str) -> Option<String> {
    for line in output.lines() {
        if let Some((_, value)) = line.split_once(type_tag) {
            let stripped = value.trim();
            if !stripped.is_empty() {
                return Some(stripped.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reg_after_handles_default_and_named_values() {
        let default_output = "\r\nHKEY_LOCAL_MACHINE\\Software\\Classes\\CLSID\\{X}\\InprocServer32\r\n    (Default)    REG_SZ    C:\\Program Files\\phone-as-webcam\\phone_as_webcam_mf_vcam.dll\r\n\r\n";
        assert_eq!(
            parse_reg_after(default_output, "REG_SZ").as_deref(),
            Some(r"C:\Program Files\phone-as-webcam\phone_as_webcam_mf_vcam.dll")
        );
        let named = "    CurrentBuildNumber    REG_SZ    26100\r\n";
        assert_eq!(parse_reg_after(named, "REG_SZ").as_deref(), Some("26100"));
        assert!(parse_reg_after("garbage", "REG_SZ").is_none());
    }

    #[test]
    fn report_formatting_and_status_counts() {
        let report = DoctorReport {
            checks: vec![
                DoctorCheck::new("Windows build", DoctorStatus::Ok, "Windows 11 build 26100"),
                DoctorCheck::new("COM registration", DoctorStatus::Fail, "missing")
                    .with_fix("run register.ps1"),
                DoctorCheck::new("Legacy DirectShow camera", DoctorStatus::Warn, "registered")
                    .with_fix("unregister legacy"),
            ],
        };
        assert_eq!(report.failures(), 1);
        assert_eq!(report.warnings(), 1);
        assert!(!report.all_ok());
        let text = report.format_text();
        assert!(text.contains("[✓] Windows build — Windows 11 build 26100"));
        assert!(text.contains("[✗] COM registration — missing"));
        assert!(text.contains("fix: run register.ps1"));
        assert!(text.contains("1 issue(s), 1 warning(s)"));
    }

    #[test]
    fn clean_report_formats_no_issues() {
        let report = DoctorReport {
            checks: vec![DoctorCheck::new("All good", DoctorStatus::Ok, "yes")],
        };
        assert!(report.all_ok());
        assert!(report.format_text().contains("No issues found."));
        assert_eq!(
            report.format_json(),
            r#"{"checks":[{"label":"All good","status":"ok","detail":"yes","fix":null,"fixed":false}]}"#
        );
    }

    #[test]
    fn json_escape_escapes_quotes_and_controls() {
        assert_eq!(json_escape("a\"b\\c\n"), "a\\\"b\\\\c\\n");
    }
}
