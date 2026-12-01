// SPDX-License-Identifier: CC0-1.0

//! The same rule as [`crate::application_autoscaling_ecs_converged_service_settles_its_movement`],
//! on the axis that suite's rows do not cross: a movement that lands EXACTLY on the floor of the
//! window the scalable target was registered with.
//!
//! RULE: a movement settles once the service that owns the scaled resource is running the count
//! the movement set, and a capacity the registered window still admits is a capacity the
//! movement sets as asked — `MinCapacity` is "the minimum value to scale to in response to a
//! scale-in activity", so a step that comes to exactly that value is applied whole, the service
//! converges on it (`Service$runningCount` reaching `Service$desiredCount` with
//! `Service$pendingCount` back to zero, its `PRIMARY` deployment `COMPLETED`, and one `RUNNING`
//! task of the caller's own subnet per unit of the count), and the activity recorded for it
//! reaches the terminal `Successful` with an `EndTime` just as a movement inside the window does.
//!
//! The row drives the SAME runner the sibling suite's rows do
//! ([`crate::application_autoscaling_ecs_converged_service_settles_its_movement::a_converged_service_settles_its_movement`]),
//! so the two suites differ in their rows and not in what they assert — a movement onto the
//! window's floor is one more input to the one rule, not a rule of its own. It lives in its own
//! file because every file under `core/router/tests/all/` is one suite of the shared test target.

use crate::application_autoscaling_ecs_converged_service_settles_its_movement::{
    a_converged_service_settles_its_movement, Row, BUSYBOX_IMAGE,
};

/// The smallest count above one, in a block of its own, scaled in by half: one task of the two,
/// which takes the capacity to exactly the `MinCapacity` the target is registered with.
const TWO_TASKS_ONTO_THE_FLOOR: Row = Row {
    case: "two tasks scaled in by half, onto the registered floor",
    image: BUSYBOX_IMAGE,
    command: &["sh", "-c", "sleep 3600"],
    starting: 2,
    percent: -50,
    magnitude: None,
    scaled: 1,
    vpc_cidr: "10.122.0.0/16",
    subnet_cidr: "10.122.9.0/28",
};

#[tokio::test]
async fn a_movement_onto_the_registered_floor_settles_on_its_converged_service() {
    a_converged_service_settles_its_movement(&TWO_TASKS_ONTO_THE_FLOOR).await;
}
