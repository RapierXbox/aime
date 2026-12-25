//! Gmail leaves the charset and the encoded words of the sender as they are

use charset::Charset;
use google_gmail1::api::MessagePartHeader;

/// Gmail undoes the transfer encoding but leaves the charset of the sender, and a lot of German
/// mail is not utf-8. None if nothing says what the bytes are.
pub(super) fn decode_text(bytes: Vec<u8>, headers: Option<&[MessagePartHeader]>) -> Option<String> {
    let content_type = headers.and_then(|hs| {
        hs.iter().find_map(|h| {
            let name = h.name.as_deref()?;
            h.value
                .as_deref()
                .filter(|_| name.eq_ignore_ascii_case("content-type"))
        })
    });
    let bytes = match String::from_utf8(bytes) {
        // japanese iso-2022-jp and utf-16 can consist of bytes that pass as utf-8
        Ok(text) if content_type.is_none() || !is_seven_bit_encoding(&text) => return Some(text),
        Ok(text) => text.into_bytes(),
        Err(e) => e.into_bytes(),
    };
    let declared = mailparse::parse_content_type(content_type?)
        .params
        .remove("charset");
    // 8 bit text that calls itself ascii or nothing is windows-1252 nearly always
    let charset = declared
        .filter(|it| !it.eq_ignore_ascii_case("us-ascii"))
        .and_then(|it| Charset::for_label_no_replacement(it.as_bytes()))
        .or_else(|| Charset::for_label(b"windows-1252"))?;
    Some(charset.decode(&bytes).0.into_owned())
}

fn is_seven_bit_encoding(text: &str) -> bool {
    text.is_ascii() && text.contains(['\x1b', '\0'])
}

/// Names with umlauts arrive as `=?utf-8?q?...?=`. They are quoted again after decoding, so a comma
/// in a name does not turn into a second recipient.
pub(super) fn decode_addresses(value: String) -> String {
    // mailparse needs quadratic time, a huge header would stall the sync
    if value.len() > 64 * 1024 || !value.contains("=?") {
        return value;
    }
    let raw = format!("To: {value}\r\n\r\n");
    let Some(list) = mailparse::parse_headers(raw.as_bytes())
        .ok()
        .and_then(|(headers, _)| mailparse::addrparse_header(headers.first()?).ok())
    else {
        return value;
    };
    let singles: Vec<_> = list
        .iter()
        .flat_map(|address| match address {
            mailparse::MailAddr::Single(it) => std::slice::from_ref(it),
            mailparse::MailAddr::Group(group) => &group.addrs,
        })
        .collect();
    // only names may be encoded, an encoded address could smuggle in a second one
    let odd = |c: char| c.is_whitespace() || c.is_control() || "<>,;:\"".contains(c);
    if singles.iter().any(|it| it.addr.contains(odd)) {
        return value;
    }
    singles
        .iter()
        .map(|it| {
            let name = clean_name(it.display_name.as_deref().unwrap_or_default());
            if name.is_empty() {
                return it.addr.clone();
            }
            let name = name.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{name}\" <{}>", it.addr)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// No line breaks and no marks that turn the writing direction, which would disguise the address
fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .map(|c| match c {
            '\u{2028}' | '\u{2029}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(content_type: &str, bytes: &[u8]) -> String {
        let headers = [MessagePartHeader {
            name: Some("Content-Type".into()),
            value: Some(content_type.into()),
        }];
        decode_text(bytes.to_vec(), Some(&headers)).unwrap()
    }

    #[test]
    fn mail_in_other_charsets_is_read() {
        let latin = b"Gr\xfc\xdfe \x96 bis bald";
        for content_type in [
            "text/plain; charset=\"ISO-8859-1\"",
            "text/plain; charset=windows-1252",
            "text/plain; charset=us-ascii",
            "text/plain; charset=nonsense",
            "text/plain; charset=iso-2022-kr",
            "text/plain",
        ] {
            assert_eq!(
                read(content_type, latin),
                "Gr\u{fc}\u{df}e \u{2013} bis bald"
            );
        }
        assert_eq!(
            read("text/plain; charset=iso-8859-15", b"5 \xa4"),
            "5 \u{20ac}"
        );
        let japanese = "\u{65e5}\u{672c}";
        assert_eq!(
            read("text/plain; charset=iso-2022-jp", b"\x1b$BF|K\\\x1b(B"),
            japanese
        );
        assert_eq!(
            read("text/plain; charset=shift_jis", b"\x93\xfa\x96{"),
            japanese
        );
        assert_eq!(read("text/plain; charset=utf-16le", b"h\0i\0"), "hi");
        // already utf-8, whatever the header says
        assert_eq!(
            read("text/plain; charset=iso-2022-jp", japanese.as_bytes()),
            japanese
        );
    }

    #[test]
    fn encoded_names_are_decoded_and_stay_one_address() {
        let decoded = decode_addresses(
            "=?utf-8?q?M=C3=BCller=2C_J=C3=BCrgen?= <j@example.com>, b@example.com".into(),
        );
        assert_eq!(
            decoded,
            "\"M\u{fc}ller, J\u{fc}rgen\" <j@example.com>, b@example.com"
        );
        let parsed = crate::email::drafts::model::parse_addresses(&decoded).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "M\u{fc}ller, J\u{fc}rgen");
        // left alone when there is nothing to decode
        assert_eq!(decode_addresses("A <a@b.de>".into()), "A <a@b.de>");
    }

    #[test]
    fn encoded_words_can_not_disguise_or_add_an_address() {
        // line breaks, a null and a right to left override in the name
        assert_eq!(
            decode_addresses("=?utf-8?q?A=0D=0ABcc:=00=E2=80=AEB?= <a@example.com>".into()),
            "\"A  Bcc: B\" <a@example.com>"
        );
        // an address that decodes to two stays as it came, and no reply can be sent to it
        let two = "=?utf-8?q?a@example.com>,_<b@example.com?=";
        assert_eq!(decode_addresses(two.into()), two);
        assert!(crate::email::drafts::model::parse_addresses(two).is_err());
    }
}
