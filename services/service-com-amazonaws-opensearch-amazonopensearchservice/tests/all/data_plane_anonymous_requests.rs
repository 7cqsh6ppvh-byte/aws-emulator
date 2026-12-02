// SPDX-License-Identifier: CC0-1.0

//! What decides a data-plane request that presents NO credential at all.
//!
//! The rule under test: **a request to a domain's data plane that presents no credential —
//! no SigV4 credential and no HTTP Basic credential — speaks for no principal, so IAM decides
//! it for the ANONYMOUS principal: it is served exactly where a policy in force ALLOWS an
//! anonymous principal (the open access policy a domain can carry), and refused `403` with the
//! sentence AWS refuses an unsigned request with otherwise, naming the `es:ESHttp*` action its
//! own method asked for. A request that DOES present a credential is unaffected.**
//!
//! Why it matters: the emulator's front door verifies the credential of every request it names
//! an operation for, and a domain's data plane is reached by two addressings that do not go
//! through that check — the seam a request carrying no AWS credential arrives on, and the
//! listener a domain publishes. A caller the front door would refuse must not be served there,
//! and must not be promoted to the principal an unverified access key id names.
//!
//! The rows span what the rule generalises over: whether the domain carries an access policy
//! at all and what that policy says (nothing, an anonymous `*` grant, a grant to somebody
//! else), which method the request uses (so the action the refusal names is the request's own),
//! what it asks for (the cluster banner, a search, a document write) and whether it presents a
//! credential at all.
//!
//! Every case drives the real wire path — an HTTP request through the multi-service router
//! into the mounted service, addressed at the host the domain published. The harness is
//! [`super::domain_lifecycle`]'s and the endpoint is read where a client reads it
//! ([`super::domain_rest_data_plane::endpoint_of`]); this suite adds no second copy of either.

use bytes::Bytes;
use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator, DEFAULT_ACCESS_KEY_ID, REGION};
use super::domain_rest_data_plane::endpoint_of;

/// The index the rows search and write to.
const INDEX: &str = "catalog";

/// `CreateDomain` for a domain carrying `access_policies`, and the host it published.
async fn given_domain(emulator: &Emulator, domain: &str, access_policies: Option<String>) -> String {
    let mut body = json!({
        "DomainName": domain,
        "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
    });
    if let Some(access_policies) = access_policies {
        body["AccessPolicies"] = json!(access_policies);
    }
    let created = emulator.create(body).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({domain:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    endpoint_of(emulator, domain)
}

/// An access policy that allows EVERY principal — the open access policy a domain can carry,
/// which is what AWS serves an unsigned request under.
fn allows_anyone(domain: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": "*",
            "Action": "es:ESHttp*",
            "Resource": format!(
                "arn:aws:es:{REGION}:{}:domain/{domain}/*",
                ::engine::emulator_account_id()
            ),
        }],
    })
    .to_string()
}

/// An access policy that allows one named role and nobody else, so a caller it does not name
/// is refused by it.
fn allows_someone_else(domain: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {
                "AWS": format!(
                    "arn:aws:iam::{}:role/anonymous-somebody-else",
                    ::engine::emulator_account_id()
                ),
            },
            "Action": "es:ESHttp*",
            "Resource": format!(
                "arn:aws:es:{REGION}:{}:domain/{domain}/*",
                ::engine::emulator_account_id()
            ),
        }],
    })
    .to_string()
}

/// One data-plane request to the host a domain published, carrying a SigV4 credential only
/// where `access_key_id` names one — which is the whole difference the rule is about.
async fn asked(
    emulator: &Emulator,
    host: &str,
    access_key_id: Option<&str>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", host)
        .header("content-type", "application/json");
    if let Some(access_key_id) = access_key_id {
        request = request.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/es/aws4_request, \
                 SignedHeaders=host, Signature=0"
            ),
        );
    }
    emulator
        .dispatch(
            request
                .body(Bytes::from(payload))
                .expect("the test request is well formed"),
        )
        .await
}

/// The `Message` an IAM-layer refusal carries.
fn refusal_message(answered: &Answer) -> String {
    answered.body["Message"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// One row of the table below: a request to a domain's data plane, and what the rule says
/// such a request is answered with.
struct Row {
    case: &'static str,
    /// The host the request is addressed at — the one the domain published.
    host: String,
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// The `es:ESHttp*` action the refusal must name, or `None` where the request must be
    /// SERVED because a policy in force allows an anonymous principal.
    refused_action: Option<&'static str>,
}

/// RULE: a request presenting no credential is refused unless a policy in force allows an
/// anonymous principal, and the refusal names the action its own method asked for.
#[tokio::test]
async fn a_request_presenting_no_credential_is_decided_for_the_anonymous_principal() {
    let emulator = Emulator::new();
    let unpoliced = given_domain(&emulator, "anonymous-unpoliced", None).await;
    let open = given_domain(
        &emulator,
        "anonymous-open",
        Some(allows_anyone("anonymous-open")),
    )
    .await;
    let narrowed = given_domain(
        &emulator,
        "anonymous-narrowed",
        Some(allows_someone_else("anonymous-narrowed")),
    )
    .await;
    // One document on the domain the open policy serves, written with the account's own
    // credential, so what the anonymous rows below read is an index that exists: a 404 for a
    // missing index is the cluster answering, which is not what these rows are about.
    let seeded = asked(
        &emulator,
        &open,
        Some(DEFAULT_ACCESS_KEY_ID),
        "PUT",
        &format!("/{INDEX}/_doc/d1"),
        Some(json!({ "rank": 1 })),
    )
    .await;
    assert!(
        (200..300).contains(&seeded.status),
        "case \"seeding the open domain\": expected a 2xx, got {} with {:?}",
        seeded.status,
        seeded.body
    );

    // The rows span what the rule generalises over: what the domain's access policy says, the
    // method the request uses (so the action the refusal names is the request's own) and what
    // it asks the cluster for.
    let rows: [Row; 9] = [
        Row {
            case: "the banner of a domain carrying no access policy",
            host: unpoliced.clone(),
            method: "GET",
            path: "/".to_string(),
            body: None,
            refused_action: Some("es:ESHttpGet"),
        },
        Row {
            case: "a search of a domain carrying no access policy",
            host: unpoliced.clone(),
            method: "POST",
            path: format!("/{INDEX}/_search"),
            body: Some(json!({})),
            refused_action: Some("es:ESHttpPost"),
        },
        Row {
            case: "a document write to a domain carrying no access policy",
            host: unpoliced.clone(),
            method: "PUT",
            path: format!("/{INDEX}/_doc/d1"),
            body: Some(json!({ "rank": 1 })),
            refused_action: Some("es:ESHttpPut"),
        },
        Row {
            case: "a document delete on a domain carrying no access policy",
            host: unpoliced.clone(),
            method: "DELETE",
            path: format!("/{INDEX}/_doc/d1"),
            body: None,
            refused_action: Some("es:ESHttpDelete"),
        },
        Row {
            case: "a domain whose access policy allows somebody else",
            host: narrowed,
            method: "GET",
            path: "/".to_string(),
            body: None,
            refused_action: Some("es:ESHttpGet"),
        },
        // The open access policy: a statement that allows EVERY principal allows this one, so
        // the anonymous caller is served — which is what AWS serves an unsigned request under.
        Row {
            case: "the banner of a domain whose access policy allows every principal",
            host: open.clone(),
            method: "GET",
            path: "/".to_string(),
            body: None,
            refused_action: None,
        },
        Row {
            case: "a search of a domain whose access policy allows every principal",
            host: open.clone(),
            method: "POST",
            path: format!("/{INDEX}/_search"),
            body: Some(json!({})),
            refused_action: None,
        },
        // A credential is PRESENTED in a header or in the query a presigned URL carries, and
        // nowhere else: a request whose PATH carries the text of the signature parameter
        // presents none, and neither does one whose query names that parameter with no value
        // — both are the anonymous caller, which is what the refusal has to name.
        Row {
            case: "a request carrying the signature parameter's text in its path",
            host: unpoliced.clone(),
            method: "GET",
            path: "/&X-Amz-Signature=smuggled".to_string(),
            body: None,
            refused_action: Some("es:ESHttpGet"),
        },
        Row {
            case: "a request whose query names the signature parameter with no value",
            host: unpoliced.clone(),
            method: "GET",
            path: "/?X-Amz-Signature=".to_string(),
            body: None,
            refused_action: Some("es:ESHttpGet"),
        },
    ];
    for Row {
        case,
        host,
        method,
        path,
        body,
        refused_action,
    } in rows
    {
        let answered = asked(&emulator, &host, None, method, &path, body).await;
        match refused_action {
            Some(action) => assert_eq!(
                (answered.status, refusal_message(&answered)),
                (
                    403,
                    format!("User: anonymous is not authorized to perform: {action}")
                ),
                "case {case:?}: expected IAM's refusal of the anonymous caller, got {} with \
                 {:?}",
                answered.status,
                answered.body
            ),
            None => assert!(
                (200..300).contains(&answered.status),
                "case {case:?}: expected the open access policy to serve the anonymous caller, \
                 got {} with {:?}",
                answered.status,
                answered.body
            ),
        }
    }
}

/// RULE (the other side): a request that DOES present a credential is decided as it was
/// before — the principal its credential names, not the anonymous caller.
#[tokio::test]
async fn a_request_presenting_a_credential_is_decided_for_its_own_principal() {
    let emulator = Emulator::new();
    let unpoliced = given_domain(&emulator, "credentialed-unpoliced", None).await;

    // (case, the method, the path, the body) — each asked with the account's own credential,
    // which no policy in force says anything about, so the cluster decides and serves it.
    let rows: [(&str, &str, String, Option<Value>); 3] = [
        ("the cluster banner", "GET", "/".to_string(), None),
        (
            "a document write",
            "PUT",
            format!("/{INDEX}/_doc/d1"),
            Some(json!({ "rank": 1 })),
        ),
        (
            "a search",
            "POST",
            format!("/{INDEX}/_search"),
            Some(json!({})),
        ),
    ];
    for (case, method, path, body) in rows {
        let answered = asked(
            &emulator,
            &unpoliced,
            Some(DEFAULT_ACCESS_KEY_ID),
            method,
            &path,
            body,
        )
        .await;
        assert!(
            (200..300).contains(&answered.status),
            "case {case:?}: expected a credentialed request to be served, got {} with {:?}",
            answered.status,
            answered.body
        );
    }
}
