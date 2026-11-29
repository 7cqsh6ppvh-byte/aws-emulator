// SPDX-License-Identifier: CC0-1.0

//! The CLASS every refusal of this api states, as the wire carries it: the body's `__type`.
//!
//! RULE: DynamoDB's api is `awsJson1_0` (`smithy_query(query="service_info")`), and an error of
//! that protocol names its class in the body's `__type`. Every class this api puts there is a
//! FULLY-QUALIFIED shape id — the namespace of the layer that DECIDED the error, then `#`, then
//! the class's own name — because that is the whole of what a client classifying an error off
//! the body reads, and what an integration mapping that branches on `$.__type` sees:
//!
//! * an error the API MODEL declares is named by that model's own API-version-qualified id;
//! * a refusal of the request's own CONTENTS is the service framework's validation layer's, so
//!   it carries that layer's namespace;
//! * an AUTHORIZATION refusal is the service FRAMEWORK's — this model declares no
//!   authorization error for any operation at all — so it carries the framework's own
//!   namespace, as the other classes that framework decides ahead of the api do (an unknown
//!   target, a signature fault).
//!
//! The rows span those three layers over one call each, so the namespace a refusal states is
//! asserted per DECIDING LAYER rather than per operation. The authorization row is driven by a
//! resource-based policy, which is the one authorization decision this service takes itself
//! ("Request AUTHENTICATION is the emulator's, never a service's").

use serde_json::json;

use crate::emulator::{call, emulator, error_type, message, ok, POLL_INTERVAL, REGION};

/// The table the rows read.
const TABLE: &str = "refusal-classes";

/// A table nothing creates, which the modelled row addresses.
const ABSENT_TABLE: &str = "refusal-classes-absent";

/// The class an error this api's MODEL declares is named by: the model's namespace with the
/// service's api version in it, which is the id this service puts on the wire.
const MODELLED_PREFIX: &str = "com.amazonaws.dynamodb.v20120810#";

/// The class a refusal of the request's own contents states, decided by the framework's
/// validation layer rather than by this api's model.
const VALIDATION_TYPE: &str = "com.amazon.coral.validate#ValidationException";

/// The class an authorization refusal states, decided by the service framework in front of the
/// api.
const ACCESS_DENIED_TYPE: &str = "com.amazon.coral.service#AccessDeniedException";

/// How long to look for the attached policy to come into force before calling it a hang: the
/// attach is asynchronous ("the policy application is eventually consistent"), so the row polls
/// for the DECISION rather than waiting a span out. Generous, so a loaded host cannot decide
/// the outcome.
const POLICY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

/// The ARN of `table` in the account this emulator serves.
fn table_arn(table: &str) -> String {
    format!(
        "arn:aws:dynamodb:{REGION}:{account}:table/{table}",
        account = engine::emulator_account_id()
    )
}

#[tokio::test]
async fn every_refusal_names_its_class_by_the_whole_shape_id() {
    let router = emulator();
    let created = ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    assert_eq!(
        created["TableDescription"]["TableName"],
        json!(TABLE),
        "setup: expected the created table, got {created}"
    );
    crate::emulator::describe_when_active(&router, "setup", TABLE).await;

    // A MODELLED error: the shape the operation declares, under the model's own namespace.
    let (status, absent) = call(
        &router,
        "GetItem",
        json!({"TableName": ABSENT_TABLE, "Key": {"pk": {"S": "a"}}}),
    )
    .await;
    assert_eq!(
        (status, error_type(&absent)),
        (400, format!("{MODELLED_PREFIX}ResourceNotFoundException")),
        "case a table nothing holds: expected the modelled class under the model's own \
         namespace, got {status} with {absent}"
    );

    // A refusal of the request's own CONTENTS: the validation layer's class, under the
    // namespace of the layer that decided it.
    let (status, invalid) = call(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {}}}),
    )
    .await;
    assert_eq!(
        (status, error_type(&invalid)),
        (400, VALIDATION_TYPE.to_string()),
        "case an attribute value carrying no datatype: expected the validation layer's class, \
         got {status} with {invalid}"
    );

    // An AUTHORIZATION refusal: the framework's class, under the framework's own namespace.
    // The decision is the attached resource-based policy's, and the attach is asynchronous, so
    // the row looks for the refusal until it is in force.
    let arn = table_arn(TABLE);
    let attached = ok(
        &router,
        "PutResourcePolicy",
        json!({
            "ResourceArn": arn,
            "Policy": json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Deny",
                    "Principal": {"AWS": "*"},
                    "Action": "dynamodb:GetItem",
                    "Resource": arn,
                }],
            })
            .to_string(),
            // The document denies this caller nothing but the read; the member is stated
            // because the operation requires a request that takes away any of the caller's own
            // access to confirm it.
            "ConfirmRemoveSelfResourceAccess": true,
        }),
    )
    .await;
    assert!(
        attached.get("RevisionId").is_some(),
        "setup: expected the attach to report its revision, got {attached}"
    );
    let started = std::time::Instant::now();
    let mut refused;
    loop {
        refused = call(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}}}),
        )
        .await;
        if refused.0 != 200 {
            break;
        }
        assert!(
            started.elapsed() < POLICY_DEADLINE,
            "case a read the resource policy denies: the attached policy never came into \
             force, last saw {:?}",
            refused.1
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let (status, body) = refused;
    assert_eq!(
        (status, error_type(&body)),
        (400, ACCESS_DENIED_TYPE.to_string()),
        "case a read the resource policy denies: expected the framework's class under its own \
         namespace, got {status} with {body}"
    );
    // The sentence travels in the member that framework words a refusal with, and names the
    // action it denied — so the row is the authorization refusal and not another 400.
    let stated = message(&body);
    assert!(
        body.get("Message").is_some() && stated.contains("is not authorized to perform:"),
        "case a read the resource policy denies: expected the framework's own sentence, got \
         {body}"
    );
}
