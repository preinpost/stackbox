/// Lowercase hexadecimal encoding, two digits per byte.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A shell single-quoted word, with the POSIX `'\''` escape for a quote inside it.
pub(crate) fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::{hex, sh_quote};

    #[test]
    fn sh_quote_wraps_in_single_quotes_and_escapes_embedded_ones() {
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r#"'it'\''s'"#);
        assert_eq!(sh_quote("'"), r#"''\'''"#);
        assert_eq!(sh_quote(r#"$x `y` \"#), r#"'$x `y` \'"#);
    }

    #[test]
    fn hex_is_lowercase_two_digits_per_byte() {
        assert_eq!(hex(&[]), "");
        assert_eq!(hex(&[0x00, 0x0a, 0xff, 0xAB]), "000affab");
    }
}
