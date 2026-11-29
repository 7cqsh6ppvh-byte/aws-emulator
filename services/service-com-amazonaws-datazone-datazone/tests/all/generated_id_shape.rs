// SPDX-License-Identifier: CC0-1.0

//! The SHAPE of every id this service mints, asserted over the whole family of
//! generated DataZone resource ids rather than one operation's.
//!
//! The rule: an id DataZone generates for a resource is EXACTLY 14 characters drawn from
//! `[a-z0-9]`, whatever the resource and however many ids one domain has already minted;
//! a domain id is that same 14-character body behind the `dzd` prefix and the `-`/`_`
//! separator its modelled pattern requires (smithy_query shape="DomainId" ->
//! `^dzd[-_][a-zA-Z0-9_-]{1,36}$`). The modelled patterns bound the family but pin no
//! length, so the width is recorded behaviour, and a client that recognises a DataZone id
//! by its shape rejects anything narrower.
//!
//! Every case drives the service over HTTP and reads the id off the response body, so an
//! id minted anywhere other than the one mint this service shares would still be caught.

use crate::harness::{accounts, Emulator};
use serde_json::{json, Value};

/// How many characters a generated DataZone resource id has. Recorded behaviour: every
/// replayed DataZone id carries a 14-character body.
const GENERATED_ID_LEN: usize = 14;

/// The characters a generated id is drawn from: the lowercase alphanumerics.
fn is_generated_body(id: &str) -> bool {
    id.len() == GENERATED_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
}

/// The body of a domain id — what follows the `dzd` prefix and the one-character
/// separator — or `None` when the id does not carry that prefix at all.
fn domain_id_body(id: &str) -> Option<&str> {
    let rest = id.strip_prefix("dzd")?;
    let separator = rest.chars().next()?;
    if separator != '-' && separator != '_' {
        return None;
    }
    Some(&rest[separator.len_utf8()..])
}

/// Which form an id takes: a plain generated body, or a domain id's prefixed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// `[a-z0-9]{14}` — a project, asset, glossary, listing, pool, … id.
    Body,
    /// `dzd[-_][a-z0-9]{14}` — a domain id.
    PrefixedDomain,
}

/// One minted id, with the call and member it came from so an assertion can name them.
#[derive(Debug)]
struct Minted {
    /// The operation and member the id was read off, e.g. `CreateProject.id`.
    source: String,
    id: String,
    form: Form,
}

impl Minted {
    fn new(source: &str, id: &str, form: Form) -> Self {
        Self {
            source: source.to_string(),
            id: id.to_string(),
            form,
        }
    }
}

/// Assert one minted id has the shape its form requires.
fn assert_shape(minted: &Minted) {
    let body = match minted.form {
        Form::Body => minted.id.as_str(),
        Form::PrefixedDomain => {
            let Some(body) = domain_id_body(&minted.id) else {
                panic!(
                    "case {:?}: expected an id matching dzd[-_][a-z0-9]{{{GENERATED_ID_LEN}}}, \
                     got {:?}",
                    minted.source, minted.id
                );
            };
            body
        }
    };
    assert!(
        is_generated_body(body),
        "case {:?}: expected a {GENERATED_ID_LEN}-character lowercase-alphanumeric body, got \
         {body:?} ({} characters) in {:?}",
        minted.source,
        body.chars().count(),
        minted.id
    );
}

/// The id a create answered, asserting the create itself succeeded first.
fn minted_from(label: &str, answer: &crate::harness::Answer, expect: u16, member: &str) -> String {
    assert_eq!(
        answer.status, expect,
        "case {label:?}: expected {expect}, got {} {:?}",
        answer.status, answer.body
    );
    let id = answer.s(member);
    assert_ne!(
        id, "<absent>",
        "case {label:?}: expected a {member} in the answer, got {:?}",
        answer.body
    );
    id
}

/// The schema the asset in the fixture declares, so a column filter can name its columns.
const SCHEMA_COLUMNS: [&str; 2] = ["order_id", "region"];

#[tokio::test]
async fn every_generated_resource_id_is_a_fourteen_character_lowercase_body() {
    let dz = Emulator::new();

    // Row 1 and 2: a domain id, and the root domain unit id minted beside it.
    let created_domain = dz.create_domain(json!({ "name": "id-shape-domain" })).await;
    let domain = minted_from("CreateDomain.id", &created_domain, 201, "id");
    let root_unit = minted_from(
        "CreateDomain.rootDomainUnitId",
        &created_domain,
        201,
        "rootDomainUnitId",
    );
    let mut minted = vec![
        Minted::new("CreateDomain.id", &domain, Form::PrefixedDomain),
        Minted::new(
            "CreateDomain.rootDomainUnitId",
            &root_unit,
            Form::Body,
        ),
    ];
    // Every later create needs the domain settled.
    dz.await_domain_status(&domain, "AVAILABLE").await;

    // Row 3: a project.
    let project = dz.project(&domain, "id shape owner").await;
    minted.push(Minted::new("CreateProject.id", &project, Form::Body));

    // Row 4: a domain unit under the root one.
    let unit = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/domain-units"),
            Some(json!({ "name": "id shape unit", "parentDomainUnitIdentifier": root_unit })),
        )
        .await;
    let unit = minted_from("CreateDomainUnit.id", &unit, 201, "id");
    minted.push(Minted::new("CreateDomainUnit.id", &unit, Form::Body));

    // Row 5: a glossary.
    let glossary = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/glossaries"),
            Some(json!({ "name": "id shape glossary", "owningProjectIdentifier": project })),
        )
        .await;
    let glossary = minted_from("CreateGlossary.id", &glossary, 201, "id");
    minted.push(Minted::new("CreateGlossary.id", &glossary, Form::Body));

    // Row 6: a term in that glossary.
    let term = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/glossary-terms"),
            Some(json!({ "glossaryIdentifier": glossary, "name": "id shape term" })),
        )
        .await;
    let term = minted_from("CreateGlossaryTerm.id", &term, 201, "id");
    minted.push(Minted::new("CreateGlossaryTerm.id", &term, Form::Body));

    // Row 7: an asset, carrying a schema so a filter can name its columns.
    let columns: Vec<Value> = SCHEMA_COLUMNS
        .iter()
        .map(|name| json!({ "columnName": name, "dataType": "string" }))
        .collect();
    let schema =
        serde_json::to_string(&json!({ "columns": columns })).expect("the form content serializes");
    let asset = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": "id shape asset",
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "owningProjectIdentifier": project,
                "formsInput": [{
                    "formName": "RelationalTableForm",
                    "typeIdentifier": "amazon.datazone.RelationalTableFormType",
                    "content": schema,
                }],
            })),
        )
        .await;
    let asset = minted_from("CreateAsset.id", &asset, 201, "id");
    minted.push(Minted::new("CreateAsset.id", &asset, Form::Body));

    // Row 8: a filter over that asset.
    let filter = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets/{asset}/filters"),
            Some(json!({
                "name": "id shape view",
                "configuration": {
                    "columnConfiguration": { "includedColumnNames": [SCHEMA_COLUMNS[0]] }
                },
            })),
        )
        .await;
    let filter = minted_from("CreateAssetFilter.id", &filter, 201, "id");
    minted.push(Minted::new("CreateAssetFilter.id", &filter, Form::Body));

    // Row 9: an account pool.
    let pool = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/account-pools"),
            Some(json!({
                "name": "id shape pool",
                "resolutionStrategy": "MANUAL",
                "accountSource": { "accounts": accounts(1) },
            })),
        )
        .await;
    let pool = minted_from("CreateAccountPool.id", &pool, 201, "id");
    minted.push(Minted::new("CreateAccountPool.id", &pool, Form::Body));

    // Row 10: the listing a publish records the asset under.
    let published = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/listings/change-set"),
            Some(json!({
                "entityIdentifier": asset,
                "entityType": "ASSET",
                "action": "PUBLISH",
            })),
        )
        .await;
    let listing = minted_from("CreateListingChangeSet.listingId", &published, 200, "listingId");
    minted.push(Minted::new(
        "CreateListingChangeSet.listingId",
        &listing,
        Form::Body,
    ));

    // Row 11: a subscription request against that listing.
    let request = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/subscription-requests"),
            Some(json!({
                "subscribedPrincipals": [{ "project": { "identifier": project } }],
                "subscribedListings": [{ "identifier": listing }],
                "requestReason": "the id shape of a subscription request",
            })),
        )
        .await;
    let request = minted_from("CreateSubscriptionRequest.id", &request, 200, "id");
    minted.push(Minted::new(
        "CreateSubscriptionRequest.id",
        &request,
        Form::Body,
    ));

    for row in &minted {
        assert_shape(row);
    }

    // No two resources share an id, which is what the mint's counter digits are for.
    let mut bodies: Vec<&str> = minted
        .iter()
        .map(|row| match row.form {
            Form::Body => row.id.as_str(),
            Form::PrefixedDomain => domain_id_body(&row.id).unwrap_or(&row.id),
        })
        .collect();
    let minted_count = bodies.len();
    bodies.sort_unstable();
    bodies.dedup();
    assert_eq!(
        bodies.len(),
        minted_count,
        "every generated id is distinct: {minted_count} ids collapsed to {} across {:?}",
        bodies.len(),
        minted
            .iter()
            .map(|row| (row.source.clone(), row.id.clone()))
            .collect::<Vec<_>>()
    );
}

/// The width must not follow the number of ids already minted: the counter's own digits
/// are fixed too, so the 1st, the 40th and the 100th id of a process are all the same
/// width. 40 crosses the point where a single base-36 counter digit overflows.
#[tokio::test]
async fn id_width_does_not_drift_as_more_ids_are_minted() {
    let dz = Emulator::new();
    let domain = dz.available_domain("id-width-domain").await;

    let mut ids: Vec<String> = Vec::new();
    for index in 0..100u32 {
        let label = format!("CreateProject.id #{index}");
        let created = dz
            .call(
                "POST",
                &format!("/v2/domains/{domain}/projects"),
                Some(json!({ "name": format!("width {index}") })),
            )
            .await;
        let id = minted_from(&label, &created, 201, "id");
        assert_shape(&Minted::new(&label, &id, Form::Body));
        ids.push(id);
    }

    let minted_count = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(
        ids.len(),
        minted_count,
        "case {minted_count} projects: every id is distinct, got {} distinct ones",
        ids.len()
    );
}

/// The domain prefix is minted the same way whatever the domain: a second domain's id has
/// the same prefixed form and a body of the same width, and the two bodies differ.
#[tokio::test]
async fn each_domain_id_carries_its_own_fourteen_character_body() {
    let dz = Emulator::new();
    let mut bodies: Vec<String> = Vec::new();
    // The rows differ in the name the create carried — the only input a domain id could
    // wrongly be derived from.
    for name in ["a", "two words", &"n".repeat(64)] {
        let label = format!("CreateDomain.id for {name:?}");
        let created = dz.create_domain(json!({ "name": name })).await;
        let id = minted_from(&label, &created, 201, "id");
        assert_shape(&Minted::new(&label, &id, Form::PrefixedDomain));
        let body = domain_id_body(&id)
            .unwrap_or_else(|| panic!("case {label:?}: {id:?} carries the dzd prefix"))
            .to_string();
        assert!(
            !bodies.contains(&body),
            "case {label:?}: every domain gets its own body, got {body:?} again after {bodies:?}"
        );
        bodies.push(body);
    }
}
