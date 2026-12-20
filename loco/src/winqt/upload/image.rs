//! Read only enough of the original image to obtain the encoded dimensions.
use crate::{Error, Result};
use std::io::{self, Read};

const INVALID: Error = Error::Malformed("image dimensions");

fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut buf = [0; N];
    r.read_exact(&mut buf).map_err(|_| INVALID)?;
    Ok(buf)
}

pub(super) fn dimensions(mut r: impl Read, ext: &str) -> Result<(i32, i32)> {
    let (w, h) = match ext {
        "png" => {
            if &read::<16>(&mut r)? != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" { return Err(INVALID); }
            (i32::from_be_bytes(read(&mut r)?), i32::from_be_bytes(read(&mut r)?))
        }
        "gif" => {
            if !matches!(&read::<6>(&mut r)?, b"GIF87a" | b"GIF89a") { return Err(INVALID); }
            (u16::from_le_bytes(read(&mut r)?) as i32, u16::from_le_bytes(read(&mut r)?) as i32)
        }
        "jpg" | "jpeg" => jpeg(&mut r)?,
        "webp" => webp(&mut r)?,
        _ => return Err(INVALID),
    };
    if w <= 0 || h <= 0 { return Err(INVALID); }
    Ok((w, h))
}

fn jpeg(r: &mut impl Read) -> Result<(i32, i32)> {
    if read::<2>(r)? != [0xff, 0xd8] { return Err(INVALID); }
    loop {
        if read::<1>(r)? != [0xff] { return Err(INVALID); }
        let [mut marker] = read(r)?;
        while marker == 0xff { [marker] = read(r)?; }
        match marker {
            0 | 0xd8..=0xda => return Err(INVALID),
            1 | 0xd0..=0xd7 => continue,
            _ => (),
        }
        let len = u16::from_be_bytes(read(r)?).checked_sub(2).ok_or(INVALID)?;
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if len < 5 { return Err(INVALID); }
            let [_precision] = read(r)?;
            let h = u16::from_be_bytes(read(r)?);
            let w = u16::from_be_bytes(read(r)?);
            return Ok((w.into(), h.into()));
        }
        io::copy(&mut r.take(len.into()), &mut io::sink())?;
    }
}

fn webp(r: &mut impl Read) -> Result<(i32, i32)> {
    let header = read::<20>(r)?;
    if &header[..4] != b"RIFF" || &header[8..12] != b"WEBP" { return Err(INVALID); }
    let size = u32::from_le_bytes(header[16..].try_into().unwrap());
    match &header[12..16] {
        b"VP8X" if size >= 10 => {
            let [_, _, _, _, a, b, c, d, e, f] = read(r)?;
            Ok((1 + i32::from_le_bytes([a, b, c, 0]), 1 + i32::from_le_bytes([d, e, f, 0])))
        }
        b"VP8L" if size >= 5 && read::<1>(r)? == [0x2f] => {
            let bits = u32::from_le_bytes(read(r)?);
            Ok((1 + (bits & 0x3fff) as i32, 1 + ((bits >> 14) & 0x3fff) as i32))
        }
        b"VP8 " if size >= 10 => {
            if read::<6>(r)?[3..] != [0x9d, 0x01, 0x2a] { return Err(INVALID); }
            let w = u16::from_le_bytes(read(r)?) & 0x3fff;
            let h = u16::from_le_bytes(read(r)?) & 0x3fff;
            Ok((w.into(), h.into()))
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_and_truncation() {
        for (ext, data) in [
            ("png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\x90\0\0\x01\x2c".as_slice()),
            ("jpg", b"\xff\xd8\xff\xe1\0\x04ab\xff\xff\xc2\0\x11\x08\x01\x2c\x01\x90"),
            ("gif", b"GIF89a\x90\x01\x2c\x01"),
            ("webp", b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x8f\x01\0\x2b\x01\0"),
            ("webp", b"RIFF\x16\0\0\0WEBPVP8 \x0a\0\0\0\0\0\0\x9d\x01*\x90\x41\x2c\x81"),
            ("webp", b"RIFF\x12\0\0\0WEBPVP8L\x05\0\0\0\x2f\x8f\xc1\x4a\0"),
        ] {
            assert_eq!(dimensions(data, ext), Ok((400, 300)), "{ext}");
            for i in 0..data.len() { assert!(dimensions(&data[..i], ext).is_err()); }
        }
        assert!(dimensions(&b"GIF87a\0\0\x01\0"[..], "gif").is_err());
        assert!(dimensions(&b"\xff\xd8\xff\xe1\0\x01"[..], "jpeg").is_err());
    }
}
