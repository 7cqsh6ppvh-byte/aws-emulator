// SPDX-License-Identifier: CC0-1.0

//! The FORM a notification key-name `FilterRule` value is read in: the form a published event
//! record spells an object key in.
//!
//! RULE: a record's object key "is URL encoded" (Amazon S3 User Guide, *Event message
//! structure*) — percent-encoded, with a SPACE written as `+` — and a configuration's
//! `Prefix`/`Suffix` `FilterRule`s are applied to the key in that same form, so a rule's value
//! is read with the two substitutions that encoding makes resolved: a `+` in it stands for the
//! space a record spells with `+`, and `%XX` for the byte it spells. A rule carrying a `+`
//! therefore admits the keys with a SPACE in that position and not the key whose own text
//! carries a plus, which a record spells `%2B`.
//!
//! The table spans what the rule generalises over rather than one recorded configuration:
//! which rule kind carries the plus (`prefix`, `suffix`, both at once), WHERE in the value it
//! sits (inside a path segment, at a segment boundary, twice over), and the substitution it is
//! read beside (a plus next to a percent escape). Each row names the key its rules admit, the
//! form a delivered record spells that key in, and the keys at least one rule rejects — among
//! them, for every row, the key whose own text IS the rule's value as spelled, which is the
//! case the two readings of a `+` disagree about.
//!
//! The harness is [`super::object_event_notifications`]'s: every call goes over the wire
//! through a router carrying S3 beside the Amazon SQS the destination lives in, the put is
//! validated and takes the `s3:TestEvent` that validation publishes, and the deliveries are
//! read with `ReceiveMessage` — so what is pinned is the message a consumer receives.

use serde_json::Value;

use super::object_event_notifications::{queue_arn, Destination, Emulator};

/// The event class every row subscribes to: the wildcard form, which "stands for every event
/// of that type", so the row's filter is the only thing that can exclude a write.
const CREATED: &str = "s3:ObjectCreated:*";

/// The `eventName` a `PutObject` of an admitted key must deliver.
const CREATED_BY_PUT: &str = "ObjectCreated:Put";

/// One row: the rules the configuration's `Filter` carries as the request spells them, the key
/// those rules admit, that key as a record spells it, and the keys they reject.
struct Row {
    case: &'static str,
    /// `(Name, Value)` per `FilterRule`, carrying the value verbatim — the `FilterRuleName`
    /// vocabulary is lower case.
    filter_rules: &'static [(&'static str, &'static str)],
    /// A key every rule admits once its value is read in the record's own form.
    admitted: &'static str,
    /// That same key as a delivered record spells it.
    admitted_published: &'static str,
    /// Keys at least one rule rejects, each of which must deliver nothing.
    rejected: &'static [&'static str],
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a prefix whose plus stands for a space inside a segment",
            filter_rules: &[("prefix", "year+end/")],
            admitted: "year end/ledger.csv",
            admitted_published: "year+end/ledger.csv",
            // The key whose own text carries the plus: a record spells it `%2B`, so the rule
            // does not admit it.
            rejected: &["year+end/ledger.csv", "yearend/ledger.csv"],
        },
        Row {
            case: "a prefix whose plus ends the value at a segment boundary",
            filter_rules: &[("prefix", "reports+/")],
            admitted: "reports /quarter.csv",
            admitted_published: "reports+/quarter.csv",
            rejected: &["reports+/quarter.csv", "reports/quarter.csv"],
        },
        Row {
            case: "a prefix carrying two pluses",
            filter_rules: &[("prefix", "two+spaced+words/")],
            admitted: "two spaced words/note.txt",
            admitted_published: "two+spaced+words/note.txt",
            rejected: &["two+spaced+words/note.txt", "two spacedwords/note.txt"],
        },
        Row {
            case: "a suffix whose plus stands for a space",
            filter_rules: &[("suffix", "+final.csv")],
            admitted: "reports/q3 final.csv",
            admitted_published: "reports/q3+final.csv",
            rejected: &["reports/q3+final.csv", "reports/q3-final.csv"],
        },
        Row {
            case: "a plus in the prefix and a plus in the suffix, both of which must hold",
            filter_rules: &[("prefix", "data+raw/"), ("suffix", "+day.csv")],
            admitted: "data raw/one day.csv",
            admitted_published: "data+raw/one+day.csv",
            rejected: &["data+raw/one+day.csv", "data raw/one-day.csv"],
        },
        Row {
            case: "a plus beside a percent escape in one value",
            filter_rules: &[("prefix", "caf%C3%A9+menu/")],
            admitted: "café menu/specials.txt",
            admitted_published: "caf%C3%A9+menu/specials.txt",
            rejected: &["caf%C3%A9+menu/specials.txt", "café-menu/specials.txt"],
        },
    ]
}

/// The `Records` one delivered message carries, with the key and the event name of each.
fn records_of(message: &Value) -> Vec<(String, String)> {
    message["Records"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|record| {
            (
                record["s3"]["object"]["key"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                record["eventName"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// RULE: a key-name `FilterRule` value is reported back exactly as the request spelled it and
/// is read in the form a published record spells a key in before it is compared with one — so
/// a `+` in the value admits the key with a space in that position and not the key whose own
/// text carries a plus.
///
/// The control plane cannot tell the two readings apart on its own (the read-back is identical
/// under both), so each row asserts the read-back AND which write reaches the queue. The keys
/// the filter REJECTS are written first, so the admitted key's record is the barrier that
/// proves the delivery path ran at all: the rejected keys' absence is then an absence rather
/// than a silence.
#[tokio::test]
async fn a_filter_rule_value_is_read_in_the_form_a_record_spells_a_key_in() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let bucket = format!("notification-record-form-bucket-{index}");
        let queue = format!("notification-record-form-queue-{index}");
        emulator.create_bucket(&bucket).await;
        let queue_url = emulator.create_queue(&queue).await;
        let arn = queue_arn(&queue);
        emulator
            .put_notification(
                &bucket,
                &Destination::queue(&arn),
                &[CREATED],
                row.filter_rules,
                false,
            )
            .await;

        // The configured value comes back character for character: the reading is about
        // MATCHING and about nothing else.
        let reported = emulator
            .s3_xml("GET", &format!("/{bucket}?notification"), "")
            .await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: GetBucketNotificationConfiguration must answer 200, got {} with {}",
            reported.status,
            reported.text()
        );
        let document = reported.text();
        for (name, value) in row.filter_rules {
            let element = format!("<Value>{value}</Value>");
            assert!(
                document.contains(&element),
                "case {case:?}: the {name} rule's value must be reported verbatim as \
                 {element:?}, got {document}"
            );
        }

        for key in row.rejected {
            emulator.put_object(&bucket, key, b"rejected").await;
        }
        emulator.put_object(&bucket, row.admitted, b"admitted").await;

        let delivered = emulator.delivered(&queue_url).await.unwrap_or_else(|| {
            panic!(
                "case {case:?}: the key {:?} the rules admit must be delivered",
                row.admitted
            )
        });
        let records = records_of(&delivered);
        assert_eq!(
            records,
            vec![(
                row.admitted_published.to_string(),
                CREATED_BY_PUT.to_string()
            )],
            "case {case:?}: expected one record naming {:?}, got {records:?} in {delivered}",
            row.admitted_published
        );
        let late = emulator.nothing_delivered(&queue_url).await;
        assert!(
            late.is_empty(),
            "case {case:?}: expected the keys {:?} the rules reject to deliver nothing, got \
             {late:?}",
            row.rejected
        );
    }
}
