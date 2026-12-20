use loco::bson::Document;
use loco::frame::HEADER_SIZE;
use loco::{reply_status, Header, Packet};
use serde_json::Value as Json;

pub fn round_trip(row: &Json, direction: &str, method: &str) -> (Packet, Vec<u8>) {
    let hex = row["hex"].as_str().unwrap();
    let wire: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let header = Header::parse(&wire, 0).unwrap();
    assert_eq!(row["dir"], direction);
    assert_eq!(row["method"], method);
    assert_eq!(header.method, method);
    assert_eq!(row["packet_id"], header.packet_id);
    assert_eq!(header.body_len as usize + HEADER_SIZE, wire.len());
    let body = Document::decode(&wire[HEADER_SIZE..]).unwrap().encode();
    let packet = Packet { header, body };
    assert_eq!(packet.encode(0).unwrap(), wire);
    if direction == "S>C" {
        assert_eq!(reply_status(&packet), Ok(0));
    }
    (packet, wire)
}
