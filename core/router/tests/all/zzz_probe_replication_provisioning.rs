// SPDX-License-Identifier: CC0-1.0

//! The PROVISIONING a replication sequence depends on, on the assembled, AUTHENTICATING
//! emulator: a role is usable the moment IAM creates it, and the copies a rule calls for are
//! made without a settling wait.
//!
//! The RULE under test: **an IAM role takes effect when it is created — a session of it minted
//! by `sts:AssumeRole` signs a request that is served on the FIRST attempt, judged by the
//! permissions in force on that role and nothing else — and Amazon S3's replication acts as
//! that same just-created role at once: the first read after a write a rule covers already
//! finds the replica at the destination the rule names, and the source version reports its
//! settled `ReplicationStatus` as soon as the asynchronous span of the replication has passed,
//! with no retry and no backoff anywhere in the sequence.** Sources: "the Identity and Access
//! Management (IAM) role that Amazon S3 assumes when replicating objects"
//! (`ReplicationConfiguration$Role`), "Amazon S3 replicates objects asynchronously"
//! (`PutBucketReplication`), and `HeadObjectOutput$ReplicationStatus` for what the source and
//! the copy report.
//!
//! Only the assembled router can pin this: the role and its grant are IAM's, the session is
//! minted by STS, the copies are S3's, and every call below — including the one signed for the
//! minted session, with its `x-amz-security-token` — is made against a router that VERIFIES
//! request signatures, which is how the emulator serves traffic. Where this leaves off, the
//! ROUTING the rules decide is pinned by
//! `s3_replication_prefix_rules_route_each_object_by_its_filter`.
//!
//! The rows span what the readiness is read over: three reads of the source bucket the role's
//! own grant allows, each answered by the service on the FIRST attempt — a configuration the
//! bucket carries, a listing of it, and a subresource it carries nothing for, which answers
//! that subresource's own not-found — so what the session meets is the service's own answer
//! rather than a credential that is not yet usable.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_emulator_router::{build_router, InMemoryEngine};
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The role this suite creates and uses at once.
const ROLE_NAME: &str = "xsvc-replication-readiness-role";

/// The bucket written to, and the destination its one rule names.
const SOURCE: &str = "xsvc-replication-readiness-source";
/// See [`SOURCE`].
const DESTINATION: &str = "xsvc-replication-readiness-destination";

/// The prefix the rule filters on, the key written under it and the bytes it carries.
const PREFIX: &str = "feed/";
/// See [`PREFIX`].
const KEY: &str = "feed/first.txt";
/// See [`PREFIX`].
const BODY: &str = "the bytes a just-created role copies";

/// The `ReplicationRule$Status` and `VersioningConfiguration$Status` both buckets carry.
const ENABLED: &str = "Enabled";

/// The header a read reports a version's replication outcome in.
const STATUS_HEADER: &str = "x-amz-replication-status";

/// The status a source version reports while its copies are still in flight, the one it
/// settles on here, and the one the copy carries.
const PENDING: &str = "PENDING";
/// See [`PENDING`].
const COMPLETED: &str = "COMPLETED";
/// See [`PENDING`].
const REPLICA: &str = "REPLICA";

/// How long the settled status is waited FOR, and how often to look again meanwhile.
///
/// A generous ceiling on an asynchronous outcome rather than a measurement of one: what is
/// waited for is the CONDITION, and nothing here asserts how long the span was.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
/// See [`SETTLE_DEADLINE`].
const SETTLE_POLL: Duration = Duration::from_millis(25);

/// What one call answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: String,
}

impl Answer {
    /// One response header, as text.
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }
}

/// The emulator this suite drives, and the credential a call is signed with: either the pair
/// this process publishes once request authentication is on, or a session STS minted.
struct Emulator {
    router: MultiServiceRouter,
    key_id: String,
    secret: String,
}

/// A credential a request is signed for: the account's own, or a minted session's.
struct Signer {
    key_id: String,
    secret: String,
    token: Option<String>,
}

impl Emulator {
    /// The whole emulator over one engine, serving as it serves traffic — request
    /// authentication ON, so every signature below is verified.
    fn start() -> Self {
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let mut router = build_router(engine);
        router.set_request_authentication(true);
        let published = ::emulator_server::SigV4Authenticator::minted_credentials()
            .expect("turning authentication on publishes this process's keys");
        Self {
            router,
            key_id: published.access_key_id.clone(),
            secret: published.secret_access_key.clone(),
        }
    }

    /// The account's own credential, which this suite's provisioning calls are signed with.
    fn account(&self) -> Signer {
        Signer {
            key_id: self.key_id.clone(),
            secret: self.secret.clone(),
            token: None,
        }
    }

    /// Sign `request` for `signing_name` in [`REGION`] as `signer`, in the `Authorization`
    /// header an SDK request carries (and, for a session, its `x-amz-security-token`).
    fn signed(
        &self,
        mut request: http::Request<Vec<u8>>,
        signing_name: &str,
        signer: &Signer,
    ) -> http::Request<Vec<u8>> {
        let identity = Credentials::new(
            &signer.key_id,
            &signer.secret,
            signer.token.clone(),
            None,
            "test",
        )
        .into();
        let params = SigningParams::builder()
            .identity(&identity)
            .region(REGION)
            .name(signing_name)
            .time(SystemTime::now())
            .settings(SigningSettings::default())
            .build()
            .expect("the signing parameters are complete")
            .into();
        let (method, uri) = (request.method().to_string(), request.uri().to_string());
        let headers: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().expect("a text header").to_string(),
                )
            })
            .collect();
        let signable = SignableRequest::new(
            &method,
            &uri,
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::Bytes(request.body()),
        )
        .expect("the request is signable");
        let (instructions, _) = sign(signable, &params)
            .expect("the request signs")
            .into_parts();
        instructions.apply_to_request_http1x(&mut request);
        request
    }

    /// Dispatch one signed request as it arrives on the wire. The host is the one a client of
    /// `signing` addresses: the Region's endpoint for Amazon S3, and the global one for the
    /// two identity services, which publish no regional host.
    async fn send(
        &self,
        method: &str,
        signing: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
        signer: &Signer,
    ) -> Answer {
        let host = match signing {
            "s3" => format!("s3.{REGION}.amazonaws.com"),
            other => format!("{other}.amazonaws.com"),
        };
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let built = builder
            .body(body.as_bytes().to_vec())
            .expect("a well-formed request");
        let (parts, payload) = self.signed(built, signing, signer).into_parts();
        let response = self
            .router
            .dispatch(http::Request::from_parts(
                parts,
                bytes::Bytes::from(payload),
            ))
            .await;
        let (parts, answered) = response.into_parts();
        Answer {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: String::from_utf8_lossy(&answered).into_owned(),
        }
    }

    /// One Amazon S3 REST call, path-style as the emulator serves it, signed as `signer`.
    async fn s3_as(&self, method: &str, path: &str, body: &str, signer: &Signer) -> Answer {
        self.send(method, "s3", path, &[], body, signer).await
    }

    /// One Amazon S3 call made as the account itself.
    async fn s3(&self, method: &str, path: &str, body: &str) -> Answer {
        self.s3_as(method, path, body, &self.account()).await
    }

    /// One `awsQuery` call to `service`, as the account itself.
    async fn aws_query(
        &self,
        service: &str,
        version: &str,
        action: &str,
        members: &[(&str, &str)],
    ) -> Answer {
        let mut body = format!("Action={action}&Version={version}");
        for (name, value) in members {
            body.push('&');
            body.push_str(&form_encode(name));
            body.push('=');
            body.push_str(&form_encode(value));
        }
        self.send(
            "POST",
            service,
            "/",
            &[("content-type", "application/x-www-form-urlencoded")],
            &body,
            &self.account(),
        )
        .await
    }
}

/// The ARN of the role [`ROLE_NAME`] in this emulator's account.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/{ROLE_NAME}",
        engine::emulator_account_id()
    )
}

/// The trust document the role carries: Amazon S3's own service principal, which is what lets
/// the replication assume it, beside the account root, which is what lets a client of this
/// account mint a session of it.
fn trust_document() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Principal": {"Service": "s3.amazonaws.com"},
                "Action": "sts:AssumeRole",
            },
            {
                "Effect": "Allow",
                "Principal": {
                    "AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id()),
                },
                "Action": "sts:AssumeRole",
            },
        ],
    })
    .to_string()
}

/// The grant in force on the role: the bucket-level reads and the version reads replication
/// makes at the SOURCE, and the replica writes it makes at the DESTINATION — the actions the
/// Amazon S3 User Guide's replication role policy names (*Setting up permissions for
/// replication*).
fn grant_document() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Action": [
                    "s3:GetReplicationConfiguration",
                    "s3:GetBucketVersioning",
                    "s3:ListBucket",
                ],
                "Resource": format!("arn:aws:s3:::{SOURCE}"),
            },
            {
                "Effect": "Allow",
                "Action": ["s3:GetObjectVersionForReplication", "s3:GetObjectVersionAcl"],
                "Resource": format!("arn:aws:s3:::{SOURCE}/*"),
            },
            {
                "Effect": "Allow",
                "Action": ["s3:ReplicateObject", "s3:ReplicateDelete"],
                "Resource": format!("arn:aws:s3:::{DESTINATION}/*"),
            },
        ],
    })
}

/// One read the minted session makes: the path it addresses and the status the service answers
/// it with — which is the service's own answer about the resource, and never a refusal of the
/// credential.
struct Read {
    case: &'static str,
    path: String,
    answered: u16,
}

/// RULE: a just-created role is usable at once — a session of it is served on the first signed
/// request, judged by the role's own grant — and the replication it authorizes copies the write
/// without a settling wait: the replica is there on the first read, and the source version
/// settles on `COMPLETED`.
#[tokio::test]
async fn a_just_created_replication_role_is_usable_on_the_first_call() {
    let emulator = Emulator::start();

    let trust = trust_document();
    let created = emulator
        .aws_query(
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
        created.status, 200,
        "setup: creating the role must succeed, got {} with {}",
        created.status, created.body
    );
    let grant = grant_document().to_string();
    let granted = emulator
        .aws_query(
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
        granted.status, 200,
        "setup: embedding the grant must succeed, got {} with {}",
        granted.status, granted.body
    );

    for bucket in [SOURCE, DESTINATION] {
        let made = emulator.s3("PUT", &format!("/{bucket}"), "").await;
        assert_eq!(
            made.status, 200,
            "setup: the bucket {bucket:?} must be created, got {} with {}",
            made.status, made.body
        );
        let versioned = emulator
            .s3(
                "PUT",
                &format!("/{bucket}?versioning"),
                &format!(
                    "<VersioningConfiguration><Status>{ENABLED}</Status>\
                     </VersioningConfiguration>"
                ),
            )
            .await;
        assert_eq!(
            versioned.status, 200,
            "setup: versioning must be enabled on {bucket:?}, got {} with {}",
            versioned.status, versioned.body
        );
    }

    // The role is assumed as soon as it exists: ONE call, no retry.
    let arn = role_arn();
    let minted = emulator
        .aws_query(
            "sts",
            "2011-06-15",
            "AssumeRole",
            &[("RoleArn", &arn), ("RoleSessionName", "readiness")],
        )
        .await;
    assert_eq!(
        minted.status, 200,
        "a role must be assumable the moment it is created, got {} with {}",
        minted.status, minted.body
    );
    let session = Signer {
        key_id: element(&minted.body, "AccessKeyId"),
        secret: element(&minted.body, "SecretAccessKey"),
        token: Some(element(&minted.body, "SessionToken")),
    };

    // And the session's FIRST signed request is answered by the service, each read the role's
    // grant allows getting the answer the resource itself has.
    let reads = [
        Read {
            case: "the source bucket's versioning",
            path: format!("/{SOURCE}?versioning"),
            answered: 200,
        },
        // The bucket carries no replication configuration yet, so this read answers that
        // subresource's own not-found rather than anything about the credential.
        Read {
            case: "the source bucket's replication configuration, which it carries none of",
            path: format!("/{SOURCE}?replication"),
            answered: 404,
        },
        Read {
            case: "a listing of the source bucket",
            path: format!("/{SOURCE}?list-type=2"),
            answered: 200,
        },
    ];
    for read in &reads {
        let served = emulator.s3_as("GET", &read.path, "", &session).await;
        assert_eq!(
            served.status, read.answered,
            "case {:?}: the first request signed for a just-minted session must be answered by \
             the service, expected {} and got {} with {}",
            read.case, read.answered, served.status, served.body
        );
    }

    // The configuration names the same just-created role, and is accepted at once.
    let configuration = format!(
        "<ReplicationConfiguration><Role>{arn}</Role>\
         <Rule><ID>feed</ID><Priority>1</Priority><Status>{ENABLED}</Status>\
         <Filter><Prefix>{PREFIX}</Prefix></Filter>\
         <DeleteMarkerReplication><Status>Disabled</Status></DeleteMarkerReplication>\
         <Destination><Bucket>arn:aws:s3:::{DESTINATION}</Bucket></Destination></Rule>\
         </ReplicationConfiguration>"
    );
    let stored = emulator
        .s3("PUT", &format!("/{SOURCE}?replication"), &configuration)
        .await;
    assert_eq!(
        stored.status, 200,
        "a configuration naming a just-created role must be accepted, got {} with {}",
        stored.status, stored.body
    );

    let written = emulator.s3("PUT", &format!("/{SOURCE}/{KEY}"), BODY).await;
    assert_eq!(
        written.status, 200,
        "the write must be accepted, got {} with {}",
        written.status, written.body
    );
    let version_id = written
        .header("x-amz-version-id")
        .expect("a versioned write reports a version id");

    // The copy is there on the FIRST read after the write: nothing has to be waited for to
    // find the replica, and it carries the source's bytes and version id.
    let copied = emulator
        .s3("GET", &format!("/{DESTINATION}/{KEY}"), "")
        .await;
    assert_eq!(
        copied.status, 200,
        "the replica must be there on the first read after the write, got {} with {}",
        copied.status, copied.body
    );
    assert_eq!(
        copied.body, BODY,
        "the replica must carry the source's bytes, got {:?}",
        copied.body
    );
    assert_eq!(
        copied.header(STATUS_HEADER).as_deref(),
        Some(REPLICA),
        "the replica must report {REPLICA:?}, got {:?}",
        copied.header(STATUS_HEADER)
    );
    assert_eq!(
        copied.header("x-amz-version-id").as_deref(),
        Some(version_id.as_str()),
        "the replica must keep the source's version id {version_id:?}, got {:?}",
        copied.header("x-amz-version-id")
    );

    // And the source version settles on COMPLETED, waited for as a condition.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let settled = loop {
        let read = emulator.s3("HEAD", &format!("/{SOURCE}/{KEY}"), "").await;
        assert_eq!(
            read.status, 200,
            "the source version must read back, got {} with {}",
            read.status, read.body
        );
        let reported = read
            .header(STATUS_HEADER)
            .expect("a version a replication rule covers reports its replication status");
        if reported != PENDING {
            break reported;
        }
        assert!(
            Instant::now() < deadline,
            "expected the replication to settle, got {PENDING:?} still"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    };
    assert_eq!(
        settled, COMPLETED,
        "expected the source version to settle on {COMPLETED:?} under the role's grant, got \
         {settled:?}"
    );

    // The configuration is still the one submitted, read back through its own getter.
    let reported = emulator
        .s3("GET", &format!("/{SOURCE}?replication"), "")
        .await;
    assert_eq!(
        opt_element(&reported.body, "Role").as_deref(),
        Some(arn.as_str()),
        "expected the stored configuration to name {arn:?}, got {}",
        reported.body
    );
}
