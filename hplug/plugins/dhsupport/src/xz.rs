//! A valid `.xz` stream (CRC64 check, one LZMA2 block) made of stored (uncompressed) LZMA2 chunks. Distant Horizons
//! clients unpack LOD data with xz-java, which reads these exactly like compressed ones; the data is only larger on
//! the wire. (The Java plugin compresses with LZMA2 level 3; no pure-Rust LZMA encoder is available offline.)

fn crc32_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    for (i, e) in t.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *e = c;
    }
    t
}

pub fn crc32(data: &[u8]) -> u32 {
    let t = crc32_table();
    !data.iter().fold(!0u32, |c, b| {
        t[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8)
    })
}

pub fn crc64(data: &[u8]) -> u64 {
    // ECMA-182, reflected: the check the xz format calls CRC64
    let mut t = [0u64; 256];
    for (i, e) in t.iter_mut().enumerate() {
        let mut c = i as u64;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xC96C_5795_D787_0F42 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *e = c;
    }
    !data.iter().fold(!0u64, |c, b| {
        t[((c ^ *b as u64) & 0xFF) as usize] ^ (c >> 8)
    })
}

/// A variable-length integer (7 bits per byte, little endian).
fn vli(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v & 0x7F) as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The LZMA2 dictionary-size property byte for a dictionary of at least `size` bytes.
fn dict_prop(size: usize) -> u8 {
    let want = size.max(4096) as u64;
    for p in 0u8..=40 {
        let s = (2u64 | (p as u64 & 1)) << (p / 2 + 11);
        if s >= want {
            return p;
        }
    }
    40
}

pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFD, b'7', b'z', b'X', b'Z', 0x00];
    let flags = [0x00u8, 0x04]; // check type 4: CRC64
    out.extend_from_slice(&flags);
    out.extend_from_slice(&crc32(&flags).to_le_bytes());
    // block header: 12 bytes, one filter (LZMA2) with a one-byte property
    let mut header = vec![0x02, 0x00, 0x21, 0x01, dict_prop(data.len()), 0, 0, 0];
    let hc = crc32(&header);
    header.extend_from_slice(&hc.to_le_bytes());
    out.extend_from_slice(&header);
    // LZMA2: stored chunks, the first one resets the dictionary
    let mut body = Vec::with_capacity(data.len() + data.len() / 65536 * 3 + 8);
    for (i, c) in data.chunks(65536).enumerate() {
        body.push(if i == 0 { 0x01 } else { 0x02 });
        body.extend_from_slice(&((c.len() - 1) as u16).to_be_bytes());
        body.extend_from_slice(c);
    }
    body.push(0x00);
    let unpadded = header.len() + body.len() + 8;
    out.extend_from_slice(&body);
    while (header.len() + body.len()) % 4 != 0 {
        out.push(0);
        body.push(0);
    }
    out.extend_from_slice(&crc64(data).to_le_bytes());
    // index
    let mut index = vec![0x00];
    vli(1, &mut index);
    vli(unpadded as u64, &mut index);
    vli(data.len() as u64, &mut index);
    while index.len() % 4 != 0 {
        index.push(0);
    }
    let ic = crc32(&index);
    index.extend_from_slice(&ic.to_le_bytes());
    out.extend_from_slice(&index);
    // footer
    let backward = ((index.len() / 4) - 1) as u32;
    let mut footer = backward.to_le_bytes().to_vec();
    footer.extend_from_slice(&flags);
    out.extend_from_slice(&crc32(&footer).to_le_bytes());
    out.extend_from_slice(&footer);
    out.extend_from_slice(b"YZ");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn unpack(x: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        xz4rust::XzReader::new(std::io::Cursor::new(x.to_vec()))
            .read_to_end(&mut out)
            .expect("a valid xz stream");
        out
    }

    #[test]
    fn checksums_have_their_published_check_values() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc64(b"123456789"), 0x995D_C9BB_DF19_39FA);
    }

    #[test]
    fn an_independent_decoder_reads_what_we_write() {
        for n in [0usize, 1, 7, 4096, 65535, 65536, 65537, 200_000] {
            let data: Vec<u8> = (0..n).map(|i| (i * 31 % 251) as u8).collect();
            let x = compress(&data);
            assert_eq!(x.len() % 4, 0, "{n}");
            assert_eq!(unpack(&x), data, "{n} bytes");
        }
    }

    #[test]
    fn the_stream_framing_is_what_xz_utils_writes() {
        let x = compress(b"hello");
        assert_eq!(&x[..6], &[0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00]);
        assert_eq!(&x[6..8], &[0x00, 0x04]);
        assert_eq!(&x[x.len() - 2..], b"YZ");
        // the same header bytes as the Java plugin's streams (see the live sample): size 02, no flags, LZMA2, 1 property
        assert_eq!(&x[12..16], &[0x02, 0x00, 0x21, 0x01]);
        // a corrupted check is refused by the decoder
        let mut bad = x.clone();
        let at = x.len() - 12 - 8 - 12 - 2; // inside the CRC64 / index area
        bad[at] ^= 0xFF;
        let mut out = vec![];
        assert!(
            xz4rust::XzReader::new(std::io::Cursor::new(bad.clone()))
                .read_to_end(&mut out)
                .is_err()
        );
    }
}
