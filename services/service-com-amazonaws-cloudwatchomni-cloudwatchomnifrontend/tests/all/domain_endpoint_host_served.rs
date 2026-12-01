// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the other half of a CloudWatchOmni domain's announced addresses: that
//! this emulator ANSWERS at the host it announced them on.
//!
//! `Domain.domainEndpointUrl` is "The HTTPS endpoint URL for accessing the domain" (required)
//! and each `Domain.customEndpointUrls` entry is "Additional endpoint URLs derived from the
//! domain name" (`smithy_query(query="shape",shape="Domain")`): both are addresses a client
//! OPENS, so what is advertised has to be what is answered.
//!
//! The RULE this suite asserts: a request that resolved an announced endpoint — an origin-form
//! `GET` or `HEAD` carrying that `host[:port]` in its `Host` header — and PRESENTS a credential
//! is answered the page of the domain whose identity the host's LEFTMOST LABEL names, whichever
//! of the two identities it is; a host whose leftmost label names no domain of this emulator is
//! answered no domain page; the endpoint is that one page, so nothing below it is that address;
//! and a fetch presenting NO credential is answered one challenge carrying nothing of the store
//! — the same answer for an address naming a domain this emulator holds and one it does not —
//! because a domain is reached through an authenticated, domain-scoped session
//! (`smithy_query(query="operation",operation="CreateOneTimeDeepLinkCode")`).
//!
//! The rows span what the rule generalises over: which of the two identities the label names,
//! the ways the same host is written (as announced, without the port, with a trailing root
//! dot, in mixed case, carrying userinfo), the two methods a fetch uses, the labels that name
//! no domain here, the paths below the endpoint, and whether a credential is presented. Every
//! assertion names its case and the actual value.

use crate::domain_endpoint_addressing::{signed_parts, Omni, MODELLED_TARGET, REGION};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::Domain;

/// The address this suite's requests reach the emulator at, and so the authority its domains
/// are announced over.
const REACHED_ADDRESS: &str = "127.0.0.1:9297";

/// The `host[:port]` an announced endpoint URL is dialled at — everything between the scheme
/// and the path, as written.
fn announced_host(case: &str, url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url:?} is not an https URL"));
    match rest.find('/') {
        Some(end) => rest[..end].to_string(),
        None => rest.to_string(),
    }
}

/// The single custom endpoint a domain carrying a name publishes.
fn the_custom_endpoint(case: &str, domain: &Domain) -> String {
    let urls = domain.custom_endpoint_urls.clone().unwrap_or_default();
    assert_eq!(
        urls.len(),
        1,
        "case {case:?}: a domain carrying a name publishes exactly one custom endpoint, got \
         {urls:?}"
    );
    urls.into_iter().next().unwrap_or_default()
}

/// RULE: a request that resolved an announced endpoint, dialled this emulator and PRESENTS a
/// credential is answered that domain's page — for either identity's label, however the host is
/// written, and for both methods a fetch uses.
#[tokio::test]
async fn a_request_at_an_announced_host_is_answered_the_domains_page() {
    let omni = Omni::new();
    let parts = signed_parts(Some(REACHED_ADDRESS), MODELLED_TARGET);
    let created = omni.create_domain(&parts, "omni-answered-here").await;
    let id_host = announced_host("domainEndpointUrl", &created.domain_endpoint_url);
    let name_host = announced_host(
        "customEndpointUrls[0]",
        &the_custom_endpoint("the created domain", &created),
    );
    let (id_label, suffix) = id_host
        .split_once('.')
        .unwrap_or_else(|| panic!("the announced host {id_host:?} carries a label and a suffix"));
    let host_only = suffix
        .split_once(':')
        .map_or(suffix, |(host, _port)| host)
        .to_string();

    // Rows differ along which identity the label names, how the same host is written, the
    // path the client addressed (a bare root, nothing at all) and the method it used.
    for (case, method, host, path) in [
        ("the id-labelled host as announced", "GET", id_host.clone(), "/"),
        ("the name-labelled host as announced", "GET", name_host.clone(), "/"),
        (
            "the id-labelled host with no port",
            "GET",
            format!("{id_label}.{host_only}"),
            "/",
        ),
        (
            "the id-labelled host with a trailing root dot",
            "GET",
            format!("{id_label}.{host_only}."),
            "/",
        ),
        (
            "the id-labelled host in mixed case",
            "GET",
            id_host.to_uppercase(),
            "/",
        ),
        (
            "the id-labelled host carrying userinfo",
            "GET",
            format!("visitor@{id_host}"),
            "/",
        ),
        ("a HEAD of the id-labelled host", "HEAD", id_host.clone(), "/"),
    ] {
        let (status, media_type, body) = omni.fetch_at_host(method, &host, path).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a fetch at {host:?}{path} answered {status}: {body:?}"
        );
        assert!(
            media_type.starts_with("text/html"),
            "case {case:?}: expected a web page, got content-type {media_type:?}"
        );
        if method == "GET" {
            for stated in [created.domain_id.as_str(), REGION] {
                assert!(
                    body.contains(stated),
                    "case {case:?}: expected the page to state {stated:?}, got {body:?}"
                );
            }
        } else {
            assert!(
                body.is_empty(),
                "case {case:?}: a HEAD carries no body, got {body:?}"
            );
        }
    }
}

/// RULE: a host whose leftmost label names no domain of this emulator is answered no domain
/// page, and neither is a path below an announced endpoint — the endpoint is one page at the
/// root of its own host.
#[tokio::test]
async fn a_host_or_path_this_emulator_announced_nothing_at_renders_no_domain() {
    let omni = Omni::new();
    let parts = signed_parts(Some(REACHED_ADDRESS), MODELLED_TARGET);
    let created = omni.create_domain(&parts, "omni-nothing-else").await;
    let id_host = announced_host("domainEndpointUrl", &created.domain_endpoint_url);
    let suffix = id_host
        .split_once('.')
        .map(|(_label, suffix)| suffix.to_string())
        .unwrap_or_default();

    // Rows differ along why the address is none of this emulator's announced endpoints: a
    // label naming another domain id, a label naming another name, the suffix with no label
    // in front of it (the emulator's own endpoint), a label under a zone AWS publishes its
    // own endpoints in, and the announced host with a path below its root.
    for (case, host, path) in [
        (
            "a label naming another domain id",
            format!("d-nothinghere.{suffix}"),
            "/",
        ),
        (
            "a label naming another domain name",
            format!("omni-nothing-here.{suffix}"),
            "/",
        ),
        ("the emulator's own endpoint", REACHED_ADDRESS.to_string(), "/"),
        (
            "a label in a zone AWS publishes its own endpoints in",
            format!("{}.cloudwatch-omni.us-west-2.amazonaws.com", created.domain_id),
            "/",
        ),
        (
            "a path below the announced endpoint",
            id_host.clone(),
            "/auth/code",
        ),
        (
            "a document below the announced endpoint",
            id_host.clone(),
            "/index.html",
        ),
    ] {
        let (status, _media_type, body) = omni.fetch_at_host("GET", &host, path).await;
        assert_ne!(
            status, 200,
            "case {case:?}: a fetch at {host:?}{path} answered {status}: {body:?}"
        );
        assert!(
            !body.contains(REGION),
            "case {case:?}: expected no domain page at {host:?}{path}, got {body:?}"
        );
    }
}

/// RULE: the address this emulator answers a domain at FOLLOWS the stored domain — a rename
/// moves the name-labelled address, so the new label answers where the old one no longer
/// does, while the id-labelled address keeps answering.
#[tokio::test]
async fn a_rename_moves_the_host_the_name_labelled_endpoint_is_answered_at() {
    let omni = Omni::new();
    let parts = signed_parts(Some(REACHED_ADDRESS), MODELLED_TARGET);
    let created = omni.create_domain(&parts, "omni-moves-first").await;
    let id_host = announced_host("domainEndpointUrl", &created.domain_endpoint_url);
    let mut previous = announced_host(
        "customEndpointUrls[0]",
        &the_custom_endpoint("the created domain", &created),
    );

    // Rows differ along the shape of the name the domain is renamed to, each applied to the
    // domain the row before left behind.
    for (case, new_name) in [
        ("a short name", "omn".to_string()),
        ("a hyphenated name", "omni-moves-second".to_string()),
        ("one of the longest names", format!("omni-{}", "z".repeat(58))),
    ] {
        let renamed = omni
            .rename_domain(&parts, &created.domain_id, &new_name)
            .await;
        let moved = announced_host(case, &the_custom_endpoint(case, &renamed));
        assert_eq!(
            moved.split_once('.').map(|(label, _)| label),
            Some(new_name.as_str()),
            "case {case:?}: the custom endpoint's host must carry the new name, got {moved:?}"
        );

        // The new address answers the domain, the one the rename moved away from does not,
        // and the id-labelled address is unmoved.
        for (what, host, answers) in [
            ("the new name's host", moved.clone(), true),
            ("the host the rename moved away from", previous.clone(), false),
            ("the id-labelled host", id_host.clone(), true),
        ] {
            let (status, _media_type, body) = omni.fetch_at_host("GET", &host, "/").await;
            assert_eq!(
                status == 200,
                answers,
                "case {case:?}: {what} ({host:?}) answered {status}: {body:?}"
            );
            assert_eq!(
                body.contains(&created.domain_id),
                answers,
                "case {case:?}: {what} ({host:?}) rendered {body:?}"
            );
        }
        previous = moved;
    }
}

/// RULE: a fetch presenting NO credential is answered the challenge rather than the domain, and
/// the challenge is ONE page carrying nothing of the store — the same answer for an address
/// naming a domain this emulator holds and one it does not, so an anonymous caller reads
/// neither a domain nor whether this emulator holds one. Presenting a credential is what is
/// answered the domain, so it is the credential that decides and not the address.
#[tokio::test]
async fn a_fetch_presenting_no_credential_is_answered_one_challenge_carrying_no_domain() {
    let omni = Omni::new();
    let parts = signed_parts(Some(REACHED_ADDRESS), MODELLED_TARGET);
    let created = omni.create_domain(&parts, "omni-challenged").await;
    let name = created.name.clone().expect("the create reports its name");
    let id_host = announced_host("domainEndpointUrl", &created.domain_endpoint_url);
    let name_host = announced_host(
        "customEndpointUrls[0]",
        &the_custom_endpoint("the created domain", &created),
    );
    // The local path addressing this emulator also answers a domain under, which it answers
    // for every address of that shape — so it is where a held and a not-held address can be
    // compared directly.
    let held_path = omni::state::domain_endpoint_path(&created.domain_id);
    let other_path = omni::state::domain_endpoint_path("d-nothinghere");
    let other_name_path = omni::state::domain_name_endpoint_path("omni-nothing-here");

    // Rows differ along the addressing, whether the address names a domain this emulator
    // holds, and the method: every one of them is answered the same challenge.
    let mut challenges: Vec<(String, String)> = Vec::new();
    for (case, method, host, path) in [
        ("the id-labelled host", "GET", id_host.clone(), "/".to_string()),
        ("the name-labelled host", "GET", name_host.clone(), "/".to_string()),
        (
            "the local path of the held domain",
            "GET",
            REACHED_ADDRESS.to_string(),
            held_path.clone(),
        ),
        (
            "the local path of a domain this emulator does not hold",
            "GET",
            REACHED_ADDRESS.to_string(),
            other_path.clone(),
        ),
        (
            "the local name path of a domain this emulator does not hold",
            "GET",
            REACHED_ADDRESS.to_string(),
            other_name_path.clone(),
        ),
        (
            "a HEAD of the id-labelled host",
            "HEAD",
            id_host.clone(),
            "/".to_string(),
        ),
    ] {
        let (status, media_type, body) = omni
            .fetch_at_host_unsigned(method, &host, &path)
            .await;
        assert_eq!(
            status, 403,
            "case {case:?}: an unsigned fetch at {host:?}{path} answered {status}: {body:?}"
        );
        assert!(
            media_type.starts_with("text/html"),
            "case {case:?}: expected a web page, got content-type {media_type:?}"
        );
        for stated in [created.domain_id.as_str(), name.as_str(), REGION] {
            assert!(
                !body.contains(stated),
                "case {case:?}: the challenge must state nothing of the store ({stated:?}), got \
                 {body:?}"
            );
        }
        if method == "GET" {
            challenges.push((case.to_string(), body));
        } else {
            assert!(
                body.is_empty(),
                "case {case:?}: a HEAD carries no body, got {body:?}"
            );
        }
    }
    // One page: a held address and a not-held one are answered the same bytes, so nothing of
    // the store can be probed through the difference between two challenges.
    let (first_case, first) = challenges
        .first()
        .cloned()
        .expect("the rows include a GET");
    for (case, body) in &challenges {
        assert_eq!(
            *body, first,
            "case {case:?}: expected the same challenge as {first_case:?}, got {body:?}"
        );
    }

    // And presenting a credential is answered the domain at the very same addresses: it is the
    // credential that decides, not the address.
    for (case, host, path) in [
        ("the id-labelled host", id_host.clone(), "/".to_string()),
        ("the name-labelled host", name_host, "/".to_string()),
        (
            "the local path of the held domain",
            REACHED_ADDRESS.to_string(),
            held_path,
        ),
    ] {
        let (status, _media_type, body) = omni.fetch_at_host("GET", &host, &path).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a credentialed fetch at {host:?}{path} answered {status}: {body:?}"
        );
        assert!(
            body.contains(&created.domain_id),
            "case {case:?}: expected the domain's page, got {body:?}"
        );
    }
}
