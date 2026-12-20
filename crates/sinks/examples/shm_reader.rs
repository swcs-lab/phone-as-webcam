//! Read frames from the triple-buffered NV12 shared-memory publisher.
//!
//! Usage: `shm_reader [name] [seconds]` (defaults: `phone_as_webcam_nv12_v1`, 5 s).

use std::time::{
    Duration,
    Instant,
};

use phone_as_webcam_sinks::ShmFrameReader;

fn main() {
    let mut args = std::env::args().skip(1);
    let name = args
        .next()
        .unwrap_or_else(|| "phone_as_webcam_nv12_v1".to_owned());
    let seconds: u64 = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(5);
    let mut reader = match ShmFrameReader::open(&name) {
        Ok(reader) => reader,
        Err(error) => {
            eprintln!("[shm-reader] open '{name}' failed: {error}");
            std::process::exit(1);
        }
    };
    let layout = reader.layout();
    println!(
        "[shm-reader] opened '{name}' {}x{} NV12 (slot_size={} stride={})",
        layout.width, layout.height, layout.slot_size, layout.slot_stride
    );
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut buf = Vec::new();
    let mut frames = 0u64;
    let mut last_seq = 0u32;
    while Instant::now() < deadline {
        match reader.read_into(&mut buf) {
            Ok(Some(info)) => {
                frames += 1;
                last_seq = info.seq;
                let byte_sum: u64 = buf.iter().map(|&b| u64::from(b)).sum();
                if frames == 1 || frames.is_multiple_of(30) {
                    println!(
                        "[shm-reader] frame seq={} {}x{} bytes={} byte_sum={}",
                        info.seq,
                        info.width,
                        info.height,
                        buf.len(),
                        byte_sum
                    );
                }
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(error) => {
                eprintln!("[shm-reader] read error: {error}");
                std::process::exit(2);
            }
        }
    }
    println!("[shm-reader] frames_read={frames} last_seq={last_seq}");
    if frames == 0 {
        std::process::exit(3);
    }
}
