// SPDX-License-Identifier: CC0-1.0

//! WHAT a refusal clause of this service carries, end to end, over a table of inputs rather
//! than the one request a recorded unit happened to send.
//!
//! Four rules are pinned here, each over several operations, members, constraint classes and
//! list positions:
//!
//! 1. WHETHER A CLAUSE QUOTES THE VALUE belongs to the OPERATION: the operations recorded
//!    stating none report the member and the requirement alone, whatever constraint class was
//!    broken and whichever of their members broke it, while every other operation quotes what
//!    the caller sent.
//! 2. WHICH CONSTRAINTS a member's clauses state, and IN WHICH ORDER, belongs to the member's
//!    shape: a value outside several constraints of one member is stated against each of them,
//!    the EXPRESSION the shape publishes first and the length bounds after it, and a value
//!    that breaks one of them alone is stated against that one.
//! 3. WHICH EXPRESSION a `@pattern` clause names is the one the service PUBLISHES for the
//!    member's shape — for a filter key the model writes as an alternation inside a group
//!    inside the whole-value pair, the bare alternation.
//! 4. A constraint broken by one ELEMENT of a collection is stated ONCE at the COLLECTION
//!    MEMBER, with the element shape's whole set nested inside it, wherever that element shape
//!    is carried and whatever position in the list the element sat at.
//!
//! A fifth rule is about a value set rather than a clause: the data type name a node summary
//! counts is the set the service admits, so the extension type is admitted and listed beside
//! the node type — and an aggregation of a data type nothing here holds counts nothing rather
//! than counting the nodes it was not asked about.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ssm_amazonssm::state::{
    ComAmazonawsSsmAmazonssmState, ManagedNodeRecord, RESOURCE_TYPE_EC2_INSTANCE,
};

use crate::parameter_store::{
    call, call_in_region, error_code, error_message, router, router_with_engine, REGION,
};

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

/// A clause quoting the value it refused.
fn quoted_clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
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

/// The expression the service publishes for `ExecutionPreviewId`
/// (`smithy_query(query="shape", shape="ExecutionPreviewId")` declares it inside the
/// whole-value pair, which the published expression is without).
const EXECUTION_PREVIEW_ID_EXPRESSION: &str =
    "[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}";

/// The expression the service publishes for `ParameterStringFilterKey`
/// (`smithy_query(query="shape", shape="ParameterStringFilterKey")` declares this alternation
/// inside a group inside the whole-value pair, and the published expression is the bare
/// alternation).
const PARAMETER_FILTER_KEY_EXPRESSION: &str = "tag:.+|Name|Type|KeyId|Path|Label|Tier|DataType";

/// The expression the service publishes for the value of a MANAGED-NODE filter
/// (`smithy_query(query="shape", shape="InstancePropertyFilterValue")`, which this service
/// publishes as the model declares it — the pair included).
const NODE_FILTER_VALUE_EXPRESSION: &str = "^.{1,100000}$";

/// The expression `DocumentVersionNumber` publishes
/// (`smithy_query(query="shape", shape="DocumentVersionNumber")` declares
/// `^(^[1-9][0-9]*$)$`, whose published form is the group it wrapped).
const DOCUMENT_VERSION_NUMBER_EXPRESSION: &str = "(^[1-9][0-9]*$)";

/// The expression `DocumentName` publishes
/// (`smithy_query(query="shape", shape="DocumentName")`), which this service publishes as the
/// model declares it — the whole-value pair included.
const DOCUMENT_NAME_EXPRESSION: &str = r"^[a-zA-Z0-9_\-.]{3,128}$";

/// A well-formed preview id, so a row can break ONE constraint of it by changing one thing.
const A_PREVIEW_ID: &str = "9680fbcd-46f2-408e-96cb-954df505f611";

/// A document name inside `DocumentName`'s own expression, so a row about the VERSION breaks
/// nothing else.
const A_DOCUMENT_NAME: &str = "Probe-Document";

/// A value of `length` characters, for the rows that sit on a length bound.
fn value_of_length(length: usize) -> String {
    "7".repeat(length)
}

// =============================================================================
// 1. Whether a clause quotes the value belongs to the operation
// =============================================================================

/// RULE 1: the four operations this change records withhold the value state none for every
/// member and every constraint class — an expression, both length bounds, an absent member —
/// and the clause is otherwise exactly the one every other refusal of this service states.
#[tokio::test]
async fn the_operations_recorded_withholding_a_value_state_none() {
    let router = router();

    // (case, operation, body, the clauses the refusal states, in order)
    let cases: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "a preview id one character past its fixed length",
            "GetExecutionPreview",
            json!({ "ExecutionPreviewId": format!("{A_PREVIEW_ID}a") }),
            vec![
                valueless_clause(
                    "executionPreviewId",
                    &pattern_requirement(EXECUTION_PREVIEW_ID_EXPRESSION),
                ),
                valueless_clause("executionPreviewId", &max_length_requirement(36)),
            ],
        ),
        (
            "a preview id of the fixed length that is not hexadecimal",
            "GetExecutionPreview",
            json!({ "ExecutionPreviewId": "zzzzzzzz-46f2-408e-96cb-954df505f611" }),
            vec![valueless_clause(
                "executionPreviewId",
                &pattern_requirement(EXECUTION_PREVIEW_ID_EXPRESSION),
            )],
        ),
        (
            "a preview id one character short of it",
            "GetExecutionPreview",
            json!({ "ExecutionPreviewId": &A_PREVIEW_ID[..A_PREVIEW_ID.len() - 1] }),
            vec![
                valueless_clause(
                    "executionPreviewId",
                    &pattern_requirement(EXECUTION_PREVIEW_ID_EXPRESSION),
                ),
                valueless_clause("executionPreviewId", &min_length_requirement(36)),
            ],
        ),
        (
            "the preview id absent altogether",
            "GetExecutionPreview",
            json!({}),
            vec![valueless_clause(
                "executionPreviewId",
                "Member must not be null",
            )],
        ),
        (
            "a session id one character past its ceiling",
            "ResumeSession",
            json!({ "SessionId": value_of_length(97) }),
            vec![valueless_clause("sessionId", &max_length_requirement(96))],
        ),
        (
            "the session id absent altogether",
            "ResumeSession",
            json!({}),
            vec![valueless_clause("sessionId", "Member must not be null")],
        ),
        (
            "a document version with a leading zero",
            "UpdateDocumentDefaultVersion",
            json!({ "Name": A_DOCUMENT_NAME, "DocumentVersion": "01" }),
            vec![valueless_clause(
                "documentVersion",
                &pattern_requirement(DOCUMENT_VERSION_NUMBER_EXPRESSION),
            )],
        ),
        (
            "a document version that is not a number at all",
            "UpdateDocumentDefaultVersion",
            json!({ "Name": A_DOCUMENT_NAME, "DocumentVersion": "$LATEST" }),
            vec![valueless_clause(
                "documentVersion",
                &pattern_requirement(DOCUMENT_VERSION_NUMBER_EXPRESSION),
            )],
        ),
        (
            "the document name of the same promote, too short",
            "UpdateDocumentDefaultVersion",
            json!({ "Name": "ab", "DocumentVersion": "2" }),
            vec![valueless_clause(
                "name",
                &pattern_requirement(DOCUMENT_NAME_EXPRESSION),
            )],
        ),
        (
            "the document version absent altogether",
            "UpdateDocumentDefaultVersion",
            json!({ "Name": A_DOCUMENT_NAME }),
            vec![valueless_clause(
                "documentVersion",
                "Member must not be null",
            )],
        ),
        (
            "a tag key outside the characters a key is spelled with",
            "RemoveTagsFromResource",
            json!({
                "ResourceType": "Document",
                "ResourceId": A_DOCUMENT_NAME,
                "TagKeys": ["cost#center"],
            }),
            vec![valueless_clause("tagKeys", &tag_key_set_requirement())],
        ),
        (
            "one key of several outside them, the others inside",
            "RemoveTagsFromResource",
            json!({
                "ResourceType": "Document",
                "ResourceId": A_DOCUMENT_NAME,
                "TagKeys": ["équipe", "cost#center"],
            }),
            vec![valueless_clause("tagKeys", &tag_key_set_requirement())],
        ),
        (
            "a tag key past the length a key may have",
            "RemoveTagsFromResource",
            json!({
                "ResourceType": "Document",
                "ResourceId": A_DOCUMENT_NAME,
                "TagKeys": [value_of_length(129)],
            }),
            vec![valueless_clause("tagKeys", &tag_key_set_requirement())],
        ),
    ];

    for (case, operation, body, clauses) in cases {
        let (status, response) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the request is refused, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected the boundary refusal, got {response}"
        );
        let expected = envelope(&clauses);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 1 where this suite does not pin the whole message: an EMPTY session id is refused
/// with clauses that state no value, which is the rule under test.
///
/// The message is asserted by that rule rather than clause for clause: AWS states a second
/// requirement about that member for an empty id, and the recorded text of it is withheld
/// (the replay truncates the message mid-sentence), so this row asserts the valueless
/// rendering of the clause that IS known and that no clause of the operation quotes a value —
/// rather than certifying a message this emulator does not yet state in full.
#[tokio::test]
async fn an_empty_session_id_is_refused_with_no_value_in_any_clause() {
    let router = router();
    let (status, response) = call(&router, "ResumeSession", &json!({ "SessionId": "" })).await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ValidationException"),
        "case \"an empty session id\": expected 400 ValidationException, got {status} {response}"
    );
    let stated = error_message(&response);
    let floor = valueless_clause("sessionId", &min_length_requirement(1));
    assert!(
        stated.contains(&floor),
        "case \"an empty session id\": expected a clause {floor:?}, got {stated:?}"
    );
    assert!(
        !stated.contains("Value '"),
        "case \"an empty session id\": no clause of this operation quotes a value, got \
         {stated:?}"
    );
}

/// The set a clause nests at the `TagKeys` member for a constraint one of its keys broke: the
/// tag key shape's whole declared set (`smithy_query(query="shape", shape="TagKey")`:
/// `length 1..128` with that expression, which this service publishes as the model declares
/// it).
fn tag_key_set_requirement() -> String {
    format!(
        "Member must satisfy constraint: [{}, {}, {}]",
        max_length_requirement(128),
        min_length_requirement(1),
        pattern_requirement(r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$")
    )
}

/// RULE 1 over the constraint class whose clause names a value SET: the refusal states the
/// member and the whole set and nothing the caller sent, however the submitted value missed
/// the set — and every value it lists is a value the type admits.
#[tokio::test]
async fn a_value_outside_an_enumerated_type_is_stated_without_it() {
    let router = router();

    // The spellings a value outside the type takes; the clause belongs to the type, so
    // nothing about the request moves it.
    let spellings = [
        ("a name no resource type spells", "NotAResourceType"),
        ("an admitted value miscased", "document"),
        ("an admitted value with a suffix", "DocumentVersion"),
        ("the empty string", ""),
    ];
    for (case, value) in spellings {
        let (status, response) = call(
            &router,
            "RemoveTagsFromResource",
            &json!({
                "ResourceType": value,
                "ResourceId": A_DOCUMENT_NAME,
                "TagKeys": ["owner"],
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let stated = error_message(&response);
        assert!(
            stated.starts_with(
                "1 validation error detected: Value at 'resourceType' failed to satisfy \
                 constraint: Member must satisfy enum value set: ["
            ),
            "case {case:?}: expected a valueless clause listing the set, got {stated:?}"
        );
        assert!(
            !stated.contains("Value '"),
            "case {case:?}: no clause of this operation quotes a value, got {stated:?}"
        );
    }
}

// =============================================================================
// 2 and 3. Which constraints a member states, in which order, and with which expression
// =============================================================================

/// RULES 2 and 3: a member whose stated set is its own states the expression it publishes
/// first and its length bounds after it, one clause per constraint the submitted value broke —
/// over values on either side of each bound, and over both operations that carry the same
/// filter key.
#[tokio::test]
async fn a_members_clauses_state_its_expression_before_its_length_bounds() {
    let router = router();

    // (case, operation, body, the clauses the refusal states, in order)
    let cases: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "an empty parameter filter key, read by path",
            "GetParametersByPath",
            json!({ "Path": "/probe", "ParameterFilters": [{ "Key": "", "Values": ["x"] }] }),
            vec![
                quoted_clause(
                    "",
                    "parameterFilters.1.member.key",
                    &pattern_requirement(PARAMETER_FILTER_KEY_EXPRESSION),
                ),
                quoted_clause(
                    "",
                    "parameterFilters.1.member.key",
                    &min_length_requirement(1),
                ),
            ],
        ),
        (
            "the same key on the metadata listing that carries the same filter",
            "DescribeParameters",
            json!({ "ParameterFilters": [{ "Key": "", "Values": ["x"] }] }),
            vec![
                quoted_clause(
                    "",
                    "parameterFilters.1.member.key",
                    &pattern_requirement(PARAMETER_FILTER_KEY_EXPRESSION),
                ),
                quoted_clause(
                    "",
                    "parameterFilters.1.member.key",
                    &min_length_requirement(1),
                ),
            ],
        ),
        (
            "a key naming no filterable property, inside the length",
            "GetParametersByPath",
            json!({
                "Path": "/probe",
                "ParameterFilters": [{ "Key": "NotAFilterKey", "Values": ["x"] }],
            }),
            vec![quoted_clause(
                "NotAFilterKey",
                "parameterFilters.1.member.key",
                &pattern_requirement(PARAMETER_FILTER_KEY_EXPRESSION),
            )],
        ),
        (
            "a key past the ceiling that names no property either",
            "GetParametersByPath",
            json!({
                "Path": "/probe",
                "ParameterFilters": [{ "Key": value_of_length(133), "Values": ["x"] }],
            }),
            vec![
                quoted_clause(
                    &value_of_length(133),
                    "parameterFilters.1.member.key",
                    &pattern_requirement(PARAMETER_FILTER_KEY_EXPRESSION),
                ),
                quoted_clause(
                    &value_of_length(133),
                    "parameterFilters.1.member.key",
                    &max_length_requirement(132),
                ),
            ],
        ),
        (
            "a tag key past the ceiling, which the expression still admits",
            "GetParametersByPath",
            json!({
                "Path": "/probe",
                "ParameterFilters": [{
                    "Key": format!("tag:{}", value_of_length(129)),
                    "Values": ["x"],
                }],
            }),
            vec![quoted_clause(
                &format!("tag:{}", value_of_length(129)),
                "parameterFilters.1.member.key",
                &max_length_requirement(132),
            )],
        ),
        (
            "the same key in the second filter of the list",
            "GetParametersByPath",
            json!({
                "Path": "/probe",
                "ParameterFilters": [
                    { "Key": "Type", "Values": ["String"] },
                    { "Key": "NotAFilterKey", "Values": ["x"] },
                ],
            }),
            vec![quoted_clause(
                "NotAFilterKey",
                "parameterFilters.2.member.key",
                &pattern_requirement(PARAMETER_FILTER_KEY_EXPRESSION),
            )],
        ),
    ];

    for (case, operation, body, clauses) in cases {
        let (status, response) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the request is refused, got {status} {response}"
        );
        let expected = envelope(&clauses);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

// =============================================================================
// 4. A constraint one element broke, stated at the member that holds the elements
// =============================================================================

/// The set a clause nests at a managed-node filter's values member: the element shape's whole
/// set, in the order the nested list states it.
fn node_filter_value_set_requirement() -> String {
    format!(
        "Member must satisfy constraint: [{}, {}, {}]",
        max_length_requirement(100_000),
        min_length_requirement(1),
        pattern_requirement(NODE_FILTER_VALUE_EXPRESSION)
    )
}

/// RULE 4: a filter value outside the set a managed-node filter's values have to satisfy is
/// ONE clause, stated at the values member that holds it with the element shape's whole set
/// nested inside it — for both describes, for both filter members of each, and whatever
/// position in the list the filter sat at.
#[tokio::test]
async fn a_node_filter_value_is_stated_at_the_member_that_holds_it() {
    let router = router();
    let requirement = node_filter_value_set_requirement();

    // (case, operation, body, the member the clause is stated at)
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        (
            "the legacy node filter list",
            "DescribeInstanceInformation",
            json!({ "InstanceInformationFilterList": [{ "key": "PingStatus", "valueSet": [""] }] }),
            "instanceInformationFilterList.1.member.valueSet",
        ),
        (
            "the same list, in its second filter",
            "DescribeInstanceInformation",
            json!({
                "InstanceInformationFilterList": [
                    { "key": "PingStatus", "valueSet": ["Online"] },
                    { "key": "PlatformTypes", "valueSet": [""] },
                ],
            }),
            "instanceInformationFilterList.2.member.valueSet",
        ),
        (
            "the string filter list of the same read, which holds the same element shape",
            "DescribeInstanceInformation",
            json!({ "Filters": [{ "Key": "PingStatus", "Values": [""] }] }),
            "filters.1.member.values",
        ),
        (
            "the same list, in a later element of the values",
            "DescribeInstanceInformation",
            json!({ "Filters": [{ "Key": "PingStatus", "Values": ["Online", ""] }] }),
            "filters.1.member.values",
        ),
        (
            "the property describe's own filter list",
            "DescribeInstanceProperties",
            json!({ "InstancePropertyFilterList": [{ "key": "PingStatus", "valueSet": [""] }] }),
            "instancePropertyFilterList.1.member.valueSet",
        ),
        (
            "the property describe's filters with an operator",
            "DescribeInstanceProperties",
            json!({
                "FiltersWithOperator": [
                    { "Key": "PingStatus", "Values": [""], "Operator": "Equal" },
                ],
            }),
            "filtersWithOperator.1.member.values",
        ),
        (
            "the same filters, in the third element of the list",
            "DescribeInstanceProperties",
            json!({
                "FiltersWithOperator": [
                    { "Key": "PingStatus", "Values": ["Online"], "Operator": "Equal" },
                    { "Key": "PlatformTypes", "Values": ["Linux"], "Operator": "Equal" },
                    { "Key": "IamRole", "Values": [""], "Operator": "Equal" },
                ],
            }),
            "filtersWithOperator.3.member.values",
        ),
    ];

    for (case, operation, body, member) in cases {
        let (status, response) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the request is refused, got {status} {response}"
        );
        let expected = envelope(&[valueless_clause(member, &requirement)]);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 4, the other side of the bound: a filter value AT the ceiling the set states is
/// inside it, so the request is served rather than refused — the clause above is about the
/// bound and not about the member.
#[tokio::test]
async fn a_node_filter_value_at_the_ceiling_is_served() {
    let router = router();
    let at_the_ceiling = value_of_length(100_000);

    // (case, operation, body, the member of the answer a served read carries)
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        (
            "the legacy node filter list",
            "DescribeInstanceInformation",
            json!({
                "InstanceInformationFilterList": [
                    { "key": "IamRole", "valueSet": [at_the_ceiling.clone()] },
                ],
            }),
            "InstanceInformationList",
        ),
        (
            "the property describe's own filter list",
            "DescribeInstanceProperties",
            json!({
                "InstancePropertyFilterList": [
                    { "key": "IamRole", "valueSet": [at_the_ceiling.clone()] },
                ],
            }),
            "InstanceProperties",
        ),
    ];

    for (case, operation, body, reported) in cases {
        let (status, response) = call(&router, operation, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a value inside the set is served, got {status} {response}"
        );
        assert_eq!(
            response[reported].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: no node holds that value, got {response}"
        );
    }
}

// =============================================================================
// 5. The data type name a node summary counts
// =============================================================================

/// The name of the resource data sync the integrated experience puts in an account: "the name
/// of the supported resource data sync is AWS-QuickSetup-ManagedNode"
/// (`smithy_query(query="doc", shape="ListNodesSummaryRequest", member="SyncName")`).
const MANAGED_NODE_SYNC: &str = "AWS-QuickSetup-ManagedNode";

/// When each seeded node last reported, as its record holds it.
const CAPTURED_AT_SECS: u64 = 1_700_000_000;

/// One aggregator counting `type_name` grouped by `attribute`.
fn aggregator(type_name: &str, attribute: &str) -> Value {
    json!({
        "AggregatorType": "Count",
        "TypeName": type_name,
        "AttributeName": attribute,
    })
}

/// Turn the integrated experience on at [`REGION`]'s endpoint through this service's own
/// `CreateResourceDataSync`.
async fn enable_experience(router: &MultiServiceRouter) {
    let (status, body) = call_in_region(
        router,
        REGION,
        "CreateResourceDataSync",
        &json!({
            "SyncName": MANAGED_NODE_SYNC,
            "SyncType": "SyncFromSource",
            "SyncSource": {
                "SourceType": "SingleAccountMultiRegions",
                "SourceRegions": [REGION],
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "creating the managed node sync must succeed, got {status} with {body}"
    );
}

/// Two managed nodes in [`REGION`], so an aggregation of the NODE data type has a group to
/// report and one of a data type nothing holds has none.
fn seed_nodes(engine: &Arc<engine::InMemoryEngine>) {
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(CAPTURED_AT_SECS);
    for id in ["i-0abc1234", "i-0def5678"] {
        let mut node = ManagedNodeRecord::registering(id, RESOURCE_TYPE_EC2_INSTANCE, at);
        node.properties.platform_type = Some("Linux".to_string());
        assert!(
            engine
                .state::<ComAmazonawsSsmAmazonssmState>()
                .lock()
                .insert_managed_node(REGION, node),
            "a seeded node must carry the node id it is stored under"
        );
    }
}

/// RULE 5: the data type name a summary counts is the set the service admits — the node type
/// and the extension type — so a value outside it is refused listing both, quoting the value
/// as every operation but the withholding ones does.
#[tokio::test]
async fn a_data_type_name_outside_the_admitted_set_lists_both_admitted_values() {
    let (router, engine) = router_with_engine();
    seed_nodes(&engine);
    enable_experience(&router).await;

    for (case, value) in [
        ("a name no node data type spells", "Node"),
        ("the node type miscased", "instance"),
        ("the extension type with a suffix", "Extensions"),
        ("the empty string", ""),
    ] {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "ListNodesSummary",
            &json!({ "Aggregators": [aggregator(value, "Region")] }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let expected = envelope(&[quoted_clause(
            value,
            "aggregators.1.member.typeName",
            "Member must satisfy enum value set: [Instance, Extension]",
        )]);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 5 on the wire: both admitted data type names are served, and a count is of the data
/// the type names — the nodes this store holds for the node type, and nothing at all for the
/// extensions no shape of this model carries, at the outermost position and nested alike.
#[tokio::test]
async fn an_admitted_data_type_name_counts_the_data_it_names() {
    let (router, engine) = router_with_engine();
    seed_nodes(&engine);
    enable_experience(&router).await;

    // (case, the aggregators the request names, the rows the summary reports)
    let cases: Vec<(&str, Value, Vec<Value>)> = vec![
        (
            "counting the node data type",
            json!([aggregator("Instance", "PlatformType")]),
            vec![json!({ "PlatformType": "Linux", "Count": "2" })],
        ),
        (
            "counting the extension data type nothing here holds",
            json!([aggregator("Extension", "PlatformType")]),
            Vec::new(),
        ),
        (
            "counting the extension data type by an extension attribute",
            json!([aggregator("Extension", "ExtensionStatus")]),
            Vec::new(),
        ),
        (
            "refining a node count by an extension count",
            json!([{
                "AggregatorType": "Count",
                "TypeName": "Instance",
                "AttributeName": "PlatformType",
                "Aggregators": [aggregator("Extension", "Region")],
            }]),
            Vec::new(),
        ),
        (
            "refining a node count by another node count",
            json!([{
                "AggregatorType": "Count",
                "TypeName": "Instance",
                "AttributeName": "PlatformType",
                "Aggregators": [aggregator("Instance", "Region")],
            }]),
            vec![json!({ "PlatformType": "Linux", "Region": REGION, "Count": "2" })],
        ),
    ];

    for (case, aggregators, rows) in cases {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "ListNodesSummary",
            &json!({ "Aggregators": aggregators }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an admitted data type name is served, got {status} {response}"
        );
        assert_eq!(
            response["Summary"],
            json!(rows),
            "case {case:?}: expected {rows:?}, got {response}"
        );
    }
}
