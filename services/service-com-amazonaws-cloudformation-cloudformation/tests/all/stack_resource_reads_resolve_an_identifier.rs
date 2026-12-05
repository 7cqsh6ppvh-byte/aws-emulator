// SPDX-License-Identifier: CC0-1.0

//! How the reads of a stack's RESOURCES answer each FORM a stack identifier may take, over the
//! awsQuery wire.
//!
//! **The rule every case here holds the service to:** a stack is addressed by its NAME or by
//! its WHOLE stack id — "Running stacks: You can specify either the stack's name or its unique
//! stack ID", which `ListStackResourcesInput$StackName`, `DescribeStackResourcesInput$StackName`
//! and `DescribeStackResourceInput$StackName` each document
//! (`smithy_query(query="operation", operation="ListStackResources,DescribeStackResources,\
//! DescribeStackResource")`) — and those two forms name the SAME stack, so a resource read
//! answers identically whichever one the request sent. An identifier the operation TAKES as
//! addressing a stack reaches the LOOKUP, and one no stack carries is answered as the missing
//! stack it is: `ValidationError` at HTTP 400, worded with that operation's own not-found
//! template and the identifier spelled exactly as the request sent it — never as a malformed
//! request, which a caller must be able to tell apart from a stack that is gone.
//!
//! The bare unique id a stack id (`arn:…:stack/<name>/<unique-id>`) ends in is such an
//! identifier at the listing, whose validator names its member `StackNameOrId` and takes that
//! form: the tail addresses no stack — only a name and a whole stack id do — so it is answered
//! as absent rather than refused for its shape.
//!
//! The identifier table spans the class rather than one recorded request: a unique-id tail led
//! by a digit, that same tail upper-cased and with its digits ungrouped, a tail nothing ever
//! minted, a whole stack-id ARN of a stack nothing created, and a name nothing created — each
//! crossed with all three resource reads, and with the live stack's own tail asserted beside
//! them. WHICH forms each operation admits is pinned by `stack_unique_id_identifiers.rs` and
//! the shape of the constraint refusal by `stack_identifier_refusals.rs`; what is asserted here
//! is the SENTENCE an admitted identifier that names no stack earns from each read, and that
//! the two forms that do address a live stack report one and the same answer.

use crate::harness::{call, create_stack, member, refusal, router, settled_stack, xml_text, xml_texts};

/// Two resources of two different owning services, so each read has more than one record to
/// report and the comparison between the addressing forms is over a LIST rather than a value.
const TEMPLATE: &str = r#"{"Resources":{
     "Setting":{"Type":"AWS::SSM::Parameter",
                "Properties":{"Type":"String","Value":"resolve-identically"}},
     "Announcement":{"Type":"AWS::SNS::Topic",
                "Properties":{"DisplayName":"resolve-identically"}}}}"#;

/// One read of a stack's resources: the members it needs besides `StackName`, the template it
/// words a stack it could not resolve with (the text before and after the identifier), and
/// whether its validator takes the bare unique id of a stack id as an addressing form.
struct ResourceRead {
    action: &'static str,
    extra: &'static [(&'static str, &'static str)],
    absent: (&'static str, &'static str),
    takes_a_unique_id: bool,
}

const READS: &[ResourceRead] = &[
    ResourceRead {
        action: "ListStackResources",
        extra: &[],
        absent: ("Stack with id ", " does not exist"),
        // The one read whose validator names the member `StackNameOrId`, which takes a bare
        // unique id beside the name and the ARN.
        takes_a_unique_id: true,
    },
    ResourceRead {
        action: "DescribeStackResources",
        extra: &[],
        absent: ("Stack with id ", " does not exist"),
        takes_a_unique_id: false,
    },
    ResourceRead {
        action: "DescribeStackResource",
        extra: &[("LogicalResourceId", "Setting")],
        absent: ("Stack '", "' does not exist"),
        takes_a_unique_id: false,
    },
    ResourceRead {
        action: "DescribeStackResource",
        extra: &[("LogicalResourceId", "Announcement")],
        absent: ("Stack '", "' does not exist"),
        takes_a_unique_id: false,
    },
];

/// A unique id in the 8-4-4-4-12 hexadecimal form a stack id ends in that nothing ever minted,
/// led by a LETTER — so it is also a stack-name run, which every one of these operations takes.
const UNMINTED_LETTER_LED_TAIL: &str = "af2504e0-4f89-11d3-9a0c-0305e82c3301";

/// The same, led by a DIGIT: no name run, so only the read that takes a bare unique id admits
/// it.
const UNMINTED_DIGIT_LED_TAIL: &str = "3f2504e0-4f89-11d3-9a0c-0305e82c3301";

/// A name no case here creates, which every read takes and none resolves.
const UNCREATED_NAME: &str = "resolve-identically-never-created";

fn members_of(read: &ResourceRead, identifier: &str) -> Vec<(String, String)> {
    let mut members = vec![member("StackName", identifier)];
    members.extend(read.extra.iter().map(|(key, value)| member(key, value)));
    members
}

/// What a resource read reports per resource, in the order it reported them: the logical id the
/// template declared, the physical id the deployment assigned, the type and the resource-level
/// status. Read off the parallel element lists every one of these answers carries, which is
/// what makes two answers comparable whichever read produced them.
fn reported_resources(body: &str) -> Vec<(String, String, String, String)> {
    xml_texts(body, "LogicalResourceId")
        .into_iter()
        .zip(xml_texts(body, "PhysicalResourceId"))
        .zip(xml_texts(body, "ResourceType"))
        .zip(xml_texts(body, "ResourceStatus"))
        .map(|(((logical, physical), kind), status)| (logical, physical, kind, status))
        .collect()
}

/// The unique id a stack id ends in: everything after the last `/`.
fn unique_id_of(stack_id: &str) -> String {
    stack_id
        .rsplit('/')
        .next()
        .expect("a stack id's last segment")
        .to_string()
}

/// Stand up one stack, waiting for the status it settles on rather than for any span, and
/// answer the router, the stack's whole id and the bare unique id that id ends in.
async fn a_live_stack(
    name: &str,
) -> (smithy_server_runtime::MultiServiceRouter, String, String) {
    let router = router();
    let (status, body) = create_stack(&router, name, TEMPLATE, &[]).await;
    assert_eq!(
        status, 200,
        "expected CreateStack to be accepted, got {status} {body}"
    );
    let settled = settled_stack(name, &router, crate::harness::REGION, name).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "expected the stack to settle on CREATE_COMPLETE, got {settled}"
    );
    let stack_id = xml_text(&settled, "StackId").expect("the stack's own id");
    let unique_id = unique_id_of(&stack_id);
    (router, stack_id, unique_id)
}

/// RULE: the name and the whole stack id address the same stack, so every read of its resources
/// answers identically whichever was sent — and the bare unique id that stack id ends in
/// addresses no stack, so the read that takes that form answers it as the absent stack it is.
#[tokio::test]
async fn a_name_and_a_stack_id_report_the_same_resources() {
    let (router, stack_id, minted) = a_live_stack("resolve-identically-live").await;

    for read in READS {
        let case = format!("{} with {:?}", read.action, read.extra);
        let (by_name, named) = call(
            &router,
            read.action,
            &members_of(read, "resolve-identically-live"),
        )
        .await;
        assert_eq!(
            by_name, 200,
            "case {case:?}: expected the stack's name to be served, got {by_name} {named}"
        );
        let (by_id, identified) = call(&router, read.action, &members_of(read, &stack_id)).await;
        assert_eq!(
            by_id, 200,
            "case {case:?}: expected the stack's id to be served, got {by_id} {identified}"
        );
        let reported = reported_resources(&named);
        assert!(
            !reported.is_empty(),
            "case {case:?}: expected the read to report the stack's resources, got {named}"
        );
        assert_eq!(
            reported,
            reported_resources(&identified),
            "case {case:?}: expected the name and the stack id to report the same resources, \
             got {named} and {identified}"
        );
        // The stack a read resolved is the same record whichever form named it, so a read that
        // reports the stack's id at all reports the stack's own either way (the listing's
        // summaries carry no stack id, which is why this is a check of what IS reported).
        let reported_ids = xml_texts(&named, "StackId");
        assert!(
            reported_ids.iter().all(|reported| *reported == stack_id),
            "case {case:?}: expected every reported stack id to be {stack_id:?}, got \
             {reported_ids:?}"
        );
        assert_eq!(
            reported_ids,
            xml_texts(&identified, "StackId"),
            "case {case:?}: expected the name and the stack id to report the same stack, got \
             {named} and {identified}"
        );
    }

    // The tail of that very stack id: a form the listing TAKES, which addresses no stack.
    let expected = format!("Stack with id {minted} does not exist");
    let (status, body) = call(
        &router,
        "ListStackResources",
        &[member("StackName", minted.as_str())],
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"the live stack's bare unique id\": expected HTTP 400, got {status} {body}"
    );
    assert_eq!(
        refusal(&body),
        ("ValidationError".to_string(), expected.clone()),
        "case \"the live stack's bare unique id\": expected ValidationError {expected:?}, \
         got {body}"
    );
}

/// RULE, stated over the class: an identifier a read TAKES but no stack carries earns that
/// read's own not-found sentence, naming the identifier exactly as sent; one the read does not
/// take is refused for its own shape instead.
#[tokio::test]
async fn an_identifier_no_stack_carries_is_answered_as_the_missing_stack() {
    let (router, stack_id, minted) = a_live_stack("resolve-identically-absent").await;
    // Built from the live stack's OWN unique id, whose leading character is random hexadecimal,
    // so each row differs from a value this service really minted only along what the rule
    // generalises over: the leading character's class, the case of the hexadecimal, whether the
    // digits are grouped, and the whole ARN around them.
    let digit_led = format!("0{}", &minted[1..]);
    let upper = digit_led.to_ascii_uppercase();
    let ungrouped = digit_led.replace('-', "");
    let other_arn = format!(
        "{}/{UNMINTED_DIGIT_LED_TAIL}",
        stack_id
            .rsplit_once('/')
            .expect("a stack id's last separator")
            .0
    );

    for (case, identifier, only_the_listing_takes_it) in [
        ("a name nothing created", UNCREATED_NAME, false),
        ("a stack-id ARN of a stack nothing created", &other_arn, false),
        (
            "a letter-led unique id nothing ever minted",
            UNMINTED_LETTER_LED_TAIL,
            false,
        ),
        ("a digit-led unique id", &digit_led, true),
        ("that unique id in upper-case hexadecimal", &upper, true),
        ("that unique id with its digits ungrouped", &ungrouped, true),
    ] {
        for read in READS {
            let case = format!("{} naming {case}", read.action);
            let (status, body) = call(&router, read.action, &members_of(read, identifier)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} {body}"
            );
            let (code, message) = refusal(&body);
            assert_eq!(
                code, "ValidationError",
                "case {case:?}: expected ValidationError, got {code:?} {message:?}"
            );
            if only_the_listing_takes_it && !read.takes_a_unique_id {
                assert!(
                    message.contains("regular expression pattern"),
                    "case {case:?}: expected the constraint refusal, got {message:?}"
                );
                continue;
            }
            let (opens, closes) = read.absent;
            let expected = format!("{opens}{identifier}{closes}");
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}
