// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the rows a caller STREAMS into a table and of the
//! channel that carries them: `PutRows` and `GetChannel`.
//!
//! The rules under test:
//!
//! * a write's `acceptedRows` is the number of rows its PAYLOAD holds, read by
//!   the decoder of the format the request states — so the count comes from the
//!   bytes the caller sent and not from the request's shape, and a payload this
//!   service will not read is refused whole, leaving the channel as it was;
//! * the rows a write accepted are BUFFERED in the table's channel until the
//!   channel commits them to the table, which is what `GetChannel` reports: the
//!   channel exists only from the first write ("the default channel is created
//!   the first time that PutRows writes to the table. Until then, GetChannel
//!   fails with a NotFoundException error"), its `approximateNumberOfBufferedRows`
//!   is the rows written and not yet committed, and its state is `failing` with
//!   the modelled `errorCode` exactly while the table's AWS KMS key cannot be
//!   used — "the channel can't commit rows to the table because of an error that
//!   requires your action".
//!
//! The tables below span what the rules generalise over: both values of
//! `payloadFormat` (`JSON` and `AVRO`), payloads of one row and of several, how a
//! payload fails to be readable, and each channel state. The instant-by-instant
//! behaviour of the buffer is pinned by the unit tests of
//! `crate::state::channels` beside it, which drive the clock directly; this suite
//! asserts what a client sees over the wire, and waits for the CONDITION it
//! expects rather than for a span.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::harness::{assert_served, served, Emulator, Reply};

const REGION: &str = "us-east-1";
const NAMESPACE: &str = "events";
const TABLE: &str = "clicks";

/// How long a case keeps looking for the channel's buffer to reach the table
/// before it gives up. GENEROUS on purpose: it polls for the condition and
/// asserts nothing about how long it took, so a loaded host only makes it poll
/// more often.
const COMMIT_DEADLINE: Duration = Duration::from_secs(120);

/// How long a case waits between two polls of the channel.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The columns the table of this suite is created with — the names a row's
/// fields must match.
fn declared_schema() -> Value {
    json!({ "iceberg": { "schema": { "fields": [
        { "name": "user_id", "type": "string", "required": true },
        { "name": "event_type", "type": "string", "required": true },
        { "name": "event_timestamp", "type": "long", "required": false },
    ]}}})
}

/// A table bucket, a namespace and one Iceberg table to stream into, with the
/// table's ARN. `encryption` is the bucket's `encryptionConfiguration`, so a case
/// about the table's KMS key creates the bucket under one.
async fn create_table(emulator: &Emulator, bucket: &str, encryption: Option<Value>) -> String {
    let case = "the table a case streams into";
    let mut request = json!({ "name": bucket });
    if let Some(encryption) = encryption {
        request["encryptionConfiguration"] = encryption;
    }
    let bucket_arn = served(
        emulator.create_table_bucket(REGION, &request).await,
        "CreateTableBucket",
        case,
    )
    .text("arn");
    assert_served(
        &emulator
            .create_namespace(REGION, &bucket_arn, &json!({ "namespace": [NAMESPACE] }))
            .await,
        "CreateNamespace",
        case,
    );
    assert_served(
        &emulator
            .create_table(
                REGION,
                &bucket_arn,
                NAMESPACE,
                &json!({
                    "name": TABLE,
                    "format": "ICEBERG",
                    "metadata": declared_schema(),
                }),
            )
            .await,
        "CreateTable",
        case,
    );
    served(
        emulator.get_table(REGION, &bucket_arn, NAMESPACE, TABLE).await,
        "GetTable",
        case,
    )
    .text("tableARN")
}

/// One row of the table, as newline-delimited JSON.
fn json_row(index: usize) -> String {
    json!({
        "user_id": format!("user-{index}"),
        "event_type": "click",
        "event_timestamp": 1_700_000_000i64 + index as i64,
    })
    .to_string()
}

/// `rows` rows as a newline-delimited JSON payload.
fn json_payload(rows: usize) -> Vec<u8> {
    let mut payload = String::new();
    for index in 0..rows {
        payload.push_str(&json_row(index));
        payload.push('\n');
    }
    payload.into_bytes()
}

/// `rows` rows as a single Apache Avro Object Container File, written by the Avro
/// implementation itself — the form the model admits for that `payloadFormat`.
fn avro_payload(rows: usize) -> Vec<u8> {
    avro_container(rows, None, false)
}

/// An Avro container of `rows` rows, with the codec the argument names and —
/// when `collection` — a column whose values its schema declares a COUNT of
/// rather than carrying each of them.
fn avro_container(rows: usize, codec: Option<::apache_avro::Codec>, collection: bool) -> Vec<u8> {
    use ::apache_avro::types::Value as AvroValue;

    let column = if collection {
        json!({ "name": "event_timestamp", "type": { "type": "array", "items": "long" } })
    } else {
        json!({ "name": "event_timestamp", "type": "long" })
    };
    let schema = ::apache_avro::Schema::parse_str(
        &json!({
            "type": "record",
            "name": "click",
            "fields": [
                { "name": "user_id", "type": "string" },
                { "name": "event_type", "type": "string" },
                column,
            ],
        })
        .to_string(),
    )
    .expect("the writer schema parses");
    let mut writer = match codec {
        None => ::apache_avro::Writer::new(&schema, Vec::new()),
        Some(codec) => ::apache_avro::Writer::with_codec(&schema, Vec::new(), codec),
    };
    for index in 0..rows {
        let timestamp = 1_700_000_000 + index as i64;
        writer
            .append(AvroValue::Record(vec![
                (
                    "user_id".to_string(),
                    AvroValue::String(format!("user-{index}")),
                ),
                (
                    "event_type".to_string(),
                    AvroValue::String("click".to_string()),
                ),
                (
                    "event_timestamp".to_string(),
                    if collection {
                        AvroValue::Array(vec![AvroValue::Long(timestamp)])
                    } else {
                        AvroValue::Long(timestamp)
                    },
                ),
            ]))
            .expect("the writer takes a row of its own schema");
    }
    writer.into_inner().expect("the container file is written")
}

/// The query members that address the default channel of `table_arn`.
fn channel_query(table_arn: &str) -> Vec<(&'static str, String)> {
    vec![("tableArn", table_arn.to_string())]
}

/// Write `payload` to the default channel of `table_arn`.
async fn put_rows(
    emulator: &Emulator,
    table_arn: &str,
    format: &str,
    payload: Vec<u8>,
) -> Reply {
    emulator
        .put_rows(REGION, &channel_query(table_arn), format, payload)
        .await
}

/// The channel's buffered-row count, once it reaches `wanted`, looked for until
/// it does.
///
/// The channel commits its buffer to the table asynchronously: the write answers
/// while the rows are still buffered, so a case that needs the committed state
/// waits for that CONDITION — never for a span.
async fn await_buffered_rows(emulator: &Emulator, table_arn: &str, wanted: i64, case: &str) {
    let deadline = Instant::now() + COMMIT_DEADLINE;
    loop {
        let read = served(
            emulator.get_channel(REGION, &channel_query(table_arn)).await,
            "GetChannel",
            case,
        );
        let buffered = read.body["approximateNumberOfBufferedRows"].as_i64();
        if buffered == Some(wanted) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the channel to report {wanted} buffered row(s), got \
             {buffered:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a write's `acceptedRows` is the number of rows its payload holds, in
/// either modelled format, and those rows are the channel's buffer until it
/// commits them to the table.
#[tokio::test]
async fn a_write_accepts_the_rows_its_payload_holds_and_buffers_them() {
    let emulator = Emulator::new();
    let table_arn = create_table(&emulator, "streamed-rows", None).await;

    // The channel does not exist until the first write.
    let before = emulator.get_channel(REGION, &channel_query(&table_arn)).await;
    assert_eq!(
        before.status, 404,
        "case \"before any write\": expected the read of a channel nothing opened to be refused, \
         got {status} {body}",
        status = before.status,
        body = before.body
    );
    assert_eq!(
        before.message(),
        "The specified channel does not exist.",
        "case \"before any write\": expected the sentence this service states that class with"
    );

    // (case, the format the payload states, the rows it holds)
    let rows: Vec<(&str, &str, usize)> = vec![
        ("one JSON row", "JSON", 1),
        ("several JSON rows", "JSON", 4),
        ("one Avro row", "AVRO", 1),
        ("several Avro rows", "AVRO", 7),
    ];
    let mut written = 0i64;
    for (case, format, count) in rows {
        let payload = match format {
            "JSON" => json_payload(count),
            _ => avro_payload(count),
        };
        let accepted = served(
            put_rows(&emulator, &table_arn, format, payload).await,
            "PutRows",
            case,
        );
        assert_eq!(
            accepted.body["acceptedRows"].as_i64(),
            Some(count as i64),
            "case {case:?}: expected the payload's own row count, got {body}",
            body = accepted.body
        );
        written += count as i64;

        // The rows just written are buffered, and the channel is operating
        // normally: nothing blocks it from committing them.
        let read = served(
            emulator.get_channel(REGION, &channel_query(&table_arn)).await,
            "GetChannel",
            case,
        );
        assert_eq!(
            read.text("state"),
            "active",
            "case {case:?}: expected the channel to be operating normally, got {body}",
            body = read.body
        );
        assert!(
            read.body.get("errorCode").is_none() && read.body.get("errorMessage").is_none(),
            "case {case:?}: a channel that is not failing reports no error, got {body}",
            body = read.body
        );
        let buffered = read.body["approximateNumberOfBufferedRows"]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: the read reports a count: {body}", body = read.body));
        assert!(
            buffered > 0 && buffered <= written,
            "case {case:?}: expected at most the {written} rows written so far to be buffered, \
             got {buffered}"
        );
    }

    // Everything the channel buffered reaches the table, after which it buffers
    // nothing.
    await_buffered_rows(&emulator, &table_arn, 0, "the whole buffer committed").await;
}

/// RULE: a payload this service will not read is refused whole — the modelled
/// `BadRequestException` — and the channel is left exactly as it was.
#[tokio::test]
async fn a_payload_this_service_will_not_read_is_refused_whole() {
    let emulator = Emulator::new();
    let table_arn = create_table(&emulator, "refused-rows", None).await;

    // (case, the format the payload states, the payload, the sentence)
    let rows: Vec<(&str, &str, Vec<u8>, &str)> = vec![
        (
            "a JSON payload with no row at all",
            "JSON",
            b"\n   \n".to_vec(),
            "The payload must contain at least one row.",
        ),
        (
            "a JSON payload whose row is not an object",
            "JSON",
            b"[1, 2, 3]\n".to_vec(),
            "The payload is not newline-delimited JSON: each row must be one JSON object on its \
             own line.",
        ),
        (
            "a JSON payload whose row does not parse",
            "JSON",
            b"{\"user_id\": \n".to_vec(),
            "The payload is not newline-delimited JSON: each row must be one JSON object on its \
             own line.",
        ),
        (
            "a JSON row carrying a field the table has no column for",
            "JSON",
            json!({ "user_id": "u", "referrer": "elsewhere" })
                .to_string()
                .into_bytes(),
            "Each field of the payload must match a column of the table. The table has no column \
             named referrer.",
        ),
        (
            "Avro data without the container",
            "AVRO",
            b"\x0cnot-a-container".to_vec(),
            "The payload is not a single Apache Avro Object Container File (OCF) of rows.",
        ),
        (
            "an Avro container file holding no row",
            "AVRO",
            avro_payload(0),
            "The payload must contain at least one row.",
        ),
        // The two shapes of container whose DECODED size the payload's own bytes
        // do not bound, which the model bounds as well ("the data decoded from
        // the payload is also limited to 50 MiB").
        (
            "an Avro container whose blocks are compressed",
            "AVRO",
            avro_container(4, Some(::apache_avro::Codec::Deflate), false),
            "The payload's Avro blocks are compressed with the deflate codec, which this \
             service does not decompress. Write the rows with the null codec.",
        ),
        (
            "an Avro container whose schema declares a collection",
            "AVRO",
            avro_container(1, None, true),
            "The payload's writer schema declares a value with the Avro array type, whose \
             values this service does not read.",
        ),
    ];
    for (case, format, payload, sentence) in rows {
        let refused = put_rows(&emulator, &table_arn, format, payload).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected the write to be refused, got {status} {body}",
            status = refused.status,
            body = refused.body
        );
        assert_eq!(
            refused.message(),
            sentence,
            "case {case:?}: expected the sentence this service states that class with"
        );
        // A refused write opens no channel: the table is as it was.
        let read = emulator.get_channel(REGION, &channel_query(&table_arn)).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused write leaves the channel alone, got {status} {body}",
            status = read.status,
            body = read.body
        );
    }
}

/// RULE: only the `default` channel is served, on either operation — "only
/// default is supported" — and a write or a read for a table this account does
/// not hold is the modelled not-found.
#[tokio::test]
async fn a_channel_this_service_does_not_serve_is_refused() {
    let emulator = Emulator::new();
    let table_arn = create_table(&emulator, "channel-ids", None).await;

    for channel in ["other", "default-2"] {
        let query = vec![
            ("tableArn", table_arn.clone()),
            ("channelId", channel.to_string()),
        ];
        let written = emulator
            .put_rows(REGION, &query, "JSON", json_payload(1))
            .await;
        assert_eq!(
            written.status, 400,
            "case {channel:?}: expected a write to another channel to be refused, got {status} \
             {body}",
            status = written.status,
            body = written.body
        );
        assert_eq!(
            written.message(),
            "Only the default channel is supported.",
            "case {channel:?}: expected the sentence this service states that class with"
        );
        let read = emulator.get_channel(REGION, &query).await;
        assert_eq!(
            read.status, 400,
            "case {channel:?}: expected a read of another channel to be refused, got {status} \
             {body}",
            status = read.status,
            body = read.body
        );
        assert_eq!(
            read.message(),
            "Only the default channel is supported.",
            "case {channel:?}: expected the sentence this service states that class with"
        );
    }

    // A table this account does not hold: the ARN is well formed and names a
    // table of a bucket that exists, so what makes it unreachable is that no
    // such table is resident.
    let absent = table_arn.replace("/table/", "/table/absent-");
    let written = put_rows(&emulator, &absent, "JSON", json_payload(1)).await;
    assert_eq!(
        written.status, 404,
        "case \"a table this account does not hold\": expected the write to be refused, got \
         {status} {body}",
        status = written.status,
        body = written.body
    );
    assert_eq!(
        written.message(),
        "The specified table does not exist.",
        "case \"a table this account does not hold\": expected the sentence this service states \
         that class with"
    );
    let read = emulator.get_channel(REGION, &channel_query(&absent)).await;
    assert_eq!(
        read.status, 404,
        "case \"a table this account does not hold\": expected the read to be refused, got \
         {status} {body}",
        status = read.status,
        body = read.body
    );
}

/// RULE: the channel is `failing`, with the modelled `errorCode` and the
/// sentences the model documents for it, exactly while the table's AWS KMS key
/// cannot be used — and its rows commit once it can again.
#[tokio::test]
async fn the_channel_fails_while_the_tables_kms_key_cannot_be_used() {
    let emulator = Emulator::new();
    let key = emulator.create_kms_key(REGION).await;
    let table_arn = create_table(
        &emulator,
        "kms-streamed-rows",
        Some(json!({ "sseAlgorithm": "aws:kms", "kmsKeyArn": key })),
    )
    .await;

    let case = "a table encrypted under a key KMS holds";
    let accepted = served(
        put_rows(&emulator, &table_arn, "JSON", json_payload(3)).await,
        "PutRows",
        case,
    );
    assert_eq!(
        accepted.body["acceptedRows"].as_i64(),
        Some(3),
        "case {case:?}: expected every row of the payload to be accepted, got {body}",
        body = accepted.body
    );

    // The key is disabled through KMS's own API, which is the state the channel
    // reads: the rows stay buffered, because the channel cannot commit them.
    let case = "the table's key disabled";
    assert_served(
        &emulator
            .kms(REGION, "DisableKey", &json!({ "KeyId": key }))
            .await,
        "DisableKey",
        case,
    );
    let read = served(
        emulator.get_channel(REGION, &channel_query(&table_arn)).await,
        "GetChannel",
        case,
    );
    assert_eq!(
        read.text("state"),
        "failing",
        "case {case:?}: expected the channel to be failing, got {body}",
        body = read.body
    );
    assert_eq!(
        read.text("errorCode"),
        "kms_key_disabled",
        "case {case:?}: expected the code the model documents for a key that cannot be used, got \
         {body}",
        body = read.body
    );
    assert_eq!(
        read.text("errorMessage"),
        "The table's AWS KMS key is disabled, pending deletion, or pending import. To resolve \
         this error, enable the key, cancel its scheduled deletion, or import its key material.",
        "case {case:?}: expected the sentences the model documents for that code"
    );
    assert_eq!(
        read.body["approximateNumberOfBufferedRows"].as_i64(),
        Some(3),
        "case {case:?}: expected the rows to stay buffered while the channel cannot commit, got \
         {body}",
        body = read.body
    );
    // A write while the channel is failing is still accepted: its rows join the
    // buffer, which is what the count then reports.
    let accepted = served(
        put_rows(&emulator, &table_arn, "AVRO", avro_payload(2)).await,
        "PutRows",
        case,
    );
    assert_eq!(
        accepted.body["acceptedRows"].as_i64(),
        Some(2),
        "case {case:?}: expected the write to be accepted, got {body}",
        body = accepted.body
    );

    // Once the key can be used again, the channel is active and its buffer
    // reaches the table.
    let case = "the table's key enabled again";
    assert_served(
        &emulator
            .kms(REGION, "EnableKey", &json!({ "KeyId": key }))
            .await,
        "EnableKey",
        case,
    );
    let read = served(
        emulator.get_channel(REGION, &channel_query(&table_arn)).await,
        "GetChannel",
        case,
    );
    assert_eq!(
        read.text("state"),
        "active",
        "case {case:?}: expected the channel to be operating normally, got {body}",
        body = read.body
    );
    await_buffered_rows(&emulator, &table_arn, 0, case).await;
}
