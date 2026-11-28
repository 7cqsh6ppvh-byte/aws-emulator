// SPDX-License-Identifier: CC0-1.0

//! Which target status `UpdateContainerInstancesState` accepts, and how it words the refusal
//! of one it does not — driven end to end over the shared wire harness in
//! [`crate::ecs_wire`].
//!
//! # The rule under test
//!
//! > `UpdateContainerInstancesStateRequest$status` targets the `ContainerInstanceStatus` enum,
//! > which carries five values (`smithy_query(query="shape",
//! > shape="ContainerInstanceStatus")`: ACTIVE, DRAINING, REGISTERING, DEREGISTERING,
//! > REGISTRATION_FAILED), but "the only valid values for this action are ACTIVE and
//! > DRAINING": the other three report a stage of registration that is the agent's to reach
//! > and no caller's to set. A target outside the two is refused HTTP 400
//! > `InvalidParameterException` with the sentence `Container instances status should be one of
//! > [ACTIVE,DRAINING]` — whose subject is the container instances the request carries, since
//! > that is the field the status is being set on — and the instance is left in the status it
//! > was in.
//!
//! # What the rows span
//!
//! Every value of the modelled enum, so each of the three reportable-but-unsettable ones is a
//! row of its own beside the two this action governs, driven against a container instance
//! registered through the agent's own operation and read back through
//! `DescribeContainerInstances`. The refused rows are sent while the instance sits in each of
//! the two accepted statuses, so the refusal is asserted not to move it either way.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{create_cluster, list, ok, refusal, register_instance, service, string};

/// The cluster the instance of this suite is registered into.
const CLUSTER: &str = "instancetargetstatus";

/// The id of the EC2 instance its agent registers as.
const INSTANCE_ID: &str = "i-0123456789abcdef0";

/// The modelled error a client fault of this operation takes.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The sentence a target outside the two this action governs is refused with. Spelled out
/// here rather than imported, so a wrong wording in the implementation cannot make this suite
/// pass.
const STATUS_SET: &str = "Container instances status should be one of [ACTIVE,DRAINING]";

/// The two statuses this action may move an instance to.
const ACCEPTED: [&str; 2] = ["ACTIVE", "DRAINING"];

/// The other three values the modelled enum carries: each is a status a container instance
/// can be REPORTED in, and none of them is a target a caller may ask for.
const REPORTABLE_ONLY: [&str; 3] = ["REGISTERING", "DEREGISTERING", "REGISTRATION_FAILED"];

/// A router holding one cluster with one registered container instance, and that instance's
/// ARN.
async fn fixture() -> (MultiServiceRouter, String) {
    let router = service();
    create_cluster(&router, CLUSTER, "fixture").await;
    let arn = register_instance(&router, CLUSTER, INSTANCE_ID, "fixture").await;
    (router, arn)
}

/// The `status` `DescribeContainerInstances` reports for `instance_arn`.
async fn reported_status(
    router: &MultiServiceRouter,
    instance_arn: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": CLUSTER, "containerInstances": [instance_arn] }),
        case,
    )
    .await;
    let instances = list(&body, "containerInstances", case);
    let instance = instances
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected the instance back, got {body}"));
    string(instance, "status", case)
}

#[tokio::test]
async fn a_target_status_outside_the_two_this_action_governs_is_refused_and_moves_nothing() {
    let (router, instance_arn) = fixture().await;

    // The instance starts in the status its registration left it in, and each accepted target
    // moves it there: the two rows this action governs.
    for accepted in ACCEPTED {
        let case = format!("asking for {accepted}");
        let body = ok(
            &router,
            "UpdateContainerInstancesState",
            json!({
                "cluster": CLUSTER,
                "containerInstances": [instance_arn.clone()],
                "status": accepted,
            }),
            &case,
        )
        .await;
        assert!(
            list(&body, "failures", &case).is_empty(),
            "case {case:?}: expected no failure, got {body}"
        );
        let updated = list(&body, "containerInstances", &case);
        assert_eq!(
            updated.len(),
            1,
            "case {case:?}: expected the instance back, got {body}"
        );
        assert_eq!(
            string(&updated[0], "status", &case),
            accepted,
            "case {case:?}: expected the instance to be moved, got {body}"
        );
        assert_eq!(
            reported_status(&router, &instance_arn, &case).await,
            accepted,
            "case {case:?}: expected the stored instance to report the new status"
        );

        // And from THAT status, each of the three reportable-but-unsettable values is refused
        // with the one sentence, leaving the instance where it is.
        for refused in REPORTABLE_ONLY {
            let case = format!("asking for {refused} while the instance is {accepted}");
            let (code, message) = refusal(
                &router,
                "UpdateContainerInstancesState",
                json!({
                    "cluster": CLUSTER,
                    "containerInstances": [instance_arn.clone()],
                    "status": refused,
                }),
                &case,
            )
            .await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_PARAMETER, STATUS_SET),
                "case {case:?}: expected the accepted-target refusal, got {code:?} with \
                 {message:?}"
            );
            assert_eq!(
                reported_status(&router, &instance_arn, &case).await,
                accepted,
                "case {case:?}: a refused call must leave the instance where it was"
            );
        }
    }
}
