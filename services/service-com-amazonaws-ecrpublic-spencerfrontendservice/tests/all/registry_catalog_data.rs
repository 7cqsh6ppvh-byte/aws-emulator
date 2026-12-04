// SPDX-License-Identifier: CC0-1.0

//! The registry-level catalog data (`PutRegistryCatalogData` / `GetRegistryCatalogData`),
//! driven end to end over the wire through the same front door a client uses.
//!
//! The rule under test: a public registry carries exactly ONE `RegistryCatalogData`, whose
//! members are whatever the last accepted write stored (absent while no write has stored
//! one), reported verbatim by every later read and left untouched by a refused write. The
//! tables below span the class the rule generalises over — every script, width and length
//! the modelled `RegistryDisplayName` (`length 0..100`, per
//! `smithy_query(query="shape", shape="RegistryDisplayName")`) admits, both published
//! bounds and one past the upper bound, and which of the three members a write supplies —
//! rather than one recorded display name.

use serde_json::{json, Value};

use crate::harness::error_message;
use crate::repository_image_lifecycle::{call, ok, refused, service};
use crate::repository_logo_asset::{blob_member, fetch, gif, png, INVALID_DIMENSIONS, MIN_PIXELS};

/// The modelled upper bound on `RegistryDisplayName`
/// (`smithy_query(query="shape", shape="RegistryDisplayName")`: `length {min: 0, max: 100}`).
const MAX_DISPLAY_NAME_LEN: usize = 100;

/// The `displayName` a response reports: `None` when the member is absent, which is how a
/// registry with no display name must answer.
fn display_name(body: &Value, case: &str) -> Option<String> {
    let catalog = &body["registryCatalogData"];
    assert!(
        catalog.is_object(),
        "case {case:?}: expected a registryCatalogData object, got {body}"
    );
    match &catalog["displayName"] {
        Value::Null => None,
        Value::String(name) => Some(name.clone()),
        other => panic!("case {case:?}: expected displayName to be a string, got {other}"),
    }
}

/// Display names spanning what the modelled `RegistryDisplayName` admits: both published
/// length bounds, every script width, a combining sequence (which must not be normalised),
/// an astral-plane code point, and whitespace-bearing text.
fn display_name_cases() -> Vec<(&'static str, String)> {
    vec![
        ("the published lower bound: the empty name", String::new()),
        ("a single ascii character", "a".to_string()),
        (
            "ascii words with separators",
            "Emulator Public Registry (team-7)".to_string(),
        ),
        ("digits only", "1234567890".to_string()),
        (
            "latin-1 punctuation and accents",
            "Café ACME · Containers".to_string(),
        ),
        (
            "a decomposed combining sequence, which must survive unnormalised",
            "Cafe\u{301} Containers".to_string(),
        ),
        ("cjk text", "日本語のレジストリ".to_string()),
        ("right-to-left text", "مرحبا بالعالم".to_string()),
        (
            "astral-plane code points",
            "containers 🚀🐳 by 𝒜𝒞𝑀𝐸".to_string(),
        ),
        (
            "interior whitespace, including a newline and a tab",
            "line one\nline\ttwo".to_string(),
        ),
        (
            "json-significant characters",
            r#"{"quoted": "name"} \ /"#.to_string(),
        ),
        (
            "the published upper bound: 100 ascii characters",
            "n".repeat(MAX_DISPLAY_NAME_LEN),
        ),
        (
            "the published upper bound in multi-byte characters",
            "名".repeat(MAX_DISPLAY_NAME_LEN),
        ),
    ]
}

#[tokio::test]
async fn an_unset_registry_catalog_data_reports_no_display_name_and_reading_it_changes_nothing() {
    let router = service();
    let case = "a registry nothing has written to";

    // The output member is @required, so the object is always there; the registry simply
    // carries no display name until a write stores one.
    for read in 1..=3 {
        let body = ok(&router, "GetRegistryCatalogData", json!({}), case).await;
        assert_eq!(
            display_name(&body, case),
            None,
            "case {case:?}: read {read} must report no displayName, got {body}"
        );
    }

    // A read is a report: it must not have minted a record that a later write then
    // merges into. The first write still lands as the whole catalog.
    let written = ok(
        &router,
        "PutRegistryCatalogData",
        json!({"displayName": "after the reads"}),
        case,
    )
    .await;
    assert_eq!(
        display_name(&written, case).as_deref(),
        Some("after the reads"),
        "case {case:?}: the first write must report what it stored, got {written}"
    );
}

#[tokio::test]
async fn every_accepted_display_name_round_trips_verbatim_through_a_later_read() {
    let router = service();

    for (case, name) in display_name_cases() {
        let written = ok(
            &router,
            "PutRegistryCatalogData",
            json!({"displayName": name}),
            case,
        )
        .await;
        assert_eq!(
            display_name(&written, case).as_deref(),
            Some(name.as_str()),
            "case {case:?}: the write must report the name it stored, got {written}"
        );

        // Read back through the reporting operation — twice, because a read must not
        // change what the next caller sees.
        for read in 1..=2 {
            let got = ok(&router, "GetRegistryCatalogData", json!({}), case).await;
            assert_eq!(
                display_name(&got, case).as_deref(),
                Some(name.as_str()),
                "case {case:?}: read {read} must report the stored name, got {got}"
            );
        }
    }
}

#[tokio::test]
async fn a_display_name_of_every_admitted_length_round_trips_and_one_past_the_bound_is_refused() {
    let router = service();

    // The size dimension, swept exhaustively over the modelled range: every length the
    // 0..100 bound admits, in a repeating multi-script pattern so each length carries a
    // different byte count as well as a different code-point count.
    let alphabet: Vec<char> = "aZ9 _.-é名🚀".chars().collect();
    for length in 0..=MAX_DISPLAY_NAME_LEN {
        let name: String = (0..length).map(|i| alphabet[i % alphabet.len()]).collect();
        let case = format!("a display name of {length} code points");

        let written = ok(
            &router,
            "PutRegistryCatalogData",
            json!({"displayName": name}),
            &case,
        )
        .await;
        assert_eq!(
            display_name(&written, &case).as_deref(),
            Some(name.as_str()),
            "case {case:?}: the write must report the name it stored, got {written}"
        );

        let got = ok(&router, "GetRegistryCatalogData", json!({}), &case).await;
        assert_eq!(
            display_name(&got, &case).as_deref(),
            Some(name.as_str()),
            "case {case:?}: the read must report the stored name, got {got}"
        );
    }

    // One past the published bound: refused with the one client-input error this model
    // declares for the operation (`InvalidParameterException`, HTTP 400) — and the
    // registry keeps what the last ACCEPTED write stored.
    let at_the_bound: String = (0..MAX_DISPLAY_NAME_LEN)
        .map(|i| alphabet[i % alphabet.len()])
        .collect();
    for (case, name) in [
        (
            "one ascii character past the bound",
            "n".repeat(MAX_DISPLAY_NAME_LEN + 1),
        ),
        (
            "one multi-byte character past the bound",
            "名".repeat(MAX_DISPLAY_NAME_LEN + 1),
        ),
        (
            "far past the bound",
            "n".repeat(MAX_DISPLAY_NAME_LEN * 10),
        ),
    ] {
        refused(
            &router,
            "PutRegistryCatalogData",
            json!({"displayName": name}),
            "InvalidParameterException",
            case,
        )
        .await;

        let got = ok(&router, "GetRegistryCatalogData", json!({}), case).await;
        assert_eq!(
            display_name(&got, case).as_deref(),
            Some(at_the_bound.as_str()),
            "case {case:?}: a refused write must leave the stored name alone, got {got}"
        );
    }
}

#[tokio::test]
async fn the_registry_carries_one_catalog_whose_last_write_wins() {
    let router = service();

    // A sequence of writes over the same single catalog: after each one, the registry
    // reports that write's name and nothing else — there is no second record and no
    // accumulation.
    let sequence = [
        Some("first name"),
        Some("second name"),
        Some(""),
        Some("日本語"),
        // A write that names no displayName is still a PUT of the whole catalog, so it
        // leaves the registry with no display name.
        None,
        Some("named again"),
        None,
    ];

    for (step, expected) in sequence.iter().enumerate() {
        let case = format!("write {step} of the sequence");
        let body = match expected {
            Some(name) => json!({"displayName": name}),
            None => json!({}),
        };
        let written = ok(&router, "PutRegistryCatalogData", body, &case).await;
        assert_eq!(
            display_name(&written, &case).as_deref(),
            *expected,
            "case {case:?}: the write must report the catalog it stored, got {written}"
        );

        let got = ok(&router, "GetRegistryCatalogData", json!({}), &case).await;
        assert_eq!(
            display_name(&got, &case).as_deref(),
            *expected,
            "case {case:?}: the read must report only the last write, got {got}"
        );
    }
}

#[tokio::test]
async fn concurrent_writes_leave_exactly_one_of_them_stored() {
    let router = service();
    let case = "four concurrent writes to the one catalog";

    let candidates = [
        "concurrent name 0",
        "concurrent name 1",
        "concurrent name 2",
        "concurrent name 3",
    ];
    let router = &router;
    let write = |name: &'static str| async move {
        let body = ok(
            router,
            "PutRegistryCatalogData",
            json!({"displayName": name}),
            case,
        )
        .await;
        display_name(&body, case)
    };

    // Every write must be accepted, and each must report a name that was actually
    // submitted — no interleaving may merge two writes into one answer.
    let reported = tokio::join!(
        write(candidates[0]),
        write(candidates[1]),
        write(candidates[2]),
        write(candidates[3]),
    );
    for answer in [reported.0, reported.1, reported.2, reported.3] {
        let answer = answer
            .unwrap_or_else(|| panic!("case {case:?}: every concurrent write must store a name"));
        assert!(
            candidates.contains(&answer.as_str()),
            "case {case:?}: a write reported {answer:?}, which no caller submitted"
        );
    }

    // Last write wins: one of the submitted names is stored, and it stays stored.
    let first = ok(router, "GetRegistryCatalogData", json!({}), case).await;
    let settled = display_name(&first, case)
        .unwrap_or_else(|| panic!("case {case:?}: the catalog must carry a name, got {first}"));
    assert!(
        candidates.contains(&settled.as_str()),
        "case {case:?}: the stored name {settled:?} was never submitted"
    );
    let second = ok(router, "GetRegistryCatalogData", json!({}), case).await;
    assert_eq!(
        display_name(&second, case).as_deref(),
        Some(settled.as_str()),
        "case {case:?}: the settled name must be stable across reads, got {second}"
    );
}

#[tokio::test]
async fn an_unmodelled_member_on_a_write_is_ignored_and_the_catalog_is_unaffected() {
    let router = service();
    let case = "a write carrying a member the model does not declare";

    ok(
        &router,
        "PutRegistryCatalogData",
        json!({"displayName": "modelled name", "registryId": "000000000000"}),
        case,
    )
    .await;
    let got = ok(&router, "GetRegistryCatalogData", json!({}), case).await;
    assert_eq!(
        display_name(&got, case).as_deref(),
        Some("modelled name"),
        "case {case:?}: only the modelled displayName is stored, got {got}"
    );

    // `GetRegistryCatalogDataRequest` declares no members, so a read that carries one is
    // still the same report.
    let with_member = ok(
        &router,
        "GetRegistryCatalogData",
        json!({"registryId": "000000000000"}),
        case,
    )
    .await;
    assert_eq!(
        display_name(&with_member, case).as_deref(),
        Some("modelled name"),
        "case {case:?}: the read reports the stored name, got {with_member}"
    );
}

#[tokio::test]
async fn the_registry_catalog_is_not_a_repository_catalog() {
    let router = service();
    let case = "a registry display name beside a repository";

    ok(
        &router,
        "CreateRepository",
        json!({"repositoryName": "team/app"}),
        case,
    )
    .await;
    ok(
        &router,
        "PutRegistryCatalogData",
        json!({"displayName": "registry level"}),
        case,
    )
    .await;

    // Creating or deleting a repository touches nothing in the registry's own catalog:
    // `RegistryCatalogData` is "the metadata for a public registry", one per registry.
    ok(
        &router,
        "DeleteRepository",
        json!({"repositoryName": "team/app"}),
        case,
    )
    .await;
    let got = ok(&router, "GetRegistryCatalogData", json!({}), case).await;
    assert_eq!(
        display_name(&got, case).as_deref(),
        Some("registry level"),
        "case {case:?}: repository lifecycle must not change the registry catalog, got {got}"
    );

    // And a registry display name is not a repository catalog: the repository-level
    // reader is a separate operation, keyed by repository name, so the repository
    // deleted above has no record for it to report.
    let (status, parsed) = call(
        &router,
        "GetRepositoryCatalogData",
        json!({"repositoryName": "team/app"}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the repository-level reader to answer 400 \
         RepositoryNotFoundException for a deleted repository, got {status} with {parsed}"
    );
    assert!(
        parsed["__type"]
            .as_str()
            .unwrap_or_default()
            .contains("RepositoryNotFoundException"),
        "case {case:?}: expected RepositoryNotFoundException from the repository-level \
         reader, got {parsed}"
    );

    // A repository recreated under that name reports its own, empty catalog record —
    // with nothing of the registry's display name in it.
    ok(
        &router,
        "CreateRepository",
        json!({"repositoryName": "team/app"}),
        case,
    )
    .await;
    let repository_catalog = ok(
        &router,
        "GetRepositoryCatalogData",
        json!({"repositoryName": "team/app"}),
        case,
    )
    .await;
    assert_eq!(
        repository_catalog["catalogData"],
        json!({}),
        "case {case:?}: a repository's own catalog record carries no registry display \
         name, got {repository_catalog}"
    );
}

/// The members one write supplies, and so the members the catalog carries after it.
struct CatalogWrite {
    case: &'static str,
    display_name: Option<&'static str>,
    description: Option<&'static str>,
    /// The logo payload, when the write publishes one.
    logo: Option<Vec<u8>>,
}

/// The `description` a response reports, `None` when the member is absent.
fn description(body: &Value, case: &str) -> Option<String> {
    match &body["registryCatalogData"]["description"] {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => panic!("case {case:?}: expected description to be a string, got {other}"),
    }
}

/// The `logoUrl` a response reports, `None` when the member is absent.
fn logo_url(body: &Value, case: &str) -> Option<String> {
    match &body["registryCatalogData"]["logoUrl"] {
        Value::Null => None,
        Value::String(url) => Some(url.clone()),
        other => panic!("case {case:?}: expected logoUrl to be a string, got {other}"),
    }
}

#[tokio::test]
async fn the_registry_catalog_reports_every_member_the_last_write_supplied() {
    // The rule: `PutRegistryCatalogData` is a PUT of the WHOLE registry catalog, so after
    // it the registry carries exactly the members that request supplied — the display
    // name, the description, and the logo it published, which is reported as the URL the
    // payload is really served at and nowhere as the payload itself (`logoImageBlob` is an
    // input-only member). Every row differs along which of the three members the write
    // supplies, so the rule is asserted over the whole combination class rather than over
    // one request; each row is read back twice, because a read may not change what the
    // next reader sees.
    let router = service();
    let writes = vec![
        CatalogWrite {
            case: "every member at once",
            display_name: Some("ACME Containers"),
            description: Some("Images published by the ACME platform team."),
            logo: Some(png(MIN_PIXELS, MIN_PIXELS)),
        },
        CatalogWrite {
            case: "a description alone, over a catalog that had every member",
            display_name: None,
            description: Some("Only a description this time."),
            logo: None,
        },
        CatalogWrite {
            case: "a logo alone",
            display_name: None,
            description: None,
            logo: Some(png(2048, 1024)),
        },
        CatalogWrite {
            case: "a replacement logo beside a display name",
            display_name: Some("ACME"),
            description: None,
            logo: Some(gif(120, 90)),
        },
        CatalogWrite {
            case: "the empty description, which is a statement and not an omission",
            display_name: None,
            description: Some(""),
            logo: None,
        },
        CatalogWrite {
            case: "nothing at all, which leaves an empty catalog",
            display_name: None,
            description: None,
            logo: None,
        },
    ];

    let mut published: Vec<String> = Vec::new();
    for write in &writes {
        let mut body = json!({});
        if let Some(name) = write.display_name {
            body["displayName"] = json!(name);
        }
        if let Some(text) = write.description {
            body["description"] = json!(text);
        }
        if let Some(logo) = &write.logo {
            body["logoImageBlob"] = blob_member(logo);
        }
        let written = ok(&router, "PutRegistryCatalogData", body, write.case).await;

        for read in 0..=1 {
            let reported = match read {
                0 => written.clone(),
                _ => ok(&router, "GetRegistryCatalogData", json!({}), write.case).await,
            };
            let case = format!("{} (report {read})", write.case);
            assert_eq!(
                display_name(&reported, &case).as_deref(),
                write.display_name,
                "case {case:?}: expected the display name this write supplied, got {reported}"
            );
            assert_eq!(
                description(&reported, &case).as_deref(),
                write.description,
                "case {case:?}: expected the description this write supplied, got {reported}"
            );
            let url = logo_url(&reported, &case);
            assert_eq!(
                url.is_some(),
                write.logo.is_some(),
                "case {case:?}: expected a logoUrl exactly when the write published a \
                 payload, got {reported}"
            );
            if let (Some(url), Some(logo)) = (&url, &write.logo) {
                let (status, media_type, served) = fetch(&router, url, &case).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the published logo URL {url:?} to serve the \
                     payload, got {status}"
                );
                assert_eq!(
                    served, *logo,
                    "case {case:?}: expected the stored bytes back verbatim from {url:?}"
                );
                assert!(
                    media_type.starts_with("image/"),
                    "case {case:?}: expected the media type the bytes announce, got \
                     {media_type:?}"
                );
                if !published.contains(url) {
                    published.push(url.clone());
                }
            }
        }
    }

    // Every asset a superseded write published is gone with the record that named it:
    // nothing serves it, so a URL this registry no longer reports answers nothing either.
    for url in &published {
        let (status, _, served) = fetch(&router, url, "a superseded registry logo").await;
        assert!(
            status != 200 || served.is_empty(),
            "expected the superseded asset {url:?} to be served no longer, got {status}"
        );
    }
}

#[tokio::test]
async fn a_registry_logo_below_the_pixel_floor_is_refused_and_changes_nothing() {
    // The same payload rule the repository catalog applies — the service's own per-axis
    // dimension floor — decides a registry logo too, and a refused write leaves the
    // catalog exactly as it was.
    let router = service();
    let case = "a registry logo under the floor";
    ok(
        &router,
        "PutRegistryCatalogData",
        json!({"displayName": "before the refusal", "description": "kept"}),
        case,
    )
    .await;

    for (row, blob) in [
        ("one pixel under in width", png(MIN_PIXELS - 1, MIN_PIXELS)),
        ("one pixel under in height", png(MIN_PIXELS, MIN_PIXELS - 1)),
        ("far under in both axes", gif(10, 10)),
    ] {
        let refusal = refused(
            &router,
            "PutRegistryCatalogData",
            json!({"displayName": "should not apply", "logoImageBlob": blob_member(&blob)}),
            "InvalidParameterException",
            row,
        )
        .await;
        assert_eq!(
            error_message(&refusal),
            INVALID_DIMENSIONS,
            "case {row:?}: expected the dimension clause, got {refusal}"
        );
    }

    let got = ok(&router, "GetRegistryCatalogData", json!({}), case).await;
    assert_eq!(
        display_name(&got, case).as_deref(),
        Some("before the refusal"),
        "case {case:?}: a refused write stores nothing, got {got}"
    );
    assert_eq!(
        description(&got, case).as_deref(),
        Some("kept"),
        "case {case:?}: a refused write stores nothing, got {got}"
    );
    assert_eq!(
        logo_url(&got, case),
        None,
        "case {case:?}: a refused payload publishes no asset, got {got}"
    );
}
