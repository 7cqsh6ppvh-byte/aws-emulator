// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the facts `ListResourceTypes` publishes about a shareable
//! resource type.
//!
//! The rule the rows below pin: **the catalog publishes one entry per resource type RAM
//! shares, and every field of that entry is the published fact of THAT type, read off the
//! catalog row** — the display name spelled `<service-code>:<resource-code>` as the owning
//! service publishes it, the service-code half as the service its resources belong to, the
//! `resourceRegionScope` published for resources of the type, and the
//! `restrictToServiceLinkedShares` flag — so none of them is computed from the entry's
//! name or from the form a resource of the type spells its ARN in. The same string is then
//! the one the paths that take a resource type accept.
//!
//! The rows vary along what the rule generalises over:
//!
//! * WHICH scope a type carries, against the shape of its resources' ARNs: types whose
//!   resources name no Region in their own ARN and are published REGIONAL all the same,
//!   beside types whose resources do name one;
//! * WHICH service publishes the type: nine service codes, one of them hyphenated;
//! * HOW the owning service spells the resource code: a singular code, a plural one and a
//!   second version of an earlier type;
//! * HOW the entries are reached: unfiltered, under each `resourceRegionScope` filter, and
//!   over several page sizes;
//! * WHAT the published string is then used for: a customer managed permission created for
//!   the type, and a share that carries a resource of it;
//! * and the converse: a type RAM shares through a resource share while publishing no
//!   entry for it, which a share admits and this read does not report.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_ram_amazonresourcesharing::state::{
    RESOURCE_REGION_SCOPE_FILTER_ALL, RESOURCE_REGION_SCOPE_GLOBAL, RESOURCE_REGION_SCOPE_REGIONAL,
    RESOURCE_TYPES,
};
use smithy_server_runtime::MultiServiceRouter;

// Every suite in this crate calls the service the one way: through `tests/all/harness.rs`.
use super::harness::*;

/// One row: a resource type the catalog publishes, and the scope published for its
/// resources.
struct PublishedType {
    case: &'static str,
    resource_type: &'static str,
    region_scope: &'static str,
}

/// The published entries the rows drive the rule on. Each row's scope is the one AWS
/// publishes for that type, which for an IP Address Manager pool and an IP Address Manager
/// resource discovery is REGIONAL even though a resource of either names no Region in its
/// own ARN.
const PUBLISHED_TYPES: &[PublishedType] = &[
    PublishedType {
        case: "an address-manager pool, whose resources' ARNs name no Region",
        resource_type: "ec2:IpamPool",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "an address-manager resource discovery, whose resources' ARNs name no Region",
        resource_type: "ec2:IpamResourceDiscovery",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a Regional type of a service that names its resources inside one Region",
        resource_type: "ssm:Document",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a Regional type of another service",
        resource_type: "fsx:Volume",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a Regional type whose service code carries a hyphen",
        resource_type: "s3-outposts:Outpost",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a Regional type whose resource code is a long compound",
        resource_type: "route53resolver:ResolverQueryLogConfig",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a type published as a second version of an earlier one",
        resource_type: "events:EventBusv2",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a type whose resource code is shorter than the resource it names",
        resource_type: "s3:AccessGrants",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a type whose own ARN carries a plural resource code",
        resource_type: "servicecatalog:Applications",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a second type whose own ARN carries a plural resource code",
        resource_type: "servicecatalog:AttributeGroups",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a type of a service whose code ends in a digit",
        resource_type: "resource-explorer-2:View",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
    PublishedType {
        case: "a type published for a private certificate authority",
        resource_type: "acm-pca:CertificateAuthority",
        region_scope: RESOURCE_REGION_SCOPE_REGIONAL,
    },
];

async fn list_resource_types(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listresourcetypes", Some(body)).await
}

async fn create_permission(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/createpermission", Some(body)).await
}

/// Every entry a read reports, page by page, so one walk serves whatever page size and
/// scope filter a case asks for.
async fn walk_catalog(
    router: &MultiServiceRouter,
    case: &str,
    max_results: Option<usize>,
    scope: Option<&str>,
) -> Vec<Value> {
    let mut collected = Vec::new();
    let mut next_token: Option<String> = None;
    // One page per entry at worst, plus the last page that carries no token: a walk that
    // asks for more pages than that is not converging.
    let page_budget = RESOURCE_TYPES.len() + 2;
    for _ in 0..page_budget {
        let mut request = json!({});
        if let Some(size) = max_results {
            request["maxResults"] = json!(size);
        }
        if let Some(scope) = scope {
            request["resourceRegionScope"] = json!(scope);
        }
        if let Some(token) = &next_token {
            request["nextToken"] = json!(token);
        }
        let (status, body) = list_resource_types(router, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: listing the catalog expected 200, got {status} with {body:?}"
        );
        let page = body
            .get("resourceTypes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: response carried no resourceTypes, got {body:?}")
            });
        collected.extend(page);
        next_token = body
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if next_token.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: the catalog still reported a nextToken after {page_budget} pages");
}

/// Every reported entry, keyed by the resource type it describes.
async fn catalog_by_type(
    router: &MultiServiceRouter,
    case: &str,
    scope: Option<&str>,
) -> BTreeMap<String, Value> {
    walk_catalog(router, case, None, scope)
        .await
        .iter()
        .map(|entry| (text(case, entry, "resourceType"), entry.clone()))
        .collect()
}

/// A string member of a reported entry.
fn text(case: &str, entry: &Value, member: &str) -> String {
    entry
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {entry:?}"))
        .to_string()
}

#[tokio::test]
async fn a_published_entry_reports_the_scope_and_flag_published_for_that_type() {
    let router = emulator();
    let reported = catalog_by_type(&router, "the whole catalog", None).await;

    for row in PUBLISHED_TYPES {
        let case = row.case;
        let entry = reported.get(row.resource_type).unwrap_or_else(|| {
            panic!(
                "case {case:?}: the read must publish {:?}, got {} entries",
                row.resource_type,
                reported.len()
            )
        });
        assert_eq!(
            text(case, entry, "resourceRegionScope"),
            row.region_scope,
            "case {case:?}: expected the scope published for {:?}, got {entry:?}",
            row.resource_type
        );
        let (service, _) = row
            .resource_type
            .split_once(':')
            .unwrap_or_else(|| panic!("case {case:?}: each row names <service>:<resource>"));
        assert_eq!(
            text(case, entry, "serviceName"),
            service,
            "case {case:?}: expected the service the resources belong to, got {entry:?}"
        );
        assert_eq!(
            entry
                .get("restrictToServiceLinkedShares")
                .and_then(Value::as_bool),
            Some(false),
            "case {case:?}: expected the published service-linked-share restriction of \
             {:?}, got {entry:?}",
            row.resource_type
        );
    }
}

#[tokio::test]
async fn every_entry_of_the_catalog_carries_a_published_scope_and_flag() {
    let router = emulator();
    let case = "the whole catalog";
    let reported = walk_catalog(&router, case, None, None).await;
    assert_eq!(
        reported.len(),
        RESOURCE_TYPES.len(),
        "case {case:?}: expected one entry per type this service shares, got {}",
        reported.len()
    );

    let mut scopes: BTreeSet<String> = BTreeSet::new();
    for entry in &reported {
        let name = text(case, entry, "resourceType");
        let scope = text(&name, entry, "resourceRegionScope");
        assert!(
            [RESOURCE_REGION_SCOPE_GLOBAL, RESOURCE_REGION_SCOPE_REGIONAL].contains(&scope.as_str()),
            "case {name:?}: expected one of the two published scopes, got {scope:?}"
        );
        // The entry's own row, so the two members below are compared against the catalog
        // the read projects rather than against a value repeated in this file: a
        // projection that wrote a scope or a flag of its own instead of reading the row
        // fails here for every row whose column says otherwise.
        let row = RESOURCE_TYPES
            .iter()
            .find(|row| row.resource_type == name)
            .unwrap_or_else(|| panic!("case {name:?}: the read published a type the catalog does not carry"));
        assert_eq!(
            scope, row.region_scope,
            "case {name:?}: expected the scope that catalog row carries, got {entry:?}"
        );
        assert_eq!(
            entry
                .get("restrictToServiceLinkedShares")
                .and_then(Value::as_bool),
            Some(row.restrict_to_service_linked_shares),
            "case {name:?}: expected the service-linked-share restriction that catalog row \
             carries, got {entry:?}"
        );
        scopes.insert(scope);
    }

    // Every published type carries the scope the catalog publishes for it, and the
    // published catalog carries one scope for all of them: a read that reported a type
    // under the other scope would be reporting a scope no entry carries.
    assert_eq!(
        scopes,
        [RESOURCE_REGION_SCOPE_REGIONAL.to_string()]
            .into_iter()
            .collect::<BTreeSet<String>>(),
        "case {case:?}: expected the scope the catalog publishes its types under, got \
         {scopes:?}"
    );
}

#[tokio::test]
async fn a_scope_filter_keeps_the_types_published_under_that_scope() {
    let router = emulator();

    for scope in [RESOURCE_REGION_SCOPE_REGIONAL, RESOURCE_REGION_SCOPE_GLOBAL] {
        let filtered = catalog_by_type(&router, scope, Some(scope)).await;
        for entry in filtered.values() {
            let name = text(scope, entry, "resourceType");
            assert_eq!(
                text(&name, entry, "resourceRegionScope"),
                scope,
                "case {scope:?}: a filtered page carries only entries of that scope, got \
                 {entry:?}"
            );
        }
        for row in PUBLISHED_TYPES {
            let kept = filtered.contains_key(row.resource_type);
            assert_eq!(
                kept,
                row.region_scope == scope,
                "case {:?}/{scope}: a type published {} is {} by the {scope} filter, which \
                 reported {} entries",
                row.case,
                row.region_scope,
                if row.region_scope == scope {
                    "kept"
                } else {
                    "dropped"
                },
                filtered.len()
            );
        }
    }

    // The filter the model defaults to keeps every scope, so the two filtered reads
    // together are the whole catalog however it is paged.
    let all = catalog_by_type(&router, RESOURCE_REGION_SCOPE_FILTER_ALL, None).await;
    let mut partitioned: BTreeSet<String> = BTreeSet::new();
    for (size, scope) in [
        (1, RESOURCE_REGION_SCOPE_REGIONAL),
        (3, RESOURCE_REGION_SCOPE_GLOBAL),
        (7, RESOURCE_REGION_SCOPE_REGIONAL),
        (500, RESOURCE_REGION_SCOPE_GLOBAL),
    ] {
        let case = format!("{scope} in pages of {size}");
        for entry in walk_catalog(&router, &case, Some(size), Some(scope)).await {
            let name = text(&case, &entry, "resourceType");
            assert_eq!(
                all.get(&name),
                Some(&entry),
                "case {case:?}: expected the entry the unfiltered read publishes for {name:?}"
            );
            partitioned.insert(name);
        }
    }
    assert_eq!(
        partitioned,
        all.keys().cloned().collect::<BTreeSet<String>>(),
        "case \"both scopes\": the two filtered reads together are the whole catalog"
    );
}

#[tokio::test]
async fn a_customer_managed_permission_is_created_for_a_type_the_read_publishes() {
    let router = emulator();
    let published = catalog_by_type(&router, "the whole catalog", None).await;

    // A client reads a type string out of this catalog and hands it to the paths that
    // take a resource type; the rows are the published spellings, which no second
    // spelling of the same family can stand in for.
    for (index, resource_type) in [
        "events:EventBusv2",
        "s3:AccessGrants",
        "servicecatalog:Applications",
        "servicecatalog:AttributeGroups",
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            published.contains_key(resource_type),
            "case {resource_type:?}: the read must publish the type, got {} entries",
            published.len()
        );
        let (service, _) = resource_type
            .split_once(':')
            .expect("each row names <service>:<resource>");
        let (status, created) = create_permission(
            &router,
            &json!({
                "name": format!("PublishedType{index}"),
                "resourceType": resource_type,
                "policyTemplate": format!(r#"{{"Effect":"ALLOW","Action":["{service}:Get*"]}}"#),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {resource_type:?}: a permission for a published type expected 200, got \
             {status} with {created:?}"
        );
        let permission = created
            .get("permission")
            .cloned()
            .unwrap_or_else(|| panic!("case {resource_type:?}: create reported no permission"));
        assert_eq!(
            text(resource_type, &permission, "resourceType"),
            resource_type,
            "case {resource_type:?}: the permission records the type it was created for, got \
             {permission:?}"
        );
    }
}

#[tokio::test]
async fn a_share_carries_a_resource_of_a_type_the_read_publishes() {
    let router = emulator();
    let published = catalog_by_type(&router, "the whole catalog", None).await;

    // One row per published type whose resources spell the published resource code in
    // their own ARN, including the address-manager pool whose ARN names no Region.
    for (index, (resource_type, resource_arn)) in [
        (
            "ec2:IpamPool",
            format!("arn:aws:ec2::{ACCOUNT}:ipam-pool/ipam-pool-0a1b2c3d4e5f6a7b8"),
        ),
        (
            "s3:AccessGrants",
            format!("arn:aws:s3:{REGION}:{ACCOUNT}:access-grants/default"),
        ),
        (
            "servicecatalog:Applications",
            format!("arn:aws:servicecatalog:{REGION}:{ACCOUNT}:/applications/app-0a1b2c3d"),
        ),
        (
            "servicecatalog:AttributeGroups",
            format!("arn:aws:servicecatalog:{REGION}:{ACCOUNT}:/attribute-groups/ag-0a1b2c3d"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            published.contains_key(resource_type),
            "case {resource_type:?}: the read must publish the type, got {} entries",
            published.len()
        );
        let (status, created) = create(
            &router,
            &json!({
                "name": format!("published-type-share-{index}"),
                "resourceArns": [resource_arn.clone()],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {resource_type:?}: sharing {resource_arn:?} expected 200, got {status} with \
             {created:?}"
        );
        let share_arn = arn_of(resource_type, &create_ok_share(&created, resource_type));
        let (status, found) = get_associations(
            &router,
            &json!({"associationType": "RESOURCE", "resourceShareArns": [share_arn]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {resource_type:?}: reading the associations expected 200, got {status} with \
             {found:?}"
        );
        let entities: Vec<String> = associations_of(resource_type, &found)
            .iter()
            .map(|association| text(resource_type, association, "associatedEntity"))
            .collect();
        assert_eq!(
            entities,
            vec![resource_arn],
            "case {resource_type:?}: expected the resource the share named, got {found:?}"
        );
    }
}

/// The `resourceShare` a create reported.
fn create_ok_share(created: &Value, case: &str) -> Value {
    created
        .get("resourceShare")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: create reported no resourceShare, got {created:?}"))
}

#[tokio::test]
async fn a_type_ram_shares_without_publishing_it_is_admitted_but_stays_unpublished() {
    let router = emulator();
    let published = catalog_by_type(&router, "the whole catalog", None).await;

    // A resource another service shares THROUGH a resource share while RAM's published
    // list does not carry its type: the share admits it, the read does not publish it,
    // and no customer managed permission can be created for it, because
    // `CreatePermission$resourceType` must be a display name this read reports.
    for (case, resource_type, resource_arn) in [(
        "a custom billing view",
        "billing:BillingView",
        format!("arn:aws:billing::{ACCOUNT}:billingview/custom-1"),
    )] {
        assert!(
            !published.contains_key(resource_type),
            "case {case:?}: the read publishes only what RAM publishes, and {resource_type:?} \
             is not one of its {} entries",
            published.len()
        );

        let (status, created) = create(
            &router,
            &json!({
                "name": "unpublished-type-share",
                "resourceArns": [resource_arn.clone()],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: sharing {resource_arn:?} expected 200, got {status} with {created:?}"
        );
        let share_arn = arn_of(case, &create_ok_share(&created, case));
        let (status, found) = get_associations(
            &router,
            &json!({"associationType": "RESOURCE", "resourceShareArns": [share_arn]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: reading the associations expected 200, got {status} with {found:?}"
        );
        let entities: Vec<String> = associations_of(case, &found)
            .iter()
            .map(|association| text(case, association, "associatedEntity"))
            .collect();
        assert_eq!(
            entities,
            vec![resource_arn],
            "case {case:?}: expected the resource the share named, got {found:?}"
        );

        let (service, _) = resource_type
            .split_once(':')
            .expect("each row names <service>:<resource>");
        let (status, refused) = create_permission(
            &router,
            &json!({
                "name": "UnpublishedType",
                "resourceType": resource_type,
                "policyTemplate": format!(r#"{{"Effect":"ALLOW","Action":["{service}:Get*"]}}"#),
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a permission for a type the read does not publish expected 400, got \
             {status} with {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "InvalidParameterException",
            "case {case:?}: expected the parameter refusal, got {refused:?}"
        );
    }
}
