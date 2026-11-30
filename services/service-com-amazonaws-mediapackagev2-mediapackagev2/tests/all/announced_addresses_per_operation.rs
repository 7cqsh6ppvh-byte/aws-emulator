// SPDX-License-Identifier: CC0-1.0

//! That EVERY operation which serializes an address announces one this emulator answers on.
//!
//! RULE under test: the host of every URL a response carries — a channel's
//! `IngestEndpoints[].Url`, the `Url` of every manifest an origin endpoint publishes, on a
//! create, a read, an update or a listing alike — is the endpoint the request that created
//! the resource reached, and never a host in one of AWS's own endpoint DNS zones: AWS owns
//! those names, this emulator serves nothing on them, and a client that dials one leaves the
//! emulated environment (or fails to resolve it at all).
//!
//! A channel group's `EgressDomain` is a DOMAIN rather than a URL, so it is judged the one
//! way a NAME can be: it carries the HOST half of that same announced address — dotted labels
//! and nothing else, no scheme, no path and no `:port`, which is the half of an authority a
//! resolver and a CDN origin accept, and the half that makes a group's egress name and its
//! manifest URLs one DNS name. The tests at the end of this file own that half, over the same
//! address table; no member of any response is excepted from the zone rule above.
//!
//! The zones are the tree's one catalog of them, called rather than copied
//! (`service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES`: `.amazonaws.com`,
//! `.amazonaws.com.cn`, `.api.aws`, `.on.aws`), so a response is judged against every zone
//! AWS publishes an endpoint in, not only the one a recording happened to show.
//!
//! The rows differ along what the rule generalises over: the ADDRESS a caller reaches this
//! emulator at (an IPv4 loopback address, a loopback name, a bracketed IPv6 literal — each
//! with a port — and a loopback name with no port at all) CROSSED with every operation whose
//! output can carry an address. Each row drives all twelve: the three channel-group
//! operations that report `EgressDomain`, the three channel operations that report
//! `IngestEndpoints`, the four origin-endpoint operations that report manifest URLs, and the
//! two listings whose item shapes carry no address member at all
//! (`ChannelGroupListConfiguration` and `ChannelListConfiguration` declare none —
//! `smithy_query(query="shape",shape="ChannelGroupListConfiguration,ChannelListConfiguration")`),
//! which are swept too so a value appearing there later is caught by the same rule.
//!
//! WHERE the announced address is pinned (the path a local URL carries, the hostname a
//! caller that resolves AWS's own hosts is given) and that the published URLs are SERVED by
//! this service belong to `published_data_plane_addressing`; this suite is the per-operation
//! sweep those two do not do.

use serde_json::{json, Value};

use crate::channel_lifecycle::Emulator as RegionalEmulator;
use crate::rejection_rule_and_negative_paths::{grant_policy, split_url, Answer, Emulator};

/// The Region every request in this suite is signed for: it travels in the SigV4 credential
/// scope, which is where the service reads it from, and is the Region the name a group
/// announces carries. Both shared clients this suite drives sign for it, so it is read off
/// the one place the crate states it rather than written again here.
const REGION: &str = crate::channel_lifecycle::REGION;

/// The names every row's fixtures are created under. One emulator per row, so the names are
/// reused across rows.
const GROUP: &str = "sweep-grp";
const CHANNEL: &str = "sweep-chan";
const ENDPOINT: &str = "sweep-ep";
const MANIFEST: &str = "index";

/// The members an address travels in: a channel group's domain, and the `Url` of an ingest
/// endpoint or of a published manifest. Every operation's output below is searched for them
/// at any depth, so a member added to a list item is swept with the rest.
const ADDRESS_MEMBERS: [&str; 2] = ["EgressDomain", "Url"];

/// One row: the authority a caller reached this emulator at.
#[derive(Debug, Clone, Copy)]
struct Addressing {
    label: &'static str,
    authority: &'static str,
}

/// The rows: the addresses a client on the machine this emulator runs on reaches it at.
const ADDRESSINGS: &[Addressing] = &[
    Addressing {
        label: "an IPv4 loopback address with a port",
        authority: "127.0.0.1:9297",
    },
    Addressing {
        label: "a loopback name with a port",
        authority: "localhost:41235",
    },
    Addressing {
        label: "a bracketed IPv6 literal with a port",
        authority: "[::1]:9297",
    },
    Addressing {
        label: "a loopback name with no port",
        authority: "localhost",
    },
];

/// One operation of the sweep: how it is called, and whether its output must carry an
/// address at all.
struct Call {
    operation: &'static str,
    method: &'static str,
    path: fn() -> String,
    body: fn() -> Option<Value>,
    /// Whether this operation's modelled output carries an address member. The two listings
    /// whose item shapes declare none are swept with `false`: nothing may appear, and
    /// nothing is required to.
    announces: bool,
}

/// Every operation whose output can carry an address, in the order one client walks them.
fn calls() -> Vec<Call> {
    vec![
        Call {
            operation: "CreateChannelGroup",
            method: "POST",
            path: || "/channelGroup".to_string(),
            body: || Some(json!({"ChannelGroupName": GROUP})),
            announces: true,
        },
        Call {
            operation: "GetChannelGroup",
            method: "GET",
            path: || format!("/channelGroup/{GROUP}"),
            body: || None,
            announces: true,
        },
        Call {
            operation: "UpdateChannelGroup",
            method: "PUT",
            path: || format!("/channelGroup/{GROUP}"),
            body: || Some(json!({"Description": "swept"})),
            announces: true,
        },
        Call {
            operation: "ListChannelGroups",
            method: "GET",
            path: || "/channelGroup".to_string(),
            body: || None,
            announces: false,
        },
        Call {
            operation: "CreateChannel",
            method: "POST",
            path: || format!("/channelGroup/{GROUP}/channel"),
            body: || Some(json!({"ChannelName": CHANNEL, "InputType": "CMAF"})),
            announces: true,
        },
        Call {
            operation: "GetChannel",
            method: "GET",
            path: || format!("/channelGroup/{GROUP}/channel/{CHANNEL}/"),
            body: || None,
            announces: true,
        },
        Call {
            operation: "UpdateChannel",
            method: "PUT",
            path: || format!("/channelGroup/{GROUP}/channel/{CHANNEL}/"),
            body: || Some(json!({"Description": "swept"})),
            announces: true,
        },
        Call {
            operation: "ListChannels",
            method: "GET",
            path: || format!("/channelGroup/{GROUP}/channel"),
            body: || None,
            announces: false,
        },
        Call {
            operation: "CreateOriginEndpoint",
            method: "POST",
            path: || format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint"),
            body: || {
                Some(json!({
                    "OriginEndpointName": ENDPOINT,
                    "ContainerType": "TS",
                    "HlsManifests": [{"ManifestName": MANIFEST}],
                }))
            },
            announces: true,
        },
        Call {
            operation: "GetOriginEndpoint",
            method: "GET",
            path: || {
                format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}")
            },
            body: || None,
            announces: true,
        },
        Call {
            operation: "UpdateOriginEndpoint",
            method: "PUT",
            path: || {
                format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}")
            },
            body: || {
                Some(json!({
                    "ContainerType": "TS",
                    "Description": "swept",
                    "HlsManifests": [{"ManifestName": MANIFEST}],
                }))
            },
            announces: true,
        },
        Call {
            operation: "ListOriginEndpoints",
            method: "GET",
            path: || format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint"),
            body: || None,
            announces: true,
        },
    ]
}

/// Send one control-plane request to `authority`: the credential scope is what the service
/// reads its Region from, so every row carries one whatever host it addressed.
async fn control(
    emulator: &Emulator,
    authority: &str,
    call: &Call,
) -> Answer {
    emulator
        .send(
            call.method,
            &(call.path)(),
            (call.body)(),
            authority,
            true,
            &[],
        )
        .await
}

/// Every address `value` carries, at any depth, as `(member, value)` pairs — the members
/// [`ADDRESS_MEMBERS`] names.
fn announced_addresses(value: &Value, member: Option<&str>, found: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (name, child) in map {
                announced_addresses(child, Some(name), found);
            }
        }
        Value::Array(items) => {
            for item in items {
                announced_addresses(item, member, found);
            }
        }
        Value::String(text) => {
            if let Some(name) = member.filter(|name| ADDRESS_MEMBERS.contains(name)) {
                found.push((name.to_string(), text.clone()));
            }
        }
        _ => {}
    }
}

/// Every string `value` carries, at any depth — what the AWS-zone sweep is applied to, so a
/// host hiding in a member this suite does not know about is caught as well.
fn strings(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for child in map.values() {
                strings(child, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                strings(item, found);
            }
        }
        Value::String(text) => found.push(text.clone()),
        _ => {}
    }
}

/// The host of one announced address: the authority of a URL, or the whole value for a
/// member that carries a bare domain.
fn announced_host(value: &str) -> String {
    if value.starts_with("https://") || value.starts_with("http://") {
        return split_url(value).0;
    }
    value.to_string()
}

#[tokio::test]
async fn every_operation_announces_the_address_the_create_reached() {
    for row in ADDRESSINGS {
        let emulator = Emulator::new();
        for call in calls() {
            let case = format!("{} / {}", row.label, call.operation);
            let answer = control(&emulator, row.authority, &call).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected HTTP 200, got {} with body {}",
                answer.status, answer.body
            );

            let mut addresses = Vec::new();
            announced_addresses(&answer.json, None, &mut addresses);

            // No string of any response may name a host in a zone AWS publishes its own
            // endpoints in: such a host is AWS's, not this emulator's. That holds for the
            // DOMAIN member too — it names the host this emulator answers the group's egress
            // on — so nothing here is excepted from the rule.
            let mut every_string = Vec::new();
            strings(&answer.json, &mut every_string);
            for text in &every_string {
                assert!(
                    !::service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES
                        .iter()
                        .any(|zone| text.contains(zone)),
                    "case {case:?}: no value may name a host in one of AWS's endpoint DNS \
                     zones, got {text:?}"
                );
            }

            assert_eq!(
                !addresses.is_empty(),
                call.announces,
                "case {case:?}: expected announces={}, got the addresses {addresses:?}",
                call.announces
            );
            for (member, value) in &addresses {
                // The DOMAIN member carries a name, not an authority: it is the host half of
                // the address the create reached, since a name may not carry the port a URL
                // does. The tests below own that half of the rule.
                if member == "EgressDomain" {
                    assert_announced_domain(&case, row.authority, value);
                    continue;
                }
                let host = announced_host(value);
                assert_eq!(
                    host, row.authority,
                    "case {case:?}: {member} must be announced on the endpoint the create \
                     reached ({:?}), got {value:?}",
                    row.authority
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The DOMAIN half of the rule: a channel group's `EgressDomain` names the host this emulator
// answers that group's egress on — the HOST half of the address the create reached — never a
// name in a zone AWS publishes its own endpoints in.
//
// The model documents the member as the domain to integrate "with a downstream CDN (such as
// Amazon CloudFront) or playback device"
// (`smithy_query(query="shape",shape="CreateChannelGroupResponse")`), so the value is an
// address a client RESOLVES and then fetches from, and a host NAME and nothing else: dotted
// labels, no scheme, no path and no `:port`. Those two facts together are the whole rule: the
// host is the one the group's own data plane is announced on, so the group's egress name and
// its manifest URLs are one DNS name, and the port the URLs may carry is the one thing the
// name drops.
//
// AWS's own per-group hostname — two opaque labels, the `egress` plane label, the signing name,
// the Region and `amazonaws.com` — is announced in exactly one case: the caller that resolves
// AWS's own hosts on an emulator served at no address at all, which is the case the group's
// whole data plane is announced host-style in, so the name and the URLs still agree.
//
// Every path that reports the member (`CreateChannelGroup`, `GetChannelGroup`,
// `UpdateChannelGroup`) reports the one name the create resolved; `ListChannelGroups` is not
// among them, because `ChannelGroupListConfiguration` declares no such member
// (`smithy_query(query="shape",shape="ChannelGroupListConfiguration")`) — which the sweep
// above pins with `announces: false`.
// ---------------------------------------------------------------------------

/// One row of the domain table: the address the creating request carried, the address a
/// forwarding front end states the client dialled (the only statement of it that survives that
/// hop), the Region the group was served in, the name it is created under, and whether the
/// address announced is one of this emulator's own or one of AWS's hosts.
#[derive(Debug, Clone, Copy)]
struct DomainRow {
    label: &'static str,
    authority: &'static str,
    forwarded: Option<&'static str>,
    region: &'static str,
    group: &'static str,
    emulators_own: bool,
}

impl DomainRow {
    /// The address a group created through this row is announced at: what a front end stated,
    /// else the host the request itself carried.
    fn announced_at(&self) -> &'static str {
        self.forwarded.unwrap_or(self.authority)
    }

    /// The extra request headers a request of this row carries.
    fn headers(&self) -> Vec<(&'static str, &'static str)> {
        self.forwarded
            .map(|stated| vec![(FORWARDED_HOST, stated)])
            .unwrap_or_default()
    }
}

/// The header a forwarding front end states the host a client dialled it at in — the tree's one
/// name for it, called rather than copied.
const FORWARDED_HOST: &str = ::service_common::data_plane_addressing::FORWARDED_HOST_HEADER;

/// The rows. The ADDRESS is the axis the rule generalises over — its shape, and where the
/// request carries it; the Region and the shape of the group's own name vary with it, so no
/// case can pass by accident of one Region or one name being special. The last row is the
/// caller that addressed one of AWS's own hosts on an emulator served at no address at all,
/// which is the one row announced AWS's own per-group hostname.
const DOMAIN_ROWS: &[DomainRow] = &[
    DomainRow {
        label: "an IPv4 loopback address with a port",
        authority: "127.0.0.1:9297",
        forwarded: None,
        region: "us-west-2",
        group: "grp",
        emulators_own: true,
    },
    DomainRow {
        label: "a loopback name with a port, and a group name no DNS label may carry",
        authority: "localhost:41235",
        forwarded: None,
        region: "eu-west-1",
        group: "Group_1",
        emulators_own: true,
    },
    DomainRow {
        label: "a bracketed IPv6 literal with a port, and the shortest group name",
        authority: "[::1]:9297",
        forwarded: None,
        region: "ap-southeast-2",
        group: "a",
        emulators_own: true,
    },
    DomainRow {
        label: "a loopback name with no port, and a long group name",
        authority: "localhost",
        forwarded: None,
        region: "us-east-1",
        group: "a-very-long-channel-group-name-that-still-has-to-fit-in-one-dns-label",
        emulators_own: true,
    },
    DomainRow {
        label: "a request re-addressed by a front end, which states the address the client \
                dialled",
        authority: "127.0.0.1:9297",
        forwarded: Some("localhost:8443"),
        region: "us-west-2",
        group: "fronted-grp",
        emulators_own: true,
    },
    DomainRow {
        label: "one of AWS's own hostnames, which is a caller that resolves them",
        authority: "mediapackagev2.eu-central-1.amazonaws.com",
        forwarded: None,
        region: "eu-central-1",
        group: "grp",
        emulators_own: false,
    },
];

/// That `value` is a bare HOST and nothing else — no scheme, no path and no port — naming the
/// case and the value it read.
///
/// `pub(crate)` because it is this crate's ONE reading of the form a domain member must carry:
/// `published_data_plane_addressing`, whose rows report the same member while asserting where
/// the group's URLs are rooted, judges it through here rather than re-stating the rule.
pub(crate) fn assert_is_a_bare_host(case: &str, value: &str) {
    assert!(
        !value.is_empty(),
        "case {case:?}: EgressDomain must carry a host, got {value:?}"
    );
    assert!(
        !value.contains("://") && !value.contains('/'),
        "case {case:?}: EgressDomain must carry no scheme and no path, got {value:?}"
    );
    // The port is read through the tree's one reading of the port an address names, so a
    // bracketed IPv6 literal's own colons are not mistaken for one.
    assert!(
        ::service_common::data_plane_addressing::addressed_port(Some(value)).is_none(),
        "case {case:?}: EgressDomain must carry no port component, got {value:?}"
    );
    // A DNS name is at most 253 characters of dot-separated labels, each 1..=63 characters of
    // letters, digits and inner hyphens — the alphabet a resolver and a CDN origin accept. An
    // address LITERAL is the one host not spelled that way, and this emulator is reached at one
    // whenever a client dials it by address.
    assert!(
        value.len() <= 253,
        "case {case:?}: EgressDomain must be no longer than a DNS name may be, got {value:?}"
    );
    if value
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<std::net::IpAddr>()
        .is_ok()
    {
        return;
    }
    for label in value.split('.') {
        assert!(
            !label.is_empty() && label.len() <= 63,
            "case {case:?}: every label of EgressDomain must be 1..=63 characters, got \
             {value:?}"
        );
        assert!(
            label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-'),
            "case {case:?}: every label of EgressDomain must be lower-case letters, digits \
             and inner hyphens, got {value:?}"
        );
    }
}

/// That `value` is the host this emulator answers a group's egress on, for a group whose data
/// plane is announced at `announced_at`: the HOST half of that authority, and nothing else.
///
/// The host half is read through the tree's one reading of the name an authority publishes
/// (`service_common::data_plane_addressing::host_only`), so the expectation is not a second
/// spelling of the rule.
///
/// `pub(crate)` for the same reason [`assert_is_a_bare_host`] is.
pub(crate) fn assert_announced_domain(case: &str, announced_at: &str, value: &str) {
    assert_is_a_bare_host(case, value);
    let expected = ::service_common::data_plane_addressing::host_only(announced_at);
    assert_eq!(
        value, expected,
        "case {case:?}: EgressDomain must name the host this emulator answers the group's \
         egress on ({expected:?}), got {value:?}"
    );
    assert!(
        !::service_common::data_plane_addressing::addresses_an_aws_endpoint(value),
        "case {case:?}: EgressDomain must name no host AWS publishes its own endpoints at, \
         got {value:?}"
    );
}

/// That `value` is the DNS name AWS publishes a channel group's egress under in `region`: this
/// service's own regional zone, with the `egress` plane label in front of it and the two opaque
/// per-account/per-group labels in front of that.
///
/// What a caller that resolves AWS's own hosts is announced on an emulator served at no address
/// at all: there is no address of this process to announce in its place, and that caller
/// resolves this name — which is also where the group's own URLs are rooted then.
///
/// The zone is the tree's one catalog of the zones AWS publishes its endpoints in, called
/// rather than copied (`AWS_ENDPOINT_DNS_SUFFIXES`' first entry is the commercial partition's
/// DNS suffix, the partition every ARN this emulator mints names).
pub(crate) fn assert_published_aws_domain(case: &str, region: &str, value: &str) {
    assert_is_a_bare_host(case, value);
    let aws_zone = ::service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES
        .first()
        .copied()
        .expect("the catalog of AWS endpoint DNS zones is not empty");
    let zone = format!(".{SIGNING_NAME}.{region}{aws_zone}");
    let Some(labels) = value.strip_suffix(&zone) else {
        panic!(
            "case {case:?}: EgressDomain must sit in this service's own regional zone \
             ({zone:?}), got {value:?}"
        )
    };
    // In front of the zone: an opaque group label, the label that names the EGRESS half of
    // the plane, and an opaque account label.
    let labels: Vec<&str> = labels.split('.').collect();
    assert_eq!(
        labels.len(),
        3,
        "case {case:?}: EgressDomain must carry a group label, the plane label and an account \
         label in front of the zone, got {value:?}"
    );
    assert_eq!(
        labels.get(1).copied(),
        Some(PLANE_LABEL),
        "case {case:?}: EgressDomain must name the EGRESS half of the plane, got {value:?}"
    );
}

/// That the host `value` announces for a group created through `row` is the one that row is
/// owed: the host this emulator answers on for a caller that resolves nothing else, and AWS's
/// own per-group hostname for one that resolves AWS's hosts on an emulator served nowhere.
fn assert_domain_of_row(case: &str, row: &DomainRow, value: &str) {
    match row.emulators_own {
        true => assert_announced_domain(case, row.announced_at(), value),
        false => assert_published_aws_domain(case, row.region, value),
    }
}

/// This service's signing name, which is the first label of the regional zone every hostname
/// it publishes sits under.
const SIGNING_NAME: &str = "mediapackagev2";

/// The label that names the EGRESS half of this service's data plane in a hostname it
/// publishes.
const PLANE_LABEL: &str = "egress";

/// Create the group for one row and report the `EgressDomain` the create, the read and the
/// update each report.
async fn reported_domains(
    emulator: &RegionalEmulator,
    row: &DomainRow,
) -> Vec<(&'static str, String)> {
    let mut reported = Vec::new();
    for (operation, method, path, body) in [
        (
            "CreateChannelGroup",
            "POST",
            "/channelGroup".to_string(),
            Some(json!({"ChannelGroupName": row.group})),
        ),
        (
            "GetChannelGroup",
            "GET",
            format!("/channelGroup/{}", row.group),
            None,
        ),
        (
            "UpdateChannelGroup",
            "PUT",
            format!("/channelGroup/{}", row.group),
            Some(json!({"Description": "a downstream CDN origin"})),
        ),
    ] {
        let (status, answered) = emulator
            .send_in_region(
                method,
                &path,
                body,
                row.authority,
                row.region,
                &row.headers(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: {operation} expected HTTP 200, got {status} with body {answered}",
            row.label
        );
        reported.push((
            operation,
            answered
                .get("EgressDomain")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ));
    }
    reported
}

#[tokio::test]
async fn every_path_reports_the_egress_domain_as_a_port_less_host() {
    for row in DOMAIN_ROWS {
        let emulator = RegionalEmulator::new();
        let reported = reported_domains(&emulator, row).await;
        let (_, announced) = &reported[0];
        for (operation, domain) in &reported {
            let case = format!("{} / {operation}", row.label);
            assert_domain_of_row(&case, row, domain);
            assert_eq!(
                domain, announced,
                "case {case:?}: every path must report the one name the create resolved \
                 ({announced:?}), got {domain:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_groups_of_one_account_are_announced_where_their_data_planes_are() {
    // The host is the one the group's own egress is SERVED on, so every group an emulator
    // serves at one address is announced that address — and the groups stay apart in the PATHS
    // their published URLs carry, which is where their identity moved. The caller that resolves
    // AWS's own hosts is the row announced AWS's per-group names, which differ per group
    // because such a name carries the group's own label.
    for row in DOMAIN_ROWS {
        let emulator = RegionalEmulator::new();
        let mut announced: Vec<String> = Vec::new();
        for group in ["first", "second", "third"] {
            let case = format!("{} / {group}", row.label);
            let (status, created) = emulator
                .send_in_region(
                    "POST",
                    "/channelGroup",
                    Some(json!({"ChannelGroupName": group})),
                    row.authority,
                    row.region,
                    &row.headers(),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreateChannelGroup expected HTTP 200, got {status} with body \
                 {created}"
            );
            let domain = created
                .get("EgressDomain")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            assert_domain_of_row(&case, row, &domain);
            match row.emulators_own {
                true => assert!(
                    announced.iter().all(|first| first == &domain),
                    "case {case:?}: every group this emulator serves at one address is \
                     announced there, got {domain:?} beside {announced:?}"
                ),
                false => assert!(
                    !announced.contains(&domain),
                    "case {case:?}: a caller that resolves AWS's own hosts is owed a name per \
                     group, got {domain:?} again among {announced:?}"
                ),
            }
            announced.push(domain);
        }
    }
}

/// The addresses a creating request can arrive on, which is the axis the announcement follows:
/// every shape of this emulator's own endpoint (an IPv4 loopback address and a bracketed IPv6
/// literal, each with a port, a loopback name with a port and one with none), plus one of AWS's
/// own hostnames for the Region the group is served in.
fn create_addresses(region: &str) -> Vec<String> {
    vec![
        "127.0.0.1:9297".to_string(),
        "localhost:41235".to_string(),
        "[::1]:9297".to_string(),
        "localhost".to_string(),
        format!("{SIGNING_NAME}.{region}.amazonaws.com"),
    ]
}

#[tokio::test]
async fn the_announced_domain_follows_the_address_the_create_reached() {
    // The member is an address a client RESOLVES and then fetches from, so it follows the
    // address the create arrived on: a caller that reaches this emulator is announced the host
    // it is already talking to, and only a caller that resolves AWS's own hosts — on an
    // emulator served at no address at all — is announced the name AWS publishes there. The
    // rows cross that address axis with the Region the group is served in and the shape of its
    // own name, so no case can pass by accident of one Region or one name being special.
    for (region, group) in [
        ("us-west-2", "grp"),
        ("eu-west-1", "Group_1"),
        ("ap-southeast-2", "a"),
        (
            "us-east-1",
            "a-very-long-channel-group-name-that-still-has-to-fit-in-one-dns-label",
        ),
    ] {
        for authority in create_addresses(region) {
            // One emulator per address: the same group name is created in each, so what is
            // compared is the name announced for one resource, not two.
            let emulator = RegionalEmulator::new();
            let case = format!("{region} / {group} / reached at {authority}");
            let (status, created) = emulator
                .send_in_region(
                    "POST",
                    "/channelGroup",
                    Some(json!({"ChannelGroupName": group})),
                    &authority,
                    region,
                    &[],
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreateChannelGroup expected HTTP 200, got {status} with body \
                 {created}"
            );
            let domain = created
                .get("EgressDomain")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            // A caller that reached one of AWS's own hostnames resolves them; every other
            // address is one of this emulator's own.
            match ::service_common::data_plane_addressing::names_a_service(&authority) {
                true => assert_published_aws_domain(&case, region, &domain),
                false => assert_announced_domain(&case, &authority, &domain),
            }
        }
    }
}

#[tokio::test]
async fn the_announced_domain_is_resolved_once_by_the_create_and_only_read_afterwards() {
    // The choice is the create's and is stored: a later read reports what the create resolved,
    // whatever address that read itself arrives on, so two clients of one group are never
    // pointed at two hosts. Each row's group is created through its own address and then read
    // through every row's address in turn.
    for created_through in DOMAIN_ROWS {
        let emulator = RegionalEmulator::new();
        let reported = reported_domains(&emulator, created_through).await;
        let (_, announced) = reported.first().expect("the create reports a domain").clone();

        for read_through in DOMAIN_ROWS {
            let case = format!(
                "{} / read through {}",
                created_through.label, read_through.label
            );
            let (status, answered) = emulator
                .send_in_region(
                    "GET",
                    &format!("/channelGroup/{}", created_through.group),
                    None,
                    read_through.authority,
                    created_through.region,
                    &read_through.headers(),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetChannelGroup expected HTTP 200, got {status} with body \
                 {answered}"
            );
            let domain = answered
                .get("EgressDomain")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                domain, announced,
                "case {case:?}: the read must report the host the create resolved \
                 ({announced:?}), got {domain:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_announced_domain_is_a_host_this_service_answers_on() {
    // The name is only usable if what is fetched at it reaches this service: what answers
    // there is the group's own egress, which this service serves at the URLs it publishes
    // beneath the group — so the fetch below is addressed to the published URL, whose host is
    // the announced name plus the port a name may not carry.
    let authority = DOMAIN_ROWS[0].authority;
    let emulator = Emulator::new();
    let created = emulator
        .send(
            "POST",
            "/channelGroup",
            Some(json!({"ChannelGroupName": GROUP})),
            authority,
            true,
            &[],
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: CreateChannelGroup expected HTTP 200, got {} with body {}",
        created.status, created.body
    );
    let domain = created.string("EgressDomain").to_string();
    assert_announced_domain("the announced domain", authority, &domain);

    let channel = emulator
        .send(
            "POST",
            &format!("/channelGroup/{GROUP}/channel"),
            Some(json!({"ChannelName": CHANNEL, "InputType": "CMAF"})),
            authority,
            true,
            &[],
        )
        .await;
    assert_eq!(
        channel.status, 200,
        "setup: CreateChannel expected HTTP 200, got {} with body {}",
        channel.status, channel.body
    );
    let endpoint = emulator
        .send(
            "POST",
            &format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint"),
            Some(json!({
                "OriginEndpointName": ENDPOINT,
                "ContainerType": "TS",
                "HlsManifests": [{"ManifestName": MANIFEST}],
            })),
            authority,
            true,
            &[],
        )
        .await;
    assert_eq!(
        endpoint.status, 200,
        "setup: CreateOriginEndpoint expected HTTP 200, got {} with body {}",
        endpoint.status, endpoint.body
    );

    // The port the emulator is reached on lives in the published URL, which is the member
    // allowed to carry one; the announced name is that URL's host without it, so a group's
    // egress name and its manifest URLs are one DNS name.
    let published = endpoint.json["HlsManifests"][0]["Url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (url_host, path) = split_url(&published);
    assert_eq!(
        url_host, authority,
        "a published URL carries the authority the create reached, got {published:?}"
    );
    assert_eq!(
        ::service_common::data_plane_addressing::host_only(&url_host),
        domain,
        "the announced domain must be the host the group's manifests are served on, got \
         {published:?}"
    );
    assert!(
        path.contains(&format!("/{REGION}/")),
        "the published URL must carry the Region its host does not, got {published:?}"
    );

    // A fetch of the published URL — the announced host, with the port a name may not carry —
    // is answered by this service: refused for want of a grant, and served once one is in
    // place.
    let denied = emulator
        .send("GET", &path, None, &url_host, false, &[])
        .await;
    assert_eq!(
        denied.status, 403,
        "a fetch at the announced domain with no read grant expected HTTP 403, got {} with \
         body {}",
        denied.status, denied.body
    );
    assert!(
        !denied.body.contains("UnknownService"),
        "the announced domain must be claimed by this service, got {}",
        denied.body
    );
    let granted = emulator
        .send(
            "POST",
            &format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}/policy"),
            Some(json!({"Policy": grant_policy("mediapackagev2:GetObject")})),
            authority,
            true,
            &[],
        )
        .await;
    assert_eq!(
        granted.status, 200,
        "setup: PutOriginEndpointPolicy expected HTTP 200, got {} with body {}",
        granted.status, granted.body
    );
    let authorized = emulator
        .send("GET", &path, None, &url_host, false, &[])
        .await;
    assert_eq!(
        authorized.status, 404,
        "an authorized fetch at the announced domain with nothing packaged expected HTTP 404, \
         got {} with body {}",
        authorized.status, authorized.body
    );
}

#[tokio::test]
async fn the_announced_domain_is_the_host_the_groups_manifests_are_served_on() {
    // What the member is FOR: a client resolves it and fetches the group's egress there. So the
    // host it announces is the host the group's own manifest URLs are rooted on — the URL keeps
    // the port the name drops, and nothing else differs. Driven over the whole address table,
    // so the agreement holds for every addressing. (A channel's INGEST endpoints are the other
    // half of the plane and are published on hosts of their own; `ingest_endpoint_hosts` owns
    // that half.)
    for row in DOMAIN_ROWS {
        let emulator = RegionalEmulator::new();
        let group = row.group;
        let reported = reported_domains(&emulator, row).await;
        let (_, announced) = reported.first().expect("the create reports a domain").clone();

        let (status, channel) = emulator
            .send_in_region(
                "POST",
                &format!("/channelGroup/{group}/channel"),
                Some(json!({"ChannelName": CHANNEL, "InputType": "CMAF"})),
                row.authority,
                row.region,
                &row.headers(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateChannel expected HTTP 200, got {status} with body {channel}",
            row.label
        );
        let (status, endpoint) = emulator
            .send_in_region(
                "POST",
                &format!("/channelGroup/{group}/channel/{CHANNEL}/originEndpoint"),
                Some(json!({
                    "OriginEndpointName": ENDPOINT,
                    "ContainerType": "TS",
                    "HlsManifests": [{"ManifestName": MANIFEST}],
                })),
                row.authority,
                row.region,
                &row.headers(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateOriginEndpoint expected HTTP 200, got {status} with body \
             {endpoint}",
            row.label
        );

        // Every manifest URL the endpoint published, whichever family member it travels in, is
        // rooted on the host the group announced.
        let mut addresses = Vec::new();
        announced_addresses(&endpoint, None, &mut addresses);
        let urls: Vec<&(String, String)> = addresses
            .iter()
            .filter(|(member, _)| member == "Url")
            .collect();
        assert!(
            !urls.is_empty(),
            "case {:?}: the endpoint must publish at least one manifest URL, got {endpoint}",
            row.label
        );
        for (member, url) in urls {
            let served_on =
                ::service_common::data_plane_addressing::host_only(&announced_host(url))
                    .to_string();
            assert_eq!(
                served_on, announced,
                "case {:?}: the group's {member} must be served on the host it announced \
                 ({announced:?}), got {url:?}",
                row.label
            );
        }
    }
}
