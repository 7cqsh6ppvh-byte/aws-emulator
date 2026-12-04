// SPDX-License-Identifier: CC0-1.0

//! The Amazon Lightsail resources a running configuration recorder discovers.
//!
//! The rule pinned here: while a configuration recorder is recording and its recording
//! group covers a resource type Config records, every resource of that type the account
//! holds in the owning service is admitted to Config's discovered-resource inventory as
//! that service reports it — so the resource has a readable configuration history, the
//! resource going away in its own service is recorded as its DELETION, and a resource id
//! Config never discovered is refused with `ResourceNotDiscoveredException` whatever the
//! type it was asked about. The rule is one rule over every observable type; this suite
//! drives it over the four types a Lightsail resource is recorded under, which no
//! `PutResourceConfig` call ever mentions.
//!
//! Config and Lightsail are mounted on ONE engine: the recorder reads the resources it
//! records from Lightsail's own API, so without Lightsail mounted there is nothing to
//! discover. Config is driven over the wire the way a client drives it, and Lightsail
//! through the AWS SDK over the same in-process callback a handler uses.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::EmulatedService;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every request below is signed for, and the Region the Lightsail resources
/// are created in: a configuration recorder records the resources of its own Region.
///
/// Lightsail serves its certificate API from this Region alone — "please set your Amazon
/// Web Services Region configuration to us-east-1 to create, view, or edit these
/// resources" (`InvalidInputException`) — so it is the Region in which the account can
/// hold a resource of every type this suite is about.
const REGION: &str = "us-east-1";

/// The account every emulated resource belongs to.
const ACCOUNT_ID: &str = "000000000000";

/// The four resource types Config records an Amazon Lightsail resource under — the
/// `AWS::Lightsail::*` entries of `com.amazonaws.configservice#ResourceType`, from
/// `smithy_query(query="shape", shape="ResourceType")`.
const STATIC_IP_RESOURCE_TYPE: &str = "AWS::Lightsail::StaticIp";
/// See [`STATIC_IP_RESOURCE_TYPE`].
const BUCKET_RESOURCE_TYPE: &str = "AWS::Lightsail::Bucket";
/// See [`STATIC_IP_RESOURCE_TYPE`].
const DISK_RESOURCE_TYPE: &str = "AWS::Lightsail::Disk";
/// See [`STATIC_IP_RESOURCE_TYPE`].
const CERTIFICATE_RESOURCE_TYPE: &str = "AWS::Lightsail::Certificate";

/// The recorder every test writes.
const RECORDER_NAME: &str = "the-recorder";

/// The bucket bundle a create names, one of the plans Lightsail publishes through
/// `GetBucketBundles`.
const BUCKET_BUNDLE_ID: &str = "small_1_0";

/// The Availability Zone a disk is created in — a zone of [`REGION`], which is what
/// decides the Region the disk belongs to.
const DISK_AVAILABILITY_ZONE: &str = "us-east-1a";

/// The size a disk is created with, in GB.
const DISK_SIZE_IN_GB: i32 = 32;

/// The state Lightsail has to report a disk in before it can be deleted — "you can't
/// delete this disk right now" while it is anything else. A
/// `com.amazonaws.lightsail#DiskState` value, whose members are `pending`, `error`,
/// `available`, `in-use` and `unknown`.
const DISK_DELETABLE_STATE: &str = "available";

/// How long a poll waits for the observation the clock owes. A pass falls due a fraction
/// of a second after the call that makes it due, so this is many passes' worth of slack
/// and not a span the behaviour depends on: the deadline is here only so a condition that
/// never holds reports what the read did answer instead of hanging, and it is generous
/// enough that a host running the whole suite at once never reaches it.
const CONVERGENCE_BUDGET: Duration = Duration::from_secs(60);

/// How long a poll waits between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Config and Amazon Lightsail over one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        Self::authenticating(false)
    }

    /// Config and Lightsail over one shared engine, verifying every request's signature
    /// when `authenticate` says so — which is the position the assembled emulator serves
    /// in, and so the position the recorder's own in-process hop into Lightsail is signed
    /// for.
    fn authenticating(authenticate: bool) -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(authenticate);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_lightsail_lightsail_20161128::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// One Config call (`awsJson1_1`), answering the status and the parsed body.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/config/\
             aws4_request, SignedHeaders=host;x-amz-date, Signature=deadbeef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("config.{REGION}.amazonaws.com"))
            .header("authorization", authorization)
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("StarlingDoveService.{operation}"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: Value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One Config call required to answer 200.
    async fn config(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "{operation}: expected HTTP 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One Config call required to be refused, answering the status, the error code and
    /// the message.
    async fn refusal(&self, operation: &str, body: &Value) -> (u16, String, String) {
        let (status, parsed) = self.call(operation, body).await;
        let code = parsed
            .get("__type")
            .and_then(Value::as_str)
            .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
            .unwrap_or_else(|| format!("<no __type in {parsed}>"));
        let message = ["message", "Message"]
            .iter()
            .find_map(|key| parsed.get(*key).and_then(Value::as_str))
            .unwrap_or_default()
            .to_string();
        (status, code, message)
    }

    /// A Lightsail client over the in-process callback, addressed at [`REGION`] exactly as
    /// the recorder's own client is.
    fn lightsail(&self) -> aws_sdk_lightsail::Client {
        let config = aws_sdk_lightsail::Config::builder()
            .behavior_version(aws_sdk_lightsail::config::BehaviorVersion::latest())
            .region(aws_sdk_lightsail::config::Region::new(REGION.to_string()))
            .endpoint_url(format!("https://lightsail.{REGION}.amazonaws.com"))
            .credentials_provider(self.callback.aws_credentials_provider())
            .http_client(self.callback.http_client())
            .retry_config(aws_sdk_lightsail::config::retry::RetryConfig::disabled())
            .timeout_config(aws_sdk_lightsail::config::timeout::TimeoutConfig::disabled())
            .identity_cache(aws_sdk_lightsail::config::IdentityCache::no_cache())
            .stalled_stream_protection(
                aws_sdk_lightsail::config::StalledStreamProtectionConfig::disabled(),
            )
            .build();
        aws_sdk_lightsail::Client::from_conf(config)
    }

    /// A recorder recording every supported resource type, with the delivery channel a
    /// recorder needs, started.
    async fn recording(&self) {
        self.config(
            "PutConfigurationRecorder",
            &json!({
                "ConfigurationRecorder": {
                    "name": RECORDER_NAME,
                    "roleARN": format!("arn:aws:iam::{ACCOUNT_ID}:role/config-role"),
                    "recordingGroup": { "allSupported": true },
                }
            }),
        )
        .await;
        self.config(
            "PutDeliveryChannel",
            &json!({ "DeliveryChannel": { "s3BucketName": "config-delivery" } }),
        )
        .await;
        self.config(
            "StartConfigurationRecorder",
            &json!({ "ConfigurationRecorderName": RECORDER_NAME }),
        )
        .await;
    }

    /// Allocate ONE static IP through Lightsail itself and answer the ARN Lightsail minted
    /// for it, read back from Lightsail's own report. Config is told nothing about it.
    async fn allocate_static_ip(&self, name: &str) -> String {
        self.lightsail()
            .allocate_static_ip()
            .static_ip_name(name)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: Lightsail must allocate the static IP {name}, got {error:?}")
            });
        let read = self
            .lightsail()
            .get_static_ip()
            .static_ip_name(name)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: Lightsail must report the static IP {name}, got {error:?}")
            });
        read.static_ip
            .and_then(|static_ip| static_ip.arn)
            .unwrap_or_else(|| panic!("setup: Lightsail must report an ARN for {name}"))
    }

    /// Create ONE bucket through Lightsail itself and answer the ARN Lightsail minted for
    /// it.
    async fn create_bucket(&self, name: &str) -> String {
        let created = self
            .lightsail()
            .create_bucket()
            .bucket_name(name)
            .bundle_id(BUCKET_BUNDLE_ID)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: Lightsail must create the bucket {name}, got {error:?}")
            });
        created
            .bucket
            .and_then(|bucket| bucket.arn)
            .unwrap_or_else(|| panic!("setup: Lightsail must report an ARN for {name}"))
    }

    /// Create ONE block storage disk through Lightsail itself and answer the ARN Lightsail
    /// minted for it.
    async fn create_disk(&self, name: &str) -> String {
        self.lightsail()
            .create_disk()
            .disk_name(name)
            .availability_zone(DISK_AVAILABILITY_ZONE)
            .size_in_gb(DISK_SIZE_IN_GB)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: Lightsail must create the disk {name}, got {error:?}")
            });
        let read = self
            .lightsail()
            .get_disk()
            .disk_name(name)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: Lightsail must report the disk {name}, got {error:?}")
            });
        read.disk
            .and_then(|disk| disk.arn)
            .unwrap_or_else(|| panic!("setup: Lightsail must report an ARN for {name}"))
    }

    /// Request ONE certificate through Lightsail itself and answer the ARN Lightsail
    /// minted for it.
    async fn create_certificate(&self, name: &str, domain_name: &str) -> String {
        let created = self
            .lightsail()
            .create_certificate()
            .certificate_name(name)
            .domain_name(domain_name)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: Lightsail must create the certificate {name}, got {error:?}")
            });
        created
            .certificate
            .and_then(|certificate| certificate.certificate_arn)
            .unwrap_or_else(|| panic!("setup: Lightsail must report an ARN for {name}"))
    }
}

/// One Lightsail resource the recorder must discover: the type Config records it under,
/// the name Lightsail knows it by and the ARN Lightsail minted for it.
struct Held {
    case: &'static str,
    resource_type: &'static str,
    name: String,
    arn: String,
}

/// One resource of each type Config records a Lightsail resource under, created through
/// Lightsail's own API and nowhere else.
async fn one_of_each(emulator: &Emulator) -> Vec<Held> {
    vec![
        Held {
            case: "an allocated static IP",
            resource_type: STATIC_IP_RESOURCE_TYPE,
            name: "inventory-address".to_string(),
            arn: emulator.allocate_static_ip("inventory-address").await,
        },
        Held {
            case: "a created bucket",
            resource_type: BUCKET_RESOURCE_TYPE,
            name: "inventory-bucket".to_string(),
            arn: emulator.create_bucket("inventory-bucket").await,
        },
        Held {
            case: "a created block storage disk",
            resource_type: DISK_RESOURCE_TYPE,
            name: "inventory-disk".to_string(),
            arn: emulator.create_disk("inventory-disk").await,
        },
        Held {
            case: "a requested certificate",
            resource_type: CERTIFICATE_RESOURCE_TYPE,
            name: "inventory-certificate".to_string(),
            arn: emulator
                .create_certificate("inventory-certificate", "inventory.example.com")
                .await,
        },
    ]
}

/// Every identifier `ListDiscoveredResources` reports for `resource_type`, narrowed to
/// `resource_name` where one is given and asking for deleted resources where
/// `include_deleted` says so.
async fn identifiers(
    emulator: &Emulator,
    resource_type: &str,
    resource_name: Option<&str>,
    include_deleted: bool,
) -> Vec<Value> {
    let mut request = json!({
        "resourceType": resource_type,
        "includeDeletedResources": include_deleted,
    });
    if let Some(resource_name) = resource_name {
        request["resourceName"] = json!(resource_name);
    }
    let body = emulator.config("ListDiscoveredResources", &request).await;
    body["resourceIdentifiers"]
        .as_array()
        .unwrap_or_else(|| panic!("expected resourceIdentifiers, got {body}"))
        .clone()
}

/// Read the discovered-resource listing until it reports exactly one identifier for
/// `held`, and answer it.
///
/// What is being waited for is the observation the recorder owes, never a value: the
/// assertion that fails at the deadline names what the read did report.
async fn await_identifier(emulator: &Emulator, held: &Held, include_deleted: bool) -> Value {
    let case = held.case;
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let reported = identifiers(
            emulator,
            held.resource_type,
            Some(&held.name),
            include_deleted,
        )
        .await;
        if reported.len() == 1 {
            return reported[0].clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected exactly one discovered resource named {:?}, got {reported:?}",
            held.name
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Read the disk `name` through Lightsail until it reports it in `state`.
///
/// What is being waited for is Lightsail's OWN clock, never a span: the assertion that
/// fails at the deadline names the state Lightsail did report.
async fn await_disk_state(emulator: &Emulator, name: &str, state: &str) {
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let read = emulator
            .lightsail()
            .get_disk()
            .disk_name(name)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: Lightsail must report the disk {name}, got {error:?}")
            });
        let reported = read
            .disk
            .and_then(|disk| disk.state)
            .map(|state| state.as_str().to_string());
        if reported.as_deref() == Some(state) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: expected Lightsail to report the disk {name} as {state:?}, got {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The configuration items `GetResourceConfigHistory` reports for `resource_type` and
/// `resource_id`.
async fn history(emulator: &Emulator, resource_type: &str, resource_id: &str) -> Vec<Value> {
    let body = emulator
        .config(
            "GetResourceConfigHistory",
            &json!({ "resourceType": resource_type, "resourceId": resource_id }),
        )
        .await;
    body["configurationItems"]
        .as_array()
        .unwrap_or_else(|| panic!("expected configurationItems, got {body}"))
        .clone()
}

#[tokio::test]
async fn every_lightsail_resource_type_config_records_is_discovered_with_a_readable_history() {
    let emulator = Emulator::new();
    emulator.recording().await;

    // The rows differ along what the rule generalises over: the resource type, and so the
    // Lightsail listing the recorder reads it from and the configuration it records.
    for held in one_of_each(&emulator).await {
        let case = held.case;
        let identifier = await_identifier(&emulator, &held, true).await;
        assert_eq!(
            (
                identifier["resourceType"].as_str(),
                identifier["resourceId"].as_str(),
                identifier["resourceName"].as_str(),
                identifier["resourceDeletionTime"].as_f64(),
            ),
            (
                Some(held.resource_type),
                Some(held.arn.as_str()),
                Some(held.name.as_str()),
                None,
            ),
            "case {case:?}: expected the live Lightsail resource {:?} discovered under its \
             own ARN, got {identifier}",
            held.name
        );

        // The resource has a readable history, and every item in it is about THAT
        // resource: the id Config discovered it under, the name Lightsail knows it by,
        // and the ARN Lightsail minted for it.
        let items = history(&emulator, held.resource_type, &held.arn).await;
        assert!(
            !items.is_empty(),
            "case {case:?}: a discovered resource has a history, got {items:?}"
        );
        for item in &items {
            assert_eq!(
                (
                    item["resourceType"].as_str(),
                    item["resourceId"].as_str(),
                    item["resourceName"].as_str(),
                    item["arn"].as_str(),
                ),
                (
                    Some(held.resource_type),
                    Some(held.arn.as_str()),
                    Some(held.name.as_str()),
                    Some(held.arn.as_str()),
                ),
                "case {case:?}: every configuration item names the resource it records, got \
                 {item}"
            );
            // The item's configuration is the resource as Lightsail reports it, so it
            // carries the name Lightsail knows the resource by rather than a document
            // Config invented.
            let configuration: Value = item["configuration"]
                .as_str()
                .map(|document| {
                    serde_json::from_str(document).unwrap_or_else(|error| {
                        panic!("case {case:?}: the configuration is JSON, got {error} in {item}")
                    })
                })
                .unwrap_or_else(|| panic!("case {case:?}: expected a configuration, got {item}"));
            assert_eq!(
                (
                    configuration["name"].as_str(),
                    configuration["arn"].as_str()
                ),
                (Some(held.name.as_str()), Some(held.arn.as_str())),
                "case {case:?}: the recorded configuration is the resource Lightsail \
                 reports, got {configuration}"
            );
        }
    }
}

#[tokio::test]
async fn a_lightsail_resource_that_goes_away_is_recorded_as_deleted() {
    let emulator = Emulator::new();
    emulator.recording().await;

    // Two rows, differing along the type and so along the Lightsail call that makes the
    // resource go away: a released static IP and a deleted disk.
    let released = Held {
        case: "a released static IP",
        resource_type: STATIC_IP_RESOURCE_TYPE,
        name: "released-address".to_string(),
        arn: emulator.allocate_static_ip("released-address").await,
    };
    let deleted = Held {
        case: "a deleted block storage disk",
        resource_type: DISK_RESOURCE_TYPE,
        name: "deleted-disk".to_string(),
        arn: emulator.create_disk("deleted-disk").await,
    };
    // Both are discovered while they exist, so what the rows then observe is the going
    // away rather than a resource that was never recorded.
    for held in [&released, &deleted] {
        await_identifier(&emulator, held, false).await;
    }

    emulator
        .lightsail()
        .release_static_ip()
        .static_ip_name(&released.name)
        .send()
        .await
        .unwrap_or_else(|error| panic!("setup: Lightsail must release the static IP: {error:?}"));
    // A disk Lightsail has just created is still `pending`, and only a disk in the
    // `available` state can be deleted — so the row waits for Lightsail's own clock to
    // report that state rather than for a span.
    await_disk_state(&emulator, &deleted.name, DISK_DELETABLE_STATE).await;
    emulator
        .lightsail()
        .delete_disk()
        .disk_name(&deleted.name)
        .send()
        .await
        .unwrap_or_else(|error| panic!("setup: Lightsail must delete the disk: {error:?}"));

    for held in [&released, &deleted] {
        let case = held.case;
        // The resource is gone from the live inventory, and the inventory keeps it as
        // deleted, with the instant it went away.
        let identifier = await_identifier(&emulator, held, true).await;
        assert_eq!(
            (
                identifier["resourceId"].as_str(),
                identifier["resourceName"].as_str(),
                identifier["resourceDeletionTime"].is_null(),
            ),
            (Some(held.arn.as_str()), Some(held.name.as_str()), false),
            "case {case:?}: a resource gone in Lightsail is kept as deleted, got {identifier}"
        );

        let deadline = Instant::now() + CONVERGENCE_BUDGET;
        loop {
            let live =
                identifiers(&emulator, held.resource_type, Some(&held.name), false).await;
            if live.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: a resource gone in Lightsail leaves the live inventory, got \
                 {live:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // Deleting a resource deletes no history: the items Config captured for it are
        // still reported, and still name the resource they record.
        let items = history(&emulator, held.resource_type, &held.arn).await;
        assert!(
            !items.is_empty(),
            "case {case:?}: the history of a deleted resource is still readable, got {items:?}"
        );
        for item in &items {
            assert_eq!(
                item["resourceName"].as_str(),
                Some(held.name.as_str()),
                "case {case:?}: every item still names the resource it records, got {item}"
            );
        }
    }
}

#[tokio::test]
async fn an_id_config_never_discovered_is_refused_for_every_lightsail_type() {
    let emulator = Emulator::new();
    emulator.recording().await;

    // The positive control: a static IP the account HOLDS is discovered and has a readable
    // history, so the refusals below are about the RESOURCE rather than about a type this
    // emulator never records.
    let held = Held {
        case: "the sibling static IP the account holds",
        resource_type: STATIC_IP_RESOURCE_TYPE,
        name: "sibling-address".to_string(),
        arn: emulator.allocate_static_ip("sibling-address").await,
    };
    await_identifier(&emulator, &held, true).await;
    assert!(
        !history(&emulator, held.resource_type, &held.arn)
            .await
            .is_empty(),
        "case {:?}: the resource the account holds has a readable history",
        held.case
    );

    // The rows differ along the resource type asked about and along the FORM of the id:
    // a Lightsail name nothing was created under, an ARN of the form Lightsail mints for
    // that type but for a resource nothing created, and the ARN of a resource of ANOTHER
    // type — none of which Config discovered under the type the request names.
    let never_allocated_arn = format!(
        "arn:aws:lightsail:{REGION}:{ACCOUNT_ID}:StaticIp/11111111-2222-3333-4444-555555555555"
    );
    let mut cases: Vec<(String, &str, String)> = Vec::new();
    for resource_type in [
        STATIC_IP_RESOURCE_TYPE,
        BUCKET_RESOURCE_TYPE,
        DISK_RESOURCE_TYPE,
        CERTIFICATE_RESOURCE_TYPE,
    ] {
        cases.push((
            format!("a name nothing was created under, as {resource_type}"),
            resource_type,
            "never-created".to_string(),
        ));
        cases.push((
            format!("an ARN nothing was minted for, as {resource_type}"),
            resource_type,
            never_allocated_arn.clone(),
        ));
    }
    // The ARN of the static IP the account DOES hold, asked about under each of the other
    // three types: the id exists, and Config discovered it under one type alone.
    for resource_type in [
        BUCKET_RESOURCE_TYPE,
        DISK_RESOURCE_TYPE,
        CERTIFICATE_RESOURCE_TYPE,
    ] {
        cases.push((
            format!("the held static IP's ARN, asked about as {resource_type}"),
            resource_type,
            held.arn.clone(),
        ));
    }

    for (case, resource_type, resource_id) in cases {
        let (status, code, message) = emulator
            .refusal(
                "GetResourceConfigHistory",
                &json!({ "resourceType": resource_type, "resourceId": resource_id }),
            )
            .await;
        let expected = format!(
            "Resource {resource_id} of resourceType:{resource_type} is unknown or has not \
             been discovered"
        );
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, "ResourceNotDiscoveredException", expected.as_str()),
            "case {case:?}: expected the undiscovered-resource refusal, got {status} with \
             {code} and {message:?}"
        );
    }
}

#[tokio::test]
async fn the_recorders_observation_reads_lightsail_over_a_signed_in_process_hop() {
    // The assembled emulator VERIFIES every request's signature, and what the recorder's
    // observation makes is a request like any other — signed with the emulator's own
    // credentials and dispatched in process — so the observation has to be readable from
    // that position too, not only where signatures are not checked.
    let emulator = Emulator::authenticating(true);

    // Two static IPs, so the observation is read over a listing with more than one entry.
    let mut held: Vec<(String, String)> = Vec::new();
    for name in ["signed-first", "signed-second"] {
        let arn = emulator.allocate_static_ip(name).await;
        held.push((arn, name.to_string()));
    }
    held.sort();

    let observed = service_com_amazonaws_configservice_starlingdoveservice::state::observed_lightsail_static_ips(
        &emulator.callback,
        REGION,
        std::time::SystemTime::now(),
        None,
    )
    .await
    .unwrap_or_else(|| {
        panic!("the observation must read Lightsail over the signed in-process hop")
    });

    let mut reported: Vec<(String, String)> = observed
        .iter()
        .map(|entry| {
            (
                entry.resource_id.clone(),
                entry.resource_name.clone().unwrap_or_default(),
            )
        })
        .collect();
    reported.sort();
    assert_eq!(
        reported, held,
        "the observation reports every static IP Lightsail holds, by the ARN Lightsail \
         minted and the name it knows it by"
    );
}
