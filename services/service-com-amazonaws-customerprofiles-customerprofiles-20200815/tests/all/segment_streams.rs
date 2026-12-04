// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the segment membership event stream of a domain:
//! `AssociateStreamForSegments`, `GetStreamForSegments` and
//! `DisassociateStreamForSegments`.
//!
//! The rule under test: a domain's segment event stream is one domain-level association,
//! addressed by the domain's name alone. An association persists the destination and role
//! the request named and the instant it happened, and `GetStreamForSegments` answers from
//! that record — `RUNNING` with those two ARNs and no instant for a disassociation that has
//! not happened — while a domain that holds no association is `ResourceNotFoundException`
//! (404). A disassociation stops the stored association rather than dropping it, so the
//! same read then answers `STOPPED`, still names its destination, and carries a
//! `DisassociatedAt` no earlier than its `AssociatedAt`; a repeated one answers the same.
//! "A domain can have only one associated stream at a time", so a second association while
//! the stored one is still publishing is refused with `BadRequestException` (400) and the
//! record is left as it was, while an association made once the stream is stopped replaces
//! it. Reading changes nothing, and a domain that is not stored is 404 for every one of the
//! three.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test
//! harness, in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};

use service_com_amazonaws_customerprofiles_customerprofiles_20200815::state::{
    segment_stream_disassociated, SEGMENT_STREAM_STATE_RUNNING, SEGMENT_STREAM_STATE_STOPPED,
};

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator};

/// `AssociateStreamForSegments` over the wire: `POST /domains/{DomainName}/segment-streams`.
async fn associate(emulator: &Emulator, domain: &str, body: Value) -> (u16, Value) {
    emulator
        .post(&format!("/domains/{domain}/segment-streams"), body)
        .await
}

/// `GetStreamForSegments` over the wire: `GET /domains/{DomainName}/segment-streams`.
async fn get(emulator: &Emulator, domain: &str) -> (u16, Value) {
    emulator
        .send("GET", &format!("/domains/{domain}/segment-streams"), None)
        .await
}

/// `DisassociateStreamForSegments` over the wire:
/// `DELETE /domains/{DomainName}/segment-streams`.
async fn disassociate(emulator: &Emulator, domain: &str) -> (u16, Value) {
    emulator
        .send("DELETE", &format!("/domains/{domain}/segment-streams"), None)
        .await
}

/// One timestamp member of a read, as the seconds-since-the-epoch number the wire carries.
fn instant(body: &Value, member: &str) -> Option<f64> {
    body.get(member).and_then(Value::as_f64)
}

/// The request body an association of `destination`/`role` sends.
fn association(destination: &str, role: &str) -> Value {
    json!({ "DestinationArn": destination, "DestinationRoleArn": role })
}

/// RULE: an association persists the destination and role the request named, so a read
/// answers that record as `RUNNING` with no disassociation instant; a disassociation stops
/// that same record, so the read then answers `STOPPED` with the destination it stopped and
/// a `DisassociatedAt` no earlier than its `AssociatedAt`; a repeated disassociation answers
/// the same, and a further association replaces the record.
#[tokio::test]
async fn an_associated_segment_stream_reads_back_and_a_disassociation_stops_it() {
    let emulator = Emulator::new();

    // The longest values the model admits: `DestinationArnString` is @length(max 2048) and
    // `DestinationRoleArn` @length(max 512) with pattern "arn:aws:iam:.*:[0-9]+:"
    // (smithy_query query=shape shape=DestinationArnString,DestinationRoleArn), and
    // `DomainName` is @length(max 64) with pattern "^[a-zA-Z0-9_-]+$".
    let longest_destination = format!(
        "arn:aws:kinesis:us-east-1:000000000000:stream/{}",
        "s".repeat(2048 - 46)
    );
    let longest_role = format!(
        "arn:aws:iam::000000000000:role/{}",
        "r".repeat(512 - 31)
    );
    let longest_domain = "D".repeat(64);

    // The rows differ along what the rule generalises over: the shape of the domain's name,
    // and the form of the destination and role ARNs — partition, region, account, path and
    // length.
    let rows: Vec<(&str, &str, String, String)> = vec![
        (
            "a destination and a role in this account",
            "streamdom",
            "arn:aws:kinesis:us-east-1:000000000000:stream/segment-events".to_string(),
            "arn:aws:iam::000000000000:role/CustomerProfilesSegmentStream".to_string(),
        ),
        (
            "a hyphenated domain and a destination in another region and account",
            "segment-stream-dom",
            "arn:aws:kinesis:eu-west-1:123456789012:stream/segment_events-2".to_string(),
            "arn:aws:iam::123456789012:role/service-role/cp-segments".to_string(),
        ),
        (
            "an underscored domain and a destination in another partition",
            "segment_stream_dom_2",
            "arn:aws-cn:kinesis:cn-north-1:210987654321:stream/segments".to_string(),
            "arn:aws:iam::210987654321:role/cn-segments".to_string(),
        ),
        (
            "the longest domain name, destination and role the model admits",
            &longest_domain,
            longest_destination,
            longest_role,
        ),
    ];

    for (case, domain, destination, role) in &rows {
        emulator.create_domain(domain, 90).await;

        // A domain that was never associated with a stream has none to report.
        let (status, absent) = get(&emulator, domain).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected GetStreamForSegments 404 before any association, got \
             {status} {absent:?}"
        );
        let expected = format!("No segment event stream found for domain {domain}");
        assert_eq!(
            (error_code(&absent), error_message(&absent)),
            ("ResourceNotFoundException", expected.as_str()),
            "case {case:?}: expected ResourceNotFoundException {expected:?}, got {absent:?}"
        );

        let (status, associated) =
            associate(&emulator, domain, association(destination, role)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected AssociateStreamForSegments 200, got {status} \
             {associated:?}"
        );

        // The read answers the association that was just stored.
        let (status, running) = get(&emulator, domain).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetStreamForSegments 200, got {status} {running:?}"
        );
        for (member, expected) in [
            ("DomainName", json!(domain)),
            ("DestinationArn", json!(destination)),
            ("DestinationRoleArn", json!(role)),
            ("State", json!(SEGMENT_STREAM_STATE_RUNNING)),
            // A segment reaches the stream through a subscription on it, and none is
            // stored, so the list is reported present and empty.
            ("AssociatedSegments", json!([])),
        ] {
            assert_eq!(
                running.get(member),
                Some(&expected),
                "case {case:?}: expected {member} = {expected:?}, got {:?}",
                running.get(member)
            );
        }
        let associated_at = instant(&running, "AssociatedAt").unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected an AssociatedAt timestamp, got {:?}",
                running.get("AssociatedAt")
            )
        });
        // Nothing disassociated the stream and nothing found it unable to publish, so
        // neither member is reported.
        for member in ["DisassociatedAt", "FailureReason"] {
            assert_eq!(
                running.get(member),
                None,
                "case {case:?}: expected no {member} on a running association, got {:?}",
                running.get(member)
            );
        }

        // A read reports, so a second one answers exactly the same.
        let (status, again) = get(&emulator, domain).await;
        assert_eq!(
            (status, &again),
            (200, &running),
            "case {case:?}: a read must not change what a later caller sees"
        );

        let (status, stopped_answer) = disassociate(&emulator, domain).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DisassociateStreamForSegments 200, got {status} \
             {stopped_answer:?}"
        );
        // The disassociation confirms itself with the one sentence this surface words that
        // confirmation with, whatever the row.
        assert_eq!(
            stopped_answer.get("Message").and_then(Value::as_str),
            Some(segment_stream_disassociated().as_str()),
            "case {case:?}: expected the confirmation {:?}, got {stopped_answer:?}",
            segment_stream_disassociated()
        );

        // The association stopped, so the read answers the same record in its stopped
        // state: the destination it stopped, the instant it was associated, and the instant
        // it stopped.
        let (status, stopped) = get(&emulator, domain).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a stopped association still readable, got {status} \
             {stopped:?}"
        );
        for (member, expected) in [
            ("DomainName", json!(domain)),
            ("DestinationArn", json!(destination)),
            ("DestinationRoleArn", json!(role)),
            ("State", json!(SEGMENT_STREAM_STATE_STOPPED)),
        ] {
            assert_eq!(
                stopped.get(member),
                Some(&expected),
                "case {case:?}: expected {member} = {expected:?} after the disassociation, \
                 got {:?}",
                stopped.get(member)
            );
        }
        assert_eq!(
            instant(&stopped, "AssociatedAt"),
            Some(associated_at),
            "case {case:?}: expected AssociatedAt to stay {associated_at:?}, got {:?}",
            stopped.get("AssociatedAt")
        );
        let disassociated_at = instant(&stopped, "DisassociatedAt").unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a DisassociatedAt timestamp, got {:?}",
                stopped.get("DisassociatedAt")
            )
        });
        assert!(
            disassociated_at >= associated_at,
            "case {case:?}: expected DisassociatedAt {disassociated_at:?} no earlier than \
             AssociatedAt {associated_at:?}"
        );

        // The stream stopped once, so a repeated disassociation answers the same and leaves
        // the instant it stopped at where the first one put it.
        let (status, repeated) = disassociate(&emulator, domain).await;
        assert_eq!(
            (status, repeated.get("Message").and_then(Value::as_str)),
            (200, Some(segment_stream_disassociated().as_str())),
            "case {case:?}: expected a repeated disassociation to answer the same, got \
             {status} {repeated:?}"
        );
        let (status, still_stopped) = get(&emulator, domain).await;
        assert_eq!(
            (status, &still_stopped),
            (200, &stopped),
            "case {case:?}: expected a repeated disassociation to change nothing"
        );

        // A further association replaces the record: another destination, publishing again,
        // and no instant for the disassociation the previous association went through.
        let replacement = "arn:aws:kinesis:us-west-2:555555555555:stream/replacement";
        let replacement_role = "arn:aws:iam::555555555555:role/replacement";
        let (status, body) = associate(
            &emulator,
            domain,
            association(replacement, replacement_role),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the replacing association to answer 200, got {status} \
             {body:?}"
        );
        let (status, replaced) = get(&emulator, domain).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the replacing association readable, got {status} \
             {replaced:?}"
        );
        for (member, expected) in [
            ("DestinationArn", json!(replacement)),
            ("DestinationRoleArn", json!(replacement_role)),
            ("State", json!(SEGMENT_STREAM_STATE_RUNNING)),
        ] {
            assert_eq!(
                replaced.get(member),
                Some(&expected),
                "case {case:?}: expected {member} = {expected:?} after re-associating, got \
                 {:?}",
                replaced.get(member)
            );
        }
        assert_eq!(
            replaced.get("DisassociatedAt"),
            None,
            "case {case:?}: expected a re-associated stream to carry no DisassociatedAt, \
             got {:?}",
            replaced.get("DisassociatedAt")
        );
        let re_associated_at = instant(&replaced, "AssociatedAt").unwrap_or_default();
        assert!(
            re_associated_at >= associated_at,
            "case {case:?}: expected the new AssociatedAt {re_associated_at:?} no earlier \
             than the previous one {associated_at:?}"
        );
    }
}

/// RULE: "a domain can have only one associated stream at a time", so an association asked
/// of a domain whose stream is still publishing is refused and the record is left exactly as
/// it was; once the stream has been stopped the same association is taken.
///
/// The rows differ along what the second association carries: another destination and role,
/// the very ones the live association holds, and one of them changed.
#[tokio::test]
async fn a_second_association_is_refused_while_the_stream_is_publishing() {
    let emulator = Emulator::new();
    let domain = "onestreamdom";
    emulator.create_domain(domain, 90).await;

    let destination = "arn:aws:kinesis:us-east-1:000000000000:stream/live";
    let role = "arn:aws:iam::000000000000:role/live";
    let (status, body) = associate(&emulator, domain, association(destination, role)).await;
    assert_eq!(
        status, 200,
        "expected the first association to answer 200, got {status} {body:?}"
    );
    let (_, live) = get(&emulator, domain).await;

    // (case, the destination and role the second association carries)
    let rows: Vec<(&str, &str, &str)> = vec![
        (
            "another destination and role",
            "arn:aws:kinesis:us-east-1:000000000000:stream/other",
            "arn:aws:iam::000000000000:role/other",
        ),
        ("the very destination and role already live", destination, role),
        (
            "the live destination under another role",
            destination,
            "arn:aws:iam::000000000000:role/another",
        ),
    ];

    for (case, other_destination, other_role) in rows {
        let (status, body) =
            associate(&emulator, domain, association(other_destination, other_role)).await;
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (
                400,
                "BadRequestException",
                "Domain already has an active stream association"
            ),
            "case {case:?}: expected 400 BadRequestException naming the active association, \
             got {status} {body:?}"
        );
        let (status, after) = get(&emulator, domain).await;
        assert_eq!(
            (status, &after),
            (200, &live),
            "case {case:?}: a refused association leaves the live one untouched"
        );
    }

    // A stopped stream is publishing nothing, so the domain takes a new association. The
    // disassociation confirms itself in the service's own fixed sentence.
    let (status, body) = disassociate(&emulator, domain).await;
    assert_eq!(
        (status, body.get("Message").and_then(Value::as_str)),
        (200, Some("Stream disassociated successfully")),
        "expected the disassociation to confirm itself, got {status} {body:?}"
    );
    let replacement = "arn:aws:kinesis:us-east-1:000000000000:stream/after-stop";
    let replacement_role = "arn:aws:iam::000000000000:role/after-stop";
    let (status, body) = associate(
        &emulator,
        domain,
        association(replacement, replacement_role),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected an association after the stop to answer 200, got {status} {body:?}"
    );
    let (status, replaced) = get(&emulator, domain).await;
    assert_eq!(
        (
            status,
            replaced.get("DestinationArn").and_then(Value::as_str),
            replaced.get("State").and_then(Value::as_str)
        ),
        (200, Some(replacement), Some(SEGMENT_STREAM_STATE_RUNNING)),
        "expected the stopped record replaced by the new association, got {replaced:?}"
    );
}

/// RULE: the association belongs to the domain it was made under, so one domain's stream is
/// never another's and it is dropped with the domain.
#[tokio::test]
async fn a_segment_stream_belongs_to_the_domain_it_was_associated_under() {
    let emulator = Emulator::new();

    let holders = [
        (
            "first",
            "arn:aws:kinesis:us-east-1:000000000000:stream/first",
            "arn:aws:iam::000000000000:role/first",
        ),
        (
            "second",
            "arn:aws:kinesis:us-east-1:000000000000:stream/second",
            "arn:aws:iam::000000000000:role/second",
        ),
    ];
    for (domain, destination, role) in holders {
        emulator.create_domain(domain, 90).await;
        let (status, body) = associate(&emulator, domain, association(destination, role)).await;
        assert_eq!(
            status, 200,
            "case {domain:?}: expected AssociateStreamForSegments 200, got {status} {body:?}"
        );
    }
    // A domain of its own, associated with nothing.
    emulator.create_domain("unassociated", 90).await;

    for (domain, destination, role) in holders {
        let (status, read) = get(&emulator, domain).await;
        assert_eq!(
            status, 200,
            "case {domain:?}: expected its own association readable, got {status} {read:?}"
        );
        assert_eq!(
            (
                read.get("DestinationArn").and_then(Value::as_str),
                read.get("DestinationRoleArn").and_then(Value::as_str)
            ),
            (Some(destination), Some(role)),
            "case {domain:?}: expected its own destination and role, got {read:?}"
        );
    }

    let (status, read) = get(&emulator, "unassociated").await;
    assert_eq!(
        status, 404,
        "case \"a domain of its own\": expected 404, got {status} {read:?}"
    );

    // Disassociating one domain's stream leaves the other's publishing.
    let (status, body) = disassociate(&emulator, "first").await;
    assert_eq!(
        status, 200,
        "case \"one disassociation\": expected 200, got {status} {body:?}"
    );
    for (domain, expected_state) in [
        ("first", SEGMENT_STREAM_STATE_STOPPED),
        ("second", SEGMENT_STREAM_STATE_RUNNING),
    ] {
        let (status, read) = get(&emulator, domain).await;
        assert_eq!(
            (status, read.get("State").and_then(Value::as_str)),
            (200, Some(expected_state)),
            "case {domain:?}: expected State {expected_state:?}, got {read:?}"
        );
    }

    // The association is owned by the domain, so it goes with it: a domain re-created under
    // the same name holds no stream.
    let (status, deleted) = emulator.send("DELETE", "/domains/second", None).await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain\": expected 200, got {status} {deleted:?}"
    );
    emulator.create_domain("second", 90).await;
    let (status, read) = get(&emulator, "second").await;
    assert_eq!(
        status, 404,
        "case \"a re-created domain\": expected no stream to survive the domain, got \
         {status} {read:?}"
    );
    let expected = "No segment event stream found for domain second";
    assert_eq!(
        error_message(&read),
        expected,
        "case \"a re-created domain\": expected {expected:?}, got {read:?}"
    );
}

/// RULE: a reference to a domain that is not stored is `ResourceNotFoundException` (404)
/// from every operation of this surface, and nothing is persisted for it.
#[tokio::test]
async fn an_absent_domain_has_no_segment_stream_to_read_or_change() {
    let emulator = Emulator::new();
    emulator.create_domain("here", 90).await;

    let request = association(
        "arn:aws:kinesis:us-east-1:000000000000:stream/anything",
        "arn:aws:iam::000000000000:role/anything",
    );

    for (case, domain) in [
        ("a domain that was never created", "nowhere"),
        ("a domain whose name differs in case", "Here"),
    ] {
        for (operation, (status, refused)) in [
            (
                "AssociateStreamForSegments",
                associate(&emulator, domain, request.clone()).await,
            ),
            ("GetStreamForSegments", get(&emulator, domain).await),
            (
                "DisassociateStreamForSegments",
                disassociate(&emulator, domain).await,
            ),
        ] {
            assert_eq!(
                status, 404,
                "case {case:?}: expected {operation} 404, got {status} {refused:?}"
            );
            let expected = format!("Domain with name {domain} could not be found");
            assert_eq!(
                (error_code(&refused), error_message(&refused)),
                ("ResourceNotFoundException", expected.as_str()),
                "case {case:?}: expected ResourceNotFoundException {expected:?} from \
                 {operation}, got {refused:?}"
            );
        }
    }

    // The domain that does exist was not touched by any of those refusals.
    let (status, read) = get(&emulator, "here").await;
    assert_eq!(
        status, 404,
        "case \"the stored domain\": expected it to hold no association, got {status} \
         {read:?}"
    );
    let expected = "No segment event stream found for domain here";
    assert_eq!(
        error_message(&read),
        expected,
        "case \"the stored domain\": expected {expected:?}, got {read:?}"
    );
}
