// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::SES::EmailIdentity` publishes the Easy DKIM
//! records the owning service reports for that identity.
//!
//! The rule under test: **every `Fn::GetAtt` attribute a resource type publishes resolves to
//! the value the service that OWNS the resource reports for it, so an output reading one
//! carries a value rather than a key with none.** For an email identity those attributes are
//! the three Easy DKIM CNAME records its owner has to publish — host
//! `<token>._domainkey.<identity>` pointing at `<token>.<DkimAttributes.SigningHostedZone>`,
//! one pair per token of the setup — so the six `DkimDNSTokenName1..3` /
//! `DkimDNSTokenValue1..3` the stack publishes are built from the tokens and the zone
//! `GetEmailIdentity` answers for the identity the stack created, and from nothing else. Two
//! crates have to agree for that to hold (CloudFormation reads the identity back, the SES v2
//! API reports it), so the suite lives here: a crate-local test can only ever see one side of
//! it.
//!
//! The rows differ along what the rule generalises over: the KIND of identity (a domain, whose
//! Easy DKIM setup SES generates, and an address, which has no DNS record to publish at all),
//! the domain spellings a declaration can state, and whether the identity's text arrives as a
//! literal or through a template parameter. Every expected value is computed from what
//! `GetEmailIdentity` reports, never read back out of the outputs being checked.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{form_encode, outputs_of};

/// The Region every request here is signed for — the Region `wait_for_stack_status` polls in.
const REGION: &str = "us-east-1";

/// The status every row's stack settles to.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The label an identity's Easy DKIM key records sit under, from the DKIM standard's
/// `_domainkey` subdomain: the host of each record is the token under it.
const DKIM_KEY_LABEL: &str = "_domainkey";

/// How many records the type publishes a name/value pair for — the token set SES draws for a
/// domain ("add the three CNAME records to your domain's DNS configuration").
const DKIM_RECORDS: usize = 3;

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ses_simpleemailservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from. The signature is never checked:
/// this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// `GetEmailIdentity` on `identity`, over the SES v2 restJson1 wire.
async fn get_identity(router: &MultiServiceRouter, identity: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/v2/email/identities/{identity}"))
        .header("host", format!("email.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("ses"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// One identity the rule has to hold for.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The identity's text, which is also what `Ref` must return for the resource.
    identity: &'static str,
    /// Whether the identity's text reaches the declaration through a template parameter and an
    /// intrinsic rather than as a literal.
    through_a_parameter: bool,
    /// Whether SES draws an Easy DKIM token set for it — a domain does, an address has no DNS
    /// record to publish at all.
    has_dkim_records: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a domain identity",
        stack: "identity-dkim-domain-stack",
        identity: "notices.example.com",
        through_a_parameter: false,
        has_dkim_records: true,
    },
    Row {
        case: "a domain identity spelled as a deeper subdomain",
        stack: "identity-dkim-subdomain-stack",
        identity: "mail.campaigns.example.org",
        through_a_parameter: false,
        has_dkim_records: true,
    },
    Row {
        case: "a domain identity whose text comes from a parameter through Ref",
        stack: "identity-dkim-parameter-stack",
        identity: "billing.example.net",
        through_a_parameter: true,
        has_dkim_records: true,
    },
    Row {
        case: "an address identity, which has no DKIM records to publish",
        stack: "identity-dkim-address-stack",
        identity: "sender@mail.example.net",
        through_a_parameter: false,
        has_dkim_records: false,
    },
];

/// The output key the row's template reads `Ref` under, and the keys it reads each record's
/// host and target under.
const IDENTITY_REF_OUTPUT: &str = "IdentityRef";
const TOKEN_NAME_OUTPUT: &str = "TokenName";
const TOKEN_VALUE_OUTPUT: &str = "TokenValue";

/// The template a row deploys: the identity, and one output per published attribute of the
/// type beside the `Ref`.
fn template(row: &Row) -> String {
    let mut outputs = json!({
        IDENTITY_REF_OUTPUT: { "Value": { "Ref": "Identity" } }
    });
    for numbered in 1..=DKIM_RECORDS {
        outputs[format!("{TOKEN_NAME_OUTPUT}{numbered}")] = json!({
            "Value": { "Fn::GetAtt": ["Identity", format!("DkimDNSTokenName{numbered}")] }
        });
        outputs[format!("{TOKEN_VALUE_OUTPUT}{numbered}")] = json!({
            "Value": { "Fn::GetAtt": ["Identity", format!("DkimDNSTokenValue{numbered}")] }
        });
    }
    let declared: Value = if row.through_a_parameter {
        json!({ "Ref": "IdentityText" })
    } else {
        json!(row.identity)
    };
    let mut document = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Identity": {
                "Type": "AWS::SES::EmailIdentity",
                "Properties": { "EmailIdentity": declared }
            }
        },
        "Outputs": outputs
    });
    if row.through_a_parameter {
        document["Parameters"] = json!({ "IdentityText": { "Type": "String" } });
    }
    document.to_string()
}

#[tokio::test]
async fn a_completed_stack_publishes_the_dkim_records_the_owning_service_reports() {
    for row in ROWS {
        let case = row.case;
        let router = build_router();
        let body = template(row);
        let mut members: Vec<(&str, &str)> =
            vec![("StackName", row.stack), ("TemplateBody", body.as_str())];
        if row.through_a_parameter {
            members.push(("Parameters.member.1.ParameterKey", "IdentityText"));
            members.push(("Parameters.member.1.ParameterValue", row.identity));
        }
        let (status, answered) = cloudformation(&router, "CreateStack", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {answered}"
        );
        let (reported, described) = wait_for_stack_status(&router, row.stack, CREATE_COMPLETE).await;
        assert_eq!(
            reported, CREATE_COMPLETE,
            "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {reported} with \
             {described}"
        );

        // What the OWNING service reports for the identity the stack created: the tokens it
        // drew and the zone it publishes their keys in. Every expectation below is computed
        // from these two.
        let (status, held) = get_identity(&router, row.identity).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the email API must hold the identity the stack created, got {status} \
             with {held}"
        );
        let dkim = held.get("DkimAttributes").cloned().unwrap_or(Value::Null);
        let tokens: Vec<String> = dkim
            .get("Tokens")
            .and_then(Value::as_array)
            .map(|tokens| {
                tokens
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let zone = dkim
            .get("SigningHostedZone")
            .and_then(Value::as_str)
            .map(str::to_string);

        let outputs = outputs_of(&described);
        // `Ref` returns the identity's own text, whichever way the declaration stated it.
        assert_eq!(
            outputs.get(IDENTITY_REF_OUTPUT).map(String::as_str),
            Some(row.identity),
            "case {case:?}: expected Ref to return the identity, got {outputs:?}"
        );

        if !row.has_dkim_records {
            // SES draws no token set for an identity with no Easy DKIM setup, so there is no
            // record for the stack to publish — and what the rule requires of such an identity
            // is that the stack publish no record it did NOT report: an output that carries a
            // value must carry a record built from a reported token, so with none reported the
            // only admissible value is the empty one. (Which of the two shapes AWS answers for
            // an identity with no setup is not in this issue's recorded data, so it is not
            // pinned here.)
            assert!(
                tokens.is_empty(),
                "case {case:?}: expected no token set for an identity with no DKIM setup, got \
                 {held}"
            );
            for numbered in 1..=DKIM_RECORDS {
                for key in [
                    format!("{TOKEN_NAME_OUTPUT}{numbered}"),
                    format!("{TOKEN_VALUE_OUTPUT}{numbered}"),
                ] {
                    let published = outputs.get(&key).map(String::as_str).unwrap_or_default();
                    assert!(
                        published.is_empty(),
                        "case {case:?}: expected no fabricated record for an identity the \
                         owning service reports no token for, got {key}={published:?}"
                    );
                }
            }
            continue;
        }

        assert_eq!(
            tokens.len(),
            DKIM_RECORDS,
            "case {case:?}: expected the token set SES draws for a domain, got {held}"
        );
        let zone = zone.unwrap_or_else(|| {
            panic!("case {case:?}: expected a publishing zone beside the tokens, got {held}")
        });
        for (index, token) in tokens.iter().enumerate() {
            let numbered = index + 1;
            let name_key = format!("{TOKEN_NAME_OUTPUT}{numbered}");
            let value_key = format!("{TOKEN_VALUE_OUTPUT}{numbered}");
            // Each output carries a VALUE — the symptom this suite pins is a key with none —
            // and that value is the record built from the token, the identity and the zone the
            // owning service reports.
            let expected_name = format!("{token}.{DKIM_KEY_LABEL}.{}", row.identity);
            let expected_value = format!("{token}.{zone}");
            assert_eq!(
                outputs.get(&name_key).map(String::as_str),
                Some(expected_name.as_str()),
                "case {case:?}: expected {name_key} to be {expected_name:?}, got {outputs:?}"
            );
            assert_eq!(
                outputs.get(&value_key).map(String::as_str),
                Some(expected_value.as_str()),
                "case {case:?}: expected {value_key} to be {expected_value:?}, got {outputs:?}"
            );
        }
    }
}
