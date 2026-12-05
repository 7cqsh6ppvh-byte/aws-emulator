// SPDX-License-Identifier: CC0-1.0

//! What an `AWS_IAM` method MAPPED under a custom domain name answers on the address that
//! record published — the whole leg a client walks when it puts an IAM-authorized REST api
//! behind a custom domain.
//!
//! The rule under test, one level above the recorded case (one regional record, one base
//! path mapping, one signed `GET` of one mapped path):
//!
//! > A `BasePathMapping` "relates a path to an API", so a request that arrives on a host a
//! > custom domain name of the account is reached at — its own name, or the address the
//! > record published for a caller's DNS record to target (`regionalDomainName`: "you set up
//! > this association by adding a DNS record that points the custom domain name to this
//! > regional domain name") — is served by the `{restApiId, stage}` of the mapping that
//! > answers its path, and the DEPLOYED method's own `authorizationType` then decides it:
//! > `AWS_IAM` is "for using AWS IAM permissions", so a request CARRYING a SigV4 credential
//! > is served the integration's own answer and one carrying none is refused `403` with the
//! > fixed body `{"message":"Missing Authentication Token"}`. Neither half depends on the
//! > TRANSPORT: the connection is terminated under the certificate Certificate Manager holds
//! > for the record, and the request is served AS THE CLIENT SENT IT — the same verb, path,
//! > query and headers — which is what a SigV4 signature covers.
//!
//! What this suite adds to the two that already drive that rule, and why it is here rather
//! than in either of them. `custom_domain_arrival` (RULE 2) authenticates REAL signatures on
//! the published address IN THE CLEAR, under the `(none)` mapping; `regional_custom_domain_
//! front_door` dials the same address over TLS for the mutual-TLS contract and for base-path
//! routing of an OPEN method. Neither drives the two halves TOGETHER — the `AWS_IAM`
//! decision of a mapped method over a TLS connection terminated under the record's own
//! certificate — and that pairing is the leg a client walks: the handshake, the leaf it is
//! presented, the mapping and the credential are one exchange, and a front door that relayed
//! the request without the header it was sent with, or that answered under another
//! certificate, would be visible in no other suite. These rows add, beside it, the hosts a
//! client states on such a connection (the record's own name and the address it published),
//! a NAMED base path, and a request carrying a query string.
//!
//! Because the harness runs with request authentication off, what these rows vary is the
//! PRESENCE of a credential, not its signature; the sentences and the exact casing of the
//! refusal body are `custom_domain_arrival`'s subject, and the answer is read here as the
//! lowercased wire text.
//!
//! Nothing is staged in a store: the serving certificate is minted by `rcgen` and brought in
//! through Certificate Manager's OWN `ImportCertificate`, and the api, its method, its
//! integration, its deployment, the domain name and both mappings are created through this
//! service's own API. The client is a real `rustls` client that dials the published address
//! in this process.
//!
//! The rows span what the rule generalises over: the base path the mapping answers under (a
//! named one and the `(none)` mapping that answers every path no base path claims), the host
//! the client states (the domain name itself and the address the record published), the form
//! of the request (a bare path and one carrying a query string), and — twice per row — the
//! credential it carries: one of the account, and none at all.

use serde_json::{json, Value};

use crate::base_path_mapping::create_mapping;
use crate::domain_name_collection::created_domain;
use crate::execute_api_data_plane::{
    deploy, integration_response, json_template, method_response, put_integration, put_method,
};
use crate::regional_custom_domain_front_door::{
    assert_forbidden, import_certificate, is_reachable_authority, leaf_covering, tls_request, Sent,
};
use crate::rest_api_lifecycle::{create_api, gateway_with_acm_and_s3, resource_under, string_member};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// The custom domain name the api is fronted by, and the second name the one certificate
/// covers — a certificate fronts the names it was issued for, not one name per record.
const DOMAIN_NAME: &str = "iam.frontdoor.example.com";
const OTHER_NAME: &str = "other.frontdoor.example.com";

/// The resource the one method answers under, the base path the keyed mapping answers, and
/// the base path of the mapping that answers every path no base path claims.
const RESOURCE: &str = "items";
const BASE_PATH: &str = "v1";
const UNCLAIMED_BASE_PATH: &str = "(none)";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The body the deployed `MOCK` method answers with, so a `200` on the published address is
/// the mapped STAGE's own answer rather than anything this suite sent.
const SERVED_BODY: &str = r#"{"served":"items"}"#;

/// What a method authorized by IAM permissions is spelled as, and the `domainNameStatus` a
/// custom domain name is usable in.
const AWS_IAM: &str = "AWS_IAM";
const AVAILABLE: &str = "AVAILABLE";

/// The credential a client of the account signs an invoke with: a SigV4 `Authorization`
/// whose credential scope names the service AWS publishes the invoke endpoint under. The
/// signature itself is the emulator's business and is not verified here (the harness runs the
/// router with request authentication off), so what the rows vary is its PRESENCE.
const SIGNED: &str = "AWS4-HMAC-SHA256 \
                      Credential=AKIDEXAMPLE/20260101/us-east-1/execute-api/aws4_request, \
                      SignedHeaders=host, Signature=0123456789abcdef";

/// The status and body an `AWS_IAM` method reached with no credential at all is refused with,
/// as they appear on the wire (lowercased, as an exchange reads an answer).
const MISSING_TOKEN_STATUS: &str = "http/1.1 403";
const MISSING_TOKEN_BODY: &str = r#"{"message":"missing authentication token"}"#;

/// An `Authorization` header that carries no SigV4 credential at all: what an `AWS_IAM`
/// method's decision reads is the credential, so a header of another scheme presents none.
const NOT_A_CREDENTIAL: &str = "Bearer not-a-sigv4-credential";

/// Which host of the record a row states: the domain NAME, or the address the record
/// PUBLISHED for a DNS record to target.
#[derive(Debug, Clone, Copy)]
enum Stated {
    TheDomainName,
    ThePublishedAddress,
}

/// One row: the host it states and the path it asks for under the mapping that answers it.
struct Row {
    case: &'static str,
    stated: Stated,
    path: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the mapped base path, addressed by the domain name itself",
        stated: Stated::TheDomainName,
        path: "/v1/items",
    },
    Row {
        case: "the mapped base path, addressed by the address the record published",
        stated: Stated::ThePublishedAddress,
        path: "/v1/items",
    },
    Row {
        case: "the mapped base path with a query string the client chose",
        stated: Stated::TheDomainName,
        path: "/v1/items?page=2&q=a%20b",
    },
    Row {
        case: "the mapping that answers every path no base path claims",
        stated: Stated::TheDomainName,
        path: "/items",
    },
    Row {
        case: "that same mapping, addressed by the address the record published",
        stated: Stated::ThePublishedAddress,
        path: "/items",
    },
];

/// RULE: every host a regional custom domain name is reached at serves the mapped stage's
/// `AWS_IAM` method — the integration's own answer for a request that carries a SigV4
/// credential, `403` `{"message":"Missing Authentication Token"}` for one that carries none —
/// over a handshake presenting the certificate Certificate Manager holds for the record.
#[tokio::test]
async fn an_iam_method_mapped_under_a_custom_domain_serves_a_request_carrying_a_credential() {
    let gateway = gateway_with_acm_and_s3();

    // 1. The certificate the record is created with: one leaf covering both custom names,
    //    brought in through Certificate Manager's own ImportCertificate.
    let serving = leaf_covering(&[DOMAIN_NAME, OTHER_NAME]);
    let certificate_arn = import_certificate(&gateway, "the serving certificate", &serving).await;

    // 2. The api behind the domain name: one AWS_IAM method over a MOCK integration,
    //    deployed to one stage.
    let (api, root) = create_api(&gateway, "iam-mapped-front-door").await;
    let resource = resource_under(&gateway, &api, &root, RESOURCE).await;
    put_method(
        &gateway,
        &api,
        &resource,
        "GET",
        json!({ "authorizationType": AWS_IAM }),
    )
    .await;
    put_integration(&gateway, &api, &resource, "GET", json!({ "type": "MOCK" })).await;
    method_response(&gateway, &api, &resource, "GET", "200", json!({})).await;
    integration_response(
        &gateway,
        &api,
        &resource,
        "GET",
        "200",
        json!({ "responseTemplates": json_template(SERVED_BODY) }),
    )
    .await;
    deploy(&gateway, &api, STAGE).await;

    // 3. The custom domain name, and the two mappings the rows ask under.
    let created = created_domain(
        &gateway,
        DOMAIN_NAME,
        json!({
            "endpointConfiguration": { "types": ["REGIONAL"] },
            "regionalCertificateArn": certificate_arn,
            "securityPolicy": "TLS_1_2",
        }),
    )
    .await;
    assert_eq!(
        created.get("domainNameStatus").and_then(Value::as_str),
        Some(AVAILABLE),
        "a regional record this create serves from the moment it exists must report \
         {AVAILABLE}, got {created}"
    );
    let published = string_member(&created, "regionalDomainName", "CreateDomainName");
    assert!(
        is_reachable_authority(&published),
        "expected the record to publish an address a client can dial, got {published:?}"
    );
    for base_path in [BASE_PATH, UNCLAIMED_BASE_PATH] {
        let answer = create_mapping(
            &gateway,
            DOMAIN_NAME,
            json!({ "basePath": base_path, "restApiId": api, "stage": STAGE }),
        )
        .await;
        assert_eq!(
            answer.status, 201,
            "case CreateBasePathMapping({base_path}): expected 201, got {} with {:?}",
            answer.status, answer.body
        );
    }

    // 4. Every row, under each form of credential a client may present.
    let expected: Value = serde_json::from_str(SERVED_BODY).expect("the served body is JSON");
    let expected_text = expected.to_string().to_lowercase();
    // What one request presents, and whether the method admits it: the forms span what the
    // decision reads — a SigV4 credential, no credential at all, and an `Authorization`
    // header that carries no SigV4 credential, which is no credential either.
    struct Presented {
        /// What the case states the request presents.
        what: &'static str,
        /// The headers it carries.
        headers: &'static [(&'static str, &'static str)],
        /// Whether an `AWS_IAM` method admits it.
        admitted: bool,
    }
    let credentials: &[Presented] = &[
        Presented {
            what: "a SigV4 credential of the account",
            headers: &[("authorization", SIGNED)],
            admitted: true,
        },
        Presented {
            what: "no credential at all",
            headers: &[],
            admitted: false,
        },
        Presented {
            what: "an Authorization header carrying no SigV4 credential",
            headers: &[("authorization", NOT_A_CREDENTIAL)],
            admitted: false,
        },
    ];
    for row in ROWS {
        let host = match row.stated {
            Stated::TheDomainName => DOMAIN_NAME.to_string(),
            Stated::ThePublishedAddress => published.clone(),
        };
        for presented in credentials {
            let case = format!("{} presenting {}", row.case, presented.what);
            let exchanged = tls_request(
                &case,
                &published,
                DOMAIN_NAME,
                None,
                Sent {
                    path: row.path,
                    host: &host,
                    headers: presented.headers,
                },
            )
            .await;

            // The certificate the handshake presented is the one Certificate Manager holds
            // for this record, byte for byte — the names it covers are that certificate's
            // own.
            assert_eq!(
                exchanged.leaf.as_deref(),
                Some(serving.der.as_slice()),
                "case {case:?}: expected the front door to present the certificate \
                 Certificate Manager holds for the record"
            );

            let answered = exchanged.answered(&case);
            if presented.admitted {
                assert!(
                    answered.starts_with("http/1.1 200") && answered.contains(&expected_text),
                    "case {case:?}: expected the mapped stage's own answer \
                     {expected_text:?}, got {answered:?}"
                );
                continue;
            }

            // The deployed method is AWS_IAM, so what the front door reached is the stage's
            // own refusal — and the integration never ran, which is what the absent body
            // says.
            assert!(
                answered.starts_with(MISSING_TOKEN_STATUS) && answered.contains(MISSING_TOKEN_BODY),
                "case {case:?}: expected {MISSING_TOKEN_STATUS} {MISSING_TOKEN_BODY}, got \
                 {answered:?}"
            );
            assert!(
                !answered.contains(&expected_text),
                "case {case:?}: a refused request must never carry the integration's own \
                 answer, got {answered:?}"
            );
        }
    }

    // 5. And the mapping really is what resolved the api: a host this record is NOT reached
    //    at addresses no api of the account, however well the path and the credential read.
    let case = "a host this record is not reached at";
    let elsewhere = tls_request(
        case,
        &published,
        DOMAIN_NAME,
        None,
        Sent {
            path: "/v1/items",
            host: OTHER_NAME,
            headers: &[("authorization", SIGNED)],
        },
    )
    .await;
    let answered = elsewhere.answered(case);
    assert_forbidden(&answered, case);
    assert!(
        !answered.contains(&expected_text),
        "case {case:?}: expected a refusal rather than the mapped stage's answer, got \
         {answered:?}"
    );

    // The Region is the one every call above was signed for, which is the Region the record
    // and its endpoint belong to.
    assert!(
        string_member(&created, "domainNameArn", "CreateDomainName").contains(REGION),
        "expected the record to belong to {REGION}, got {created}"
    );
}
