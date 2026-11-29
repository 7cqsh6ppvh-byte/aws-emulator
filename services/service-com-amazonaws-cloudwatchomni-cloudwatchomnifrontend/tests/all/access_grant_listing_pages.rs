// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for how `ListAccessGrants` cuts the account's grants into pages.
//!
//! Every call goes through a real operation handler holding the SAME shared engine the
//! router hands every service, so the grants a create persisted are what the listing
//! reports and what `GetAccessGrant` answers with.
//!
//! The suite asserts the RULES rather than one recorded exchange:
//!
//! * a request that supplies no `maxResults` is paged at the size the model documents as
//!   the default, with a `nextToken` exactly while grants remain beyond the page;
//! * a `nextToken` names a POSITION in creation order, so a walk resumed after the store
//!   changed between pages reports every grant created after that position exactly once,
//!   a grant created meanwhile included;
//! * each `AccessGrantSummary` is a projection of the record `GetAccessGrant` answers
//!   with, never a separate record;
//! * listing changes nothing: walking the pages twice answers the same grants, and every
//!   grant stays readable.
//!
//! Each assertion names its case and the actual value, so a failure identifies the row
//! of the table that broke.

use std::collections::BTreeSet;
use std::sync::Arc;

use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext, Service,
};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::create_access_grant::CreateAccessGrant;
use omni::ops::create_domain::CreateDomain;
use omni::ops::create_space::CreateSpace;
use omni::ops::delete_access_grant::DeleteAccessGrant;
use omni::ops::get_access_grant::GetAccessGrant;
use omni::ops::list_access_grants::ListAccessGrants;
use omni::ops::types::{
    AccessGrant, AccessGrantPrincipal, AccessGrantSummary, CreateAccessGrantInput,
    CreateDomainInput, CreateSpaceInput, DeleteAccessGrantInput, GetAccessGrantInput,
    ListAccessGrantsInput, ListAccessGrantsOutput,
};

/// The region the suite signs for; the handlers record the signed region on each
/// resource.
const REGION: &str = "us-west-2";

/// A role ARN satisfying `Arn`'s `^arn:.+$`, which `CreateSpace` requires.
const DATA_ACCESS_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/OmniData";

/// The page size a request supplying no `maxResults` is paged at. From the member's own
/// model doc —
/// `smithy_query(query="doc",shape="ListAccessGrantsInput",member="maxResults")`: "The
/// maximum number of access grants to return per page. Defaults to 100."
const DEFAULT_PAGE_SIZE: usize = 100;

/// The principal id every grant this suite creates is held by. It is also the filter that
/// selects exactly those grants: the grants the service provisions with a space are held
/// by principals of its own.
const CALLER_PRINCIPAL_ID: &str = "arn:aws:iam::000000000000:role/Reader";

/// How many pages a walk asks for before it declares the listing never ended. Every
/// collection below is far smaller than this, and the smallest page size any case asks
/// for is one, so a walk that runs this long has lost the end of the collection.
const MAX_PAGES: usize = 500;

/// A SigV4 `Authorization` header whose credential scope names this service's signing
/// name (the router's routing key) and the region the handlers record.
fn signed_request_parts() -> http::request::Parts {
    let (parts, ()) = http::Request::builder()
        .method("POST")
        .uri("/service/CloudWatchOmniFrontend/operation/Unused")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/cloudwatch/aws4_request, \
                 SignedHeaders=host, Signature=emulator"
            ),
        )
        .body(())
        .expect("a well-formed request")
        .into_parts();
    parts
}

/// One emulator: one shared engine, the service mounted on a router, and the request
/// metadata a handler reads.
struct Omni {
    engine: Arc<engine::InMemoryEngine>,
    service: omni::EmulatedService<engine::InMemoryEngine>,
    router: MultiServiceRouter,
    parts: http::request::Parts,
}

impl Omni {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        // The router's service and the operations constructed below all hold the SAME
        // engine, so both front doors read and write one store.
        router.register_service(omni::EmulatedService::new(Arc::clone(&engine)));
        Self {
            service: omni::EmulatedService::new(Arc::clone(&engine)),
            engine,
            router,
            parts: signed_request_parts(),
        }
    }

    fn ctx(&self) -> OperationContext<'_> {
        OperationContext::new(
            &self.parts,
            self.service.definition().identity(),
            EmbeddedEmulator::from_router(self.router.clone()),
        )
    }

    /// A domain with one space in it, which is what a grant needs — both through the
    /// handlers that own them. The domain create carries the `clientToken` it is admitted
    /// only with.
    async fn domain_and_space(&self, case: &str, name: &str) -> (String, String) {
        let domain_id = CreateDomain::new(Arc::clone(&self.engine))
            .handle(
                CreateDomainInput {
                    name: format!("omni-{name}"),
                    identity_providers: vec!["IAM".to_string()],
                    client_token: Some(format!("token-{name}")),
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateDomain failed: {error:?}"))
            .domain
            .domain_id;
        let space_id = CreateSpace::new(Arc::clone(&self.engine))
            .handle(
                CreateSpaceInput {
                    name: name.to_string(),
                    domain_id: domain_id.clone(),
                    data_access_role_arn: DATA_ACCESS_ROLE_ARN.to_string(),
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateSpace failed: {error:?}"))
            .space
            .space_id;
        (domain_id, space_id)
    }

    /// One grant of `parents` (its domain and its space) held by
    /// [`CALLER_PRINCIPAL_ID`], and the id the store minted for it.
    async fn create_grant(&self, case: &str, parents: (&str, &str), name: &str) -> String {
        self.create_grant_for(
            case,
            parents,
            name,
            "READ",
            principal("IAM_ROLE", CALLER_PRINCIPAL_ID),
        )
        .await
    }

    /// The same, with the permission and principal a row asks for.
    async fn create_grant_for(
        &self,
        case: &str,
        parents: (&str, &str),
        name: &str,
        permission: &str,
        principal: AccessGrantPrincipal,
    ) -> String {
        let (domain_id, space_id) = parents;
        CreateAccessGrant::new(Arc::clone(&self.engine))
            .handle(
                CreateAccessGrantInput {
                    domain_id: domain_id.to_string(),
                    space_id: space_id.to_string(),
                    name: name.to_string(),
                    principal,
                    permission: permission.to_string(),
                    scoped_actions: None,
                    tags: None,
                    client_token: None,
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: CreateAccessGrant for {name:?} failed: {error:?}")
            })
            .access_grant
            .grant_id
    }

    async fn delete_grant(&self, case: &str, grant_id: &str) {
        DeleteAccessGrant::new(Arc::clone(&self.engine))
            .handle(
                DeleteAccessGrantInput {
                    grant_id: grant_id.to_string(),
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: DeleteAccessGrant for {grant_id:?} failed: {error:?}")
            });
    }

    /// The full record the reader answers with, which every summary is a projection of.
    async fn get_grant(&self, case: &str, grant_id: &str) -> AccessGrant {
        GetAccessGrant::new(Arc::clone(&self.engine))
            .handle(
                GetAccessGrantInput {
                    grant_id: grant_id.to_string(),
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: GetAccessGrant for {grant_id:?} failed: {error:?}")
            })
            .access_grant
    }

    async fn list(&self, case: &str, request: &ListAccessGrantsInput) -> ListAccessGrantsOutput {
        ListAccessGrants::new(Arc::clone(&self.engine))
            .handle(request.clone(), &self.ctx())
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: ListAccessGrants failed: {error:?}"))
    }

    /// Every page of `request`, from the token it carries (none, to start at the first
    /// page) until the listing reports no more. Each page is required to respect the size
    /// the request asked for.
    async fn walk(&self, case: &str, request: &ListAccessGrantsInput) -> Vec<AccessGrantSummary> {
        let page_size = request
            .max_results
            .map_or(DEFAULT_PAGE_SIZE, |asked| asked as usize);
        let mut page_request = request.clone();
        let mut walked: Vec<AccessGrantSummary> = Vec::new();
        for _ in 0..MAX_PAGES {
            let page = self.list(case, &page_request).await;
            assert!(
                page.items.len() <= page_size,
                "case {case:?}: a page of at most {page_size} carried {} items",
                page.items.len()
            );
            walked.extend(page.items);
            match page.next_token {
                None => return walked,
                Some(token) => page_request.next_token = Some(token),
            }
        }
        panic!("case {case:?}: the listing still reported a nextToken after {MAX_PAGES} pages")
    }
}

/// A principal naming an id, which is what every principal type accepts.
fn principal(principal_type: &str, principal_id: &str) -> AccessGrantPrincipal {
    AccessGrantPrincipal {
        principal_type: principal_type.to_string(),
        principal_id: Some(principal_id.to_string()),
        principal_attributes: None,
    }
}

/// The grant ids a page reported, in the order it reported them.
fn ids(items: &[AccessGrantSummary]) -> Vec<String> {
    items.iter().map(|item| item.grant_id.clone()).collect()
}

/// The members `AccessGrantSummary` carries, as a comparable tuple. The structures are
/// compared through their rendering, which is what keeps them comparable without the
/// model's shapes deriving equality.
type SummaryFields = (
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
    String,
);

fn summary_fields(summary: &AccessGrantSummary) -> SummaryFields {
    (
        summary.grant_id.clone(),
        summary.grant_arn.clone(),
        summary.name.clone(),
        summary.domain_id.clone(),
        summary.space_id.clone(),
        summary.permission.clone(),
        summary.grant_type.clone(),
        format!("{:?}", summary.principal),
    )
}

/// The same members of the full record. `AccessGrantSummary`'s model doc reads "Summary
/// of an AccessGrant. Call GetAccessGrant for the full grant", so every member of the
/// summary is the record's member of the same name.
fn record_fields(grant: &AccessGrant) -> SummaryFields {
    (
        grant.grant_id.clone(),
        grant.grant_arn.clone(),
        grant.name.clone(),
        grant.domain_id.clone(),
        grant.space_id.clone(),
        grant.permission.clone(),
        grant.grant_type.clone(),
        format!("{:?}", grant.principal),
    )
}

#[tokio::test]
async fn a_request_with_no_max_results_is_paged_at_the_documented_default() {
    // The rows span what the rule generalises over — the size of the collection against
    // the default page size: one short of it, exactly it, and one past it.
    for total in [
        DEFAULT_PAGE_SIZE - 1,
        DEFAULT_PAGE_SIZE,
        DEFAULT_PAGE_SIZE + 1,
    ] {
        let case = format!("{total} grants in the account");
        let omni = Omni::new();
        let (domain_id, space_id) = omni.domain_and_space(&case, "grant-pages").await;
        let parents = (domain_id.as_str(), space_id.as_str());

        // Creating the space PROVISIONED the access control the service owns for it, so
        // the account already holds grants: the row creates the rest of its collection.
        let provisioned = ids(&omni.walk(&case, &ListAccessGrantsInput::default()).await);
        assert!(
            provisioned.len() < total,
            "case {case:?}: the row needs room for grants of its own past the {} the space \
             was provisioned with",
            provisioned.len()
        );
        let mut created: Vec<String> = Vec::new();
        for index in 0..(total - provisioned.len()) {
            created.push(
                omni.create_grant(&case, parents, &format!("pages-{index:03}"))
                    .await,
            );
        }

        let first = omni.list(&case, &ListAccessGrantsInput::default()).await;
        assert_eq!(
            first.items.len(),
            total.min(DEFAULT_PAGE_SIZE),
            "case {case:?}: the first default-sized page carried {} items",
            first.items.len()
        );
        assert_eq!(
            first.next_token.is_some(),
            total > DEFAULT_PAGE_SIZE,
            "case {case:?}: the first page's nextToken was {:?}",
            first.next_token
        );

        // Walking the default pages reports the whole collection, once each, in creation
        // order: the grants the space was provisioned with first, then the row's own.
        let walked = ids(&omni.walk(&case, &ListAccessGrantsInput::default()).await);
        assert_eq!(
            walked.len(),
            total,
            "case {case:?}: the walk reported {} grants",
            walked.len()
        );
        assert_eq!(
            walked.iter().collect::<BTreeSet<&String>>().len(),
            total,
            "case {case:?}: the walk repeated a grant: {walked:?}"
        );
        let expected: Vec<String> = provisioned.iter().chain(created.iter()).cloned().collect();
        assert_eq!(
            walked, expected,
            "case {case:?}: expected {expected:?}, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn a_page_token_resumes_in_creation_order_across_writes_between_pages() {
    let case = "resuming across writes";
    let omni = Omni::new();
    let (domain_id, space_id) = omni.domain_and_space(case, "grant-resume").await;
    let parents = (domain_id.as_str(), space_id.as_str());
    let mut created: Vec<String> = Vec::new();
    for index in 0..5 {
        created.push(
            omni.create_grant(case, parents, &format!("resume-{index}"))
                .await,
        );
    }

    // The principal filter selects exactly the grants this case created, so the rows it
    // controls are the whole collection it walks; `nextToken`'s own model doc asks the
    // resuming request to supply the same filters.
    let request = ListAccessGrantsInput {
        principal_id: Some(CALLER_PRINCIPAL_ID.to_string()),
        max_results: Some(2),
        ..Default::default()
    };
    let first = omni.list(case, &request).await;
    assert_eq!(
        ids(&first.items),
        created[..2].to_vec(),
        "case {case:?}: the first page reported {:?}",
        ids(&first.items)
    );
    let token = first
        .next_token
        .unwrap_or_else(|| panic!("case {case:?}: grants remained, so a nextToken was expected"));

    // The store moves between the pages: a grant the first page already reported is
    // deleted, and one more is created. A token names a POSITION in creation order, so
    // the resumed walk reports every grant created after that position — the new one
    // included — exactly once, and never one the first page already reported.
    omni.delete_grant(case, &created[0]).await;
    created.push(omni.create_grant(case, parents, "resume-5").await);

    let resumed = ids(&omni
        .walk(
            case,
            &ListAccessGrantsInput {
                next_token: Some(token),
                ..request.clone()
            },
        )
        .await);
    let expected = created[2..].to_vec();
    assert_eq!(
        resumed, expected,
        "case {case:?}: expected {expected:?}, got {resumed:?}"
    );

    // A fresh walk holds the survivors only: the deleted grant is gone from the listing.
    let survivors = ids(&omni.walk(case, &request).await);
    assert_eq!(
        survivors,
        created[1..].to_vec(),
        "case {case:?}: a fresh walk reported {survivors:?}"
    );
}

#[tokio::test]
async fn each_summary_projects_the_record_the_reader_answers_and_listing_changes_nothing() {
    let case = "summary projection";
    let omni = Omni::new();
    let (domain_id, space_id) = omni.domain_and_space(case, "grant-projection").await;
    let parents = (domain_id.as_str(), space_id.as_str());
    // The names of the grants this case created, which the walk has to report.
    let mut created: Vec<String> = Vec::new();
    // The rows differ along the members a summary carries: the permission and the
    // principal. The values are the model's own —
    // `smithy_query(query="shape",shape="AccessGrantPermission,AccessGrantPrincipalType")`.
    for (name, permission, principal_type, principal_id) in [
        (
            "projection-read",
            "READ",
            "IAM_ROLE",
            "arn:aws:iam::000000000000:role/Reader",
        ),
        (
            "projection-writer",
            "READ_WRITE_DELETE",
            "IAM_USER",
            "arn:aws:iam::000000000000:user/analyst",
        ),
        (
            "projection-admins",
            "SPACE_ADMIN",
            "IDC_GROUP",
            "group/observability",
        ),
    ] {
        created.push(name.to_string());
        omni.create_grant_for(
            case,
            parents,
            name,
            permission,
            principal(principal_type, principal_id),
        )
        .await;
    }

    // One grant per page, so every record is reported through a page of its own.
    let single_page_walk = ListAccessGrantsInput {
        max_results: Some(1),
        ..Default::default()
    };
    let walked = omni.walk(case, &single_page_walk).await;
    let reported_names: Vec<String> = walked
        .iter()
        .filter_map(|summary| summary.name.clone())
        .collect();
    for name in &created {
        assert!(
            reported_names.contains(name),
            "case {case:?}: the walk did not report {name:?}, only {reported_names:?}"
        );
    }
    for summary in &walked {
        let record = omni.get_grant(case, &summary.grant_id).await;
        assert_eq!(
            summary_fields(summary),
            record_fields(&record),
            "case {case:?}: the summary of {:?} differs from the record the reader answers with",
            summary.grant_id
        );
    }

    // A read: walking the pages again answers the same grants, and every grant the walk
    // reported is still readable afterwards.
    let again = omni.walk(case, &single_page_walk).await;
    assert_eq!(
        again.iter().map(summary_fields).collect::<Vec<_>>(),
        walked.iter().map(summary_fields).collect::<Vec<_>>(),
        "case {case:?}: walking the pages twice answered different grants"
    );
    for summary in &walked {
        let record = omni.get_grant(case, &summary.grant_id).await;
        assert_eq!(
            record.grant_id, summary.grant_id,
            "case {case:?}: the reader answered {:?} for {:?}",
            record.grant_id, summary.grant_id
        );
    }
}
