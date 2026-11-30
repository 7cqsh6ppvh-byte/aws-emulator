// SPDX-License-Identifier: CC0-1.0

//! The profile and profile-entry lifecycle, end to end over the wire: list the catalog,
//! create a profile, add an entry, read both back, delete both.
//!
//! The rule every case asserts: each of these operations answers from the ONE persisted
//! record, so anything a create stored is what a later read reports — the same id, ARN and
//! timestamps, an `entryCount` that is the number of entries actually stored, and derived
//! members read out of the seeded catalog and the owning profile — and anything never
//! stored, or since deleted, is a modelled 404.
//!
//! Each case drives its own emulator, so no case depends on another's writes.

use serde_json::{json, Value};

use crate::harness::{
    call, call_in, create_entry, create_profile, create_profile_in, duplicate_value, error_code,
    error_message, id_of, ACCOUNT, CACHE_EXTENSION, PARAMETERS_EXTENSION, REGION,
    SECRETS_EXTENSION,
};

/// A profile `Id` is what the model says it is: `^[a-z0-9]{10,63}$`.
fn assert_id_shape(case: &str, id: &str) {
    assert!(
        id.len() >= 10
            && id.len() <= 63
            && id
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit()),
        "case {case:?}: an id must match ^[a-z0-9]{{10,63}}$, got {id:?}"
    );
}

#[tokio::test]
async fn the_profile_lifecycle_is_served_from_the_persisted_profile() {
    let router = emulator_with_nothing_created();

    // 1. LIST EXTENSIONS — the catalog this service publishes, not an empty list.
    let (status, listed) = call(&router, "GET", "/extensions", None).await;
    assert_eq!(status, 200, "list extensions: unexpected answer {listed}");
    let catalog = listed["items"].as_array().cloned().unwrap_or_default();
    assert!(
        catalog
            .iter()
            .any(|item| item["id"] == json!(SECRETS_EXTENSION)),
        "list extensions: the catalog must publish {SECRETS_EXTENSION}, got {listed}"
    );

    // 2. CREATE PROFILE — a fresh id, an ARN that carries it, no entries yet.
    let (status, created) = call(
        &router,
        "POST",
        "/profiles",
        Some(&json!({
            "name": "demo-profile",
            "description": "bootstrap demo",
            "extensionDefaults": {
                "executionRole": "arn:aws:iam::000000000000:role/ext",
            },
            "tags": { "team": "platform" },
        })),
    )
    .await;
    assert_eq!(status, 201, "create profile: unexpected answer {created}");
    let profile_id = id_of(&created);
    assert_id_shape("create profile", &profile_id);
    assert_eq!(
        created["arn"],
        json!(format!(
            "arn:aws:cloudextensions:{REGION}:{ACCOUNT}:profiles/{profile_id}"
        )),
        "create profile: unexpected arn in {created}"
    );
    assert_eq!(
        created["name"],
        json!("demo-profile"),
        "create profile: got {created}"
    );
    assert_eq!(
        created["description"],
        json!("bootstrap demo"),
        "create profile: got {created}"
    );
    assert_eq!(
        created["extensionDefaults"]["executionRole"],
        json!("arn:aws:iam::000000000000:role/ext"),
        "create profile: got {created}"
    );
    assert_eq!(
        created["entryCount"],
        json!(0),
        "create profile: a new profile holds no entries, got {created}"
    );
    assert_eq!(
        created["createdAt"], created["updatedAt"],
        "create profile: updatedAt is equal to createdAt until the first update, got {created}"
    );

    // 3. CREATE PROFILE ENTRY — the profile addressed by NAME, every derived member read
    //    out of the catalog and the owning profile.
    let (status, entry) = create_entry(
        &router,
        "demo-profile",
        SECRETS_EXTENSION,
        json!({ "settings": { "cacheTtlSeconds": 60 } }),
    )
    .await;
    assert_eq!(status, 201, "create entry: unexpected answer {entry}");
    let entry_id = id_of(&entry);
    assert_id_shape("create entry", &entry_id);
    assert_eq!(
        entry["arn"],
        json!(format!(
            "arn:aws:cloudextensions:{REGION}:{ACCOUNT}:profiles/{profile_id}/entries/{entry_id}"
        )),
        "create entry: unexpected arn in {entry}"
    );
    assert_eq!(
        entry["profileId"],
        json!(profile_id),
        "create entry: got {entry}"
    );
    assert_eq!(
        entry["profileName"],
        json!("demo-profile"),
        "create entry: got {entry}"
    );
    assert_eq!(
        entry["extensionId"],
        json!(SECRETS_EXTENSION),
        "create entry: got {entry}"
    );
    assert_eq!(
        entry["extensionDisplayName"],
        json!("AWS Secrets Manager"),
        "create entry: the display name comes from the catalog, got {entry}"
    );
    assert_eq!(
        entry["name"],
        json!("secretsmanager"),
        "create entry: the name defaults to the name in the extension's id, got {entry}"
    );
    assert_eq!(
        entry["latestVersion"], entry["resolvedVersion"],
        "create entry: an entry with no version policy tracks the latest release, got {entry}"
    );
    assert_eq!(
        entry["effectiveSettings"]["cacheTtlSeconds"],
        json!(60),
        "create entry: the submitted setting is in force, got {entry}"
    );
    assert_eq!(
        entry["effectiveSettings"]["refreshOnStart"],
        json!(true),
        "create entry: a declared default is applied where nothing was submitted, got {entry}"
    );
    assert_eq!(
        entry["inherited"]["executionRole"],
        json!("arn:aws:iam::000000000000:role/ext"),
        "create entry: the profile's defaults are reported as inherited, got {entry}"
    );
    assert_eq!(
        entry["executionRole"],
        json!("arn:aws:iam::000000000000:role/ext"),
        "create entry: the profile's default role applies where the entry sets none, got {entry}"
    );
    assert_eq!(
        entry["createdAt"], entry["updatedAt"],
        "create entry: updatedAt is equal to createdAt until the first update, got {entry}"
    );

    // 4. GET PROFILE ENTRY — byte for byte the entry the create stored.
    let (status, read) = call(
        &router,
        "GET",
        &format!("/profiles/demo-profile/entries/{entry_id}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "get entry: unexpected answer {read}");
    assert_eq!(
        read, entry,
        "get entry: a read must report the stored entry the create reported"
    );

    // 5. GET PROFILE / LIST PROFILES — the entry is counted, nothing else changed.
    let (status, read) = call(&router, "GET", "/profiles/demo-profile", None).await;
    assert_eq!(status, 200, "get profile: unexpected answer {read}");
    assert_eq!(
        read["entryCount"],
        json!(1),
        "get profile: entryCount is the number of entries stored, got {read}"
    );
    assert_eq!(read["id"], json!(profile_id), "get profile: got {read}");
    assert_eq!(read["arn"], created["arn"], "get profile: got {read}");
    assert_eq!(
        read["createdAt"], created["createdAt"],
        "get profile: got {read}"
    );

    let (status, listed) = call(&router, "GET", "/profiles", None).await;
    assert_eq!(status, 200, "list profiles: unexpected answer {listed}");
    assert_eq!(
        listed["items"],
        json!([{
            "id": profile_id,
            "name": "demo-profile",
            "arn": created["arn"],
            "entryCount": 1,
            "createdAt": created["createdAt"],
            "updatedAt": created["updatedAt"],
        }]),
        "list profiles: a listing reports the same profile a read does, got {listed}"
    );

    // 6. A SECOND CREATE WITH THE SAME NAME — the name is taken, so the request conflicts
    //    with the profile holding it.
    let (status, refused) = call(
        &router,
        "POST",
        "/profiles",
        Some(&json!({ "name": "demo-profile" })),
    )
    .await;
    assert_eq!(status, 409, "duplicate name: unexpected answer {refused}");
    assert_eq!(
        error_code(&refused),
        "ConflictException",
        "duplicate name: got {refused}"
    );
    assert_eq!(
        duplicate_value(&refused),
        Some((
            "name".to_string(),
            "demo-profile".to_string(),
            profile_id.clone()
        )),
        "duplicate name: the conflict names the field, its value and the profile holding \
         it, got {refused}"
    );

    // 7. DELETE THE ENTRY — the count goes back down, and the entry stops resolving.
    let (status, deleted) = call(
        &router,
        "DELETE",
        &format!("/profiles/demo-profile/entries/{entry_id}"),
        None,
    )
    .await;
    assert_eq!(status, 204, "delete entry: unexpected answer {deleted}");
    let (_, read) = call(&router, "GET", "/profiles/demo-profile", None).await;
    assert_eq!(
        read["entryCount"],
        json!(0),
        "get profile after the entry was deleted: got {read}"
    );
    let (status, missing) = call(
        &router,
        "GET",
        &format!("/profiles/demo-profile/entries/{entry_id}"),
        None,
    )
    .await;
    assert_eq!(status, 404, "get a deleted entry: got {missing}");

    // 8. DELETE THE PROFILE — it stops resolving for every reader.
    let (status, deleted) = call(&router, "DELETE", "/profiles/demo-profile", None).await;
    assert_eq!(status, 204, "delete profile: unexpected answer {deleted}");
    let (status, missing) = call(&router, "GET", "/profiles/demo-profile", None).await;
    assert_eq!(status, 404, "get a deleted profile: got {missing}");
    assert_eq!(
        error_code(&missing),
        "ResourceNotFoundException",
        "get a deleted profile: got {missing}"
    );
    assert_eq!(
        missing["resourceType"],
        json!("Profile"),
        "get a deleted profile: the refusal names the resource type, got {missing}"
    );
    assert_eq!(
        missing["identifier"],
        json!("demo-profile"),
        "get a deleted profile: the refusal names the identifier the lookup used, got \
         {missing}"
    );
    let (_, listed) = call(&router, "GET", "/profiles", None).await;
    assert_eq!(
        listed["items"],
        json!([]),
        "list profiles after the profile was deleted: got {listed}"
    );
}

/// One identifier form a profile-addressed operation may use.
struct IdentifierCase {
    case: &'static str,
    /// Whether the label is the profile's id (`false` spells its name).
    by_id: bool,
}

/// An `Identifier` label's pattern is the union of the `Id` and `Name` patterns, so every
/// profile-addressed operation resolves either form — and an entry label does too.
#[tokio::test]
async fn a_profile_and_an_entry_resolve_by_id_and_by_name() {
    for IdentifierCase { case, by_id } in [
        IdentifierCase {
            case: "addressed by id",
            by_id: true,
        },
        IdentifierCase {
            case: "addressed by name",
            by_id: false,
        },
    ] {
        let router = emulator_with_nothing_created();
        let created = create_profile(&router, "resolve-me").await;
        let profile_id = id_of(&created);
        let profile_label = match by_id {
            true => profile_id.clone(),
            false => "resolve-me".to_string(),
        };

        let (status, entry) = create_entry(
            &router,
            &profile_label,
            CACHE_EXTENSION,
            json!({ "name": "cache-entry" }),
        )
        .await;
        assert_eq!(status, 201, "case {case:?}: create entry got {entry}");
        let entry_id = id_of(&entry);
        let entry_label = match by_id {
            true => entry_id.clone(),
            false => "cache-entry".to_string(),
        };

        let (status, read) = call(
            &router,
            "GET",
            &format!("/profiles/{profile_label}"),
            None,
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: get profile got {read}");
        assert_eq!(
            read["id"],
            json!(profile_id),
            "case {case:?}: get profile got {read}"
        );

        let (status, read) = call(
            &router,
            "GET",
            &format!("/profiles/{profile_label}/entries/{entry_label}"),
            None,
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: get entry got {read}");
        assert_eq!(
            read["id"],
            json!(entry_id),
            "case {case:?}: get entry got {read}"
        );

        let (status, deleted) = call(
            &router,
            "DELETE",
            &format!("/profiles/{profile_label}/entries/{entry_label}"),
            None,
        )
        .await;
        assert_eq!(status, 204, "case {case:?}: delete entry got {deleted}");

        let (status, deleted) = call(
            &router,
            "DELETE",
            &format!("/profiles/{profile_label}"),
            None,
        )
        .await;
        assert_eq!(status, 204, "case {case:?}: delete profile got {deleted}");
    }
}

/// One request that addresses something the store does not hold.
struct MissingCase {
    case: &'static str,
    method: &'static str,
    uri: &'static str,
    body: Option<Value>,
    resource_type: &'static str,
    identifier: &'static str,
}

/// Every operation that addresses a profile or an entry refuses an identifier the store
/// resolves to nothing with the modelled 404, naming the resource type and the identifier
/// the lookup used — never an empty success.
#[tokio::test]
async fn an_identifier_the_store_does_not_hold_is_the_modelled_not_found() {
    let router = emulator_with_nothing_created();
    // One profile exists, so the entry rows below fail on the ENTRY and not on its profile.
    let created = create_profile(&router, "holder").await;
    let profile_id = id_of(&created);

    for MissingCase {
        case,
        method,
        uri,
        body,
        resource_type,
        identifier,
    } in [
        MissingCase {
            case: "get an unknown profile",
            method: "GET",
            uri: "/profiles/nosuchprofile",
            body: None,
            resource_type: "Profile",
            identifier: "nosuchprofile",
        },
        MissingCase {
            case: "delete an unknown profile",
            method: "DELETE",
            uri: "/profiles/nosuchprofile",
            body: None,
            resource_type: "Profile",
            identifier: "nosuchprofile",
        },
        MissingCase {
            case: "add an entry to an unknown profile",
            method: "POST",
            uri: "/profiles/nosuchprofile/entries",
            body: Some(json!({ "extensionIdentifier": SECRETS_EXTENSION })),
            resource_type: "Profile",
            identifier: "nosuchprofile",
        },
        MissingCase {
            case: "get an unknown entry of a known profile",
            method: "GET",
            uri: "/profiles/holder/entries/nosuchentry",
            body: None,
            resource_type: "ProfileEntry",
            identifier: "nosuchentry",
        },
        MissingCase {
            case: "delete an unknown entry of a known profile",
            method: "DELETE",
            uri: "/profiles/holder/entries/nosuchentry",
            body: None,
            resource_type: "ProfileEntry",
            identifier: "nosuchentry",
        },
        MissingCase {
            case: "bind an extension the catalog does not publish",
            method: "POST",
            uri: "/profiles/holder/entries",
            body: Some(json!({ "extensionIdentifier": "nobody:nosuchextension" })),
            resource_type: "Extension",
            identifier: "nobody:nosuchextension",
        },
    ] {
        let (status, refused) = call(&router, method, uri, body.as_ref()).await;
        assert_eq!(status, 404, "case {case:?}: expected 404, got {refused}");
        assert_eq!(
            error_code(&refused),
            "ResourceNotFoundException",
            "case {case:?}: got {refused}"
        );
        assert_eq!(
            refused["resourceType"],
            json!(resource_type),
            "case {case:?}: got {refused}"
        );
        assert_eq!(
            refused["identifier"],
            json!(identifier),
            "case {case:?}: got {refused}"
        );
        assert!(
            !error_message(&refused).is_empty(),
            "case {case:?}: the refusal carries the shape's summary, got {refused}"
        );
    }

    // Nothing above stored anything: the one profile still holds no entries.
    let (_, read) = call(&router, "GET", &format!("/profiles/{profile_id}"), None).await;
    assert_eq!(
        read["entryCount"],
        json!(0),
        "a refused create stores nothing, got {read}"
    );
}

/// A profile lives in the region it was created in — the region its ARN names — so a
/// profile of one region is not reachable through another, and the two regions' name
/// spaces are their own.
#[tokio::test]
async fn a_profile_is_reachable_only_through_its_own_region() {
    let router = emulator_with_nothing_created();
    let east = create_profile_in(&router, "us-east-1", "shared-name").await;
    let west = create_profile_in(&router, "eu-west-1", "shared-name").await;
    assert_ne!(
        east["id"], west["id"],
        "two regions' profiles are two profiles, got {east} and {west}"
    );
    assert_eq!(
        east["arn"],
        json!(format!(
            "arn:aws:cloudextensions:us-east-1:{ACCOUNT}:profiles/{}",
            id_of(&east)
        )),
        "the ARN names the region the profile was created in, got {east}"
    );

    let (status, refused) = call_in(
        &router,
        "eu-west-1",
        "GET",
        &format!("/profiles/{}", id_of(&east)),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "a profile of another region resolves to nothing, got {refused}"
    );

    for (region, expected) in [("us-east-1", &east), ("eu-west-1", &west)] {
        let (_, listed) = call_in(&router, region, "GET", "/profiles", None).await;
        assert_eq!(
            listed["items"]
                .as_array()
                .map(|items| items.len())
                .unwrap_or_default(),
            1,
            "{region}: a listing reports that region's profiles only, got {listed}"
        );
        assert_eq!(
            listed["items"][0]["id"], expected["id"],
            "{region}: got {listed}"
        );
    }
}

/// A repeated `clientToken` makes ONE profile and ONE entry: "a unique, case-sensitive
/// identifier that you provide to ensure the request is processed at most once."
#[tokio::test]
async fn a_repeated_client_token_creates_one_resource() {
    let router = emulator_with_nothing_created();
    let request = json!({ "name": "idempotent", "clientToken": "token-1" });
    let (status, first) = call(&router, "POST", "/profiles", Some(&request)).await;
    assert_eq!(status, 201, "first create: got {first}");
    let (status, again) = call(&router, "POST", "/profiles", Some(&request)).await;
    assert_eq!(status, 201, "repeated create: got {again}");
    assert_eq!(
        first, again,
        "a repeated token answers the profile it already created"
    );

    let entry_request = json!({
        "extensionIdentifier": PARAMETERS_EXTENSION,
        "clientToken": "token-2",
    });
    let (status, first) = call(
        &router,
        "POST",
        "/profiles/idempotent/entries",
        Some(&entry_request),
    )
    .await;
    assert_eq!(status, 201, "first entry create: got {first}");
    let (status, again) = call(
        &router,
        "POST",
        "/profiles/idempotent/entries",
        Some(&entry_request),
    )
    .await;
    assert_eq!(status, 201, "repeated entry create: got {again}");
    assert_eq!(
        first, again,
        "a repeated token answers the entry it already created"
    );

    let (_, read) = call(&router, "GET", "/profiles/idempotent", None).await;
    assert_eq!(
        read["entryCount"],
        json!(1),
        "two calls under one token store one entry, got {read}"
    );
    let (_, listed) = call(&router, "GET", "/profiles", None).await;
    assert_eq!(
        listed["items"]
            .as_array()
            .map(|items| items.len())
            .unwrap_or_default(),
        1,
        "two calls under one token store one profile, got {listed}"
    );
}

/// A profile holds at most one entry per extension, and at most one entry per name.
#[tokio::test]
async fn an_entry_conflicts_on_its_name_and_on_its_extension() {
    let router = emulator_with_nothing_created();
    create_profile(&router, "conflicts").await;
    let (status, first) = create_entry(&router, "conflicts", SECRETS_EXTENSION, json!({})).await;
    assert_eq!(status, 201, "first entry: got {first}");
    let first_id = id_of(&first);

    // The same extension again: one entry per extension.
    let (status, refused) = create_entry(
        &router,
        "conflicts",
        SECRETS_EXTENSION,
        json!({ "name": "another-name" }),
    )
    .await;
    assert_eq!(status, 409, "a second entry per extension: got {refused}");
    assert_eq!(
        duplicate_value(&refused),
        Some((
            "extensionIdentifier".to_string(),
            SECRETS_EXTENSION.to_string(),
            first_id.clone()
        )),
        "a second entry per extension: got {refused}"
    );

    // Another extension under the name the first entry holds: unique within the profile.
    let (status, refused) = create_entry(
        &router,
        "conflicts",
        CACHE_EXTENSION,
        json!({ "name": "secretsmanager" }),
    )
    .await;
    assert_eq!(status, 409, "a second entry per name: got {refused}");
    assert_eq!(
        duplicate_value(&refused),
        Some((
            "name".to_string(),
            "secretsmanager".to_string(),
            first_id.clone()
        )),
        "a second entry per name: got {refused}"
    );

    // Neither refusal stored anything, and deleting the entry frees both.
    let (_, read) = call(&router, "GET", "/profiles/conflicts", None).await;
    assert_eq!(read["entryCount"], json!(1), "got {read}");
    let (status, _) = call(
        &router,
        "DELETE",
        &format!("/profiles/conflicts/entries/{first_id}"),
        None,
    )
    .await;
    assert_eq!(status, 204, "delete the first entry");
    let (status, replaced) = create_entry(
        &router,
        "conflicts",
        SECRETS_EXTENSION,
        json!({ "name": "secretsmanager" }),
    )
    .await;
    assert_eq!(
        status, 201,
        "a deleted entry frees its name and its extension, got {replaced}"
    );
    assert_ne!(
        id_of(&replaced),
        first_id,
        "the replacement is its own entry, got {replaced}"
    );
}

/// Deleting a profile takes the entries it owns with it: an entry exists only as part of
/// the profile that owns it, so its ARN names nothing afterwards and a profile created
/// under the same name later holds no entries.
#[tokio::test]
async fn deleting_a_profile_removes_the_entries_it_owns() {
    let router = emulator_with_nothing_created();
    create_profile(&router, "owner").await;
    let (status, entry) = create_entry(&router, "owner", SECRETS_EXTENSION, json!({})).await;
    assert_eq!(status, 201, "create entry: got {entry}");
    let entry_id = id_of(&entry);

    let (status, _) = call(&router, "DELETE", "/profiles/owner", None).await;
    assert_eq!(status, 204, "delete the profile");

    let (status, missing) = call(
        &router,
        "GET",
        &format!("/profiles/owner/entries/{entry_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "an entry of a deleted profile resolves to nothing, got {missing}"
    );

    let recreated = create_profile(&router, "owner").await;
    assert_eq!(
        recreated["entryCount"],
        json!(0),
        "a profile created under a freed name holds no entries, got {recreated}"
    );
    assert_ne!(
        recreated["id"], entry["profileId"],
        "the new profile is its own profile, got {recreated}"
    );
}

/// One emulator with an empty profile store. Named for what each case assumes.
fn emulator_with_nothing_created() -> smithy_server_runtime::MultiServiceRouter {
    crate::harness::emulator()
}

/// The account holds a bounded number of profiles, so the create past that ceiling is
/// refused with the modelled quota error and stores nothing — which is also what keeps the
/// store finite however many creates a caller makes.
#[tokio::test]
async fn a_create_past_the_profile_quota_is_refused() {
    let router = emulator_with_nothing_created();
    let quota = service_com_amazonaws_cloudextensions_controlplane::state::MAX_PROFILES;
    for index in 0..quota {
        let (status, body) = call(
            &router,
            "POST",
            "/profiles",
            Some(&json!({ "name": format!("quota-{index:04}") })),
        )
        .await;
        assert_eq!(status, 201, "profile {index}: got {body}");
    }

    let (status, refused) = call(
        &router,
        "POST",
        "/profiles",
        Some(&json!({ "name": "one-too-many" })),
    )
    .await;
    assert_eq!(
        status, 402,
        "the create past the quota: expected 402, got {status} {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ServiceQuotaExceededException",
        "the create past the quota: got {refused}"
    );
    assert_eq!(
        refused["resourceType"],
        json!("Account"),
        "the create past the quota: the refusal names the resource the quota is measured \
         over, got {refused}"
    );
    assert_eq!(
        refused["resourceId"],
        json!(ACCOUNT),
        "the create past the quota: got {refused}"
    );
    assert_eq!(
        refused["serviceCode"],
        json!("cloudextensions"),
        "the create past the quota: got {refused}"
    );

    // The refused create stored nothing, and freeing one slot admits one more profile.
    let (status, missing) = call(&router, "GET", "/profiles/one-too-many", None).await;
    assert_eq!(status, 404, "the refused name names no profile, got {missing}");
    let (status, _) = call(&router, "DELETE", "/profiles/quota-0000", None).await;
    assert_eq!(status, 204, "delete one profile");
    let (status, admitted) = call(
        &router,
        "POST",
        "/profiles",
        Some(&json!({ "name": "one-too-many" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "a freed slot admits one more profile, got {admitted}"
    );
}
