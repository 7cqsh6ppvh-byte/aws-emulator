// SPDX-License-Identifier: CC0-1.0

//! Whichever call MINTED it, a deployed distribution publishes an address a viewer DIALS, and
//! what answers on it is that distribution's own edge over a PRIVATE Amazon S3 origin — two
//! services on one engine, reached on a real socket with no credential of any kind.
//!
//! RULE: the `DomainName` a distribution publishes is the authority of an address this emulator
//! accepts a viewer connection on, it belongs to the distribution RECORD rather than to the call
//! that minted it, and a viewer that dials it is answered by that distribution's configured
//! behaviour and origin. `Distribution$DomainName` is "the domain name that corresponds to the
//! distribution … such as `d111111abcdef8.cloudfront.net`", and everything a viewer does with it
//! is open a connection to it and send HTTP — so a name in a zone nothing on this machine
//! resolves leaves the client that was handed it with a transport error in place of any HTTP
//! condition it could classify, whatever the control plane then reports about the distribution.
//!
//! The rows differ along what the rule generalises over: WHICH operation minted the
//! distribution — `CreateDistribution`, `CreateDistributionWithTags`, and `CopyDistribution`,
//! which mints one from another distribution's STORED configuration rather than from a
//! submitted document — crossed with the form of the key the viewer then asks for (a bare name,
//! a nested prefix, the object a bare root URL resolves to). Each row dials the address its own
//! minting call published.
//!
//! Only a cross-service suite can state it: the published address, the mint and the edge are
//! CloudFront's records, while the bytes the dialled address serves and the document that locks
//! them away from every other reader are Amazon S3's. The CloudFront crate's own
//! `published_address_every_mint` suite spans the same three mints against an origin inside that
//! one crate, and the sibling suites here dial a created distribution's address over an S3
//! origin ([`super::cloudfront_dialled_edge_address_over_a_private_s3_origin`]) and over an API
//! Gateway one — none of them dials the address a COPY published, which runs under a
//! configuration no call submitted to it.
//!
//! The harness is the sibling suites': the two-service router, the S3 and origin-access-control
//! setup calls and the deployment poll of
//! [`super::cloudfront_oac_s3_origin_edge`], and the viewer's own socket of
//! [`super::cloudfront_dialled_edge_address_over_a_private_s3_origin`] — reused rather than
//! copied.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use super::cloudfront_dialled_edge_address_over_a_private_s3_origin::{dial, is_dialable};
use super::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, call, create_bucket, create_origin_access_control, edge_listener_authority,
    emulator, is_published_edge_address, origin_domain, policy, put_bucket_policy, put_object,
    Answer, API_VERSION, CLOUDFRONT_HOST, CLOUDFRONT_PRINCIPAL,
};

/// The one private bucket every row's distribution fronts, and the objects it holds — one per
/// row, so what a row is served is the object its own request named.
const BUCKET: &str = "every-mint-dialled-origin";

/// The origin id each configuration's one origin carries, and the one its behaviour targets.
const ORIGIN_ID: &str = "origin-bucket";

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero: every
/// viewer request under it reaches the origin, so what a row reads is the origin's own answer
/// rather than one held at the edge.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// What the edge reports in `X-Cache` for an answer the ORIGIN produced for this request.
const MISS: &str = "Miss from cloudfront";

/// The `Status` CloudFront reports once a configuration has reached the edge locations, which
/// is the state a viewer request is served in.
const DEPLOYED: &str = "Deployed";

// ---------------------------------------------------------------------------
// The operations that mint a distribution
// ---------------------------------------------------------------------------

/// One operation that mints a standard distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mint {
    /// `POST /2020-05-31/distribution`.
    Create,
    /// `POST /2020-05-31/distribution?WithTags`, whose payload is a `DistributionConfigWithTags`.
    CreateWithTags,
    /// `POST /2020-05-31/distribution/{PrimaryDistributionId}/copy`, which mints a distribution
    /// from another one's STORED configuration — the request carries only a `CallerReference`
    /// and an `Enabled` flag, so nothing about the origin or the behaviour comes from it.
    Copy,
}

impl Mint {
    /// The operation's own name, which every assertion names its row by.
    fn case(self) -> &'static str {
        match self {
            Mint::Create => "CreateDistribution",
            Mint::CreateWithTags => "CreateDistributionWithTags",
            Mint::Copy => "CopyDistribution",
        }
    }
}

/// One row: the call that mints the distribution, and the object the viewer then asks its
/// published address for.
struct Row {
    mint: Mint,
    /// The key the row's object is stored under, which is also what the viewer asks for.
    key: &'static str,
    /// The object's bytes, which is what the dialled address has to serve.
    body: &'static str,
    /// The path the viewer requests: the key itself, or the bare root of a distribution whose
    /// `DefaultRootObject` names that key.
    request_path: &'static str,
    /// The object a bare root URL resolves to, when the row names one.
    root_object: Option<&'static str>,
}

/// The table: every mint, crossed with the form of the key the viewer asks for.
const ROWS: &[Row] = &[
    Row {
        mint: Mint::Create,
        key: "asset.txt",
        body: "the object a created distribution serves",
        request_path: "/asset.txt",
        root_object: None,
    },
    Row {
        mint: Mint::CreateWithTags,
        key: "static/app/main.js",
        body: "export const servedByTheTaggedMint = true;\n",
        request_path: "/static/app/main.js",
        root_object: None,
    },
    Row {
        mint: Mint::Copy,
        key: "index.html",
        body: "<p>the object a copied distribution serves</p>",
        request_path: "/",
        root_object: Some("index.html"),
    },
];

/// The `DistributionConfig` every row submits: the one private bucket as an S3 origin with
/// `control` attached, the caching-disabled policy on the default behaviour, and the row's
/// `DefaultRootObject` when it names one.
fn distribution_config(
    caller_reference: &str,
    control: &str,
    root_object: Option<&str>,
) -> String {
    let root = root_object
        .map(|object| format!("<DefaultRootObject>{object}</DefaultRootObject>"))
        .unwrap_or_default();
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>{root}\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>{ORIGIN_ID}</Id><DomainName>{origin}</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         <OriginAccessControlId>{control}</OriginAccessControlId>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>{ORIGIN_ID}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>a private s3 origin behind every mint</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        origin = origin_domain(BUCKET),
    )
}

/// What one minting call answered: the distribution's id and the name it published.
struct Minted {
    id: String,
    domain: String,
}

/// Read `(Id, DomainName)` off a minting call's answer, holding the call to the 201 the model
/// declares for it.
fn minted(case: &str, answered: &Answer) -> Minted {
    assert_eq!(
        answered.status,
        201,
        "case {case:?}: the minting call must be accepted with 201, got {} with {:?}",
        answered.status,
        answered.text()
    );
    let (id, domain) = (answered.element("Id"), answered.element("DomainName"));
    for (member, value) in [("Id", &id), ("DomainName", &domain)] {
        assert!(
            !value.is_empty(),
            "case {case:?}: the minted distribution reports no {member}: {:?}",
            answered.text()
        );
    }
    Minted {
        id,
        domain,
    }
}

/// `cloudfront:CreateDistribution`.
async fn create_distribution(
    router: &MultiServiceRouter,
    case: &str,
    reference: &str,
    control: &str,
    root_object: Option<&str>,
) -> Minted {
    let answered = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        &[("content-type", "application/xml")],
        Bytes::from(distribution_config(reference, control, root_object)),
    )
    .await;
    minted(case, &answered)
}

/// `cloudfront:CreateDistributionWithTags` — the same configuration, inside the
/// `DistributionConfigWithTags` document that operation's payload is, with one tag on it.
async fn create_distribution_with_tags(
    router: &MultiServiceRouter,
    case: &str,
    reference: &str,
    control: &str,
    root_object: Option<&str>,
) -> Minted {
    let body = format!(
        "<DistributionConfigWithTags \
         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">{config}\
         <Tags><Items><Tag><Key>owner</Key><Value>every-mint</Value></Tag></Items></Tags>\
         </DistributionConfigWithTags>",
        config = distribution_config(reference, control, root_object),
    );
    let answered = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "POST",
        &format!("/{API_VERSION}/distribution?WithTags"),
        &[("content-type", "application/xml")],
        Bytes::from(body),
    )
    .await;
    minted(case, &answered)
}

/// `cloudfront:CopyDistribution` on `primary`: the body carries the two members the model does
/// not bind to the URI or to a header, and everything else comes from the primary's stored
/// configuration.
async fn copy_distribution(
    router: &MultiServiceRouter,
    case: &str,
    primary: &str,
    reference: &str,
) -> Minted {
    let body = format!(
        "<CopyDistributionRequest xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference><Enabled>true</Enabled>\
         </CopyDistributionRequest>"
    );
    let answered = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "POST",
        &format!("/{API_VERSION}/distribution/{primary}/copy"),
        &[("content-type", "application/xml")],
        Bytes::from(body),
    )
    .await;
    minted(case, &answered)
}

/// Mint one row's distribution through the operation it names, answering the record it left
/// behind.
async fn mint_row(
    router: &MultiServiceRouter,
    row: &Row,
    index: usize,
    control: &str,
) -> Minted {
    let case = row.mint.case();
    let reference = format!("every-mint-reference-{index}");
    match row.mint {
        Mint::Create => {
            create_distribution(router, case, &reference, control, row.root_object).await
        }
        Mint::CreateWithTags => {
            create_distribution_with_tags(router, case, &reference, control, row.root_object).await
        }
        Mint::Copy => {
            // A copy runs under a PRIMARY's stored configuration, so the row creates one first
            // — a distribution of its own, with an address of its own, which the copy must not
            // be handed.
            let primary = create_distribution(
                router,
                case,
                &format!("{reference}-primary"),
                control,
                row.root_object,
            )
            .await;
            let copy = copy_distribution(router, case, &primary.id, &reference).await;
            assert_ne!(
                copy.domain, primary.domain,
                "case {case:?}: expected the copy to publish an address of its own, got the \
                 primary's {:?}",
                primary.domain
            );
            copy
        }
    }
}

// ---------------------------------------------------------------------------
// The rule
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_mint_publishes_an_address_a_viewer_dials_for_its_private_s3_origin() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    // The setup plane: authentication off, so each call carries a credential scope (which is
    // what routes it and what names the Region) without a computed signature. Every mint goes
    // through it, so the listener each distribution's edge is served on hands the requests it
    // accepts back to this same emulator.
    let setup = emulator(&engine, false);

    let case = "the private origin every row fronts";
    create_bucket(&setup, case, BUCKET).await;
    for row in ROWS {
        put_object(&setup, case, BUCKET, row.key, row.body, &[]).await;
    }
    let control =
        create_origin_access_control(&setup, case, "every-mint-dialled-control", "always").await;
    // One document, granting the CloudFront service principal every object of the bucket: what
    // the rows are about is the address each mint published, so each distribution's origin fetch
    // is granted alike and what differs between rows is the call that minted it.
    put_bucket_policy(
        &setup,
        case,
        BUCKET,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{BUCKET}/*"),
            None,
        ),
    )
    .await;

    let mut published: Vec<(&Row, Minted)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let one = mint_row(&setup, row, index, &control).await;
        let case = row.mint.case();
        // The published value is an address a client on this machine reaches the edge at, or
        // there is nothing for a viewer to dial at all.
        assert!(
            is_published_edge_address(&one.domain),
            "case {case:?}: expected a published DomainName this emulator answers on (a host \
             carrying the port it answers on), got {:?}",
            one.domain
        );
        assert!(
            is_dialable(&one.domain),
            "case {case:?}: expected a host:port a client on this machine can dial, got {:?}",
            one.domain
        );
        // And it is the address this emulator really opened for THIS distribution, not a value
        // composed beside it.
        assert_eq!(
            edge_listener_authority(&engine, &one.id).as_deref(),
            Some(one.domain.as_str()),
            "case {case:?}: expected the published name to be the authority of the listener \
             opened for {}, got {:?}",
            one.id,
            edge_listener_authority(&engine, &one.id)
        );
        published.push((row, one));
    }

    // No two distributions publish the same address: the address belongs to the record.
    let mut addresses: BTreeSet<&str> = BTreeSet::new();
    for (row, one) in &published {
        assert!(
            addresses.insert(one.domain.as_str()),
            "case {:?}: the address {:?} was already published by another distribution",
            row.mint.case(),
            one.domain
        );
    }

    for (row, one) in &published {
        let case = row.mint.case();
        // A configuration that has not reached the edge locations serves no viewer: the wait is
        // on the CONDITION CloudFront reports, never on a span of the clock.
        awaited_deployment(&setup, case, &one.id).await;
        let read = call(
            &setup,
            "cloudfront",
            CLOUDFRONT_HOST,
            "GET",
            &format!("/{API_VERSION}/distribution/{}", one.id),
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(
            read.element("DomainName"),
            one.domain,
            "case {case:?}: expected the record to report the address its mint published \
             ({:?}), got {:?}",
            one.domain,
            read.element("DomainName")
        );
        assert_eq!(
            read.element("Status"),
            DEPLOYED,
            "case {case:?}: expected the distribution the viewer dials to read {DEPLOYED}, got \
             {:?}",
            read.text()
        );

        let served = dial(case, &one.domain, &one.domain, row.request_path).await;
        // Whatever the answer is, it is the edge's own: CloudFront identifies the request it
        // served, which is what says the dialled address is this distribution's data plane and
        // not some other listener that happened to accept the connection.
        assert!(
            !served.header("x-amz-cf-id").is_empty(),
            "case {case:?}: expected the edge's own X-Amz-Cf-Id on the answer, got {:?}",
            served.raw
        );
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected the published address {:?} to serve the origin's object, \
             got {} with {:?}",
            one.domain, served.status, served.raw
        );
        assert_eq!(
            served.body, row.body,
            "case {case:?}: expected the ORIGIN's own bytes for {:?}, got {:?}",
            row.key, served.body
        );
        assert_eq!(
            served.header("x-cache"),
            MISS,
            "case {case:?}: expected the answer to be the origin's, got X-Cache {:?}",
            served.header("x-cache")
        );
    }
}
