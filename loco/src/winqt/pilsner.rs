//! Observed talk-pilsner messages. HTTP/2 DATA boundaries are unrelated to these records.
use crate::{Error, Result};
use serde::Deserialize;
use std::fmt;

const BAD: Error = Error::Malformed("Pilsner /listen frame");
const MAX_FRAME: usize = 1024 * 1024;

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ZertStatus {
    pub certificate_status: String,
    pub interval: u64,
    pub status: i32,
}

#[derive(Clone, PartialEq)]
pub struct PilsnerFrame {
    pub topic: String,
    pub content_type: String,
    pub payload: Vec<u8>,
    pub user_id: u64,
}

impl fmt::Debug for PilsnerFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PilsnerFrame")
            .field("topic", &self.topic)
            .field("content_type", &self.content_type)
            .field("payload_len", &self.payload.len())
            .finish_non_exhaustive()
    }
}

fn varint(input: &mut &[u8]) -> Result<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = input.split_off_first().ok_or(BAD)?;
        if shift == 63 && *byte > 1 { return Err(BAD); }
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 { return Ok(value); }
    }
    Err(BAD)
}

impl PilsnerFrame {
    pub fn payload_utf8(&self) -> Option<&str> {
        std::str::from_utf8(&self.payload).ok()
    }

    fn parse(mut input: &[u8]) -> Result<Self> {
        let (mut topic, mut content_type, mut payload, mut user_id) = (None, None, &[][..], None);
        while !input.is_empty() {
            let key = u32::try_from(varint(&mut input)?).map_err(|_| BAD)?;
            let field = key >> 3;
            if field == 0 { return Err(BAD); }
            match key & 7 {
                0 => {
                    let number = varint(&mut input)?;
                    if field == 4 { user_id = Some(number); }
                }
                1 => { input.split_off(..8).ok_or(BAD)?; }
                2 => {
                    let len = usize::try_from(varint(&mut input)?).map_err(|_| BAD)?;
                    let bytes = input.split_off(..len).ok_or(BAD)?;
                    match field {
                        1 => topic = Some(std::str::from_utf8(bytes).map_err(|_| BAD)?),
                        2 => content_type = Some(std::str::from_utf8(bytes).map_err(|_| BAD)?),
                        3 => payload = bytes,
                        _ => (),
                    }
                }
                5 => { input.split_off(..4).ok_or(BAD)?; }
                _ => return Err(BAD),
            }
        }
        Ok(Self {
            topic: topic.ok_or(BAD)?.into(),
            content_type: content_type.ok_or(BAD)?.into(),
            payload: payload.into(),
            user_id: user_id.ok_or(BAD)?,
        })
    }
}

#[derive(Default)]
pub(crate) struct Decoder(Vec<u8>);

impl Decoder {
    pub(crate) fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(PilsnerFrame) -> Result<()>) -> Result<()> {
        self.0.extend_from_slice(bytes);
        let mut rest = self.0.as_slice();
        while let Some(prefix) = rest.first_chunk::<4>() {
            let size = u32::from_be_bytes(*prefix) as usize;
            if size > MAX_FRAME { return Err(Error::BodyTooLarge); }
            let Some(message) = rest.get(4..4 + size) else { break };
            emit(PilsnerFrame::parse(message)?)?;
            rest = &rest[4 + size..];
        }
        self.0.drain(..self.0.len() - rest.len());
        Ok(())
    }

    pub(crate) fn finish(&self) -> Result<()> {
        if self.0.is_empty() { Ok(()) } else { Err(BAD) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_one_byte_at_a_time() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../../vectors/winqt_pilsner_session.json")).unwrap();
        let hex = v["listen"]["first_frame_hex"].as_str().unwrap();
        let mut decoder = Decoder::default();
        let mut received = vec![];
        for i in (0..hex.len()).step_by(2) {
            decoder.feed(&[u8::from_str_radix(&hex[i..i+2], 16).unwrap()], |frame| {
                received.push(frame);
                Ok(())
            }).unwrap();
        }
        decoder.finish().unwrap();
        let [hello] = received.as_slice() else { panic!() };
        assert_eq!(hello.topic, "gateway/Hello");
        assert_eq!(hello.content_type, "application/json");
        assert_eq!(hello.user_id, 987654321);
        let json: serde_json::Value = serde_json::from_str(hello.payload_utf8().unwrap()).unwrap();
        assert_eq!(json["message"], "Hello, World");
        assert!(!format!("{hello:?}").contains("World"));
    }

    #[test]
    fn skip_unknown_fields_and_preserve_binary() {
        let frame = PilsnerFrame::parse(b"\x28\x81\x01\x0a\x01t\x31abcdefgh\x12\x01c\x3a\x02xy\x1a\x01\xff\x45abcd\x20\x2a").unwrap();
        assert_eq!((&*frame.topic, &*frame.content_type, frame.user_id), ("t", "c", 42));
        assert_eq!(frame.payload, [255]);
        assert_eq!(frame.payload_utf8(), None);
    }

    #[test]
    fn reject_overflow_truncation_and_oversized_prefix() {
        let mut decoder = Decoder::default();
        decoder.feed(&[0, 0, 0], |_| unreachable!()).unwrap();
        assert!(decoder.finish().is_err());
        assert_eq!(Decoder::default().feed(&[255; 4], |_| unreachable!()), Err(Error::BodyTooLarge));
        for tail in [&b"\x28\xff\xff\xff\xff\xff\xff\xff\xff\xff\x02"[..], b"\x2a\x01", b"\x29", b"\x2d", b"\x80"] {
            let message = [b"\x0a\x01t\x12\x01c\x20\x01", tail].concat();
            assert!(PilsnerFrame::parse(&message).is_err());
        }
    }
}
