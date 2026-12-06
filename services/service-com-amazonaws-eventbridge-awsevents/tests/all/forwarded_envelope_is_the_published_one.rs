// SPDX-License-Identifier: CC0-1.0

//! What a bus-to-bus forward DELIVERS, compared with the same event published
//! directly onto the destination bus — end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter`, with Amazon SQS and IAM mounted on the same engine so each
//! copy is read where a consumer reads it: off the queue a rule's target names.
//!
//! The RULE asserted here: a rule whose target is another event bus PUBLISHES the
//! event onto that bus, so what the destination bus delivers is the event that was
//! published — the forwarded envelope carries exactly the same FIELD SET, with the
//! same values, as the same event delivered by a publication made directly onto
//! that bus, except for the `id` the receiving bus mints, the event's own `time`
//! and its `detail`; it carries no replay name, because a forward is not a replay;
//! and the copy that arrived BY a forward is not forwarded on, so a further
//! bus-to-bus link out of the destination bus publishes nothing for it while it
//! still forwards an event published directly on that bus.
//!
//! The rows differ along what the rule generalises over: the CONTENT of the
//! envelope that crosses the link — whether the publication names resources at all,
//! one of them or several, and whether its `detail` is flat or a nested document —
//! because the claim is about the envelope being carried over whole rather than
//! about any one member of it.
//!
//! What this adds to `tests/all/bus_forward_happens_once.rs` (which spans the SHAPE
//! of the mesh and the hop limit) is the comparison against the direct delivery:
//! the field set of the two copies, member by member, over several envelope
//! contents.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::SERVICE_PRINCIPAL;

use crate::bus_forward_authorization::{bus_arn, given_bus, given_rule};
use crate::target_dispatch::{
    drain, emulator, events, given_queue, given_role, Emulator, DETAIL_TYPE, SOURCE,
};

/// The role every forward below is made under: EventBridge may assume it and its
/// own inline policy allows the publication, so no row turns on the identity half
/// of the decision.
const FORWARDING_ROLE: &str = "envelope-forward-role";
const PUT_EVENTS_ACTION: &str = "events:PutEvents";

/// The envelope member a REPLAYED event carries and no other delivery does.
/// Spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make this suite pass.
const REPLAY_NAME: &str = "replay-name";

/// The members the two copies must agree on: everything the envelope carries
/// except the `id` the receiving bus mints for its own ingestion, the event's own
/// `time` (two publications are two instants) and the `detail`, which is what
/// tells the two events apart here.
const CARRIED_OVER: [&str; 6] = [
    "version",
    "source",
    "detail-type",
    "account",
    "region",
    "resources",
];

/// How long a delivery is waited for before the queue is read as not having
/// received it: generous, because what is asserted is WHICH queue received rather
/// than how fast the host is.
const DELIVERY_BUDGET: Duration = Duration::from_secs(30);

/// How often a queue is read again while waiting for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One row: the case, the `Resources` the publication names, and the `Detail` it
/// carries under the nonce that names the publication.
struct Row {
    case: &'static str,
    resources: fn() -> Value,
    detail: fn(&str) -> Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a publication naming no resources, with a flat detail",
            resources: || json!([]),
            detail: |nonce| json!({ "nonce": nonce, "orderId": "A-1" }),
        },
        Row {
            case: "a publication naming one resource",
            resources: || json!([bus_arn(FIRST)]),
            detail: |nonce| json!({ "nonce": nonce }),
        },
        Row {
            case: "a publication naming several resources",
            resources: || {
                json!([
                    bus_arn(FIRST),
                    bus_arn(SECOND),
                    "arn:aws:s3:::demo-forward-bucket",
                ])
            },
            detail: |nonce| json!({ "nonce": nonce, "items": [1, 2, 3] }),
        },
        Row {
            case: "a publication whose detail is a nested document",
            resources: || json!([bus_arn(FIRST)]),
            detail: |nonce| {
                json!({
                    "nonce": nonce,
                    "order": { "id": "A-1", "lines": [{ "sku": "s-1", "qty": 2 }] },
                })
            },
        },
    ]
}

/// The buses of the chain: the event is published on the first, forwarded onto the
/// second, and the second's own bus target names the third.
const FIRST: &str = "hop-first";
const SECOND: &str = "hop-second";
const THIRD: &str = "hop-third";

/// The nonce of the event published on the FIRST bus, which reaches the second by a
/// forward.
const FORWARDED: &str = "forwarded";

/// The nonce of the event published directly on the SECOND bus, which is the copy
/// the forwarded one is compared against — and which the second bus forwards on to
/// the third, because a publication is not a forward.
const DIRECT: &str = "direct";

/// Publish one event onto `bus`, carrying `detail` and `resources`; answers the
/// `EventId` the publication was given.
async fn publish(
    emulator: &Emulator,
    case: &str,
    bus: &str,
    resources: &Value,
    detail: &Value,
) -> String {
    let (status, body) = events(
        emulator,
        "PutEvents",
        &json!({
            "Entries": [{
                "EventBusName": bus,
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Resources": resources,
                "Detail": detail.to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutEvents on {bus} answered {status} {body}"
    );
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents on {bus} reported a failed entry: {body}"
    );
    body["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: PutEvents minted no EventId: {body}"))
        .to_string()
}

/// Every envelope the queue at `url` holds once it holds `want` of them, so a
/// delivery still in flight is read again rather than read as missing; gives up
/// after [`DELIVERY_BUDGET`] so a delivery that never arrives fails the assertion
/// that follows instead of hanging.
async fn envelopes(emulator: &Emulator, case: &str, url: &str, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut held: Vec<Value> = Vec::new();
    loop {
        for message in drain(emulator, url).await {
            let text = message["Body"].as_str().unwrap_or_default().to_string();
            held.push(serde_json::from_str(&text).unwrap_or_else(|error| {
                panic!("case {case:?}: a delivered body is not JSON ({error}): {text:?}")
            }));
        }
        if held.len() >= want || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The one envelope of `held` whose `detail.nonce` is `nonce`.
fn by_nonce(case: &str, where_from: &str, nonce: &str, held: &[Value]) -> Value {
    let found: Vec<&Value> = held
        .iter()
        .filter(|envelope| envelope["detail"]["nonce"] == json!(nonce))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one {nonce:?} envelope on {where_from}, got {held:?}"
    );
    found[0].clone()
}

/// The member names one envelope carries.
fn members(envelope: &Value) -> BTreeSet<String> {
    envelope
        .as_object()
        .map(|fields| fields.keys().cloned().collect())
        .unwrap_or_default()
}

/// RULE: the forwarded envelope is the published envelope — the same field set with
/// the same values as a direct delivery carries — and the copy that arrived by the
/// forward is not forwarded on, while the link it would have crossed still carries
/// an event published directly on that bus.
#[tokio::test]
async fn a_forwarded_envelope_matches_a_direct_delivery_and_crosses_one_link() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let role_arn = given_role(
            &emulator,
            FORWARDING_ROLE,
            SERVICE_PRINCIPAL,
            Some(PUT_EVENTS_ACTION),
        )
        .await;

        for bus in [FIRST, SECOND, THIRD] {
            given_bus(&emulator, case, bus).await;
        }
        // The two observing queues: one on the bus the forward reaches, one on the
        // bus a FURTHER link out of it names.
        let (second_url, second_arn) = given_queue(&emulator, "hop-second-sink").await;
        let (third_url, third_arn) = given_queue(&emulator, "hop-third-sink").await;

        // The first bus forwards onto the second; the second forwards onto the
        // third and delivers to its own queue; the third delivers to its own queue.
        given_rule(
            &emulator,
            case,
            FIRST,
            "hop-first-rule",
            json!([{ "Id": "bus", "Arn": bus_arn(SECOND), "RoleArn": &role_arn }]),
        )
        .await;
        given_rule(
            &emulator,
            case,
            SECOND,
            "hop-second-rule",
            json!([
                { "Id": "sink", "Arn": &second_arn },
                { "Id": "bus", "Arn": bus_arn(THIRD), "RoleArn": &role_arn },
            ]),
        )
        .await;
        given_rule(
            &emulator,
            case,
            THIRD,
            "hop-third-rule",
            json!([{ "Id": "sink", "Arn": &third_arn }]),
        )
        .await;

        let resources = (row.resources)();
        let forwarded_detail = (row.detail)(FORWARDED);
        let direct_detail = (row.detail)(DIRECT);

        // One publication on the head of the chain, which reaches the second bus by
        // a forward, and one made DIRECTLY on the second bus, which is what the
        // forwarded copy is compared against.
        let forwarded_id = publish(&emulator, case, FIRST, &resources, &forwarded_detail).await;
        let direct_id = publish(&emulator, case, SECOND, &resources, &direct_detail).await;

        // Both copies are read off the second bus's queue first: once both are
        // there, the routing and delivery of both publications are done, so the
        // third bus's queue is read as holding what it holds rather than as not yet
        // delivered to.
        let on_second = envelopes(&emulator, case, &second_url, 2).await;
        assert_eq!(
            on_second.len(),
            2,
            "case {case:?}: expected the forwarded and the direct copy on the second bus's \
             queue, got {on_second:?}"
        );
        let forwarded = by_nonce(case, "the second bus's queue", FORWARDED, &on_second);
        let direct = by_nonce(case, "the second bus's queue", DIRECT, &on_second);

        assert_eq!(
            members(&forwarded),
            members(&direct),
            "case {case:?}: expected the forwarded envelope to carry the field set a direct \
             delivery carries, got {forwarded} against {direct}"
        );
        for member in CARRIED_OVER {
            assert_eq!(
                forwarded[member], direct[member],
                "case {case:?}: expected the forwarded envelope's {member} to be the direct \
                 delivery's {:?}, got {:?}",
                direct[member], forwarded[member]
            );
        }
        assert_eq!(
            direct["resources"], resources,
            "case {case:?}: the direct delivery carries the resources the publication named, \
             got {:?}",
            direct["resources"]
        );
        assert_eq!(
            forwarded["detail"], forwarded_detail,
            "case {case:?}: the forwarded copy carries the detail that was published, got {:?}",
            forwarded["detail"]
        );
        for (which, envelope) in [("forwarded", &forwarded), ("direct", &direct)] {
            assert!(
                envelope.get(REPLAY_NAME).is_none(),
                "case {case:?}: the {which} copy is not a replayed event, so it carries no \
                 {REPLAY_NAME}, got {envelope}"
            );
        }
        // The receiving bus INGESTED the forward, so it delivers the copy under an
        // id of its own — not the publication's, and not the other copy's.
        let forwarded_delivered = forwarded["id"].as_str().unwrap_or_default();
        assert!(
            !forwarded_delivered.is_empty()
                && forwarded_delivered != forwarded_id
                && forwarded_delivered != direct["id"].as_str().unwrap_or_default(),
            "case {case:?}: expected the forwarded copy to carry an id of the receiving bus's \
             own, got {forwarded_delivered:?} for a publication of {forwarded_id:?} beside \
             {direct}"
        );
        assert_eq!(
            direct["id"].as_str().unwrap_or_default(),
            direct_id,
            "case {case:?}: the event delivered on the bus it was published on carries that \
             publication's own id, got {direct}"
        );

        // The third bus holds the copy of the event published DIRECTLY on the second
        // bus — so the link is live — and nothing for the event that reached the
        // second bus by a forward, which is not forwarded on.
        let mut on_third = envelopes(&emulator, case, &third_url, 1).await;
        // And once more, so a copy a second hop would have delivered is READ here
        // rather than left on the queue unexamined.
        on_third.extend(envelopes(&emulator, case, &third_url, 0).await);
        let nonces: Vec<Value> = on_third
            .iter()
            .map(|envelope| envelope["detail"]["nonce"].clone())
            .collect();
        assert_eq!(
            nonces,
            vec![json!(DIRECT)],
            "case {case:?}: expected the third bus to hold only the event published directly on \
             the second bus, got {on_third:?}"
        );
    }
}
