// SPDX-License-Identifier: CC0-1.0

//! Which AMI an instance reports it was launched from, read back where a later caller sees it.
//!
//! The rule under test: "The ID of the AMI used to launch the instance" (`Instance$ImageId`)
//! is the image the launch RAN FROM — the `ImageId` the request named, or, for a value of the
//! `resolve:ssm:` form, the AMI that parameter resolved to on launch ("The Systems Manager
//! parameter will resolve to an AMI ID on launch", `RunInstancesRequest$ImageId`) — kept on
//! the instance and projected UNCHANGED by every read of it, for as long as the account holds
//! that instance. Nothing substitutes an image of the service's own for it: an id the account
//! can see no image for is still the id the instance was launched from, and no read and no
//! state the clock moves the instance to rewrites it.
//!
//! The rows span what the rule generalises over:
//!
//! * which FORM the launch's `ImageId` takes — an id EC2 issues that the account holds a
//!   published image for, ids it holds no image for, and a published Systems Manager
//!   parameter reference, whose instance must report the AMI it resolved to and never the
//!   reference;
//! * which READ reports it — the launch's own answer, a `DescribeInstances` naming the
//!   instance, and a `DescribeInstances` narrowed by the `image-id` filter, which selects on
//!   the value the launch stored;
//! * which STATE the instance is in when it is read — `pending`, `running`, `stopped`,
//!   `running` again and `terminated`, each waited for by looking again rather than by
//!   sleeping a span.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, SSM_IMAGE_ALIAS_PREFIX, TRANSITION_DELAY,
};

use super::ec2_query::{
    call, described_instance_state, element, elements, filters, indexed, launch_type_for_image,
};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-west-2";

/// An AMI id of the form EC2 issues that this account holds no image for: a launch takes it,
/// and what the instance reports for it is exactly what the rule is about.
const UNHELD_AMI: &str = "ami-0123456789abcdef0";

/// A second such id, differing from [`UNHELD_AMI`] in every digit, so a row cannot pass by
/// reading one value twice.
const OTHER_UNHELD_AMI: &str = "ami-0fedcba987654321f";

/// The state a launch answers with, before the clock owes the instance `running`.
const PENDING: &str = "pending";

/// The states the instance passes through in the lifecycle test.
const RUNNING: &str = "running";
const STOPPED: &str = "stopped";
const TERMINATED: &str = "terminated";

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One call signed for the Region this suite works in.
async fn op(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// The same call, having first asserted it was served.
async fn ok(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = op(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// Launch one instance from `image_id`, and answer `(instanceId, the imageId the launch
/// reported)`.
///
/// `runs` is the AMI the launch really runs from — the same value for a request naming an AMI
/// id, and the resolved AMI for one naming a parameter — so the launch can name an instance
/// type of that AMI's architecture, read off the AMI rather than written here.
async fn launch(
    case: &str,
    router: &MultiServiceRouter,
    image_id: &str,
    runs: &str,
) -> (String, String) {
    let mut params = vec![
        p("ImageId", image_id),
        p("MinCount", "1"),
        p("MaxCount", "1"),
    ];
    params.extend(launch_type_for_image(router, REGION, case, runs).await);
    let body = ok(case, router, "RunInstances", &params).await;
    let instance_id = element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: no <instanceId> in {body}"));
    let reported = element(&body, "imageId")
        .unwrap_or_else(|| panic!("case {case:?}: no <imageId> in {body}"));
    (instance_id, reported)
}

/// The `imageId` every instance of a `DescribeInstances` naming `instance_id` reports.
async fn described_image_ids(
    case: &str,
    router: &MultiServiceRouter,
    instance_id: &str,
) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeInstances",
        &indexed("InstanceId", &[instance_id]),
    )
    .await;
    elements(&body, "imageId")
}

/// The instances a `DescribeInstances` narrowed by `image-id` reports.
async fn selected_by_image_id(
    case: &str,
    router: &MultiServiceRouter,
    image_id: &str,
) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeInstances",
        &filters(&[("image-id", &[image_id])]),
    )
    .await;
    elements(&body, "instanceId")
}

/// Look again until `instance_id` reports `wanted`, or a deadline far past the service's own
/// transition span passes: what is waited on is the STATE the instance reports, never a span
/// of time, so nothing here depends on how fast the host runs.
async fn poll_until_state(case: &str, router: &MultiServiceRouter, instance_id: &str, wanted: &str) {
    let deadline = Instant::now() + TRANSITION_DELAY * 120;
    loop {
        let reported = described_instance_state(router, REGION, instance_id).await;
        if reported == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} never reached {wanted:?}, last reported {reported:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The AMIs the account really holds, read out of the published catalog through the operation
/// that owns it — never values written here.
async fn published_images(router: &MultiServiceRouter) -> Vec<String> {
    let body = ok(
        "the published catalog",
        router,
        "DescribeImages",
        &indexed("Owner", &["amazon"]),
    )
    .await;
    let images = elements(&body, "imageId");
    assert!(
        !images.is_empty(),
        "the published catalog must publish at least one image: {body}"
    );
    images
}

/// The public Systems Manager parameter names this account resolves an image under, read out
/// of the store the launch path reads, as `(parameter, the AMI it names)`.
fn published_parameters(engine: &engine::InMemoryEngine) -> Vec<(String, String)> {
    engine
        .state::<Ec2State>()
        .lock()
        .public_ssm_parameter_image_ids(engine::emulator_account_id())
        .into_iter()
        .collect()
}

/// One row of the form table: the case, the `ImageId` the launch carries, the AMI it runs
/// from, and the `imageId` every read of the instance must report.
type FormRow = (String, String, String, String);

/// Every form a launch's `ImageId` takes is reported back unchanged — by the launch, by a
/// describe naming the instance, and by the `image-id` filter that selects on it.
#[tokio::test]
async fn every_launch_image_form_is_reported_back_unchanged() {
    let (router, engine) = super::ec2_query::emulator();
    let parameters = published_parameters(&engine);
    let (parameter, parameter_image) = parameters
        .first()
        .cloned()
        .expect("the catalog must publish at least one parameter name");
    let alias = format!("{SSM_IMAGE_ALIAS_PREFIX}{parameter}");
    // A published image OTHER than the one that parameter resolves to, so the two rows below
    // name two different AMIs and neither can pass by reading the other's instance.
    let catalog_image = published_images(&router)
        .await
        .into_iter()
        .find(|image_id| image_id != &parameter_image)
        .expect("the catalog must publish an image beside the one the parameter names");

    let rows: Vec<FormRow> = vec![
        (
            "a published AMI the account holds".to_string(),
            catalog_image.clone(),
            catalog_image.clone(),
            catalog_image.clone(),
        ),
        (
            "an issued id the account holds no image for".to_string(),
            UNHELD_AMI.to_string(),
            UNHELD_AMI.to_string(),
            UNHELD_AMI.to_string(),
        ),
        (
            "a second such id".to_string(),
            OTHER_UNHELD_AMI.to_string(),
            OTHER_UNHELD_AMI.to_string(),
            OTHER_UNHELD_AMI.to_string(),
        ),
        (
            format!("the published parameter {parameter}"),
            alias.clone(),
            parameter_image.clone(),
            parameter_image.clone(),
        ),
    ];

    for (case, asked, runs, expected) in &rows {
        let (instance_id, reported) = launch(case, &router, asked, runs).await;
        assert_eq!(
            &reported, expected,
            "case {case:?}: expected the launch to report the AMI it runs from {expected:?}, \
             got {reported:?}"
        );
        let read_back = described_image_ids(case, &router, &instance_id).await;
        assert_eq!(
            read_back,
            vec![expected.clone()],
            "case {case:?}: expected DescribeInstances to report {expected:?}, got {read_back:?}"
        );
        let selected = selected_by_image_id(case, &router, expected).await;
        assert!(
            selected.contains(&instance_id),
            "case {case:?}: the image-id filter on {expected:?} must select {instance_id}, \
             got {selected:?}"
        );
        // A launch given a parameter reference reports the AMI it resolved to and never the
        // reference, so a filter on the value the REQUEST carried selects the instance only
        // where that value is itself the AMI the launch ran from.
        let selected_by_request_value = selected_by_image_id(case, &router, asked)
            .await
            .contains(&instance_id);
        assert_eq!(
            selected_by_request_value,
            asked == expected,
            "case {case:?}: the image-id filter on {asked:?} must select {instance_id} only \
             where that value is the AMI the launch ran from ({expected:?})"
        );
    }

    // The rows are distinct images, so no instance can be reported under another's id: each
    // filter selects exactly the one instance its row launched.
    for (case, _, _, expected) in &rows {
        let selected = selected_by_image_id(case, &router, expected).await;
        assert_eq!(
            selected.len(),
            1,
            "case {case:?}: expected exactly one instance launched from {expected:?}, got \
             {selected:?}"
        );
    }
}

/// The AMI an instance reports does not move with the instance: it is the launch's image at
/// every state the instance reaches, from the `pending` the launch answers to the
/// `terminated` it ends in.
#[tokio::test]
async fn the_reported_image_survives_every_state_the_instance_reaches() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "the life of one instance";
    let image_id = published_images(&router)
        .await
        .into_iter()
        .next()
        .expect("a non-empty catalog has a first image");
    let (instance_id, reported) = launch(case, &router, &image_id, &image_id).await;
    assert_eq!(
        reported, image_id,
        "case {case:?}: expected the launch to report {image_id:?}, got {reported:?}"
    );

    // (the state the instance is in, the call that takes it to the next one)
    let stages: Vec<(&str, Option<&str>)> = vec![
        (PENDING, None),
        (RUNNING, Some("StopInstances")),
        (STOPPED, Some("StartInstances")),
        (RUNNING, Some("TerminateInstances")),
        (TERMINATED, None),
    ];

    for (state, next) in stages {
        // Every state but the one the launch answered is WAITED FOR by looking again, so the
        // read below really happens with the instance in that state.
        if state != PENDING {
            poll_until_state(case, &router, &instance_id, state).await;
        }
        let read_back = described_image_ids(case, &router, &instance_id).await;
        assert_eq!(
            read_back,
            vec![image_id.clone()],
            "case {case:?}: in state {state:?} the instance must still report {image_id:?}, \
             got {read_back:?}"
        );
        if let Some(action) = next {
            let _ = ok(case, &router, action, &indexed("InstanceId", &[&instance_id])).await;
        }
    }
}
