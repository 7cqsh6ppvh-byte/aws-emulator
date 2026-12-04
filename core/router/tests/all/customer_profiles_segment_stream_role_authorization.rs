// SPDX-License-Identifier: CC0-1.0

//! The DESTINATION ROLE a Customer Profiles segment-stream association names, judged against
//! the IAM records of the account the call was made in, with Customer Profiles, IAM and
//! Amazon Kinesis mounted on ONE engine — the shape `core/router/src/lib.rs` mounts them in,
//! so the documents the decision reads are the ones IAM's own handlers wrote and the
//! destination ARN is the one Kinesis itself reports.
//!
//! RULE: a service that configures a destination it will later deliver to AS a
//! caller-supplied role resolves that role's permissions against the destination BEFORE it
//! stores anything, and refuses the call — storing nothing — when IAM answers that the role
//! does not allow every call the delivery is made of.
//! `AssociateStreamForSegmentsRequest$DestinationRoleArn` is the role "that allows Customer
//! Profiles service principal to assume the role for conducting AWS Key Management Service
//! (KMS) and Amazon Kinesis operations", and it "must grant the following Amazon Kinesis
//! permissions to deliver segment membership events to the stream: kinesis:PutRecord
//! kinesis:PutRecords kinesis:DescribeStream"
//! (`smithy_query(query="doc", shape="AssociateStreamForSegmentsRequest",
//! member="DestinationRoleArn")`), so a role withholding ANY of the three is refused
//! `AccessDeniedException` (HTTP 403) and the domain is left with no association at all —
//! which `GetStreamForSegments` then answers `ResourceNotFoundException` (HTTP 404) for.
//!
//! Only what IAM ANSWERED refuses anything: a value naming no role this account's IAM holds
//! establishes nothing about that role, so such a call is SERVED — the complement the second
//! test pins.
//!
//! SECOND RULE: "A domain can have only one associated stream at a time"
//! (`smithy_query(query="doc", shape="AssociateStreamForSegments")`), so a second association
//! made while the stored one is still publishing is refused `BadRequestException` (HTTP 400)
//! and the association the domain holds — its destination, its role and the instant it was
//! associated — is left exactly as it was. Only after `DisassociateStreamForSegments` may a
//! new association be made.
//!
//! The rows of the first table differ along what the rule generalises over: which of the
//! three actions the role's document names, whether it names them through a wildcard, which
//! resource it names (that stream, every resource, another stream), whether an explicit
//! `Deny` stands beside a blanket grant, and whether the role carries any document at all.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every call below is signed for, and so the Region every resource it makes
/// belongs to.
const REGION: &str = "us-east-1";

/// Customer Profiles' signing name, which is what routes a request to it.
const PROFILES_SIGNING_NAME: &str = "profile";

/// The `X-Amz-Target` prefix Kinesis' awsJson1_1 operations are addressed by.
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The IAM API version an awsQuery call to IAM states.
const IAM_API_VERSION: &str = "2010-05-08";

/// The three Amazon Kinesis permissions the model's `DestinationRoleArn` documentation
/// requires of a destination role, spelled out here rather than imported so a wrong constant
/// in the handler cannot make this suite pass.
const PUT_RECORD: &str = "kinesis:PutRecord";
const PUT_RECORDS: &str = "kinesis:PutRecords";
const DESCRIBE_STREAM: &str = "kinesis:DescribeStream";

/// The `EventSubscriptionState` values a stored association reports
/// (`smithy_query(query="shape", shape="EventSubscriptionState")`).
const STATE_RUNNING: &str = "RUNNING";
const STATE_STOPPED: &str = "STOPPED";

/// The service principal a destination role is trusted by, as the model's documentation names
/// the "Customer Profiles service principal".
const PROFILES_PRINCIPAL: &str = "profile.amazonaws.com";

/// The emulator these rows run against: the three services over ONE engine.
struct Emulator {
    router: MultiServiceRouter,
}

/// One HTTP answer: its status and its body.
struct Answer {
    status: u16,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature itself is not under test here; the credential scope is what routes a
    // request and carries its Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_customerprofiles_customerprofiles_20200815::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(engine),
    );
    Emulator { router }
}

impl Emulator {
    async fn send(
        &self,
        method: &str,
        uri: &str,
        signing_name: &str,
        content_type: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Answer {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("https://{signing_name}.{REGION}.amazonaws.com{uri}"))
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header("authorization", authorization)
            .header("content-type", content_type);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .router
            .dispatch(
                request
                    .body(Bytes::from(body))
                    .expect("the test request is well formed"),
            )
            .await;
        Answer {
            status: response.status().as_u16(),
            body: response.into_body().to_vec(),
        }
    }

    /// One Customer Profiles call over its restJson1 wire.
    async fn profiles(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        let payload = match body {
            Some(value) => serde_json::to_vec(&value).expect("the body serializes"),
            None => Vec::new(),
        };
        self.send(
            method,
            path,
            PROFILES_SIGNING_NAME,
            "application/json",
            &[],
            payload,
        )
        .await
    }

    /// One Amazon Kinesis call (`awsJson1_1`), answered with whatever it said.
    async fn kinesis(&self, operation: &str, body: &Value) -> Answer {
        self.send(
            "POST",
            "/",
            "kinesis",
            "application/x-amz-json-1.1",
            &[(
                "x-amz-target",
                &format!("{KINESIS_TARGET_PREFIX}.{operation}"),
            )],
            serde_json::to_vec(body).expect("the request serializes"),
        )
        .await
    }

    /// One Amazon Kinesis call that must be served, answered with its document.
    async fn kinesis_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let answer = self.kinesis(operation, body).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: Kinesis {operation} answered {} {}",
            answer.status,
            answer.text()
        );
        answer.json()
    }

    /// One awsQuery call to IAM, answered with its status and XML body.
    async fn iam(&self, action: &str, params: &[(&str, &str)]) -> (u16, String) {
        let mut body = format!("Action={action}&Version={IAM_API_VERSION}");
        for (name, value) in params {
            body.push('&');
            body.push_str(&form_encode(name));
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let answer = self
            .send(
                "POST",
                "/",
                "iam",
                "application/x-www-form-urlencoded",
                &[],
                body.into_bytes(),
            )
            .await;
        (answer.status, answer.text())
    }

    /// One awsQuery call to IAM that must be served, answered with its XML body.
    async fn iam_ok(&self, case: &str, action: &str, params: &[(&str, &str)]) -> String {
        let (status, body) = self.iam(action, params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: IAM {action} answered {status} {body}"
        );
        body
    }

    /// A Kinesis data stream called `name`, answered with the `StreamARN` Kinesis itself
    /// reports for it — the value a caller passes as `DestinationArn`.
    async fn given_stream(&self, case: &str, name: &str) -> String {
        self.kinesis_ok(
            case,
            "CreateStream",
            &json!({ "StreamName": name, "ShardCount": 1 }),
        )
        .await;
        let described = self
            .kinesis_ok(case, "DescribeStreamSummary", &json!({ "StreamName": name }))
            .await;
        described["StreamDescriptionSummary"]["StreamARN"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: DescribeStreamSummary({name}) reported no StreamARN")
            })
            .to_string()
    }

    /// A domain called `name`, created the way a client creates one.
    async fn given_domain(&self, case: &str, name: &str) {
        let answer = self
            .profiles(
                "POST",
                &format!("/domains/{name}"),
                Some(json!({ "DefaultExpirationDays": 90 })),
            )
            .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: CreateDomain({name}) answered {} {}",
            answer.status,
            answer.text()
        );
    }

    /// An IAM role called `name`, trusted by Customer Profiles, carrying `document` as its
    /// one inline permissions policy when there is one. Answered with the role ARN IAM
    /// reports.
    async fn given_role(&self, case: &str, name: &str, document: Option<&str>) -> String {
        let created = self
            .iam_ok(
                case,
                "CreateRole",
                &[
                    ("RoleName", name),
                    ("AssumeRolePolicyDocument", &assumable_trust()),
                ],
            )
            .await;
        if let Some(document) = document {
            self.iam_ok(
                case,
                "PutRolePolicy",
                &[
                    ("RoleName", name),
                    ("PolicyName", "segment-stream-delivery"),
                    ("PolicyDocument", document),
                ],
            )
            .await;
        }
        element(&created, "Arn")
    }

    /// `POST /domains/{DomainName}/segment-streams`.
    async fn associate(&self, domain: &str, destination: &str, role_arn: &str) -> Answer {
        self.profiles(
            "POST",
            &format!("/domains/{domain}/segment-streams"),
            Some(json!({ "DestinationArn": destination, "DestinationRoleArn": role_arn })),
        )
        .await
    }

    /// `GET /domains/{DomainName}/segment-streams`.
    async fn get_stream(&self, domain: &str) -> Answer {
        self.profiles("GET", &format!("/domains/{domain}/segment-streams"), None)
            .await
    }

    /// `DELETE /domains/{DomainName}/segment-streams`.
    async fn disassociate(&self, domain: &str) -> Answer {
        self.profiles("DELETE", &format!("/domains/{domain}/segment-streams"), None)
            .await
    }
}

/// The error code of a restJson1 failure body, as a client resolves it.
fn error_code(payload: &Value) -> String {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The `Message` of a failure body.
fn error_message(payload: &Value) -> String {
    payload
        .get("Message")
        .or_else(|| payload.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// A trust policy admitting the Customer Profiles service principal.
fn assumable_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": PROFILES_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// An identity-based policy over `statements`, each `(effect, actions, resource)`.
fn identity_policy(statements: &[(&str, &[&str], &str)]) -> String {
    let written: Vec<Value> = statements
        .iter()
        .map(|(effect, actions, resource)| {
            json!({ "Effect": effect, "Action": actions, "Resource": resource })
        })
        .collect();
    json!({ "Version": "2012-10-17", "Statement": written }).to_string()
}

/// The refusal a role that may not reach the destination is answered with, written out here
/// rather than borrowed from the crate so the wording itself is what the rows pin.
fn access_denied_message(role_arn: &str, destination_arn: &str) -> String {
    format!(
        "The provided role {role_arn} does not have permission to access the Kinesis Data \
         Stream {destination_arn}."
    )
}

/// Assert that a refused association left the domain with NO association, which is what
/// `GetStreamForSegments` reports 404 for.
async fn assert_no_stream(emulator: &Emulator, case: &str, domain: &str) {
    let answer = emulator.get_stream(domain).await;
    let payload = answer.json();
    assert_eq!(
        answer.status, 404,
        "case {case:?}: expected GetStreamForSegments 404 after a refused association, got {} \
         {payload}",
        answer.status
    );
    assert_eq!(
        error_code(&payload),
        "ResourceNotFoundException",
        "case {case:?}: expected the modelled absence, got {payload}"
    );
    let expected = format!("No segment event stream found for domain {domain}");
    assert_eq!(
        error_message(&payload),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        error_message(&payload)
    );
}

/// One row of the authorization table: the document the role carries, and whether the
/// association must be stored.
struct Row {
    case: &'static str,
    /// The row's own suffix: its role, its stream and its domain are all named from it, so
    /// every row is isolated from every other.
    name: &'static str,
    /// The inline permissions document the role carries, built from its own stream's ARN —
    /// `None` for a role carrying none at all.
    document: fn(&str) -> Option<String>,
    /// Whether the association must be stored.
    accepted: bool,
}

/// The rows, differing along which actions the document names, how it names them, which
/// resource it names, and whether a `Deny` stands beside a grant.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the three documented actions on that very stream",
            name: "exact",
            document: |stream| {
                Some(identity_policy(&[(
                    "Allow",
                    &[PUT_RECORD, PUT_RECORDS, DESCRIBE_STREAM],
                    stream,
                )]))
            },
            accepted: true,
        },
        Row {
            case: "every Kinesis action on that stream, through a wildcard",
            name: "wildcard-action",
            document: |stream| Some(identity_policy(&[("Allow", &["kinesis:*"], stream)])),
            accepted: true,
        },
        Row {
            case: "the three actions on every resource",
            name: "wildcard-resource",
            document: |_stream| {
                Some(identity_policy(&[(
                    "Allow",
                    &[PUT_RECORD, PUT_RECORDS, DESCRIBE_STREAM],
                    "*",
                )]))
            },
            accepted: true,
        },
        Row {
            // The recorded case: the puts are granted and the describe is not.
            case: "the puts alone, with no describe of the stream",
            name: "no-describe",
            document: |stream| {
                Some(identity_policy(&[(
                    "Allow",
                    &[PUT_RECORD, PUT_RECORDS],
                    stream,
                )]))
            },
            accepted: false,
        },
        Row {
            case: "the describe alone, with neither put",
            name: "describe-only",
            document: |stream| Some(identity_policy(&[("Allow", &[DESCRIBE_STREAM], stream)])),
            accepted: false,
        },
        Row {
            case: "one put missing from an otherwise complete grant",
            name: "no-put-records",
            document: |stream| {
                Some(identity_policy(&[(
                    "Allow",
                    &[PUT_RECORD, DESCRIBE_STREAM],
                    stream,
                )]))
            },
            accepted: false,
        },
        Row {
            case: "no permissions document at all",
            name: "no-document",
            document: |_stream| None,
            accepted: false,
        },
        Row {
            case: "the three actions on ANOTHER stream",
            name: "another-stream",
            document: |stream| {
                Some(identity_policy(&[(
                    "Allow",
                    &[PUT_RECORD, PUT_RECORDS, DESCRIBE_STREAM],
                    &format!("{stream}-somewhere-else"),
                )]))
            },
            accepted: false,
        },
        Row {
            case: "a blanket grant with the describe denied on top",
            name: "describe-denied",
            document: |stream| {
                Some(identity_policy(&[
                    ("Allow", &["kinesis:*"], "*"),
                    ("Deny", &[DESCRIBE_STREAM], stream),
                ]))
            },
            accepted: false,
        },
        Row {
            case: "a blanket grant with a put denied on top",
            name: "put-denied",
            document: |stream| {
                Some(identity_policy(&[
                    ("Allow", &["kinesis:*"], "*"),
                    ("Deny", &[PUT_RECORDS], stream),
                ]))
            },
            accepted: false,
        },
    ]
}

/// RULE: the association is stored only where IAM answers that the destination role allows
/// every one of the three documented Kinesis permissions on the destination the request
/// named; anything it withholds is refused `AccessDeniedException` (403) naming the role and
/// the stream, and the domain is left with no association.
#[tokio::test]
async fn an_association_is_stored_only_where_the_role_may_deliver_to_the_stream() {
    let emulator = emulator();

    for row in rows() {
        let case = row.case;
        let domain = format!("domain_{}", row.name.replace('-', "_"));
        let stream_arn = emulator
            .given_stream(case, &format!("stream-{}", row.name))
            .await;
        let document = (row.document)(&stream_arn);
        let role_arn = emulator
            .given_role(case, &format!("role-{}", row.name), document.as_deref())
            .await;
        emulator.given_domain(case, &domain).await;

        let answer = emulator.associate(&domain, &stream_arn, &role_arn).await;
        let payload = answer.json();
        if row.accepted {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: a role that may deliver must be accepted, got {} {}",
                answer.status,
                answer.text()
            );
            let read = emulator.get_stream(&domain).await;
            let described = read.json();
            assert_eq!(
                read.status, 200,
                "case {case:?}: expected GetStreamForSegments 200, got {} {described}",
                read.status
            );
            assert_eq!(
                described["State"].as_str(),
                Some(STATE_RUNNING),
                "case {case:?}: expected the association publishing, got {described}"
            );
            assert_eq!(
                described["DestinationArn"].as_str(),
                Some(stream_arn.as_str()),
                "case {case:?}: expected the destination the call named, got {described}"
            );
            assert_eq!(
                described["DestinationRoleArn"].as_str(),
                Some(role_arn.as_str()),
                "case {case:?}: expected the role the call named, got {described}"
            );
        } else {
            assert_eq!(
                answer.status, 403,
                "case {case:?}: expected HTTP 403, got {} {payload}",
                answer.status
            );
            assert_eq!(
                error_code(&payload),
                "AccessDeniedException",
                "case {case:?}: expected the modelled authorization refusal, got {payload}"
            );
            let expected = access_denied_message(&role_arn, &stream_arn);
            assert_eq!(
                error_message(&payload),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                error_message(&payload)
            );
            assert_no_stream(&emulator, case, &domain).await;
        }
    }
}

/// RULE: only what IAM ANSWERED refuses anything, so a value naming no role this account's
/// IAM holds establishes nothing about that role's permissions and the call is served.
///
/// The rows differ along the form such a value takes: a role nothing was created under, one
/// under a path, a name that is a prefix of a role that does exist, and a role of another
/// account — all of them well-formed `DestinationRoleArn` values
/// (`@pattern arn:aws:iam:.*:[0-9]+:`).
#[tokio::test]
async fn a_role_this_accounts_iam_holds_nothing_under_is_served() {
    let emulator = emulator();
    let account = engine::emulator_account_id();
    let case = "a role IAM holds";
    // One role IAM DOES hold, so a row naming a prefix of it names something absent rather
    // than nothing at all.
    emulator.given_role(case, "held-delivery-role", None).await;

    let rows: Vec<(&str, String)> = vec![
        (
            "a role nothing was created under",
            format!("arn:aws:iam::{account}:role/absent-delivery-role"),
        ),
        (
            "a role under a path",
            format!("arn:aws:iam::{account}:role/service-role/absent-delivery-role"),
        ),
        (
            "a name that is a prefix of a role that does exist",
            format!("arn:aws:iam::{account}:role/held-delivery"),
        ),
        (
            "a role of another account",
            "arn:aws:iam::210987654321:role/held-delivery-role".to_string(),
        ),
    ];

    for (index, (case, role_arn)) in rows.into_iter().enumerate() {
        let domain = format!("unknown_role_{index}");
        let stream_arn = emulator
            .given_stream(case, &format!("unknown-role-stream-{index}"))
            .await;
        emulator.given_domain(case, &domain).await;
        let answer = emulator.associate(&domain, &stream_arn, &role_arn).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: a role nothing is known about must not refuse the call, got {} {}",
            answer.status,
            answer.text()
        );
        let described = emulator.get_stream(&domain).await.json();
        assert_eq!(
            described["DestinationRoleArn"].as_str(),
            Some(role_arn.as_str()),
            "case {case:?}: expected the stored association to name that role, got {described}"
        );
    }
}

/// RULE: a domain holds one association at a time, so a second one made while the stored
/// association is still publishing is refused `BadRequestException` (400) and changes
/// nothing; a new one may be made only after the stored one has been disassociated.
#[tokio::test]
async fn a_second_association_is_refused_while_the_stored_one_is_publishing() {
    let emulator = emulator();
    let case = "one association at a time";
    let domain = "one_stream_at_a_time";
    let first = emulator.given_stream(case, "first-destination").await;
    let second = emulator.given_stream(case, "second-destination").await;
    // One role allowed everything on both streams, so nothing a row below is refused for is
    // the role.
    let role_arn = emulator
        .given_role(
            case,
            "both-destinations",
            Some(&identity_policy(&[(
                "Allow",
                &[PUT_RECORD, PUT_RECORDS, DESCRIBE_STREAM],
                "*",
            )])),
        )
        .await;
    emulator.given_domain(case, domain).await;

    let answer = emulator.associate(domain, &first, &role_arn).await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: the first association must be stored, got {} {}",
        answer.status,
        answer.text()
    );
    let described = emulator.get_stream(domain).await.json();
    assert_eq!(
        described["State"].as_str(),
        Some(STATE_RUNNING),
        "case {case:?}: expected the first association publishing, got {described}"
    );
    let associated_at = described["AssociatedAt"].clone();

    // Two second attempts: the same destination and role, and another destination. Both are
    // refused, and neither moves the association the domain holds.
    for (attempt, destination) in [("the same destination", &first), ("another destination", &second)]
    {
        let refused = emulator.associate(domain, destination, &role_arn).await;
        let payload = refused.json();
        assert_eq!(
            refused.status, 400,
            "case {attempt:?}: expected HTTP 400, got {} {payload}",
            refused.status
        );
        assert_eq!(
            error_code(&payload),
            "BadRequestException",
            "case {attempt:?}: expected the modelled input refusal, got {payload}"
        );
        assert_eq!(
            error_message(&payload),
            "Domain already has an active stream association",
            "case {attempt:?}: expected the service's fixed sentence, got {:?}",
            error_message(&payload)
        );
        let held = emulator.get_stream(domain).await.json();
        assert_eq!(
            held["DestinationArn"].as_str(),
            Some(first.as_str()),
            "case {attempt:?}: expected the stored destination untouched, got {held}"
        );
        assert_eq!(
            held["AssociatedAt"], associated_at,
            "case {attempt:?}: expected AssociatedAt untouched, got {held}"
        );
    }

    let stopped = emulator.disassociate(domain).await;
    let stopped_body = stopped.json();
    assert_eq!(
        stopped.status, 200,
        "case {case:?}: expected the disassociation served, got {} {stopped_body}",
        stopped.status
    );
    assert_eq!(
        stopped_body["Message"].as_str(),
        Some("Stream disassociated successfully"),
        "case {case:?}: expected the service's confirmation, got {stopped_body}"
    );
    let described = emulator.get_stream(domain).await.json();
    assert_eq!(
        described["State"].as_str(),
        Some(STATE_STOPPED),
        "case {case:?}: expected the disassociated stream stopped, got {described}"
    );

    // A domain whose stream is stopped publishes nothing, so it takes a new association.
    let again = emulator.associate(domain, &second, &role_arn).await;
    assert_eq!(
        again.status,
        200,
        "case {case:?}: a stopped domain must take a new association, got {} {}",
        again.status,
        again.text()
    );
    let described = emulator.get_stream(domain).await.json();
    assert_eq!(
        described["State"].as_str(),
        Some(STATE_RUNNING),
        "case {case:?}: expected the new association publishing, got {described}"
    );
    assert_eq!(
        described["DestinationArn"].as_str(),
        Some(second.as_str()),
        "case {case:?}: expected the new destination, got {described}"
    );
}

/// RULE: the domain the URI addresses is resolved before anything is asked about the
/// destination, so an association on a domain this emulator does not hold is the modelled
/// absence (404) whatever the role and the destination are.
#[tokio::test]
async fn an_association_on_a_domain_that_does_not_exist_is_refused_before_the_role() {
    let emulator = emulator();
    let case = "no such domain";
    let stream_arn = emulator.given_stream(case, "orphan-destination").await;
    // A role that withholds every delivery action: the domain's absence is what decides this
    // call, so the role it names cannot change the answer.
    let role_arn = emulator
        .given_role(
            case,
            "orphan-role",
            Some(&identity_policy(&[(
                "Deny",
                &[PUT_RECORD, PUT_RECORDS, DESCRIBE_STREAM],
                "*",
            )])),
        )
        .await;

    for domain in ["never_created", "also_never_created"] {
        let answer = emulator.associate(domain, &stream_arn, &role_arn).await;
        let payload = answer.json();
        assert_eq!(
            answer.status, 404,
            "case {domain:?}: expected HTTP 404, got {} {payload}",
            answer.status
        );
        assert_eq!(
            error_code(&payload),
            "ResourceNotFoundException",
            "case {domain:?}: expected the modelled absence, got {payload}"
        );
        let expected = format!("Domain with name {domain} could not be found");
        assert_eq!(
            error_message(&payload),
            expected,
            "case {domain:?}: expected {expected:?}, got {:?}",
            error_message(&payload)
        );
    }
}
