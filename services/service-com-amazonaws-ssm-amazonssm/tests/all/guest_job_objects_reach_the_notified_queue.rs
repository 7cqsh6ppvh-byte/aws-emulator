// SPDX-License-Identifier: CC0-1.0

//! The OBJECTS a command's script writes from inside a node's guest, and the events the
//! notified queue receives for them — driven end to end with Systems Manager, Amazon EC2, IAM,
//! Amazon S3 and Amazon SQS on one engine.
//!
//! RULE under test: AN OBJECT CALL A COMMAND'S SCRIPT MAKES IN THE GUEST IS A REAL CALL ON THE
//! BUCKET IT NAMES, MADE AS THE ROLE THE INSTANCE RUNS AS — so the bytes the guest's own program
//! wrote to a file of that machine become the object's bytes, a later read of that bucket answers
//! them, and the bucket's notification configuration publishes ONE record per write to the queue
//! it names, carrying that object's key, its size and its eTag. The bytes are the FILE's,
//! whatever is in them: an object that is no text at all is carried onto the machine and back
//! exactly as it is.
//!
//! This is the shape of every job a client ships to a machine it can only reach from inside the
//! VPC: the script fetches an object, hands an inline `python3` program the work of computing over
//! it, and writes the results back as objects — and what the client then observes is the queue the
//! bucket notifies, record by record.
//!
//! Every call goes through a front door: `AmazonSSM.SendCommand` and
//! `AmazonSSM.GetCommandInvocation` over `awsJson1_1`, the instance over EC2's `ec2Query` wire,
//! its role and instance profile over IAM's `awsQuery` wire, the bucket and its notification
//! configuration over Amazon S3's `restXml` wire, and the queue and its records over Amazon SQS's
//! `awsJson1_0` wire. The node is the managed node the launched instance became
//! (`tests/all/ec2_instance_managed_nodes.rs`), and the send and the read are the shared ones the
//! sibling guest suites drive (`tests/all/run_command_in_the_guest.rs`).
//!
//! The parts the script writes differ along what the rule generalises over: how many bytes each
//! one holds, and whether those bytes are text at all.
//!
//! A bucket's notifications are published asynchronously, each delivery on a task of its own, so
//! the records of several writes reach the queue in ANY order and in any grouping of receives.
//! Every look below therefore waits for the records it needs to be THERE and identifies each one
//! by what it carries — the key it names, the event it came of, its sequencer — rather than by
//! which receive brought it; nothing here depends on how fast this host runs.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished, send};

/// The bucket the job writes into.
const BUCKET: &str = "guest-job-objects-bucket";

/// The prefix the written objects share, which is the one the bucket's notification
/// configuration is scoped to.
const WRITTEN_PREFIX: &str = "out/";

/// The event classes the configuration subscribes to: "you can enable notifications for every
/// event of a type by using the wildcard" (`Event`) — every way an object is created, and every
/// way one is removed.
const OBJECT_CREATED: &str = "s3:ObjectCreated:*";
const OBJECT_REMOVED: &str = "s3:ObjectRemoved:*";

/// The `eventName` an object written by `PutObject` is published under, and the one a delete of
/// an unversioned object is.
const OBJECT_PUT: &str = "ObjectCreated:Put";
const OBJECT_DELETE: &str = "ObjectRemoved:Delete";

/// The service principal Amazon S3 publishes a bucket's notifications under, and the action it
/// performs on a queue destination.
const S3_PRINCIPAL: &str = "s3.amazonaws.com";
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The XML namespace a client puts on an Amazon S3 request payload.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// How long an observation of work the pipeline owes — the invocation's own terminal status, the
/// publication of its object events — waits before it is a failure, and how long between two
/// looks.
///
/// PATIENCE, not a weakened expectation: every assertion below is unchanged, and a healthy
/// pipeline settles in well under a second. It is what a BROKEN one costs before it is reported.
const BUDGET: Duration = Duration::from_secs(60);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// One part the guest's program writes, and the object the script then puts: its name, and the
/// bytes the program writes into it as the Python literal that produces them.
struct Part {
    /// The file's name on the machine, which is also the object's name under the prefix.
    name: &'static str,
    /// The expression the guest's program writes as this part's bytes.
    written: &'static str,
    /// How many bytes that expression comes to.
    bytes: usize,
}

/// The parts one job writes: a short text one, a longer text one, and one whose bytes are no
/// text at all — the byte pattern an object a job splits really carries.
const PARTS: &[Part] = &[
    Part {
        name: "part-00",
        written: "b'first part\\n'",
        bytes: 11,
    },
    Part {
        name: "part-01",
        written: "b'x' * 300",
        bytes: 300,
    },
    Part {
        name: "part-02",
        written: "bytes(range(256))",
        bytes: 256,
    },
];

/// Launch an instance that becomes a managed node, running as a role that may write the bucket,
/// and answer its id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    // The scoped grant the job needs beside the agent's own: the role may read and write the
    // objects of this one bucket, which is what the calls its script makes are judged against.
    emulator
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", role),
                ("PolicyName", "guest-job-objects"),
                (
                    "PolicyDocument",
                    &json!({
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Action": ["s3:PutObject", "s3:GetObject", "s3:DeleteObject", "s3:ListBucket"],
                            "Resource": [
                                format!("arn:aws:s3:::{BUCKET}"),
                                format!("arn:aws:s3:::{BUCKET}/*"),
                            ],
                        }],
                    })
                    .to_string(),
                ),
            ],
        )
        .await;
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// Create the queue the bucket notifies, with the policy that lets Amazon S3 publish to it, and
/// answer its URL and its ARN.
async fn queue(emulator: &Emulator, case: &str, name: &str) -> (String, String) {
    let created = emulator.sqs(case, "CreateQueue", &json!({"QueueName": name})).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue must answer a URL: {created}"))
        .to_string();
    let attributes = emulator
        .sqs(
            case,
            "GetQueueAttributes",
            &json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
        )
        .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue must report its ARN: {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": S3_PRINCIPAL},
            "Action": SEND_MESSAGE_ACTION,
            "Resource": arn,
        }],
    })
    .to_string();
    emulator
        .sqs(
            case,
            "SetQueueAttributes",
            &json!({"QueueUrl": url, "Attributes": {"Policy": policy}}),
        )
        .await;
    (url, arn)
}

/// Create the bucket and notify `queue_arn` of every object created under the written prefix.
async fn bucket(emulator: &Emulator, case: &str, queue_arn: &str) {
    // The Region-specific endpoint this call is signed for needs the location constraint that
    // names it: "if you create a bucket in a Region other than US East (N. Virginia), your
    // application must be able to handle the redirect" — the constraint is how a client names
    // the Region it is creating the bucket in.
    let location = format!(
        "<CreateBucketConfiguration xmlns=\"{S3_XMLNS}\">\
         <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
    );
    let (status, body) = emulator
        .s3("PUT", &format!("/{BUCKET}"), &location, "application/xml")
        .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: CreateBucket must be served, got {status}: {body}"
    );
    let configuration = format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\"><QueueConfiguration>\
         <Id>written-parts</Id><Queue>{queue_arn}</Queue><Event>{OBJECT_CREATED}</Event>\
         <Event>{OBJECT_REMOVED}</Event>\
         <Filter><S3Key><FilterRule><Name>prefix</Name><Value>{WRITTEN_PREFIX}</Value>\
         </FilterRule></S3Key></Filter></QueueConfiguration></NotificationConfiguration>"
    );
    let (status, body) = emulator
        .s3(
            "PUT",
            &format!("/{BUCKET}?notification"),
            &configuration,
            "application/xml",
        )
        .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: PutBucketNotificationConfiguration must be served, got {status}: {body}"
    );
}

/// The script the job ships: an inline program that writes one file per part, then a loop that
/// puts each of those files as an object of the bucket, then the names it wrote — and then the
/// first step of every job of this shape, a FETCH of one of those objects back onto the machine,
/// whose bytes a second program compares with the ones it wrote.
///
/// The loop's word list is a SUBSTITUTION, which is how such a script is written: the fields the
/// listing wrote are the iterations the loop performs. The part fetched back is the one whose
/// bytes are no text at all, so the comparison pins that a transfer carries an object's own
/// bytes in BOTH directions.
fn job_script() -> Vec<String> {
    let mut lines = vec![
        "set -uo pipefail".to_string(),
        "mkdir -p /tmp/parts".to_string(),
        "python3 - <<'PY'".to_string(),
    ];
    for part in PARTS {
        lines.push(format!(
            "with open('/tmp/parts/{}', 'wb') as fh:",
            part.name
        ));
        lines.push(format!("    fh.write({})", part.written));
    }
    lines.push("PY".to_string());
    lines.push("for name in $(ls /tmp/parts); do".to_string());
    lines.push(format!(
        "aws s3api put-object --bucket {BUCKET} --key {WRITTEN_PREFIX}$name \
         --body /tmp/parts/$name --region {REGION} > /dev/null"
    ));
    lines.push("done".to_string());
    lines.push("ls /tmp/parts | tr '\\n' ' '".to_string());
    let fetched = PARTS[2].name;
    lines.push(format!(
        "aws s3api get-object --bucket {BUCKET} --key {WRITTEN_PREFIX}{fetched} \
         --region {REGION} /tmp/fetched > /dev/null"
    ));
    lines.push("python3 - <<'PY'".to_string());
    lines.push("with open('/tmp/fetched', 'rb') as fh:".to_string());
    lines.push("    held = fh.read()".to_string());
    lines.push(format!(
        "with open('/tmp/parts/{fetched}', 'rb') as fh:"
    ));
    lines.push("    written = fh.read()".to_string());
    lines.push("print(len(held), held == written)".to_string());
    lines.push("PY".to_string());
    lines
}

/// Send one script to the node, wait for the invocation and answer what it reports.
async fn ran(emulator: &Emulator, case: &str, instance: &str, commands: &[&str]) -> Value {
    let command_id = send(emulator, case, instance, commands).await;
    finish_due(emulator, &command_id);
    finished(emulator, case, &command_id, instance).await
}

/// Receive from `url` until `wanted` records have arrived, or the budget runs out — answering
/// them in the order the queue handed them over.
///
/// Each message is deleted as it is taken, so a record is answered once however many messages one
/// receive hands over: a standard queue delivers whatever is visible when it is asked, and each
/// event is published on its own, so HOW MANY of them one receive carries is nothing a reader can
/// decide. A caller that has to see several records therefore asks for the number of RECORDS it
/// needs and tells them apart itself.
async fn drained_records(emulator: &Emulator, case: &str, url: &str, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    let mut records: Vec<Value> = Vec::new();
    loop {
        let answered = emulator
            .sqs(
                case,
                "ReceiveMessage",
                &json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": 10,
                    "WaitTimeSeconds": 0,
                }),
            )
            .await;
        for message in answered["Messages"].as_array().unwrap_or(&Vec::new()) {
            let body: Value = message["Body"]
                .as_str()
                .and_then(|text| serde_json::from_str(text).ok())
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a published message carries the event document, got {message}")
                });
            for record in body["Records"].as_array().unwrap_or(&Vec::new()) {
                records.push(record.clone());
            }
            if let Some(handle) = message["ReceiptHandle"].as_str() {
                emulator
                    .sqs(
                        case,
                        "DeleteMessage",
                        &json!({"QueueUrl": url, "ReceiptHandle": handle}),
                    )
                    .await;
            }
        }
        if records.len() >= wanted {
            return records;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} record(s), got {records:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The same drain for a set of writes of DISTINCT keys: `wanted` records, answered as the record
/// per key — and ONE record per write, which is what a queue the bucket notifies of each write
/// publishes.
async fn drained(
    emulator: &Emulator,
    case: &str,
    url: &str,
    wanted: usize,
) -> BTreeMap<String, Value> {
    let mut records: BTreeMap<String, Value> = BTreeMap::new();
    for record in drained_records(emulator, case, url, wanted).await {
        let key = record["s3"]["object"]["key"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            records.insert(key.clone(), record).is_none(),
            "case {case:?}: expected ONE record per write, got a second for {key:?}"
        );
    }
    records
}

/// The one record of `records` that names `key` under `event_name`, or a panic naming the case:
/// the two events one key's own overwrite and removal publish are told apart by the event each
/// one is published under, whichever order or batch the queue handed them over in.
fn record_of(case: &str, records: &[Value], key: &str, event_name: &str) -> Value {
    let found: Vec<&Value> = records
        .iter()
        .filter(|record| {
            record["s3"]["object"]["key"].as_str() == Some(key)
                && record["eventName"].as_str() == Some(event_name)
        })
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected ONE {event_name} record for {key:?}, got {found:?} out of \
         {records:?}"
    );
    found[0].clone()
}

/// RULE: the objects a guest job writes are real objects of the bucket, and each write publishes
/// one record carrying that object's key, size and eTag to the notified queue.
#[tokio::test]
async fn the_objects_a_guest_job_writes_reach_the_bucket_and_the_notified_queue() {
    let case = "the guest job";
    let emulator = Emulator::new();
    let (url, arn) = queue(&emulator, case, "guest-job-objects-queue").await;
    bucket(&emulator, case, &arn).await;
    let instance = node(&emulator, case, "guest-job-objects-role").await;

    let script = job_script();
    let lines: Vec<&str> = script.iter().map(String::as_str).collect();
    let command_id = send(&emulator, case, &instance, &lines).await;
    finish_due(&emulator, &command_id);
    let answered = finished(&emulator, case, &command_id, &instance).await;
    assert_eq!(
        (
            answered["Status"].as_str(),
            answered["ResponseCode"].as_i64(),
            answered["StandardErrorContent"].as_str(),
        ),
        (Some("Success"), Some(0), Some("")),
        "case {case:?}: every object call of the script must be served, got {answered}"
    );
    assert_eq!(
        answered["StandardOutputContent"].as_str(),
        // The program writes the names with a trailing space and NO line terminator, so what
        // the command after it wrote continues that same line: a stream is bytes, and a line
        // of it is finished only by a terminator
        // (`::service_common::posix_shell_session::ShellSession::output`).
        Some(format!("part-00 part-01 part-02 {} True\n", PARTS[2].bytes).as_str()),
        "case {case:?}: expected the names the program wrote and the fetched object's own bytes, \
         got {answered}"
    );

    // The objects themselves, read back through the front door: the bytes are the FILE's, so
    // what the bucket holds is as long as what the program wrote.
    let mut etags: BTreeMap<String, String> = BTreeMap::new();
    for part in PARTS {
        let (status, body, etag) = emulator
            .s3_head(&format!("/{BUCKET}/{WRITTEN_PREFIX}{}", part.name))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the bucket must hold {}, got {status}: {body:?}",
            part.name
        );
        assert_eq!(
            body.as_deref(),
            Some(part.bytes.to_string().as_str()),
            "case {case:?}: expected the {} bytes the program wrote at {}",
            part.bytes,
            part.name
        );
        etags.insert(
            part.name.to_string(),
            etag.unwrap_or_else(|| {
                panic!("case {case:?}: the stored object must report its eTag")
            }),
        );
    }

    // Each part was written once, so the key alone names the write a record came of.
    let records = drained(&emulator, case, &url, PARTS.len()).await;
    for part in PARTS {
        let key = format!("{WRITTEN_PREFIX}{}", part.name);
        let record = records
            .get(&key)
            .unwrap_or_else(|| panic!("case {case:?}: no record for {key}: {records:?}"));
        assert_eq!(
            record["eventName"].as_str(),
            Some(OBJECT_PUT),
            "case {case:?}: expected the event a PUT publishes for {key}, got {record}"
        );
        assert_eq!(
            record["s3"]["bucket"]["name"].as_str(),
            Some(BUCKET),
            "case {case:?}: expected the bucket the job wrote, got {record}"
        );
        assert_eq!(
            record["s3"]["object"]["size"].as_u64(),
            Some(part.bytes as u64),
            "case {case:?}: expected the record to carry the bytes written for {key}, got {record}"
        );
        let etag = etags.get(part.name).map(String::as_str).unwrap_or_default();
        assert_eq!(
            record["s3"]["object"]["eTag"]
                .as_str()
                .map(|held| held.trim_matches('"')),
            Some(etag.trim_matches('"')),
            "case {case:?}: expected the record to carry the object's own eTag for {key}, got \
             {record}"
        );
    }

    // The job's SECOND pass over one of those keys: an overwrite from the guest, then a delete
    // from the guest. The records of a key are ORDERED by their `sequencer` — "you can use the
    // sequencer key to determine the sequence of events" — so the overwrite's rises strictly
    // above the write's, and the removal's rises above that; and a removal names no bytes,
    // because there are none ("the ObjectRemoved event types ... do not carry the object's size
    // or eTag").
    let first = PARTS[0].name;
    let key = format!("{WRITTEN_PREFIX}{first}");
    let wrote = records
        .get(&key)
        .and_then(|record| record["s3"]["object"]["sequencer"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: the write's record carries a sequencer"))
        .to_string();

    let again = ran(
        &emulator,
        case,
        &instance,
        &[
            "set -uo pipefail",
            &format!(
                "printf '%s' overwritten > /tmp/parts/{first}\n\
                 aws s3api put-object --bucket {BUCKET} --key {WRITTEN_PREFIX}{first} \
                 --body /tmp/parts/{first} --region {REGION} > /dev/null"
            ),
            &format!(
                "aws s3api delete-object --bucket {BUCKET} --key {WRITTEN_PREFIX}{first} \
                 --region {REGION} > /dev/null"
            ),
            "echo done",
        ],
    )
    .await;
    assert_eq!(
        (
            again["Status"].as_str(),
            again["ResponseCode"].as_i64(),
            again["StandardErrorContent"].as_str(),
        ),
        (Some("Success"), Some(0), Some("")),
        "case {case:?}: the overwrite and the delete must be served, got {again}"
    );

    // The second pass publishes TWO records for that one key — the overwrite's and the removal's
    // — each as its own message, so both are drained here and each is then picked out by the
    // event it is published under rather than by the order or the batch the queue handed them
    // over in.
    let second_pass = drained_records(&emulator, case, &url, 2).await;
    // The drain that completed the wait handed over no THIRD record for that key: what it
    // brought is the pass's two changes and nothing else, so the two picked out below are the
    // whole of what the queue held for the key when it was last asked. (A record is bound by
    // what it carries, never by a span waited out, so this says nothing about a later poll.)
    assert_eq!(
        second_pass.len(),
        2,
        "case {case:?}: the overwrite and the removal owe one record each and no more, got \
         {second_pass:?}"
    );
    let record = record_of(case, &second_pass, &key, OBJECT_PUT);
    let overwrote = record["s3"]["object"]["sequencer"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        record["s3"]["object"]["size"].as_u64(),
        Some("overwritten".len() as u64),
        "case {case:?}: expected the overwrite's own bytes, got {record}"
    );
    assert!(
        overwrote > wrote,
        "case {case:?}: expected the overwrite's sequencer to rise above {wrote:?}, got \
         {overwrote:?}"
    );

    let record = record_of(case, &second_pass, &key, OBJECT_DELETE);
    assert!(
        record["s3"]["object"]["size"].is_null() && record["s3"]["object"]["eTag"].is_null(),
        "case {case:?}: a removal names no bytes of an object that is gone, got {record}"
    );
    let removal = record["s3"]["object"]["sequencer"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        removal > overwrote,
        "case {case:?}: expected the removal's sequencer to rise above {overwrote:?}, got \
         {removal:?}"
    );
}
