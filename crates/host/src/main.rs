use std::process::ExitCode;

use phone_as_webcam_host::{
    parse_cli,
    run_audio_devices,
    run_discover,
    run_session,
    CliCommand,
    HostError,
    HELP,
};

fn failure_exit(err: &HostError) -> ExitCode {
    eprintln!("[host] error: {err}");
    if matches!(err, HostError::Interrupted) {
        ExitCode::from(130)
    } else {
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    if let Err(err) = phone_as_webcam_host::install_ctrl_c_handler() {
        eprintln!("[host] warning: failed to install Ctrl-C handler: {err}");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_cli(args) {
        Ok(CliCommand::Help) => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(CliCommand::ListAudioDevices) => match run_audio_devices() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => failure_exit(&err),
        },
        Ok(CliCommand::Doctor(options)) => {
            let code = phone_as_webcam_host::run_doctor_cli(&options);
            ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1))
        }
        Ok(CliCommand::Direct(cfg)) => match run_session(&cfg) {
            Ok(_) => ExitCode::SUCCESS,
            Err(err) => failure_exit(&err),
        },
        Ok(CliCommand::Discover(cfg)) => match run_discover(&cfg) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => failure_exit(&err),
        },
        Err(err) => {
            eprintln!("[host] argument error: {err}\n");
            eprint!("{HELP}");
            ExitCode::from(2)
        }
    }
}
