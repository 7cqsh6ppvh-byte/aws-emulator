// SPDX-License-Identifier: CC0-1.0

//! WHEN a create's record is stamped and its transition scheduled: at the instant of the
//! WRITE, never at one taken before the call's cross-service resolutions.
//!
//! The rule these cases assert, over a table rather than one recorded request: every instant a
//! handler writes onto a record — the instant it reports as created and updated, the instant
//! the clock owes its pending transition at, and the instant it may materialise transitions
//! that were already due at — is the instant of that handler's own write, read with nothing
//! awaited between it and the store. `CreateConnector` is the one handler of this crate that
//! resolves references against other services (Amazon Web Services Private CA for the
//! `CertificateAuthorityArn`, Amazon EC2 for the `VpcEndpointId`) before it writes, and those
//! resolutions are I/O of unbounded duration, so an instant taken ahead of them is not the
//! instant the record is written at.
//!
//! What that buys the caller is the promise the transition span carries (`scep::state`'s
//! `TRANSITION_SPAN`): a caller reading straight after the 202 still observes `CREATING` — and
//! the state refusals that go with it — because the span is measured from the write rather than
//! from a point that may already be in the past by the time the record is inserted.
//!
//! The cases differ in how they get at that:
//!
//! * [`a_create_stamps_schedules_and_settles_at_the_instant_of_its_write`] makes the separation
//!   observable: it holds Amazon EC2's own store locked, so the create's LAST resolution cannot
//!   complete, and it learns the create's FIRST resolution has happened from a private CA whose
//!   restoration window has closed being reaped by that read. Between those two facts it takes
//!   an instant no stale capture could be at or after, and nothing sleeps for it.
//! * [`every_create_opens_the_whole_span_from_its_own_write`] asserts the same rule over a table
//!   of request shapes, which differ along how many references the create resolves (none, the
//!   private CA alone, the private CA and a VPC endpoint), what the resolution answers, and the
//!   connector `Type` the same request chooses. It reads the instants off the record, so the
//!   rule is pinned without racing the span, and moves the clock through the harness for the
//!   transient status and the refusals that go with it.

use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use service_com_amazonaws_pcaconnectorscep_pcaconnectorscep as scep;

use crate::harness::{self, label};

/// The Region every connector in this suite is created in — not the emulator default, so
/// nothing can pass by a hardcoded default.
const REGION: &str = "eu-west-2";

/// A Region a CA ARN can be placed in to make it one this endpoint does not resolve, which is
/// the request shape that resolves no reference at all.
const OTHER_REGION: &str = "ap-northeast-1";

/// The span a create's `CREATING` -> settled transition is owed after, from the service's own
/// state module.
const TRANSITION_SPAN: Duration = scep::state::TRANSITION_SPAN;

/// The status a freshly created connector is in until that transition comes due.
const STATUS_CREATING: &str = scep::state::STATUS_CREATING;
/// The settled status of a connector whose references all resolved.
const STATUS_ACTIVE: &str = scep::state::STATUS_ACTIVE;
/// The settled status of a connector whose creation did not come up.
const STATUS_FAILED: &str = scep::state::STATUS_FAILED;
/// `ValidationExceptionReason` a call that needs a serving connector is refused with while the
/// connector is still being created.
const REASON_INVALID_STATE: &str = scep::state::REASON_INVALID_STATE;

/// How long the poll loop below keeps looking for the condition it waits on. Generous: it
/// bounds a condition that normally holds within microseconds, so it never times a case.
const POLL_DEADLINE: Duration = Duration::from_secs(30);
/// How long that loop leaves between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// An emulator holding this service, Amazon Web Services Private CA and Amazon EC2 over one
/// shared engine — what the assembled emulator does, and what makes a create resolve its
/// references against the services that own them.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    ec2: ::aws_sdk_ec2::Client,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signature verification is the emulator's own concern and is exercised elsewhere;
        // these cases are about these services' behaviour.
        router.set_request_authentication(false);
        router.register_service(scep::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_acmpca_acmprivateca::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
            Arc::clone(&engine),
        ));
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
            .stalled_stream_protection(
                ::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled(),
            )
            .build();
        Self {
            ec2: ::aws_sdk_ec2::Client::from_conf(config),
            router,
            engine,
        }
    }

    /// A private CA of [`REGION`] driven to `ACTIVE` through Private CA's own documented
    /// procedure, which is the only CA a create is admitted with.
    async fn active_ca(&self, common_name: &str) -> String {
        harness::active_private_ca(&self.router, &self.engine, REGION, common_name)
            .await
            .0
    }

    /// An interface VPC endpoint of the account, built through Amazon EC2's own front door and
    /// placed in a subnet — so it publishes the names a client resolves it by and the create's
    /// hop into EC2 resolves a reference that service really holds.
    async fn vpc_endpoint(&self, cidr: &str, subnet_cidr: &str) -> String {
        let vpc = self
            .ec2
            .create_vpc()
            .cidr_block(cidr)
            .send()
            .await
            .expect("EC2 must create the VPC")
            .vpc()
            .and_then(::aws_sdk_ec2::types::Vpc::vpc_id)
            .expect("EC2 must answer the VPC's id")
            .to_string();
        let subnet = self
            .ec2
            .create_subnet()
            .vpc_id(&vpc)
            .cidr_block(subnet_cidr)
            .availability_zone(format!("{REGION}a"))
            .send()
            .await
            .expect("EC2 must create the subnet")
            .subnet()
            .and_then(::aws_sdk_ec2::types::Subnet::subnet_id)
            .expect("EC2 must answer the subnet's id")
            .to_string();
        self.ec2
            .create_vpc_endpoint()
            .vpc_id(&vpc)
            .vpc_endpoint_type(::aws_sdk_ec2::types::VpcEndpointType::Interface)
            .service_name(format!("com.amazonaws.{REGION}.s3"))
            .subnet_ids(subnet)
            // A VPC you create has DNS hostnames off, which a private hosted zone needs; this
            // endpoint is only a reference for a connector to resolve, so it asks for no
            // private DNS.
            .private_dns_enabled(false)
            .send()
            .await
            .expect("EC2 must create the VPC endpoint")
            .vpc_endpoint()
            .and_then(::aws_sdk_ec2::types::VpcEndpoint::vpc_endpoint_id)
            .expect("EC2 must answer the endpoint's id")
            .to_string()
    }

    /// One `CreateConnector` call, signed for [`REGION`].
    async fn create_connector(&self, request: Value) -> harness::Answer {
        harness::call(&self.router, REGION, "POST", "/connectors", Some(request)).await
    }

    /// The `Connector` `GetConnector` reports for `arn`.
    async fn get_connector(&self, arn: &str) -> harness::Answer {
        harness::call(
            &self.router,
            REGION,
            "GET",
            &format!("/connectors/{}", label(arn)),
            None,
        )
        .await
    }
}

/// What this service HOLDS for `arn`, read straight out of its own state rather than through a
/// reporting operation — so the look itself settles nothing and the instants a case compares
/// are the ones the create wrote, at full precision.
#[derive(Debug, Clone)]
struct Held {
    created_at: SystemTime,
    updated_at: SystemTime,
    /// The instant the clock owes the record its transition at, or `None` once it has settled.
    due_at: Option<SystemTime>,
    status: String,
}

/// [`Held`] for the connector stored under `arn`.
fn held(engine: &engine::InMemoryEngine, arn: &str) -> Held {
    let shared = scep::state::service_state(engine).expect("the service's own state");
    let store = shared.lock();
    let connector = store
        .connectors
        .get(arn)
        .unwrap_or_else(|| panic!("expected a connector stored under {arn:?}"));
    Held {
        created_at: connector.created_at,
        updated_at: connector.updated_at,
        due_at: connector.pending.as_ref().map(|pending| pending.due_at),
        status: connector.status.clone(),
    }
}

/// Whether Amazon Web Services Private CA still holds a record under `arn`, read straight out
/// of that service's state — so the look resolves nothing and reaps nothing itself.
fn private_ca_is_held(engine: &engine::InMemoryEngine, arn: &str) -> bool {
    let shared = service_com_amazonaws_acmpca_acmprivateca::state::service_state(engine)
        .expect("the private CA service's own state");
    let store = shared.lock();
    store.certificate_authorities.contains_key(arn)
}

/// Amazon EC2's own store, held locked by a thread of the case until it lets go.
///
/// A create's hop into EC2 reads that store, so while this is held the create cannot get past
/// its last resolution — which is how a case puts a known instant between a create's references
/// being resolved and its record being written. The lock is taken on a thread of its own, so no
/// guard is held across an await here and nothing sleeps: the thread parks on a channel and
/// lets go when the case drops the sender.
struct HeldEc2Store {
    release: mpsc::Sender<()>,
    holder: thread::JoinHandle<()>,
}

impl HeldEc2Store {
    /// Let go of the lock and wait for the holder to have dropped the guard.
    fn let_go(self) {
        drop(self.release);
        self.holder.join().expect("the holder thread must finish");
    }
}

/// Lock Amazon EC2's store, answering the handle that lets go of it again.
fn hold_ec2_store(engine: &engine::InMemoryEngine) -> HeldEc2Store {
    let state = service_com_amazonaws_ec2_amazonec2::state::service_state(engine)
        .expect("Amazon EC2's own state");
    let (locked, locked_rx) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let holder = thread::spawn(move || {
        let guard = state.lock();
        locked.send(()).expect("the case waits for the lock");
        let _ = release_rx.recv();
        drop(guard);
    });
    locked_rx
        .recv()
        .expect("the holder thread must take Amazon EC2's lock");
    HeldEc2Store { release, holder }
}

/// The rule where the separation between "when the call started" and "when it wrote" is
/// observable: the create's last reference resolution is blocked on a lock this case holds, and
/// its first one is witnessed by the private CA it reaps, so the instant between the two is one
/// every instant the create writes must be at or after.
/// Run on more than one worker: this case has the create blocked on a lock a thread of its own
/// holds, so the runtime needs a thread left to drive the case itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_create_stamps_schedules_and_settles_at_the_instant_of_its_write() {
    let emulator = Emulator::new();

    // The references the probe create names: a CA Private CA reports in service, and a VPC
    // endpoint EC2 holds.
    let ca = emulator.active_ca("scep-write-instant").await;
    let vpc_endpoint = emulator.vpc_endpoint("10.70.0.0/16", "10.70.1.0/24").await;

    // A connector the clock will owe its transition to at an instant this case picks below. It
    // is created BEFORE the tripwire is armed, because its own hop into Private CA would
    // otherwise spring it.
    let owed = emulator
        .create_connector(json!({ "CertificateAuthorityArn": ca }))
        .await;
    assert_eq!(
        (owed.status, owed.error_type.as_str()),
        (202, ""),
        "fixture: expected 202 creating the connector the clock will owe, got {} / {:?}",
        owed.status,
        owed.body
    );
    let owed = owed.text("ConnectorArn");

    // The tripwire: a private CA whose restoration window has closed, which Private CA reaps
    // the next time anything reads its store. The probe create's own hop into that service is
    // what reads it, so the record going away is this case's evidence that the hop has run.
    let tripwire = emulator.active_ca("scep-write-instant-tripwire").await;
    harness::permanently_delete_private_ca(&emulator.router, &emulator.engine, REGION, &tripwire)
        .await;
    assert!(
        private_ca_is_held(&emulator.engine, &tripwire),
        "fixture: Private CA must still hold the tripwire CA {tripwire:?} until something reads \
         its store"
    );

    // From here the create's hop into EC2 cannot complete, so no create can write.
    let ec2_store = hold_ec2_store(&emulator.engine);

    let router = emulator.router.clone();
    let request = json!({ "CertificateAuthorityArn": ca, "VpcEndpointId": vpc_endpoint });
    let probe =
        tokio::spawn(
            async move { harness::call(&router, REGION, "POST", "/connectors", Some(request)).await },
        );

    // Wait for the probe's FIRST resolution to have happened, by the condition it leaves
    // behind rather than by any elapsed time.
    let deadline = Instant::now() + POLL_DEADLINE;
    while private_ca_is_held(&emulator.engine, &tripwire) {
        assert!(
            Instant::now() < deadline,
            "the probe create must read Private CA, but it still holds the tripwire CA \
             {tripwire:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // The witness: an instant after the probe's references started resolving and before its
    // record can be written, since the write waits on the lock this case still holds.
    let witness = SystemTime::now();
    assert!(
        harness::set_pending_due(&emulator.engine, &owed, witness),
        "fixture: the connector {owed:?} must still have a transition the clock owes"
    );

    ec2_store.let_go();
    let created = probe.await.expect("the probe create task must finish");
    assert_eq!(
        (created.status, created.error_type.as_str()),
        (202, ""),
        "expected 202 from the probe create, got {} / {:?}",
        created.status,
        created.body
    );
    let probe_arn = created.text("ConnectorArn");

    let probed = held(&emulator.engine, &probe_arn);
    assert!(
        probed.created_at >= witness,
        "the record is stamped at the instant it is written, which is after {witness:?}: got \
         CreatedAt {:?}",
        probed.created_at
    );
    assert_eq!(
        probed.updated_at, probed.created_at,
        "a record nothing has changed yet reports one instant twice: got CreatedAt {:?} against \
         UpdatedAt {:?}",
        probed.created_at, probed.updated_at
    );
    assert_eq!(
        probed.due_at,
        Some(probed.created_at + TRANSITION_SPAN),
        "the whole span is owed from the instant of the write: expected {:?}, got {:?}",
        Some(probed.created_at + TRANSITION_SPAN),
        probed.due_at
    );
    assert_eq!(
        probed.status, STATUS_CREATING,
        "a connector whose transition is not due yet is {STATUS_CREATING}, got {:?}",
        probed.status
    );

    // The same instant governs what the create may MATERIALISE: the transition owed at the
    // witness was already due when this create wrote, so its own settle applied it — with no
    // read of that connector in between.
    let settled_by_the_create = held(&emulator.engine, &owed);
    assert_eq!(
        (
            settled_by_the_create.due_at,
            settled_by_the_create.status.as_str()
        ),
        (None, STATUS_ACTIVE),
        "the create settles what the clock owed at the instant it wrote: expected the \
         transition owed at {witness:?} to be materialised into {STATUS_ACTIVE}, got {:?}",
        settled_by_the_create
    );

    // And the probe's own transition is still there to be settled, into the status its
    // references resolved to, read back through the reader a caller has.
    harness::release_pending(&emulator.engine, &probe_arn);
    let reported = emulator.get_connector(&probe_arn).await;
    assert_eq!(
        (
            reported.connector("Status"),
            reported.connector("StatusReason")
        ),
        (&json!(STATUS_ACTIVE), &Value::Null),
        "the probe connector's references all resolved, so it settles {STATUS_ACTIVE} with no \
         StatusReason, got {:?}",
        reported.body
    );
}

/// One row: the request a create carries, and what its creation lands in once the clock
/// settles it.
#[derive(Debug)]
struct Row {
    name: &'static str,
    request: Value,
    /// Whether the row's connector is a general-purpose one, whose transient status is also
    /// observable through the refusal `CreateChallenge` answers while it is not serving.
    general_purpose: bool,
    status: &'static str,
    reason: Option<&'static str>,
}

/// The same rule over a table: whatever a create resolves before it writes, the record it
/// leaves reports the instant of that write and has the WHOLE span owed from it — and the
/// window that opens is a real one, in which the connector reports the transient status and
/// refuses what needs a serving connector.
#[tokio::test]
async fn every_create_opens_the_whole_span_from_its_own_write() {
    let emulator = Emulator::new();
    let ca = emulator.active_ca("scep-write-instant-table").await;
    let vpc_endpoint = emulator.vpc_endpoint("10.71.0.0/16", "10.71.1.0/24").await;
    // The same CA, placed in another Region: an ARN this endpoint resolves no CA by, so the
    // create resolves NOTHING against another service before it writes.
    let elsewhere = ca.replacen(REGION, OTHER_REGION, 1);

    let rows = vec![
        Row {
            name: "the private CA alone, reachable over the public internet",
            request: json!({ "CertificateAuthorityArn": ca }),
            general_purpose: true,
            status: STATUS_ACTIVE,
            reason: None,
        },
        Row {
            name: "a private CA and a VPC endpoint EC2 holds",
            request: json!({ "CertificateAuthorityArn": ca, "VpcEndpointId": vpc_endpoint }),
            general_purpose: true,
            status: STATUS_ACTIVE,
            reason: None,
        },
        Row {
            name: "a private CA and a VPC endpoint id EC2 holds nothing under",
            request: json!({
                "CertificateAuthorityArn": ca,
                "VpcEndpointId": "vpce-00112233445566778",
            }),
            general_purpose: true,
            status: STATUS_FAILED,
            reason: Some(scep::state::REASON_VPC_ENDPOINT_RESOURCE_NOT_FOUND),
        },
        Row {
            name: "an Intune connector restricted to a VPC endpoint EC2 holds",
            request: json!({
                "CertificateAuthorityArn": ca,
                "VpcEndpointId": vpc_endpoint,
                "MobileDeviceManagement": {
                    "Intune": {
                        "AzureApplicationId": "11111111-2222-3333-4444-555555555555",
                        "Domain": "scep.example.test",
                    }
                },
            }),
            general_purpose: false,
            status: STATUS_ACTIVE,
            reason: None,
        },
        Row {
            name: "a CA ARN this endpoint resolves nothing by, so no reference is resolved",
            request: json!({ "CertificateAuthorityArn": elsewhere }),
            general_purpose: true,
            status: STATUS_FAILED,
            reason: Some(scep::state::REASON_PRIVATECA_RESOURCE_NOT_FOUND),
        },
    ];

    for row in &rows {
        let case = row.name;

        let before = SystemTime::now();
        let created = emulator.create_connector(row.request.clone()).await;
        let after = SystemTime::now();
        assert_eq!(
            (created.status, created.error_type.as_str()),
            (202, ""),
            "case {case:?}: expected 202 from the create, got {} / {:?}",
            created.status,
            created.body
        );
        let arn = created.text("ConnectorArn");

        // The record carries an instant of THIS call, reported identically for both members a
        // record nothing has changed yet has.
        let stored = held(&emulator.engine, &arn);
        assert!(
            stored.created_at >= before && stored.created_at <= after,
            "case {case:?}: expected CreatedAt inside this call, between {before:?} and \
             {after:?}, got {:?}",
            stored.created_at
        );
        assert_eq!(
            stored.updated_at, stored.created_at,
            "case {case:?}: expected UpdatedAt to equal CreatedAt, got {:?} against {:?}",
            stored.updated_at, stored.created_at
        );
        assert_eq!(
            stored.due_at,
            Some(stored.created_at + TRANSITION_SPAN),
            "case {case:?}: expected the transition owed a whole span after the write, at \
             {:?}, got {:?}",
            Some(stored.created_at + TRANSITION_SPAN),
            stored.due_at
        );

        // So the span the create opened is a real window, and what a caller inside it sees is
        // the transient status — asserted with the clock MOVED by the harness rather than
        // raced against the span, which the stored instants above already pin.
        harness::hold_pending(&emulator.engine, &arn);
        let creating = emulator.get_connector(&arn).await;
        assert_eq!(
            (
                creating.connector("Status"),
                creating.connector("StatusReason")
            ),
            (&json!(STATUS_CREATING), &Value::Null),
            "case {case:?}: a read inside the span the create opened expects {STATUS_CREATING} \
             with no StatusReason, got {:?}",
            creating.body
        );
        if row.general_purpose {
            let challenge = harness::call(
                &emulator.router,
                REGION,
                "POST",
                "/challenges",
                Some(json!({ "ConnectorArn": arn })),
            )
            .await;
            assert_eq!(
                (
                    challenge.status,
                    challenge.error_type.as_str(),
                    challenge.body["Reason"].as_str()
                ),
                (400, "ValidationException", Some(REASON_INVALID_STATE)),
                "case {case:?}: a connector still inside its span cannot hand out a challenge \
                 password, so expected 400 ValidationException / {REASON_INVALID_STATE}, got \
                 {} / {:?}",
                challenge.status,
                challenge.body
            );
        }

        // And the transition is a real one: once it is due, it lands where the references the
        // create resolved put it.
        harness::release_pending(&emulator.engine, &arn);
        let settled = emulator.get_connector(&arn).await;
        let expected_reason = row.reason.map_or(Value::Null, |reason| json!(reason));
        assert_eq!(
            (
                settled.connector("Status"),
                settled.connector("StatusReason")
            ),
            (&json!(row.status), &expected_reason),
            "case {case:?}: expected {} with StatusReason {expected_reason:?}, got {:?}",
            row.status,
            settled.body
        );
    }
}
