// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for how `DescribeApplicationStatusCheckAssociations` refuses a `Filters`
//! entry naming a filter it does not document, driven over the wire the service actually
//! speaks: `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: an unrecognised filter NAME is a fault of the NAME, which EC2 answers
//! with its own `InvalidFilter` class and the sentence `Invalid filter name: '<name>'`, the
//! name taken from the request — not with the `InvalidParameterValue` class it keeps for a
//! filter's VALUE or for a scalar parameter it cannot use. The name is read before this
//! operation reads any filter value or the page position, so a request whose filter name is
//! unknown is told about the name rather than about the rest of the request.
//!
//! Each row is a distinct input along what the rule generalises over — the WAY a name is not
//! the one documented name (a name of no resemblance, the documented name in another case,
//! the documented name with trailing space, a tag filter, a name that is no name at all), how
//! many filters the request carries and where in that list the unknown one sits, and what else
//! the request carries beside it — so no row is the specification. The one DOCUMENTED name is
//! read from the member's own doc:
//!
//! ```text
//! smithy_query(query="doc",shape="DescribeApplicationStatusCheckAssociationsRequest",member="Filters",model_path="services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json")
//! ```

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{self, error_code, error_message};
use super::wire::{child_text, document, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The ec2Query action under test.
const ACTION: &str = "DescribeApplicationStatusCheckAssociations";

/// The one filter name this operation documents: "association-type – The type of association.
/// Valid values: tag and instance-id"
/// (`DescribeApplicationStatusCheckAssociationsRequest$Filters`, read with the query in this
/// module's docs).
const DOCUMENTED_FILTER: &str = "association-type";

/// The `AssociationTypeEnum` member a tag association is reported under, which is a value the
/// documented filter selects on.
const ASSOCIATION_TYPE_TAG: &str = "tag";

/// The error code EC2 answers a `Filters` entry whose NAME it does not recognise.
const INVALID_FILTER: &str = "InvalidFilter";

/// One `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// The sentence EC2 answers an unrecognised filter name with, for the name the request sent.
fn unknown_filter_sentence(name: &str) -> String {
    format!("Invalid filter name: '{name}'")
}

/// One `CreateApplicationStatusCheck` call, as the id of the check it created — so every
/// refusal below is a verdict about the request rather than about an empty account.
async fn create_check(router: &MultiServiceRouter) -> String {
    let params = vec![p("Protocol", "http"), p("Port", "80")];
    let (status, body) =
        ec2_query::call(router, REGION, "CreateApplicationStatusCheck", &params).await;
    assert_eq!(
        status, 200,
        "CreateApplicationStatusCheck must succeed, got {status}: {body}"
    );
    ec2_query::element(&body, "applicationStatusCheckId")
        .unwrap_or_else(|| panic!("the create must report the id it minted: {body}"))
}

/// Associate the tag pairs `pairs` with `check_id`, so the account holds an association the
/// documented filter can select.
async fn associate_tags(router: &MultiServiceRouter, check_id: &str, pairs: &[(&str, &str)]) {
    let mut params = vec![p("ApplicationStatusCheckId", check_id.to_string())];
    for (nth, (key, value)) in pairs.iter().enumerate() {
        let position = nth + 1;
        params.push(p(&format!("TargetTagAssociation.{position}.Key"), *key));
        params.push(p(&format!("TargetTagAssociation.{position}.Value"), *value));
    }
    let (status, body) =
        ec2_query::call(router, REGION, "AssociateApplicationStatusCheck", &params).await;
    assert_eq!(
        status, 200,
        "AssociateApplicationStatusCheck must succeed, got {status}: {body}"
    );
}

/// The form fields of a `Filters` list of `(name, values)` entries.
fn filters(entries: &[(&str, &[&str])]) -> Vec<(String, String)> {
    ec2_query::filters(entries)
}

/// Rule: an unrecognised filter NAME is refused with EC2's `InvalidFilter` class and the
/// sentence naming the name the request sent.
#[tokio::test]
async fn an_unknown_filter_name_is_refused_as_a_filter_name() {
    let (router, _engine) = ec2_query::emulator();
    let check_id = create_check(&router).await;
    associate_tags(&router, &check_id, &[("Env", "prod")]).await;

    // The rows differ in the WAY the name is not the documented one, and in what else the
    // request carries: "filter names are case-sensitive", a name with trailing whitespace is
    // its own name, a tag filter is a name this operation does not document even though other
    // EC2 describes do, and a filter entry may name nothing at all.
    let names = [
        "sim2real-not-a-real-filter",
        "Association-Type",
        "association-type ",
        "associationtype",
        "tag:Env",
        "tag-key",
        "",
    ];
    for name in names {
        let (status, body) = ec2_query::call(&router, REGION, ACTION, &filters(&[(name, &["x"])]))
            .await;
        assert_eq!(
            status, 400,
            "case {name:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_FILTER,
            "case {name:?}: expected {INVALID_FILTER}, got {code:?} in {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            unknown_filter_sentence(name),
            "case {name:?}: expected the refusal to name the name the request sent, got \
             {message:?}"
        );
    }
}

/// Rule: the name is read before anything else about the request's filters and its page
/// position, so an unknown name is answered whatever else the request carries — and wherever
/// in the `Filters` list it sits.
#[tokio::test]
async fn the_filter_name_is_read_before_the_rest_of_the_request() {
    let (router, _engine) = ec2_query::emulator();
    let check_id = create_check(&router).await;
    associate_tags(&router, &check_id, &[("Env", "prod")]).await;
    let unknown = "sim2real-not-a-real-filter";

    // `(case, the fields the call carries beside the action)`. Each row carries something
    // else the operation reads — a documented filter before or after the unknown one, a check
    // id, a page size, a page token this service never minted — so the answer is about the
    // name rather than about whichever member happens to be read first.
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "the unknown name after a documented one",
            filters(&[
                (DOCUMENTED_FILTER, &[ASSOCIATION_TYPE_TAG]),
                (unknown, &["x"]),
            ]),
        ),
        (
            "the unknown name before a documented one",
            filters(&[
                (unknown, &["x"]),
                (DOCUMENTED_FILTER, &[ASSOCIATION_TYPE_TAG]),
            ]),
        ),
        ("the unknown name carrying no value at all", {
            vec![p("Filter.1.Name", unknown)]
        }),
        ("the unknown name beside the check the account holds", {
            let mut params = vec![p("ApplicationStatusCheckId.1", check_id.clone())];
            params.extend(filters(&[(unknown, &["x"])]));
            params
        }),
        ("the unknown name beside a page size", {
            let mut params = filters(&[(unknown, &["x"])]);
            params.push(p("MaxResults", "5"));
            params
        }),
        ("the unknown name beside a token this service never minted", {
            let mut params = filters(&[(unknown, &["x"])]);
            params.push(p("NextToken", "sim2real-not-a-token"));
            params
        }),
    ];

    for (case, params) in rows {
        let (status, body) = ec2_query::call(&router, REGION, ACTION, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_FILTER,
            "case {case:?}: expected {INVALID_FILTER}, got {code:?} in {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            unknown_filter_sentence(unknown),
            "case {case:?}: expected the refusal to name the unknown filter, got {message:?}"
        );
    }
}

/// Rule: the name class is not the value class — the DOCUMENTED filter is served, and a value
/// fault of that filter keeps `InvalidParameterValue`, so a client can tell "this API has no
/// such filter" from "this filter's value is wrong".
#[tokio::test]
async fn the_documented_filter_is_served_and_a_value_fault_keeps_its_own_class() {
    let (router, _engine) = ec2_query::emulator();
    let check_id = create_check(&router).await;
    associate_tags(&router, &check_id, &[("Env", "prod"), ("Tier", "web")]).await;

    // The documented name is served, whatever it selects: the tag associations for the value
    // the account holds, and nothing for a value no association carries.
    for (case, value, expected_rows) in [
        ("the value the associations carry", ASSOCIATION_TYPE_TAG, 2),
        ("a value no association carries", "instance-id", 0),
    ] {
        let (status, body) = ec2_query::call(
            &router,
            REGION,
            ACTION,
            &filters(&[(DOCUMENTED_FILTER, &[value])]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the documented filter must be served, got {status} with body {body}"
        );
        let parsed = document(case, &body);
        let reported: Vec<String> = set_items(parsed.root_element(), "associationSet")
            .into_iter()
            .filter_map(|item| child_text(item, "associationType"))
            .collect();
        assert_eq!(
            reported.len(),
            expected_rows,
            "case {case:?}: expected {expected_rows} association(s), got {reported:?} in {body}"
        );
    }

    // A fault in what the request carries BESIDE a filter name keeps the class EC2 words that
    // fault with: a page token this service never minted is a token fault, and a page size
    // outside the modelled range is a parameter fault — neither is `InvalidFilter`.
    for (case, params, code_wanted) in [
        (
            "a token this service never minted",
            vec![p("NextToken", "sim2real-not-a-token")],
            Some("InvalidPaginationToken"),
        ),
        (
            "a page size below the modelled minimum",
            vec![p("MaxResults", "4")],
            None,
        ),
    ] {
        let (status, body) = ec2_query::call(&router, REGION, ACTION, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_ne!(
            code, INVALID_FILTER,
            "case {case:?}: a fault that is not about a filter name must not carry \
             {INVALID_FILTER}, got {body}"
        );
        if let Some(code_wanted) = code_wanted {
            assert_eq!(
                code, code_wanted,
                "case {case:?}: expected {code_wanted}, got {code:?} in {body}"
            );
        }
    }
}
