// SPDX-License-Identifier: CC0-1.0

//! The BYTES of a MySQL statement, with the byte-string literals in it kept byte for byte.
//!
//! A `COM_QUERY` carries the statement as BYTES, and a MySQL statement is not required to be
//! text: a client writing a `BLOB`, `BINARY` or `VARBINARY` value puts the bytes of that value
//! in a string literal of the statement itself (`INSERT INTO t VALUES ('\0\x01\xff')`), and
//! "BLOB values are treated as binary strings (byte strings) … they have no character set"
//! (Reference Manual, "The BLOB and TEXT Types"). A statement carrying such a value is
//! therefore a byte string with no encoding, and reading it as TEXT destroys the value: a byte
//! that is no UTF-8 sequence becomes the replacement character, and a NUL ends the statement
//! where the engine behind this endpoint reads it.
//!
//! So a statement whose literals carry bytes no text can ([`bytes_no_text_can_carry`]) is read
//! HERE first: each such literal is rewritten as the HEXADECIMAL literal of exactly those
//! bytes — `X'0001FF'`, which "MySQL writes a hexadecimal value as a binary string" and which
//! the engine behind this endpoint reads as the same byte string — with the escape sequences
//! MySQL defines inside a literal resolved to the bytes they stand for. Every other literal,
//! and every other byte of the statement, is handed on exactly as it arrived, so a statement
//! that IS text takes the same path it always did.
//!
//! What this is NOT: a parser of the statement. It reads only what MySQL's "String Literals"
//! and "Comment Syntax" sections define — the quoting, the doubled quote, the backslash
//! escapes and where a comment ends — because that is all it takes to know where one literal
//! ends, and it reads it only for a statement that could carry such a literal at all.

/// The statement in `payload` as the engine is to be handed it: the bytes as text where they
/// are text, and with each literal of bytes no text can carry rewritten as the hexadecimal
/// literal of its own bytes.
#[must_use]
pub fn statement_text(payload: &[u8]) -> String {
    if plain_text(payload) {
        // The statement IS text: the one path every statement took before binary values
        // reached this endpoint, and the one the overwhelming majority take.
        return String::from_utf8_lossy(payload).into_owned();
    }
    with_byte_literals_as_hexadecimal(payload)
}

/// Whether `payload` is text the engine carries as it stands: valid UTF-8 with no escape
/// sequence and no NUL anywhere in it, so no literal of it can stand for bytes that are not
/// text.
fn plain_text(payload: &[u8]) -> bool {
    !payload.contains(&b'\\') && !payload.contains(&0) && ::std::str::from_utf8(payload).is_ok()
}

/// The byte introducer a client may write a byte-string literal with: `_binary'…'` says the
/// literal is a byte string, which is exactly what the hexadecimal literal replacing it says,
/// so the introducer goes with the literal it introduced.
const BINARY_INTRODUCER: &[u8] = b"_binary";

/// The statement with every literal that carries non-text bytes written as the hexadecimal
/// literal of those bytes; see this module's own notes.
fn with_byte_literals_as_hexadecimal(payload: &[u8]) -> String {
    let mut rendered: Vec<u8> = Vec::with_capacity(payload.len());
    let mut at = 0usize;
    while at < payload.len() {
        let byte = payload[at];
        // A COMMENT carries no value, and a quote inside one opens no literal: its span is
        // handed on as it arrived, so the literals around it are still framed by their own
        // quotes. The three forms are the ones MySQL's "Comment Syntax" defines.
        if let Some(next) = comment_ends(payload, at) {
            rendered.extend_from_slice(payload.get(at..next).unwrap_or_default());
            at = next;
            continue;
        }
        match byte {
            b'\'' | b'"' => {
                let (literal, next) = quoted_literal(payload, at, byte);
                match bytes_no_text_can_carry(&literal) {
                    Some(bytes) => {
                        // The introducer, where the client wrote one, belongs to the literal
                        // this replaces.
                        drop_the_introducer(&mut rendered);
                        rendered.extend_from_slice(hexadecimal_literal(&bytes).as_bytes());
                    }
                    None => rendered.extend_from_slice(payload.get(at..next).unwrap_or_default()),
                }
                at = next;
            }
            // A quoted IDENTIFIER, which carries no value: handed on as it arrived.
            b'`' => {
                let (_, next) = quoted_literal(payload, at, b'`');
                rendered.extend_from_slice(payload.get(at..next).unwrap_or_default());
                at = next;
            }
            _ => {
                rendered.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&rendered).into_owned()
}

/// Where the comment `payload` opens at `at` ENDS, or `None` where no comment opens there.
///
/// The three forms MySQL's "Comment Syntax" defines: `#` and `-- ` (the double dash requires
/// the space, or a newline, after it) to the end of the line, and `/* … */`, which ends with
/// the statement where it was never closed.
fn comment_ends(payload: &[u8], at: usize) -> Option<usize> {
    let rest = payload.get(at..)?;
    let to_end_of_line = |from: usize| {
        let end = payload
            .get(from..)
            .and_then(|rest| rest.iter().position(|byte| *byte == b'\n'))
            .map_or(payload.len(), |line| from + line + 1);
        Some(end)
    };
    if rest.first() == Some(&b'#') {
        return to_end_of_line(at + 1);
    }
    if rest.starts_with(b"--")
        && matches!(rest.get(2), None | Some(b' ') | Some(b'\t') | Some(b'\n'))
    {
        return to_end_of_line(at + 2);
    }
    if rest.starts_with(b"/*") {
        let end = rest
            .windows(2)
            .skip(2)
            .position(|pair| pair == b"*/")
            .map_or(payload.len(), |closed| at + closed + 4);
        return Some(end.min(payload.len()));
    }
    None
}

/// Take the `_binary` introducer off what has been rendered so far, where that is what it ends
/// with: the literal it introduces is about to be written as a hexadecimal one, which carries
/// the same fact.
fn drop_the_introducer(rendered: &mut Vec<u8>) {
    let introduced = rendered
        .len()
        .checked_sub(BINARY_INTRODUCER.len())
        .is_some_and(|from| {
            rendered
                .get(from..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(BINARY_INTRODUCER))
        });
    if introduced {
        rendered.truncate(rendered.len() - BINARY_INTRODUCER.len());
    }
}

/// The literal `payload` opens at `at` with the quote `quote`, as its RAW bytes — the quotes
/// and the escapes exactly as the client wrote them — and where it ends.
///
/// A literal ends at the first quote of its own kind that is neither escaped by a backslash
/// nor doubled, which is how MySQL's own lexer reads one; a literal the client never closed
/// ends with the statement, and the engine answers for the syntax error it is.
fn quoted_literal(payload: &[u8], at: usize, quote: u8) -> (Vec<u8>, usize) {
    let mut literal = vec![quote];
    let mut cursor = at + 1;
    while cursor < payload.len() {
        let byte = payload[cursor];
        if byte == b'\\' {
            literal.push(byte);
            if let Some(escaped) = payload.get(cursor + 1) {
                literal.push(*escaped);
            }
            cursor += 2;
            continue;
        }
        if byte == quote {
            literal.push(byte);
            cursor += 1;
            // The doubled quote stands for the quote itself and the literal carries on.
            if payload.get(cursor) == Some(&quote) {
                literal.push(quote);
                cursor += 1;
                continue;
            }
            return (literal, cursor);
        }
        literal.push(byte);
        cursor += 1;
    }
    (literal, payload.len())
}

/// The BYTES a literal stands for, where it carries bytes no text can — a byte that is no
/// UTF-8 sequence, or a NUL, which ends the statement where the engine reads it — and `None`
/// for a literal of text, which is handed on exactly as the client wrote it.
fn bytes_no_text_can_carry(literal: &[u8]) -> Option<Vec<u8>> {
    let bytes = resolved_bytes(literal)?;
    let carried_as_text = !bytes.contains(&0) && ::std::str::from_utf8(&bytes).is_ok();
    (!carried_as_text).then_some(bytes)
}

/// The bytes a literal stands for, with the escape sequences MySQL's "String Literals" section
/// defines resolved: `\0`, `\'`, `\"`, `\b`, `\n`, `\r`, `\t`, `\Z` and `\\` stand for the
/// bytes it lists, a doubled quote stands for that quote, and "for all other escape sequences,
/// backslash is ignored".
fn resolved_bytes(literal: &[u8]) -> Option<Vec<u8>> {
    let quote = *literal.first()?;
    let inner = literal
        .get(1..)
        .and_then(|rest| rest.strip_suffix(&[quote]).or(Some(rest)))?;
    let mut bytes = Vec::with_capacity(inner.len());
    let mut at = 0usize;
    while at < inner.len() {
        let byte = inner[at];
        if byte == b'\\' {
            match inner.get(at + 1) {
                Some(escaped) => {
                    bytes.push(escaped_byte(*escaped));
                    at += 2;
                }
                None => {
                    bytes.push(byte);
                    at += 1;
                }
            }
            continue;
        }
        if byte == quote && inner.get(at + 1) == Some(&quote) {
            bytes.push(quote);
            at += 2;
            continue;
        }
        bytes.push(byte);
        at += 1;
    }
    Some(bytes)
}

/// The byte an escape sequence stands for; see [`resolved_bytes`].
fn escaped_byte(escaped: u8) -> u8 {
    match escaped {
        b'0' => 0x00,
        b'b' => 0x08,
        b'n' => 0x0a,
        b'r' => 0x0d,
        b't' => 0x09,
        b'Z' => 0x1a,
        // "For all other escape sequences, backslash is ignored", so the character stands for
        // itself — which covers `\'`, `\"` and `\\` as well.
        other => other,
    }
}

/// `bytes` as the hexadecimal literal of exactly those bytes, which both MySQL and the engine
/// behind this endpoint read as a byte string.
fn hexadecimal_literal(bytes: &[u8]) -> String {
    format!("X'{}'", ::hex::encode_upper(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a statement whose bytes are text is handed on exactly as it arrived, and one
    /// carrying a literal of bytes that are no text carries that literal's own bytes as a
    /// hexadecimal literal instead.
    #[test]
    fn a_literal_of_bytes_reaches_the_engine_as_those_bytes() {
        let rows: &[(&str, &[u8], &str)] = &[
            // (case, the bytes the client sent, the statement the engine is handed)
            (
                "a statement that is text",
                b"SELECT 'ok'",
                "SELECT 'ok'",
            ),
            (
                "text with multi-byte characters",
                "INSERT INTO t VALUES ('\u{e4}\u{3042}')".as_bytes(),
                "INSERT INTO t VALUES ('\u{e4}\u{3042}')",
            ),
            (
                "the bytes of a blob, escaped as a client escapes them",
                b"INSERT INTO u VALUES (1, '\\0\x01\xff\xde\xad\xbe\xef')",
                "INSERT INTO u VALUES (1, X'0001FFDEADBEEF')",
            ),
            (
                "the same bytes behind the binary introducer",
                b"INSERT INTO u VALUES (_binary'\\0\x01\xff\xde\xad\xbe\xef')",
                "INSERT INTO u VALUES (X'0001FFDEADBEEF')",
            ),
            (
                "one byte literal beside a text one",
                b"INSERT INTO u VALUES ('\xff\xfe', 'note')",
                "INSERT INTO u VALUES (X'FFFE', 'note')",
            ),
            (
                "a quote escaped inside the bytes",
                b"INSERT INTO u VALUES ('\\'\xff')",
                "INSERT INTO u VALUES (X'27FF')",
            ),
            (
                "a doubled quote inside the bytes",
                b"INSERT INTO u VALUES ('''\xff')",
                "INSERT INTO u VALUES (X'27FF')",
            ),
            (
                "a backslash and a newline inside the bytes",
                b"INSERT INTO u VALUES ('\\\\\\n\xff')",
                "INSERT INTO u VALUES (X'5C0AFF')",
            ),
            (
                "a double-quoted literal of bytes",
                b"INSERT INTO u VALUES (\"\xff\xee\")",
                "INSERT INTO u VALUES (X'FFEE')",
            ),
            (
                "every byte a client escapes, which no text carries either",
                b"INSERT INTO u VALUES ('\\0\\'\\\"\\\\\\n\\r\\Z')",
                "INSERT INTO u VALUES (X'0027225C0A0D1A')",
            ),
            (
                "a backslash escape in a literal of text",
                b"INSERT INTO u VALUES ('C:\\temp')",
                "INSERT INTO u VALUES ('C:\\temp')",
            ),
            (
                "an identifier beside a literal of bytes",
                b"INSERT INTO `u` (`blob_col`) VALUES ('\xff')",
                "INSERT INTO `u` (`blob_col`) VALUES (X'FF')",
            ),
            (
                "a quote inside a block comment, which opens no literal",
                b"/* don't */ INSERT INTO u VALUES ('\xff\xfe')",
                "/* don't */ INSERT INTO u VALUES (X'FFFE')",
            ),
            (
                "a quote inside a line comment",
                b"INSERT INTO u VALUES ('\xff') -- don't\n",
                "INSERT INTO u VALUES (X'FF') -- don't\n",
            ),
            (
                "a quote inside a hash comment",
                b"INSERT INTO u VALUES ('\xff') # don't\n",
                "INSERT INTO u VALUES (X'FF') # don't\n",
            ),
            (
                "a block comment that was never closed",
                b"INSERT INTO u VALUES ('\xff') /* don't",
                "INSERT INTO u VALUES (X'FF') /* don't",
            ),
            (
                "a double dash that is an operator and not a comment",
                b"UPDATE u SET id = 1 --1 WHERE blob_col = '\xff'",
                "UPDATE u SET id = 1 --1 WHERE blob_col = X'FF'",
            ),
        ];
        for (case, sent, expected) in rows {
            let actual = statement_text(sent);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
