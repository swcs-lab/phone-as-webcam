//! Capture output writer: `stream_raw.bin`, per-frame files and `summary.txt`.
//!
//! All output is written incrementally so capture memory stays bounded.

use std::{
    fs::{
        self,
        File,
    },
    io::{
        self,
        BufWriter,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
};

use phone_as_webcam_proto::Frame;

/// Name of the raw concatenated RX byte stream file.
pub const STREAM_RAW_FILE: &str = "stream_raw.bin";
/// Name of the human-readable per-frame log / summary file.
pub const SUMMARY_FILE: &str = "summary.txt";

/// Sanitized, indexed per-frame filename:
/// `NNN_type=0xTT_len=LEN.bin` (zero-based frame index, lowercase hex type,
/// total wire length including the 4-byte header). No payload-derived text is
/// ever used in filenames.
#[must_use]
pub fn frame_file_name(index: u64, msg_type: u8, total_len: usize) -> String {
    format!("{index:03}_type=0x{msg_type:02x}_len={total_len}.bin")
}

struct CaptureSink {
    dir: PathBuf,
    raw: File,
    summary: BufWriter<File>,
}

impl CaptureSink {
    fn create(dir: &Path) -> io::Result<Self> {
        if dir.exists() && fs::read_dir(dir)?.next().is_some() {
            eprintln!(
                "warning: output directory '{}' is not empty; stream_raw.bin and summary.txt will be overwritten and stale per-frame files are not removed",
                dir.display()
            );
        }
        fs::create_dir_all(dir)?;
        let raw = File::create(dir.join(STREAM_RAW_FILE))?;
        let summary = File::create(dir.join(SUMMARY_FILE))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            raw,
            summary: BufWriter::new(summary),
        })
    }

    fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.raw.write_all(bytes)
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        writeln!(self.summary, "{line}")
    }

    fn write_frame(&mut self, index: u64, frame: &Frame) -> io::Result<()> {
        let name = frame_file_name(index, frame.msg_type, frame.total_len());
        let header = frame
            .header()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let mut file = File::create(self.dir.join(name))?;
        file.write_all(&header.encode())?;
        file.write_all(&frame.payload)?;
        file.flush()
    }

    fn flush(&mut self) -> io::Result<()> {
        self.raw.flush()?;
        self.summary.flush()
    }
}

/// Output recorder: always echoes log lines to stdout and, when an output
/// directory is configured, writes capture files.
pub struct Recorder {
    sink: Option<CaptureSink>,
}

impl Recorder {
    /// Create a recorder, creating the capture directory and files when
    /// `out_dir` is `Some`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the directory or capture files cannot be
    /// created.
    pub fn new(out_dir: Option<&Path>) -> io::Result<Self> {
        let sink = match out_dir {
            Some(dir) => Some(CaptureSink::create(dir)?),
            None => None,
        };
        Ok(Self { sink })
    }

    /// Record raw RX bytes exactly as received (no-op without `--out`).
    ///
    /// # Errors
    ///
    /// Returns an I/O error if writing `stream_raw.bin` fails.
    pub fn raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Some(sink) = self.sink.as_mut() {
            sink.write_raw(bytes)?;
        }
        Ok(())
    }

    /// Print a log line to stdout and append it to `summary.txt`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if writing `summary.txt` fails.
    pub fn line(&mut self, line: &str) -> io::Result<()> {
        println!("{line}");
        if let Some(sink) = self.sink.as_mut() {
            sink.write_line(line)?;
        }
        Ok(())
    }

    /// Save one complete frame's wire bytes (header + payload) as its own file
    /// (no-op without `--out`).
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the frame file cannot be written.
    pub fn frame(&mut self, index: u64, frame: &Frame) -> io::Result<()> {
        if let Some(sink) = self.sink.as_mut() {
            sink.write_frame(index, frame)?;
        }
        Ok(())
    }

    /// Flush capture files to disk.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if flushing fails.
    pub fn finish(&mut self) -> io::Result<()> {
        if let Some(sink) = self.sink.as_mut() {
            sink.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{
        AtomicU64,
        Ordering,
    };

    use phone_as_webcam_proto::DeviceBlock;

    use super::*;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("wire-probe-{tag}-{}-{id}", std::process::id()))
    }

    #[test]
    fn frame_file_names_are_indexed_and_sanitized() {
        assert_eq!(frame_file_name(0, 0x01, 0x118), "000_type=0x01_len=280.bin");
        assert_eq!(frame_file_name(12, 0x0a, 24), "012_type=0x0a_len=24.bin");
        assert_eq!(
            frame_file_name(1000, 0xff, 5_000_000),
            "1000_type=0xff_len=5000000.bin"
        );
        for name in [
            frame_file_name(0, 0x00, 4),
            frame_file_name(999, 0xab, 123_456),
        ] {
            assert!(name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '=' | '.')));
            assert!(!name.contains(':') && !name.contains('/') && !name.contains('\\'));
        }
    }

    #[test]
    fn recorder_writes_raw_frames_and_summary() {
        let dir = unique_temp_dir("capture");
        let _ = fs::remove_dir_all(&dir);
        let frame = DeviceBlock::android([0x42; 16], "Test Phone")
            .to_frame()
            .expect("frame");
        {
            let mut recorder = Recorder::new(Some(&dir)).expect("recorder");
            recorder.raw(&[1, 2, 3]).expect("raw");
            recorder.raw(&[4, 5]).expect("raw");
            recorder.line("hello line").expect("line");
            recorder.frame(0, &frame).expect("frame file");
            recorder.finish().expect("finish");
        }
        assert_eq!(
            fs::read(dir.join(STREAM_RAW_FILE)).expect("raw file"),
            vec![1, 2, 3, 4, 5]
        );
        assert_eq!(
            fs::read_to_string(dir.join(SUMMARY_FILE)).expect("summary"),
            "hello line\n"
        );
        let frame_path = dir.join(frame_file_name(0, 0x01, frame.total_len()));
        assert_eq!(
            fs::read(frame_path).expect("frame file"),
            frame.encode().expect("encodes")
        );
        let entries = fs::read_dir(&dir).expect("read dir").count();
        assert_eq!(entries, 3, "raw, summary and one frame file");
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn recorder_without_out_dir_writes_nothing() {
        let dir = unique_temp_dir("capture-none");
        let _ = fs::remove_dir_all(&dir);
        let frame = DeviceBlock::android([0; 16], "x")
            .to_frame()
            .expect("frame");
        let mut recorder = Recorder::new(None).expect("recorder");
        recorder.raw(&[1, 2]).expect("raw");
        recorder.line("stdout only").expect("line");
        recorder.frame(0, &frame).expect("frame");
        recorder.finish().expect("finish");
        assert!(!dir.exists());
    }
}
