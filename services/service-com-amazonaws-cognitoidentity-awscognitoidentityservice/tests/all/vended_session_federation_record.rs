// SPDX-License-Identifier: CC0-1.0

//! The WEB IDENTITY a vended session was federated FROM, as the records of its own calls
//! name it.
//!
//! RULE: a session minted by exchanging a web identity token is federated from that token, so
//! every record of a call made with the session carries
//! `userIdentity.sessionContext.webIdFederationData` — `federatedProvider`, the issuer of the
//! token, and `attributes`, the claims the exchange published, each under the
//! `<provider>:<claim>` key named after that issuer. For a session an identity pool vends the
//! issuer is Amazon Cognito Identity's own principal, so `:aud` carries the identity pool the
//! credentials were vended for, `:sub` the `IdentityId` they were vended to and `:amr` the
//! authentication-method reference of the exchange, a multi-valued claim carried as the JSON
//! array one string holds. A session NO web-identity exchange minted — the credentials a
//! plain `sts:AssumeRole` hands back — carries no such member at all, and the presence of the
//! member is exactly what tells the two apart in event history.
//!
//! The rows differ along WHICH identity providers authenticated the identity a session was
//! vended to — none at all (a guest of the pool), one public provider, two of them — because
//! that is what the exchange's authentication methods, and so its `:amr` values, follow from,
//! while `:aud` and `:sub` come from the pool and the identity of that row. The last row is
//! the contrast: a session of the same account that no web identity federated.
//!
//! The harness is `vended_role_session`'s: this service and the token service on ONE shared
//! engine, so the session this service's vend mints is read back by the service that serves
//! and records the call made with it, rather than from a second copy of the directory.

use serde_json::{json, Value};

use crate::developer_credentials_authorization::form_encode;
use crate::vended_role_session::{element, trust_policy, vended, Emulator};

/// The Region every call below is signed for.
const REGION: &str = "us-east-1";

/// The account's own long-term key, which the setup calls and the plainly assumed session's
/// `sts:AssumeRole` are signed with.
const ACCOUNT_KEY: &str = "EMULATORTESTKEY12345";

/// The API version every `awsQuery` call to the token service carries.
const STS_API_VERSION: &str = "2011-06-15";

/// The issuer of every token an identity pool exchanges: the Cognito Identity principal a
/// role's trust policy admits an identity pool's users by
/// (`AssumeRoleWithWebIdentityRequest$RoleArn`, the token service's model), which is the
/// `federatedProvider` of a session the pool vends and the name its claims are keyed by.
const COGNITO_PROVIDER: &str = "cognito-identity.amazonaws.com";

/// Two of the public login providers `CreateIdentityPoolInput$SupportedLoginProviders` names
/// ("Facebook: graph.facebook.com … Google: accounts.google.com", this service's model).
const FACEBOOK: &str = "graph.facebook.com";
const GOOGLE: &str = "accounts.google.com";

/// The one authentication method an exchange that presented NO login is made under — the
/// value `RoleType`'s `^(un)?authenticated$` pattern spells for the pool role such an
/// exchange resolves.
const UNAUTHENTICATED: &str = "unauthenticated";

/// The authentication method every exchange that presented a login is made under, beside the
/// providers that authenticated the user.
const AUTHENTICATED: &str = "authenticated";

/// The `<provider>:<claim>` key the Cognito Identity provider's `claim` is published under.
fn claim_key(claim: &str) -> String {
    format!("{COGNITO_PROVIDER}:{claim}")
}

/// A role trust policy admitting this ACCOUNT's own principals, which is what a plain
/// `sts:AssumeRole` session — the contrast row, federated from no web identity — is minted
/// under.
fn account_trust_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id())},
            "Action": "sts:AssumeRole",
        }],
    })
}

/// One `awsQuery` POST to the token service, signed with the account's own long-term key —
/// the form a client sends `sts:AssumeRole` as.
fn signed_sts_request(body: String) -> http::Request<bytes::Bytes> {
    http::Request::builder()
        .method("POST")
        .uri("https://sts.amazonaws.com/")
        .header("host", "sts.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{REGION}/sts/aws4_request, \
                 SignedHeaders=host, Signature=0"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed awsQuery request")
}

/// The record of the ONE `event_name` call made with `access_key_id`, as the JSON document
/// CloudTrail reports in an event's `CloudTrailEvent`.
fn recorded_call(emulator: &Emulator, case: &str, event_name: &str, access_key_id: &str) -> Value {
    let records: Vec<Value> = emulator
        .recorded_named(event_name)
        .into_iter()
        .filter(|record| {
            record
                .pointer("/userIdentity/accessKeyId")
                .and_then(Value::as_str)
                == Some(access_key_id)
        })
        .collect();
    assert_eq!(
        records.len(),
        1,
        "case {case:?}: exactly one {event_name} was made with this credential, got {records:?}"
    );
    records
        .into_iter()
        .next()
        .expect("the one record of this credential's call")
}

/// The web-identity federation a record names, or `None` for a record that names none.
fn federation(record: &Value) -> Option<&Value> {
    record.pointer("/userIdentity/sessionContext/webIdFederationData")
}

/// The value of the Cognito Identity provider's `claim` among a federation's attributes.
fn attribute<'a>(federation: &'a Value, case: &str, claim: &str) -> &'a str {
    let key = claim_key(claim);
    federation
        .pointer(&format!("/attributes/{key}"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the federation carries {key}, got {federation}")
        })
}

/// The authentication methods a federation's `:amr` attribute carries, sorted.
///
/// There is one string per attribute key, so the multi-valued claim is the JSON array that
/// one string holds; the methods are compared as a SET, since what the claim states is which
/// methods the exchange was made under and not an order among them.
fn authentication_methods(federation: &Value, case: &str) -> Vec<String> {
    let raw = attribute(federation, case, "amr");
    let parsed: Value = serde_json::from_str(raw).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the {} attribute carries the claim's JSON array ({error}), got \
             {raw:?}",
            claim_key("amr")
        )
    });
    let values = parsed.as_array().cloned().unwrap_or_else(|| {
        panic!("case {case:?}: the amr claim is a JSON array of methods, got {raw:?}")
    });
    let mut methods: Vec<String> = values
        .iter()
        .filter_map(|method| method.as_str().map(str::to_string))
        .collect();
    methods.sort();
    methods
}

/// One row: the logins the exchange presents, and the authentication methods that makes it.
struct Row {
    case: &'static str,
    logins: Option<Value>,
    methods: Vec<String>,
}

/// RULE: every record of a call made with a vended session names the web identity the
/// session was federated from — the Cognito Identity provider, and the pool, the identity and
/// the authentication methods of the exchange that minted it — whichever providers
/// authenticated that identity; a session no such exchange minted carries no such member.
#[tokio::test]
async fn a_vended_sessions_records_name_the_web_identity_it_was_federated_from() {
    let emulator = Emulator::new();
    let pool_id = emulator
        .pool_with_providers("vended-federation-record", &[FACEBOOK, GOOGLE])
        .await;
    let authenticated = emulator.seed_role("federation-auth", Some(trust_policy(&pool_id)));
    let unauthenticated = emulator.seed_role("federation-guest", Some(trust_policy(&pool_id)));
    emulator
        .ok(
            "SetIdentityPoolRoles",
            &json!({
                "IdentityPoolId": &pool_id,
                "Roles": {
                    "authenticated": &authenticated,
                    "unauthenticated": &unauthenticated,
                },
            }),
        )
        .await;

    let rows = vec![
        Row {
            // A vend presenting no login at all is the unauthenticated exchange, so the one
            // method it was made under is that.
            case: "a guest of the pool: no login at all",
            logins: None,
            methods: vec![UNAUTHENTICATED.to_string()],
        },
        Row {
            // An authenticated exchange names `authenticated`, the service that performed the
            // exchange, and the provider that authenticated the user.
            case: "one public provider authenticated the identity",
            logins: Some(json!({FACEBOOK: "facebook-user-of-one-provider"})),
            methods: vec![
                AUTHENTICATED.to_string(),
                COGNITO_PROVIDER.to_string(),
                FACEBOOK.to_string(),
            ],
        },
        Row {
            // Two providers authenticated the identity, so both are among the methods: the
            // claim states every one of them, not just the first.
            case: "two public providers authenticated the identity",
            logins: Some(json!({
                FACEBOOK: "facebook-user-of-two-providers",
                GOOGLE: "google-user-of-two-providers",
            })),
            methods: vec![
                AUTHENTICATED.to_string(),
                COGNITO_PROVIDER.to_string(),
                FACEBOOK.to_string(),
                GOOGLE.to_string(),
            ],
        },
    ];

    for row in &rows {
        let case = row.case;
        let identity_id = emulator.identity(&pool_id, row.logins.clone()).await;
        let mut request = json!({"IdentityId": &identity_id});
        if let Some(logins) = &row.logins {
            request["Logins"] = logins.clone();
        }
        let issued = emulator.ok("GetCredentialsForIdentity", &request).await;
        let (access_key_id, _) = vended(&issued);

        // A call made WITH the vended credential, served and recorded by the token service
        // beside this one on the same engine.
        let (status, reported) = emulator.caller_identity(access_key_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetCallerIdentity under the vended credential expected 200, got \
             {status} with {reported}"
        );
        let session_arn = element(&reported, "Arn");
        let record = recorded_call(&emulator, case, "GetCallerIdentity", access_key_id);
        assert_eq!(
            record
                .pointer("/userIdentity/arn")
                .and_then(Value::as_str),
            Some(session_arn.as_str()),
            "case {case:?}: the record names the session the call was made with, got {record}"
        );

        let federated = federation(&record).unwrap_or_else(|| {
            panic!(
                "case {case:?}: a session an identity pool vended was federated from a web \
                 identity, so its call's record carries webIdFederationData, got {record}"
            )
        });
        assert_eq!(
            federated.get("federatedProvider"),
            Some(&json!(COGNITO_PROVIDER)),
            "case {case:?}: expected the exchanged token's issuer {COGNITO_PROVIDER}, got \
             {federated}"
        );
        let keys: Vec<String> = federated["attributes"]
            .as_object()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the federation carries its attributes map, got {federated}")
            })
            .keys()
            .cloned()
            .collect();
        let mut sorted_keys = keys.clone();
        sorted_keys.sort();
        let mut expected_keys = vec![claim_key("amr"), claim_key("aud"), claim_key("sub")];
        expected_keys.sort();
        assert_eq!(
            sorted_keys, expected_keys,
            "case {case:?}: expected the exchange's claims {expected_keys:?}, got {keys:?}"
        );
        let audience = attribute(federated, case, "aud");
        assert_eq!(
            audience, pool_id,
            "case {case:?}: expected the pool the credentials were vended for ({pool_id}), got \
             {audience}"
        );
        let subject = attribute(federated, case, "sub");
        assert_eq!(
            subject, identity_id,
            "case {case:?}: expected the identity the credentials were vended to \
             ({identity_id}), got {subject}"
        );
        let mut expected_methods = row.methods.clone();
        expected_methods.sort();
        let methods = authentication_methods(federated, case);
        assert_eq!(
            methods, expected_methods,
            "case {case:?}: expected the exchange's authentication methods \
             {expected_methods:?}, got {methods:?}"
        );
    }

    // The contrast: the credentials a plain `sts:AssumeRole` hands back were exchanged for no
    // web identity token at all, so the records of calls made with them carry the session
    // block WITHOUT the member — which is what separates the two in event history.
    let case = "a plainly assumed session";
    let plain_role_arn = emulator.seed_role("federation-plain", Some(account_trust_policy()));
    let encoded_role_arn = form_encode(&plain_role_arn);
    let (status, assumed) = emulator
        .dispatch(signed_sts_request(format!(
            "Action=AssumeRole&Version={STS_API_VERSION}&RoleArn={encoded_role_arn}\
             &RoleSessionName=plain-session"
        )))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AssumeRole must succeed, got {status} with {assumed}"
    );
    let plain_key_id = element(&assumed, "AccessKeyId");
    let (status, reported) = emulator.caller_identity(&plain_key_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCallerIdentity under the assumed credential expected 200, got \
         {status} with {reported}"
    );
    let record = recorded_call(&emulator, case, "GetCallerIdentity", &plain_key_id);
    assert_eq!(
        record
            .pointer("/userIdentity/sessionContext/sessionIssuer/arn")
            .and_then(Value::as_str),
        Some(plain_role_arn.as_str()),
        "case {case:?}: the record names the role the session is of, got {record}"
    );
    assert_eq!(
        federation(&record),
        None,
        "case {case:?}: no web identity federated this session, so its record carries no such \
         member, got {record}"
    );
}
