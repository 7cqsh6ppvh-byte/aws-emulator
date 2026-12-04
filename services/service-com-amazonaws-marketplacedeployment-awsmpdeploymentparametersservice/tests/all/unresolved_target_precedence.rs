// SPDX-License-Identifier: CC0-1.0

//! WHICH segment of a deployment-parameter write's target is blamed when the
//! target does not resolve.
//!
//! The rule under test: a write resolves the resource its URI PATH addresses
//! before the agreement its BODY names, and the refusal names the first of the two
//! that does not resolve — the second is never reached. `catalog` and `productId`
//! are the operation's two `@httpLabel` members
//! (`POST /catalogs/{catalog}/products/{productId}/deployment-parameters`,
//! `smithy_query(query="operation",operation="PutDeploymentParameter")`), so the
//! product the route addresses is the resource resolved first, exactly as every
//! other operation of this service resolves it. The blamed member is therefore
//! `ProductId` whenever this catalog holds no such product — including a request
//! naming neither a held product nor a held agreement — and `AgreementId` only once
//! the product resolves and the agreement the body names is not one this account
//! holds covering it.
//!
//! One order, for every request: nothing about the blamed member follows from
//! what else a request carries (tags, an idempotency token, an expiry), only from
//! what the account holds, which is what the shapes in the table below observe.
//!
//! That half of the rule is what the three cases at the end of this file pin, over
//! the axes a request can differ along while naming the SAME target: every other
//! input member (both optional ones, and the two required non-target ones at each
//! end of their modelled lengths), the FORM of the two identifiers the target names
//! — including an id spelled like an agreement in the product member and the other
//! way round — and the call's place in a run (repeated, and interleaved with writes
//! and refusals for other targets). A request state is answered on one member, the
//! same member every time.
//!
//! The refusal is the modelled `ResourceNotFoundException` (HTTP 404), and its
//! message is one template: the fixed sentence
//! `"<Member>: Request references a resource which does not exist."`, whose only
//! variable part is the PascalCase name of that segment. No value from the
//! request — no id, no ARN — appears in it.
//!
//! The last case pins the order as a property of this service's PATH rather than of
//! one operation: every operation bound under
//! `/catalogs/{catalog}/products/{productId}/…` resolves the product that path
//! addresses before anything its own body or its deeper path segments name.
//!
//! Every case drives the real wire path through the harness the
//! `deployment_parameters` suite owns.

use serde_json::{json, Map, Value};
use service_com_amazonaws_marketplacedeployment_awsmpdeploymentparametersservice::scaffolded::{
    BAD_REQUEST_CODE, BAD_REQUEST_STATUS,
};
use service_com_amazonaws_marketplacedeployment_awsmpdeploymentparametersservice::state::MAX_TAGS_PER_RESOURCE;

use crate::deployment_parameters::{
    data_as_a_service, emulator, error_code, get_configuration, holds_agreement, holds_product,
    holds_target, message, provision, put, recorded_targets, rfc3339, start_job,
    stored_parameters, CATALOG, DELIVERY_OPTION, PARAMETER_NAME_MAX_LEN, SECRET_MAX_LEN,
};

/// The modelled error and status an unresolved target carries.
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The one sentence the refusal states for the segment `member`.
///
/// `pub(crate)` because the sibling `put_deployment_parameter_target` suite states
/// the same sentence for the control call its own cases run against, and one
/// template must not be written twice.
pub(crate) fn not_found_sentence(member: &str) -> String {
    format!("{member}: Request references a resource which does not exist.")
}

/// One row: the target a request names, and the member its refusal must blame
/// (`None` when the whole target resolves and the write is served).
struct Row {
    case: &'static str,
    product_id: String,
    agreement_id: String,
    blamed: Option<&'static str>,
}

/// The agreements the account holds for the table below, as
/// `(agreementId, productIds)`. Written in the forms `ResourceId` admits
/// (`^[A-Za-z0-9_/-]+$`, `length 1..64`), including the one-character minimum and
/// the 64-character maximum, so the rule is exercised over the identifier forms it
/// generalises over and not only over one spelling.
fn held_agreements() -> Vec<(String, Vec<String>)> {
    vec![
        (
            "agmt-held-1".to_string(),
            vec!["prod-held-1".to_string(), "prod/shared/7".to_string()],
        ),
        (
            "agmt_held/2-x".to_string(),
            vec!["prod/shared/7".to_string()],
        ),
        ("a".to_string(), vec!["p".to_string()]),
        ("g".repeat(64), vec!["0".to_string(), "d".repeat(64)]),
    ]
}

/// A catalog OTHER than the one every request below names, holding one agreement
/// of its own: neither that agreement nor the product it covers is held in the
/// catalog the requests name.
const OTHER_CATALOG: &str = "AWSMarketplace-elsewhere";
/// The agreement that other catalog holds, and the product it covers.
const ELSEWHERE_AGREEMENT: &str = "agmt-elsewhere";
const ELSEWHERE_PRODUCT: &str = "prod-elsewhere-only";

/// The table. Each row differs from a resolving target in exactly one way, so what
/// it observes is the precedence rule: which segment fails to resolve, and in which
/// form.
fn table() -> Vec<Row> {
    let long_agreement = "g".repeat(64);
    let long_product = "d".repeat(64);
    vec![
        // This catalog holds no such product, so the product the path addresses is
        // the segment blamed — whatever the agreement the body names is.
        Row {
            case: "neither the agreement nor the product is held",
            product_id: "prod-unknown".to_string(),
            agreement_id: "agmt-unknown".to_string(),
            blamed: Some("ProductId"),
        },
        Row {
            case: "a product nothing covers, under a held agreement",
            product_id: "prod-unknown".to_string(),
            agreement_id: "agmt-held-1".to_string(),
            blamed: Some("ProductId"),
        },
        Row {
            case: "a product differing from a covered one only in case",
            product_id: "PROD-HELD-1".to_string(),
            agreement_id: "agmt-held-1".to_string(),
            blamed: Some("ProductId"),
        },
        Row {
            case: "segments held in another catalog only",
            product_id: ELSEWHERE_PRODUCT.to_string(),
            agreement_id: ELSEWHERE_AGREEMENT.to_string(),
            blamed: Some("ProductId"),
        },
        Row {
            case: "a one-character product nothing covers, under a one-character held agreement",
            product_id: "q".to_string(),
            agreement_id: "a".to_string(),
            blamed: Some("ProductId"),
        },
        Row {
            case: "a 64-character product nothing covers, under a 64-character held agreement",
            product_id: "z".repeat(64),
            agreement_id: long_agreement.clone(),
            blamed: Some("ProductId"),
        },
        // The product resolves: now the agreement the body names is what does not.
        Row {
            case: "a held product, under an agreement nothing holds",
            product_id: "prod-held-1".to_string(),
            agreement_id: "agmt-unknown".to_string(),
            blamed: Some("AgreementId"),
        },
        Row {
            case: "an agreement differing from a held one only in case",
            product_id: "prod-held-1".to_string(),
            agreement_id: "AGMT-HELD-1".to_string(),
            blamed: Some("AgreementId"),
        },
        Row {
            case: "a held agreement that covers another product only",
            product_id: "prod-held-1".to_string(),
            agreement_id: "agmt_held/2-x".to_string(),
            blamed: Some("AgreementId"),
        },
        Row {
            case: "a one-character held product, under a one-character agreement nothing holds",
            product_id: "p".to_string(),
            agreement_id: "b".to_string(),
            blamed: Some("AgreementId"),
        },
        Row {
            case: "a 64-character held product, under a 64-character agreement nothing holds",
            product_id: long_product.clone(),
            agreement_id: "h".repeat(64),
            blamed: Some("AgreementId"),
        },
        Row {
            case: "a held agreement that misses a 64-character held product",
            product_id: long_product.clone(),
            agreement_id: "a".to_string(),
            blamed: Some("AgreementId"),
        },
        Row {
            case: "a product two OTHER held agreements cover, under one that does not",
            product_id: "prod/shared/7".to_string(),
            agreement_id: "a".to_string(),
            blamed: Some("AgreementId"),
        },
        // The controls: every segment resolves, so the write is served.
        Row {
            case: "a held agreement covering the product addressed",
            product_id: "prod-held-1".to_string(),
            agreement_id: "agmt-held-1".to_string(),
            blamed: None,
        },
        Row {
            case: "a shared product under the second agreement that covers it",
            product_id: "prod/shared/7".to_string(),
            agreement_id: "agmt_held/2-x".to_string(),
            blamed: None,
        },
        Row {
            case: "the one-character target",
            product_id: "p".to_string(),
            agreement_id: "a".to_string(),
            blamed: None,
        },
        Row {
            case: "the 64-character target",
            product_id: long_product,
            agreement_id: long_agreement,
            blamed: None,
        },
    ]
}

/// The request shapes each row is tried in. The blamed member follows the store
/// alone, so these differ along everything else a create may carry — no `tags`
/// member, an empty one, one entry, and entries up to the modelled maximum — and
/// every shape of one row must be answered identically.
struct Shape {
    case: &'static str,
    tags: Option<Map<String, Value>>,
}

fn shapes() -> Vec<Shape> {
    /// `count` well-formed tag pairs, in the entry forms the modelled `TagsMap`
    /// admits.
    fn tags(count: usize) -> Map<String, Value> {
        (0..count)
            .map(|index| (format!("key-{index:02}"), json!("v")))
            .collect()
    }
    vec![
        Shape {
            case: "no tags member at all",
            tags: None,
        },
        Shape {
            case: "a tags member carrying no entry",
            tags: Some(Map::new()),
        },
        Shape {
            case: "one tag",
            tags: Some(tags(1)),
        },
        Shape {
            case: "three tags",
            tags: Some(tags(3)),
        },
        Shape {
            // `TagsMap` is `@length max 50`
            // (`smithy_query(query="shape",shape="TagsMap")`), so this is the most
            // a request may carry and still reach the target check at all.
            case: "tags exactly at the modelled maximum",
            tags: Some(tags(MAX_TAGS_PER_RESOURCE)),
        },
    ]
}

/// The body one row is written with in one shape.
fn body(agreement_id: &str, shape: &Shape) -> Value {
    let mut body = json!({
        "agreementId": agreement_id,
        "deploymentParameter": { "name": "DbPassword", "secretString": "s3cr3t-value-1" },
    });
    if let Some(tags) = shape.tags.clone() {
        body.as_object_mut()
            .expect("an object body")
            .insert("tags".to_string(), Value::Object(tags));
    }
    body
}

#[tokio::test]
async fn the_refusal_blames_the_product_the_path_addresses_before_the_agreement_the_body_names() {
    let (router, engine) = emulator();
    for (agreement_id, product_ids) in held_agreements() {
        let products: Vec<&str> = product_ids.iter().map(String::as_str).collect();
        provision(&engine, CATALOG, &agreement_id, &products);
    }
    // Held in a catalog of its own, so neither it nor the product it covers is
    // held in the catalog every request below names.
    provision(
        &engine,
        OTHER_CATALOG,
        ELSEWHERE_AGREEMENT,
        &[ELSEWHERE_PRODUCT],
    );

    let mut served_targets = 0usize;
    for row in table() {
        let case = row.case;
        assert_eq!(
            holds_target(&engine, CATALOG, &row.product_id, &row.agreement_id),
            row.blamed.is_none(),
            "case {case:?}: the row must name a target the account holds exactly when it \
             expects to be served, got holds_target {}",
            holds_target(&engine, CATALOG, &row.product_id, &row.agreement_id)
        );
        // The row's own precondition: a row that expects `ProductId` names a
        // product this catalog does not hold, and every other row names one it
        // does hold.
        assert_eq!(
            holds_product(&engine, CATALOG, &row.product_id),
            row.blamed != Some("ProductId"),
            "case {case:?}: the row must name a product the catalog holds exactly when it \
             expects another segment to be blamed, got holds_product {}",
            holds_product(&engine, CATALOG, &row.product_id)
        );

        if row.blamed.is_none() {
            served_targets += 1;
        }
        for shape in shapes() {
            let case = format!("{case} with {}", shape.case);
            let (status, answer) = put(
                &router,
                CATALOG,
                &row.product_id,
                &body(&row.agreement_id, &shape),
            )
            .await;

            let Some(member) = row.blamed else {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a target the account holds must be written, \
                     got {status} {answer:?}"
                );
                continue;
            };

            assert_eq!(
                status, NOT_FOUND_STATUS,
                "case {case:?}: expected HTTP {NOT_FOUND_STATUS}, got {status} {answer:?}"
            );
            assert_eq!(
                error_code(&answer),
                NOT_FOUND_CODE,
                "case {case:?}: expected {NOT_FOUND_CODE}, got {answer:?}"
            );
            let reported = message(&answer);
            assert_eq!(
                reported,
                not_found_sentence(member),
                "case {case:?}: expected the sentence for {member}, got {reported:?}"
            );
            // The template's only variable part is the member, so nothing the
            // request sent may appear in it. Checked for the identifiers long
            // enough for the check to mean anything: a one-character id is a letter
            // the sentence's own fixed text carries anyway, and the equality above
            // already pins that text.
            let carried: Vec<&str> = [row.product_id.as_str(), row.agreement_id.as_str(), CATALOG]
                .into_iter()
                .filter(|value| value.len() > 2)
                .collect();
            for value in carried {
                assert!(
                    !reported.contains(value),
                    "case {case:?}: the refusal must carry no value from the request, \
                     got {reported:?} carrying {value:?}"
                );
            }
            assert!(
                answer.get("resourceArn").is_none()
                    && answer.get("deploymentParameterId").is_none(),
                "case {case:?}: a refused write must mint nothing, got {answer:?}"
            );
        }
    }

    // Every shape of one resolved target writes the SAME identity, so the store
    // holds one record per served target and the refused rows left nothing.
    let stored = stored_parameters(&engine);
    assert_eq!(
        stored, served_targets,
        "expected one record per resolved target ({served_targets}), got {stored} stored"
    );
}

#[tokio::test]
async fn the_blamed_segment_follows_what_the_account_holds_and_nothing_else() {
    // The same request, answered four ways as the store gains the segments it
    // names: the product the path addresses first, then the agreement that covers
    // it. Nothing about the request changes between the calls, so the blamed
    // segment is a fact of what the account holds.
    let (router, engine) = emulator();
    let body = json!({
        "agreementId": "agmt-staged",
        "deploymentParameter": { "name": "Staged", "secretString": "s" },
    });

    let (status, answer) = put(&router, CATALOG, "prod-staged", &body).await;
    assert_eq!(
        status, NOT_FOUND_STATUS,
        "nothing is held yet, so the write must be refused, got {status} {answer:?}"
    );
    assert_eq!(
        message(&answer),
        not_found_sentence("ProductId"),
        "with the product held by nobody the refusal must blame the product, got {answer:?}"
    );

    // The agreement the body names is held now, but it covers ANOTHER product: the
    // product the path addresses is still not one this catalog holds, so it stays
    // the blamed segment.
    provision(&engine, CATALOG, "agmt-staged", &["prod-elsewhere"]);
    assert!(
        holds_agreement(&engine, CATALOG, "agmt-staged"),
        "the agreement the body names must be held for this stage"
    );
    assert!(
        !holds_product(&engine, CATALOG, "prod-staged"),
        "no agreement of this catalog may cover the product yet"
    );
    let (status, answer) = put(&router, CATALOG, "prod-staged", &body).await;
    assert_eq!(
        status, NOT_FOUND_STATUS,
        "the catalog holds no such product, so the write must be refused, \
         got {status} {answer:?}"
    );
    assert_eq!(
        message(&answer),
        not_found_sentence("ProductId"),
        "an agreement that covers another product does not make the path's product one \
         this catalog holds, got {answer:?}"
    );

    // The product is covered now, but by ANOTHER agreement: the product the path
    // addresses resolves, and the agreement the body names is not one holding it,
    // so the agreement becomes the blamed segment.
    provision(&engine, CATALOG, "agmt-other", &["prod-staged"]);
    assert!(
        holds_product(&engine, CATALOG, "prod-staged"),
        "another agreement of this catalog must cover the product for this stage"
    );
    let (status, answer) = put(&router, CATALOG, "prod-staged", &body).await;
    assert_eq!(
        status, NOT_FOUND_STATUS,
        "the agreement named still does not cover the product, so the write must be refused, \
         got {status} {answer:?}"
    );
    assert_eq!(
        message(&answer),
        not_found_sentence("AgreementId"),
        "a product another agreement covers is still not a product of the one the body names, \
         got {answer:?}"
    );

    // And once the agreement the body names covers the product too, the write is
    // served.
    provision(&engine, CATALOG, "agmt-staged", &["prod-staged"]);
    let (status, answer) = put(&router, CATALOG, "prod-staged", &body).await;
    assert_eq!(
        status, 200,
        "the resolved target must be written, got {status} {answer:?}"
    );
    let arn = answer.get("resourceArn").and_then(Value::as_str);
    assert!(
        arn.is_some_and(|arn| !arn.is_empty()),
        "the served write must report the ARN it minted, got {answer:?}"
    );
    assert_eq!(
        stored_parameters(&engine),
        1,
        "exactly the served write may have stored a record"
    );
}

/// The agreement each of the three cases below provisions, and the one product it
/// covers. Named apart from the table above so each case reads its own store.
const HELD_AGREEMENT: &str = "agmt-blame-1";
const HELD_PRODUCT: &str = "prod-blame-1";
/// A product and an agreement nothing holds in [`CATALOG`].
const MISSING_AGREEMENT: &str = "agmt-blame-none";
const MISSING_PRODUCT: &str = "prod-blame-none";

/// The four target states a write can be in, as rows of [`Row`]: the product the
/// path addresses held by nobody (whatever the agreement is), the product held but
/// not by the agreement the body names, and the resolved target.
fn target_states() -> Vec<Row> {
    vec![
        Row {
            case: "neither segment is held",
            product_id: MISSING_PRODUCT.to_string(),
            agreement_id: MISSING_AGREEMENT.to_string(),
            blamed: Some("ProductId"),
        },
        Row {
            case: "a held agreement that covers another product",
            product_id: MISSING_PRODUCT.to_string(),
            agreement_id: HELD_AGREEMENT.to_string(),
            blamed: Some("ProductId"),
        },
        Row {
            case: "a held product under an agreement nothing holds",
            product_id: HELD_PRODUCT.to_string(),
            agreement_id: MISSING_AGREEMENT.to_string(),
            blamed: Some("AgreementId"),
        },
        Row {
            case: "the resolved target",
            product_id: HELD_PRODUCT.to_string(),
            agreement_id: HELD_AGREEMENT.to_string(),
            blamed: None,
        },
    ]
}

/// A `clientToken` the model admits: `ClientToken` is `length 32..64` over
/// `^[a-zA-Z0-9/_+=.:@-]+$`
/// (`smithy_query(query="operation",operation="PutDeploymentParameter")`).
const CLIENT_TOKEN: &str = "blame-token-00000000000000000001";

/// The optional `expirationDate` an ordinary create may carry, as the epoch second
/// of an instant far past any run of this suite (2100-01-01T00:00:00Z); the harness
/// renders it in that member's modelled `@timestampFormat("date-time")` form.
const FAR_FUTURE_EXPIRY: i64 = 4_102_444_800;

/// One shape of everything a create carries BESIDE the target it names: members
/// added to the minimal body, or — for `deploymentParameter` — replacing it.
struct Carried {
    case: &'static str,
    members: Vec<(&'static str, Value)>,
}

/// The shapes every target state is tried in.
///
/// This operation's input is `catalog` and `productId` (the two `@httpLabel`
/// members), the required `agreementId` and `deploymentParameter`, and the optional
/// `tags`, `expirationDate` and `clientToken`
/// (`smithy_query(query="operation",operation="PutDeploymentParameter")`). The
/// target is `(catalog, productId, agreementId)`, so these rows span what is left:
/// each optional member present and absent, and the two required non-target members
/// at both ends of their modelled lengths (`DeploymentParameterName` `length
/// 1..400`, `SecretString` `length 1..15000`).
fn carried() -> Vec<Carried> {
    vec![
        Carried {
            case: "no optional member at all",
            members: Vec::new(),
        },
        Carried {
            case: "an idempotency token",
            members: vec![("clientToken", json!(CLIENT_TOKEN))],
        },
        Carried {
            case: "an expiration date",
            members: vec![("expirationDate", json!(rfc3339(FAR_FUTURE_EXPIRY)))],
        },
        Carried {
            case: "a token and an expiry together",
            members: vec![
                ("clientToken", json!(CLIENT_TOKEN)),
                ("expirationDate", json!(rfc3339(FAR_FUTURE_EXPIRY))),
            ],
        },
        Carried {
            case: "a one-entry tags map beside a token and an expiry",
            members: vec![
                ("clientToken", json!(CLIENT_TOKEN)),
                ("expirationDate", json!(rfc3339(FAR_FUTURE_EXPIRY))),
                ("tags", json!({ "one-tag": "under-the-limit" })),
            ],
        },
        Carried {
            case: "the longest parameter name the model admits",
            members: vec![(
                "deploymentParameter",
                json!({
                    "name": "n".repeat(PARAMETER_NAME_MAX_LEN),
                    "secretString": "s3cr3t-value-1",
                }),
            )],
        },
        Carried {
            case: "the shortest name and secret the model admits",
            members: vec![(
                "deploymentParameter",
                json!({ "name": "a", "secretString": "s" }),
            )],
        },
        Carried {
            case: "the longest secretString the model admits",
            members: vec![(
                "deploymentParameter",
                json!({
                    "name": "LongSecret",
                    "secretString": "s".repeat(SECRET_MAX_LEN),
                }),
            )],
        },
    ]
}

/// The minimal body for `agreement_id`, with one [`Carried`] shape applied to it.
fn carried_body(agreement_id: &str, shape: &Carried) -> Value {
    let mut body = json!({
        "agreementId": agreement_id,
        "deploymentParameter": { "name": "DbPassword", "secretString": "s3cr3t-value-1" },
    });
    let object = body.as_object_mut().expect("an object body");
    for (member, value) in &shape.members {
        object.insert((*member).to_string(), value.clone());
    }
    body
}

/// The whole refusal one unresolved request was answered with, as the three things
/// the model and the recorded wording fix: the status, the error code and the
/// message.
fn refusal(status: u16, answer: &Value) -> (u16, String, String) {
    (status, error_code(answer), message(answer))
}

#[tokio::test]
async fn nothing_a_request_carries_beside_its_target_changes_the_blamed_member() {
    let (router, engine) = emulator();
    provision(&engine, CATALOG, HELD_AGREEMENT, &[HELD_PRODUCT]);
    let targets_held = recorded_targets(&engine);

    for row in target_states() {
        let case = row.case;
        // The row's own precondition, read out of the store rather than assumed.
        assert_eq!(
            holds_target(&engine, CATALOG, &row.product_id, &row.agreement_id),
            row.blamed.is_none(),
            "case {case:?}: the row must name a target the account holds exactly when it \
             expects to be served, got holds_target {}",
            holds_target(&engine, CATALOG, &row.product_id, &row.agreement_id)
        );

        for shape in carried() {
            let case = format!("{case} carrying {}", shape.case);
            let before = (stored_parameters(&engine), recorded_targets(&engine));
            let (status, answer) = put(
                &router,
                CATALOG,
                &row.product_id,
                &carried_body(&row.agreement_id, &shape),
            )
            .await;

            let Some(member) = row.blamed else {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a target the account holds must be written, \
                     got {status} {answer:?}"
                );
                assert_eq!(
                    answer.get("agreementId").and_then(Value::as_str),
                    Some(row.agreement_id.as_str()),
                    "case {case:?}: the served write must report the agreement it resolved, \
                     got {answer:?}"
                );
                continue;
            };

            assert_eq!(
                refusal(status, &answer),
                (
                    NOT_FOUND_STATUS,
                    NOT_FOUND_CODE.to_string(),
                    not_found_sentence(member)
                ),
                "case {case:?}: expected the {member} refusal, got {status} {answer:?}"
            );
            // A refused write resolves a target; it neither mints a parameter nor
            // records the target it failed to find.
            assert_eq!(
                (stored_parameters(&engine), recorded_targets(&engine)),
                before,
                "case {case:?}: the refusal must leave the store as it was, got {answer:?}"
            );
        }
    }

    assert_eq!(
        recorded_targets(&engine),
        targets_held,
        "no request may record a target: they are provisioned out of band only"
    );
}

/// The identifier forms a target's two segments are named in, as `(case,
/// productId, agreementId)` — every one inside the modelled `ResourceId`
/// (`^[A-Za-z0-9_/-]+$`, `length 1..64`), and none of them held in [`CATALOG`].
///
/// The forms carry no meaning the service reads: the row that spells the product
/// member like an agreement and the agreement member like a product is answered on
/// the same member as the row that spells them the usual way round.
fn unheld_identifier_forms() -> Vec<(&'static str, String, String)> {
    vec![
        (
            "the namespaces an SDK caller usually writes",
            "prod-7f3c9e".to_string(),
            "agr-7f3c9e".to_string(),
        ),
        (
            "the two namespaces swapped between the members",
            "agmt-looks-like-an-agreement".to_string(),
            "prod-looks-like-a-product".to_string(),
        ),
        (
            "bare numeric identifiers",
            "1234567890".to_string(),
            "0987654321".to_string(),
        ),
        (
            "the one-character minimum",
            "z".to_string(),
            "y".to_string(),
        ),
        (
            "the 64-character maximum",
            "z".repeat(64),
            "y".repeat(64),
        ),
        (
            "path-shaped identifiers",
            "a/b/c".to_string(),
            "d/e/f".to_string(),
        ),
        (
            "underscores and mixed case",
            "Prod_Blame_1".to_string(),
            "Agmt_Blame_1".to_string(),
        ),
        (
            "one text in both members",
            "same-text-7".to_string(),
            "same-text-7".to_string(),
        ),
    ]
}

#[tokio::test]
async fn the_form_of_the_identifiers_does_not_change_the_blamed_member() {
    let (router, engine) = emulator();
    provision(&engine, CATALOG, HELD_AGREEMENT, &[HELD_PRODUCT]);
    let body = |agreement_id: &str| {
        json!({
            "agreementId": agreement_id,
            "deploymentParameter": { "name": "DbPassword", "secretString": "s3cr3t-value-1" },
        })
    };

    for (case, product_id, agreement_id) in unheld_identifier_forms() {
        // Neither segment is held, in any form: this catalog holds no such
        // product, so the product is the segment blamed.
        assert!(
            !holds_product(&engine, CATALOG, &product_id)
                && !holds_agreement(&engine, CATALOG, &agreement_id),
            "case {case:?}: neither {product_id:?} nor {agreement_id:?} may be held"
        );
        let (status, answer) = put(&router, CATALOG, &product_id, &body(&agreement_id)).await;
        assert_eq!(
            refusal(status, &answer),
            (
                NOT_FOUND_STATUS,
                NOT_FOUND_CODE.to_string(),
                not_found_sentence("ProductId")
            ),
            "case {case:?}: a product this catalog does not hold must be the segment blamed, \
             got {status} {answer:?}"
        );

        // The same agreement form, now over the product the account DOES hold:
        // that product resolves and the agreement named holds nothing, so the
        // agreement is the segment blamed — whatever it is spelled like.
        let (status, answer) = put(&router, CATALOG, HELD_PRODUCT, &body(&agreement_id)).await;
        assert_eq!(
            refusal(status, &answer),
            (
                NOT_FOUND_STATUS,
                NOT_FOUND_CODE.to_string(),
                not_found_sentence("AgreementId")
            ),
            "case {case:?}: with the product held, the agreement {agreement_id:?} must be \
             the segment blamed, got {status} {answer:?}"
        );
    }

    assert_eq!(
        stored_parameters(&engine),
        0,
        "every call above was refused, so the store must hold no parameter"
    );
}

#[tokio::test]
async fn one_unresolved_target_is_answered_on_the_same_member_on_every_call() {
    // The blamed member is a fact of what the account holds, so it is not a
    // per-call choice: the same request, repeated and interleaved with writes and
    // refusals for OTHER targets, is answered on the same member every time.
    let (router, engine) = emulator();
    provision(&engine, CATALOG, HELD_AGREEMENT, &[HELD_PRODUCT]);

    let unresolved = json!({
        "agreementId": MISSING_AGREEMENT,
        "deploymentParameter": { "name": "DbPassword", "secretString": "s3cr3t-value-1" },
    });
    let resolved = json!({
        "agreementId": HELD_AGREEMENT,
        "deploymentParameter": { "name": "DbPassword", "secretString": "s3cr3t-value-1" },
    });

    let mut answers = Vec::new();
    for round in 1..=5u32 {
        // The request under test: neither segment held.
        let (status, answer) = put(&router, CATALOG, MISSING_PRODUCT, &unresolved).await;
        let observed = refusal(status, &answer);
        answers.push(observed.clone());
        assert_eq!(
            observed,
            (
                NOT_FOUND_STATUS,
                NOT_FOUND_CODE.to_string(),
                not_found_sentence("ProductId")
            ),
            "round {round}: expected the ProductId refusal, got {status} {answer:?}"
        );

        // Another target, resolved: served, and in place after the first round.
        let (status, answer) = put(&router, CATALOG, HELD_PRODUCT, &resolved).await;
        assert_eq!(
            status, 200,
            "round {round}: the resolved target must be written, got {status} {answer:?}"
        );

        // And a third target, whose product resolves and whose agreement does not:
        // answered on the other member in the same run, so one answer is not the
        // service's only answer.
        let (status, answer) = put(&router, CATALOG, HELD_PRODUCT, &unresolved).await;
        assert_eq!(
            refusal(status, &answer),
            (
                NOT_FOUND_STATUS,
                NOT_FOUND_CODE.to_string(),
                not_found_sentence("AgreementId")
            ),
            "round {round}: expected the AgreementId refusal, got {status} {answer:?}"
        );
    }

    let first = answers[0].clone();
    for (round, answer) in answers.iter().enumerate() {
        assert_eq!(
            *answer,
            first,
            "round {}: the same request state must be answered identically, got {answer:?} \
             after {first:?}",
            round + 1
        );
    }
    assert_eq!(
        stored_parameters(&engine),
        1,
        "the resolved target is one identity, so the rounds must have written one record"
    );
}

/// The sentence the tagging front end states for a tag set past the number of
/// tags one resource holds — the same text the `tag_count_front_end` suite owns,
/// restated here because this case is about which of the two layers answers.
fn too_many_tags_sentence() -> String {
    format!("The resultant tag set must not have more than {MAX_TAGS_PER_RESOURCE} user tags.")
}

#[tokio::test]
async fn a_tag_set_past_the_limit_is_refused_for_its_size_before_the_target_is_resolved() {
    // A write whose product this catalog does not hold is the ProductId 404 —
    // and the number of tags it carries is judged one layer earlier, so the same
    // unresolved write carrying a set past the per-resource limit is the tagging
    // front end's HTTP 400 instead. The rows span that bound in both directions:
    // every count up to the limit is answered by the target check, every count past
    // it by the count check, each with its own fresh pair of identifiers nothing
    // holds.
    let (router, engine) = emulator();

    // (case, how many tags the request carries)
    let rows: Vec<(&str, usize)> = vec![
        ("no tags member at all", 0),
        ("one tag, under the limit", 1),
        ("tags exactly at the modelled maximum", MAX_TAGS_PER_RESOURCE),
        ("one tag past the maximum", MAX_TAGS_PER_RESOURCE + 1),
        ("twice the maximum", MAX_TAGS_PER_RESOURCE * 2),
    ];

    for (index, (case, count)) in rows.into_iter().enumerate() {
        // A pair of identifiers of this row's own, inside `ResourceId`'s modelled
        // `^[A-Za-z0-9_/-]+$` and `length 1..64`, that nothing provisioned.
        let product_id = format!("prod-count-{index:04}");
        let agreement_id = format!("agmt-count-{index:04}");
        assert!(
            !holds_agreement(&engine, CATALOG, &agreement_id)
                && !holds_product(&engine, CATALOG, &product_id),
            "case {case:?}: neither {agreement_id:?} nor {product_id:?} may be held"
        );

        let mut body = json!({
            "agreementId": agreement_id,
            "deploymentParameter": { "name": "DbPassword", "secretString": "s3cr3t-value-1" },
        });
        if count > 0 {
            let tags: Map<String, Value> = (0..count)
                .map(|entry| (format!("key-{entry:03}"), json!("v")))
                .collect();
            assert_eq!(
                tags.len(),
                count,
                "case {case:?}: the row must carry {count} distinct keys, got {}",
                tags.len()
            );
            body.as_object_mut()
                .expect("an object body")
                .insert("tags".to_string(), Value::Object(tags));
        }

        let (status, answer) = put(&router, CATALOG, &product_id, &body).await;
        let expected = if count > MAX_TAGS_PER_RESOURCE {
            (
                BAD_REQUEST_STATUS,
                BAD_REQUEST_CODE.to_string(),
                too_many_tags_sentence(),
            )
        } else {
            (
                NOT_FOUND_STATUS,
                NOT_FOUND_CODE.to_string(),
                not_found_sentence("ProductId"),
            )
        };
        assert_eq!(
            refusal(status, &answer),
            expected,
            "case {case:?}: expected {expected:?}, got {status} {answer:?}"
        );
    }

    assert_eq!(
        stored_parameters(&engine),
        0,
        "every call above was refused, so the store must hold no parameter"
    );
}

#[tokio::test]
async fn every_operation_under_the_product_path_resolves_that_product_first() {
    // The order is a property of the PATH, not of one operation: every operation
    // bound under `/catalogs/{catalog}/products/{productId}/…` resolves the product
    // that path addresses before anything a body or a deeper segment names. So a
    // product this catalog does not hold is `ProductId` on all of them, and the
    // write's own body-named agreement is only reached once the product resolves.
    let (router, engine) = emulator();
    provision(&engine, CATALOG, HELD_AGREEMENT, &[HELD_PRODUCT]);
    assert!(
        holds_product(&engine, CATALOG, HELD_PRODUCT)
            && !holds_product(&engine, CATALOG, MISSING_PRODUCT),
        "the stage must hold exactly one of the two products"
    );

    let write_body = json!({
        "agreementId": MISSING_AGREEMENT,
        "deploymentParameter": { "name": "DbPassword", "secretString": "s" },
    });

    // The write: the unheld product is blamed on the product, and the SAME body
    // over the held product is blamed on the agreement it names.
    for (case, product_id, blamed) in [
        (
            "a write over a product this catalog does not hold",
            MISSING_PRODUCT,
            "ProductId",
        ),
        ("the same write over a held product", HELD_PRODUCT, "AgreementId"),
    ] {
        let (status, answer) = put(&router, CATALOG, product_id, &write_body).await;
        assert_eq!(
            refusal(status, &answer),
            (
                NOT_FOUND_STATUS,
                NOT_FOUND_CODE.to_string(),
                not_found_sentence(blamed)
            ),
            "case {case:?}: expected the {blamed} refusal, got {status} {answer:?}"
        );
    }

    // The two sibling operations bound under the same path, over the same unheld
    // product: each resolves that product first and blames the same member, so the
    // order is one rule for the path rather than one choice per operation.
    let (status, answer) = start_job(
        &router,
        CATALOG,
        MISSING_PRODUCT,
        DELIVERY_OPTION,
        &json!({ "configuration": data_as_a_service("https://example.test/fulfil") }),
    )
    .await;
    assert_eq!(
        refusal(status, &answer),
        (
            NOT_FOUND_STATUS,
            NOT_FOUND_CODE.to_string(),
            not_found_sentence("ProductId")
        ),
        "case \"a configuration job started over an unheld product\": expected the ProductId \
         refusal, got {status} {answer:?}"
    );

    let (status, answer) =
        get_configuration(&router, CATALOG, MISSING_PRODUCT, DELIVERY_OPTION).await;
    assert_eq!(
        refusal(status, &answer),
        (
            NOT_FOUND_STATUS,
            NOT_FOUND_CODE.to_string(),
            not_found_sentence("ProductId")
        ),
        "case \"a configuration read over an unheld product\": expected the ProductId refusal, \
         got {status} {answer:?}"
    );

    assert_eq!(
        stored_parameters(&engine),
        0,
        "every call above was refused, so the store must hold no parameter"
    );
}
