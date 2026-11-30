// SPDX-License-Identifier: CC0-1.0

//! An origin fault that lives in the DISTRIBUTION's own configuration, diagnosed and repaired
//! from where a client observes one: a socket dialled at the address a deployed distribution
//! published as its `DomainName`, with Amazon S3 mounted beside CloudFront on one engine so the
//! answer that comes back is a real object store's.
//!
//! RULE: a viewer request that reaches the address a distribution publishes as its `DomainName`
//! is answered by that distribution's edge from the configuration CURRENTLY stored for it — the
//! origin fetch the matching cache behaviour composes, answered with the origin's object or with
//! the origin's own error response — so an accepted `UpdateDistribution` is what decides what
//! that one address serves next, and the address itself is the distribution's and is not
//! re-minted by the update: the update's own answer, every read after it and the listener all
//! keep reporting and serving the same value.
//!
//! That is the second half of an origin-error lifecycle, and the half the sibling
//! [`crate::edge_origin_diagnosis_at_the_published_domain_name`] does not state: there the fault
//! and the repair are the ORIGIN's, made through the origin's own API with nothing said to
//! CloudFront. Here the stored configuration is what composes a fetch the origin will not serve,
//! so the repair is a client's own `UpdateDistribution` — and a client that cannot re-observe the
//! same address after one cannot confirm the repair at all.
//!
//! The rows differ along what the rule generalises over: WHICH member of the stored
//! configuration the fault lives in — the origin's `OriginAccessControlId`, so the origin fetch
//! carries no credential at all and the bucket answers it as it answers any caller presenting
//! none; its `OriginPath`, which "CloudFront appends ... to the value of `DomainName`", so the
//! fetch composes a key the bucket holds nothing at; and its `DomainName`, "the domain name for
//! the origin", so the fetch addresses a bucket nothing holds — crossed with the form of the key
//! (a tenant prefix, a bare name) and the class of error the origin therefore answers with.
//!
//! Every error leg, on both schemes, reads the ORIGIN's own envelope off the answer, which
//! CloudFront's own refusal body does not carry: without that, a leg would pass against an edge
//! that refused the request itself and never asked the origin. Both schemes a viewer may dial are
//! observed — the
//! `https://<DomainName>/<path>` a client composes from the published value, through a stock TLS
//! client, and the same request in the clear, where `X-Cache` says the edge served it and WHICH
//! of the origin and the cache produced it.
//!
//! The topology, the staging, the origin access control and the two dialling clients are the
//! siblings' own — [`crate::edge_signed_s3_origin`] owns the two services over one engine, the
//! bucket staging and the policy write, [`crate::edge_lambda_url_origin`] the viewer clients, and
//! the sibling above the two readings of an answer — reused rather than copied. The distribution
//! document is built here because the members this rule varies are the ones the shared builder
//! fixes.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::DEFAULT_PRICE_CLASS;

use crate::distribution_lifecycle::{
    awaited_deployment, create_distribution, get_distribution, is_published_edge_address,
    update_distribution, API_VERSION,
};
use crate::edge_lambda_url_origin::{dial_over_tls, Answered, Edge};
use crate::edge_origin_diagnosis_at_the_published_domain_name::{
    assert_relays_the_origin_error, assert_serves_the_object, OriginError,
};
use crate::edge_signed_access::{CACHING_DISABLED, ERROR, MISS};
use crate::edge_signed_s3_origin::{
    create_origin_access_control, grant, origin_domain, Emulator, ORIGIN_ENVELOPE_MEMBER,
};

/// The id the one origin of every row carries, and the id its default cache behaviour targets.
const ORIGIN_ID: &str = "origin-bucket";

/// Which member of the stored distribution configuration a row's fault lives in — and so the one
/// member its repair changes.
#[derive(Debug, Clone, Copy)]
enum Fault {
    /// The origin names NO origin access control, so CloudFront makes the origin fetch carrying
    /// no credential and the bucket — whose policy grants the CloudFront service principal alone
    /// — answers it as it answers any caller presenting none.
    NoAccessControl,
    /// The origin's `OriginPath` names a directory the bucket holds no object under, so the fetch
    /// composes a key that is not there. The value is the faulted directory.
    OriginPath(&'static str),
    /// The origin's `DomainName` addresses a bucket nothing holds. The value is that bucket's
    /// name.
    OriginDomain(&'static str),
}

/// One row: the bucket and the object that belongs in it, the path the viewer asks for under the
/// origin's directory, the configuration member the fault lives in, and what the origin therefore
/// answers while that fault stands.
struct Row {
    case: &'static str,
    bucket: &'static str,
    /// The key the bucket holds the object at, and the bytes it holds there.
    key: &'static str,
    body: &'static str,
    /// The `OriginPath` the WHOLE configuration carries and the path the viewer asks for under
    /// it: together they compose [`Row::key`], which [`prepare`] asserts before staging a row.
    origin_path: &'static str,
    viewer_path: &'static str,
    fault: Fault,
    origin_error: OriginError,
}

/// The table: one row per faulted configuration member, over both forms of key and both classes
/// of error such a fetch earns.
///
/// The codes are Amazon S3's own, from its published error-response list — `AccessDenied` for a
/// read its policies leave to nobody, which is what both a credential-less read of a private
/// object and a read of an absent key under a grant of `s3:GetObject` ALONE earn ("if the object
/// that you request doesn't exist, the error that Amazon S3 returns depends on whether you also
/// have the `s3:ListBucket` permission", `GetObject`), and `NoSuchBucket` for "the specified
/// bucket does not exist".
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an origin that names no access control, a key under a tenant prefix",
            bucket: "cf-update-repair-unsigned",
            key: "tenant-alpha/index.html",
            body: "<p>tenant alpha, reached once the origin request is signed</p>",
            origin_path: "",
            viewer_path: "/tenant-alpha/index.html",
            fault: Fault::NoAccessControl,
            origin_error: OriginError {
                status: 403,
                code: "AccessDenied",
                x_cache: ERROR,
            },
        },
        Row {
            case: "an origin that names no access control, a bare key",
            bucket: "cf-update-repair-unsigned-bare",
            key: "index.html",
            body: "<p>the bare object, reached once the origin request is signed</p>",
            origin_path: "",
            viewer_path: "/index.html",
            fault: Fault::NoAccessControl,
            origin_error: OriginError {
                status: 403,
                code: "AccessDenied",
                x_cache: ERROR,
            },
        },
        Row {
            case: "an origin directory the bucket holds nothing under",
            bucket: "cf-update-repair-origin-path",
            key: "tenant-beta/index.html",
            body: "<p>tenant beta, reached once the origin directory is the right one</p>",
            origin_path: "/tenant-beta",
            viewer_path: "/index.html",
            fault: Fault::OriginPath("/tenant-absent"),
            origin_error: OriginError {
                status: 403,
                code: "AccessDenied",
                x_cache: ERROR,
            },
        },
        Row {
            case: "an origin addressing a bucket nothing holds",
            bucket: "cf-update-repair-domain",
            key: "tenant-gamma/index.html",
            body: "<p>tenant gamma, reached once the origin addresses its own bucket</p>",
            origin_path: "",
            viewer_path: "/tenant-gamma/index.html",
            fault: Fault::OriginDomain("cf-update-repair-no-such-bucket"),
            origin_error: OriginError {
                status: 404,
                code: "NoSuchBucket",
                x_cache: MISS,
            },
        },
    ]
}

/// The whole `DistributionConfig` for one S3 origin: the bucket `bucket` is addressed at, the
/// directory `origin_path` the fetch is composed under, and the origin access control `control`
/// the origin is fronted by (empty for an origin fronted by none).
///
/// `UpdateDistribution` submits the configuration WHOLE, so the one builder serves the create and
/// the repair: the two documents of a row differ in the one member its fault lives in and in
/// nothing else. The price class is stated because an update submits the whole configuration and
/// a member the resource carries may not be left out of it, and it is the value this service
/// itself resolves for a configuration that names none ([`DEFAULT_PRICE_CLASS`]), so the create's
/// document and the repair's agree on it.
fn config_xml(caller_reference: &str, bucket: &str, origin_path: &str, control: &str) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>{ORIGIN_ID}</Id><DomainName>{}</DomainName>\
         <OriginPath>{origin_path}</OriginPath>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         <OriginAccessControlId>{control}</OriginAccessControlId>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>{ORIGIN_ID}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <AllowedMethods><Quantity>2</Quantity>\
         <Items><Method>GET</Method><Method>HEAD</Method></Items></AllowedMethods>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>{caller_reference}</Comment>\
         <PriceClass>{DEFAULT_PRICE_CLASS}</PriceClass>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        origin_domain(bucket)
    )
}

/// What one row left behind for the viewer phases.
struct Prepared {
    case: &'static str,
    key: &'static str,
    body: &'static str,
    viewer_path: &'static str,
    origin_error: OriginError,
    /// The distribution's id and the `DomainName` it published.
    id: String,
    domain: String,
    /// The configuration whose every member names the whole origin — the document the repair
    /// submits.
    repaired: String,
}

impl Prepared {
    /// The published name and the address it is dialled at. They are ONE value here: what this
    /// emulator publishes IS the address it answers that distribution's edge on, which is the
    /// first half of the rule and is asserted as such below.
    fn edge(&self) -> Edge {
        Edge {
            domain: self.domain.clone(),
            address: Some(self.domain.clone()),
        }
    }
}

/// Stage one row: the bucket and the object that belongs in it, the origin access control the
/// repaired origin is fronted by, the distribution whose stored configuration carries the row's
/// FAULT, and the bucket policy granting that distribution the read.
///
/// The grant is written after the create, because it is scoped to the distribution's own ARN —
/// the order a client has to follow — so the only thing standing between the viewer and the
/// object is the configuration member the row faulted.
async fn prepare(emulator: &Emulator, index: usize, row: &Row) -> Prepared {
    let case = row.case;
    assert_eq!(
        format!("{}{}", row.origin_path, row.viewer_path),
        format!("/{}", row.key),
        "case {case:?}: the row's origin directory and viewer path must compose the key the \
         bucket holds the object at"
    );
    emulator
        .staged_object(case, row.bucket, row.key, row.body)
        .await;
    let reference = format!("update-repair-{index}");
    let control = create_origin_access_control(&emulator.setup, case, &reference).await;
    let faulted = match row.fault {
        Fault::NoAccessControl => config_xml(&reference, row.bucket, row.origin_path, ""),
        Fault::OriginPath(directory) => config_xml(&reference, row.bucket, directory, &control),
        Fault::OriginDomain(bucket) => config_xml(&reference, bucket, row.origin_path, &control),
    };
    let created = create_distribution(&emulator.setup, &faulted).await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: CreateDistribution answered {}: {}",
        created.status, created.raw
    );
    let read = |member: &str| {
        created
            .root()
            .find_text(member)
            .unwrap_or_else(|| panic!("case {case:?}: the created distribution reports no {member}"))
            .to_string()
    };
    let (id, domain, arn) = (read("Id"), read("DomainName"), read("ARN"));
    emulator
        .staged_policy(case, row.bucket, &grant(row.bucket, &arn))
        .await;
    Prepared {
        case,
        key: row.key,
        body: row.body,
        viewer_path: row.viewer_path,
        origin_error: row.origin_error,
        id,
        domain,
        repaired: config_xml(&reference, row.bucket, row.origin_path, &control),
    }
}

/// Repair the row through CLOUDFRONT's own API: submit the configuration whose origin names the
/// whole bucket, the right directory and the control that signs the fetch, under the version the
/// current read reports. Answers nothing — what the update must NOT change, the published
/// address, is asserted here.
async fn repair(emulator: &Emulator, row: &Prepared) {
    let case = row.case;
    let current = get_distribution(&emulator.setup, &row.id).await;
    let version = current.header("etag").to_string();
    let updated = update_distribution(&emulator.setup, &row.id, &row.repaired, Some(&version)).await;
    assert_eq!(
        updated.status, 200,
        "case {case:?}: expected HTTP 200 from UpdateDistribution, got {} with {}",
        updated.status, updated.raw
    );
    let reported = updated.root().find_text("DomainName").unwrap_or_default();
    assert_eq!(
        reported, row.domain,
        "case {case:?} (UpdateDistribution): expected the published address {:?} to survive the \
         update, got {reported:?}",
        row.domain
    );
}

/// Assert that the published address is one a client here can dial and that `reading` names the
/// read whose `DomainName` is that same value.
fn assert_publishes_the_dialled_address(row: &Prepared, reading: &str, reported: &str) {
    let case = row.case;
    assert!(
        is_published_edge_address(&row.domain),
        "case {case:?}: expected an address a client can dial (host:port), got {:?}",
        row.domain
    );
    assert_eq!(
        reported, row.domain,
        "case {case:?} ({reading}): expected the published address {:?}, got {reported:?}",
        row.domain
    );
}

/// Assert that the answer a TLS client was handed is the ORIGIN's own error for this request.
///
/// The one reading of a TLS answer, beside [`assert_relays_the_origin_error`] for one that came
/// off a plaintext connection: a TLS client reports the status and the body rather than the whole
/// exchange, so the cache-outcome header that reading also checks is not among what this leg can
/// be held to — every other check it makes is made here, the object's bytes included.
fn assert_tls_relays_the_origin_error(
    case: &str,
    leg: &str,
    status: u16,
    body: &str,
    expected: OriginError,
    object_body: &str,
) {
    assert_eq!(
        status, expected.status,
        "case {case:?} ({leg}): expected the origin's status {}, got {status} with {body:?}",
        expected.status
    );
    assert!(
        body.contains(&format!("<Code>{}</Code>", expected.code)),
        "case {case:?} ({leg}): expected the origin's error code {:?}, got {body:?}",
        expected.code
    );
    // The document is the ORIGIN's, not CloudFront's own refusal of the same class: without this,
    // the leg would pass against an edge that refused the request itself and never asked the
    // origin.
    assert!(
        body.contains(ORIGIN_ENVELOPE_MEMBER),
        "case {case:?} ({leg}): expected the ORIGIN's own error document, which carries \
         {ORIGIN_ENVELOPE_MEMBER:?}, got {body:?}"
    );
    assert!(
        !body.contains(object_body),
        "case {case:?} ({leg}): a refused read must not carry the object's bytes, got {body:?}"
    );
}

/// The whole lifecycle, over the table: a client holding only the published `DomainName` dials
/// it, observes the origin's own error for the fetch the stored configuration composes, repairs
/// that configuration with `UpdateDistribution`, and is served the object at the same address.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_update_decides_what_the_published_domain_name_serves_next() {
    let emulator = Emulator::new();

    // Every row's distribution is staged first, so the propagation each one is owed runs for all
    // of them at once rather than one row at a time.
    let mut prepared: Vec<Prepared> = Vec::new();
    for (index, row) in rows().iter().enumerate() {
        prepared.push(prepare(&emulator, index, row).await);
    }

    // The first half of the rule, before a viewer request is sent: the published value is an
    // address a client here can dial, and the read of the distribution reports that same value.
    for row in &prepared {
        let read = get_distribution(&emulator.setup, &row.id).await;
        let reported = read.root().find_text("DomainName").unwrap_or_default();
        assert_publishes_the_dialled_address(row, "GetDistribution", reported);
    }

    // 1. The BEFORE state, at the published address: what the origin answers the fetch the
    //    faulted configuration composes — its own status, code and envelope, which is the signal
    //    a diagnosis reads.
    for row in &prepared {
        let case = row.case;
        // A configuration that has not reached the edge locations serves no viewer, and the
        // CLOCK owes that propagation: the condition is polled for, never a span waited out.
        awaited_deployment(&emulator.setup, case, &row.id).await;
        let expected = row.origin_error;

        let (status, body) = dial_over_tls(
            case,
            &row.domain,
            format!("https://{}{}", row.domain, row.viewer_path),
            None,
        )
        .await;
        assert_tls_relays_the_origin_error(
            case,
            "dialled over TLS, before the update",
            status,
            &body,
            expected,
            row.body,
        );

        let answered = Answered::of_stating(case, &row.edge(), "GET", row.viewer_path, &[]).await;
        assert_relays_the_origin_error(
            &answered,
            case,
            "dialled in the clear, before the update",
            expected,
            row.body,
        );
    }

    // 2. The repair, made through CloudFront's own API with nothing said to the origin.
    for row in &prepared {
        repair(&emulator, row).await;
    }

    // 3. The AFTER state, at that same address: the object the origin holds at the key the
    //    repaired configuration composes, and the address still the one the distribution
    //    publishes.
    for row in &prepared {
        let case = row.case;
        awaited_deployment(&emulator.setup, case, &row.id).await;

        let answered = Answered::of_stating(case, &row.edge(), "GET", row.viewer_path, &[]).await;
        assert_serves_the_object(
            &answered,
            case,
            "dialled in the clear, after the update",
            row.body,
        );

        let (status, body) = dial_over_tls(
            case,
            &row.domain,
            format!("https://{}{}", row.domain, row.viewer_path),
            None,
        )
        .await;
        assert_eq!(
            (status, body.as_str()),
            (200, row.body),
            "case {case:?} (dialled over TLS, after the update): expected the object {:?} held at \
             {:?}, got {status} with {body:?}",
            row.body,
            row.key
        );

        let read = get_distribution(&emulator.setup, &row.id).await;
        let reported = read.root().find_text("DomainName").unwrap_or_default();
        assert_publishes_the_dialled_address(row, "GetDistribution after the update", reported);
    }
}
