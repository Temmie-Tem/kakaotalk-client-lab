#[path = "common/frame.rs"]
mod wire;

use std::sync::LazyLock;
use loco::bson::Document;
use loco::winqt::{Attachment, MsgPush};
use serde_json::Value as Json;

static TYPES: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_types_received.json")).unwrap()
});

fn parse(row: &Json) -> Attachment {
    let view = Attachment::parse(
        row["type"].as_i64().unwrap().try_into().unwrap(),
        row["attachment"].as_str().unwrap(),
        row["message"].as_str().unwrap(),
    ).unwrap();
    for marker in ["signature=", "credential=", "accessPermit", "cId=", "?"] {
        assert!(!format!("{view:?} {}", view.summary()).contains(marker));
    }
    view
}

fn received(i: usize, expected: &str) -> Attachment {
    let view = parse(&TYPES["logs"][i]);
    assert_eq!(view.summary(), expected);
    view
}

#[test]
fn text_link_and_one_based_grouped_minis() {
    assert_eq!(TYPES["logs"].as_array().unwrap().len(), 9);
    let Attachment::Text { urls: Some(urls), emojis: None, shared: false, .. } =
        received(0, "[링크] example.com/post") else { panic!() };
    assert_eq!(urls, ["https://example.com/post?id=1"]);
    let Attachment::Text { emojis: Some(emoji), message, .. } =
        received(7, "[미니 이모티콘] (사랑)(웃음)(네잎클로버)(선)(선)(선)") else { panic!() };
    assert_eq!(emoji.total_len, Some(message.encode_utf16().count() as u64));
    assert_eq!(emoji.total_item, Some(6));
    let items = emoji.items.unwrap();
    assert_eq!(items.len(), 4);
    for (item, (id, len, at)) in items.iter().zip([
        ("1200282_001", 4, vec![1]), ("1200282_002", 4, vec![2]),
        ("1200281_003", 7, vec![3]), ("1200101_011", 3, vec![4, 5, 6]),
    ]) {
        assert_eq!(item.id.as_deref(), Some(id));
        assert_eq!(item.len, Some(len));
        assert_eq!(item.at.as_ref(), Some(&at));
    }
    assert!(matches!(Attachment::parse(1, r#"{"f":true}"#, ""), Some(Attachment::Text { shared: true, .. })));
}

#[test]
fn voice_video_renditions_and_file() {
    let Attachment::Voice { duration_ms, resource } = received(1, "[음성 2s]") else { panic!() };
    assert_eq!((duration_ms, resource.size, resource.expire), (Some(1536), Some(4218), Some(1798980472594)));
    assert_eq!(resource.key, resource.rsc);
    assert_eq!(resource.rt.as_deref(), Some("vk"));
    assert_eq!(resource.hfac.as_deref(), Some("1:XXXXXXXX"));
    assert!(resource.url.unwrap().contains("?credential="));

    let Attachment::Video { normal, high: Some(high), rsc, expire, .. } = received(2, "[동영상 0:02]") else { panic!() };
    assert_eq!((normal.width, normal.height, normal.duration_secs, normal.size),
               (Some(406), Some(720), Some(2), Some(437718)));
    assert_eq!((high.width, high.height, high.duration_secs, high.size),
               (Some(1080), Some(1920), Some(2), Some(1056601)));
    assert_eq!(normal.checksum.as_deref(), Some(""));
    assert_eq!(high.checksum.as_deref(), Some(""));
    assert_eq!(normal.key, rsc);
    let raw: Json = serde_json::from_str(TYPES["logs"][2]["attachment"].as_str().unwrap()).unwrap();
    assert_eq!(high.key.as_deref(), raw["tkh"].as_str());
    assert_eq!(high.url.as_deref(), raw["urlh"].as_str());
    assert_eq!(normal.url.as_deref(), raw["url"].as_str());
    assert_eq!(expire, Some(1798980514135));

    let Attachment::File { name, size, checksum, resource } =
        received(3, "[파일] sample-file.md (4310 B)") else { panic!() };
    assert_eq!(name.as_deref(), Some("sample-file.md"));
    assert_eq!(checksum.unwrap(), "X".repeat(40));
    assert_eq!((size, resource.size, resource.expire), (Some(4310), Some(4310), Some(1798980543876)));
}

#[test]
fn layout_uses_display_text_and_first_button_per_platform() {
    let address = "서울 송파구 신천동 29 (올림픽로 300)";
    let Attachment::Layout(layout) = received(4, &format!("[지도] {address}")) else { panic!() };
    assert_eq!(layout.title.as_deref(), Some(address));
    assert_eq!(layout.template.as_deref(), Some("kakaomap2"));
    let raw: Json = serde_json::from_str(TYPES["logs"][4]["attachment"].as_str().unwrap()).unwrap();
    assert_eq!(layout.links.len(), 4);
    for key in ["SCHA", "SCHI", "WEBMO", "WEBPC"] {
        assert_eq!(layout.links[key], raw["C"]["Button"]["buttons"][0]["link"][key]);
    }
}

#[test]
fn vcard_and_profile() {
    let Attachment::Contact { name, vcard } = received(5, "[연락처] 파파존스") else { panic!() };
    assert_eq!(name.as_deref(), Some("파파존스"));
    assert_eq!(vcard.expire, Some(1798980624009));
    assert_eq!(vcard.key, vcard.rsc);
    assert!(vcard.key.unwrap().ends_with(".XXXXX"));
    let Attachment::Profile(p) = received(6, "[프로필] 상대") else { panic!() };
    assert_eq!(p.user_id, Some(123456789));
    assert_eq!(p.nickname.as_deref(), Some("상대"));
    assert_eq!(p.status_message.as_deref(), Some("상태메시지"));
    assert!(p.full_profile_image_url.unwrap().starts_with("https://p.kakaocdn.net/"));
    assert!(p.profile_image_url.unwrap().starts_with("https://p.kakaocdn.net/"));
}

#[test]
fn photo_columns_stay_aligned() {
    let Attachment::MultiPhoto(group) = received(8, "[사진 3장]") else { panic!() };
    assert!(!group.truncated);
    assert_eq!(group.ct_meta.as_deref(), Some("s"));
    assert_eq!(group.expire, Some(1798980769046));
    let raw: Json = serde_json::from_str(TYPES["logs"][8]["attachment"].as_str().unwrap()).unwrap();
    for (i, p) in group.photos.iter().enumerate() {
        assert_eq!(p.width, Some([1440, 1440, 789][i]));
        assert_eq!(p.height, Some([2188, 2948, 1049][i]));
        assert_eq!(p.resource.size, Some([886574, 305161, 202808][i]));
        assert_eq!(p.mime.as_deref(), Some("image/jpg"));
        assert_eq!(p.caption.as_deref(), Some(""));
        assert_eq!(p.resource.key.as_deref(), raw["kl"][i].as_str());
        assert_eq!(p.resource.rsc, p.resource.key);
        assert_eq!(p.resource.rt.as_deref(), Some("vk"));
        assert_eq!(p.resource.hfac.as_deref(), Some("1:XXXXXXXX"));
        assert_eq!(p.resource.url.as_deref(), raw["imageUrls"][i].as_str());
        assert_eq!(p.thumbnail_url.as_deref(), raw["thumbnailUrls"][i].as_str());
        assert_eq!((p.thumbnail_width, p.thumbnail_height), (Some([79, 59, 91][i]), Some(120)));
    }
    let fixture: Json = serde_json::from_str(include_str!("../vectors/winqt_forward.json")).unwrap();
    let (packet, _) = wire::round_trip(&fixture["vectors"][1], "S>C", "MSG");
    let log = MsgPush::parse(&Document::decode(&packet.body).unwrap()).unwrap().chat_log;
    assert!(log.is_forwarded());
    let Some(Attachment::Photo(p)) = log.parsed_attachment() else { panic!() };
    assert_eq!((p.width, p.height, p.resource.size), (Some(789), Some(1049), Some(202808)));
    assert_eq!((p.thumbnail_width, p.thumbnail_height), (Some(91), Some(120)));
    assert!(!format!("{log:?}").contains("signature="));
}

#[test]
fn gift_header_item_and_button_visibility() {
    let fixture: Json = serde_json::from_str(include_str!("../vectors/winqt_cards.json")).unwrap();
    assert_eq!(fixture["cards"].as_array().unwrap().len(), 1);
    let view = parse(&fixture["cards"][0]);
    assert_eq!(view.summary(), "[선물] 퍼페티)츄파춥스");
    let Attachment::Card(card) = view else { panic!() };
    assert!(!format!("{card:?} {:?}", card.buttons).contains("cId"));
    assert_eq!(card.header.as_deref(), Some("GS25 선물을 보냈어요."));
    assert_eq!(card.forwardable, Some(false));
    assert_eq!(card.service.as_deref(), Some("gift"));
    let item = card.item.unwrap();
    assert_eq!(item.title.as_deref(), Some("퍼페티)츄파춥스"));
    assert_eq!(item.description.as_deref(), Some("GS25"));
    assert!(item.image.unwrap().starts_with("https://st.kakaocdn.net/"));
    assert_eq!((card.thumbnails[0].width, card.thumbnails[0].height), (Some(600), Some(660)));
    assert_eq!(card.buttons.len(), 2);
    assert_eq!(card.buttons[0].text, "선물 확인하기");
    assert_eq!(card.buttons[0].receiver_only, Some(true));
    assert_eq!(card.buttons[1].text, "주문내역 보기");
    assert_eq!(card.buttons[1].receiver_only, Some(false));
}

#[test]
fn malformed_fields_missing_columns_and_truncation() {
    for kind in [1, 2, 3, 4, 5, 17, 18, 27, 71, 100] {
        for raw in ["", "null", "[]", "1", "{", r#"{"unknown":[{}],"s":-2,"urls":true}"#] {
            Attachment::parse(kind, raw, "").unwrap().summary();
        }
    }
    assert!(Attachment::parse(70, "{}", "").is_none());
    let view = Attachment::parse(27, r#"{"kl":["a","b","c"],"wl":[null,8],"other":[]}"#, "").unwrap();
    assert!(view.summary().contains("불일치"));
    let Attachment::MultiPhoto(g) = view else { panic!() };
    assert!(g.truncated);
    assert_eq!(g.photos.len(), 2);
    assert_eq!(g.photos[0].width, None);
    assert_eq!(g.photos[1].width, Some(8));
    assert_eq!(g.photos[1].resource.key.as_deref(), Some("b"));
    assert_eq!(g.photos[1].height, None);
    let raw = r#"{"name":"hello\nhttps://example.com/path?signature=private"}"#;
    assert_eq!(Attachment::parse(18, raw, "").unwrap().summary(), "[파일] hello example.com/path");
}

#[test]
fn links_keep_raw_values_but_drop_queries_userinfo_and_fragments_for_display() {
    for url in [
        "https://who:private@example.org/a@b?signature=private#more",
        "//example.org/a@b?signature=private",
        "example.org/a@b?signature=private",
    ] {
        let raw = serde_json::json!({"urls": [url]}).to_string();
        let view = Attachment::parse(1, &raw, url).unwrap();
        assert_eq!(view.summary(), "[링크] example.org/a@b");
        assert_eq!(loco::winqt::display_text(url), "example.org/a@b");
        let Attachment::Text { urls: Some(urls), .. } = view else { panic!() };
        assert_eq!(urls, [url]);
    }
}
