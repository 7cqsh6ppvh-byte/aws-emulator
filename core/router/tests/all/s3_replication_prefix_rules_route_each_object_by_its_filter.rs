// SPDX-License-Identifier: CC0-1.0

//! S3 replication with TWO disjoint-prefix rules, on the ASSEMBLED emulator: each written
//! object reaches the destination ITS OWN prefix rule names, and no other.
//!
//! RULE: a replication rule applies to the objects its filter selects — "the `Filter` …
//! `Prefix`" is the "object key name prefix that identifies the subset of objects to which the
//! rule applies" (`ReplicationRuleFilter$Prefix`) — so a configuration carrying two Enabled
//! rules with DISJOINT prefixes copies an object only to the destination of the rule whose
//! prefix it carries. `Priority` orders rules "when there are multiple rules that identify the
//! same object" (`ReplicationRule$Priority`), which disjoint prefixes never are, so the
//! priority values a configuration states change nothing about where an object is copied: they
//! are recorded and read back as submitted. The source version settles on `COMPLETED` once its
//! copies are made and the copy carries `REPLICA` with the source's bytes
//! (`s3#ReplicationStatus`), and the destination the object's rule does NOT name holds nothing
//! for that key at all.
//!
//! The rows differ along what the rule generalises over: WHICH rule covers the key (each of
//! the two prefixes in turn), and WHICH priority its rule carries — the second round repeats
//! the writes with the two `Priority` values SWAPPED, so the routing is pinned to the filter
//! and not to the ordering.
//!
//! Beside the routing, the READINESS the sequence depends on — a role usable the moment IAM
//! creates it, and copies made without a settling wait — is pinned by
//! `zzz_probe_replication_provisioning`, which drives it on an AUTHENTICATING router; this
//! suite states the routing rule alone.
//!
//! Two crates have to agree for this to hold (IAM holds the role and the grant, S3 resolves
//! that role per write and performs the copies), so the suite lives here and drives the
//! emulator as it is assembled. Every call goes over the wire.//!
//! What the single-rule, whole-bucket form of the same rule asserts is left to
//! `s3_replication_under_its_configured_role`, which owns it.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, opt_element};

/// The Region every request here is signed for, and so the endpoint it addresses.
const REGION: &str = "us-east-1";

/// The service principal a replication role's trust policy has to admit for S3 to assume it.
const S3_SERVICE_PRINCIPAL: &str = "s3.amazonaws.com";

/// The role the configuration replicates under.
const ROLE_NAME: &str = "xsvc-prefix-replication-role";

/// The source bucket, and the two destinations its two rules name.
const SOURCE: &str = "xsvc-prefix-replication-source";
/// See [`SOURCE`].
const EAST: &str = "xsvc-prefix-replication-east";
/// See [`SOURCE`].
const WEST: &str = "xsvc-prefix-replication-west";

/// The prefix each rule filters on, and the id it carries.
const EAST_PREFIX: &str = "east/";
/// See [`EAST_PREFIX`].
const WEST_PREFIX: &str = "west/";
/// See [`EAST_PREFIX`].
const EAST_RULE: &str = "east-feed";
/// See [`EAST_PREFIX`].
const WEST_RULE: &str = "west-feed";

/// The bytes every write carries.
const BODY: &str = "the bytes a prefix rule routes";

/// The `ReplicationRule$Status` of a rule that replicates, which is also the
/// `VersioningConfiguration$Status` all three buckets are created with.
const ENABLED: &str = "Enabled";

/// The header a read reports a version's replication outcome in
/// (`HeadObjectOutput$ReplicationStatus`).
const STATUS_HEADER: &str = "x-amz-replication-status";

/// The status a source version reports while its replication is still in flight, and the two
/// it can settle on.
const PENDING: &str = "PENDING";
/// See [`PENDING`].
const COMPLETED: &str = "COMPLETED";
/// The status the COPY carries in the destination bucket.
const REPLICA: &str = "REPLICA";

/// How long a settled status is waited FOR before the wait is called a failure, and how often
/// to look again meanwhile.
///
/// The deadline is a generous ceiling on an asynchronous outcome rather than a measurement of
/// one: "Amazon S3 replicates objects asynchronously" (`PutBucketReplication`), so what is
/// waited for is the CONDITION and nothing here asserts how long the span was.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
/// See [`SETTLE_DEADLINE`].
const SETTLE_POLL: Duration = Duration::from_millis(25);

/// The emulator as it is ASSEMBLED, on one engine, so S3's own hops to IAM and STS are
/// answered by the records this suite wrote through their APIs.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` — which is what
/// routes the request — for the access key id `key_id`. The signature is never checked:
/// request authentication is off, and the key id is what says WHO the request speaks for.
fn authorization(service: &str, key_id: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={key_id}/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// The access key id of the emulator's own published credential, which the account's calls
/// here are made with.
const ACCOUNT_KEY_ID: &str = "AKIDTESTACCOUNT";

/// One awsQuery call to `service`, answered with the HTTP status and the XML body.
async fn aws_query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{service}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service, ACCOUNT_KEY_ID))
        .body(Bytes::from(body))
        .expect("a well-formed query request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One request against S3's REST surface, path-style, made as the account itself, as its
/// status, its headers and its body.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, http::HeaderMap, String) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("s3", ACCOUNT_KEY_ID))
        .header("content-type", "application/octet-stream")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed S3 request");
    let response = router.dispatch(request).await;
    let (parts, answered) = response.into_parts();
    (
        parts.status.as_u16(),
        parts.headers,
        String::from_utf8_lossy(&answered).into_owned(),
    )
}

/// One response header, as text.
fn header(headers: &http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

/// The ARN of the role [`ROLE_NAME`] in this emulator's account.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/{ROLE_NAME}",
        engine::emulator_account_id()
    )
}

/// The trust document the replication role carries: S3's own service principal, which is what
/// lets the replication assume it.
fn trust_document() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": S3_SERVICE_PRINCIPAL},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// One statement: `effect` for `actions` on `resources`.
fn statement(effect: &str, actions: Value, resources: Value) -> Value {
    json!({"Effect": effect, "Action": actions, "Resource": resources})
}

/// The grant in force on the role: the bucket-level and version-level reads replication makes
/// at the SOURCE, and the replica writes it makes at each DESTINATION — the actions the Amazon
/// S3 User Guide's replication role policy names (*Setting up permissions for replication*).
fn grant_document() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            statement(
                "Allow",
                json!([
                    "s3:GetReplicationConfiguration",
                    "s3:GetBucketVersioning",
                    "s3:ListBucket",
                ]),
                json!(format!("arn:aws:s3:::{SOURCE}")),
            ),
            statement(
                "Allow",
                json!(["s3:GetObjectVersionForReplication", "s3:GetObjectVersionAcl"]),
                json!(format!("arn:aws:s3:::{SOURCE}/*")),
            ),
            statement(
                "Allow",
                json!(["s3:ReplicateObject", "s3:ReplicateDelete"]),
                json!([
                    format!("arn:aws:s3:::{EAST}/*"),
                    format!("arn:aws:s3:::{WEST}/*"),
                ]),
            ),
        ],
    })
    .to_string()
}

/// Create the role through IAM's own `CreateRole` and embed the grant with `PutRolePolicy`.
async fn create_role(router: &MultiServiceRouter) {
    let trust = trust_document();
    let (status, body) = aws_query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", ROLE_NAME),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: creating the replication role must succeed, got {status} with {body}"
    );
    let grant = grant_document();
    let (status, body) = aws_query(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", ROLE_NAME),
            ("PolicyName", "replication"),
            ("PolicyDocument", &grant),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: embedding the replication grant must succeed, got {status} with {body}"
    );
}

/// A bucket with versioning enabled — the state a replication configuration requires of the
/// source and of every destination.
async fn versioned_bucket(router: &MultiServiceRouter, name: &str) {
    let (status, _, body) = s3(router, "PUT", &format!("/{name}"), "").await;
    assert_eq!(
        status, 200,
        "setup: the bucket {name:?} must be created, got {status} with {body}"
    );
    let (status, _, body) = s3(
        router,
        "PUT",
        &format!("/{name}?versioning"),
        &format!("<VersioningConfiguration><Status>{ENABLED}</Status></VersioningConfiguration>"),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: versioning must be enabled on {name:?}, got {status} with {body}"
    );
}

/// `PUT /<source>?replication` — the two disjoint-prefix rules, each at the priority the round
/// gives it — then `GET /<source>?replication`, which must report the ids, the prefixes, the
/// destinations and the PRIORITIES exactly as submitted.
async fn configure_replication(
    router: &MultiServiceRouter,
    case: &str,
    east_priority: u32,
    west_priority: u32,
) {
    let rule = |id: &str, priority: u32, prefix: &str, destination: &str| {
        format!(
            "<Rule><ID>{id}</ID><Priority>{priority}</Priority><Status>{ENABLED}</Status>\
             <Filter><Prefix>{prefix}</Prefix></Filter>\
             <DeleteMarkerReplication><Status>Disabled</Status></DeleteMarkerReplication>\
             <Destination><Bucket>arn:aws:s3:::{destination}</Bucket></Destination></Rule>"
        )
    };
    let body = format!(
        "<ReplicationConfiguration><Role>{}</Role>{}{}</ReplicationConfiguration>",
        role_arn(),
        rule(EAST_RULE, east_priority, EAST_PREFIX, EAST),
        rule(WEST_RULE, west_priority, WEST_PREFIX, WEST),
    );
    let (status, _, answered) = s3(router, "PUT", &format!("/{SOURCE}?replication"), &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the two-rule configuration must be accepted, got {status} with \
         {answered}"
    );

    let (status, _, reported) = s3(router, "GET", &format!("/{SOURCE}?replication"), "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: the configuration must be reported back, got {status} with {reported}"
    );
    assert_eq!(
        opt_element(&reported, "Role").as_deref(),
        Some(role_arn().as_str()),
        "case {case:?}: expected the stored role {:?}, got {reported}",
        role_arn()
    );
    assert_eq!(
        elements(&reported, "ID"),
        vec![EAST_RULE.to_string(), WEST_RULE.to_string()],
        "case {case:?}: expected both rules reported in the order submitted, got {reported}"
    );
    assert_eq!(
        elements(&reported, "Priority"),
        vec![east_priority.to_string(), west_priority.to_string()],
        "case {case:?}: expected the submitted priorities read back unchanged, got {reported}"
    );
    assert_eq!(
        elements(&reported, "Prefix"),
        vec![EAST_PREFIX.to_string(), WEST_PREFIX.to_string()],
        "case {case:?}: expected each rule's own prefix read back, got {reported}"
    );
}

/// The `x-amz-replication-status` the source version at `key` SETTLES on: `HeadObject` is
/// looked at again until it reports something other than [`PENDING`], or until
/// [`SETTLE_DEADLINE`] has passed with nothing settled.
async fn settled_status(router: &MultiServiceRouter, case: &str, key: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, headers, body) = s3(router, "HEAD", &format!("/{SOURCE}/{key}"), "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: the source version {key:?} must read back, got {status} with {body}"
        );
        let reported = header(&headers, STATUS_HEADER).unwrap_or_else(|| {
            panic!(
                "case {case:?}: a version a replication rule covers must report \
                 {STATUS_HEADER}, got headers {headers:?}"
            )
        });
        if reported != PENDING {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the replication of {key:?} to settle, got {PENDING:?} still"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// Every key a destination bucket holds, as `ListObjectsV2` reports them.
async fn keys_of(router: &MultiServiceRouter, case: &str, bucket: &str) -> BTreeSet<String> {
    let (status, _, listed) = s3(router, "GET", &format!("/{bucket}?list-type=2"), "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: listing {bucket:?} must succeed, got {status} with {listed}"
    );
    elements(&listed, "Key").into_iter().collect()
}

/// One write of the round: the key, the destination its prefix rule names, and the one it must
/// never reach.
struct Row {
    case: &'static str,
    key: &'static str,
    destination: &'static str,
    other: &'static str,
}

/// RULE: with two Enabled rules whose prefixes are disjoint, a written object is copied to the
/// destination of the rule whose prefix it carries and to no other, whatever the two rules'
/// `Priority` values are — and the priorities are read back exactly as submitted.
#[tokio::test]
async fn disjoint_prefix_rules_route_each_object_by_its_own_filter_whatever_the_priority() {
    let router = build_router();
    create_role(&router).await;
    for bucket in [SOURCE, EAST, WEST] {
        versioned_bucket(&router, bucket).await;
    }

    // Two rounds over the same two rules, differing ONLY in which rule carries the higher
    // priority, so what decides the routing is each object's own filter.
    let rounds: &[(&str, u32, u32, &[Row])] = &[
        (
            "east-feed at priority 1 and west-feed at 2",
            1,
            2,
            &[
                Row {
                    case: "a key under the east prefix",
                    key: "east/first.txt",
                    destination: EAST,
                    other: WEST,
                },
                Row {
                    case: "a key under the west prefix",
                    key: "west/first.txt",
                    destination: WEST,
                    other: EAST,
                },
            ],
        ),
        (
            "the same two rules with their priorities swapped",
            2,
            1,
            &[
                Row {
                    case: "a key under the east prefix, east-feed now the lower priority",
                    key: "east/second.txt",
                    destination: EAST,
                    other: WEST,
                },
                Row {
                    case: "a key under the west prefix, west-feed now the higher priority",
                    key: "west/second.txt",
                    destination: WEST,
                    other: EAST,
                },
            ],
        ),
    ];

    for (round, east_priority, west_priority, writes) in rounds {
        configure_replication(&router, round, *east_priority, *west_priority).await;
        for row in *writes {
            let case = format!("{round}: {}", row.case);
            let (status, written, body) =
                s3(&router, "PUT", &format!("/{SOURCE}/{}", row.key), BODY).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the write must be accepted, got {status} with {body}"
            );
            let version_id = header(&written, "x-amz-version-id").unwrap_or_else(|| {
                panic!("case {case:?}: a versioned write must report a version id")
            });

            let settled = settled_status(&router, &case, row.key).await;
            assert_eq!(
                settled, COMPLETED,
                "case {case:?}: expected the source version to settle on {COMPLETED:?}, got \
                 {settled:?}"
            );

            let (status, headers, copied) =
                s3(&router, "GET", &format!("/{}/{}", row.destination, row.key), "").await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the copy in {:?}, got {status} with {copied}",
                row.destination
            );
            assert_eq!(
                copied, BODY,
                "case {case:?}: expected the replica to carry the source's bytes, got {copied:?}"
            );
            assert_eq!(
                header(&headers, STATUS_HEADER).as_deref(),
                Some(REPLICA),
                "case {case:?}: expected the copy in {:?} to report {REPLICA:?}, got {:?}",
                row.destination,
                header(&headers, STATUS_HEADER)
            );
            assert_eq!(
                header(&headers, "x-amz-version-id").as_deref(),
                Some(version_id.as_str()),
                "case {case:?}: expected the replica to keep the source's version id \
                 {version_id:?}, got {:?}",
                header(&headers, "x-amz-version-id")
            );

            // The destination the key's rule does NOT name holds nothing for it: the copies a
            // write calls for are all made by the time its status has settled, so a stray
            // would already be there.
            let (status, _, strayed) =
                s3(&router, "GET", &format!("/{}/{}", row.other, row.key), "").await;
            assert_eq!(
                status, 404,
                "case {case:?}: {:?} is the other rule's destination and must hold nothing for \
                 this key, got {status} with {strayed}",
                row.other
            );
        }
    }

    // And over both rounds each destination holds exactly the two keys of its own prefix.
    for (bucket, expected) in [
        (EAST, ["east/first.txt", "east/second.txt"]),
        (WEST, ["west/first.txt", "west/second.txt"]),
    ] {
        let held = keys_of(&router, "both rounds", bucket).await;
        let expected: BTreeSet<String> = expected.iter().map(|key| (*key).to_string()).collect();
        assert_eq!(
            held, expected,
            "case \"both rounds\": expected {bucket:?} to hold exactly {expected:?}, got {held:?}"
        );
    }
}
