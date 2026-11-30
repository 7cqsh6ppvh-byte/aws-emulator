// SPDX-License-Identifier: CC0-1.0

//! `ListTypes` narrowed to the registry's Amazon-managed Hooks: `Filters$Category`
//! `AWS_MANAGED`, over the awsQuery wire.
//!
//! The rule every case here holds the service to: **`AWS_MANAGED` is the `AWS_TYPES`
//! category narrowed to one KIND — "Hooks managed by Amazon", so a record is in it exactly
//! when it is a `HOOK` and it comes from Amazon (public, and carrying no publisher id, since
//! "extensions provided by Amazon Web Services are not assigned a publisher ID") — and a
//! request pairing it with an incompatible `Type` or `Visibility` narrows the listing to
//! nothing rather than being refused, the way the model's own `AWS_TYPES`-under-`PRIVATE`
//! example does.**
//!
//! The table seeds one record per way a record can fail or satisfy that rule: two Hooks
//! Amazon provides, a RESOURCE Amazon provides (the same origin, another kind), a public Hook
//! a PUBLISHER published (the same kind, another origin), a private Hook this account
//! registered, and this account's activation of a public Hook. The published catalogue every
//! account's registry holds is in the listing too, which is what the catalogue rows check:
//! the Hooks Amazon PUBLISHES for accounts to activate belong to their publisher, so they are
//! `THIRD_PARTY` records rather than Amazon-managed ones — the same division the Hook-results
//! category draws ("`CUSTOM`: results from all other Hooks, including Amazon Web Services
//! published Hooks that you activate").
//!
//! The registry's WRITERS (`RegisterType`, `ActivateType`) are scaffold stubs with their own
//! issues, so the records are seeded straight into the store, the same device
//! `extension_registry.rs` uses. Every READ goes through the real request path (form-encoded
//! body in, XML envelope out), so what is asserted is what a client sees.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_cloudformation_cloudformation::state::registry::{
    registry_type, visibility, StoredExtension, StoredTypeVersion, PUBLIC_EXTENSION_CATALOG,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{call, member, router_with_engine, store, xml_blocks, xml_text, REGION};

/// The two Hooks Amazon provides in this account and Region's registry: public records no
/// publisher published, which is what "available for use from Amazon" states.
const MANAGED_HOOK: &str = "AWS::Sample::ManagedHook";
const OTHER_MANAGED_HOOK: &str = "AWS::Sample::OtherManagedHook";
/// A RESOURCE of the same origin: in `AWS_TYPES`, and outside `AWS_MANAGED`, which is the
/// KIND half of the rule.
const AMAZON_RESOURCE: &str = "AWS::Sample::Resource";
/// A public Hook a PUBLISHER published: the same kind, another origin.
const PUBLISHED_HOOK: &str = "Publisher::Sample::Hook";
/// A Hook this account REGISTERED, which is a private record.
const PRIVATE_HOOK: &str = "My::Sample::Hook";
/// This account's ACTIVATION of a public Hook, reported in the private scope.
const ACTIVATED_HOOK: &str = "MyAlias::Sample::Hook";

/// The publisher id the published records carry, in the modelled `PublisherId` form
/// (`@pattern("^[0-9a-zA-Z]{12,40}$")`).
const PUBLISHER_ID: &str = "abcdef123456";

/// One registration instant per record, so no two records share one.
fn registered_at(offset_secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset_secs)
}

/// A record with one LIVE version, which is what a listing reports a record at.
fn with_version(mut extension: StoredExtension, offset_secs: u64) -> StoredExtension {
    let version = StoredTypeVersion::new(&extension.arn, "00000001", registered_at(offset_secs));
    extension.default_version_id = Some("00000001".to_string());
    extension.versions = vec![version];
    extension
}

/// A public record of `type_kind` that no publisher published: an extension "available for
/// use from Amazon".
fn from_amazon(type_kind: &str, type_name: &str, offset_secs: u64) -> StoredExtension {
    let mut extension = StoredExtension::new(REGION, type_kind, type_name);
    extension.visibility = visibility::PUBLIC.to_string();
    // "For public extensions, both those provided by Amazon Web Services and published by
    // third parties, CloudFormation returns null" for `DefaultVersionId`.
    let mut extension = with_version(extension, offset_secs);
    extension.default_version_id = None;
    extension
}

/// A public record a PUBLISHER published, which is what carrying a publisher id states.
fn published_by_a_publisher(type_kind: &str, type_name: &str, offset_secs: u64) -> StoredExtension {
    let mut extension = from_amazon(type_kind, type_name, offset_secs);
    extension.publisher_id = Some(PUBLISHER_ID.to_string());
    extension.latest_public_version = Some("1.0.0".to_string());
    extension.is_activated = Some(false);
    extension
}

/// This account's activation of a public Hook: a record of the publisher's extension held
/// under an alias, which `OriginalTypeName` is what marks.
fn activation(type_name: &str, original_type_name: &str, offset_secs: u64) -> StoredExtension {
    let mut extension = published_by_a_publisher(registry_type::HOOK, type_name, offset_secs);
    extension.original_type_name = Some(original_type_name.to_string());
    extension.is_activated = Some(true);
    extension
}

/// The seeded registry: one record per way a record can relate to the rule.
fn seeded_registry() -> Vec<StoredExtension> {
    vec![
        from_amazon(registry_type::HOOK, MANAGED_HOOK, 60),
        from_amazon(registry_type::HOOK, OTHER_MANAGED_HOOK, 120),
        from_amazon(registry_type::RESOURCE, AMAZON_RESOURCE, 180),
        published_by_a_publisher(registry_type::HOOK, PUBLISHED_HOOK, 240),
        with_version(
            StoredExtension::new(REGION, registry_type::HOOK, PRIVATE_HOOK),
            300,
        ),
        activation(ACTIVATED_HOOK, "Publisher::Sample::Hook", 360),
    ]
}

fn router_with_seeded_registry() -> MultiServiceRouter {
    let (router, engine) = router_with_engine();
    store(&engine).lock().extensions = seeded_registry();
    router
}

async fn list_types(router: &MultiServiceRouter, members: &[(&str, &str)]) -> (u16, String) {
    let members: Vec<(String, String)> = members
        .iter()
        .map(|(key, value)| member(key, value))
        .collect();
    call(router, "ListTypes", &members).await
}

/// The `TypeName` of every summary a response carries, in the order it carries them.
fn listed_names(body: &str) -> Vec<String> {
    xml_blocks(body, "member")
        .iter()
        .filter_map(|summary| xml_text(summary, "TypeName"))
        .collect()
}

/// The Hooks Amazon PUBLISHES to the public registry for accounts to activate, read from the
/// catalogue itself rather than named here, so this suite cannot disagree with it.
fn published_hook_names() -> Vec<String> {
    PUBLIC_EXTENSION_CATALOG
        .iter()
        .filter(|published| published.type_kind == registry_type::HOOK)
        .map(|published| published.type_name.to_string())
        .collect()
}

/// One row: the request, and exactly the names it must report.
type Row = (&'static str, Vec<(&'static str, &'static str)>, Vec<&'static str>);

#[tokio::test]
async fn the_aws_managed_category_reports_the_hooks_that_come_from_amazon() {
    let router = router_with_seeded_registry();

    let rows: Vec<Row> = vec![
        (
            // The pair the member's documentation names: "use with Type set to HOOK and
            // Visibility set to PUBLIC".
            "AWS_MANAGED with Type=HOOK under PUBLIC",
            vec![
                ("Visibility", visibility::PUBLIC),
                ("Type", registry_type::HOOK),
                ("Filters.Category", "AWS_MANAGED"),
            ],
            vec![MANAGED_HOOK, OTHER_MANAGED_HOOK],
        ),
        (
            // The category already narrows to one kind, so naming `Type` changes nothing.
            "AWS_MANAGED under PUBLIC, naming no Type",
            vec![
                ("Visibility", visibility::PUBLIC),
                ("Filters.Category", "AWS_MANAGED"),
            ],
            vec![MANAGED_HOOK, OTHER_MANAGED_HOOK],
        ),
        (
            // An incompatible pair narrows the listing to nothing: a RESOURCE is in no
            // category of Hooks.
            "AWS_MANAGED with Type=RESOURCE under PUBLIC",
            vec![
                ("Visibility", visibility::PUBLIC),
                ("Type", registry_type::RESOURCE),
                ("Filters.Category", "AWS_MANAGED"),
            ],
            vec![],
        ),
        (
            "AWS_MANAGED with Type=MODULE under PUBLIC",
            vec![
                ("Visibility", visibility::PUBLIC),
                ("Type", registry_type::MODULE),
                ("Filters.Category", "AWS_MANAGED"),
            ],
            vec![],
        ),
        (
            // `Visibility` "defaults to PRIVATE", which is the account's own scope: no
            // record that comes from Amazon is in it.
            "AWS_MANAGED under the default visibility",
            vec![("Filters.Category", "AWS_MANAGED")],
            vec![],
        ),
        (
            "AWS_MANAGED under PRIVATE, naming Type=HOOK",
            vec![
                ("Visibility", visibility::PRIVATE),
                ("Type", registry_type::HOOK),
                ("Filters.Category", "AWS_MANAGED"),
            ],
            vec![],
        ),
    ];

    for (case, members, expected) in rows {
        let (status, body) = list_types(&router, &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {body}"
        );
        let expected: Vec<String> = expected.iter().map(|name| name.to_string()).collect();
        assert_eq!(
            listed_names(&body),
            expected,
            "case {case:?}: expected {expected:?}, got {body}"
        );

        // The listing reports; it does not consume: the same request answers the same
        // records the second time.
        let (status, again) = list_types(&router, &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 on the repeat read, got {status} {again}"
        );
        assert_eq!(
            listed_names(&again),
            expected,
            "case {case:?}: the repeat read must report {expected:?}, got {again}"
        );
    }
}

#[tokio::test]
async fn the_hooks_a_publisher_published_are_outside_the_aws_managed_category() {
    let router = router_with_seeded_registry();

    let (status, managed) = list_types(
        &router,
        &[
            ("Visibility", visibility::PUBLIC),
            ("Filters.Category", "AWS_MANAGED"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"AWS_MANAGED\": expected 200, got {status} {managed}"
    );
    let managed_names = listed_names(&managed);

    // A Hook of the same KIND whose record carries a publisher id is not Amazon's, whoever
    // that publisher is — including the Hooks Amazon publishes for accounts to activate,
    // which the public catalogue holds.
    let mut outside: Vec<String> = vec![
        PUBLISHED_HOOK.to_string(),
        ACTIVATED_HOOK.to_string(),
        PRIVATE_HOOK.to_string(),
        AMAZON_RESOURCE.to_string(),
    ];
    outside.extend(published_hook_names());
    for name in &outside {
        assert!(
            !managed_names.contains(name),
            "case {name:?}: expected it outside AWS_MANAGED, got {managed_names:?}"
        );
    }

    // Each of those is reported by the category it IS in, so the records are listed — they
    // are narrowed out of AWS_MANAGED rather than missing from the registry.
    let (status, third_party) = list_types(
        &router,
        &[
            ("Visibility", visibility::PUBLIC),
            ("Filters.Category", "THIRD_PARTY"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"THIRD_PARTY\": expected 200, got {status} {third_party}"
    );
    let third_party_names = listed_names(&third_party);
    let mut expected_third_party = vec![PUBLISHED_HOOK.to_string()];
    expected_third_party.extend(published_hook_names());
    for name in &expected_third_party {
        assert!(
            third_party_names.contains(name),
            "case {name:?}: expected it under THIRD_PARTY, got {third_party_names:?}"
        );
    }
    for name in [MANAGED_HOOK, OTHER_MANAGED_HOOK] {
        assert!(
            !third_party_names.contains(&name.to_string()),
            "case {name:?}: a record from Amazon is in no third party's category, got \
             {third_party_names:?}"
        );
    }

    let (status, registered) = list_types(&router, &[("Filters.Category", "REGISTERED")]).await;
    assert_eq!(
        status, 200,
        "case \"REGISTERED\": expected 200, got {status} {registered}"
    );
    assert_eq!(
        listed_names(&registered),
        vec![PRIVATE_HOOK.to_string()],
        "case \"REGISTERED\": the account's own registration, got {registered}"
    );

    let (status, activated) = list_types(&router, &[("Filters.Category", "ACTIVATED")]).await;
    assert_eq!(
        status, 200,
        "case \"ACTIVATED\": expected 200, got {status} {activated}"
    );
    assert_eq!(
        listed_names(&activated),
        vec![ACTIVATED_HOOK.to_string()],
        "case \"ACTIVATED\": the account's own activation, got {activated}"
    );
}

/// The namespace this suite's own records are in, which the two cross-category reads narrow
/// by so each answers in one page: the registry of every account also holds a record for
/// every resource type Amazon Web Services publishes, and `AWS_TYPES` reports all of them.
const SEEDED_PREFIX: &str = "AWS::Sample::";

#[tokio::test]
async fn aws_managed_is_the_hooks_of_the_aws_types_category() {
    let router = router_with_seeded_registry();

    // One rule decides which records come from Amazon, so every AWS_MANAGED record is an
    // AWS_TYPES record, and the ones AWS_TYPES has beyond them are the other kinds.
    let (status, aws_types) = list_types(
        &router,
        &[
            ("Visibility", visibility::PUBLIC),
            ("Filters.Category", "AWS_TYPES"),
            ("Filters.TypeNamePrefix", SEEDED_PREFIX),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"AWS_TYPES\": expected 200, got {status} {aws_types}"
    );
    let from_amazon_names = listed_names(&aws_types);
    assert_eq!(
        from_amazon_names,
        vec![
            MANAGED_HOOK.to_string(),
            OTHER_MANAGED_HOOK.to_string(),
            AMAZON_RESOURCE.to_string(),
        ],
        "case \"AWS_TYPES\": every record that comes from Amazon, of either kind, got \
         {aws_types}"
    );

    let (status, managed) = list_types(
        &router,
        &[
            ("Visibility", visibility::PUBLIC),
            ("Filters.Category", "AWS_MANAGED"),
            ("Filters.TypeNamePrefix", SEEDED_PREFIX),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"AWS_MANAGED\": expected 200, got {status} {managed}"
    );
    let managed_names = listed_names(&managed);

    assert!(
        managed_names
            .iter()
            .all(|name| from_amazon_names.contains(name)),
        "case \"AWS_MANAGED within AWS_TYPES\": expected every one of {managed_names:?} under \
         AWS_TYPES, got {from_amazon_names:?}"
    );
    assert!(
        !managed_names.contains(&AMAZON_RESOURCE.to_string()),
        "case \"AWS_MANAGED\": only Hooks are in it, got {managed_names:?}"
    );

    // Pairing AWS_TYPES with the kind AWS_MANAGED narrows to reports the same records, which
    // is what makes the category the KIND half of one rule rather than a second rule.
    let (status, with_kind) = list_types(
        &router,
        &[
            ("Visibility", visibility::PUBLIC),
            ("Type", registry_type::HOOK),
            ("Filters.Category", "AWS_TYPES"),
            ("Filters.TypeNamePrefix", SEEDED_PREFIX),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"AWS_TYPES with Type=HOOK\": expected 200, got {status} {with_kind}"
    );
    assert_eq!(
        listed_names(&with_kind),
        managed_names,
        "case \"AWS_TYPES with Type=HOOK\": expected {managed_names:?}, got {with_kind}"
    );
}

#[tokio::test]
async fn a_category_outside_the_modelled_enum_is_refused() {
    let router = router_with_seeded_registry();

    // `Filters$Category` is a modelled enum, so a value outside it is refused at the
    // boundary rather than narrowing the listing to nothing.
    for value in ["AWS_MANAGED_HOOKS", "aws_managed", "MANAGED", ""] {
        let (status, body) = list_types(
            &router,
            &[
                ("Visibility", visibility::PUBLIC),
                ("Filters.Category", value),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {value:?}: expected 400, got {status} {body}"
        );
        assert_eq!(
            xml_text(&body, "Code").as_deref(),
            Some("ValidationError"),
            "case {value:?}: expected ValidationError, got {body}"
        );
    }
}
