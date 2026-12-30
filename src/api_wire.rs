//! Reliable, ordered binary records on onekvm.api. The replay window belongs
//! to one live signaling socket, never to an account or a future login.
use std::collections::VecDeque;

use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use sha2::{Digest, Sha256};

use crate::session::Envelope;

const PART: usize = 12 * 1024;
const MAX: usize = 8 << 20;
pub const WINDOW: usize = 24;

#[derive(Default)]
pub struct Wire {
    pub pending: VecDeque<Vec<u8>>,
    sent: u32,
    received: u32,
    partial: Vec<u8>,
}

pub fn record(mut message: Envelope) -> Result<VecDeque<Vec<u8>>> {
    let body = STANDARD.decode(std::mem::take(&mut message.ui.data))?;
    let mut bytes = serde_json::to_vec(&message)?;
    bytes.push(b'\n');
    bytes.extend(body);
    ensure!(bytes.len() <= MAX, "record too large");
    Ok(bytes.chunks(PART).map(Vec::from).collect())
}

impl Wire {
    pub fn send(&mut self, part: &[u8], last: bool) -> Result<&[u8]> {
        ensure!(self.pending.len() < WINDOW && part.len() <= PART);
        self.sent = self
            .sent
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("sequence exhausted"))?;
        let mut frame = self.sent.to_be_bytes().to_vec();
        frame.push(u8::from(last));
        frame.extend(part);
        frame.extend(Sha256::digest(&frame));
        self.pending.push_back(frame);
        Ok(self.pending.back().unwrap())
    }

    // An ACK acknowledges receipt by the transport. ui_body_ack and
    // ui_response_ack independently track consumption by the HTTP reader.
    pub fn receive(&mut self, frame: &[u8]) -> Result<(Option<[u8; 8]>, Option<Envelope>)> {
        ensure!(frame.len() >= 8);
        let seq = u32::from_be_bytes(frame[..4].try_into()?);
        if seq == 0 {
            ensure!(frame.len() == 8);
            let ack = u32::from_be_bytes(frame[4..].try_into()?);
            ensure!(ack <= self.sent);
            while self.pending.len() > (self.sent - ack) as usize {
                self.pending.pop_front();
            }
            return Ok((None, None));
        }
        ensure!((38..=PART + 37).contains(&frame.len()) && frame[4] <= 1);
        let (part, digest) = frame.split_at(frame.len() - 32);
        ensure!(&Sha256::digest(part)[..] == digest, "corrupt API fragment");
        let mut message = None;
        if seq > self.received {
            ensure!(seq == self.received + 1, "missing API fragment");
            ensure!(self.partial.len() + part.len() - 5 <= MAX);
            self.partial.extend(&part[5..]);
            if part[4] == 1 {
                let bytes = std::mem::take(&mut self.partial);
                let end = bytes
                    .iter()
                    .position(|b| *b == b'\n')
                    .ok_or_else(|| anyhow::anyhow!("missing header"))?;
                let mut value: Envelope = serde_json::from_slice(&bytes[..end])?;
                ensure!(value.kind.starts_with("ui_") && value.ui.data.is_empty());
                value.ui.data = STANDARD.encode(&bytes[end + 1..]);
                message = Some(value);
            }
            self.received = seq;
        }
        Ok((Some(u64::from(self.received).to_be_bytes()), message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::empty_envelope;

    #[test]
    fn resumes_across_lost_ack_and_partial_record_without_repeating_command() {
        let mut message = empty_envelope();
        message.kind = "ui_body".into();
        let body = vec![0xf7; PART + 21];
        message.ui.data = STANDARD.encode(&body);
        let chunks = record(message).unwrap();
        let mut sender = Wire::default();
        let mut receiver = Wire::default();
        let first = sender.send(&chunks[0], false).unwrap().to_vec();
        let last = sender.send(&chunks[1], true).unwrap().to_vec();
        assert!(receiver.receive(&last).is_err());
        let mut corrupt = first.clone();
        corrupt[6] ^= 1;
        assert!(receiver.receive(&corrupt).is_err());
        for _ in 0..2 {
            assert!(receiver.receive(&first).unwrap().1.is_none());
        }
        let (ack, decoded) = receiver.receive(&last).unwrap();
        assert_eq!(STANDARD.decode(decoded.unwrap().ui.data).unwrap(), body);
        assert!(receiver.receive(&last).unwrap().1.is_none());
        sender.receive(&ack.unwrap()).unwrap();
        assert!(sender.pending.is_empty());
        assert!(sender.receive(&3u64.to_be_bytes()).is_err());
    }
}
