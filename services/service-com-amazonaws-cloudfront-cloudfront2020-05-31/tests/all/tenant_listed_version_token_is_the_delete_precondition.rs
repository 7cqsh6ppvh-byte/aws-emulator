// SPDX-License-Identifier: CC0-1.0

//! The version token a LISTING publishes for a distribution tenant, used as that tenant's
//! conditional DELETE precondition, end to end over HTTP.
//!
//! RULE: `DistributionTenantSummary$ETag` is "the current version of the distribution tenant"
//! — the one token that tenant's record holds — so the token a listing publishes is the token
//! the tenant's own `If-Match` is satisfied by, and the token it SUPERSEDED is not: a delete
//! gated on the listed version is served and removes the record, while one gated on a version
//! the tenant has moved past fails the precondition and removes nothing. A summary carrying
//! anything else makes list-then-delete impossible, which is the whole purpose the member is
//! documented for.
//!
//! What this suite adds to [`crate::tenant_listing_version_token`], which pins the same
//! provenance over the UPDATE leg, is the DELETE leg: the operation a caller reaches for after
//! a listing when it is removing the tenant rather than changing it, and the one that proves
//! the published token is the record's own by consuming it.
//!
//! The rows span what the rule generalises over — what last versioned the tenant before the
//! listing read it (the disabling update the documentation points a caller at before a delete,
//! a web ACL association after it, and a web ACL disassociation after it, the calls that mint a
//! tenant a fresh version) crossed with the customizations the tenant was created with, so each
//! summary is matched against its OWN tenant rather than against whichever token the account
//! minted last.
//!
//! The wire harness is [`crate::distribution_lifecycle`]'s, the listing
//! [`crate::distribution_tenants_list`]'s, the delete and the disabling update
//! [`crate::distribution_tenant_delete`]'s and the web ACL calls
//! [`crate::tenant_web_acl_association`]'s, so nothing here grows a second copy of any of them.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, is_version_token};
use crate::distribution_tenant_delete::{delete_tenant, get_tenant, set_enabled};
use crate::distribution_tenant_lifecycle::multi_tenant_distribution;
use crate::distribution_tenants_list::{list_body, list_tenants, summaries};
use crate::tenant_web_acl_association::{associate, create_tenant, disassociate, Start, STARTS};
use crate::waf_control_plane::shared_web_acl_arn;

// ---------------------------------------------------------------------------
// The tenants under test
// ---------------------------------------------------------------------------

/// WAF's own name for the ONE web ACL the row that associates one is put behind. A tenant may
/// be put only behind a web ACL WAF really holds, so the ARN is the one WAF minted for this
/// name rather than an identifier written here.
const WEB_ACL_NAME: &str = "tenant-listed-delete-precondition";

/// What last versioned a tenant before the listing publishes its version.
#[derive(Debug, Clone, Copy)]
enum LastVersionedBy {
    /// Nothing after the update that disabled it — the call the documentation points a caller
    /// at before a delete.
    TheDisablingUpdate,
    /// An `AssociateDistributionTenantWebACL`, which versions the tenant again.
    AWebAclAssociation,
    /// A `DisassociateDistributionTenantWebACL`, which versions it the same way.
    AWebAclDisassociation,
}

/// One tenant a case holds: the starting state its create put it in, and what last versioned
/// it.
struct Row {
    case: &'static str,
    /// The starting state the create puts the tenant in, from the shared table.
    start: Start,
    last: LastVersionedBy,
}

/// The rows every assertion below runs over: each way a tenant comes to carry the version a
/// listing has to publish, under a starting state of its own so the summaries read together
/// differ in their customizations as well.
fn rows() -> Vec<Row> {
    let cases: [(&'static str, LastVersionedBy); 3] = [
        ("the disabling update", LastVersionedBy::TheDisablingUpdate),
        ("a web ACL association", LastVersionedBy::AWebAclAssociation),
        (
            "a web ACL disassociation",
            LastVersionedBy::AWebAclDisassociation,
        ),
    ];
    cases
        .iter()
        .enumerate()
        .map(|(index, (case, last))| Row {
            case,
            start: STARTS[index % STARTS.len()],
            last: *last,
        })
        .collect()
}

/// One prepared tenant: its id, the version that is current for it, and the version it has
/// superseded.
struct Tenant {
    case: &'static str,
    id: String,
    current: String,
    superseded: String,
}

/// Create the tenant row `row` describes under `distribution_id`, disable it, apply whatever
/// else the row says last versioned it, and report the versions either side of that last
/// mutation.
async fn prepare(
    router: &MultiServiceRouter,
    distribution_id: &str,
    web_acl: &str,
    index: usize,
    row: &Row,
) -> Tenant {
    let case = row.case;
    let slug = format!("listed-delete-{index}");
    let (id, created) = create_tenant(router, distribution_id, &slug, case, row.start).await;
    assert!(
        is_version_token(&created),
        "case {case}: expected a minted version token in the create's ETag header, got \
         {created:?}"
    );

    // "To delete a distribution tenant, you must first disable the distribution tenant by
    // using the UpdateDistributionTenant API operation" — and that update versions it.
    let disabled = set_enabled(router, &id, false, &created).await;
    assert_eq!(
        disabled.status, 200,
        "case {case}: expected HTTP 200 disabling the tenant, got {} with {}",
        disabled.status, disabled.raw
    );
    let after_update = disabled.header("etag").to_string();

    let (current, superseded) = match row.last {
        LastVersionedBy::TheDisablingUpdate => (after_update, created),
        LastVersionedBy::AWebAclAssociation => {
            let answer = associate(router, &id, web_acl, Some(&after_update)).await;
            assert_eq!(
                answer.status, 200,
                "case {case}: expected HTTP 200 from AssociateDistributionTenantWebACL, got {} \
                 with {}",
                answer.status, answer.raw
            );
            (answer.header("etag").to_string(), after_update)
        }
        LastVersionedBy::AWebAclDisassociation => {
            let answer = disassociate(router, &id, Some(&after_update)).await;
            assert_eq!(
                answer.status, 200,
                "case {case}: expected HTTP 200 from DisassociateDistributionTenantWebACL, got \
                 {} with {}",
                answer.status, answer.raw
            );
            (answer.header("etag").to_string(), after_update)
        }
    };
    assert!(
        is_version_token(&current),
        "case {case}: expected a minted version token from the mutation, got {current:?}"
    );
    assert_ne!(
        current, superseded,
        "case {case}: expected the mutation to mint a version other than {superseded:?}"
    );
    Tenant {
        case,
        id,
        current,
        superseded,
    }
}

// ---------------------------------------------------------------------------
// Reading the listing
// ---------------------------------------------------------------------------

/// The `ETag` the unfiltered listing publishes for the tenant `id`, or `None` when it reports
/// no summary for it at all.
async fn listed_version(router: &MultiServiceRouter, id: &str, case: &str) -> Option<String> {
    let answer = list_tenants(router, &list_body(None, None, None)).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected HTTP 200 from ListDistributionTenants, got {} with {}",
        answer.status, answer.raw
    );
    summaries(&answer)
        .iter()
        .find(|summary| summary.text_at("Id") == Some(id))
        .map(|summary| summary.text_at("ETag").unwrap_or_default().to_string())
}

// ---------------------------------------------------------------------------
// The rule
// ---------------------------------------------------------------------------

/// The version a listing publishes for a tenant is that tenant's delete precondition: the
/// token it superseded fails the precondition and removes nothing, and the published token is
/// accepted and takes the record with it.
#[tokio::test]
async fn the_version_a_listing_publishes_is_the_tenants_delete_precondition() {
    let router = emulator();
    let distribution_id =
        multi_tenant_distribution(&router, "ref-listed-delete-precondition").await;
    let web_acl = shared_web_acl_arn(&router, WEB_ACL_NAME).await;

    let rows = rows();
    let mut tenants: Vec<Tenant> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        tenants.push(prepare(&router, &distribution_id, &web_acl, index, row).await);
    }

    for tenant in &tenants {
        let case = tenant.case;
        let listed = listed_version(&router, &tenant.id, case)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: the listing reports no summary for {}",
                    tenant.id
                )
            });
        assert_eq!(
            listed, tenant.current,
            "case {case}: expected the summary of {} to publish the tenant's current version \
             {:?}, got {listed:?}",
            tenant.id, tenant.current
        );
        let read = get_tenant(&router, &tenant.id).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected HTTP 200 from GetDistributionTenant, got {} with {}",
            read.status, read.raw
        );
        assert_eq!(
            read.header("etag"),
            listed.as_str(),
            "case {case}: the summary and the read disagree about the tenant's version: \
             {listed:?} against {:?}",
            read.header("etag")
        );

        // The version the last mutation superseded is no longer the tenant's, so a delete
        // gated on it fails the precondition and leaves both the record and the published
        // version exactly as they were.
        let refused = delete_tenant(&router, &tenant.id, Some(&tenant.superseded)).await;
        assert_eq!(
            refused.status, 412,
            "case {case}: expected HTTP 412 for the superseded version {:?}, got {} with {}",
            tenant.superseded, refused.status, refused.raw
        );
        assert_eq!(
            refused.error_code(),
            "PreconditionFailed",
            "case {case}: expected PreconditionFailed, got {}",
            refused.raw
        );
        assert_eq!(
            get_tenant(&router, &tenant.id).await.status,
            200,
            "case {case}: expected the refused delete to leave the tenant readable"
        );
        assert_eq!(
            listed_version(&router, &tenant.id, case).await.as_deref(),
            Some(listed.as_str()),
            "case {case}: expected the refused delete to leave the published version alone"
        );

        // The token the listing published IS the tenant's precondition: the delete is served,
        // and the record goes with it.
        let deleted = delete_tenant(&router, &tenant.id, Some(&listed)).await;
        assert_eq!(
            deleted.status, 204,
            "case {case}: expected HTTP 204 from the delete gated on the listed version \
             {listed:?}, got {} with {}",
            deleted.status, deleted.raw
        );
        let gone = get_tenant(&router, &tenant.id).await;
        assert_eq!(
            gone.status, 404,
            "case {case}: expected the deleted tenant to be gone, got {} with {}",
            gone.status, gone.raw
        );
        assert_eq!(
            gone.error_code(),
            "EntityNotFound",
            "case {case}: expected EntityNotFound, got {}",
            gone.raw
        );
        let after = listed_version(&router, &tenant.id, case).await;
        assert!(
            after.is_none(),
            "case {case}: expected the listing to report no summary for the deleted tenant, got \
             {after:?}"
        );
    }
}
