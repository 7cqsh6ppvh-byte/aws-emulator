// SPDX-License-Identifier: CC0-1.0

//! What a served cluster's RESP wire DOES with the keys a client writes: the options and
//! error classes of the string commands, the fields of a hash, and the type a key holds.
//!
//! The rules under test, each over a SET of inputs rather than one recorded request:
//!
//! * a string command honours its own options (`NX`, `XX`, `GET`, `KEEPTTL`, `EX`) and
//!   answers the engine's own error class for an argument outside its domain — an integer
//!   command given a value that is not an integer, a float command given one that is not a
//!   float, an expiry that is not in the future, and an option the command does not have;
//! * every key holds a value of ONE data type, which `TYPE` reports, and a command defined
//!   on one type is refused on a key holding another with the engine's wrong-type error,
//!   while the commands that work on the KEY rather than its value serve either type;
//! * a hash's fields are read and written per field, and a hash left with no field at all is
//!   gone.
//!
//! The harness is the parent suite's ([`super`]): one `MultiServiceRouter` with this service
//! mounted on one shared engine, the cluster stood up over `awsJson1_1` exactly as a client
//! stands one up, and the RESP session opened on the address the control plane published.

use serde_json::json;

use super::{available_cluster, command, open_in_vpc, served_router, Resp};

/// The built-in ACL every account holds, whose `default` user a session may act as without a
/// credential — so the cases below need no `AUTH` of their own.
const OPEN_ACCESS: &str = "open-access";

/// What one command sent on a session must be answered.
#[derive(Debug)]
enum Answer {
    /// A status reply holding exactly this text.
    Status(&'static str),
    /// A bulk string holding exactly this text.
    Bulk(&'static str),
    /// An integer reply.
    Integer(i64),
    /// The null reply.
    Nil,
    /// An array of bulk strings and nulls: `None` is a null element.
    Array(&'static [Option<&'static str>]),
    /// An error reply whose whole message is this text.
    Error(&'static str),
}

/// The wrong-type refusal the engine answers a command sent against a key holding another
/// data type, which is fixed text naming nothing of the request.
const WRONG_TYPE: &str = "WRONGTYPE Operation against a key holding the wrong kind of value";

/// The refusal a command that reads an integer answers for a value that is not one.
const NOT_AN_INTEGER: &str = "ERR value is not an integer or out of range";

/// Stand up a cluster of this suite's own and open a RESP session on the address the
/// control plane published for it.
///
/// The router and the engine are handed back with the session so the cluster they serve it
/// from lives as long as the case does.
async fn session_on(
    name: &str,
    case: &str,
) -> (
    smithy_server_runtime::MultiServiceRouter,
    std::sync::Arc<engine::InMemoryEngine>,
    super::Session,
) {
    let (router, engine) = served_router();
    let (address, port) = available_cluster(
        &router,
        name,
        &[
            ("ACLName", json!(OPEN_ACCESS)),
            ("Engine", json!("valkey")),
            ("EngineVersion", json!("7.3")),
            ("TLSEnabled", json!(true)),
        ],
        case,
    )
    .await;
    let session = open_in_vpc(&engine, case, &address, port, true).await;
    (router, engine, session)
}

/// Send each `(command, answer)` row in order and assert the reply, naming the case and the
/// command in every assertion.
async fn exchange(case: &str, session: &mut super::Session, rows: &[(&[&str], Answer)]) {
    for (sent, expected) in rows {
        let answered = command(case, session, sent).await;
        let wanted = match expected {
            Answer::Status(text) => Resp::Status((*text).to_string()),
            Answer::Bulk(text) => Resp::Bulk((*text).to_string()),
            Answer::Integer(value) => Resp::Integer(*value),
            Answer::Nil => Resp::Nil,
            Answer::Array(elements) => Resp::Array(
                elements
                    .iter()
                    .map(|element| match element {
                        Some(text) => Resp::Bulk((*text).to_string()),
                        None => Resp::Nil,
                    })
                    .collect(),
            ),
            Answer::Error(message) => Resp::Error((*message).to_string()),
        };
        assert_eq!(
            answered, wanted,
            "case {case:?}: {sent:?} must answer {wanted:?}, got {answered:?}"
        );
    }
}

/// RULE: a string command honours the options the engine documents for it — `NX` writes only
/// where the key is absent and `XX` only where it is present, each answering the null reply
/// when its condition fails; `GET` answers what the key held; `KEEPTTL` keeps the life the
/// key had and `EX` gives it a new one — and an argument outside the command's own domain is
/// refused with the engine's error class for it rather than written.
///
/// The rows span what the rule generalises over: which option is given, whether the key is
/// there, whether the value read is in the command's numeric domain (integer, float, neither)
/// and which part of the command the bad argument is in.
#[tokio::test]
async fn string_commands_honour_their_options_and_error_classes() {
    let case = "string options and error classes";
    let (_router, _engine, mut session) = session_on("strings", case).await;
    let rows: &[(&[&str], Answer)] = &[
        // The conditional writes, each in the state its condition is about.
        (&["SET", "s", "first"], Answer::Status("OK")),
        (&["SET", "s", "second", "NX"], Answer::Nil),
        (&["GET", "s"], Answer::Bulk("first")),
        (&["SET", "absent", "value", "XX"], Answer::Nil),
        (&["EXISTS", "absent"], Answer::Integer(0)),
        (&["SET", "s", "second", "XX"], Answer::Status("OK")),
        // `GET` answers what the key HELD, which is the value before this write.
        (&["SET", "s", "third", "GET"], Answer::Bulk("second")),
        (&["SET", "minted", "value", "GET"], Answer::Nil),
        (&["GET", "s"], Answer::Bulk("third")),
        // The byte-level string commands.
        (&["APPEND", "s", "!"], Answer::Integer(6)),
        (&["STRLEN", "s"], Answer::Integer(6)),
        (&["GETRANGE", "s", "0", "2"], Answer::Bulk("thi")),
        (&["GETRANGE", "s", "-2", "-1"], Answer::Bulk("d!")),
        (&["SETRANGE", "s", "0", "T"], Answer::Integer(6)),
        (&["GET", "s"], Answer::Bulk("Third!")),
        (&["GETDEL", "s"], Answer::Bulk("Third!")),
        (&["EXISTS", "s"], Answer::Integer(0)),
        (&["GETDEL", "s"], Answer::Nil),
        (&["STRLEN", "s"], Answer::Integer(0)),
        // The numeric commands, each over the domain it reads: an integer one, a float one,
        // and a value in neither.
        (&["SET", "n", "15"], Answer::Status("OK")),
        (&["INCR", "n"], Answer::Integer(16)),
        (&["INCRBY", "n", "4"], Answer::Integer(20)),
        (&["DECRBY", "n", "5"], Answer::Integer(15)),
        (&["INCRBYFLOAT", "n", "0.5"], Answer::Bulk("15.5")),
        // A float value is no longer in the integer command's domain.
        (&["INCR", "n"], Answer::Error(NOT_AN_INTEGER)),
        (&["INCRBY", "n", "1"], Answer::Error(NOT_AN_INTEGER)),
        // …and a float command keeps serving it, answering a whole result without a
        // fraction.
        (&["INCRBYFLOAT", "n", "0.5"], Answer::Bulk("16")),
        (&["INCRBYFLOAT", "n", "-0.25"], Answer::Bulk("15.75")),
        (&["GET", "n"], Answer::Bulk("15.75")),
        (
            &["INCRBYFLOAT", "n", "not-a-number"],
            Answer::Error("ERR value is not a valid float"),
        ),
        (&["SET", "text", "abc"], Answer::Status("OK")),
        (&["INCR", "text"], Answer::Error(NOT_AN_INTEGER)),
        (
            &["INCRBYFLOAT", "text", "1"],
            Answer::Error("ERR value is not a valid float"),
        ),
        (&["INCRBY", "text", "x"], Answer::Error(NOT_AN_INTEGER)),
        // A key that holds nothing counts as zero for both numeric domains.
        (&["INCR", "fresh-int"], Answer::Integer(1)),
        (&["INCRBYFLOAT", "fresh-float", "1.5"], Answer::Bulk("1.5")),
        // The option arguments outside their own domain.
        (
            &["SET", "k", "v", "EX", "0"],
            Answer::Error("ERR invalid expire time in 'set' command"),
        ),
        (
            &["SET", "k", "v", "EX", "-1"],
            Answer::Error("ERR invalid expire time in 'set' command"),
        ),
        (
            &["SET", "k", "v", "EX", "soon"],
            Answer::Error(NOT_AN_INTEGER),
        ),
        (&["SET", "k", "v", "BOGUS"], Answer::Error("ERR syntax error")),
        (
            &["SET", "k", "v", "NX", "XX"],
            Answer::Error("ERR syntax error"),
        ),
        (&["SET", "k", "v", "EX"], Answer::Error("ERR syntax error")),
        // Nothing of the refused writes was written.
        (&["EXISTS", "k"], Answer::Integer(0)),
    ];
    exchange(case, &mut session, rows).await;
}

/// The longest life a case gives a key, in seconds: what `TTL` must report of a key just
/// given it, at most.
const EXPIRY_SECONDS: i64 = 100;

/// RULE: the life a key carries is the one its own write gave it — `EX` sets it, `KEEPTTL`
/// keeps the one the key already had, a write without either clears it, and `TTL` reports the
/// seconds left of it, `-1` for a key with no expiry and `-2` for a key that is not there —
/// and an expiry the clock has already passed makes the key gone.
#[tokio::test]
async fn a_keys_life_is_the_one_its_own_write_gave_it() {
    let case = "expiry and time to live";
    let (_router, _engine, mut session) = session_on("expiry", case).await;

    assert_eq!(
        command(case, &mut session, &["TTL", "never-written"]).await,
        Resp::Integer(-2),
        "case {case:?}: TTL of a key the cluster does not hold must be -2"
    );
    assert_eq!(
        command(case, &mut session, &["SET", "plain", "v"]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: the key under test must be stored"
    );
    assert_eq!(
        command(case, &mut session, &["TTL", "plain"]).await,
        Resp::Integer(-1),
        "case {case:?}: TTL of a key with no expiry must be -1"
    );

    // A key given a life reports what is LEFT of it: somewhere in (0, the span given], on a
    // fast host and a loaded one alike.
    let given = EXPIRY_SECONDS.to_string();
    assert_eq!(
        command(case, &mut session, &["SET", "living", "v", "EX", &given]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: a write with EX must be accepted"
    );
    let seconds_left = |answered: &Resp, step: &str| -> i64 {
        match answered {
            Resp::Integer(left) => *left,
            other => panic!("case {case:?}: {step}: TTL must answer an integer, got {other:?}"),
        }
    };
    let step = "after the write that gave the life";
    let answered = command(case, &mut session, &["TTL", "living"]).await;
    let left = seconds_left(&answered, step);
    assert!(
        (1..=EXPIRY_SECONDS).contains(&left),
        "case {case:?}: {step}: TTL must report the seconds left of the life given \
         (1..={EXPIRY_SECONDS}), got {left}"
    );
    // A write with KEEPTTL keeps the life the key already had.
    assert_eq!(
        command(case, &mut session, &["SET", "living", "w", "KEEPTTL"]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: a write with KEEPTTL must be accepted"
    );
    let step = "after a write that keeps it";
    let answered = command(case, &mut session, &["TTL", "living"]).await;
    let left = seconds_left(&answered, step);
    assert!(
        (1..=EXPIRY_SECONDS).contains(&left),
        "case {case:?}: {step}: TTL must report the seconds left of the life given \
         (1..={EXPIRY_SECONDS}), got {left}"
    );
    assert_eq!(
        command(case, &mut session, &["GET", "living"]).await,
        Resp::Bulk("w".to_string()),
        "case {case:?}: a write with KEEPTTL must still write its value"
    );
    // A write with neither EX nor KEEPTTL clears the life the key had.
    assert_eq!(
        command(case, &mut session, &["SET", "living", "x"]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: a plain write must be accepted"
    );
    assert_eq!(
        command(case, &mut session, &["TTL", "living"]).await,
        Resp::Integer(-1),
        "case {case:?}: a write with no expiry option must clear the life the key had"
    );

    // An instant already past: the key is gone from that instant, which is what the expiry
    // command reports and what every later read sees.
    assert_eq!(
        command(case, &mut session, &["PEXPIREAT", "living", "1"]).await,
        Resp::Integer(1),
        "case {case:?}: an expiry already past must be applied to the key it names"
    );
    assert_eq!(
        command(case, &mut session, &["EXISTS", "living"]).await,
        Resp::Integer(0),
        "case {case:?}: a key whose expiry has passed must be gone"
    );
    assert_eq!(
        command(case, &mut session, &["TTL", "living"]).await,
        Resp::Integer(-2),
        "case {case:?}: TTL of a key the clock took away must be -2"
    );
}

/// RULE: a hash's fields are read and written one field at a time — a write answers how many
/// of the fields it named were NEW, a read answers the field's own value and the null reply
/// for a field the hash does not carry, and a hash left with no field at all is a key the
/// cluster no longer holds.
#[tokio::test]
async fn a_hash_is_read_and_written_per_field() {
    let case = "hash fields";
    let (_router, _engine, mut session) = session_on("hashes", case).await;
    let rows: &[(&[&str], Answer)] = &[
        (&["HSET", "h", "one", "1", "two", "2"], Answer::Integer(2)),
        // A field the hash already carries is written rather than added.
        (&["HSET", "h", "one", "uno"], Answer::Integer(0)),
        (&["HGET", "h", "one"], Answer::Bulk("uno")),
        (&["HGET", "h", "missing"], Answer::Nil),
        (&["HGET", "no-such-hash", "one"], Answer::Nil),
        (
            &["HMGET", "h", "one", "two", "missing"],
            Answer::Array(&[Some("uno"), Some("2"), None]),
        ),
        (&["HLEN", "h"], Answer::Integer(2)),
        (&["HEXISTS", "h", "two"], Answer::Integer(1)),
        (&["HEXISTS", "h", "missing"], Answer::Integer(0)),
        (&["HSTRLEN", "h", "one"], Answer::Integer(3)),
        (&["HSTRLEN", "h", "missing"], Answer::Integer(0)),
        (
            &["HGETALL", "h"],
            Answer::Array(&[Some("one"), Some("uno"), Some("two"), Some("2")]),
        ),
        (&["HKEYS", "h"], Answer::Array(&[Some("one"), Some("two")])),
        (&["HVALS", "h"], Answer::Array(&[Some("uno"), Some("2")])),
        // The conditional write, in both the states its condition is about.
        (&["HSETNX", "h", "one", "ignored"], Answer::Integer(0)),
        (&["HSETNX", "h", "three", "3"], Answer::Integer(1)),
        (&["HGET", "h", "one"], Answer::Bulk("uno")),
        // The numeric field commands, each over its own domain.
        (&["HINCRBY", "h", "two", "5"], Answer::Integer(7)),
        (&["HINCRBY", "h", "counter", "2"], Answer::Integer(2)),
        (&["HINCRBYFLOAT", "h", "two", "0.5"], Answer::Bulk("7.5")),
        (
            &["HINCRBY", "h", "two", "1"],
            Answer::Error("ERR hash value is not an integer"),
        ),
        (
            &["HINCRBYFLOAT", "h", "one", "1"],
            Answer::Error("ERR hash value is not a float"),
        ),
        // A removal answers how many of the fields it named were there.
        (&["HDEL", "h", "two", "missing"], Answer::Integer(1)),
        (&["HLEN", "h"], Answer::Integer(3)),
        (&["EXISTS", "h"], Answer::Integer(1)),
        // The last field taken away takes the key with it.
        (
            &["HDEL", "h", "one", "three", "counter"],
            Answer::Integer(3),
        ),
        (&["EXISTS", "h"], Answer::Integer(0)),
        (&["TYPE", "h"], Answer::Status("none")),
        (&["HLEN", "h"], Answer::Integer(0)),
        (&["HGETALL", "h"], Answer::Array(&[])),
        (&["HDEL", "h", "one"], Answer::Integer(0)),
    ];
    exchange(case, &mut session, rows).await;
}

/// RULE: every key holds a value of ONE data type, which `TYPE` reports by that type's own
/// name; a command defined on one data type is refused on a key holding another with the
/// engine's fixed wrong-type text and writes nothing, while a command that works on the KEY
/// rather than on its value serves a key of either type.
///
/// The rows span what the rule generalises over: which type the key holds, whether the
/// command refused reads or writes, and which of the two families it belongs to — including
/// the commands the engine defines on a key of ANY type, which are refused nothing.
#[tokio::test]
async fn a_key_of_one_type_refuses_the_commands_of_another() {
    let case = "data types and the wrong-type refusal";
    let (_router, _engine, mut session) = session_on("types", case).await;
    let rows: &[(&[&str], Answer)] = &[
        (&["HSET", "hash-key", "field", "value"], Answer::Integer(1)),
        (&["SET", "string-key", "held"], Answer::Status("OK")),
        // What each key holds, by the type's own name.
        (&["TYPE", "hash-key"], Answer::Status("hash")),
        (&["TYPE", "string-key"], Answer::Status("string")),
        (&["TYPE", "never-written"], Answer::Status("none")),
        // The string commands against the key holding a hash: read and write alike.
        (&["GET", "hash-key"], Answer::Error(WRONG_TYPE)),
        (&["GETDEL", "hash-key"], Answer::Error(WRONG_TYPE)),
        (&["STRLEN", "hash-key"], Answer::Error(WRONG_TYPE)),
        (
            &["GETRANGE", "hash-key", "0", "-1"],
            Answer::Error(WRONG_TYPE),
        ),
        (
            &["SETRANGE", "hash-key", "0", "x"],
            Answer::Error(WRONG_TYPE),
        ),
        (&["APPEND", "hash-key", "x"], Answer::Error(WRONG_TYPE)),
        (&["INCR", "hash-key"], Answer::Error(WRONG_TYPE)),
        (&["INCRBY", "hash-key", "1"], Answer::Error(WRONG_TYPE)),
        (&["DECR", "hash-key"], Answer::Error(WRONG_TYPE)),
        (&["INCRBYFLOAT", "hash-key", "1"], Answer::Error(WRONG_TYPE)),
        (&["GETSET", "hash-key", "x"], Answer::Error(WRONG_TYPE)),
        (&["SET", "hash-key", "x", "GET"], Answer::Error(WRONG_TYPE)),
        // The hash commands against the key holding a string: the mirror of the same rule.
        (&["HGET", "string-key", "field"], Answer::Error(WRONG_TYPE)),
        (
            &["HSET", "string-key", "field", "v"],
            Answer::Error(WRONG_TYPE),
        ),
        (
            &["HSETNX", "string-key", "field", "v"],
            Answer::Error(WRONG_TYPE),
        ),
        (&["HDEL", "string-key", "field"], Answer::Error(WRONG_TYPE)),
        (&["HLEN", "string-key"], Answer::Error(WRONG_TYPE)),
        (&["HGETALL", "string-key"], Answer::Error(WRONG_TYPE)),
        (&["HKEYS", "string-key"], Answer::Error(WRONG_TYPE)),
        (&["HVALS", "string-key"], Answer::Error(WRONG_TYPE)),
        (&["HEXISTS", "string-key", "field"], Answer::Error(WRONG_TYPE)),
        (&["HMGET", "string-key", "field"], Answer::Error(WRONG_TYPE)),
        (
            &["HINCRBY", "string-key", "field", "1"],
            Answer::Error(WRONG_TYPE),
        ),
        (
            &["HINCRBYFLOAT", "string-key", "field", "1"],
            Answer::Error(WRONG_TYPE),
        ),
        // Nothing the refusals touched was written: both keys hold what they held.
        (&["HGET", "hash-key", "field"], Answer::Bulk("value")),
        (&["GET", "string-key"], Answer::Bulk("held")),
        (&["HLEN", "hash-key"], Answer::Integer(1)),
        // The commands the engine defines on a key of ANY type are refused neither key: they
        // work on the key rather than on its value.
        (&["EXISTS", "hash-key", "string-key"], Answer::Integer(2)),
        (&["TTL", "hash-key"], Answer::Integer(-1)),
        (&["PERSIST", "hash-key"], Answer::Integer(0)),
        (&["EXPIRE", "hash-key", "100"], Answer::Integer(1)),
        (&["PERSIST", "hash-key"], Answer::Integer(1)),
        // `MGET` answers the null reply for a key that holds no string rather than refusing
        // the whole command, which is the engine's own answer for it.
        (
            &["MGET", "string-key", "hash-key", "never-written"],
            Answer::Array(&[Some("held"), None, None]),
        ),
        // A write that REPLACES whatever the key held is defined on a key of any type, so a
        // key holding a hash takes it — and holds a string afterwards.
        (&["SETNX", "hash-key", "x"], Answer::Integer(0)),
        (&["SET", "hash-key", "now-a-string"], Answer::Status("OK")),
        (&["TYPE", "hash-key"], Answer::Status("string")),
        (&["GET", "hash-key"], Answer::Bulk("now-a-string")),
        (&["DEL", "hash-key", "string-key"], Answer::Integer(2)),
    ];
    exchange(case, &mut session, rows).await;
}
