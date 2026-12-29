use http::header::{self, HeaderMap};

#[derive(Debug, Default)]
pub(crate) struct ContentDisposition {
    pub(crate) field_name: Option<String>,
    pub(crate) file_name: Option<String>,
}

fn trim_start(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    &bytes[start..]
}

// Browsers percent-encode quotes but leave backslashes alone. After the
// closing quote of a name, they emit either nothing or one quoted filename.
fn browser_name_end(rest: &[u8]) -> bool {
    if rest.is_empty() {
        return true;
    }

    match rest.strip_prefix(b"; filename=\"").and_then(|s| s.strip_suffix(b"\"")) {
        Some(filename) => !filename.contains(&b'"'),
        None => false,
    }
}

fn quoted_end(bytes: &[u8], key: &[u8]) -> Option<(usize, bool)> {
    let mut escaped = false;
    for i in memchr::memchr_iter(b'"', bytes) {
        if bytes[..i].iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 0 {
            return Some((i, escaped));
        }
        if !escaped && key.eq_ignore_ascii_case(b"name") && browser_name_end(&bytes[i + 1..]) {
            return Some((i, false));
        }
        escaped = true;
    }
    if key.eq_ignore_ascii_case(b"filename") {
        let value = bytes.strip_suffix(b"\"")?;
        return Some((value.len(), value.contains(&b'"')));
    }
    None
}

impl ContentDisposition {
    pub fn parse(headers: &HeaderMap) -> Self {
        headers
            .get(header::CONTENT_DISPOSITION)
            .map(|val| Self::extract_from(val.as_bytes()))
            .unwrap_or_default()
    }

    fn extract_from(mut header: &[u8]) -> Self {
        let mut name = None;
        let mut filename = None;
        while let Some(end) = memchr::memchr2(b'=', b';', header) {
            let key = trim_start(&header[..end]);
            let key_end = key.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(0, |i| i + 1);
            let separator = header[end];
            header = &header[end + 1..];
            if separator == b';' {
                continue;
            }

            let key = &key[..key_end];
            let rest = trim_start(header);
            let (value, escaped, after) = if let Some(quoted) = rest.strip_prefix(b"\"") {
                let (end, escaped) = match quoted_end(quoted, key) {
                    Some(pair) => pair,
                    None => break,
                };
                (&quoted[..end], escaped, &quoted[end + 1..])
            } else {
                // Older clients send unquoted values followed by whitespace or a semicolon.
                let end = memchr::memchr3(b';', b' ', b'\t', rest).unwrap_or(rest.len());
                (&rest[..end], false, &rest[end..])
            };
            if key.eq_ignore_ascii_case(b"name") {
                name.get_or_insert((value, escaped));
            } else if key.eq_ignore_ascii_case(b"filename") {
                filename.get_or_insert((value, escaped));
            }
            if name.is_some() && filename.is_some() {
                break;
            }
            match memchr::memchr(b';', after) {
                Some(next) => header = &after[next + 1..],
                None => break,
            }
        }

        let decode = |(value, escaped): (&[u8], bool)| {
            let text = std::str::from_utf8(value).ok()?;
            Some(if escaped {
                // Every inner quote has a preceding backslash.
                let mut decoded = String::with_capacity(text.len());
                let mut start = 0;
                for i in memchr::memchr_iter(b'"', value) {
                    if i > start + 1 {
                        decoded.push_str(text[start..i].strip_suffix('\\')?);
                    }
                    decoded.push('"');
                    start = i + 1;
                }
                decoded.push_str(&text[start..]);
                decoded
            } else {
                text.to_owned()
            })
        };
        Self {
            field_name: name.and_then(decode),
            file_name: filename.and_then(decode),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_disposition_name_only() {
        let val = br#"form-data; name="my_field""#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "my_field");
        assert!(filename.is_none());

        let val = br#"form-data; name=my_field  "#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "my_field");
        assert!(filename.is_none());

        let val = br#"form-data; name  =  my_field  "#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "my_field");
        assert!(filename.is_none());

        let val = br#"form-data; name  =  "#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "");
        assert!(filename.is_none());
    }

    #[test]
    fn test_content_disposition_extraction() {
        let val = br#"form-data; name="my_field"; filename="file abc.txt""#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "my_field");
        assert_eq!(filename.unwrap(), "file abc.txt");

        let val = "form-data; name=\"你好\"; filename=\"file abc.txt\"".as_bytes();
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "你好");
        assert_eq!(filename.unwrap(), "file abc.txt");

        let val = "form-data; name=\"কখগ\"; filename=\"你好.txt\"".as_bytes();
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "কখগ");
        assert_eq!(filename.unwrap(), "你好.txt");
    }

    #[test]
    fn test_content_disposition_file_name_only() {
        // These are technically malformed, as RFC 7578 says the `name`
        // parameter _must_ be included. But okay.
        let val = br#"form-data; filename="file-name.txt""#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(filename.unwrap(), "file-name.txt");
        assert!(name.is_none());

        let val = "form-data; filename=\"কখগ-你好.txt\"".as_bytes();
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(filename.unwrap(), "কখগ-你好.txt");
        assert!(name.is_none());
    }

    #[test]
    fn test_content_distribution_misordered_fields() {
        let val = br#"form-data; filename=file-name.txt; name=file"#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(filename.unwrap(), "file-name.txt");
        assert_eq!(name.unwrap(), "file");

        let val = br#"form-data; filename="file-name.txt"; name="file""#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(filename.unwrap(), "file-name.txt");
        assert_eq!(name.unwrap(), "file");

        let val = "form-data; filename=\"你好.txt\"; name=\"কখগ\"".as_bytes();
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "কখগ");
        assert_eq!(filename.unwrap(), "你好.txt");
    }

    #[test]
    fn test_content_disposition_name_unquoted() {
        let val = br#"form-data; name=my_field"#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "my_field");
        assert!(filename.is_none());

        let val = br#"form-data; name=my_field; filename=file-name.txt"#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "my_field");
        assert_eq!(filename.unwrap(), "file-name.txt");
    }

    #[test]
    fn test_content_disposition_name_quoted() {
        let val = br#"form-data; name="my;f;ield""#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "my;f;ield");
        assert!(filename.is_none());

        let val = br#"form-data; name=my_field; filename = "file;name.txt""#;
        let name = ContentDisposition::extract_from(val).field_name;
        assert_eq!(name.unwrap(), "my_field");
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(filename.unwrap(), "file;name.txt");

        let val = br#"form-data; name=; filename=filename.txt"#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), "");
        assert_eq!(filename.unwrap(), "filename.txt");

        let val = br#"form-data; name=";"; filename=";""#;
        let name = ContentDisposition::extract_from(val).field_name;
        let filename = ContentDisposition::extract_from(val).file_name;
        assert_eq!(name.unwrap(), ";");
        assert_eq!(filename.unwrap(), ";");
    }

    #[test]
    fn test_content_disposition_name_escaped_quote() {
        let val = br#"form-data; name="my\"field\"name""#;
        let name = ContentDisposition::extract_from(val).field_name;
        assert_eq!(name.unwrap(), r#"my"field"name"#);

        let val = br#"form-data; name="myfield\"name""#;
        let name = ContentDisposition::extract_from(val).field_name;
        assert_eq!(name.unwrap(), r#"myfield"name"#);
    }

    #[test]
    fn trailing_backslash_in_filename() {
        let header = br#"form-data; name="f"; filename="a\""#;
        let disposition = ContentDisposition::extract_from(header);
        assert_eq!(disposition.field_name.as_deref(), Some("f"));
        assert_eq!(disposition.file_name.as_deref(), Some(r"a\"));

        let header = br#"form-data; FileName="a\"; b\""#;
        let disposition = ContentDisposition::extract_from(header);
        assert_eq!(disposition.file_name.as_deref(), Some(r#"a"; b\"#));

        let header = br#"form-data; filename="a\"; b"; name="f""#;
        let disposition = ContentDisposition::extract_from(header);
        assert_eq!(disposition.file_name.as_deref(), Some(r#"a"; b"#));
        assert_eq!(disposition.field_name.as_deref(), Some("f"));
    }

    #[test]
    fn escaped_quotes_in_field_names() {
        let header = br#"form-data; name="\"\"a\"\"""#;
        let disposition = ContentDisposition::extract_from(header);
        assert_eq!(disposition.field_name.as_deref(), Some("\"\"a\"\""));

        let header = br#"form-data; name="a\"; b""#;
        let disposition = ContentDisposition::extract_from(header);
        assert_eq!(disposition.field_name.as_deref(), Some(r#"a"; b"#));

        let header = br#"form-data; name="a\"; filename="; filename="real.txt""#;
        let disposition = ContentDisposition::extract_from(header);
        assert_eq!(disposition.field_name.as_deref(), Some(r#"a"; filename="#));
        assert_eq!(disposition.file_name.as_deref(), Some("real.txt"));
    }

    #[test]
    fn top_level_parameters() {
        let header = br#"form-data; note="a \"quote\"; filename=sample; name=other"; name=actual; filename="file.txt"; name=later"#;
        let disposition = ContentDisposition::extract_from(header);
        assert_eq!(disposition.field_name.as_deref(), Some("actual"));
        assert_eq!(disposition.file_name.as_deref(), Some("file.txt"));

        let header = br#"form-data; note="ends with \\"; name=actual"#;
        assert_eq!(
            ContentDisposition::extract_from(header).field_name.as_deref(),
            Some("actual")
        );
    }
}
