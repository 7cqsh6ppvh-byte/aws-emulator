// SPDX-License-Identifier: CC0-1.0

//! The input members an invoked operation marks as the token that makes a retry of it
//! one call, and the value a call fills such a member with.
//!
//! An integration call is made with an AWS SDK client — the current one for the AWS SDK
//! family, the client Step Functions' own integration carries for the optimized family
//! ([`Call::client`]) — and an AWS SDK client GENERATES a unique value for an input member
//! its model marks `@idempotencyToken` that the caller left unset, before the request goes
//! out. So the request the invoked service receives always names the unit of work it is,
//! and a service that answers a raw request carrying no such token by refusing it is never
//! reached with one: a `Task` state's parameters need not carry a value the client is the
//! one to mint.
//!
//! WHICH members those are is the invoked model's own fact, which this crate cannot read,
//! so they are stated per operation here ([`IDEMPOTENCY_TOKEN_MEMBERS`]), each entry naming
//! the `smithy_query` call it was read from — the same reason [`super::APIS`] is a list of
//! stated wire facts rather than a rule.

use super::*;

/// The member every AWS JSON service below spells its token member as.
const CLIENT_REQUEST_TOKEN: &[&str] = &["ClientRequestToken"];

/// The member AWS Backup's job-starting calls spell theirs as.
const IDEMPOTENCY_TOKEN: &[&str] = &["IdempotencyToken"];

/// The member AWS Backup's vault create spells its own as.
const CREATOR_REQUEST_ID: &[&str] = &["CreatorRequestId"];

/// The member a service whose model spells its members in lowerCamelCase spells it as.
const LOWER_CAMEL_CLIENT_TOKEN: &[&str] = &["clientToken"];

/// The member Amazon EC2's instance launch spells its own as.
const CLIENT_TOKEN: &[&str] = &["ClientToken"];

/// The input members of one operation the invoked model marks `@idempotencyToken`, under
/// that model's own spelling of each, keyed by the invoked service's ARN namespace and the
/// OPERATION's own name — the key [`super::ANSWER_KINDS`] is read under, because whether a
/// member is the client's to generate is the invoked OPERATION's fact however a `Resource`
/// spelled the action that named it, and so holds for both integration families.
///
/// Each was read from the invoked service's own model with
/// `smithy_query(query="operation",operation="<the operations below>",
/// model_path="services/service-com-amazonaws-<service>/smithy-model/<service>.json")`:
///
/// * AWS Secrets Manager marks `ClientRequestToken` on `CreateSecret`, `PutSecretValue`,
///   `UpdateSecret` and `RotateSecret` — the four of its operations that stake a new
///   version — `length 32..64` on each.
/// * Amazon DynamoDB marks `ClientRequestToken` on `TransactWriteItems`, `length 1..36`.
/// * Amazon Athena marks `ClientRequestToken` on `StartQueryExecution`,
///   `length 32..128`.
/// * AWS Backup marks `IdempotencyToken` on `StartBackupJob` and `StartCopyJob`, and
///   `CreatorRequestId` on `CreateBackupVault`; each targets an unbounded string.
/// * AWS Fault Injection Service marks `clientToken` on `StartExperiment`, where it is
///   `@required` as well, `length 1..1024` over `^[\S]+$`.
/// * Amazon EC2 marks `ClientToken` on `RunInstances`, and Amazon ECS marks `clientToken`
///   on `RunTask`; neither is bounded.
///
/// An operation with no entry marks no such member on the input, so nothing is generated
/// for it: the other operations of these services and of every service beside them were
/// read the same way and mark none (AWS Glue's `StartJobRun`, Amazon ECS's `StartTask` and
/// `CreateCluster`, Amazon Athena's `CreateWorkGroup`, Amazon EC2's `CreateSnapshot` and
/// `CreateTags`, and Secrets Manager's reads and its `ReplicateSecretToRegions`,
/// `RestoreSecret` and `DeleteSecret` among them). An operation of a REST or form service
/// this emulator binds no request for is one no call is made for at all
/// ([`super::read`]), so none is stated here.
const IDEMPOTENCY_TOKEN_MEMBERS: &[(&str, &[&str])] = &[
    ("secretsmanager:CreateSecret", CLIENT_REQUEST_TOKEN),
    ("secretsmanager:PutSecretValue", CLIENT_REQUEST_TOKEN),
    ("secretsmanager:UpdateSecret", CLIENT_REQUEST_TOKEN),
    ("secretsmanager:RotateSecret", CLIENT_REQUEST_TOKEN),
    ("dynamodb:TransactWriteItems", CLIENT_REQUEST_TOKEN),
    ("athena:StartQueryExecution", CLIENT_REQUEST_TOKEN),
    ("backup:StartBackupJob", IDEMPOTENCY_TOKEN),
    ("backup:StartCopyJob", IDEMPOTENCY_TOKEN),
    ("backup:CreateBackupVault", CREATOR_REQUEST_ID),
    ("fis:StartExperiment", LOWER_CAMEL_CLIENT_TOKEN),
    ("ec2:RunInstances", CLIENT_TOKEN),
    ("ecs:RunTask", LOWER_CAMEL_CLIENT_TOKEN),
];

/// The members of `operation`'s input the client making a call to the service `api`
/// generates a value for, and none for an operation that marks no such member.
pub(super) fn idempotency_tokens_of(api: &Api, operation: &str) -> &'static [&'static str] {
    members_of(
        IDEMPOTENCY_TOKEN_MEMBERS,
        &format!("{}:{operation}", api.namespace),
    )
}

/// Fill every member of `operation`'s input the client generates for its caller
/// ([`idempotency_tokens_of`]) that `document` — the request as the state built it, in the
/// invoked model's own spelling — leaves unset.
///
/// A member the request CARRIES is left exactly as it is, whichever value it holds: a
/// caller that states the token is asking for its own retry of this unit of work to be one
/// call, which is what the member is for. A member carrying `null` states none, so it is
/// filled.
pub(super) fn generate_idempotency_tokens(
    api: &Api,
    operation: &str,
    document: &mut Map<String, Value>,
) {
    for member in idempotency_tokens_of(api, operation) {
        if document.get(*member).is_none_or(Value::is_null) {
            document.insert((*member).to_string(), Value::String(generated_token()));
        }
    }
}

/// One freshly generated token: a version-4 UUID from the maintained crate, in the
/// canonical hyphenated form a client writes one in — 36 characters, which is inside every
/// bound the members above carry (the narrowest being `length 32..64` and `length 1..36`).
///
/// Minted per CALL, never derived from the request: two calls of the same operation with
/// the same parameters are two units of work, and each names itself.
fn generated_token() -> String {
    ::uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document carrying the members `written` names, for a request a state built.
    fn document(written: &[(&str, Value)]) -> Map<String, Value> {
        written
            .iter()
            .map(|(member, value)| ((*member).to_string(), value.clone()))
            .collect()
    }

    /// The service entry whose namespace is `namespace`, out of the two tables the wire
    /// facts of a called service are stated in.
    fn api(namespace: &str) -> &'static Api {
        APIS.iter()
            .chain(AWS_SDK_APIS.iter().copied())
            .find(|api| api.namespace == namespace)
            .unwrap_or_else(|| panic!("{namespace:?} is one of the services this crate calls"))
    }

    /// An operation whose model marks a member as the client's to generate is called with
    /// that member filled, under the model's OWN spelling of it, however this crate's
    /// tables name the service and whatever its protocol is.
    #[test]
    fn an_unset_token_member_is_generated_for_the_caller() {
        // (case, the service's namespace, the operation, the member the model marks)
        let rows: [(&str, &str, &str, &str); 7] = [
            (
                "a secret version write",
                "secretsmanager",
                "PutSecretValue",
                "ClientRequestToken",
            ),
            (
                "a secret create, the same member on another operation",
                "secretsmanager",
                "CreateSecret",
                "ClientRequestToken",
            ),
            (
                "a transactional write of another AWS JSON service",
                "dynamodb",
                "TransactWriteItems",
                "ClientRequestToken",
            ),
            (
                "a REST service's job start, which spells it differently",
                "backup",
                "StartBackupJob",
                "IdempotencyToken",
            ),
            (
                "the same service's vault create, which spells it differently again",
                "backup",
                "CreateBackupVault",
                "CreatorRequestId",
            ),
            (
                "a service whose members are lowerCamelCase",
                "fis",
                "StartExperiment",
                "clientToken",
            ),
            (
                "a form-protocol service's instance launch",
                "ec2",
                "RunInstances",
                "ClientToken",
            ),
        ];
        for (case, namespace, operation, member) in rows {
            let mut built = document(&[("Named", Value::String("by the state".to_string()))]);
            generate_idempotency_tokens(api(namespace), operation, &mut built);
            let filled = built.get(member).and_then(Value::as_str);
            assert!(
                filled.is_some_and(|token| token.chars().count() == 36),
                "case {case:?}: expected a generated {member} of 36 characters, got {:?}",
                built.get(member)
            );
            // Nothing else about the request the state built is touched.
            assert_eq!(
                built.get("Named").and_then(Value::as_str),
                Some("by the state"),
                "case {case:?}: expected the state's own members to be carried on, got {built:?}"
            );
        }
    }

    /// Two calls of the same operation are two units of work, so each names itself.
    #[test]
    fn every_call_generates_its_own_token() {
        let secretsmanager = api("secretsmanager");
        let mut minted: Vec<String> = Vec::new();
        for call in 0..8 {
            let mut built = Map::new();
            generate_idempotency_tokens(secretsmanager, "PutSecretValue", &mut built);
            let token = built
                .get("ClientRequestToken")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("call {call}: expected a generated token in {built:?}"))
                .to_string();
            assert!(
                !minted.contains(&token),
                "call {call}: expected a token of its own, got {token:?} again"
            );
            minted.push(token);
        }
    }

    /// The token a request STATES is the one the call is made with: the member is what a
    /// caller asking for its own retry to be one call writes.
    #[test]
    fn a_stated_token_is_left_as_it_was_written() {
        let stated = "the-caller-s-own-idempotency-token";
        let rows: [(&str, &str, &str, &str); 3] = [
            (
                "a secret version write",
                "secretsmanager",
                "PutSecretValue",
                "ClientRequestToken",
            ),
            (
                "a REST service's job start",
                "backup",
                "StartCopyJob",
                "IdempotencyToken",
            ),
            (
                "a container task run",
                "ecs",
                "RunTask",
                "clientToken",
            ),
        ];
        for (case, namespace, operation, member) in rows {
            let mut built = document(&[(member, Value::String(stated.to_string()))]);
            generate_idempotency_tokens(api(namespace), operation, &mut built);
            assert_eq!(
                built.get(member).and_then(Value::as_str),
                Some(stated),
                "case {case:?}: expected the stated token to stand, got {built:?}"
            );
        }
    }

    /// An operation whose model marks no such member is called with the request the state
    /// built and nothing besides — including the operations of a service whose OTHER
    /// operations do mark one.
    #[test]
    fn an_operation_that_marks_no_token_member_is_called_as_the_state_built_it() {
        // (case, the service's namespace, the operation)
        let rows: [(&str, &str, &str); 5] = [
            ("a secret READ", "secretsmanager", "GetSecretValue"),
            ("a secret's metadata read", "secretsmanager", "DescribeSecret"),
            ("another write of the same service", "dynamodb", "PutItem"),
            ("a job run of a service that marks none at all", "glue", "StartJobRun"),
            ("a form-protocol tag write", "ec2", "CreateTags"),
        ];
        for (case, namespace, operation) in rows {
            let built = document(&[("Named", Value::String("by the state".to_string()))]);
            let mut filled = built.clone();
            generate_idempotency_tokens(api(namespace), operation, &mut filled);
            assert_eq!(
                filled, built,
                "case {case:?}: expected the request the state built, got {filled:?}"
            );
        }
    }
}
