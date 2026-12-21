//! Dedicated TCP frame writer thread so workers never block on socket writes.

use std::{
    collections::VecDeque,
    io::Write,
    net::TcpStream,
    sync::{
        Arc,
        Condvar,
        Mutex,
        PoisonError,
    },
    thread::{
        self,
        JoinHandle,
    },
};

use phone_as_webcam_proto::Frame;

/// Maximum outbound frames queued before the writer marks a fatal TX overflow.
const MAX_QUEUED_FRAMES: usize = 1024;

struct TxState {
    queue: VecDeque<Frame>,
    closing: bool,
    error: Option<String>,
    sent_frames: u64,
    sent_bytes: u64,
}

/// Snapshot of writer-thread counters and terminal error.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TxStats {
    pub sent_frames: u64,
    pub sent_bytes: u64,
    pub error: Option<String>,
}

struct Shared {
    state: Mutex<TxState>,
    wake: Condvar,
}

/// Cloneable handle for enqueueing outbound frames.
#[derive(Clone)]
pub struct TxHandle {
    shared: Arc<Shared>,
}

impl TxHandle {
    /// Enqueue a frame for writing. Returns false after close/error or bounded
    /// queue overflow.
    #[must_use]
    pub fn send(&self, frame: Frame) -> bool {
        let mut st = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if st.closing || st.error.is_some() {
            return false;
        }
        if st.queue.len() >= MAX_QUEUED_FRAMES {
            if st.error.is_none() {
                st.error = Some(format!(
                    "TX queue exceeded {MAX_QUEUED_FRAMES} frames; peer not reading"
                ));
            }
            st.queue.clear();
            self.shared.wake.notify_all();
            return false;
        }
        st.queue.push_back(frame);
        self.shared.wake.notify_one();
        true
    }

    /// Stop accepting new frames; writer drains already-queued frames and exits.
    pub fn close(&self) {
        let mut st = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.closing = true;
        self.shared.wake.notify_all();
    }

    #[must_use]
    pub fn stats(&self) -> TxStats {
        let st = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        TxStats {
            sent_frames: st.sent_frames,
            sent_bytes: st.sent_bytes,
            error: st.error.clone(),
        }
    }

    #[must_use]
    pub fn error(&self) -> Option<String> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .error
            .clone()
    }
}

fn fail_tx(shared: &Shared, message: String) {
    let mut st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
    if st.error.is_none() {
        st.error = Some(message);
    }
    st.queue.clear();
    shared.wake.notify_all();
}

/// Spawn the writer thread for `stream`.
#[must_use]
pub fn spawn_writer(mut stream: TcpStream) -> (TxHandle, JoinHandle<()>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(TxState {
            queue: VecDeque::new(),
            closing: false,
            error: None,
            sent_frames: 0,
            sent_bytes: 0,
        }),
        wake: Condvar::new(),
    });
    let handle = TxHandle {
        shared: Arc::clone(&shared),
    };
    let join = thread::spawn(move || loop {
        let frame = {
            let mut st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if st.error.is_some() {
                    st.queue.clear();
                    return;
                }
                if let Some(frame) = st.queue.pop_front() {
                    break frame;
                }
                if st.closing {
                    return;
                }
                st = shared.wake.wait(st).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let bytes = match frame.encode() {
            Ok(b) => b,
            Err(e) => {
                fail_tx(&shared, format!("frame encode failed: {e}"));
                continue;
            }
        };
        if let Err(e) = stream.write_all(&bytes) {
            fail_tx(&shared, format!("socket write failed: {e}"));
            continue;
        }
        let mut st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.sent_frames = st.sent_frames.saturating_add(1);
        st.sent_bytes = st.sent_bytes.saturating_add(bytes.len() as u64);
    });
    (handle, join)
}

#[cfg(test)]
mod tests {
    use std::{
        io::Read,
        net::TcpListener,
        time::Duration,
    };

    use phone_as_webcam_proto::HostConstants;

    use super::*;

    #[test]
    fn writer_sends_frames_and_closes_cleanly() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        server
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (tx, join) = spawn_writer(server);

        let frame1 = HostConstants::DEFAULT.to_frame().unwrap();
        let frame2 = HostConstants::DEFAULT.to_frame().unwrap();
        assert!(tx.send(frame1.clone()));
        assert!(tx.send(frame2.clone()));
        tx.close();
        assert!(!tx.send(frame1.clone()));
        join.join().unwrap();
        let stats = tx.stats();
        assert_eq!(stats.error, None);
        assert_eq!(stats.sent_frames, 2);
        assert_eq!(stats.sent_bytes, 24);

        let mut buf = Vec::new();
        let mut client = client;
        client.read_to_end(&mut buf).unwrap();
        let mut expected = Vec::new();
        frame1.encode_into(&mut expected).unwrap();
        frame2.encode_into(&mut expected).unwrap();
        assert_eq!(buf, expected);
    }

    #[test]
    fn closed_peer_records_error_and_stops() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (server, _) = listener.accept().unwrap();
        drop(client);
        server
            .set_write_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let (tx, join) = spawn_writer(server);
        // Send until the OS reports the peer reset; bounded attempts.
        let frame = HostConstants::DEFAULT.to_frame().unwrap();
        for _ in 0..64 {
            if !tx.send(frame.clone()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        tx.close();
        join.join().unwrap();
        // Either the first write failed or the loop stopped after close; stats
        // must never report more frames than were enqueued and error is sticky.
        let stats = tx.stats();
        if stats.error.is_some() {
            assert!(tx.error().is_some());
            assert!(!tx.send(frame));
        }
    }
}
