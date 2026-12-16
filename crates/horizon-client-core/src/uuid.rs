//! UUIDs as vanilla's four-int form, to and from their text form.

pub fn uuid_text(u: [i32; 4]) -> String {
    // one allocation and no `format!`: it runs once per mob wherever a scoreboard name is asked
    let mut out = String::with_capacity(36);
    let digits = u
        .iter()
        .flat_map(|v| (0..8).rev().map(move |n| (*v as u32 >> (n * 4)) & 15));
    for (i, d) in digits.enumerate() {
        if matches!(i, 8 | 12 | 16 | 20) {
            out.push('-');
        }
        out.push(char::from(b"0123456789abcdef"[d as usize]));
    }
    out
}
pub fn uuid_from_text(s: &str) -> Option<[i32; 4]> {
    let mut hex = [0u8; 32];
    let mut len = 0;
    for b in s.bytes() {
        if b == b'-' {
            continue;
        }
        if !b.is_ascii_hexdigit() || len >= 32 {
            return None;
        }
        hex[len] = b;
        len += 1;
    }
    if len != 32 {
        return None;
    }
    let hex = std::str::from_utf8(&hex).ok()?;
    let mut out = [0i32; 4];
    for (i, v) in out.iter_mut().enumerate() {
        *v = u32::from_str_radix(&hex[i * 8..i * 8 + 8], 16).ok()? as i32;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_from_text_rejects_multibyte_and_non_hex() {
        assert_eq!(uuid_from_text("€€€€€€€€€€aa"), None);
        assert_eq!(uuid_from_text("€€€€€€€€€€aa----"), None);
        assert_eq!(uuid_from_text("+0000001-0000-0000-0000-000000000000"), None);
        assert_eq!(uuid_from_text("00000000-0000-0000-0000-00000000000g"), None);
        assert_eq!(uuid_from_text(""), None);
    }

    #[test]
    fn uuid_text_is_the_dashed_lowercase_form() {
        assert_eq!(
            uuid_text([0x0123_4567, -0x7654_3211, 0x000a_bcde, -1]),
            "01234567-89ab-cdef-000a-bcdeffffffff"
        );
    }

    #[test]
    fn uuid_from_text_parses_hex_and_dashes() {
        let u = [0x01234567, -0x76543211, 0x01234567, -0x76543211];
        let text = uuid_text(u);
        assert_eq!(uuid_from_text(&text), Some(u));
        let undashed: String = text.chars().filter(|c| *c != '-').collect();
        assert_eq!(uuid_from_text(&undashed), Some(u));
    }
}
