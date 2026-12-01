// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP cover for what the AMI an Image Builder build produces DESCRIBES.
//!
//! Every case drives the real wire path (the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers) with the emulator's own Amazon
//! EC2 mounted beside imagebuilder on one engine, exactly the way the assembled emulator runs
//! them — because the AMI a build produces is EC2's resource, so every member asserted here is
//! one EC2 itself answers for, read back through `ec2:DescribeImages`.
//!
//! THE RULE: an image build runs on an EC2 instance — an infrastructure configuration is "the
//! environment in which your image will be built and tested" and names the network of "the
//! instance used to customize your Amazon EC2 AMI", a recipe's `parentImage` is "the base image
//! for customizations specified in the image recipe" and its `blockDeviceMappings` are the
//! devices that instance is launched with — and the AMI it hands back is the image EC2 makes OF
//! that instance (`ec2:CreateImage`, "creates an Amazon EBS-backed AMI from an Amazon
//! EBS-backed instance"). So every member of that AMI is its own registration: the architecture
//! of the instance that was imaged, an Amazon EBS root device restored from a snapshot of that
//! instance's root volume as the recipe sized it, the virtualization type and the
//! enhanced-networking, boot-mode and IMDS attributes of the base image it ran, the provenance
//! of the instance and the AMI it was launched from, and the tags Image Builder applies to what
//! it creates beside the ones the build's configuration asked for.
//!
//! The rows span what that rule generalises over: the architecture of the base image (which
//! decides the instance the build runs on), whether the recipe describes the devices of that
//! instance, and whether the build's distribution configuration tags the output AMI.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every case signs for; the resources it creates carry it.
const REGION: &str = "us-west-2";

/// How long a case waits for a condition it polls for before giving up. Generous: a build
/// passes through several spans (`crate::state::IMAGE_BUILD_SPAN`) and what a case asserts is
/// the CONDITION it polls for, never how fast the host reached it.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);

/// How long a case waits between two reads while polling for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The tag Image Builder files the ARN of the build that produced a resource under, and the
/// tag it marks a resource it created itself with — two of the keys the service reserves for
/// its own use ("Tag keys can't begin with `aws:` or match one of the following reserved keys:
/// CreatedBy, Ec2ImageBuilderArn, Name, or Tags", the `resourceTags` member).
const EC2_IMAGE_BUILDER_ARN_TAG: &str = "Ec2ImageBuilderArn";

/// See [`EC2_IMAGE_BUILDER_ARN_TAG`].
const CREATED_BY_TAG: &str = "CreatedBy";

/// The value that tag carries: this service, under the name AWS publishes it as.
const CREATED_BY_VALUE: &str = "EC2 Image Builder";

/// The root device type an AMI created from an Amazon EBS-backed instance reports
/// (`ec2:Image`'s `RootDeviceType`, one of `ebs | instance-store`).
const EBS_ROOT_DEVICE_TYPE: &str = "ebs";

/// A build component document: one `build` phase, which is all a recipe these cases reference
/// needs in order to report a platform.
const BUILD_DOCUMENT: &str = "name: HelloWorld\nschemaVersion: 1.0\nphases:\n  - name: build\n    steps:\n      - name: Greet\n        action: ExecuteBash\n        inputs:\n          commands:\n            - echo hello\n";

/// The status a build reports once it has run every stage
/// (`crate::state::IMAGE_STATUS_AVAILABLE`).
const AVAILABLE_STATUS: &str = "AVAILABLE";

/// One case: the base image the build runs on, what its recipe says about the devices of the
/// build instance, and what its distribution configuration asks of the output AMI.
struct Row {
    /// The case name every assertion of the row names.
    case: &'static str,
    /// The architecture of the published base image the build runs on, which decides the
    /// instance type the build instance is launched as and so the AMI's own architecture
    /// (`ec2:DescribeInstanceTypes`' `processor-info.supported-architecture`).
    architecture: &'static str,
    /// The size, in GiB, the recipe's own block device mapping gives the build instance's root
    /// volume — and `None` for a recipe that describes no device, which leaves the base image's
    /// own root volume.
    root_volume_size: Option<i64>,
    /// The tags the build's distribution configuration asks for on the output AMI ("the tags to
    /// apply to AMIs distributed to this Region", `amiDistributionConfiguration.amiTags`).
    ami_tags: &'static [(&'static str, &'static str)],
}

/// One emulator: imagebuilder and Amazon EC2 on a single shared engine behind the production
/// router — what `build_router` assembles, narrowed to the two services under test.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// An EC2 client over the router's own in-process callback: no socket is opened and nothing
/// leaves the process, and the endpoint below is only the address that transport routes on.
fn ec2_client(router: &MultiServiceRouter) -> ::aws_sdk_ec2::Client {
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_ec2::Client::from_conf(config)
}

/// One Amazon-published image of `architecture` the account's own catalog holds, read from EC2
/// rather than written here: the published images a fresh account already has are the ones it
/// can build from. Only an Amazon EBS-backed image is a base image a build can be made of.
async fn published_base_image(
    router: &MultiServiceRouter,
    architecture: &str,
) -> ::aws_sdk_ec2::types::Image {
    let answered = ec2_client(router)
        .describe_images()
        .owners("amazon")
        .send()
        .await
        .expect("ec2:DescribeImages answers");
    answered
        .images()
        .iter()
        .find(|image| {
            image.architecture().map(|value| value.as_str()) == Some(architecture)
                && image.root_device_type().map(|value| value.as_str())
                    == Some(EBS_ROOT_DEVICE_TYPE)
        })
        .unwrap_or_else(|| {
            panic!("the account's catalog holds an Amazon EBS-backed {architecture} image")
        })
        .clone()
}

/// A request signed for `imagebuilder` in [`REGION`]: the signal the router routes on and the
/// handlers read the Region from.
fn request(method: &str, uri: &str, body: Option<&Value>) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{REGION}/imagebuilder/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one imagebuilder call.
async fn call(method: &str, uri: &str, body: Option<&Value>, router: &MultiServiceRouter) -> (u16, Value) {
    let response = router.dispatch(request(method, uri, body)).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// Assert the call succeeded and answer its body.
fn assert_ok(case: &str, status: u16, body: Value) -> Value {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    body
}

/// Read `name` out of an answer, panicking with the case when it is absent.
fn text(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {name} of {body}"))
        .to_string()
}

/// `CreateComponent` for `name`, answering its build version ARN.
async fn create_component(router: &MultiServiceRouter, name: &str) -> String {
    let body = json!({
        "name": name,
        "semanticVersion": "1.0.0",
        "platform": "Linux",
        "clientToken": format!("component-{name}"),
        "data": BUILD_DOCUMENT,
    });
    let case = format!("create the component {name}");
    let (status, answer) = call("PUT", "/CreateComponent", Some(&body), router).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "componentBuildVersionArn")
}

/// `CreateInfrastructureConfiguration` for `name`, answering its ARN.
async fn create_configuration(router: &MultiServiceRouter, name: &str) -> String {
    let body = json!({
        "name": name,
        "clientToken": format!("configuration-{name}"),
        "instanceProfileName": "EC2InstanceProfileForImageBuilder",
    });
    let case = format!("create the infrastructure configuration {name}");
    let (status, answer) =
        call("PUT", "/CreateInfrastructureConfiguration", Some(&body), router).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "infrastructureConfigurationArn")
}

/// `CreateImageRecipe` for `name` over `base_image`, with the row's own block device mapping
/// where it describes one, answering the recipe's ARN.
async fn create_recipe(
    router: &MultiServiceRouter,
    name: &str,
    base_image: &::aws_sdk_ec2::types::Image,
    component_arn: &str,
    root_volume_size: Option<i64>,
) -> String {
    let mut body = json!({
        "name": name,
        "semanticVersion": "1.0.0",
        "parentImage": base_image.image_id().expect("the base image reports its id"),
        "clientToken": format!("recipe-{name}"),
        "components": [{ "componentArn": component_arn }],
    });
    if let Some(size) = root_volume_size {
        body["blockDeviceMappings"] = json!([{
            "deviceName": base_image
                .root_device_name()
                .expect("the base image reports its root device"),
            "ebs": {
                "volumeSize": size,
                "volumeType": "gp3",
                "deleteOnTermination": true,
            },
        }]);
    }
    let case = format!("create the image recipe {name}");
    let (status, answer) = call("PUT", "/CreateImageRecipe", Some(&body), router).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageRecipeArn")
}

/// `CreateDistributionConfiguration` for `name`, whose one entry targets [`REGION`] and asks
/// for `ami_tags` on the output AMI, answering its ARN.
async fn create_distribution(
    router: &MultiServiceRouter,
    name: &str,
    ami_tags: &[(&str, &str)],
) -> String {
    let tags: BTreeMap<&str, &str> = ami_tags.iter().copied().collect();
    let body = json!({
        "name": name,
        "clientToken": format!("distribution-{name}"),
        "distributions": [{
            "region": REGION,
            "amiDistributionConfiguration": { "amiTags": tags },
        }],
    });
    let case = format!("create the distribution configuration {name}");
    let (status, answer) =
        call("PUT", "/CreateDistributionConfiguration", Some(&body), router).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "distributionConfigurationArn")
}

/// `CreateImage` of `recipe_arn` under `configuration_arn`, answering the build version ARN it
/// queued.
async fn create_image(
    router: &MultiServiceRouter,
    recipe_arn: &str,
    configuration_arn: &str,
    distribution_arn: Option<&str>,
    token: &str,
) -> String {
    let mut body = json!({
        "imageRecipeArn": recipe_arn,
        "infrastructureConfigurationArn": configuration_arn,
        "clientToken": token,
    });
    if let Some(distribution_arn) = distribution_arn {
        body["distributionConfigurationArn"] = json!(distribution_arn);
    }
    let case = format!("create the image of {recipe_arn}");
    let (status, answer) = call("PUT", "/CreateImage", Some(&body), router).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageBuildVersionArn")
}

/// Read the build version `reference` until it reports exactly one output AMI, and answer that
/// AMI's id.
///
/// A build reports what it produced only once it has reached its available status, so the read
/// is repeated until the AMI the build produced is reported — polling for the CONDITION, never
/// waiting out a fixed time and never asserting how fast the host got there.
async fn poll_for_output_ami(router: &MultiServiceRouter, case: &str, reference: &str) -> String {
    let uri = format!(
        "/GetImage?imageBuildVersionArn={}",
        percent_encoding::utf8_percent_encode(reference, percent_encoding::NON_ALPHANUMERIC)
    );
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, answer) = call("GET", &uri, None, router).await;
        let answer = assert_ok(case, status, answer);
        let image = answer
            .get("image")
            .unwrap_or_else(|| panic!("case {case:?}: expected an image member in {answer}"));
        let amis = image
            .get("outputResources")
            .and_then(|resources| resources.get("amis"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let [ami] = amis.as_slice() {
            let status = image
                .get("state")
                .and_then(|state| state.get("status"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                status, AVAILABLE_STATUS,
                "case {case:?}: a build that produced its AMI is {AVAILABLE_STATUS}, got \
                 {status:?} in {image}"
            );
            return text(case, ami, "image");
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the build reported no output AMI before the deadline, last read \
             {image}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What EC2 answers for the AMI `image_id`.
async fn described_image(
    router: &MultiServiceRouter,
    case: &str,
    image_id: &str,
) -> ::aws_sdk_ec2::types::Image {
    let answered = ec2_client(router)
        .describe_images()
        .image_ids(image_id)
        .send()
        .await
        .expect("ec2:DescribeImages answers");
    answered
        .images()
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: EC2 holds the image {image_id}"))
        .clone()
}

/// The tags one image carries, as a map.
fn tags_of(image: &::aws_sdk_ec2::types::Image) -> BTreeMap<String, String> {
    image
        .tags()
        .iter()
        .filter_map(|tag| Some((tag.key()?.to_string(), tag.value()?.to_string())))
        .collect()
}

/// RULE: the AMI a build produces describes the instance the build was made of — its
/// architecture, an Amazon EBS root device restored from a snapshot of that instance's root
/// volume as the recipe sized it, and the virtualization, enhanced-networking, boot-mode and
/// IMDS attributes of the base image it ran — records the provenance of that instance and of
/// the AMI it was launched from, and carries the tags Image Builder applies beside the ones the
/// build's configuration asked for.
#[tokio::test]
async fn the_output_ami_of_a_build_describes_the_instance_it_was_made_of() {
    let router = emulator();
    let component = create_component(&router, "greet").await;
    let configuration = create_configuration(&router, "build-infra").await;

    let rows: &[Row] = &[
        Row {
            case: "a build of an x86_64 base image",
            architecture: "x86_64",
            root_volume_size: None,
            ami_tags: &[],
        },
        Row {
            case: "a build of an arm64 base image",
            architecture: "arm64",
            root_volume_size: None,
            ami_tags: &[],
        },
        Row {
            case: "a build whose recipe sizes the root device and whose configuration tags the \
                   AMI",
            architecture: "x86_64",
            root_volume_size: Some(30),
            ami_tags: &[("Channel", "golden"), ("Owner", "platform")],
        },
    ];

    // Every build is queued first and polled for afterwards: the builds are independent, so
    // nothing is served by running them one after another.
    let mut queued: Vec<(&Row, ::aws_sdk_ec2::types::Image, String)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let base_image = published_base_image(&router, row.architecture).await;
        let name = format!("built-image-{index}");
        let recipe =
            create_recipe(&router, &name, &base_image, &component, row.root_volume_size).await;
        let distribution = if row.ami_tags.is_empty() {
            None
        } else {
            Some(create_distribution(&router, &name, row.ami_tags).await)
        };
        let build = create_image(
            &router,
            &recipe,
            &configuration,
            distribution.as_deref(),
            &format!("create-{name}"),
        )
        .await;
        queued.push((row, base_image, build));
    }

    for (row, base_image, build) in &queued {
        let case = row.case;
        let image_id = poll_for_output_ami(&router, case, build).await;
        let produced = described_image(&router, case, &image_id).await;

        // The architecture of the instance the AMI was made of, which runs the machine code the
        // base image holds: the two match, so no AMI of this build can be launched on a
        // processor it was not built for.
        assert_eq!(
            produced.architecture().map(|value| value.as_str()),
            base_image.architecture().map(|value| value.as_str()),
            "case {case:?}: expected the architecture of the base image, got {produced:?}"
        );
        // "Creates an Amazon EBS-backed AMI": the AMI restores its root device from a snapshot,
        // which is what makes it Amazon EBS-backed rather than instance store-backed.
        assert_eq!(
            produced.root_device_type().map(|value| value.as_str()),
            Some(EBS_ROOT_DEVICE_TYPE),
            "case {case:?}: expected an Amazon EBS root device, got {produced:?}"
        );
        assert_eq!(
            produced.virtualization_type().map(|value| value.as_str()),
            base_image.virtualization_type().map(|value| value.as_str()),
            "case {case:?}: expected the virtualization type of the base image, got {produced:?}"
        );

        // "Any block device mapping entries": the devices the imaged instance held, as the
        // recipe described them — one entry for the root device, restored from a snapshot this
        // account really holds.
        let root_device = produced
            .block_device_mappings()
            .iter()
            .find(|mapping| mapping.device_name() == produced.root_device_name())
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a mapping for the root device of {produced:?}")
            });
        let ebs = root_device
            .ebs()
            .unwrap_or_else(|| panic!("case {case:?}: expected an Amazon EBS device, got {root_device:?}"));
        let expected_size = row
            .root_volume_size
            .or_else(|| {
                base_image
                    .block_device_mappings()
                    .iter()
                    .find(|mapping| mapping.device_name() == base_image.root_device_name())
                    .and_then(|mapping| mapping.ebs())
                    .and_then(|ebs| ebs.volume_size())
                    .map(i64::from)
            })
            .expect("the base image sizes its root volume");
        assert_eq!(
            ebs.volume_size().map(i64::from),
            Some(expected_size),
            "case {case:?}: expected the root volume the build instance held, got {ebs:?}"
        );
        let snapshot_id = ebs
            .snapshot_id()
            .unwrap_or_else(|| panic!("case {case:?}: expected a snapshot behind {ebs:?}"));
        let snapshots = ec2_client(&router)
            .describe_snapshots()
            .snapshot_ids(snapshot_id)
            .send()
            .await
            .expect("ec2:DescribeSnapshots answers");
        assert_eq!(
            snapshots
                .snapshots()
                .iter()
                .filter_map(|snapshot| snapshot.snapshot_id())
                .collect::<Vec<_>>(),
            vec![snapshot_id],
            "case {case:?}: expected the root device's snapshot to be one EC2 holds"
        );

        // The facilities the image offers and the firmware it boots with are the base image's
        // own: an AMI built from it offers what it offered.
        assert_eq!(
            produced.ena_support(),
            base_image.ena_support(),
            "case {case:?}: expected the ENA support of the base image, got {produced:?}"
        );
        assert_eq!(
            produced.sriov_net_support(),
            base_image.sriov_net_support(),
            "case {case:?}: expected the SR-IOV support of the base image, got {produced:?}"
        );
        assert_eq!(
            produced.boot_mode().map(|value| value.as_str()),
            base_image.boot_mode().map(|value| value.as_str()),
            "case {case:?}: expected the boot mode of the base image, got {produced:?}"
        );
        assert_eq!(
            produced.imds_support().map(|value| value.as_str()),
            base_image.imds_support().map(|value| value.as_str()),
            "case {case:?}: expected the IMDS support of the base image, got {produced:?}"
        );

        // The provenance: the instance the AMI was created from is an instance EC2 holds, and it
        // was launched from the base image the build ran, in the Region that image lives in.
        let instance_id = produced.source_instance_id().unwrap_or_else(|| {
            panic!("case {case:?}: expected the instance the AMI was created from in {produced:?}")
        });
        let instances = ec2_client(&router)
            .describe_instances()
            .instance_ids(instance_id)
            .send()
            .await
            .expect("ec2:DescribeInstances answers");
        let launched_from: Vec<&str> = instances
            .reservations()
            .iter()
            .flat_map(::aws_sdk_ec2::types::Reservation::instances)
            .filter(|instance| instance.instance_id() == Some(instance_id))
            .filter_map(|instance| instance.image_id())
            .collect();
        assert_eq!(
            launched_from,
            vec![base_image.image_id().expect("the base image reports its id")],
            "case {case:?}: expected the build instance to be one EC2 launched from the base \
             image, got {instances:?}"
        );
        assert_eq!(
            produced.source_image_id(),
            base_image.image_id(),
            "case {case:?}: expected the base image as the source AMI, got {produced:?}"
        );
        assert_eq!(
            produced.source_image_region(),
            Some(REGION),
            "case {case:?}: expected the Region of the source AMI, got {produced:?}"
        );

        // The tags: the two the service applies to what it creates, and every tag the build's
        // own configuration asked for.
        let tags = tags_of(&produced);
        assert_eq!(
            tags.get(EC2_IMAGE_BUILDER_ARN_TAG).map(String::as_str),
            Some(build.as_str()),
            "case {case:?}: expected the build version ARN in the service's own tag, got {tags:?}"
        );
        assert_eq!(
            tags.get(CREATED_BY_TAG).map(String::as_str),
            Some(CREATED_BY_VALUE),
            "case {case:?}: expected the service's own creator tag, got {tags:?}"
        );
        for (key, value) in row.ami_tags {
            assert_eq!(
                tags.get(*key).map(String::as_str),
                Some(*value),
                "case {case:?}: expected the configured tag {key}, got {tags:?}"
            );
        }
    }
}
