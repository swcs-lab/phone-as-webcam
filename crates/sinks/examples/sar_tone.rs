//! Feed clean-room SAR recording endpoints with test tones for manual or
//! automated end-to-end verification (FR-005A.12).
//!
//! `cargo run -p phone-as-webcam-sinks --example sar_tone -- <seconds> [endpoints] [mute_after_seconds]`
//!
//! Creates `P.A.W: SAR Test A/B/...` endpoints, pushes 440/880/1320/1760 Hz
//! tones at 48 kHz mono PCM16, and (optionally) silences all endpoints except A
//! after `mute_after_seconds` to check independent mute.

use std::{
    f64::consts::PI,
    fmt::Write as _,
    sync::mpsc,
    thread,
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_media::PcmQueue;
use phone_as_webcam_sinks::{
    SarEndpoint,
    SarEndpointConfig,
    SAR_PERIOD_FRAMES,
    SAR_SAMPLE_RATE,
};

const FREQUENCIES: [f64; 4] = [440.0, 880.0, 1320.0, 1760.0];

#[allow(clippy::cast_possible_truncation)]
fn tone_sample(phase: f64) -> i16 {
    // Scaled to +/-8000, well inside i16; round then truncate.
    (phase.sin() * 8000.0).round() as i16
}

fn start_endpoints(count: usize) -> Vec<(SarEndpoint, PcmQueue)> {
    let (tx, rx) = mpsc::channel::<SarEndpoint>();
    let mut queues = Vec::with_capacity(count);
    for index in 0..count {
        let queue = PcmQueue::new(usize::try_from(SAR_SAMPLE_RATE).unwrap_or(48_000) * 2);
        let letter = char::from(b'A' + u8::try_from(index).unwrap_or(0));
        let name = format!("SAR Test {letter}");
        let identity = format!("sar-tone-{index}-{}", std::process::id());
        let config = SarEndpointConfig::for_device(&name, identity.as_bytes(), 0);
        match SarEndpoint::start(config, queue.clone()) {
            Ok(endpoint) => {
                if tx.send(endpoint).is_err() {
                    eprintln!("failed to hand off SAR endpoint");
                    std::process::exit(1);
                }
                queues.push(queue);
            }
            Err(err) => {
                eprintln!("start SAR endpoint {index} failed: {err}");
                std::process::exit(1);
            }
        }
    }
    let endpoints: Vec<SarEndpoint> = rx.try_iter().collect();
    if endpoints.len() != count {
        eprintln!("failed to collect SAR endpoints");
        std::process::exit(1);
    }
    endpoints.into_iter().zip(queues).collect()
}

fn status_line(elapsed: Duration, endpoints: &[SarEndpoint]) -> String {
    let mut line = format!("t={:.1}s", elapsed.as_secs_f64());
    for (index, endpoint) in endpoints.iter().enumerate() {
        let s = endpoint.status();
        let _ = write!(
            line,
            " | ep{index}: created={} run={} ch={} buf={} periods={} underruns={} events={}",
            s.endpoint_created,
            s.stream_running,
            s.active_channels,
            s.buffer_size,
            s.periods_fed,
            s.underrun_periods,
            s.notification_events
        );
    }
    line
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let seconds: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(15);
    let endpoint_count: usize = args
        .get(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .clamp(1, 4);
    let mute_after: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);

    let pairs = start_endpoints(endpoint_count);
    let (endpoints, queues): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    println!("READY endpoints={endpoint_count} duration={seconds}s mute_after={mute_after}s");

    let mut phases = vec![0.0f64; endpoint_count];
    let start = Instant::now();
    let total = Duration::from_secs(seconds);
    let period = Duration::from_millis(10);
    let mut next_tick = Duration::ZERO;
    let mut last_status = Duration::ZERO;
    let frames = usize::try_from(SAR_PERIOD_FRAMES).unwrap_or(480);
    let sample_rate = f64::from(SAR_SAMPLE_RATE);

    while start.elapsed() < total {
        let elapsed = start.elapsed();
        if elapsed >= next_tick {
            let mut samples = vec![0i16; frames];
            for (index, queue) in queues.iter().enumerate() {
                let muted =
                    mute_after > 0 && index > 0 && elapsed >= Duration::from_secs(mute_after);
                if muted {
                    samples.fill(0);
                } else {
                    let freq = FREQUENCIES.get(index).copied().unwrap_or(440.0);
                    for sample in &mut samples {
                        *sample = tone_sample(phases[index]);
                        phases[index] += 2.0 * PI * freq / sample_rate;
                        if phases[index] > 2.0 * PI {
                            phases[index] -= 2.0 * PI;
                        }
                    }
                }
                let _ = queue.push_samples(&samples);
            }
            next_tick += period;
            if elapsed > next_tick + period.saturating_mul(50) {
                next_tick = elapsed + period;
            }
            if elapsed >= last_status + Duration::from_secs(2) {
                last_status = elapsed;
                println!("{}", status_line(elapsed, &endpoints));
            }
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }

    for (index, endpoint) in endpoints.into_iter().enumerate() {
        let s = endpoint.status();
        println!(
            "FINAL ep{index}: created={} run={} ch={} buf={} periods={} underruns={} events={} error={:?}",
            s.endpoint_created,
            s.stream_running,
            s.active_channels,
            s.buffer_size,
            s.periods_fed,
            s.underrun_periods,
            s.notification_events,
            s.last_error
        );
        if let Err(err) = endpoint.shutdown() {
            eprintln!("shutdown SAR endpoint {index} failed: {err}");
            std::process::exit(1);
        }
    }
    println!("DONE");
}
