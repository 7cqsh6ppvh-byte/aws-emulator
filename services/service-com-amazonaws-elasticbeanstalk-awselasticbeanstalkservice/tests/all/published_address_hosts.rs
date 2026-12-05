// SPDX-License-Identifier: CC0-1.0

//! Whose HOST an environment's published value sits on.
//!
//! RULE: every value this service publishes for a client to reach an environment —
//! `EnvironmentDescription$CNAME` ("the URL to the CNAME for this environment")
//! and the `EndpointURL` beside it ("the URL to the LoadBalancer", "the IP address
//! of the instance") — is a HOST IDENTITY: a fully qualified DNS name, or an
//! address, carrying no scheme, no port and no path. The CNAME sits in Elastic
//! Beanstalk's own zone, under the environment's own sub-domain, and the
//! `EndpointURL` is the host of the environment's load balancer or the address of
//! its instance; neither is ever a `host:port` with a path, which no resolver, no
//! DNS record and no `Host` header can take.
//!
//! WHERE this emulator answers the traffic sent to them is its own routing detail
//! and is in no published member: the socket it serves the environment plane on.
//! So every published host is DIALLED here the way a client whose resolver points
//! it at this emulator does — that socket, with the published host stated — and
//! has to be answered for the environment that published it.
//!
//! `published_environment_name.rs` holds the published CNAME to its FORM — the
//! prefix, the sub-domain, the Region and the zone, over the prefix lengths and
//! cases `DNSCnamePrefix` admits — so this suite does not repeat that table. What
//! it spans is what THIS rule adds: which operation minted the value
//! (`CreateEnvironment` here, `ComposeEnvironments` in the second suite), whether
//! the launch supplied the CNAME prefix or left it to be generated, the Region,
//! whether an application is deployed behind the name, and whether the value is
//! read from the launch's own answer or from a later `DescribeEnvironments`.
//!
//! The HTTP harness (the router, the form encoder, the XML element reader, the
//! object-storage upload and the poll for a settled status) is the one
//! `lifecycle.rs` owns in this same test binary; the archive writer is
//! `application_version_processing.rs`'s, the manifest writer and the composition
//! helpers are `composed_environments.rs`'s, and the real connection to a
//! published host is `published_environment_name.rs`'s `dialled`.

use crate::application_version_processing::zip_of;
use crate::composed_environments::{compose, given_application, given_version, manifest};
use crate::harness::{wait_for_described_environment, wait_for_status, Emulator, SOLUTION_STACK};
use crate::lifecycle::{assert_published_host, TEST_REGION};
use crate::published_environment_name::{dialled, ok_in};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application the launches in the first suite are made under.
const APPLICATION: &str = "published-address-app";

/// The bucket each source bundle is uploaded into, one per version label.
const BUNDLE_BUCKET_PREFIX: &str = "eb-published-address-bundles";

/// The key every source bundle is uploaded under in its own bucket.
const BUNDLE_KEY: &str = "bundles/app.zip";

/// The document the deployed row serves as its root document: a bundle with no
/// runnable entry point serves the file a request addresses, so a client dialling
/// the published address reads this back.
const LAUNCH_DOCUMENT: &[u8] = b"<!doctype html><title>launched</title><p>the launch answers\n";

/// The documents the two composed environments of the second suite serve, so each
/// published address is asserted to reach its OWN environment's application.
const FRONT_DOCUMENT: &[u8] = b"<!doctype html><title>front</title><p>front answers\n";
/// See [`FRONT_DOCUMENT`].
const WORKER_DOCUMENT: &[u8] = b"<!doctype html><title>worker</title><p>worker answers\n";

/// The zone a CNAME prefix forms its fully qualified DNS NAME in, as Elastic
/// Beanstalk publishes it (`CheckDNSAvailability$FullyQualifiedCNAME`, "the fully
/// qualified CNAME to reserve when CreateEnvironment is called with the provided
/// prefix") — spelled out here rather than read off the crate, so the expectation
/// holds the service to the published form.
const PUBLISHED_CNAME_ZONE: &str = "elasticbeanstalk.com";

/// The DNS label the load-balancing service's own names carry, as AWS publishes a
/// load balancer's host (`<load balancer>.<region>.elb.<domain>`) — the form a
/// load-balanced environment's `EndpointURL` takes.
const LOAD_BALANCER_SEGMENT: &str = "elb";

/// The status line this emulator answers a client at an address it serves for an
/// environment running no application: the status a proxy answers for a request
/// it has no upstream for, which is where this emulator's environment plane
/// renders that case (`src/service/environment_plane.rs`,
/// `NO_APPLICATION_STATUS`). An answer from this emulator, which is what the rule
/// is about, and not the one an address serving no environment of this service at
/// all would get.
const NO_APPLICATION_STATUS_LINE: &str = "HTTP/1.1 502";

/// One launch, and what a client dialling the address it publishes must then be
/// served.
struct AddressRow {
    case: &'static str,
    /// The Region the launch is signed for: the same prefix in two Regions is two
    /// addresses, so a launch elsewhere publishes another address on this same
    /// host.
    region: &'static str,
    environment_name: &'static str,
    /// The `CNAMEPrefix` the launch supplies, or `None` for a launch that leaves
    /// it to be generated ("if not specified, the CNAME is generated
    /// automatically by appending a random alphanumeric string to the environment
    /// name").
    cname_prefix: Option<&'static str>,
    /// The version label whose bundle this launch deploys, for the row that puts
    /// an application behind the address; `None` for a launch that deploys none.
    version_label: Option<&'static str>,
}

/// The rows, one per form this rule generalises over.
fn rows() -> Vec<AddressRow> {
    vec![
        AddressRow {
            case: "a supplied prefix, with an application deployed",
            region: TEST_REGION,
            environment_name: "addr-deployed",
            cname_prefix: Some("addr-deployed-site"),
            version_label: Some("v-addr"),
        },
        AddressRow {
            case: "a generated prefix",
            region: TEST_REGION,
            environment_name: "addr-generated",
            cname_prefix: None,
            version_label: None,
        },
        AddressRow {
            case: "another Region",
            region: "eu-central-1",
            environment_name: "addr-other-region",
            cname_prefix: Some("addr-elsewhere"),
            version_label: None,
        },
    ]
}

/// Hold one published value to this rule: a HOST IDENTITY and nothing else, in the
/// form the member publishes.
///
/// What is asserted is the value itself: no scheme, no port and no path (the
/// shared assertion spells that out), and the FORM of the member — the CNAME a
/// name in Elastic Beanstalk's own zone, which is what a client resolves or writes
/// into a DNS record, and the `EndpointURL` the host of a load balancer or the
/// address of an instance, never a name of this service's own zone. The CNAME's
/// own labels are `published_environment_name.rs`'s subject, not this one's.
fn published_value(case: &str, member: &str, value: &str) {
    assert_published_host(case, member, value);
    match member {
        "CNAME" => assert!(
            value.ends_with(&format!(".{PUBLISHED_CNAME_ZONE}")),
            "case {case:?}: the published {member} must be a name in the zone Elastic Beanstalk \
             publishes its environments' names in, got {value:?}"
        ),
        _ => assert!(
            value.parse::<std::net::IpAddr>().is_ok()
                || value.split('.').any(|label| label == LOAD_BALANCER_SEGMENT),
            "case {case:?}: the published {member} must be a load balancer's host or an \
             instance's address, got {value:?}"
        ),
    }
}

/// The whole HTTP/1.1 answer a client gets for the published host `host`, named
/// for the `member` that published it.
///
/// One dial for the whole target: `published_environment_name::dialled` opens the
/// connection to the socket this emulator serves the environment plane on and
/// states the published host, which is what a client whose resolver points that
/// host here does, so nothing but the published value decides which environment
/// answers; [`published_value`] is what holds that value to the form the member
/// publishes.
async fn answer_at(emulator: &Emulator, case: &str, member: &str, host: &str) -> String {
    dialled(emulator, &format!("{case}, the published {member}"), host).await
}

/// Upload a bundle carrying [`LAUNCH_DOCUMENT`] as its root document and create
/// the application version `version_label` of [`APPLICATION`] from it.
async fn given_bundle(emulator: &Emulator, case: &str, version_label: &str) {
    let bucket = format!("{BUNDLE_BUCKET_PREFIX}-{version_label}");
    emulator
        .put_object(
            &bucket,
            BUNDLE_KEY,
            &zip_of(&[("index.html", LAUNCH_DOCUMENT)]),
        )
        .await;
    ok_in(
        emulator,
        case,
        TEST_REGION,
        "CreateApplicationVersion",
        &[
            ("ApplicationName", APPLICATION),
            ("VersionLabel", version_label),
            ("SourceBundle.S3Bucket", &bucket),
            ("SourceBundle.S3Key", BUNDLE_KEY),
        ],
    )
    .await;
}

/// RULE: every value an environment publishes for a client to reach it is a host
/// identity in the form the member publishes — a name in Elastic Beanstalk's own
/// zone for the CNAME, a load balancer's host or an instance's address for the
/// `EndpointURL`, neither carrying a port or a path — and this emulator answers a
/// client that dials the plane stating it.
#[tokio::test]
async fn every_published_value_is_a_host_this_emulator_answers_for() {
    let emulator = Emulator::with_object_storage();
    ok_in(
        &emulator,
        "setup",
        TEST_REGION,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    for row in rows() {
        let case = row.case;
        if let Some(version_label) = row.version_label {
            given_bundle(&emulator, case, version_label).await;
        }
        let mut params: Vec<(&str, &str)> = vec![
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", row.environment_name),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ];
        if let Some(prefix) = row.cname_prefix {
            params.push(("CNAMEPrefix", prefix));
        }
        if let Some(version_label) = row.version_label {
            params.push(("VersionLabel", version_label));
        }
        let launched = ok_in(&emulator, case, row.region, "CreateEnvironment", &params).await;
        let environment_id = launched.expect("EnvironmentId", case).to_string();
        // The launch reports BOTH addresses from the start: the name its prefix
        // forms, and the address of what answers behind that name.
        let launched_cname = launched.expect("CNAME", case).to_string();
        let endpoint_url = launched.expect("EndpointURL", case).to_string();
        wait_for_status(&emulator, case, row.environment_name, eb::state::STATUS_READY).await;
        let cname = ok_in(
            &emulator,
            case,
            row.region,
            "DescribeEnvironments",
            &[("EnvironmentIds.member.1", environment_id.as_str())],
        )
        .await
        .expect("Environments/member/CNAME", case)
        .to_string();
        assert_eq!(
            launched_cname, cname,
            "case {case:?}: the launch must publish the name the environment reads back as, got \
             {launched_cname:?}"
        );

        // Both published values obey the rule …
        published_value(case, "CNAME", &cname);
        published_value(case, "EndpointURL", &endpoint_url);
        // … and they are different values: the NAME the environment answers at,
        // and the address of what answers behind it.
        assert_ne!(
            cname, endpoint_url,
            "case {case:?}: the EndpointURL is the address behind the name, not the name"
        );

        // The prefix the NAME carries — the documented route back to it — is what
        // the name `CheckDNSAvailability` reports is formed from. The environment
        // HOLDS that prefix, so the report says the name is not available and
        // reserves none for this caller; the reported name carries no
        // environment's sub-domain, so it is not the name the environment
        // publishes.
        let (_region, prefix) = eb::state::environment_address_parts(&cname).unwrap_or_else(|| {
            panic!("case {case:?}: expected the published name to name a prefix, got {cname:?}")
        });
        let prefix = prefix.to_string();
        let checked = ok_in(
            &emulator,
            case,
            row.region,
            "CheckDNSAvailability",
            &[("CNAMEPrefix", prefix.as_str())],
        )
        .await;
        assert_eq!(
            checked.expect("Available", case),
            "false",
            "case {case:?}: the launched environment holds that prefix, got body {}",
            checked.body
        );
        let reported_name = format!("{prefix}.{}.{PUBLISHED_CNAME_ZONE}", row.region);
        assert_ne!(
            cname, reported_name,
            "case {case:?}: the name an environment publishes carries the account's sub-domain, \
             so it is not the bare name the prefix and the Region alone form"
        );

        // A later read publishes values the rule holds for too: the rule is about
        // every value this service hands a client, not only the one the launch
        // answered with.
        let described = ok_in(
            &emulator,
            case,
            row.region,
            "DescribeEnvironments",
            &[("EnvironmentIds.member.1", environment_id.as_str())],
        )
        .await;
        for member in ["CNAME", "EndpointURL"] {
            let read_back = described
                .expect(&format!("Environments/member/{member}"), case)
                .to_string();
            published_value(case, member, &read_back);
        }

        // And the client the published value exists for: a request stating that
        // host, on the socket the plane answers at. The application behind the
        // name is deployed by the launch, which has finished above — waited
        // for as a CONDITION, never as a fixed time.
        let expected = row
            .version_label
            .map(|_| String::from_utf8_lossy(LAUNCH_DOCUMENT).to_string());
        for (member, address) in [("CNAME", &cname), ("EndpointURL", &endpoint_url)] {
            let answered = answer_at(&emulator, case, member, address).await;
            match expected.as_deref() {
                Some(document) => assert!(
                    answered.starts_with("HTTP/1.1 200") && answered.contains(document),
                    "case {case:?}: a client dialling the published {member} must be served the \
                     deployed application, got {answered:?}"
                ),
                // Nothing is deployed behind this address, so what answers is
                // this emulator's own answer for an address it SERVES whose
                // environment runs no application — not the status an address
                // serving no environment of this service would get.
                None => assert!(
                    answered.starts_with(NO_APPLICATION_STATUS_LINE),
                    "case {case:?}: a client dialling the published {member} must be answered by \
                     this emulator for an address it serves, got {answered:?}"
                ),
            }
        }
    }
}

/// RULE through the OTHER launch: a `ComposeEnvironments` launch publishes the
/// same kind of host — the name its prefix forms and the address of what answers
/// behind it — and each composed environment's published host is served by the
/// application that environment runs.
#[tokio::test]
async fn a_composed_environment_publishes_a_host_this_emulator_serves() {
    let case = "a composed group";
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    let stack = SOLUTION_STACK.as_str().to_string();
    for (label, environment_name, document) in [
        ("addr-front", "addr-front-env", FRONT_DOCUMENT),
        ("addr-worker", "addr-worker-env", WORKER_DOCUMENT),
    ] {
        given_version(
            &emulator,
            case,
            label,
            &[
                (
                    "env.yaml",
                    &manifest(environment_name, Some(&stack), None, &[], &[]),
                ),
                ("index.html", document),
            ],
        )
        .await;
    }

    let composed = compose(&emulator, None, &["addr-front", "addr-worker"]).await;
    assert_eq!(
        composed.status, 200,
        "case {case:?}: expected 200 from ComposeEnvironments, got {} and body {}",
        composed.status, composed.body
    );

    for (environment_name, document) in [
        ("addr-front-env", FRONT_DOCUMENT),
        ("addr-worker-env", WORKER_DOCUMENT),
    ] {
        let case = &format!("{case}: {environment_name}");
        // The composition CREATES each environment the manifests name, so each
        // one is described under its own name once the clock has created it.
        let element = wait_for_described_environment(&emulator, case, environment_name).await;
        assert_eq!(
            element.value("EnvironmentName"),
            Some(environment_name),
            "case {case:?}: the composed environment must be described under the name its \
             manifest gave it, got body {}",
            element.body
        );
        // The created record carries the address of what answers behind the
        // name from the start; the NAME is published once the launch has
        // finished, which is what the poll below waits for.
        let endpoint_url = element.expect("EndpointURL", case).to_string();
        published_value(case, "EndpointURL", &endpoint_url);

        wait_for_status(&emulator, case, environment_name, eb::state::STATUS_READY).await;
        let cname = ok_in(
            &emulator,
            case,
            TEST_REGION,
            "DescribeEnvironments",
            &[("EnvironmentNames.member.1", environment_name)],
        )
        .await
        .expect("Environments/member/CNAME", case)
        .to_string();
        published_value(case, "CNAME", &cname);
        let document = String::from_utf8_lossy(document).to_string();
        for (member, address) in [("CNAME", &cname), ("EndpointURL", &endpoint_url)] {
            let answered = answer_at(&emulator, case, member, address).await;
            assert!(
                answered.starts_with("HTTP/1.1 200") && answered.contains(&document),
                "case {case:?}: a client dialling the published {member} must be served this \
                 environment's own application, got {answered:?}"
            );
        }
    }
}
