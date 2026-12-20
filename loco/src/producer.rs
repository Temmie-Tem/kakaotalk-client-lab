//! Incremental packet assembly over arbitrary chunks. Spec §4.
//!
//! Feed only plaintext that already passed SecureV3 authentication (or came
//! off a TLS stream). A framing error fails the producer permanently.

use crate::frame::{Header, Packet, DEFAULT_MAX_BODY, HEADER_SIZE};
use crate::{Error, Result};

pub const DEFAULT_MAX_BUFFER: u32 = 2 * (HEADER_SIZE as u32 + DEFAULT_MAX_BODY);

#[derive(Debug)]
pub struct Producer {
    max_body: u32,
    max_buffer: u32,
    buffer: Vec<u8>,
    header: Option<Header>,
    failed: bool,
}

impl Default for Producer {
    fn default() -> Self {
        Producer::new(0, 0)
    }
}

impl Producer {
    /// Zero for either limit selects the default.
    pub fn new(max_body: u32, max_buffer: u32) -> Producer {
        Producer {
            max_body: if max_body == 0 { DEFAULT_MAX_BODY } else { max_body },
            max_buffer: if max_buffer == 0 { DEFAULT_MAX_BUFFER } else { max_buffer },
            buffer: Vec::new(),
            header: None,
            failed: false,
        }
    }

    /// Appends one supply and delivers every complete packet in wire order.
    /// `on_header` fires once per packet, as soon as its header is complete,
    /// and always before that packet's `on_packet`.
    pub fn feed(
        &mut self,
        plaintext: &[u8],
        mut on_header: impl FnMut(&Header),
        mut on_packet: impl FnMut(Packet),
    ) -> Result<()> {
        self.append(plaintext)?;
        while let Some(packet) = self.next_inner(&mut on_header)? {
            on_packet(packet);
        }
        Ok(())
    }

    /// Retains a supply without delivering anything; pair with [`Self::next_packet`].
    pub fn append(&mut self, plaintext: &[u8]) -> Result<()> {
        if self.failed {
            return Err(Error::ProducerFailed);
        }
        if self.buffer.len() as u64 + plaintext.len() as u64 > self.max_buffer as u64 {
            self.failed = true;
            return Err(Error::BufferTooLarge);
        }
        self.buffer.extend_from_slice(plaintext);
        Ok(())
    }

    /// At most one complete packet.
    pub fn next_packet(&mut self) -> Result<Option<Packet>> {
        self.next_inner(&mut |_: &Header| {})
    }

    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }

    fn next_inner(&mut self, on_header: &mut impl FnMut(&Header)) -> Result<Option<Packet>> {
        if self.failed {
            return Err(Error::ProducerFailed);
        }
        if self.header.is_none() {
            if self.buffer.len() < HEADER_SIZE {
                return Ok(None);
            }
            match Header::parse(&self.buffer[..HEADER_SIZE], self.max_body) {
                Ok(header) => {
                    on_header(&header);
                    self.header = Some(header);
                }
                Err(err) => {
                    self.failed = true;
                    return Err(err);
                }
            }
        }
        let body_len = self.header.as_ref().map_or(0, |h| h.body_len as usize);
        let frame_len = HEADER_SIZE + body_len;
        if self.buffer.len() < frame_len {
            return Ok(None);
        }
        let body = self.buffer[HEADER_SIZE..frame_len].to_vec();
        self.buffer.drain(..frame_len);
        let header = self.header.take().expect("header present");
        Ok(Some(Packet { header, body }))
    }
}
