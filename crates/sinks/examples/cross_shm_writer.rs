//! Synthetic cross-session SHM publisher for testing the Media Foundation
//! virtual camera without a phone:
//!
//! `cargo run -p phone-as-webcam-sinks --example cross_shm_writer -- C:\ProgramData\phone-as-webcam\shm phone_as_webcam_nv12_v1 10 1280 720`
//!
//! Publishes NV12 frames at ~30 fps with a moving bright bar and changing
//! luma so consumers can verify live, changing frames.

use std::{
    path::PathBuf,
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_sinks::CrossSessionShmPublisher;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 6 {
        eprintln!("usage: cross_shm_writer <dir> <name> <seconds> <width> <height>");
        std::process::exit(2);
    }
    let dir = PathBuf::from(&args[1]);
    let name = &args[2];
    let seconds: u64 = args[3].parse().unwrap_or(5);
    let width: u32 = args[4].parse().unwrap_or(1280);
    let height: u32 = args[5].parse().unwrap_or(720);
    let mut publisher = match CrossSessionShmPublisher::create(&dir, name, width, height) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("create failed: {e}");
            std::process::exit(1);
        }
    };
    let y_size = (width * height) as usize;
    let mut frame = vec![0u8; y_size + y_size / 2];
    for px in &mut frame[y_size..] {
        *px = 128;
    }
    let start = Instant::now();
    let mut seq = 0u32;
    while start.elapsed() < Duration::from_secs(seconds) {
        let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let bar_y = u32::try_from(((elapsed_ms * 180) / 1000) % u64::from(height)).unwrap_or(0);
        for y in 0..height {
            let base = if y.abs_diff(bar_y) < height / 12 {
                230u8
            } else if y < height / 2 {
                60u8
            } else {
                110u8
            };
            let row = &mut frame[(y * width) as usize..((y + 1) * width) as usize];
            for (x, pixel) in row.iter_mut().enumerate() {
                let stripe = u8::try_from((x / 64 + seq as usize) % 3).unwrap_or(0) * 12;
                *pixel = base.saturating_add(stripe);
            }
        }
        match publisher.publish_nv12(&frame) {
            Ok(seq_out) => {
                seq = seq_out;
                if seq == 1 || seq.is_multiple_of(30) {
                    println!("published seq={seq} {width}x{height}");
                }
            }
            Err(e) => {
                eprintln!("publish failed: {e}");
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(33));
    }
}
