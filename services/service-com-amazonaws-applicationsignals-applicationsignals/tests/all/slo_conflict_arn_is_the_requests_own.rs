// SPDX-License-Identifier: CC0-1.0

//! WHICH ARN the taken-name conflict of `CreateServiceLevelObjective` states: the one the
//! request that CREATED the objective minted, and never one re-rendered from the refused
//! request.
//!
//! RULE: the `ConflictException` a create whose `Name` is already stored earns states the ARN
//! of the objective that HOLDS that name — the ARN the admitted create answered, whose Region
//! segment is the one THAT create was signed for — followed by the predicate that it is
//! already there. So the sentence is rendered from the stored record, with no part of it fixed
//! text beyond the form: `Slo with arn '<arn>' already exists.` reads about a different
//! objective in every Region, and reads the same however the refused create was addressed.
//!
//! Where [`crate::refusal_prose`] owns the sentence's WORDING and
//! [`crate::slo_conflict_invariance`] its invariance over the refused body, this suite pins
//! its VARIABLE part: the rows differ along the Region the objective was created in (which is
//! where the ARN's Region segment comes from), along the Region the REFUSED create is signed
//! in (which reaches the sentence nowhere), and along the name's form — the character classes
//! the modelled `ServiceLevelObjectiveName` pattern
//! `^[0-9A-Za-z][-._0-9A-Za-z ]{0,126}[0-9A-Za-z]$` admits
//! (`smithy_query(query="operation",operation="CreateServiceLevelObjective")`), including the
//! shortest name it admits and one of the maximum length.
//!
//! The admitted side is driven throughout: the first create is served, and the record the
//! refusal named is read back by the ARN the sentence states, so the value the client is
//! handed resolves.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::resource_tags::SLO_RESOURCE_TYPE;
use crate::slo_evaluation_kind::request_based_sli_config;
use crate::slo_lifecycle::{arn_uri_segment, name_path_segment, router, sli_config, ACCOUNT};

/// One row: the Region the objective is CREATED in, the Region the refused create is signed
/// in, the name both creates carry, and the body of the create that is refused.
struct Row {
    case: &'static str,
    created_in: &'static str,
    refused_in: &'static str,
    name: String,
    refused: Value,
}

/// The rows: the Region pair crossed with the name forms the modelled pattern admits. The
/// Regions are commercial AWS Regions from four parts of the globe, none of them the one the
/// rest of this test target signs for, so an ARN whose Region came from anywhere but the
/// objective's own creating request fails a row.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a hyphenated name created and refused in us-west-2",
            created_in: "us-west-2",
            refused_in: "us-west-2",
            name: "conflict-arn-slo".to_string(),
            refused: json!({ "SliConfig": sli_config("checkout", "GET /cart", 100.0) }),
        },
        Row {
            case: "a dotted name created in eu-central-1, refused from ap-southeast-2",
            created_in: "eu-central-1",
            refused_in: "ap-southeast-2",
            name: "conflict.arn.slo".to_string(),
            refused: json!({ "RequestBasedSliConfig": request_based_sli_config("orders") }),
        },
        Row {
            case: "an underscored name in ap-southeast-2, with other members along",
            created_in: "ap-southeast-2",
            refused_in: "ap-southeast-2",
            name: "conflict_arn_slo".to_string(),
            refused: json!({
                "SliConfig": sli_config("carts", "GET /c", 42.0),
                "Description": "a second attempt",
                "Goal": { "AttainmentGoal": 95.0 },
                "Tags": [{ "Key": "team", "Value": "carts" }],
            }),
        },
        Row {
            case: "a name carrying a space, created in us-east-1 and refused from sa-east-1",
            created_in: "us-east-1",
            refused_in: "sa-east-1",
            name: "conflict arn slo".to_string(),
            refused: json!({ "SliConfig": sli_config("payments", "GET /pay", 1.0) }),
        },
        Row {
            case: "the shortest name the pattern admits, in sa-east-1",
            created_in: "sa-east-1",
            refused_in: "sa-east-1",
            name: "4b".to_string(),
            refused: json!({ "RequestBasedSliConfig": request_based_sli_config("checkout") }),
        },
        Row {
            case: "a name of the maximum length the pattern admits, in af-south-1",
            created_in: "af-south-1",
            refused_in: "us-west-2",
            name: format!("m{}z", "x".repeat(126)),
            refused: json!({ "SliConfig": sli_config("long", "GET /l", 2.0) }),
        },
    ]
}

/// One request signed for `region`, so the ARNs this service mints for it name that Region.
/// Signature verification is off on the harness router, so the signature bytes are never
/// read; the credential scope is what names the Region.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Vec::new, |body| {
        serde_json::to_vec(&body).expect("serialize the request body")
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://application-signals.{region}.amazonaws.com{uri}"
        ))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/application-signals/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = response.into_body();
    let parsed = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The ARN of the SLO called `name` in `region`, as the modelled `ServiceLevelObjectiveArn`
/// pattern spells it (`^arn:(aws|aws-us-gov):application-signals:[^:]*:[^:]*:slo/...$`).
fn slo_arn_in(region: &str, name: &str) -> String {
    format!("arn:aws:application-signals:{region}:{ACCOUNT}:slo/{name}")
}

/// RULE: the conflict states the ARN of the objective holding the name, carrying the Region
/// that objective was created in whatever Region the refused create was signed in — and that
/// ARN resolves the stored record.
#[tokio::test]
async fn a_taken_name_is_refused_about_the_arn_of_the_objective_holding_it() {
    for row in rows() {
        let router = router();

        let mut stored = row.refused.clone();
        stored["Name"] = json!(row.name);
        let (status, created) =
            call_in(&router, row.created_in, "POST", "/slo", Some(stored)).await;
        assert_eq!(
            status, 200,
            "case {}: expected the first create to succeed, got {status} with {created}",
            row.case
        );
        let expected_arn = slo_arn_in(row.created_in, &row.name);
        assert_eq!(
            created["Slo"]["Arn"].as_str(),
            Some(expected_arn.as_str()),
            "case {}: expected the stored objective to carry {expected_arn:?}, got {:?}",
            row.case,
            created["Slo"]["Arn"]
        );

        let mut refused = row.refused.clone();
        refused["Name"] = json!(row.name);
        let (status, answer) =
            call_in(&router, row.refused_in, "POST", "/slo", Some(refused)).await;
        assert_eq!(
            status, 409,
            "case {}: expected HTTP 409 for a name already held, got {status} with {answer}",
            row.case
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("ConflictException"),
            "case {}: expected a ConflictException, got {answer}",
            row.case
        );
        let message = answer["Message"].as_str().unwrap_or_default().to_string();
        let expected = format!("{SLO_RESOURCE_TYPE} with arn '{expected_arn}' already exists.");
        assert_eq!(
            message, expected,
            "case {}: expected {expected:?}, got {message:?}",
            row.case
        );
        // The one variable part is the stored objective's ARN: nothing of the refused request
        // reaches the sentence — not its body, and not the Region it was signed in.
        assert!(
            !message.contains("a second attempt") && !message.contains("team"),
            "case {}: expected a sentence carrying nothing of the refused body, got {message:?}",
            row.case
        );
        if row.refused_in != row.created_in {
            assert!(
                !message.contains(row.refused_in),
                "case {}: expected a sentence carrying no {:?}, got {message:?}",
                row.case,
                row.refused_in
            );
        }

        // The ARN the sentence states RESOLVES: it addresses the record the admitted create
        // stored, which the refused create left untouched.
        let (status, fetched) = call_in(
            &router,
            row.created_in,
            "GET",
            &format!("/slo/{}", arn_uri_segment(&name_path_segment(&expected_arn))),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: expected the ARN the refusal states to resolve, got {status} with \
             {fetched}",
            row.case
        );
        assert_eq!(
            fetched["Slo"], created["Slo"],
            "case {}: expected a refused create to leave the record untouched, got {:?}",
            row.case, fetched["Slo"]
        );

        // The admitted side, on the same store: a FREE name is created from the Region the
        // conflict was refused in, so the refusal is about the name that was held rather than
        // about the request.
        let mut free = row.refused.clone();
        free["Name"] = json!("free-conflict-arn-slo");
        let (status, admitted) = call_in(&router, row.refused_in, "POST", "/slo", Some(free)).await;
        assert_eq!(
            status, 200,
            "case {}: expected a free name to be created, got {status} with {admitted}",
            row.case
        );
    }
}
