use super::*;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn check(d: &mut Decoder, block: &str, expected: &[(&str, &str)], size: usize) {
    let fields = d.decode(&hex(block)).unwrap();
    assert_eq!(fields, expected.iter().map(|&(k, v)| (k.into(), v.into())).collect::<Vec<Field>>());
    assert_eq!(d.size, size);
}

#[test]
fn appendix_c2_fields() {
    for (block, name, value, size) in [
        ("400a637573746f6d2d6b65790d637573746f6d2d686561646572", "custom-key", "custom-header", 55),
        ("040c2f73616d706c652f70617468", ":path", "/sample/path", 0),
        ("100870617373776f726406736563726574", "password", "secret", 0),
        ("82", ":method", "GET", 0),
    ] {
        check(&mut Decoder::new(4096), block, &[(name, value)], size);
    }
    let mut block = vec![];
    encode(&mut block, ":method", "GET");
    encode(&mut block, ":path", "/sample/path");
    encode(&mut block, "accept", "*/*");
    assert_eq!(block, hex("82040c2f73616d706c652f706174680f04032a2f2a"));
}

#[test]
fn appendix_c3_c4_requests() {
    for blocks in [
        [
            "828684410f7777772e6578616d706c652e636f6d",
            "828684be58086e6f2d6361636865",
            "828785bf400a637573746f6d2d6b65790c637573746f6d2d76616c7565",
        ],
        [
            "828684418cf1e3c2e5f23a6ba0ab90f4ff",
            "828684be5886a8eb10649cbf",
            "828785bf408825a849e95ba97d7f8925a849e95bb8e8b4bf",
        ],
    ] {
        let mut d = Decoder::new(4096);
        let mut fields = vec![(":method", "GET"), (":scheme", "http"), (":path", "/"), (":authority", "www.example.com")];
        check(&mut d, blocks[0], &fields, 57);
        fields.push(("cache-control", "no-cache"));
        check(&mut d, blocks[1], &fields, 110);
        fields[1].1="https";
        fields[2].1="/index.html";
        fields[4] = ("custom-key", "custom-value");
        check(&mut d, blocks[2], &fields, 164);
    }
}

#[test]
fn appendix_c5_c6_responses_and_eviction() {
    for blocks in [
        [
            concat!("4803333032580770726976617465611d", "4d6f6e2c203231204f63742032303133",
            "2032303a31333a323120474d546e1768", "747470733a2f2f7777772e6578616d70", "6c652e636f6d"),
            "4803333037c1c0bf",
            concat!("88c1611d4d6f6e2c203231204f637420", "323031332032303a31333a323220474d",
            "54c05a04677a69707738666f6f3d4153", "444a4b48514b425a584f5157454f5049",
            "5541585157454f49553b206d61782d61", "67653d333630303b2076657273696f6e", "3d31"),
        ],
        [
            concat!("488264025885aec3771a4b6196d07abe", "941054d444a8200595040b8166e082a6",
            "2d1bff6e919d29ad171863c78f0b97c8", "e9ae82ae43d3"),
            "4883640effc1c0bf",
            concat!("88c16196d07abe941054d444a8200595", "040b8166e084a62d1bffc05a839bd9ab",
            "77ad94e7821dd7f2e6c7b335dfdfcd5b", "3960d5af27087f3672c1ab270fb5291f",
            "9587316065c003ed4ee5b1063d5007"),
        ],
    ] {
        let mut d = Decoder::new(256);
        let mut fields = vec![(":status", "302"), ("cache-control", "private"), ("date", "Mon, 21 Oct 2013 20:13:21 GMT"), ("location", "https://www.example.com")];
        check(&mut d, blocks[0], &fields, 222);
        fields[0].1="307";
        check(&mut d, blocks[1], &fields, 222);
        fields[0].1="200";
        fields[2].1="Mon, 21 Oct 2013 20:13:22 GMT";
        fields.push(("content-encoding", "gzip"));
        fields.push(("set-cookie", "foo=ASDJKHQKBZXOQWEOPIUAXQWEOIU; max-age=3600; version=1"));
        check(&mut d, blocks[2], &fields, 215);
    }
}

#[test]
fn appendix_b_all_octets_and_invalid_padding() {
    // All Appendix B symbols 0..255 in order, with EOS-prefix padding.
    let encoded = hex(concat!(
        "ffc7fffd8fffffe2fffffe3fffffe4fffffe5fffffe6fffffe7fffffe8ffffeafffffff3fffffa7f",
        "ffffabffffffdfffffebfffffecfffffedfffffeefffffefffffff0ffffff1ffffff2fffffffbfff",
        "ffcffffffd3fffffd7fffffdbfffffdffffffe3fffffe7fffffebfffffed4fe3f9ffaffcabf1febf",
        "afefe7fdfd2cbb00089969b71d79fb9f7fff20ffbff3ff50ddbd7f061c58f265cd9f469d5af66ddd",
        "bf871e5f9cff7ff7fffc3ff9ffe45fff4719242cb34e6e9d68a6a3d7dac426defe3cfaf7fffbfe7f",
        "fbffdffffffcfffe6ffff4bfff9ffffa3fffd3ffff53fffd5ffffb3fffeb7fffdaffffb7ffff73ff",
        "feeffffdeffffebffffbfffffd9ffffdbfffebffffe0ffffeeffffc3ffff8bffff1ffffe4fffee7f",
        "ffb1ffff97fffd9ffffcdffff9fffffbffffdafffeeffff4ffffb7fffee7fffe8ffffd3fffdeffff",
        "d5fffeeffffbdffffe1fffdfffff7fffff5ffffecffff07fff87fffe0ffff17fffedffff87ffff77",
        "fffeffffeaffff8bfffe3ffff93ffff87fffcbffff37ffff1fffff83ffffe1fffebfffe3ffff3fff",
        "ff2ffffa3ffffd9fffff17ffffc7fffff27ffffdefffffbffffff2fffff8fffffb7fff97fff8ffff",
        "fe6fffffc1fffff87ffffe7fffffc5ffffe5fffe4ffff2fffffd1fffff4ffffffefffffe3fffffc9",
        "fffff97fffb3ffffcffffb7fffcdffff4ffff9ffffd1ffffcffffeaffffafffffddffffeffffff4f",
        "ffff5fffffabffffa7ffffd7fffff9bffffecfffffb7fffff3fffffe8fffffd3fffffabfffff5fff",
        "ffff7ffffecfffffdbfffffbbfffff7ffffff0fffffbbf",
    ));
    assert_eq!(huffman(&encoded).unwrap(), (0..=255).collect::<Vec<u8>>());
    for bad in ["ff", "ffffffff", "00", "fe"] { assert!(huffman(&hex(bad)).is_err()); }
}

#[test]
fn size_updates_bad_references_and_overflow() {
    let mut d = Decoder::new(4096);
    check(&mut d, "3f214001610162be", &[("a", "b"), ("a", "b")], 34);
    check(&mut d, "204001610162", &[("a", "b")], 0);
    for bad in ["be", "80", "8220", "3fe21f", "ff", "400361", "0fffffffffffffffffffffffffff00"] {
        assert!(d.decode(&hex(bad)).is_err());
    }
}
