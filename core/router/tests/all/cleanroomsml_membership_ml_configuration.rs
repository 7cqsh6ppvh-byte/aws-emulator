// SPDX-License-Identifier: CC0-1.0

//! A Clean Rooms ML membership's ML configuration, across the two services it spans.
//!
//! RULE: a membership holds AT MOST ONE ML configuration at a Clean Rooms ML endpoint:
//! `PutMLConfiguration` assigns the default output location of the membership in its path —
//! a second assignment REPLACES the location the previous one carried rather than adding a
//! configuration beside it, keeping the instant the membership was first configured and
//! moving the instant it was last assigned — `GetMLConfiguration` reports that one record,
//! `DeleteMLConfiguration` releases it, and a membership the endpoint holds no configuration
//! for is refused `ResourceNotFoundException` (HTTP 404) by both of those rather than
//! answered a location nothing assigned.
//!
//! This suite lives here because the configuration belongs to a MEMBERSHIP, which is a Clean
//! Rooms resource: every membership below is created through Clean Rooms' own
//! `CreateCollaboration` / `CreateMembership` on the same engine that serves Clean Rooms ML,
//! so what the configuration is attached to is what that service persisted and not a copy. A
//! membership Clean Rooms does not hold is nothing to configure, and `PutMLConfiguration`
//! models no not-found error, so that request is refused `ValidationException` (HTTP 400) and
//! persists nothing — which the read after it asserts.
//!
//! The rows differ along what the rule generalises over: whether the output configuration
//! names a destination at all (`MLOutputConfiguration$destination` is optional, its `roleArn`
//! required), the Amazon S3 URI and the role the configuration carries, which membership of
//! which collaboration it is assigned to, and the region the request is signed for.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region the requests in this suite are signed for, unless a case signs for another.
const REGION: &str = "us-west-2";

/// A second endpoint, for the case that pins that a Clean Rooms ML endpoint reports the
/// configurations assigned through its own region and no others.
const OTHER_REGION: &str = "eu-west-1";

/// The account every emulated resource belongs to.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// One emulator carrying Clean Rooms ML and Clean Rooms over ONE shared engine, exactly as
/// the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cleanrooms_awsbastioncontrolplaneservicelambda::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// What one call answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`, possibly namespace-qualified), or the empty string on
    /// a success.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit(['#', ':'])
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The `message` of a failure body.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn at(&self, member: &str) -> Value {
        self.body
            .get(member)
            .cloned()
            .unwrap_or(Value::Null)
    }
}

/// One restJson1 call to `signing_name`'s endpoint in `region`. The SigV4 credential scope is
/// the routing key, so it is what sends a request to Clean Rooms ML or to Clean Rooms.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let host = format!("{signing_name}.{region}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        );
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A collaboration and a membership in it, both created through CLEAN ROOMS in `region`.
/// Answers `(collaboration identifier, membership identifier)`.
async fn collaboration_with_membership(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> (String, String) {
    let created = call(
        router,
        "cleanrooms",
        region,
        "POST",
        "/collaborations",
        Some(json!({
            "name": name,
            "creatorDisplayName": "creator",
            "creatorMemberAbilities": ["CAN_QUERY"],
            "members": [],
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {name:?}: CreateCollaboration must persist a collaboration, got {}: {:?}",
        created.status, created.body
    );
    let collaboration = created.body["collaboration"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateCollaboration answered {:?}", created.body))
        .to_string();

    let joined = call(
        router,
        "cleanrooms",
        region,
        "POST",
        "/memberships",
        Some(json!({
            "collaborationIdentifier": collaboration,
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        joined.status, 200,
        "case {name:?}: CreateMembership must persist a membership, got {}: {:?}",
        joined.status, joined.body
    );
    let membership = joined.body["membership"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateMembership answered {:?}", joined.body))
        .to_string();

    (collaboration, membership)
}

async fn put_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    output_location: Value,
) -> Answer {
    call(
        router,
        "cleanrooms-ml",
        region,
        "PUT",
        &format!("/memberships/{membership}/ml-configurations"),
        Some(json!({ "defaultOutputLocation": output_location })),
    )
    .await
}

async fn get_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
) -> Answer {
    call(
        router,
        "cleanrooms-ml",
        region,
        "GET",
        &format!("/memberships/{membership}/ml-configurations"),
        None,
    )
    .await
}

async fn delete_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
) -> Answer {
    call(
        router,
        "cleanrooms-ml",
        region,
        "DELETE",
        &format!("/memberships/{membership}/ml-configurations"),
        None,
    )
    .await
}

/// An `IamRoleArn` (`^arn:aws[-a-z]*:iam::[0-9]{12}:role/.+$`) named for `name`.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// One `MLOutputConfiguration`: `roleArn` is required, `destination` optional, and a
/// destination carries one `S3ConfigMap` whose `s3Uri` matches `^s3://.+$`
/// (`smithy_query(query="shape", shape="MLOutputConfiguration,Destination,S3ConfigMap")`).
fn output_location(role: &str, s3_uri: Option<&str>) -> Value {
    match s3_uri {
        Some(uri) => json!({
            "roleArn": role_arn(role),
            "destination": { "s3Destination": { "s3Uri": uri } },
        }),
        None => json!({ "roleArn": role_arn(role) }),
    }
}

/// The instant `value` names, in seconds since the Unix epoch. A modelled `Timestamp` reaches
/// the wire either as an epoch-seconds number or as the RFC 3339 string
/// `@timestampFormat("date-time")` asks for, so both forms are read here.
fn instant(case: &str, member: &str, value: &Value) -> f64 {
    if let Some(seconds) = value.as_f64() {
        return seconds;
    }
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected {member} to be a timestamp, got {value:?}"));
    aws_smithy_types::DateTime::from_str(text, aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: expected {member} to be an epoch-seconds number or an RFC 3339 \
                 instant ({error}), got {text:?}"
            )
        })
        .as_secs_f64()
}

/// Assert `answer` reports exactly the configuration `expected` assigned to `membership`, and
/// hand back its `(createTime, updateTime)` instants.
fn assert_reports(case: &str, answer: &Answer, membership: &str, expected: &Value) -> (f64, f64) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected GetMLConfiguration to report the assigned configuration, got \
         {}: {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.at("membershipIdentifier"),
        Value::String(membership.to_string()),
        "case {case:?}: expected the configuration of membership {membership:?}, got {:?}",
        answer.body
    );
    assert_eq!(
        &answer.at("defaultOutputLocation"),
        expected,
        "case {case:?}: expected the assigned location {expected:?}, got {:?}",
        answer.at("defaultOutputLocation")
    );
    let created = instant(case, "createTime", &answer.at("createTime"));
    let updated = instant(case, "updateTime", &answer.at("updateTime"));
    assert!(
        updated >= created,
        "case {case:?}: expected updateTime at or after createTime, got {created} and {updated}"
    );
    (created, updated)
}

/// A membership holds at most one ML configuration: the assignment round-trips through the
/// read, a second assignment replaces the first under the same `createTime`, the delete
/// releases it, and a membership holding none is refused `ResourceNotFoundException` by both
/// the read and the delete.
///
/// The rows differ along the two configurations assigned — whether each names a destination,
/// which S3 URI it names and which role it carries — so no handler can serve one shape of
/// output configuration.
#[tokio::test]
async fn an_ml_configuration_is_one_per_membership_and_a_put_replaces_it() {
    let router = emulator();

    for (case, first, second) in [
        (
            "destination-then-another-destination",
            output_location("CleanRoomsMLRole", Some("s3://ml-output/first/")),
            output_location("CleanRoomsMLRole", Some("s3://ml-output/second/")),
        ),
        (
            "role-only-then-destination",
            output_location("reader", None),
            output_location("service-role/writer", Some("s3://another-bucket/runs")),
        ),
        (
            "destination-then-role-only",
            output_location("writer", Some("s3://bucket.with.dots/deep/path/under/it")),
            output_location("writer", None),
        ),
    ] {
        let (_, membership) = collaboration_with_membership(&router, REGION, case).await;

        let before = get_configuration(&router, REGION, &membership).await;
        assert_eq!(
            (before.status, before.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a membership with no ML configuration must be refused not found, \
             got {}: {:?}",
            before.status,
            before.body
        );
        assert!(
            before.message().contains(&membership),
            "case {case:?}: the refusal must name the membership {membership:?} it holds no \
             configuration for, got {:?}",
            before.message()
        );

        let assigned = put_configuration(&router, REGION, &membership, first.clone()).await;
        assert_eq!(
            assigned.status, 200,
            "case {case:?}: expected PutMLConfiguration to assign {first:?}, got {}: {:?}",
            assigned.status, assigned.body
        );
        let reported = get_configuration(&router, REGION, &membership).await;
        let (created, first_update) = assert_reports(case, &reported, &membership, &first);

        let replaced = put_configuration(&router, REGION, &membership, second.clone()).await;
        assert_eq!(
            replaced.status, 200,
            "case {case:?}: expected PutMLConfiguration to replace with {second:?}, got {}: {:?}",
            replaced.status, replaced.body
        );
        let after = get_configuration(&router, REGION, &membership).await;
        let (created_again, second_update) = assert_reports(case, &after, &membership, &second);
        assert_eq!(
            created, created_again,
            "case {case:?}: a replacement must keep the createTime of the first assignment, got \
             {created} then {created_again}"
        );
        assert!(
            second_update >= first_update,
            "case {case:?}: a replacement must not move updateTime backwards, got {first_update} \
             then {second_update}"
        );

        let released = delete_configuration(&router, REGION, &membership).await;
        assert_eq!(
            released.status, 200,
            "case {case:?}: expected DeleteMLConfiguration to release the configuration, got {}: \
             {:?}",
            released.status, released.body
        );

        let cleared = get_configuration(&router, REGION, &membership).await;
        assert_eq!(
            (cleared.status, cleared.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a released configuration must be reported as gone, got {}: {:?}",
            cleared.status,
            cleared.body
        );
        let again = delete_configuration(&router, REGION, &membership).await;
        assert_eq!(
            (again.status, again.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a second delete has nothing to release, got {}: {:?}",
            again.status,
            again.body
        );
    }
}

/// Two memberships of two collaborations hold their own configurations: assigning one leaves
/// the other as it was, and releasing one leaves the other readable.
#[tokio::test]
async fn each_membership_holds_its_own_ml_configuration() {
    let router = emulator();

    let (_, first) = collaboration_with_membership(&router, REGION, "first-collaboration").await;
    let (_, second) = collaboration_with_membership(&router, REGION, "second-collaboration").await;

    let first_location = output_location("first-role", Some("s3://first-output/"));
    let second_location = output_location("second-role", None);

    for (membership, location) in [(&first, &first_location), (&second, &second_location)] {
        let assigned = put_configuration(&router, REGION, membership, location.clone()).await;
        assert_eq!(
            assigned.status, 200,
            "membership {membership:?}: expected PutMLConfiguration to assign {location:?}, got \
             {}: {:?}",
            assigned.status, assigned.body
        );
    }

    let reported = get_configuration(&router, REGION, &first).await;
    assert_reports("first-after-both-assigned", &reported, &first, &first_location);

    let released = delete_configuration(&router, REGION, &first).await;
    assert_eq!(
        released.status, 200,
        "expected DeleteMLConfiguration to release the first membership's configuration, got {}: \
         {:?}",
        released.status, released.body
    );

    let survivor = get_configuration(&router, REGION, &second).await;
    assert_reports("second-after-first-released", &survivor, &second, &second_location);

    let gone = get_configuration(&router, REGION, &first).await;
    assert_eq!(
        (gone.status, gone.error_code().as_str()),
        (404, "ResourceNotFoundException"),
        "the released membership must hold no configuration, got {}: {:?}",
        gone.status,
        gone.body
    );
}

/// A Clean Rooms ML endpoint reports the configurations assigned through its OWN region: one
/// assigned in one region is invisible at another endpoint, and releasing it there releases
/// nothing.
#[tokio::test]
async fn an_endpoint_reports_only_its_own_regions_ml_configurations() {
    let router = emulator();

    let (_, membership) = collaboration_with_membership(&router, REGION, "regional").await;
    let location = output_location("CleanRoomsMLRole", Some("s3://regional-output/"));

    let assigned = put_configuration(&router, REGION, &membership, location.clone()).await;
    assert_eq!(
        assigned.status, 200,
        "expected PutMLConfiguration to assign {location:?} in {REGION}, got {}: {:?}",
        assigned.status, assigned.body
    );

    for (case, region, expected_status) in [
        ("own-region", REGION, 200),
        ("other-region", OTHER_REGION, 404),
    ] {
        let reported = get_configuration(&router, region, &membership).await;
        assert_eq!(
            reported.status, expected_status,
            "case {case:?}: expected {expected_status} from {region}'s endpoint, got {}: {:?}",
            reported.status, reported.body
        );
    }

    let elsewhere = delete_configuration(&router, OTHER_REGION, &membership).await;
    assert_eq!(
        (elsewhere.status, elsewhere.error_code().as_str()),
        (404, "ResourceNotFoundException"),
        "another region's endpoint holds nothing to release, got {}: {:?}",
        elsewhere.status,
        elsewhere.body
    );

    let still_there = get_configuration(&router, REGION, &membership).await;
    assert_reports("own-region-after-other-delete", &still_there, &membership, &location);
}

/// The configuration belongs to a membership, so a membership Clean Rooms does not hold is
/// nothing to configure: the assignment is refused and persists nothing, which the read after
/// it asserts. `PutMLConfiguration` models no not-found error, so the refusal is the modelled
/// `ValidationException` (400), and it names the membership the request carried.
///
/// The rows differ along why the membership resolves to nothing: it was never created, and it
/// was created at another region's endpoint.
#[tokio::test]
async fn a_configuration_is_refused_for_a_membership_clean_rooms_does_not_hold() {
    let router = emulator();

    let (_, elsewhere) =
        collaboration_with_membership(&router, OTHER_REGION, "membership-of-another-region").await;

    for (case, membership) in [
        ("never-created", "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".to_string()),
        ("created-at-another-endpoint", elsewhere),
    ] {
        let refused = put_configuration(
            &router,
            REGION,
            &membership,
            output_location("CleanRoomsMLRole", Some("s3://unreachable/")),
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the assignment to be refused as invalid, got {}: {:?}",
            refused.status,
            refused.body
        );
        assert!(
            refused.message().contains(&membership),
            "case {case:?}: the refusal must name the membership {membership:?}, got {:?}",
            refused.message()
        );

        let reported = get_configuration(&router, REGION, &membership).await;
        assert_eq!(
            (reported.status, reported.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a refused assignment must persist nothing, got {}: {:?}",
            reported.status,
            reported.body
        );
    }
}
