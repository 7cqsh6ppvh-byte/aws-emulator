// SPDX-License-Identifier: CC0-1.0

//! WHAT the boundary refusals of the DOCUMENT and SESSION planes carry, end to end, over
//! tables of inputs rather than the one request a recorded unit happened to send.
//!
//! Five rules are pinned here, each over several operations, members, constraint classes and
//! list positions:
//!
//! 1. WHETHER A CLAUSE QUOTES THE VALUE belongs to the OPERATION: the document create, the
//!    document listing, the two document-permission calls and the connection report state the
//!    member and the requirement alone — whatever constraint class was broken and whichever of
//!    their members broke it — and a clause stated at one of their COLLECTION members quotes
//!    no collection either.
//! 2. WHICH CONSTRAINTS a member's clauses state belongs to the member's PARAMETER: a value
//!    outside several constraints of one member is stated against each of them, the length
//!    band the model declares first and the expression the service publishes after it, and a
//!    value that breaks one of them alone is stated against that one.
//! 3. The TAG WRITE judges the kind of resource it addresses ITSELF, so a resource type
//!    outside the set it admits is stated as no resource type at all — where the sibling tag
//!    REMOVE, carrying the same enumerated type, lists the value set.
//! 4. A `@length` broken by one ELEMENT of a document listing's filter values is stated ONCE
//!    at the VALUES member with the element shape's whole band nested inside it, wherever the
//!    offending element sits in the list.
//! 5. No `Filters` key narrows a document listing twice: a key the request names more than
//!    once is refused naming that key, with every `tag:<tagName>` entry counted under the one
//!    tag key the filter plane takes — while a listing narrowed by distinct keys is served.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so the sentence asserted here is the one a client reads.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// The expression the live service publishes for the `target` of the session plane
/// (`service::refusal::stated_constraints`'s session-target rows), written out here so the
/// suite pins the clause rather than echoing whatever the service holds.
const SESSION_TARGET_EXPRESSION: &str = "^[a-zA-Z0-9_:-]{1,400}$";

/// The expression the model declares for a session's `reason`
/// (`smithy_query(query="shape",shape="SessionReason")`: `length 1..256` with this pattern),
/// which the service publishes as declared.
const SESSION_REASON_EXPRESSION: &str = "^.{1,256}$";

/// The expression the service publishes for a session filter's `value`, which is the band
/// `SessionFilterValue` is bounded by written as an expression.
const SESSION_FILTER_VALUE_EXPRESSION: &str = "^.{1,400}$";

/// The expression the service publishes for the `Name` of a requirement a document declares
/// (`smithy-model/LOCAL-ADDITIONS.md`).
const REQUIRED_DOCUMENT_NAME_EXPRESSION: &str = r"^[a-zA-Z0-9_\-.:/]{3,200}$";

/// The published maximum of `SessionTarget` and `SessionFilterValue`
/// (`smithy_query(query="shape",shape="SessionTarget,SessionFilterValue")`: both
/// `length 1..400`).
const MAX_SESSION_CHARS: usize = 400;

/// The published maximum of `SessionReason`
/// (`smithy_query(query="shape",shape="SessionReason")`: `length 1..256`).
const MAX_REASON_CHARS: usize = 256;

/// The published maximum of `AccountIdList`
/// (`smithy_query(query="shape",shape="AccountIdList")`: `length 0..20`).
const MAX_ACCOUNT_IDS: usize = 20;

/// The published maximum of `DocumentKeyValuesFilterList`
/// (`smithy_query(query="shape",shape="DocumentKeyValuesFilterList")`: `length 0..6`).
const MAX_DOCUMENT_FILTERS: usize = 6;

/// The published maximum of `DocumentKeyValuesFilterValue`
/// (`smithy_query(query="shape",shape="DocumentKeyValuesFilterValues")`: the member targets a
/// value shape of `length 1..256`).
const MAX_FILTER_VALUE_CHARS: usize = 256;

/// A document name inside `DocumentName`'s own expression, so a row about another member
/// breaks nothing else.
const A_DOCUMENT_NAME: &str = "Probe-Document";

/// A managed-node id inside the expression the session plane publishes, so a row about a
/// session's `reason` breaks nothing about its target.
const A_NODE_ID: &str = "i-0123456789abcdef0";

/// The one `DocumentPermissionType` value the model declares
/// (`smithy_query(query="shape",shape="DocumentPermissionType")`).
const SHARE: &str = "Share";

/// The account id every row that needs one carries.
const AN_ACCOUNT: &str = "111122223333";

/// The envelope a refusal carries around its clauses, as the framework writes it.
fn envelope(clauses: &[String]) -> String {
    match clauses {
        [only] => format!("1 validation error detected: {only}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// A clause stating no value: the member and the requirement alone.
fn valueless_clause(member: &str, requirement: &str) -> String {
    format!("Value at '{member}' failed to satisfy constraint: {requirement}")
}

/// The requirement a clause states for a value outside an expression.
fn pattern_requirement(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirement a clause states for a value longer than a ceiling.
fn max_length_requirement(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}

/// The requirement a clause states for a value shorter than a floor.
fn min_length_requirement(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// A value of `length` characters the expressions under test admit every character of.
fn value_of_length(length: usize) -> String {
    "7".repeat(length)
}

/// The refusal one call answers, asserting it is this service's 400 `ValidationException`.
async fn refusal(case: &str, operation: &str, body: &Value) -> String {
    let router = router();
    let (status, response) = call(&router, operation, body).await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException from {operation}, got {status} \
         {response}"
    );
    error_message(&response)
}

/// RULE 1: every clause of these operations states the member and the requirement alone,
/// whatever constraint class was broken.
#[tokio::test]
async fn the_refusals_of_the_document_and_session_planes_state_no_value() {
    // (case, operation, the request, the clauses the refusal states, in order)
    let rows: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "a required document's name outside the published expression",
            "CreateDocument",
            json!({
                "Name": A_DOCUMENT_NAME,
                "Content": "{}",
                "Requires": [{ "Name": "schema*" }],
            }),
            vec![valueless_clause(
                "requires.1.member.name",
                &pattern_requirement(REQUIRED_DOCUMENT_NAME_EXPRESSION),
            )],
        ),
        (
            "the created document's own name outside its expression",
            "CreateDocument",
            json!({ "Name": "ab", "Content": "{}" }),
            vec![valueless_clause(
                "name",
                &pattern_requirement(r"^[a-zA-Z0-9_\-.]{3,128}$"),
            )],
        ),
        (
            "a page size under the document permission read's minimum",
            "DescribeDocumentPermission",
            json!({ "Name": A_DOCUMENT_NAME, "PermissionType": SHARE, "MaxResults": 0 }),
            vec![valueless_clause(
                "maxResults",
                "Member must have value greater than or equal to 1",
            )],
        ),
        (
            "the same read's document name outside its expression",
            "DescribeDocumentPermission",
            json!({ "Name": "ab", "PermissionType": SHARE }),
            vec![valueless_clause(
                "name",
                &pattern_requirement(r"^[a-zA-Z0-9_\-.]{3,128}$"),
            )],
        ),
        (
            "an account list past its ceiling, whose collection is quoted nowhere",
            "ModifyDocumentPermission",
            json!({
                "Name": A_DOCUMENT_NAME,
                "PermissionType": SHARE,
                "AccountIdsToRemove": vec![AN_ACCOUNT; MAX_ACCOUNT_IDS + 1],
            }),
            vec![valueless_clause(
                "accountIdsToRemove",
                &max_length_requirement(MAX_ACCOUNT_IDS),
            )],
        ),
        (
            "the shared version of the same call outside its expression",
            "ModifyDocumentPermission",
            json!({
                "Name": A_DOCUMENT_NAME,
                "PermissionType": SHARE,
                "SharedDocumentVersion": "7",
            }),
            vec![valueless_clause(
                "sharedDocumentVersion",
                &pattern_requirement("([$]LATEST|[$]DEFAULT|[$]ALL)"),
            )],
        ),
        (
            "a filter list past the document listing's ceiling",
            "ListDocuments",
            json!({
                "Filters": (0..=MAX_DOCUMENT_FILTERS)
                    .map(|at| json!({ "Key": format!("tag:key{at}"), "Values": ["v"] }))
                    .collect::<Vec<Value>>(),
            }),
            vec![valueless_clause(
                "filters",
                &max_length_requirement(MAX_DOCUMENT_FILTERS),
            )],
        ),
        (
            "a page size under the same listing's minimum",
            "ListDocuments",
            json!({ "MaxResults": 0 }),
            vec![valueless_clause(
                "maxResults",
                "Member must have value greater than or equal to 1",
            )],
        ),
        (
            "an absent target on the connection report",
            "GetConnectionStatus",
            json!({}),
            vec![valueless_clause("target", "Member must not be null")],
        ),
    ];

    for (case, operation, body, clauses) in rows {
        let stated = refusal(case, operation, &body).await;
        let expected = envelope(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains("Value '"),
            "case {case:?}: no clause of {operation} quotes a value, got {stated:?}"
        );
    }
}

/// RULE 2: a member whose stated set is its own states one clause per constraint the submitted
/// value broke, in the order the service states them — over values on either side of each
/// bound and over the three members of the session plane.
#[tokio::test]
async fn a_session_members_clauses_state_every_constraint_its_value_breaks() {
    let past_the_session_band = value_of_length(MAX_SESSION_CHARS + 1);
    let past_the_reason_band = value_of_length(MAX_REASON_CHARS + 1);

    // (case, operation, the request, the clauses the refusal states, in order)
    let rows: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "an empty target on the connection report: the floor and the expression",
            "GetConnectionStatus",
            json!({ "Target": "" }),
            vec![
                valueless_clause("target", &min_length_requirement(1)),
                valueless_clause("target", &pattern_requirement(SESSION_TARGET_EXPRESSION)),
            ],
        ),
        (
            "a target past the band: the ceiling and the expression",
            "GetConnectionStatus",
            json!({ "Target": &past_the_session_band }),
            vec![
                valueless_clause("target", &max_length_requirement(MAX_SESSION_CHARS)),
                valueless_clause("target", &pattern_requirement(SESSION_TARGET_EXPRESSION)),
            ],
        ),
        (
            "a target inside the band carrying a character the expression does not admit",
            "GetConnectionStatus",
            json!({ "Target": "node.example.invalid" }),
            vec![valueless_clause(
                "target",
                &pattern_requirement(SESSION_TARGET_EXPRESSION),
            )],
        ),
        (
            "a session reason past its band: the ceiling and the expression",
            "StartSession",
            json!({ "Target": A_NODE_ID, "Reason": &past_the_reason_band }),
            vec![
                valueless_clause("reason", &max_length_requirement(MAX_REASON_CHARS)),
                valueless_clause("reason", &pattern_requirement(SESSION_REASON_EXPRESSION)),
            ],
        ),
        (
            "an empty session reason: the floor and the expression",
            "StartSession",
            json!({ "Target": A_NODE_ID, "Reason": "" }),
            vec![
                valueless_clause("reason", &min_length_requirement(1)),
                valueless_clause("reason", &pattern_requirement(SESSION_REASON_EXPRESSION)),
            ],
        ),
        (
            "a session filter value past its band: the ceiling and the expression",
            "DescribeSessions",
            json!({
                "State": "Active",
                "Filters": [{ "key": "Target", "value": &past_the_session_band }],
            }),
            vec![
                valueless_clause(
                    "filters.1.member.value",
                    &max_length_requirement(MAX_SESSION_CHARS),
                ),
                valueless_clause(
                    "filters.1.member.value",
                    &pattern_requirement(SESSION_FILTER_VALUE_EXPRESSION),
                ),
            ],
        ),
        (
            "the same member empty, in the SECOND filter: the floor and the expression",
            "DescribeSessions",
            json!({
                "State": "Active",
                "Filters": [
                    { "key": "Target", "value": A_NODE_ID },
                    { "key": "Owner", "value": "" },
                ],
            }),
            vec![
                valueless_clause("filters.2.member.value", &min_length_requirement(1)),
                valueless_clause(
                    "filters.2.member.value",
                    &pattern_requirement(SESSION_FILTER_VALUE_EXPRESSION),
                ),
            ],
        ),
    ];

    for (case, operation, body, clauses) in rows {
        let stated = refusal(case, operation, &body).await;
        let expected = envelope(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 3: the tag WRITE states its own requirement for a resource type outside the set it
/// admits, however the submitted value missed that set — and the sibling tag REMOVE, carrying
/// the same enumerated type, lists the set.
#[tokio::test]
async fn the_tag_write_states_that_a_resource_type_is_none() {
    // The spellings a value outside the type takes; the requirement belongs to the operation,
    // so nothing about the request moves it.
    let spellings = [
        ("a name no resource type spells", "Bucket"),
        ("an admitted value miscased", "document"),
        ("an admitted value with a suffix", "DocumentVersion"),
        ("the empty string", ""),
    ];
    let expected = envelope(&[valueless_clause(
        "resourceType",
        "Member is not a valid resourceType",
    )]);
    for (case, resource_type) in spellings {
        let stated = refusal(
            case,
            "AddTagsToResource",
            &json!({
                "ResourceType": resource_type,
                "ResourceId": A_DOCUMENT_NAME,
                "Tags": [{ "Key": "owner", "Value": "platform" }],
            }),
        )
        .await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );

        // The decision belongs to the WRITE: the remove states the schema's own clause over
        // the same value set.
        let sibling = refusal(
            case,
            "RemoveTagsFromResource",
            &json!({
                "ResourceType": resource_type,
                "ResourceId": A_DOCUMENT_NAME,
                "TagKeys": ["owner"],
            }),
        )
        .await;
        assert!(
            sibling.contains("Member must satisfy enum value set: ["),
            "case {case:?}: the tag remove lists the value set, got {sibling:?}"
        );
    }
}

/// RULE 4: a band broken by one ELEMENT of a document listing's filter values is ONE clause at
/// the values member, naming the element shape's whole band, whichever element broke it.
#[tokio::test]
async fn a_filter_values_band_is_stated_at_the_values_member() {
    let past_the_band = value_of_length(MAX_FILTER_VALUE_CHARS + 1);
    let requirement = format!(
        "Member must satisfy constraint: [{}, {}]",
        max_length_requirement(MAX_FILTER_VALUE_CHARS),
        min_length_requirement(1)
    );

    // (case, the filters the listing carries, the member the clause is stated at)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "the first value of the first filter",
            json!([{ "Key": "Name", "Values": [&past_the_band] }]),
            "filters.1.member.values",
        ),
        (
            "a later value of the first filter",
            json!([{ "Key": "Name", "Values": ["Echo", &past_the_band] }]),
            "filters.1.member.values",
        ),
        (
            "the value of a later filter",
            json!([
                { "Key": "Name", "Values": ["Echo"] },
                { "Key": "DocumentType", "Values": [&past_the_band] },
            ]),
            "filters.2.member.values",
        ),
        (
            "two offending values, which are still one validation error",
            json!([{ "Key": "Name", "Values": [&past_the_band, &past_the_band] }]),
            "filters.1.member.values",
        ),
    ];

    for (case, filters, member) in rows {
        let stated = refusal(case, "ListDocuments", &json!({ "Filters": filters })).await;
        let expected = envelope(&[valueless_clause(member, &requirement)]);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 5: no `Filters` key narrows a document listing twice, with every tag filter counted
/// under the one tag key the filter plane takes — and a listing narrowed by distinct keys is
/// served.
#[tokio::test]
async fn a_document_listing_refuses_a_filter_key_named_twice() {
    // (case, the filters the listing carries, the key the refusal names)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "two different tag keys, which are one tag key named twice",
            json!([
                { "Key": "tag:Environment", "Values": ["Production"] },
                { "Key": "tag:Project", "Values": ["Apollo"] },
            ]),
            "tag",
        ),
        (
            "the SAME tag key twice",
            json!([
                { "Key": "tag:Environment", "Values": ["Production"] },
                { "Key": "tag:Environment", "Values": ["Development"] },
            ]),
            "tag",
        ),
        (
            "a tag key repeated after an Amazon Web Services-provided key",
            json!([
                { "Key": "tag:Environment", "Values": ["Production"] },
                { "Key": "Owner", "Values": ["Self"] },
                { "Key": "tag:Project", "Values": ["Apollo"] },
            ]),
            "tag",
        ),
        (
            "an Amazon Web Services-provided key named twice",
            json!([
                { "Key": "Owner", "Values": ["Self"] },
                { "Key": "Owner", "Values": ["Amazon"] },
            ]),
            "Owner",
        ),
        (
            "another provided key named twice, after a tag key",
            json!([
                { "Key": "tag:Environment", "Values": ["Production"] },
                { "Key": "DocumentType", "Values": ["Command"] },
                { "Key": "DocumentType", "Values": ["Automation"] },
            ]),
            "DocumentType",
        ),
    ];

    for (case, filters, key) in rows {
        let stated = refusal(case, "ListDocuments", &json!({ "Filters": filters })).await;
        let expected = format!("{key}: should not be specified more than one time.");
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The other direction: distinct keys, including one tag key beside provided ones, narrow
    // one listing and are served.
    let router = router();
    let served: Vec<(&str, Value)> = vec![
        (
            "one tag key beside two provided keys",
            json!([
                { "Key": "tag:Environment", "Values": ["Production"] },
                { "Key": "Owner", "Values": ["Self"] },
                { "Key": "DocumentType", "Values": ["Command"] },
            ]),
        ),
        (
            "one tag key with two values",
            json!([{ "Key": "tag:Environment", "Values": ["Production", "Development"] }]),
        ),
        (
            "every provided key once",
            json!([
                { "Key": "Owner", "Values": ["Self"] },
                { "Key": "Name", "Values": ["Echo"] },
                { "Key": "PlatformTypes", "Values": ["Linux"] },
                { "Key": "DocumentType", "Values": ["Command"] },
                { "Key": "TargetType", "Values": ["/"] },
            ]),
        ),
    ];
    for (case, filters) in served {
        let (status, response) = call(&router, "ListDocuments", &json!({ "Filters": filters })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a listing whose keys are distinct is served, got {status} \
             {response}"
        );
    }
}
