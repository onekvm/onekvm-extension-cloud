//! Response credits for the binary API channel. A round trip per live frame
//! stalls the local WebSocket long before Core's bitrate feedback can react.
use std::{collections::VecDeque, time::Duration};

use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

// At 60 fps this covers 400 ms, subject to the byte limit and the shared
// transport's independent fragment window. No payload is retained here.
pub(super) const MAX_FRAMES: usize = 24;
// At 10 Mbps allow for a 250 ms round trip, Core's 80 ms congestion
// threshold and a keyframe burst before shedding dependent frames.
const VIDEO_BYTES: usize = 512 * 1024;
const AUDIO_BYTES: usize = 64 * 1024;
const KEYFRAME_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stream {
    Ordered,
    Video,
    Audio,
}

impl Stream {
    pub(super) fn negotiated(data_channel: bool, path: &str, protocol: &str) -> Self {
        match (data_channel, path, protocol) {
            (true, "/api/stream/ws", "onekvm.video.v1") => Self::Video,
            (
                true,
                "/api/audio/ws",
                "onekvm.audio.v1" | "onekvm.audio.opus.v1" | "onekvm.audio.pcm-lz4.v1",
            ) => Self::Audio,
            _ => Self::Ordered,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Forward,
    Skip,
    RequestKeyframe,
}

pub(super) struct Window {
    stream: Stream,
    pending: VecDeque<(Instant, usize)>,
    bytes: usize,
    need_keyframe: bool,
    next_request: Instant,
}

impl Window {
    pub(super) fn new(stream: Stream) -> Self {
        Self {
            stream,
            pending: VecDeque::new(),
            bytes: 0,
            need_keyframe: false,
            next_request: Instant::now(),
        }
    }

    pub(super) fn can_read(&self) -> bool {
        self.stream != Stream::Ordered || self.pending.is_empty()
    }

    pub(super) fn fits(&self, size: usize) -> bool {
        let limit = match self.stream {
            Stream::Ordered => return self.pending.is_empty(),
            Stream::Video => VIDEO_BYTES,
            Stream::Audio => AUDIO_BYTES,
        };
        // Allow a single large keyframe through an empty window. The API
        // record size and number of unacknowledged fragments are still bound.
        self.pending.is_empty() || (self.pending.len() < MAX_FRAMES && self.bytes + size <= limit)
    }

    pub(super) fn sent(&mut self, size: usize) {
        self.bytes += size;
        self.pending.push_back((Instant::now(), size));
    }

    pub(super) fn acknowledge(&mut self) {
        if let Some((_, size)) = self.pending.pop_front() {
            self.bytes -= size;
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending
            .front()
            .map(|(at, _)| *at + Duration::from_secs(30))
    }

    // Only shed complete, unsent media. Text, timing replies, HID, and all
    // other WebSockets keep reliable delivery. Never change a frame number
    // or generate a media acknowledgement on behalf of the browser.
    pub(super) fn action(&mut self, message: &Message, writable: bool, now: Instant) -> Action {
        let Message::Binary(data) = message else {
            return Action::Forward;
        };
        let room = writable && self.fits(data.len());
        match self.stream {
            Stream::Audio if !room => Action::Skip,
            Stream::Video if data.len() >= 40 && data.starts_with(b"OKVF\x01") => {
                if !room {
                    self.need_keyframe = true;
                    return Action::Skip;
                }
                if data[6] & 1 != 0 {
                    self.need_keyframe = false;
                }
                if !self.need_keyframe {
                    return Action::Forward;
                }
                // Inter frames after a skipped access unit are undecodable.
                // Ask for a new reference chain only after the backlog drains.
                if self.bytes <= VIDEO_BYTES / 2
                    && self.pending.len() <= MAX_FRAMES / 2
                    && now >= self.next_request
                {
                    self.next_request = now + KEYFRAME_INTERVAL;
                    return Action::RequestKeyframe;
                }
                Action::Skip
            }
            _ => Action::Forward,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(keyframe: bool) -> Message {
        let mut buf = vec![0; 40 + 4096];
        buf[..8].copy_from_slice(&[b'O', b'K', b'V', b'F', 1, 1, u8::from(keyframe), 0]);
        buf[32..36].copy_from_slice(&4096u32.to_be_bytes());
        Message::Binary(buf.into())
    }

    #[test]
    fn only_negotiated_media_over_the_data_channel_can_pipeline() {
        let video = "onekvm.video.v1";
        for (data, path, protocol) in [
            (false, "/api/stream/ws", video),
            (false, "/api/audio/ws", "onekvm.audio.v1"),
            (true, "/api/stream/ws", ""),
            (true, "/api/audio/ws", video),
            (true, "/plugins/example/ws", video),
            (true, "/api/hid/ws", "onekvm.hid.cursor.v1"),
        ] {
            assert_eq!(Stream::negotiated(data, path, protocol), Stream::Ordered);
        }
        assert_eq!(
            Stream::negotiated(true, "/api/stream/ws", video),
            Stream::Video
        );
        for name in [
            "onekvm.audio.pcm-lz4.v1",
            "onekvm.audio.opus.v1",
            "onekvm.audio.v1",
        ] {
            assert_eq!(
                Stream::negotiated(true, "/api/audio/ws", name),
                Stream::Audio
            );
        }
    }

    #[test]
    fn credits_are_bounded_and_new_sends_do_not_extend_the_oldest_deadline() {
        let mut window = Window::new(Stream::Video);
        assert!(window.deadline().is_none());
        window.sent(4096);
        let first = window.deadline().unwrap();
        for _ in 1..MAX_FRAMES {
            assert!(window.fits(4096));
            window.sent(4096);
        }
        assert!(!window.fits(1));
        assert!(window.can_read());
        assert_eq!(window.deadline(), Some(first));
        for _ in 0..MAX_FRAMES {
            window.acknowledge();
        }
        assert!(window.deadline().is_none());
        window.sent(VIDEO_BYTES / 2);
        assert!(window.fits(VIDEO_BYTES / 2));
        assert!(!window.fits(VIDEO_BYTES / 2 + 1));
        window.acknowledge();
        assert!(window.fits(VIDEO_BYTES + 1));
        window.sent(VIDEO_BYTES + 1);
        assert!(!window.fits(1));
    }

    #[test]
    fn video_window_covers_a_long_round_trip_and_feedback_delay() {
        // About 330 ms at 60 fps, with a keyframe followed by deltas
        // near the 10 Mbps average frame size.
        let mut window = Window::new(Stream::Video);
        window.sent(96 * 1024);
        for _ in 0..19 {
            assert!(window.fits(21 * 1024));
            window.sent(21 * 1024);
        }
        assert!(!window.fits(21 * 1024));
        window.acknowledge();
        assert!(window.fits(21 * 1024));
    }

    #[test]
    fn congestion_drops_the_dependent_chain_and_paces_recovery() {
        let mut window = Window::new(Stream::Video);
        let delta = video(false);
        let key = video(true);
        let now = Instant::now();
        assert_eq!(window.action(&key, true, now), Action::Forward);
        window.sent(VIDEO_BYTES);
        assert_eq!(window.action(&delta, true, now), Action::Skip);
        assert_eq!(window.action(&key, true, now), Action::Skip);
        let clock = Message::Binary(vec![2; 21].into());
        assert_eq!(window.action(&clock, false, now), Action::Forward);
        window.acknowledge();
        assert_eq!(window.action(&delta, false, now), Action::Skip);
        assert_eq!(window.action(&delta, true, now), Action::RequestKeyframe);
        assert_eq!(window.action(&delta, true, now), Action::Skip);
        let later = now + KEYFRAME_INTERVAL;
        assert_eq!(window.action(&delta, true, later), Action::RequestKeyframe);
        assert_eq!(window.action(&key, true, later), Action::Forward);
        assert_eq!(window.action(&delta, true, later), Action::Forward);
    }

    #[test]
    fn audio_pressure_preserves_control_and_does_not_apply_to_other_sockets() {
        let mut window = Window::new(Stream::Audio);
        window.sent(AUDIO_BYTES);
        let now = Instant::now();
        let audio = Message::Binary(vec![0; 256].into());
        let control = Message::Text("ready".into());
        assert_eq!(window.action(&control, false, now), Action::Forward);
        assert_eq!(window.action(&audio, true, now), Action::Skip);
        window.acknowledge();
        assert_eq!(window.action(&audio, true, now), Action::Forward);
        let mut ordered = Window::new(Stream::Ordered);
        ordered.sent(1);
        assert!(!ordered.can_read());
        assert_eq!(ordered.action(&audio, false, now), Action::Forward);
        ordered.acknowledge();
        assert!(ordered.can_read());
    }
}
