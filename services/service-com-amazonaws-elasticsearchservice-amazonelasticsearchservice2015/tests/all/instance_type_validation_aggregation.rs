// SPDX-License-Identifier: CC0-1.0

//! How this surface AGGREGATES a validation refusal, driven as real restJson1 requests
//! through the router.
//!
//! The rule under test: an aggregated refusal states one clause per member whose value
//! actually violates a constraint the model declares for it, and the count it opens with is
//! the number of those members — so a member carrying a value the model ADMITS contributes
//! no clause and is not counted, whichever operation carried it and wherever it was bound.
//!
//! The instance-type members are what these rows exercise, because an admitted value there
//! is what a stale accepted-value set turns into a spurious clause: a request whose only
//! fault is its engine version or its domain name must be told about that one member, not
//! about the cluster it also described. The rows vary the operation, the member that fails
//! (a URI label, a top-level body member), the binding of the admitted instance type (a URI
//! label, a nested cluster member, a nested warm member) and the NUMBER of members that
//! really fail, so the count is pinned as a count and not as a constant.
//!
//! Every quoted expression is the model's own, read with
//!
//! ```text
//! smithy_query(query="shape",shape="ElasticsearchVersionString,DomainName",model_path="services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json")
//! ```

use serde_json::{json, Value};

use crate::harness::{call_in, router, Answer};

/// The Region every call is signed for.
const REGION: &str = "us-east-1";

/// The `@pattern` of `ElasticsearchVersionString`, which this API publishes as the model
/// declares it: its three branches are each anchored, so the text is already a whole-value
/// expression.
const VERSION_PATTERN: &str =
    r"^[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\.[0-9]{1,2}$|^OS_[0-9]{1,2}\.[0-9]{1,2}$";

/// The `@pattern` of `DomainName` as this API publishes it: the expression the model wrapped
/// in the whole-value pair, without that pair.
const DOMAIN_NAME_PATTERN: &str = r"[a-z][a-z0-9\-]+";

/// One clause of an aggregated refusal: the member, the value it carried and the expression
/// it had to satisfy.
fn pattern_clause(value: &str, member_path: &str, expression: &str) -> String {
    format!(
        "Value '{value}' at '{member_path}' failed to satisfy constraint: Member must satisfy \
         regular expression pattern: {expression}"
    )
}

/// The whole refusal for exactly ONE failing member.
fn one_clause(value: &str, member_path: &str, expression: &str) -> String {
    format!(
        "1 validation error detected: {}",
        pattern_clause(value, member_path, expression)
    )
}

/// The refusal message of an answer, with the case named on failure.
fn refusal(answer: &Answer, case: &str) -> String {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: an invalid request must be refused with 400, got {} {}",
        answer.status, answer.body
    );
    assert!(
        answer.error_type.contains("ValidationException"),
        "case {case:?}: the error must be ValidationException, got {:?} / {}",
        answer.error_type,
        answer.body
    );
    answer.text(case, "/message")
}

/// RULE: a request whose only fault is one member is told about that member alone — the
/// instance types it also names are values the model admits, so they add no clause and the
/// count stays one.
#[tokio::test]
async fn one_failing_member_beside_admitted_instance_types_reports_one_clause() {
    let router = router();

    // (case, method, path, body, the whole message the refusal has to state)
    let rows: Vec<(&str, &str, String, Option<Value>, String)> = vec![
        (
            "the limits read's version label beside a burstable instance type",
            "GET",
            "/2015-01-01/es/instanceTypeLimits/99.99/t3.small.elasticsearch".to_string(),
            None,
            one_clause("99.99", "elasticsearchVersion", VERSION_PATTERN),
        ),
        (
            "the same label beside the Graviton burstable family",
            "GET",
            "/2015-01-01/es/instanceTypeLimits/7.100/t4g.medium.elasticsearch".to_string(),
            None,
            one_clause("7.100", "elasticsearchVersion", VERSION_PATTERN),
        ),
        (
            "the create's domain name beside a nested burstable instance type",
            "POST",
            "/2015-01-01/es/domain".to_string(),
            Some(json!({
                "DomainName": "Bad_Name!",
                "ElasticsearchVersion": "7.10",
                "ElasticsearchClusterConfig": {
                    "InstanceType": "t3.small.elasticsearch",
                    "InstanceCount": 1
                }
            })),
            one_clause("Bad_Name!", "domainName", DOMAIN_NAME_PATTERN),
        ),
        (
            "the create's domain name beside a nested master and warm type",
            "POST",
            "/2015-01-01/es/domain".to_string(),
            Some(json!({
                "DomainName": "UPPER-case-name",
                "ElasticsearchVersion": "7.10",
                "ElasticsearchClusterConfig": {
                    "InstanceType": "t3.medium.elasticsearch",
                    "InstanceCount": 2,
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": "r6g.large.elasticsearch",
                    "DedicatedMasterCount": 3,
                    "WarmEnabled": true,
                    "WarmType": "ultrawarm1.xlarge.elasticsearch",
                    "WarmCount": 2
                }
            })),
            one_clause("UPPER-case-name", "domainName", DOMAIN_NAME_PATTERN),
        ),
        (
            "an update's domain name label beside a nested instance type",
            "POST",
            "/2015-01-01/es/domain/Bad_Name/config".to_string(),
            Some(json!({
                "ElasticsearchClusterConfig": {
                    "InstanceType": "m6g.large.elasticsearch",
                    "InstanceCount": 1
                }
            })),
            one_clause("Bad_Name", "domainName", DOMAIN_NAME_PATTERN),
        ),
    ];

    for (case, method, path, body, expected) in rows {
        let answer = call_in(&router, REGION, method, &path, body.as_ref()).await;
        let message = refusal(&answer, case);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains("enum value set"),
            "case {case:?}: an admitted instance type states no value set, got {message:?}"
        );
    }
}

/// RULE: the count is the number of members that failed — two members outside their
/// constraints are reported as two clauses, beside instance types that still add none.
#[tokio::test]
async fn two_failing_members_report_two_clauses_and_the_plural_count() {
    let router = router();
    let case = "a create whose domain name and engine version both fail";

    let answer = call_in(
        &router,
        REGION,
        "POST",
        "/2015-01-01/es/domain",
        Some(&json!({
            "DomainName": "Bad_Name!",
            "ElasticsearchVersion": "99.99",
            "ElasticsearchClusterConfig": {
                "InstanceType": "t3.small.elasticsearch",
                "InstanceCount": 1
            }
        })),
    )
    .await;
    let message = refusal(&answer, case);

    assert!(
        message.starts_with("2 validation errors detected: "),
        "case {case:?}: expected the two-failure envelope, got {message:?}"
    );
    for clause in [
        pattern_clause("Bad_Name!", "domainName", DOMAIN_NAME_PATTERN),
        pattern_clause("99.99", "elasticsearchVersion", VERSION_PATTERN),
    ] {
        assert!(
            message.contains(&clause),
            "case {case:?}: expected the clause {clause:?}, got {message:?}"
        );
    }
    assert!(
        !message.contains("enum value set"),
        "case {case:?}: an admitted instance type states no value set, got {message:?}"
    );
}

/// RULE: the other side of the same rule — a value the instance-type set does NOT admit is a
/// member that really failed, so it is reported, and alone when it is the only one.
#[tokio::test]
async fn an_instance_type_outside_the_set_is_the_clause_that_is_reported() {
    let router = router();
    let case = "a create whose only fault is its instance type";

    let answer = call_in(
        &router,
        REGION,
        "POST",
        "/2015-01-01/es/domain",
        Some(&json!({
            "DomainName": "aggregation-probe",
            "ElasticsearchVersion": "7.10",
            "ElasticsearchClusterConfig": {
                "InstanceType": "t9.nonexistent.elasticsearch",
                "InstanceCount": 1
            }
        })),
    )
    .await;
    let message = refusal(&answer, case);

    assert!(
        message.starts_with("1 validation error detected: Value 't9.nonexistent.elasticsearch' at \
                             'elasticsearchClusterConfig.instanceType' failed to satisfy \
                             constraint: Member must satisfy enum value set: ["),
        "case {case:?}: expected one clause about the instance type, got {message:?}"
    );
}
