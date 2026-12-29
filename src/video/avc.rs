//! FFmpeg writes one FLV tag per access unit. Reading its length avoids
//! waiting for the next picture's start code, even on an idle desktop.
use std::io::{self, ErrorKind::InvalidData, Read};

const START: [u8; 4] = [0, 0, 0, 1];
const LIMIT: usize = 4 << 20;

fn check(ok: bool) -> io::Result<()> {
    if ok { Ok(()) } else { Err(InvalidData.into()) }
}

fn exact<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn parameters(mut avcc: &[u8]) -> io::Result<Vec<u8>> {
    let header = exact::<5>(&mut avcc)?;
    // AVCDecoderConfigurationRecord, constrained baseline, 4-byte NAL sizes.
    check(header[0] == 1 && header[1] == 66 && header[2] & 0x40 != 0 && header[4] & 3 == 3)?;
    let mut out = Vec::new();
    for kind in [7, 8] {
        let count = exact::<1>(&mut avcc)?[0] & if kind == 7 { 31 } else { 255 };
        check(count > 0)?;
        for _ in 0..count {
            let len = u16::from_be_bytes(exact(&mut avcc)?) as usize;
            check(len > 0 && len <= avcc.len() && avcc[0] & 31 == kind)?;
            out.extend_from_slice(&START);
            out.extend_from_slice(&avcc[..len]);
            avcc = &avcc[len..];
        }
    }
    Ok(out)
}

fn annex_b(mut payload: &mut [u8]) -> io::Result<bool> {
    let mut idr = false;
    let mut picture = false;
    while !payload.is_empty() {
        check(payload.len() >= 5)?;
        let (prefix, rest) = payload.split_at_mut(4);
        let len = u32::from_be_bytes(prefix.try_into().unwrap()) as usize;
        check(len > 0 && len <= rest.len())?;
        prefix.copy_from_slice(&START);
        match rest[0] & 31 {
            5 => idr = true,
            1 => picture = true,
            _ => (),
        }
        payload = &mut rest[len..];
    }
    check(idr ^ picture)?;
    Ok(idr)
}

pub(super) fn read(
    mut input: impl Read,
    mut send: impl FnMut(Vec<u8>, bool, u32) -> bool,
) -> io::Result<()> {
    check(exact::<13>(&mut input)? == *b"FLV\x01\x01\0\0\0\x09\0\0\0\0")?;
    let mut params = Vec::new();
    loop {
        let h = exact::<11>(&mut input)?;
        let size = u32::from_be_bytes([0, h[1], h[2], h[3]]) as usize;
        check(h[0] == 9 && (5..=LIMIT).contains(&size))?;
        let tag = exact::<5>(&mut input)?;
        check(tag[0] & 15 == 7 && tag[2..] == [0, 0, 0])?;
        // FLV marks keyframes in the high nibble. Read the compressed picture
        // directly after the parameter sets, avoiding a second keyframe copy.
        let key = tag[1] == 1 && tag[0] >> 4 == 1;
        let prefix = if key { params.len() } else { 0 };
        let mut bytes = vec![0; prefix + size - 5];
        input.read_exact(&mut bytes[prefix..])?;
        check(u32::from_be_bytes(exact(&mut input)?) as usize == size + 11)?;
        match tag[1] {
            0 => params = parameters(&bytes)?,
            1 => {
                check(!params.is_empty())?;
                let idr = annex_b(&mut bytes[prefix..])?;
                check(idr == key)?;
                if idr {
                    bytes[..prefix].copy_from_slice(&params);
                }
                let pts_ms = u32::from_be_bytes([h[7], h[4], h[5], h[6]]);
                if !send(bytes, idr, pts_ms) {
                    return Ok(());
                }
            }
            2 => return Ok(()),
            _ => return Err(InvalidData.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emits_complete_picture_without_waiting_for_next_tag() {
        let mut stream = b"FLV\x01\x01\0\0\0\x09\0\0\0\0".to_vec();
        let mut tag = |kind, body: &[u8]| {
            let size = body.len() as u8 + 5;
            stream.extend([9, 0, 0, size, 0, 0, 17, 0, 0, 0, 0, 23, kind, 0, 0, 0]);
            stream.extend(body);
            stream.extend([0, 0, 0, size + 11]);
        };
        tag(
            0,
            &[1, 66, 192, 31, 255, 225, 0, 2, 103, 12, 1, 0, 2, 104, 34],
        );
        tag(1, &[0, 0, 0, 2, 101, 56, 0, 0, 0, 2, 101, 78]);
        let mut pictures = 0;
        read(&stream[..], |data, idr, pts| {
            assert!(idr);
            assert_eq!(pts, 17);
            assert_eq!(
                data,
                [
                    0, 0, 0, 1, 103, 12, 0, 0, 0, 1, 104, 34, 0, 0, 0, 1, 101, 56, 0, 0, 0, 1, 101,
                    78
                ]
            );
            pictures += 1;
            false
        })
        .unwrap();
        assert_eq!(pictures, 1);
    }

    #[test]
    fn bad_lengths_and_profiles() {
        for mut data in [
            vec![],
            vec![0; 4],
            vec![0; 5],
            vec![255; 8],
            vec![0, 0, 0, 2, 5],
        ] {
            assert!(annex_b(&mut data).is_err());
        }
        assert!(parameters(&[1, 100, 0, 31, 255]).is_err());
        assert!(parameters(&[1, 66, 192, 31, 255, 225, 0, 4, 103]).is_err());
        let mut stream = b"FLV\x01\x01\0\0\0\x09\0\0\0\0".to_vec();
        stream.extend([9, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            read(&stream[..], |_, _, _| panic!()).unwrap_err().kind(),
            InvalidData
        );
    }
}
