// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a column declared with an EXACT type HOLDS, over both engine
//! wires.
//!
//! The rules under test:
//!
//! * a column of an exact numeric type — PostgreSQL's `numeric(p, s)`, MySQL's `decimal(p, s)`
//!   and the other spellings of the same type, and MySQL's `BIGINT UNSIGNED` — returns the
//!   value written for it DIGIT FOR DIGIT, for every value inside its declared precision and
//!   scale, and no value is answered as the nearest binary floating-point number to it. A
//!   value whose fractional digits run past the declared scale is rounded to that scale, which
//!   is what the declaration asks for; a value whose whole part no longer fits the declared
//!   precision, or that lies outside the published range of the type, is REFUSED;
//! * a BYTE STRING column (`BLOB`) returns the bytes written for it, byte for byte and length
//!   for length, with nothing decoded as text on the way in or out.
//!
//! The rows span what the rules generalise over: for the decimals, the value's magnitude
//! (inside a double's mantissa, past it, at the declared precision's bound), its sign, its
//! scale (zero, the declared scale, more digits than the declaration carries), the declaration
//! itself (a scale, a bare precision, no precision at all) and how the value reaches the server
//! (a literal of the statement, a bound parameter); for the unsigned integer, zero, the signed
//! 64-bit maximum, the first value past it and the published unsigned maximum; and for the byte
//! string, bytes that are no UTF-8 sequence at all, bytes a client has to escape (the NUL, the
//! quote, the backslash), the empty value and bytes that do spell text.
//!
//! Sources: PostgreSQL's "Numeric Types" ("the precision must be positive, the scale may be …",
//! "the value will be rounded to the specified number of fractional digits"), the MySQL
//! Reference Manual's "Fixed-Point Types (Exact Value) - DECIMAL, NUMERIC", its "Integer Types
//! (Exact Value)" table (`BIGINT UNSIGNED`: 0 to 18446744073709551615) and its "The BLOB and
//! TEXT Types" ("BLOB values are treated as binary strings (byte strings) … they have no
//! character set").

use crate::db_instance_engine_endpoint::{
    available_instance, mysql_login, postgres_login, MySqlSession, PostgresSession, Transport,
    DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::emulator;

/// Open a session as the master user on a PostgreSQL instance's published endpoint.
async fn postgres_session(address: &str, port: u16) -> PostgresSession {
    postgres_login(
        address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted")
}

/// Open a session as the master user on a MySQL instance's published endpoint.
async fn mysql_session(address: &str, port: u16) -> MySqlSession {
    mysql_login(
        address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted")
}

#[tokio::test]
async fn an_exact_decimal_column_returns_every_digit_of_the_value_written_for_it() {
    let router = emulator();
    let (address, port) =
        available_instance(&router, "emu-exact-numeric-pg", "postgres", &[]).await;
    let mut session = postgres_session(&address, port).await;
    session
        .query(
            "CREATE TABLE ledger (id integer PRIMARY KEY, scaled numeric(20,5), \
             wide decimal(38,9), whole numeric(12), free numeric)",
        )
        .await
        .expect("the table is created");

    // (case, the column, the value written, what the column must return)
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a value past a double's mantissa",
            "scaled",
            "123456789012345.12345",
            "123456789012345.12345",
        ),
        (
            "a small negative value at the declared scale",
            "scaled",
            "-0.00001",
            "-0.00001",
        ),
        (
            "a whole number written for a scaled column",
            "scaled",
            "42",
            "42.00000",
        ),
        (
            "the greatest value the declared precision holds",
            "scaled",
            "999999999999999.99999",
            "999999999999999.99999",
        ),
        (
            "the least value the declared precision holds",
            "scaled",
            "-999999999999999.99999",
            "-999999999999999.99999",
        ),
        (
            "more fractional digits than the declaration carries",
            "scaled",
            "1.234567",
            "1.23457",
        ),
        ("zero", "scaled", "0", "0.00000"),
        (
            "a 38-digit value",
            "wide",
            "12345678901234567890123456789.123456789",
            "12345678901234567890123456789.123456789",
        ),
        (
            "the same value negated",
            "wide",
            "-12345678901234567890123456789.123456789",
            "-12345678901234567890123456789.123456789",
        ),
        (
            "a bare precision, which is a scale of zero",
            "whole",
            "123456789012",
            "123456789012",
        ),
        (
            "a value of arbitrary precision",
            "free",
            "0.12345678901234567890123",
            "0.12345678901234567890123",
        ),
        (
            "a long whole number of arbitrary precision",
            "free",
            "123456789012345678901234567890",
            "123456789012345678901234567890",
        ),
    ];
    for (at, (case, column, written, expected)) in rows.iter().enumerate() {
        let id = at + 1;
        session
            .query(&format!(
                "INSERT INTO ledger (id, {column}) VALUES ({id}, {written})"
            ))
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be written, got {refusal:?}"));
        let answer = session
            .query(&format!("SELECT {column} FROM ledger WHERE id = {id}"))
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be read, got {refusal:?}"));
        let actual = answer.only();
        assert_eq!(
            actual,
            Some(*expected),
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // The same rule for a value the client BOUND to the statement rather than wrote in it,
    // which is how a driver sends a decimal of its own type.
    let bound = session
        .query_with_params(
            "INSERT INTO ledger (id, scaled, wide) VALUES ($1, $2, $3)",
            &["100", "98765432109876.54321", "-0.000000001"],
        )
        .await
        .expect("the bound row is written");
    assert_eq!(
        bound.rows.len(),
        0,
        "an insert answers with no rows, got {:?}",
        bound.rows
    );
    let answer = session
        .query("SELECT scaled, wide FROM ledger WHERE id = 100")
        .await
        .expect("the bound row is read");
    assert_eq!(
        answer.rows,
        vec![vec![
            Some("98765432109876.54321".to_string()),
            Some("-0.000000001".to_string()),
        ]],
        "a bound value must be held exactly as a written one is, got {:?}",
        answer.rows
    );

    // And the BULK LOAD path, which writes a value for a column of the same table through the
    // same rule: `COPY … FROM STDIN` loads each record as a row of it.
    session
        .copy_in(
            "COPY ledger (id, scaled, wide) FROM STDIN",
            "500\t98765432109876.54321\t-12345678901234567890123456789.123456789\n",
        )
        .await
        .expect("the copy is loaded");
    let loaded = session
        .query("SELECT scaled, wide FROM ledger WHERE id = 500")
        .await
        .expect("the loaded row is read");
    assert_eq!(
        loaded.rows,
        vec![vec![
            Some("98765432109876.54321".to_string()),
            Some("-12345678901234567890123456789.123456789".to_string()),
        ]],
        "a bulk-loaded value must be held exactly as a written one is, got {:?}",
        loaded.rows
    );

    // An AGGREGATE over such a column is folded on the digits too, not added up as doubles:
    // the sum of two values a double cannot hold apart is the exact total.
    session
        .query("CREATE TABLE totals (id integer PRIMARY KEY, amount numeric(30,5))")
        .await
        .expect("the table is created");
    session
        .query("INSERT INTO totals VALUES (1, 123456789012345.12345), (2, 0.00001)")
        .await
        .expect("the rows are written");
    let total = session
        .query("SELECT sum(amount) FROM totals")
        .await
        .expect("the total is read");
    assert_eq!(
        total.only(),
        Some("123456789012345.12346"),
        "the total of an exact-decimal column must carry every digit, got {:?}",
        total.rows
    );

    // And the refusal: a value whose whole part no longer fits the declared precision is out
    // of range (PostgreSQL's `numeric_field_overflow`, SQLSTATE 22003) rather than rounded.
    for (case, column, written) in [
        ("one digit past the precision", "scaled", "1234567890123456.0"),
        (
            "past the precision after rounding to the scale",
            "scaled",
            "999999999999999.999999",
        ),
        (
            "past a bare precision",
            "whole",
            "1234567890123",
        ),
    ] {
        let refusal = session
            .query(&format!(
                "INSERT INTO ledger (id, {column}) VALUES (900, {written})"
            ))
            .await;
        let refusal = refusal.expect_err(&format!(
            "case {case:?}: a value past the declared precision must be refused"
        ));
        assert_eq!(
            refusal.code, "22003",
            "case {case:?}: expected SQLSTATE 22003, got {refusal:?}"
        );
    }
}

#[tokio::test]
async fn a_mysql_exact_column_and_a_byte_string_column_return_what_was_written() {
    let router = emulator();
    let (address, port) = available_instance(&router, "emu-exact-numeric-mysql", "mysql", &[]).await;
    let mut session = mysql_session(&address, port).await;
    session
        .query(
            "CREATE TABLE readings (id INT PRIMARY KEY, big_val BIGINT UNSIGNED, \
             dec_val DECIMAL(38,9), blob_col BLOB, note_val VARCHAR(64)) ENGINE=InnoDB",
        )
        .await
        .expect("the table is created");

    // The unsigned 64-bit integer, across the range its declaration publishes: the engine's
    // own integers carry the lower half, and the upper half is where a double would round.
    // (case, the value written, what the column must return)
    let unsigned: &[(&str, &str, &str)] = &[
        ("zero", "0", "0"),
        ("a small value", "7", "7"),
        (
            "the signed 64-bit maximum",
            "9223372036854775807",
            "9223372036854775807",
        ),
        (
            "the first value past the signed maximum",
            "9223372036854775808",
            "9223372036854775808",
        ),
        (
            "a value past a double's mantissa",
            "9007199254740993",
            "9007199254740993",
        ),
        (
            "the published unsigned maximum",
            "18446744073709551615",
            "18446744073709551615",
        ),
    ];
    for (at, (case, written, expected)) in unsigned.iter().enumerate() {
        let id = at + 1;
        session
            .query(&format!(
                "INSERT INTO readings (id, big_val) VALUES ({id}, {written})"
            ))
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be written, got {refusal:?}"));
        let answer = session
            .query(&format!("SELECT big_val FROM readings WHERE id = {id}"))
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be read, got {refusal:?}"));
        let actual = answer.only();
        assert_eq!(
            actual,
            Some(*expected),
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        // `MYSQL_TYPE_LONGLONG` with `UNSIGNED_FLAG`, which is how a driver knows to read the
        // value as a 64-bit unsigned integer and not as a float.
        let described = session
            .query_bytes(
                format!("SELECT big_val FROM readings WHERE id = {id}").as_bytes(),
            )
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be described, got {refusal:?}"));
        assert_eq!(
            (described.type_oids.first(), described.flags.first()),
            (Some(&8), Some(&0x0020)),
            "case {case:?}: the column must be described as an unsigned LONGLONG, got {:?}",
            (&described.type_oids, &described.flags)
        );
    }

    // The exact decimal, which MySQL spells `DECIMAL(p, s)`.
    let decimals: &[(&str, &str, &str)] = &[
        (
            "the 38-digit value",
            "12345678901234567890123456789.123456789",
            "12345678901234567890123456789.123456789",
        ),
        (
            "a negative value past a double's mantissa",
            "-12345678901234567890123456789.123456789",
            "-12345678901234567890123456789.123456789",
        ),
        ("a whole number", "12", "12.000000000"),
        (
            "more fractional digits than the declaration carries",
            "0.1234567891",
            "0.123456789",
        ),
    ];
    for (at, (case, written, expected)) in decimals.iter().enumerate() {
        let id = 100 + at;
        session
            .query(&format!(
                "INSERT INTO readings (id, dec_val) VALUES ({id}, {written})"
            ))
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be written, got {refusal:?}"));
        let answer = session
            .query(&format!("SELECT dec_val FROM readings WHERE id = {id}"))
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be read, got {refusal:?}"));
        let actual = answer.only();
        assert_eq!(
            actual,
            Some(*expected),
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // The BYTE STRING column: the bytes a client wrote, back byte for byte.
    let blobs: &[(&str, &[u8])] = &[
        ("bytes that are no UTF-8 sequence", &[0x00, 0x01, 0xff, 0xde, 0xad, 0xbe, 0xef]),
        ("every byte a client must escape", &[0x00, b'\'', b'"', b'\\', b'\n', b'\r', 0x1a]),
        ("high bytes only", &[0xff, 0xfe, 0xfd, 0xfc]),
        ("the empty value", &[]),
        ("bytes that do spell text", b"a plain note"),
        ("a byte string with a NUL inside it", &[b'a', 0x00, b'b']),
    ];
    for (at, (case, bytes)) in blobs.iter().enumerate() {
        let id = 200 + at;
        let mut insert =
            format!("INSERT INTO readings (id, blob_col) VALUES ({id}, '").into_bytes();
        insert.extend_from_slice(&as_a_client_escapes_it(bytes));
        insert.extend_from_slice(b"')");
        session
            .query_bytes(&insert)
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be written, got {refusal:?}"));
        let answer = session
            .query_bytes(format!("SELECT blob_col FROM readings WHERE id = {id}").as_bytes())
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the row must be read, got {refusal:?}"));
        let actual = answer
            .rows
            .first()
            .and_then(|row| row.first())
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the row must carry its one value"));
        assert_eq!(
            actual.as_deref(),
            Some(*bytes),
            "case {case:?}: expected {bytes:?}, got {actual:?}"
        );
    }

    // A value outside the published range of the type is refused, in the words MySQL words
    // that condition with: `ER_WARN_DATA_OUT_OF_RANGE` (1264), naming the column and the row.
    for (case, column, written) in [
        (
            "one past the unsigned maximum",
            "big_val",
            "18446744073709551616",
        ),
        ("a negative value", "big_val", "-1"),
    ] {
        let refusal = session
            .query(&format!(
                "INSERT INTO readings (id, {column}) VALUES (900, {written})"
            ))
            .await
            .expect_err(&format!(
                "case {case:?}: a value outside the type's range must be refused"
            ));
        assert_eq!(
            refusal.code, "1264",
            "case {case:?}: expected error 1264, got {refusal:?}"
        );
        assert_eq!(
            refusal.message,
            format!("Out of range value for column '{column}' at row 1"),
            "case {case:?}: expected MySQL's own sentence, got {refusal:?}"
        );
    }
}

/// `bytes` as a client writes them inside a string literal of a statement: the sequences
/// MySQL's "String Literals" section defines for the bytes that cannot stand for themselves
/// (the NUL, the quotes, the backslash, the newline, the carriage return and `\Z`), and every
/// other byte as itself — which is exactly what a driver's own escaping produces.
fn as_a_client_escapes_it(bytes: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(bytes.len());
    for byte in bytes {
        match byte {
            0x00 => escaped.extend_from_slice(br"\0"),
            b'\'' => escaped.extend_from_slice(br"\'"),
            b'"' => escaped.extend_from_slice(br#"\""#),
            b'\\' => escaped.extend_from_slice(br"\\"),
            b'\n' => escaped.extend_from_slice(br"\n"),
            b'\r' => escaped.extend_from_slice(br"\r"),
            0x1a => escaped.extend_from_slice(br"\Z"),
            other => escaped.push(*other),
        }
    }
    escaped
}
