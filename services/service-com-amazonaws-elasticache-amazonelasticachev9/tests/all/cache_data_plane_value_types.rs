// SPDX-License-Identifier: CC0-1.0

//! The DATA TYPE a key of a cache holds, over the wire a client of the cache speaks.
//!
//! The rules under test, each over a SET of inputs rather than one request:
//!
//! * every key holds a value of ONE data type, which `TYPE` reports by that type's own name
//!   and `SCAN … TYPE` narrows a walk to, and a command defined on one data type is refused
//!   on a key holding another with the engine's wrong-type error and writes nothing;
//! * a hash's fields are read and written one field at a time, and a hash left with no field
//!   at all is a key the cache no longer holds;
//! * a float command reads and answers the value as a float, trimming a result that came out
//!   whole, while the integer commands refuse that same value as outside their own domain.
//!
//! The harness is the crate's own ([`crate::harness`]) with the RESP session of
//! [`crate::cache_data_plane`]: the cache is created over the service's own wire and the
//! session is opened on the address its describe published.

use crate::cache_data_plane::{command, endpoint_of, open, Resp};
use crate::harness::{cluster_create_params, params, poll_until, Emulator, REGION};

/// The wrong-type refusal the engine answers a command sent against a key holding another
/// data type: fixed text naming nothing of the request.
const WRONG_TYPE: &str = "WRONGTYPE Operation against a key holding the wrong kind of value";

/// Create one cache cluster, wait until the clock has made it `available`, and answer the
/// endpoint it publishes for its one node.
async fn available_cache(emulator: &Emulator, id: &str) -> (String, String) {
    let created = emulator
        .call(
            "CreateCacheCluster",
            &cluster_create_params(id, &[("Engine", "valkey")]),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the cluster {id} must be created, got {} {}",
        created.status, created.body
    );
    let described = poll_until(
        emulator,
        REGION,
        id,
        "the cluster reaching available with its node provisioned",
        "DescribeCacheClusters",
        &params(&[("CacheClusterId", id), ("ShowCacheNodeInfo", "true")]),
        |reply| reply.text("CacheCluster/CacheClusterStatus") == Some("available"),
    )
    .await;
    endpoint_of(
        &described,
        "CacheNodes/CacheNode/Endpoint/Address",
        "CacheNodes/CacheNode/Endpoint/Port",
        id,
    )
}

/// RULE: every key of a cache holds a value of ONE data type — `TYPE` reports it by that
/// type's own name and `SCAN … TYPE` selects the keys of it — and a command the engine
/// defines on one data type is refused on a key holding another with its fixed wrong-type
/// text, writing nothing; the commands defined on a key of ANY type serve either.
///
/// The rows span what the rule generalises over: which type the key holds, which family the
/// command belongs to, and whether it reads or writes.
#[tokio::test]
async fn a_key_holds_one_data_type_and_refuses_the_commands_of_another() {
    let emulator = Emulator::new();
    let (address, port) = available_cache(&emulator, "value-types").await;
    let case = "data types";
    let mut session = open(case, &address, &port).await;

    let rows: &[(&str, &[&str], Resp)] = &[
        // A hash, read and written per field.
        (
            "a hash is written field by field",
            &["HSET", "h", "one", "1", "two", "2"],
            Resp::Integer(2),
        ),
        (
            "a field the hash already carries is written rather than added",
            &["HSET", "h", "one", "uno"],
            Resp::Integer(0),
        ),
        ("a field is read on its own", &["HGET", "h", "one"], Resp::Bulk("uno".to_string())),
        ("a field the hash does not carry", &["HGET", "h", "none"], Resp::Nil),
        ("the field count", &["HLEN", "h"], Resp::Integer(2)),
        (
            "every field and value, in field order",
            &["HGETALL", "h"],
            Resp::Array(vec![
                Resp::Bulk("one".to_string()),
                Resp::Bulk("uno".to_string()),
                Resp::Bulk("two".to_string()),
                Resp::Bulk("2".to_string()),
            ]),
        ),
        (
            "a field incremented as an integer",
            &["HINCRBY", "h", "two", "5"],
            Resp::Integer(7),
        ),
        (
            "a field that is not an integer",
            &["HINCRBY", "h", "one", "1"],
            Resp::Error("ERR hash value is not an integer".to_string()),
        ),
        // The type each key holds.
        ("the type of the hash", &["TYPE", "h"], Resp::Status("hash".to_string())),
        ("a string is stored", &["SET", "s", "held"], Resp::Status("OK".to_string())),
        ("the type of the string", &["TYPE", "s"], Resp::Status("string".to_string())),
        (
            "the type of a key the cache does not hold",
            &["TYPE", "ghost"],
            Resp::Status("none".to_string()),
        ),
        // The string commands against the key holding a hash, and the hash commands against
        // the key holding a string: the same rule in both directions.
        (
            "a string read of a hash",
            &["GET", "h"],
            Resp::Error(WRONG_TYPE.to_string()),
        ),
        (
            "a string write of a hash",
            &["APPEND", "h", "x"],
            Resp::Error(WRONG_TYPE.to_string()),
        ),
        (
            "an integer increment of a hash",
            &["INCR", "h"],
            Resp::Error(WRONG_TYPE.to_string()),
        ),
        (
            "a float increment of a hash",
            &["INCRBYFLOAT", "h", "1"],
            Resp::Error(WRONG_TYPE.to_string()),
        ),
        (
            "a hash read of a string",
            &["HGET", "s", "one"],
            Resp::Error(WRONG_TYPE.to_string()),
        ),
        (
            "a hash write of a string",
            &["HSET", "s", "one", "v"],
            Resp::Error(WRONG_TYPE.to_string()),
        ),
        (
            "a hash walk of a string",
            &["HGETALL", "s"],
            Resp::Error(WRONG_TYPE.to_string()),
        ),
        // Nothing the refusals touched was written.
        ("the hash still holds its fields", &["HLEN", "h"], Resp::Integer(2)),
        ("the string still holds its value", &["GET", "s"], Resp::Bulk("held".to_string())),
        // The commands defined on a key of ANY type serve both.
        ("existence is about the key", &["EXISTS", "h", "s"], Resp::Integer(2)),
        ("a life is about the key", &["EXPIRE", "h", "100"], Resp::Integer(1)),
        ("and is taken off the key", &["PERSIST", "h"], Resp::Integer(1)),
        // `MGET` answers nil for a key holding no string rather than refusing the command.
        (
            "a multi-key string read of a hash",
            &["MGET", "s", "h"],
            Resp::Array(vec![Resp::Bulk("held".to_string()), Resp::Nil]),
        ),
        // The encoding the engine holds a small hash in.
        (
            "the encoding of a small hash",
            &["OBJECT", "ENCODING", "h"],
            Resp::Bulk("listpack".to_string()),
        ),
        // A float command reads the value as a float and trims a whole result.
        ("a counter is stored", &["SET", "n", "15"], Resp::Status("OK".to_string())),
        (
            "incremented by a fraction",
            &["INCRBYFLOAT", "n", "0.5"],
            Resp::Bulk("15.5".to_string()),
        ),
        (
            "and back to a whole number",
            &["INCRBYFLOAT", "n", "0.5"],
            Resp::Bulk("16".to_string()),
        ),
        (
            "a key that holds nothing counts as zero",
            &["INCR", "fresh"],
            Resp::Integer(1),
        ),
        (
            "a value that is no float at all",
            &["INCRBYFLOAT", "s", "1"],
            Resp::Error("ERR value is not a valid float".to_string()),
        ),
        // A scan narrows to the type the key really holds.
        (
            "a walk of the keys holding a hash",
            &["SCAN", "0", "TYPE", "hash", "MATCH", "h"],
            Resp::Array(vec![
                Resp::Bulk("0".to_string()),
                Resp::Array(vec![Resp::Bulk("h".to_string())]),
            ]),
        ),
        (
            "a walk for a type that key does not hold",
            &["SCAN", "0", "TYPE", "string", "MATCH", "h"],
            Resp::Array(vec![Resp::Bulk("0".to_string()), Resp::Array(Vec::new())]),
        ),
        // The last field taken away takes the key with it.
        ("the fields are removed", &["HDEL", "h", "one", "two"], Resp::Integer(2)),
        ("so the key is gone", &["EXISTS", "h"], Resp::Integer(0)),
        ("and holds no type", &["TYPE", "h"], Resp::Status("none".to_string())),
    ];
    for (row, sent, expected) in rows {
        let answered = command(case, &mut session, sent).await;
        assert_eq!(
            answered, *expected,
            "case {row:?}: {sent:?} must answer {expected:?}, got {answered:?}"
        );
    }
}

/// How many bytes one reply of this emulator may carry
/// (`service_com_amazonaws_elasticache_amazonelasticachev9::state::keyspace::MAX_REPLY_BYTES`),
/// which is what the rows below are sized against.
const MAX_REPLY_BYTES: usize =
    service_com_amazonaws_elasticache_amazonelasticachev9::state::keyspace::MAX_REPLY_BYTES;

/// RULE: a command that names a list of keys or fields answers one value per NAME, and a
/// name may be repeated — so what the answer carries is bounded on its own: a request that
/// asks for more bytes than one reply may carry is refused rather than answered, and one
/// inside the ceiling is served in full.
///
/// The rows span what the rule generalises over: the family the command belongs to (a list of
/// KEYS and a list of FIELDS), and whether the answer asked for is inside the ceiling or past
/// it.
#[tokio::test]
async fn a_repeated_name_cannot_ask_one_command_for_an_unbounded_answer() {
    let emulator = Emulator::new();
    let (address, port) = available_cache(&emulator, "reply-bound").await;
    let case = "reply ceiling";
    let mut session = open(case, &address, &port).await;

    // One value large enough that a handful of copies of it is past the ceiling, and small
    // enough to be written by one command.
    let value = "v".repeat(900_000);
    let repeats = MAX_REPLY_BYTES / value.len() + 2;
    assert_eq!(
        command(case, &mut session, &["SET", "k", &value]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: the value under test must be stored"
    );
    assert_eq!(
        command(case, &mut session, &["HSET", "h", "f", &value]).await,
        Resp::Integer(1),
        "case {case:?}: the hash field under test must be stored"
    );
    let refusal = Resp::Error(format!(
        "ERR reply exceeds maximum allowed size ({MAX_REPLY_BYTES} bytes)"
    ));

    // A list of KEYS, and a list of FIELDS: the same name repeated past the ceiling.
    let keys: Vec<&str> = std::iter::once("MGET").chain(std::iter::repeat_n("k", repeats)).collect();
    let answered = command(case, &mut session, &keys).await;
    assert_eq!(
        answered, refusal,
        "case {case:?}: MGET naming one key {repeats} times asks for more than one reply may \
         carry, so it must be refused, got {answered:?}"
    );
    let fields: Vec<&str> = ["HMGET", "h"]
        .into_iter()
        .chain(std::iter::repeat_n("f", repeats))
        .collect();
    let answered = command(case, &mut session, &fields).await;
    assert_eq!(
        answered, refusal,
        "case {case:?}: HMGET naming one field {repeats} times must be refused the same way, \
         got {answered:?}"
    );

    // Inside the ceiling, the same shape is served in full: one answer per name, including
    // the repeats.
    let answered = command(case, &mut session, &["HMGET", "h", "f", "f", "absent"]).await;
    assert_eq!(
        answered,
        Resp::Array(vec![
            Resp::Bulk(value.clone()),
            Resp::Bulk(value.clone()),
            Resp::Nil,
        ]),
        "case {case:?}: an answer inside the ceiling must carry one value per field named"
    );
    let answered = command(case, &mut session, &["MGET", "k", "absent"]).await;
    assert_eq!(
        answered,
        Resp::Array(vec![Resp::Bulk(value), Resp::Nil]),
        "case {case:?}: an answer inside the ceiling must carry one value per key named"
    );
}
