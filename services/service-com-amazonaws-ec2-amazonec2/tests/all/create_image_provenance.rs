// SPDX-License-Identifier: CC0-1.0

//! The PROVENANCE an AMI created from an instance records, end to end over the wire.
//!
//! THE RULE: "creates an Amazon EBS-backed AMI from an Amazon EBS-backed instance"
//! (`CreateImage`), so the image it creates was made FROM that instance and from the AMI that
//! instance runs: the modelled `Image` reports "the ID of the instance that the AMI was created
//! from if the AMI was created using CreateImage" (`SourceInstanceId`), "the ID of the source
//! AMI from which the AMI was created" (`SourceImageId`) and "the Region of the source AMI"
//! (`SourceImageRegion`) — the three members a client audits where an AMI came from with. Each
//! is read off the instance the create imaged rather than chosen: the instance's own id, the
//! AMI its launch recorded, and the Region that AMI lives in, which is the Region the instance
//! was launched in.
//!
//! The rows span what the rule generalises over: the architecture of the AMI the instance was
//! launched from, an AMI id the account can see no image for (the launch is still served, and
//! the provenance is still the id it recorded), and the Region the instance was imaged in — so
//! no row's answer can come from a fixed value.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    call, element, emulator, filters, indexed, launch_type_for_image,
};

/// The Region most rows sign for.
const REGION: &str = "us-west-2";

/// A second Region, for the row that asserts the Region a source AMI is reported in is the one
/// the instance ran in rather than a fixed value.
const OTHER_REGION: &str = "eu-west-1";

/// An AMI id of the right FORM that this account holds no image for: a launch naming it is
/// still served, so an AMI made of that instance still records the id the launch recorded.
const UNHELD_AMI: &str = "ami-0123456789abcdef0";

/// How long a row waits for a state the service's own clock owes before giving up. Generous:
/// what is asserted is the CONDITION, never how fast the host reached it.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);

/// How long a row waits between two reads while polling for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The state an instance has to be in to be imaged — "either running or stopped".
const RUNNING: &str = "running";

/// One form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One call that has to succeed, answering its body.
async fn ec2_ok(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, region, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with {body}"
    );
    body
}

/// One AMI of `architecture` the account's own published catalog holds in `region`, read from
/// the service rather than written here.
async fn published_image(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    architecture: &str,
) -> String {
    let mut params = vec![p("Owner.1", "amazon")];
    params.extend(filters(&[("architecture", &[architecture])]));
    let body = ec2_ok(router, region, case, "DescribeImages", &params).await;
    element(&body, "imageId").unwrap_or_else(|| {
        panic!("case {case:?}: the catalog must publish an {architecture} image: {body}")
    })
}

/// Launch one instance from `image_id` in `region` and answer it once it is RUNNING, which is a
/// move the service's own clock makes and this polls for.
async fn running_instance(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    image_id: &str,
) -> String {
    let mut params = vec![p("ImageId", image_id), p("MinCount", "1"), p("MaxCount", "1")];
    params.extend(launch_type_for_image(router, region, case, image_id).await);
    let body = ec2_ok(router, region, case, "RunInstances", &params).await;
    let instance_id = element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: the launch must report its instance: {body}"));
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let state = super::ec2_query::described_instance_state(router, region, &instance_id).await;
        if state == RUNNING {
            return instance_id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} must reach {RUNNING}, got {state:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: the AMI `CreateImage` makes of an instance records the instance it was created from,
/// the AMI that instance was launched from, and the Region of that AMI.
#[tokio::test]
async fn an_ami_created_from_an_instance_records_its_provenance() {
    let (router, _engine) = emulator();

    // (case, the Region the instance is launched and imaged in, the architecture of the
    // published AMI it runs — and `None` for the row that launches an AMI id the account can
    // see no image for)
    let rows: &[(&str, &str, Option<&str>)] = &[
        (
            "an instance launched from a published x86_64 AMI",
            REGION,
            Some("x86_64"),
        ),
        (
            "an instance launched from a published arm64 AMI",
            REGION,
            Some("arm64"),
        ),
        (
            "an instance launched from an AMI id the account holds no image for",
            REGION,
            None,
        ),
        (
            "an instance imaged in another Region",
            OTHER_REGION,
            Some("x86_64"),
        ),
    ];

    for (index, (case, region, architecture)) in rows.iter().enumerate() {
        let image_id = match architecture {
            Some(architecture) => published_image(&router, region, case, architecture).await,
            None => UNHELD_AMI.to_string(),
        };
        let instance_id = running_instance(&router, region, case, &image_id).await;
        let created = ec2_ok(
            &router,
            region,
            case,
            "CreateImage",
            &[
                p("InstanceId", &instance_id),
                p("Name", &format!("provenance-image-{index}")),
            ],
        )
        .await;
        let created_id = element(&created, "imageId")
            .unwrap_or_else(|| panic!("case {case:?}: the create must report an imageId: {created}"));

        let described = ec2_ok(
            &router,
            region,
            case,
            "DescribeImages",
            &indexed("ImageId", &[&created_id]),
        )
        .await;
        assert_eq!(
            element(&described, "sourceInstanceId").as_deref(),
            Some(instance_id.as_str()),
            "case {case:?}: expected the instance the AMI was created from, got {described}"
        );
        assert_eq!(
            element(&described, "sourceImageId").as_deref(),
            Some(image_id.as_str()),
            "case {case:?}: expected the AMI the instance was launched from, got {described}"
        );
        assert_eq!(
            element(&described, "sourceImageRegion").as_deref(),
            Some(*region),
            "case {case:?}: expected the Region of the source AMI, got {described}"
        );
    }
}
