// SPDX-License-Identifier: CC0-1.0

//! How this service words a refusal on the OPSCENTER and OPSMETADATA plane, and what an
//! OpsItem LISTING reports, end to end — over a TABLE of inputs rather than the one request a
//! recorded unit happened to send.
//!
//! Five rules are pinned here:
//!
//! 1. A refusal of `GetOpsItem`, `UpdateOpsItem`, `AssociateOpsItemRelatedItem` or
//!    `ListOpsItemRelatedItems` states the member and the requirement alone, with nothing of
//!    what the caller sent — whatever constraint class was broken and whatever position in a
//!    list the member sat at — while the OpsItem QUERY beside them quotes it.
//! 2. The ARN an OpsItem is addressed by is held to the whole grammar an OpsItem's ARN has:
//!    an ARN outside it is a shape fault stating that expression, not a missing OpsItem, and
//!    the expression a clause quotes admits every ARN the service mints and none of the ARNs
//!    it refused.
//! 3. The value set an OpsItem status refusal lists is the set the service ACCEPTS, which is
//!    wider than this checkout's model declares, and it is one sequence for the type however
//!    the refusal was provoked.
//! 4. A filter value of the OpsMetadata listing outside its band is stated ONCE at the values
//!    member that holds it, quoting the list the caller submitted whole and nesting the
//!    element shape's whole band — and an `OpsMetadataArn` broken in two ways states the
//!    expression before the length, quoting however long an ARN the caller sent.
//! 5. An `OpsMetadataArn` that names no Region names no object at any endpoint, so every
//!    operation taking one answers the invalid-argument refusal for it rather than reporting
//!    the object as absent.
//! 6. Every OpsItem summary a query reports carries the ARN that OpsItem is read back by.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call`], [`call_in_region`], [`error_code`],
//! [`error_message`]) dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>` through
//! the multi-service router. Nothing reaches into the state struct, so a response that is not
//! computed from persisted state cannot pass: every read follows a write.

use regex::Regex;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{
    call, call_in_region, error_code, error_message, router, ACCOUNT, REGION,
};

/// A second Region, to pin that an ARN a summary reports names the Region the call was
/// addressed to. The first is the harness's own [`REGION`].
const OTHER_REGION: &str = "eu-central-1";

/// An account other than the one this emulator serves.
const OTHER_ACCOUNT: &str = "111122223333";

/// The `OpsItemStatus` values the live service ACCEPTS, written out here independently of the
/// service: the twenty `com.amazonaws.ssm#OpsItemStatus` declares
/// (`smithy_query(query="shape",shape="OpsItemStatus")`) and the three Change Manager review
/// states it does not — the approval that can still be asked for and the two a review reaches
/// after the change was already made.
const ACCEPTED_OPS_ITEM_STATUSES: &[&str] = &[
    "Open",
    "InProgress",
    "Resolved",
    "Pending",
    "TimedOut",
    "Cancelling",
    "Cancelled",
    "Failed",
    "CompletedWithSuccess",
    "CompletedWithFailure",
    "Scheduled",
    "RunbookInProgress",
    "PendingChangeCalendarOverride",
    "ChangeCalendarOverrideApproved",
    "ChangeCalendarOverrideRejected",
    "PendingApproval",
    "Approved",
    "Revoked",
    "Rejected",
    "Closed",
    "Unapproved",
    "ApprovedInRetrospect",
    "RejectedInRetrospect",
];

/// The expression the service holds an `OpsItemArn` to, as a clause quotes it: written out
/// here rather than read from the service, so the test pins the grammar instead of echoing
/// it.
const OPS_ITEM_ARN_EXPRESSION: &str =
    r"arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[0-9]{12}:opsitem/(oi)-[0-9a-f]{12}";

/// The expression the service publishes for an `OpsMetadataArn`, on the same terms
/// (`smithy_query(query="shape",shape="OpsMetadataArn")`, without the whole-value pair the
/// model wrote around it).
const OPS_METADATA_ARN_EXPRESSION: &str =
    r"arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:opsmetadata\/([a-zA-Z0-9-_\.\/]*)";

/// The published band of an OpsMetadata filter's values
/// (`smithy_query(query="shape",shape="OpsMetadataFilterValueList")`: the member targets
/// `OpsMetadataFilterValue`, `length 1..1024`).
const FILTER_VALUE_MAX: usize = 1024;

/// The published ceiling of an `OpsMetadataArn`
/// (`smithy_query(query="shape",shape="OpsMetadataArn")`: `length 1..1011`).
const OPS_METADATA_ARN_MAX: usize = 1011;

/// The sentence an ARN that names no Region is refused with, written out here independently of
/// the service: fixed text for the class, with nothing of the request in it.
const REGION_UNSPECIFIED: &str =
    "Invalid OpsMetadataArn. You must specify correct Region in the Amazon Resource Name (ARN).";

/// The sentence an ARN of this account that names no object is refused with, on the same
/// terms.
const NOT_FOUND: &str =
    "OpsMetadata object not found. Verify the Amazon Resource Name (ARN) and try again.";

/// The envelope a refusal of ONE broken constraint carries, as the framework writes it.
fn one_violation(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The ARN the OpsItem `id` names in `region`, written out here independently of the service.
fn ops_item_arn(region: &str, id: &str) -> String {
    format!("arn:aws:ssm:{region}:{ACCOUNT}:opsitem/{id}")
}

/// `CreateOpsItem` in `region`, asserting it succeeded, and returning the id it minted.
async fn open_ops_item(router: &MultiServiceRouter, region: &str, title: &str) -> String {
    let (status, response) = call_in_region(
        router,
        region,
        "CreateOpsItem",
        &json!({
            "Title": title,
            "Description": format!("what {title} is about"),
            "Source": "opscenter-refusal-wording",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {title:?}: CreateOpsItem must succeed, got {status} {response}"
    );
    response["OpsItemId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The refusal message `operation` answers `body` with, asserting it was refused 400.
async fn refusal(case: &str, operation: &str, body: &Value) -> String {
    refusal_in(case, REGION, operation, body).await
}

/// [`refusal`] at `region`.
async fn refusal_in(case: &str, region: &str, operation: &str, body: &Value) -> String {
    let router = router();
    let (status, response) = call_in_region(&router, region, operation, body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the request to be refused, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        "ValidationException",
        "case {case:?}: expected the boundary refusal, got {response}"
    );
    error_message(&response)
}

/// RULE 1: the four OpsCenter operations whose refusals state NO value state none for every
/// member and every constraint class, and the OpsItem query beside them quotes the value it
/// refused.
#[tokio::test]
async fn an_opscenter_refusal_states_the_member_and_not_the_value() {
    // (case, operation, body, the subject the clause opens with, the value no clause may
    // quote)
    let long_category = "c".repeat(65);
    let cases: Vec<(&str, &str, Value, String, &str)> = vec![
        (
            "an OpsItem id outside its expression, read",
            "GetOpsItem",
            json!({ "OpsItemId": "oi-0123456789AB" }),
            "Value at 'opsItemId'".to_string(),
            "oi-0123456789AB",
        ),
        (
            "an OpsItem ARN outside the grammar an ARN has",
            "GetOpsItem",
            json!({
                "OpsItemId": "oi-0123456789ab",
                "OpsItemArn": format!("arn:aws:ssm:{REGION}:acct-segment:opsitem/oi-0123456789ab"),
            }),
            "Value at 'opsItemArn'".to_string(),
            "acct-segment",
        ),
        (
            "a status outside its enumerated type, edited",
            "UpdateOpsItem",
            json!({ "OpsItemId": "oi-0123456789ab", "Status": "Reopened" }),
            "Value at 'status'".to_string(),
            "Reopened",
        ),
        (
            "a priority above the range its type carries",
            "UpdateOpsItem",
            json!({ "OpsItemId": "oi-0123456789ab", "Priority": 9 }),
            "Value at 'priority'".to_string(),
            "9",
        ),
        (
            "a category past the length its shape admits",
            "UpdateOpsItem",
            json!({ "OpsItemId": "oi-0123456789ab", "Category": long_category.clone() }),
            "Value at 'category'".to_string(),
            &long_category,
        ),
        (
            "an OpsItem id outside its expression, attached to",
            "AssociateOpsItemRelatedItem",
            json!({
                "OpsItemId": "oi-0123456789AB",
                "AssociationType": "IsParentOf",
                "ResourceType": "AWS::SSMIncidents::IncidentRecord",
                "ResourceUri": "arn:aws:ssm-incidents::000000000000:incident-record/x/y",
            }),
            "Value at 'opsItemId'".to_string(),
            "oi-0123456789AB",
        ),
        (
            "a required member the attach left out altogether",
            "AssociateOpsItemRelatedItem",
            json!({
                "OpsItemId": "oi-0123456789ab",
                "AssociationType": "IsParentOf",
                "ResourceType": "AWS::SSMIncidents::IncidentRecord",
            }),
            "Value at 'resourceUri'".to_string(),
            "IsParentOf",
        ),
        (
            "a related-item filter key outside its enumerated type",
            "ListOpsItemRelatedItems",
            json!({
                "OpsItemId": "oi-0123456789ab",
                "Filters": [{ "Key": "ResourceArn", "Values": ["x"], "Operator": "Equal" }],
            }),
            "Value at 'filters.1.member.key'".to_string(),
            "ResourceArn",
        ),
        (
            "the same filter key in a later list element",
            "ListOpsItemRelatedItems",
            json!({
                "OpsItemId": "oi-0123456789ab",
                "Filters": [
                    { "Key": "ResourceType", "Values": ["x"], "Operator": "Equal" },
                    { "Key": "ResourceArn", "Values": ["y"], "Operator": "Equal" },
                ],
            }),
            "Value at 'filters.2.member.key'".to_string(),
            "ResourceArn",
        ),
        (
            "a related-item page size above its range",
            "ListOpsItemRelatedItems",
            json!({ "OpsItemId": "oi-0123456789ab", "MaxResults": 51 }),
            "Value at 'maxResults'".to_string(),
            "51",
        ),
    ];

    for (case, operation, body, subject, withheld) in cases {
        let stated = refusal(case, operation, &body).await;
        assert!(
            stated.contains(&subject),
            "case {case:?}: expected a clause opening {subject:?}, got {stated:?}"
        );
        assert!(
            !stated.contains("Value '"),
            "case {case:?}: expected no value quoted, got {stated:?}"
        );
        assert!(
            !stated.contains(withheld),
            "case {case:?}: expected {withheld:?} withheld, got {stated:?}"
        );
    }

    // The OpsItem QUERY beside them quotes the value it refused, so the decision belongs to
    // the operation rather than to the plane or to the member.
    let quoted = refusal(
        "an OpsItem query's own filter key",
        "DescribeOpsItems",
        &json!({
            "OpsItemFilters": [{
                "Key": "NotARealFilterKey",
                "Values": ["Open"],
                "Operator": "Equal",
            }],
        }),
    )
    .await;
    assert!(
        quoted.contains("Value 'NotARealFilterKey' at 'opsItemFilters.1.member.key'"),
        "case an OpsItem query: expected the value quoted, got {quoted:?}"
    );
}

/// RULE 2: the grammar an `OpsItemArn` is held to — enforced, stated, and the same wherever
/// the shape is carried.
///
/// The rows differ along WHICH part of the ARN is wrong: the account segment, the resource
/// prefix, the id's own alphabet, its width, and what follows it. A shape-valid ARN is not a
/// shape fault: it resolves, and is answered by whose it is and whether it names the OpsItem.
#[tokio::test]
async fn the_whole_ops_item_arn_grammar_is_enforced_and_stated() {
    let router = router();
    let held = open_ops_item(&router, REGION, "the OpsItem an ARN addresses").await;
    let valid = ops_item_arn(REGION, &held);

    // (case, the ARN the request names)
    let refused: Vec<(&str, String)> = vec![
        (
            "an account segment that is not twelve digits",
            format!("arn:aws:ssm:{REGION}:acct-segment:opsitem/{held}"),
        ),
        (
            "an ARN stopping at the resource prefix",
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsitem"),
        ),
        (
            "an ARN naming no OpsItem resource at all",
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter/{held}"),
        ),
        (
            "an id whose twelve characters are not hexadecimal",
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsitem/oi-zzzzzzzzzzzz"),
        ),
        (
            "an id whose hexadecimal is upper case",
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsitem/oi-0123456789AB"),
        ),
        (
            "an id one digit short of the twelve",
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsitem/oi-0123456789a"),
        ),
        (
            "an ARN carrying more after the OpsItem it names",
            format!("{valid}/and-more"),
        ),
    ];

    let clause = one_violation(&format!(
        "Value at 'opsItemArn' failed to satisfy constraint: Member must satisfy regular \
         expression pattern: {OPS_ITEM_ARN_EXPRESSION}"
    ));
    let published = Regex::new(&format!("^(?:{OPS_ITEM_ARN_EXPRESSION})$"))
        .expect("the expression a clause quotes compiles");

    for (case, arn) in &refused {
        // The READ and the EDIT carry the same shape, so both are held to it.
        for operation in ["GetOpsItem", "UpdateOpsItem"] {
            let stated = refusal(
                case,
                operation,
                &json!({ "OpsItemId": held, "OpsItemArn": arn }),
            )
            .await;
            assert_eq!(
                stated, clause,
                "case {case:?} through {operation}: expected {clause:?}, got {stated:?}"
            );
        }
        assert!(
            !published.is_match(arn),
            "case {case:?}: the quoted expression must admit none of the ARNs it refused, \
             and it admits {arn:?}"
        );
    }

    assert!(
        published.is_match(&valid),
        "case the ARN the service minted: the quoted expression must admit it, got {valid:?}"
    );

    // A shape-valid ARN resolves: its own OpsItem is served, another of this account is a
    // missing OpsItem, and one of another account is not this requester's to read.
    let (status, response) = call(
        &router,
        "GetOpsItem",
        &json!({ "OpsItemId": held, "OpsItemArn": valid }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case its own ARN: the read must succeed, got {status} {response}"
    );
    assert_eq!(
        response["OpsItem"]["OpsItemArn"].as_str(),
        Some(valid.as_str()),
        "case its own ARN: expected the ARN the read reports to be the one it was asked by, \
         got {response}"
    );

    // (case, the ARN, the refusal it is answered with)
    let resolved: Vec<(&str, String, &str)> = vec![
        (
            "a shape-valid ARN of this account naming another OpsItem",
            ops_item_arn(REGION, "oi-0123456789ab"),
            "OpsItemNotFoundException",
        ),
        (
            "a shape-valid ARN of another account",
            format!("arn:aws:ssm:{REGION}:{OTHER_ACCOUNT}:opsitem/{held}"),
            "OpsItemAccessDeniedException",
        ),
    ];
    for (case, arn, expected) in resolved {
        let (status, response) = call(
            &router,
            "GetOpsItem",
            &json!({ "OpsItemId": held, "OpsItemArn": arn }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the read to be refused, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            expected,
            "case {case:?}: expected {expected}, got {response}"
        );
    }
}

/// The values one `enum value set: [...]` clause lists, in the order it listed them.
fn listed_values(case: &str, stated: &str) -> Vec<String> {
    let (_, set) = stated
        .split_once("enum value set: [")
        .unwrap_or_else(|| panic!("case {case:?}: the clause lists no enum value set: {stated}"));
    set.trim_end_matches(']')
        .split(", ")
        .map(str::to_string)
        .collect()
}

/// RULE 3: the set an OpsItem status refusal lists is the set the service ACCEPTS — the three
/// review states this checkout's model does not declare included — and it is ONE sequence for
/// the type, whichever value provoked the refusal.
#[tokio::test]
async fn an_ops_item_status_refusal_lists_the_set_the_service_accepts() {
    // Values outside the type, differing in form: a status of another service's vocabulary,
    // an accepted value in another case, and one that is not a word of the domain at all.
    let outside = ["Reopened", "OPEN", "NotAStatus"];
    let mut sequences: Vec<Vec<String>> = Vec::new();

    for value in outside {
        let stated = refusal(
            value,
            "UpdateOpsItem",
            &json!({ "OpsItemId": "oi-0123456789ab", "Status": value }),
        )
        .await;
        let listed = listed_values(value, &stated);
        let mut sorted = listed.clone();
        sorted.sort();
        let mut expected: Vec<String> = ACCEPTED_OPS_ITEM_STATUSES
            .iter()
            .map(|status| (*status).to_string())
            .collect();
        expected.sort();
        assert_eq!(
            sorted, expected,
            "case {value:?}: expected the set the service accepts, got {listed:?}"
        );
        sequences.push(listed);
    }

    let first = sequences
        .first()
        .cloned()
        .expect("every refused value states a set");
    for (value, listed) in outside.iter().zip(sequences.iter()) {
        assert_eq!(
            listed, &first,
            "case {value:?}: the sequence belongs to the type, so every refusal lists it the \
             same way; expected {first:?}, got {listed:?}"
        );
    }

    // What the member ADMITS is the modelled `@enum`, which this checkout's snapshot declares
    // narrower than the set above: the twenty it lists are served and the three it does not
    // are refused, with the whole accepted set stated. Pinned so the gap between what the
    // sentence lists and what the member takes is visible, and so it closes here when the
    // snapshot is refreshed with the three.
    let router = router();
    let held = open_ops_item(&router, REGION, "the OpsItem a status is moved on").await;
    let declared_by_the_model = &ACCEPTED_OPS_ITEM_STATUSES[..20];
    for status in declared_by_the_model {
        let (code, response) = call(
            &router,
            "UpdateOpsItem",
            &json!({ "OpsItemId": held, "Status": status }),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {status:?}: a status the model declares must be served, got {code} {response}"
        );
    }
    for status in &ACCEPTED_OPS_ITEM_STATUSES[20..] {
        let stated = refusal(
            status,
            "UpdateOpsItem",
            &json!({ "OpsItemId": held, "Status": status }),
        )
        .await;
        let listed = listed_values(status, &stated);
        assert!(
            listed.iter().any(|value| value == status),
            "case {status:?}: a status the snapshot does not declare is still refused, and the \
             sentence lists it among the values the service accepts; got {listed:?}"
        );
    }
}

/// RULE 4, the collection half: an OpsMetadata filter value outside its band is ONE clause at
/// the values member that holds it, quoting the list the caller submitted WHOLE and nesting
/// the element shape's whole band.
///
/// The rows differ along which bound was broken and how long the value is; the bounds
/// themselves, and one value inside them, are served.
#[tokio::test]
async fn an_ops_metadata_filter_value_outside_its_band_is_stated_at_the_values_member() {
    let band = "Member must satisfy constraint: [Member must have length less than or equal \
                to 1024, Member must have length greater than or equal to 1]";

    // (case, the values the filter carries)
    let refused: Vec<(&str, Vec<String>)> = vec![
        (
            "one character past the ceiling",
            vec!["v".repeat(FILTER_VALUE_MAX + 1)],
        ),
        (
            "far past the ceiling",
            vec!["v".repeat(4 * FILTER_VALUE_MAX)],
        ),
        ("short of the floor", vec![String::new()]),
        (
            "a second value past the ceiling beside a legal one",
            vec!["legal".to_string(), "v".repeat(FILTER_VALUE_MAX + 1)],
        ),
    ];

    for (case, values) in refused {
        let stated = refusal(
            case,
            "ListOpsMetadata",
            &json!({ "Filters": [{ "Key": "ResourceId", "Values": values }] }),
        )
        .await;
        let quoted = format!("[{}]", values.join(", "));
        let expected = one_violation(&format!(
            "Value '{quoted}' at 'filters.1.member.values' failed to satisfy constraint: {band}"
        ));
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains("... ["),
            "case {case:?}: expected the submitted list quoted whole, got {stated:?}"
        );
    }

    // The published bounds themselves, and a value inside them, are served.
    let router = router();
    for (case, value) in [
        ("at the floor", "v".to_string()),
        ("inside the band", "v".repeat(64)),
        ("at the ceiling", "v".repeat(FILTER_VALUE_MAX)),
    ] {
        let (status, response) = call(
            &router,
            "ListOpsMetadata",
            &json!({ "Filters": [{ "Key": "ResourceId", "Values": [value] }] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a value inside the band must be served, got {status} {response}"
        );
    }
}

/// RULE 4, the scalar half: an `OpsMetadataArn` broken in two ways states the EXPRESSION
/// before the length, and an ARN past the ceiling is quoted however long it is.
#[tokio::test]
async fn an_ops_metadata_arn_refusal_states_the_expression_before_the_length() {
    let expression = format!(
        "failed to satisfy constraint: Member must satisfy regular expression pattern: \
         {OPS_METADATA_ARN_EXPRESSION}"
    );

    // An EMPTY ARN breaks the expression and the floor at once: two clauses about one member,
    // the expression first. Every operation taking one states it alike.
    for operation in ["DeleteOpsMetadata", "GetOpsMetadata", "UpdateOpsMetadata"] {
        let mut body = json!({ "OpsMetadataArn": "" });
        if operation == "UpdateOpsMetadata" {
            body["MetadataToUpdate"] = json!({ "Key0": { "Value": "v" } });
        }
        let stated = refusal("an empty ARN", operation, &body).await;
        let expected = format!(
            "2 validation errors detected: Value '' at 'opsMetadataArn' {expression}; Value \
             '' at 'opsMetadataArn' failed to satisfy constraint: Member must have length \
             greater than or equal to 1"
        );
        assert_eq!(
            stated, expected,
            "case an empty ARN through {operation}: expected {expected:?}, got {stated:?}"
        );
    }

    // An ARN past the ceiling is quoted WHOLE, however far past it the caller went: the
    // elision the validating walk stores for a long value is not wire text this service emits.
    let prefix = format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsmetadata/aws/ssm/");
    for over in [1_usize, 2, 97] {
        let length = OPS_METADATA_ARN_MAX + over;
        let arn = format!(
            "{prefix}{}",
            "a".repeat(length.saturating_sub(prefix.len()))
        );
        assert_eq!(
            arn.len(),
            length,
            "case {over} past the ceiling: the row must build an ARN of {length} bytes"
        );
        let stated = refusal(
            "an ARN past the ceiling",
            "DeleteOpsMetadata",
            &json!({ "OpsMetadataArn": arn }),
        )
        .await;
        let expected = one_violation(&format!(
            "Value '{arn}' at 'opsMetadataArn' failed to satisfy constraint: Member must have \
             length less than or equal to {OPS_METADATA_ARN_MAX}"
        ));
        assert_eq!(
            stated, expected,
            "case {over} past the ceiling: expected the whole ARN quoted, got {stated:?}"
        );
    }
}

/// RULE 5: an `OpsMetadataArn` that names no Region names no object at any endpoint, so it is
/// the invalid-argument refusal rather than a report that the object is absent — and every
/// operation taking one answers it alike.
///
/// The rows differ along what else the ARN leaves out and which Region the call is addressed
/// to; an ARN that DOES name a Region keeps the not-found refusal, so the rule is about the
/// Region segment rather than about every ARN nothing created.
#[tokio::test]
async fn an_ops_metadata_arn_that_names_no_region_is_an_invalid_argument() {
    // (case, the ARN the request names, the code it is refused with, the sentence it carries)
    let cases: Vec<(&str, String, &str, &str)> = vec![
        (
            // A value this emulator cannot read as an ARN at all — the shortest the
            // expression admits names no PARTITION either — is left to the store, which
            // holds no object under it: the same fail-safe direction whose-the-ARN-is takes.
            "the shortest ARN the expression admits, which names no partition either",
            "arn::ssm:::opsmetadata/".to_string(),
            "OpsMetadataNotFoundException",
            NOT_FOUND,
        ),
        (
            "an ARN naming the partition and no Region",
            format!("arn:aws:ssm::{ACCOUNT}:opsmetadata/aws/ssm/Nothing/opsmetadata"),
            "OpsMetadataInvalidArgumentException",
            REGION_UNSPECIFIED,
        ),
        (
            "an ARN naming neither Region nor account",
            "arn:aws:ssm:::opsmetadata/aws/ssm/Nothing/opsmetadata".to_string(),
            "OpsMetadataInvalidArgumentException",
            REGION_UNSPECIFIED,
        ),
        (
            "an ARN naming a Region this endpoint does not serve",
            format!("arn:aws:ssm:{OTHER_REGION}:{ACCOUNT}:opsmetadata/aws/ssm/Nothing/opsmetadata"),
            "OpsMetadataNotFoundException",
            NOT_FOUND,
        ),
        (
            "an ARN naming this Region and no object",
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsmetadata/aws/ssm/Nothing/opsmetadata"),
            "OpsMetadataNotFoundException",
            NOT_FOUND,
        ),
    ];

    let router = router();
    for (case, arn, code, message) in cases {
        for operation in ["DeleteOpsMetadata", "GetOpsMetadata", "UpdateOpsMetadata"] {
            let mut body = json!({ "OpsMetadataArn": arn });
            if operation == "UpdateOpsMetadata" {
                body["MetadataToUpdate"] = json!({ "Key0": { "Value": "v" } });
            }
            let (status, response) = call(&router, operation, &body).await;
            assert_eq!(
                status, 400,
                "case {case:?} through {operation}: expected a refusal, got {status} {response}"
            );
            assert_eq!(
                error_code(&response),
                code,
                "case {case:?} through {operation}: expected {code}, got {response}"
            );
            assert_eq!(
                error_message(&response),
                message,
                "case {case:?} through {operation}: expected {message:?}, got {response}"
            );
        }
    }
}

/// RULE 6: every OpsItem summary a query reports carries the ARN that OpsItem is read back by
/// — the Region the call was addressed to included — so a client that addresses an OpsItem by
/// ARN from a listing has one.
///
/// The rows differ along the Region the OpsItems were opened at and how many a query reports.
#[tokio::test]
async fn every_ops_item_summary_a_query_reports_carries_the_arn_it_is_read_back_by() {
    let router = router();

    // (case, the Region, how many OpsItems it holds)
    for (case, region, count) in [
        ("one OpsItem at the first Region", REGION, 1_usize),
        ("three more at the first Region", REGION, 3),
        ("two at another Region", OTHER_REGION, 2),
    ] {
        let mut opened: Vec<String> = Vec::with_capacity(count);
        for index in 0..count {
            opened.push(open_ops_item(&router, region, &format!("{case} #{index}")).await);
        }

        let (status, response) =
            call_in_region(&router, region, "DescribeOpsItems", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the query must be served, got {status} {response}"
        );
        let summaries = response["OpsItemSummaries"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        for id in &opened {
            let summary = summaries
                .iter()
                .find(|summary| summary["OpsItemId"].as_str() == Some(id.as_str()))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a summary for {id}, got {response}")
                });
            let expected = ops_item_arn(region, id);
            assert_eq!(
                summary["OpsItemArn"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the ARN of {id} on its summary, got {summary}"
            );

            // The ARN a listing reports is the one the single-OpsItem read reports, and the
            // one that read is answered by.
            let (status, read) = call_in_region(
                &router,
                region,
                "GetOpsItem",
                &json!({ "OpsItemId": id, "OpsItemArn": expected }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the read by the ARN the listing reported must succeed, got \
                 {status} {read}"
            );
            assert_eq!(
                read["OpsItem"]["OpsItemArn"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the read to report the same ARN, got {read}"
            );
        }
    }
}
