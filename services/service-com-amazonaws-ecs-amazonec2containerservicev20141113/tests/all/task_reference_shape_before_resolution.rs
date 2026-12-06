// SPDX-License-Identifier: CC0-1.0

//! WHEN the refusal a `task` identifier earns is decided — driven end to end over the shared
//! wire harness in [`crate::ecs_wire`].
//!
//! # The rule under test
//!
//! > Which malformed-identifier sentence a `task` reference earns is decided from the SHAPE of
//! > the value the REQUEST carried, before the cluster it names or the task it names is
//! > resolved against anything the store holds. A member documented as taking "the task ID or
//! > full Amazon Resource Name (ARN)" of a task takes two forms, and the ARN form is an ARN of
//! > this service's own namespace: a value spelled as an ARN of ANOTHER namespace is neither
//! > form, so it is refused as the ARN it is (`Invalid service in ARN`) and never measured
//! > against the rule the other form carries, the id's length — whatever cluster the request
//! > names and whether that cluster exists at all. Only a value whose shape IS a task
//! > identifier's goes on to be resolved, and is then refused for what resolution finds: the
//! > cluster's own refusal when the cluster is absent, the task's when the cluster holds no
//! > such task.
//!
//! # What the rows span
//!
//! [`crate::reference_arn_namespace_shape`] already spans WHICH sentence each class of value
//! earns against a cluster that exists, and
//! [`crate::task_identifier_and_state_refusals`] the same for the task's own state; this suite
//! is about the ORDER, so every row but the last names a cluster nothing holds — the condition
//! that would otherwise be reported instead. The rows differ along the namespace the value
//! names (a queue, a function and a table service), the partition it is spelled in, the
//! resource the ARN spells (one shaped exactly like a task ARN of this service, one shaped like
//! nothing of it), the id it ends in (each length a task id has, and one of neither), and the
//! class of malformed identifier — against the two controls that reach resolution and are
//! refused by what it found.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{create_cluster, refusal, service, ACCOUNT, SIGNED_REGION};

/// The one cluster this suite creates.
const CLUSTER: &str = "shapeorder";

/// A cluster name nothing in this suite creates, so a request naming it resolves no cluster.
const ABSENT_CLUSTER: &str = "shapeorderabsent";

/// The modelled error every malformed identifier of this operation is refused under.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The modelled error a request whose cluster resolves nothing is refused under — the answer a
/// value that got PAST the shape rules reaches.
const CLUSTER_NOT_FOUND: &str = "ClusterNotFoundException";

/// The sentence a value spelled as an ARN of another service's namespace earns.
const INVALID_SERVICE_IN_ARN: &str = "Invalid service in ARN";

/// The sentence a bare id of neither length a task id has earns.
const TASK_ID_LENGTH: &str = "taskId length should be one of [32,36]";

/// The sentence an identifier that ends in the separator its segments are divided by earns.
const ARN_ENDS_WITH_SEPARATOR: &str = "Invalid identifier: ARN ends with a separator";

/// The sentence a well-formed task identifier that names no task of the cluster earns.
const TASK_NOT_FOUND: &str = "The referenced task was not found";

/// A 32-digit hexadecimal task id, the form Amazon ECS mints without the hyphens.
const BARE_ID: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";

/// The same id in the 36-character hyphenated form a task id also takes.
const HYPHENATED_ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

/// One row: the cluster the request names, the `task` identifier it carries, and the refusal
/// that pair earns.
struct Row {
    case: &'static str,
    cluster: &'static str,
    task: String,
    code: &'static str,
    /// The sentence the refusal must carry, or `None` where the row only has to reach a
    /// DIFFERENT class of refusal than the malformed-identifier sentences.
    message: Option<&'static str>,
}

/// A router holding [`CLUSTER`] and nothing else. No row places a task: every refusal below is
/// decided before anything is resolved, and the two controls are refused by what resolution
/// found rather than by what the cluster holds.
async fn fixture() -> MultiServiceRouter {
    let router = service();
    create_cluster(&router, CLUSTER, "fixture").await;
    router
}

#[tokio::test]
async fn which_sentence_a_task_identifier_earns_is_decided_before_it_is_resolved() {
    let router = fixture().await;

    let rows: [Row; 8] = [
        Row {
            // A namespace that is not this one is wrong whatever the request's OTHER identifier
            // resolves to, so the shape is what is reported rather than the cluster's absence.
            case: "a queue service's ARN shaped like a task ARN",
            cluster: ABSENT_CLUSTER,
            task: format!("arn:aws:sqs:{SIGNED_REGION}:{ACCOUNT}:task/{ABSENT_CLUSTER}/{BARE_ID}"),
            code: INVALID_PARAMETER,
            message: Some(INVALID_SERVICE_IN_ARN),
        },
        Row {
            case: "a function service's ARN, whose resource is nothing of this service",
            cluster: ABSENT_CLUSTER,
            task: format!("arn:aws:lambda:{SIGNED_REGION}:{ACCOUNT}:function:stopper"),
            code: INVALID_PARAMETER,
            message: Some(INVALID_SERVICE_IN_ARN),
        },
        Row {
            case: "a table service's ARN, naming no task-shaped resource at all",
            cluster: ABSENT_CLUSTER,
            task: format!("arn:aws:dynamodb:{SIGNED_REGION}:{ACCOUNT}:table/{CLUSTER}"),
            code: INVALID_PARAMETER,
            message: Some(INVALID_SERVICE_IN_ARN),
        },
        Row {
            case: "another partition's queue service ARN, ending in the hyphenated id form",
            cluster: ABSENT_CLUSTER,
            task: format!(
                "arn:aws-us-gov:sqs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{HYPHENATED_ID}"
            ),
            code: INVALID_PARAMETER,
            message: Some(INVALID_SERVICE_IN_ARN),
        },
        Row {
            // An ARN of another namespace ending in an id of NEITHER length: the length rule
            // belongs to the bare-id form, so it is not what such a value is measured against.
            case: "another namespace's ARN ending in an id of neither length",
            cluster: ABSENT_CLUSTER,
            task: format!("arn:aws:sqs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/toosh0rt"),
            code: INVALID_PARAMETER,
            message: Some(INVALID_SERVICE_IN_ARN),
        },
        Row {
            // The other two malformed classes are decided from the request alone as well, so
            // neither is overtaken by the absence of the cluster the request named.
            case: "this service's own task ARN ending in the separator",
            cluster: ABSENT_CLUSTER,
            task: format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{ABSENT_CLUSTER}/"),
            code: INVALID_PARAMETER,
            message: Some(ARN_ENDS_WITH_SEPARATOR),
        },
        Row {
            case: "a bare id of neither length a task id has",
            cluster: ABSENT_CLUSTER,
            task: BARE_ID.chars().take(31).collect(),
            code: INVALID_PARAMETER,
            message: Some(TASK_ID_LENGTH),
        },
        Row {
            // The CONTROL for the ordering: this service's own ARN, well formed, is a value the
            // operation goes on to RESOLVE — so an absent cluster is reported as the absent
            // cluster it is, under its own error code, rather than as a malformed identifier.
            case: "this service's own task ARN, well formed, against the absent cluster",
            cluster: ABSENT_CLUSTER,
            task: format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{ABSENT_CLUSTER}/{BARE_ID}"),
            code: CLUSTER_NOT_FOUND,
            message: None,
        },
    ];

    for row in &rows {
        let case = row.case;
        let (code, message) = refusal(
            &router,
            "StopTask",
            json!({ "cluster": row.cluster, "task": row.task.clone() }),
            case,
        )
        .await;
        assert_eq!(
            code.as_str(),
            row.code,
            "case {case:?}: expected the error class this identifier earns, got {code:?} with \
             {message:?}"
        );
        match row.message {
            Some(sentence) => assert_eq!(
                message.as_str(),
                sentence,
                "case {case:?}: expected the sentence this class of identifier earns, got \
                 {message:?}"
            ),
            None => assert!(
                ![
                    INVALID_SERVICE_IN_ARN,
                    ARN_ENDS_WITH_SEPARATOR,
                    TASK_ID_LENGTH
                ]
                .contains(&message.as_str()),
                "case {case:?}: a value whose shape is a task identifier's earns none of the \
                 malformed-identifier sentences, got {message:?}"
            ),
        }
    }

    // The second control: the same well-formed identifier against the cluster that IS there
    // resolves, and is then refused for what resolution found — the task the cluster does not
    // hold. The two controls together place the shape rules strictly before both lookups.
    let case = "this service's own task ARN against the cluster that exists";
    let (code, message) = refusal(
        &router,
        "StopTask",
        json!({
            "cluster": CLUSTER,
            "task": format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{BARE_ID}"),
        }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (INVALID_PARAMETER, TASK_NOT_FOUND),
        "case {case:?}: expected the refusal resolution found, got {code:?} with {message:?}"
    );
}
