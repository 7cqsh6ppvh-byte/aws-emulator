// SPDX-License-Identifier: CC0-1.0

//! The CONTAINER CREDENTIALS ENDPOINT a container's own process reads the task role's
//! credentials at: the one path inside the task that answers them, and the variable every
//! container's environment carries it under.
//!
//! # The rule this module implements
//!
//! `TaskDefinition$taskRoleArn` is "the short name or full Amazon Resource Name (ARN) of the
//! Identity and Access Management role that grants containers in the task permission to call
//! Amazon Web Services APIs on your behalf", and the way a container is granted that is a
//! CREDENTIAL it can read: Amazon ECS puts the path of a credentials endpoint into every
//! container's environment under the variable [`container_credentials_uri_variable`] names, and
//! a `GET` of
//! that path under the link-local address the task's own endpoints are served at
//! ([`super::task_metadata_endpoint::TASK_METADATA_HOST_OCTETS`]) answers temporary credentials
//! for that role. That is how every containerised AWS workload authenticates: an SDK inside the
//! container follows the variable, and so does a program written with an HTTP client around it.
//!
//! Three facts follow, and this module is all three:
//!
//! * the variable is part of the environment every session INSIDE the container runs with — the
//!   container's own program ([`super::container_runtime`]), the probe the agent runs in it
//!   ([`super::container_health`]) and the session an `ExecuteCommand` opens
//!   ([`super::exec_sessions`]) — and only for a task that resolved a task role, because a task
//!   that resolved none has no role to read credentials of
//!   ([`container_credentials_variable`]);
//! * the role the endpoint speaks for is the EFFECTIVE one: `TaskOverride$taskRoleArn` is "the
//!   Amazon Resource Name (ARN) of the role that containers in this task can assume", an
//!   override that stands in place of the revision's own member, so the `RoleArn` the document
//!   carries is the role that launch resolved ([`super::resolved_task_role_arn`]) and the session
//!   it carries is that role's;
//! * the document is the SESSION this emulator really vended for the task
//!   ([`super::task_role_credentials`]) — its key id, its secret, its token and the instant the
//!   token service minted it to last until — so a call signed with what a container read is a
//!   call the services serving it judge on the policies in force on the task role, exactly as
//!   they judge one the CLI inside the container makes
//!   ([`super::container_aws_cli`]).
//!
//! The endpoint is ONE TASK's: the path carries the id of the credentials the task holds
//! ([`container_credentials_relative_uri`]), so a path naming another task's is not one this
//! endpoint has a document for and is answered as a path it holds none for.
//!
//! # What is NEVER served
//!
//! Only a real minted role session. Where nothing could be shown about the task role, this
//! emulator's containers fall back to the credential the framework hands its handlers
//! ([`super::container_aws_cli::TaskRoleCredential::Emulator`]) — a credential that signs any
//! request of this emulator, and so one no program may read: a program that read it would write
//! it to its own `awslogs` stream, where any client of the account can read it back. Such a task
//! has no credential document here, and the endpoint answers as it does for any path it holds
//! none for.
//!
//! # No socket, no host
//!
//! Nothing here listens on a port or dials one. The endpoint is a server the container's own
//! HTTP client is given ([`super::container_http_client`]), answering out of this store under
//! its lock through the same seam a container's request to its own task's servers is answered
//! through ([`::service_common::served_http_addresses::ServesHttp`]) — the seam the task
//! metadata endpoint beside it answers through too, so one request of a container's session is
//! read one way whatever inside the task answers it.

use ::service_common::served_http_addresses::{AddressAnswer, ServesHttp};

use super::task_metadata_endpoint::{
    DOCUMENT_MEDIA_TYPE, GET_METHOD, HEAD_METHOD, NOT_FOUND_STATUS, OK_STATUS,
};
use super::*;

/// The two halves of the environment variable Amazon ECS injects the PATH of this endpoint
/// into: the prefix every variable of the AWS SDKs' container credential-source family begins
/// with, and the member of that family whose value is a path under the address the agent serves
/// rather than a whole URL. Held as its halves and composed where the variable is injected
/// ([`container_credentials_uri_variable`]), so no credential-source variable is spelled out
/// anywhere in this crate.
const CREDENTIAL_SOURCE_FAMILY: &str = "AWS_CONTAINER_";
const RELATIVE_URI_MEMBER: &str = "CREDENTIALS_RELATIVE_URI";

/// The NAME of that variable, which is what every container of a task that resolved a task role
/// carries the path of this endpoint under.
#[must_use]
pub fn container_credentials_uri_variable() -> String {
    format!("{CREDENTIAL_SOURCE_FAMILY}{RELATIVE_URI_MEMBER}")
}

/// The version segment of the path it answers, and the collection under it — the shape the
/// agent serves a task's credentials at.
const CREDENTIALS_PATH_PREFIX: &str = "/v2/credentials";

/// The members of the document, as the endpoint publishes them: the role the credentials speak
/// for, the credential itself, and the instant it stops being valid.
const ROLE_ARN_MEMBER: &str = "RoleArn";
const ACCESS_KEY_ID_MEMBER: &str = "AccessKeyId";
const SECRET_ACCESS_KEY_MEMBER: &str = "SecretAccessKey";
const TOKEN_MEMBER: &str = "Token";
const EXPIRATION_MEMBER: &str = "Expiration";

/// The PATH the credentials of the task whose id is `task_id` are answered at, which is what
/// that task's containers carry under the variable [`container_credentials_uri_variable`] names.
///
/// The last segment identifies the credentials the endpoint serves there, and this emulator
/// identifies them by the TASK they were vended for: one task holds one task-role session for
/// its whole life ([`super::task_role_credentials`]), so the task's own id is both unique to
/// them and stable for as long as they exist.
#[must_use]
pub fn container_credentials_relative_uri(task_id: &str) -> String {
    format!("{CREDENTIALS_PATH_PREFIX}/{task_id}")
}

/// The variable and the value one container's environment carries for a task that resolved a
/// task role, and `None` for a task that resolved none.
///
/// Resolved off the launch, not off the revision alone: the role is the one the task's own
/// overrides name and the revision's only where they name none
/// ([`super::resolved_task_role_arn`]), so a placement that overrides the role still has the
/// endpoint in its containers' environment — pointing at the credentials of the role it
/// overrode to.
#[must_use]
pub fn container_credentials_variable(
    overrides: Option<&TaskOverride>,
    definition: &TaskDefinitionRecord,
    task_id: &str,
) -> Option<(String, String)> {
    resolved_task_role_arn(overrides, definition).map(|_| {
        (
            container_credentials_uri_variable(),
            container_credentials_relative_uri(task_id),
        )
    })
}

/// Whether `path` is the one path the credentials of the task whose id is `task_id` are answered
/// at — the path that task's own containers carry, however a client spells its trailing
/// separator.
fn credentials_asked_for(path: &str, task_id: &str) -> bool {
    path.trim_end_matches('/') == container_credentials_relative_uri(task_id)
}

/// The container credentials endpoint of ONE task: the server a session inside any of its
/// containers is answered the task role's credentials by.
///
/// Holds the store rather than a copy of the credential: the document is computed from the
/// task's own record at the instant the program asks, so a container that reads it after
/// something else has written the task's credential reads what the task holds then — and a
/// container of a task that is gone reads nothing at all.
#[derive(Clone)]
pub struct ContainerCredentialsEndpoint {
    /// The store the document is computed from.
    state: ::engine::ServiceState<ComAmazonawsEcsAmazonec2containerservicev20141113State>,
    /// The task whose endpoint this is.
    task_arn: String,
}

/// Written by hand rather than derived, for the reason every type holding a vended credential
/// has a hand-written one ([`super::container_aws_cli::TaskRoleCredential`]): what is
/// diagnosable here is which task's endpoint this is, and no part of the credential it serves
/// may reach a log through a debug form.
impl ::std::fmt::Debug for ContainerCredentialsEndpoint {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("ContainerCredentialsEndpoint")
            .field("task_arn", &self.task_arn)
            .finish()
    }
}

impl ContainerCredentialsEndpoint {
    /// The endpoint of the task `task_arn` names, answering out of `state`.
    #[must_use]
    pub fn new(
        state: ::engine::ServiceState<ComAmazonawsEcsAmazonec2containerservicev20141113State>,
        task_arn: String,
    ) -> Self {
        Self { state, task_arn }
    }
}

impl ServesHttp for ContainerCredentialsEndpoint {
    /// What the endpoint answers for one request of a session inside the task's containers.
    ///
    /// `None` for every path that is not this task's own, so the other endpoint served at the
    /// same address inside the task answers it instead
    /// ([`super::task_metadata_endpoint::TaskMetadataEndpoint`]).
    ///
    /// A READ: the document is computed from the credential the task already holds and nothing
    /// is written — a program reading its credentials mints none and moves nothing of the task.
    fn serve(&self, method: &str, path: &str) -> Option<AddressAnswer> {
        // A document server answers a `GET` of the document and a `HEAD` carrying everything
        // about it but its body; a request made with any other method is one this endpoint
        // performs nothing of.
        if method != GET_METHOD && method != HEAD_METHOD {
            return None;
        }
        let guard = self.state.lock();
        let task = guard.tasks.get(&self.task_arn)?;
        if !credentials_asked_for(path, &task.task_id) {
            return None;
        }
        // WHO the credentials speak for: the role this launch resolved, which is the override's
        // where the placement carried one.
        let role_arn = guard.launched_task_role_arn(task)?;
        let Some(document) =
            credentials_document(&role_arn, task.task_role_credentials.as_ref())
        else {
            // No session was minted for this task's role, so there is no credential document to
            // answer with and none is invented: the emulator's own credential is never served
            // (see this module's header).
            return Some(AddressAnswer {
                status: NOT_FOUND_STATUS,
                content_type: None,
                body: Vec::new(),
            });
        };
        Some(AddressAnswer {
            status: OK_STATUS,
            content_type: Some(DOCUMENT_MEDIA_TYPE.to_string()),
            // A `HEAD` carries everything about the document but its body, as a document server
            // answers one.
            body: if method == GET_METHOD {
                document.to_string().into_bytes()
            } else {
                Vec::new()
            },
        })
    }
}

/// The credential document for the role `role_arn` under the credential a task holds — and
/// `None` where that credential is not a minted session of it, which is a task this endpoint
/// has no document for at all.
fn credentials_document(
    role_arn: &str,
    credential: Option<&TaskRoleCredential>,
) -> Option<::serde_json::Value> {
    let Some(TaskRoleCredential::Session {
        access_key_id,
        secret_access_key,
        session_token,
        expires_at,
    }) = credential
    else {
        return None;
    };
    let mut document = ::serde_json::Map::new();
    document.insert(ROLE_ARN_MEMBER.to_string(), role_arn.into());
    document.insert(ACCESS_KEY_ID_MEMBER.to_string(), access_key_id.clone().into());
    document.insert(
        SECRET_ACCESS_KEY_MEMBER.to_string(),
        secret_access_key.clone().into(),
    );
    document.insert(TOKEN_MEMBER.to_string(), session_token.clone().into());
    // WHEN the credential stops being valid is the session's own expiry, kept with the vend —
    // not a span chosen here — reported at the resolution the TOKEN SERVICE reports a
    // credential's expiry at, which is whole seconds since the epoch. A session whose expiry
    // this emulator holds nothing for reports none rather than one nothing backs.
    if let Some(expiration) = (*expires_at)
        .map(|at| {
            DateTime::from_secs(
                ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state::unix_seconds(
                    at,
                ),
            )
        })
        .and_then(super::task_events::date_time_text)
    {
        document.insert(EXPIRATION_MEMBER.to_string(), expiration.into());
    }
    Some(::serde_json::Value::Object(document))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stored revision whose `taskRoleArn` is `task_role_arn`, for the rows below.
    fn revision(task_role_arn: Option<&str>) -> TaskDefinitionRecord {
        TaskDefinitionRecord {
            arn: "arn:aws:ecs:us-west-2:000000000000:task-definition/credentials:1".to_string(),
            family: "credentials".to_string(),
            revision: 1,
            status: TASK_DEFINITION_ACTIVE.to_string(),
            container_definitions: Vec::new(),
            network_mode: NETWORK_MODE_BRIDGE.to_string(),
            declared_network_mode: None,
            cpu: None,
            memory: None,
            volumes: Vec::new(),
            placement_constraints: Vec::new(),
            requires_compatibilities: Vec::new(),
            task_role_arn: task_role_arn.map(ToString::to_string),
            execution_role_arn: None,
            pid_mode: None,
            ipc_mode: None,
            proxy_configuration: None,
            ephemeral_storage: None,
            runtime_platform: None,
            enable_fault_injection: None,
            trusted_execution_configuration: None,
            tags: Vec::new(),
            registered_by: "arn:aws:iam::000000000000:root".to_string(),
            registered_at: DateTime::from(SystemTime::UNIX_EPOCH),
            deregistered_at: None,
            delete_requested_at: None,
        }
    }

    /// A session credential for the rows below.
    fn session(expires_at: Option<SystemTime>) -> TaskRoleCredential {
        TaskRoleCredential::Session {
            access_key_id: "ASIACREDENTIALSPROBE".to_string(),
            secret_access_key: "credentials-secret-probe".to_string(),
            session_token: "credentials-token-probe".to_string(),
            expires_at,
        }
    }

    /// RULE: the path a task's containers carry is the credentials collection with that task's
    /// own id under it, and that path alone is the one this endpoint answers.
    #[test]
    fn the_endpoint_answers_the_path_of_its_own_task() {
        let task_id = "0a1b2c3d";
        // (case, the path asked for, whether it is this task's credentials)
        let rows: &[(&str, &str, bool)] = &[
            (
                "the path the task's own containers carry",
                "/v2/credentials/0a1b2c3d",
                true,
            ),
            (
                "the same path with a trailing separator",
                "/v2/credentials/0a1b2c3d/",
                true,
            ),
            ("another task's credentials", "/v2/credentials/9f8e7d6c", false),
            ("the collection itself", "/v2/credentials", false),
            ("a path under the task's own", "/v2/credentials/0a1b2c3d/role", false),
            ("the task metadata endpoint's own path", "/v4/0a1b2c3d", false),
            ("the root of the address", "/", false),
        ];
        for (case, path, expected) in rows {
            let answered = credentials_asked_for(path, task_id);
            assert_eq!(
                answered, *expected,
                "case {case:?}: expected {expected}, got {answered}"
            );
        }
        let carried = container_credentials_relative_uri(task_id);
        assert!(
            credentials_asked_for(&carried, task_id),
            "expected the endpoint to answer the very path it publishes, got {carried:?}"
        );
    }

    /// RULE: the variable is in the environment of a container of a task that resolved a task
    /// role, and the role it is resolved from is the override's where the placement carried one.
    ///
    /// The rows differ along WHERE the role comes from: the revision alone, an override over a
    /// revision that names one, an override over a revision that names none, and neither.
    #[test]
    fn the_variable_is_carried_by_a_task_that_resolved_a_task_role() {
        let definition_role = "arn:aws:iam::000000000000:role/fromTheRevision";
        let override_role = "arn:aws:iam::000000000000:role/fromTheOverride";
        // (case, the revision's member, the override's member, whether the variable is carried)
        let rows: &[(&str, Option<&str>, Option<&str>, bool)] = &[
            ("the revision's own role", Some(definition_role), None, true),
            (
                "an override over the revision's role",
                Some(definition_role),
                Some(override_role),
                true,
            ),
            (
                "an override over a revision naming none",
                None,
                Some(override_role),
                true,
            ),
            ("neither naming a role", None, None, false),
            (
                "a revision naming nothing but whitespace",
                Some("   "),
                None,
                false,
            ),
        ];
        let task_id = "a1b2c3d4";
        for (case, declared, overridden, expected) in rows {
            let definition = revision(*declared);
            let overrides = overridden.map(|arn| TaskOverride {
                task_role_arn: Some(arn.to_string()),
                ..TaskOverride::default()
            });
            let carried =
                container_credentials_variable(overrides.as_ref(), &definition, task_id);
            assert_eq!(
                carried.is_some(),
                *expected,
                "case {case:?}: expected the variable carried == {expected}, got {carried:?}"
            );
            if let Some((name, value)) = carried {
                assert_eq!(
                    name,
                    container_credentials_uri_variable(),
                    "case {case:?}: expected the variable Amazon ECS injects, got {name:?}"
                );
                assert_eq!(
                    value,
                    container_credentials_relative_uri(task_id),
                    "case {case:?}: expected the task's own credentials path, got {value:?}"
                );
            }
        }
    }

    /// RULE: the document carries the EFFECTIVE role and the session the task really holds, with
    /// the expiry that session was minted with — and a task holding no minted session of its
    /// role has no document at all, so neither the emulator's own credential nor anything
    /// standing in for one is ever served.
    #[test]
    fn only_a_minted_session_is_served_and_it_carries_the_effective_role() {
        let role_arn = "arn:aws:iam::000000000000:role/effective";
        // An instant with a FRACTION of a second on it, so the row pins the resolution the
        // expiry is reported at as well as the instant.
        let expires_at = SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_500);
        // (case, the credential the task holds, whether a document is served)
        let rows: &[(&str, Option<TaskRoleCredential>, bool)] = &[
            ("a minted session of the role", Some(session(Some(expires_at))), true),
            (
                "a session this emulator holds no expiry for",
                Some(session(None)),
                true,
            ),
            (
                "the emulator's own fallback credential",
                Some(TaskRoleCredential::Emulator),
                false,
            ),
            ("a task that resolved no role", Some(TaskRoleCredential::Absent), false),
            ("a task not vended for yet", None, false),
        ];
        for (case, credential, expected) in rows {
            let document = credentials_document(role_arn, credential.as_ref());
            assert_eq!(
                document.is_some(),
                *expected,
                "case {case:?}: expected a document == {expected}, got {document:?}"
            );
            let Some(document) = document else {
                continue;
            };
            assert_eq!(
                document[ROLE_ARN_MEMBER].as_str(),
                Some(role_arn),
                "case {case:?}: expected the effective role in {document}"
            );
            assert_eq!(
                document[ACCESS_KEY_ID_MEMBER].as_str(),
                Some("ASIACREDENTIALSPROBE"),
                "case {case:?}: expected the session's own key id in {document}"
            );
            assert_eq!(
                document[SECRET_ACCESS_KEY_MEMBER].as_str(),
                Some("credentials-secret-probe"),
                "case {case:?}: expected the session's own secret in {document}"
            );
            assert_eq!(
                document[TOKEN_MEMBER].as_str(),
                Some("credentials-token-probe"),
                "case {case:?}: expected the session's own token in {document}"
            );
        }
        // The expiry reported is the one the session was minted with, at the resolution a
        // credential's expiry is reported at: whole seconds since the epoch, as the token
        // service reports the expiry of this very session.
        let minted = credentials_document(role_arn, Some(&session(Some(expires_at))))
            .expect("a minted session has a document");
        let expected = super::super::task_events::date_time_text(DateTime::from_secs(1_700_000_000));
        assert_eq!(
            minted[EXPIRATION_MEMBER].as_str().map(ToString::to_string),
            expected,
            "expected the session's own expiry at whole-second resolution, got {minted}"
        );
        // And a session this emulator holds no expiry for reports none, rather than one nothing
        // backs.
        let undated = credentials_document(role_arn, Some(&session(None)))
            .expect("a session with no expiry still has a document");
        assert!(
            undated.get(EXPIRATION_MEMBER).is_none(),
            "expected no expiry at all, got {undated}"
        );
    }

    /// RULE: no debug form of the endpoint carries the credential it serves — what it carries is
    /// the task whose endpoint it is.
    #[test]
    fn the_endpoints_debug_form_carries_no_credential() {
        let engine = ::engine::InMemoryEngine::new();
        let endpoint = ContainerCredentialsEndpoint::new(
            engine.state::<ComAmazonawsEcsAmazonec2containerservicev20141113State>(),
            "arn:aws:ecs:us-west-2:000000000000:task/probe/0".to_string(),
        );
        let written = format!("{endpoint:?}");
        assert!(
            written.contains("probe"),
            "expected the task the endpoint belongs to in {written:?}"
        );
        for secret in ["ASIACREDENTIALSPROBE", "credentials-secret-probe"] {
            assert!(
                !written.contains(secret),
                "expected no part of a credential in {written:?}, found {secret:?}"
            );
        }
    }
}
