//! Direct Valve SourceTV HTTP broadcast fragment parser (`0/start` -> gzip -> Snappy -> `userinfo`).
//!
//! When Deadlock API's `/v1/matches/demo/live/query` server returns `429 Too Many Requests`,
//! we fetch `{broadcast_url}/0/start` directly from Valve's public Steam CDN (`dist*.steamcontent.com`),
//! decompress the `userinfo` string table locally in Rust, and extract all 12 lobby players' SteamID3s
//! with zero rate limits.

use flate2::read::GzDecoder;
use std::collections::HashSet;
use std::io::Read;

use crate::config::STEAM_ID64_BASE;

/// Pure-Rust Snappy raw block decompressor (with strict bounds checks).
pub fn snappy_decompress(src: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0usize;
    let n = src.len();

    // Decode varint uncompressed length
    let mut ulen: usize = 0;
    let mut shift = 0u32;
    while i < n && shift < 35 {
        let b = src[i];
        i += 1;
        ulen |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            break;
        }
        shift += 7;
    }
    if ulen == 0 || ulen > 4 * 1024 * 1024 {
        return None;
    }

    let mut out = Vec::with_capacity(ulen);
    while i < n {
        let tag = src[i];
        i += 1;
        match tag & 0x03 {
            0 => {
                // Literal
                let ll = (tag >> 2) as usize;
                let len = if ll < 60 {
                    ll + 1
                } else {
                    let extra = ll - 59;
                    if i.checked_add(extra).map_or(true, |end| end > n) {
                        return None;
                    }
                    let mut v = 0usize;
                    for k in 0..extra {
                        v |= (src[i + k] as usize) << (8 * k);
                    }
                    i += extra;
                    v.checked_add(1)?
                };
                let max_out = ulen.saturating_add(64);
                if i.checked_add(len).map_or(true, |end| end > n)
                    || out.len().checked_add(len).map_or(true, |end| end > max_out)
                {
                    return None;
                }
                out.extend_from_slice(&src[i..i + len]);
                i += len;
            }
            1 => {
                if i >= n {
                    return None;
                }
                let len = (((tag >> 2) & 0x07) as usize) + 4;
                let offset = (((tag & 0xE0) as usize) << 3) | (src[i] as usize);
                i += 1;
                let max_out = ulen.saturating_add(64);
                if offset == 0
                    || offset > out.len()
                    || out.len().checked_add(len).map_or(true, |end| end > max_out)
                {
                    return None;
                }
                for _ in 0..len {
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            2 => {
                if i.checked_add(2).map_or(true, |end| end > n) {
                    return None;
                }
                let len = ((tag >> 2) as usize) + 1;
                let offset = u16::from_le_bytes([src[i], src[i + 1]]) as usize;
                i += 2;
                let max_out = ulen.saturating_add(64);
                if offset == 0
                    || offset > out.len()
                    || out.len().checked_add(len).map_or(true, |end| end > max_out)
                {
                    return None;
                }
                for _ in 0..len {
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            3 => {
                if i.checked_add(4).map_or(true, |end| end > n) {
                    return None;
                }
                let len = ((tag >> 2) as usize) + 1;
                let offset = u32::from_le_bytes([src[i], src[i + 1], src[i + 2], src[i + 3]]) as usize;
                i += 4;
                let max_out = ulen.saturating_add(64);
                if offset == 0
                    || offset > out.len()
                    || out.len().checked_add(len).map_or(true, |end| end > max_out)
                {
                    return None;
                }
                for _ in 0..len {
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            _ => unreachable!(),
        }
    }
    Some(out)
}

fn bit_shift_bytes(data: &[u8], shift: u8) -> Vec<u8> {
    if shift == 0 || data.len() < 2 {
        return data.to_vec();
    }
    let inv = 8 - shift;
    let mut out = Vec::with_capacity(data.len() - 1);
    for w in data.windows(2) {
        out.push((w[0] >> shift) | (w[1] << inv));
    }
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn read_uvarint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let b = buf[*pos];
        *pos += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

fn scan_le_steam_ids_with_pos(buf: &[u8], out: &mut Vec<(usize, u32)>) {
    // High 32 bits of public SteamID64 = 0x01100001 -> little-endian bytes: [0x01, 0x00, 0x10, 0x01]
    const HI_BYTES: [u8; 4] = [0x01, 0x00, 0x10, 0x01];
    if buf.len() < 8 {
        return;
    }
    for i in 4..=(buf.len() - 4) {
        if buf[i..i + 4] == HI_BYTES {
            let val = u64::from_le_bytes([
                buf[i - 4],
                buf[i - 3],
                buf[i - 2],
                buf[i - 1],
                buf[i],
                buf[i + 1],
                buf[i + 2],
                buf[i + 3],
            ]);
            if val > STEAM_ID64_BASE && val <= STEAM_ID64_BASE + (u32::MAX as u64) {
                let id3 = (val - STEAM_ID64_BASE) as u32;
                if id3 > 0 {
                    out.push((i - 4, id3));
                }
            }
        }
    }
}

const MAX_GZIP_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;

/// Extract all lobby players' SteamID3 account IDs from a Valve SourceTV `0/start` fragment,
/// ordered by their original byte offset in the `userinfo` string table (preserving slot order 0..11).
pub fn extract_players_from_start_fragment(raw: &[u8]) -> Vec<u32> {
    // 1. Decompress gzip wrapper if present (0x1f 0x8b), with strict cap against gzip bombs
    let data = if raw.len() >= 2 && raw[0] == 0x1f && raw[1] == 0x8b {
        let mut decoder = GzDecoder::new(raw).take((MAX_GZIP_DECOMPRESSED_BYTES + 1) as u64);
        let mut buf = Vec::new();
        if decoder.read_to_end(&mut buf).is_err() || buf.len() > MAX_GZIP_DECOMPRESSED_BYTES {
            return Vec::new();
        }
        buf
    } else if raw.len() > MAX_GZIP_DECOMPRESSED_BYTES {
        return Vec::new();
    } else {
        raw.to_vec()
    };

    // 2. Locate bit-packed CSVCMsg_CreateStringTable("userinfo") across all 8 bit alignments
    let mut string_data: Option<Vec<u8>> = None;
    for shift in 0..8u8 {
        let shifted = bit_shift_bytes(&data, shift);
        let Some(pos) = find_subslice(&shifted, b"userinfo") else {
            continue;
        };
        let mut p = pos + b"userinfo".len();
        let limit = (pos + 256).min(shifted.len());
        while p < limit {
            let Some(tag) = read_uvarint(&shifted, &mut p) else {
                break;
            };
            let wire = tag & 7;
            let field = tag >> 3;
            match wire {
                0 => {
                    if read_uvarint(&shifted, &mut p).is_none() {
                        break;
                    }
                }
                2 => {
                    let Some(len_u64) = read_uvarint(&shifted, &mut p) else {
                        break;
                    };
                    let Ok(len) = usize::try_from(len_u64) else {
                        break;
                    };
                    let Some(end) = p.checked_add(len) else {
                        break;
                    };
                    if end > shifted.len() {
                        break;
                    }
                    if field == 7 && len > 16 {
                        string_data = Some(shifted[p..end].to_vec());
                        break;
                    }
                    p = end;
                }
                _ => break,
            }
        }
        if string_data.is_some() {
            break;
        }
    }

    let Some(sdata) = string_data else {
        return Vec::new();
    };

    // 3. Snappy-decompress `string_data` (or use raw if uncompressed)
    let table_bytes = snappy_decompress(&sdata).unwrap_or(sdata);

    // 4. Scan all 8 bit shifts of the bit-packed string table and sort by byte offset (slot order)
    let mut raw_hits: Vec<(usize, u32)> = Vec::new();
    for shift in 0..8u8 {
        let sh = bit_shift_bytes(&table_bytes, shift);
        scan_le_steam_ids_with_pos(&sh, &mut raw_hits);
    }
    raw_hits.sort_by_key(|(pos, _)| *pos);

    let mut seen = HashSet::new();
    let mut players = Vec::new();
    for (_, id3) in raw_hits {
        if seen.insert(id3) {
            players.push(id3);
        }
    }
    players
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snappy_roundtrip_literals_and_copies() {
        // Uncompressed len = 10, literal "abcde" (len 5 -> tag (4<<2)|0 = 16), copy-1 len 5 offset 5 -> tag ((5-4)<<2)|1 = 5, byte 5
        let compressed = [10u8, 16, b'a', b'b', b'c', b'd', b'e', 5, 5];
        let out = snappy_decompress(&compressed).unwrap();
        assert_eq!(out, b"abcdeabcde");
    }

    #[test]
    fn gzip_bomb_is_safely_rejected() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..18 {
            enc.write_all(&zeros).unwrap();
        }
        let bomb = enc.finish().unwrap();
        assert!(bomb.len() < 100_000);
        assert!(extract_players_from_start_fragment(&bomb).is_empty());
    }

    #[test]
    fn overflow_varint_length_never_panics() {
        // "userinfo" + protobuf tag (field 7, wire 2 => 0x3a) + u64::MAX varint (10 bytes)
        let mut crafted = b"userinfo".to_vec();
        crafted.push(0x3a);
        crafted.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]);
        crafted.extend_from_slice(&[0u8; 32]);
        assert!(extract_players_from_start_fragment(&crafted).is_empty());
    }
}
