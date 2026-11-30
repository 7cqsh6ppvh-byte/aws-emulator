// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH profile an ingested object is tied to.
//!
//! The rule under test: a profile key is "a searchable identifier of a customer profile", so
//! a key value exactly one profile carries identifies that profile and the object is tied to
//! it; a key value MORE THAN ONE profile carries identifies none of them, so the object is
//! tied to no profile rather than to whichever one the domain happened to index first, and
//! the search carries on to the object's next key — which may still identify one. An object
//! no key of which identifies a profile is tied to none, and the object type's
//! `AllowProfileCreation` decides whether one is inferred for it.
//!
//! Every test drives the service through the real HTTP surface — the same
//! `MultiServiceRouter` the emulator binary mounts — and asserts that over a SET of inputs:
//! the rows differ along how many profiles carry the object's key value (none, one, two),
//! which of its keys that value belongs to, and whether a LATER key of the same object still
//! identifies exactly one profile.
//!
//! What a domain configured with a dead-letter queue REPORTS for an object tied to no profile
//! is the same rule seen from the queue, and is pinned over the two services that have to
//! agree about it in `core/router/tests/all/customer_profiles_dead_letter_queue.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::Emulator;
use crate::profile_objects::{ingest, listed, listed_keys, put_contact_type};

/// The object type every row ingests through: the contact record whose `_phone` and
/// `_account` keys both tie an object to a profile, and whose `_email` key is searched after
/// them.
const OBJECT_TYPE: &str = "ContactRecord";

/// The object one row submits: the contact record's own shape, carrying only the values the
/// row's keys are about.
fn contact_record(contact_id: &str, account: Option<&str>, phone: Option<&str>) -> Value {
    let mut customer = json!({});
    if let Some(phone) = phone {
        customer["phone"] = json!(phone);
    }
    let mut object = json!({ "contactId": contact_id, "customer": customer });
    if let Some(account) = account {
        object["accountNumber"] = json!(account);
    }
    object
}

/// One row: the object it submits and the profiles that must hold it afterwards.
struct Row {
    case: &'static str,
    object: Value,
    /// Which of the seeded profiles must hold the ingested object: an index into the seeded
    /// list, or none at all.
    held_by: Option<usize>,
}

/// RULE: an object is tied to the profile its keys identify, and to NO profile when every
/// key value it carries is shared by more than one.
#[tokio::test]
async fn an_object_is_tied_to_no_profile_when_its_keys_identify_more_than_one() {
    let emulator = Emulator::new();
    let domain = "binding";
    emulator.create_domain(domain, 90).await;
    put_contact_type(&emulator, domain, OBJECT_TYPE, false).await;

    // The profiles the rows' key values select: one carrying an account of its own, two
    // sharing a second account, and one carrying a phone number beside the shared account.
    let alone = emulator
        .create_profile(domain, json!({ "AccountNumber": "ACC-ALONE" }))
        .await;
    let shared_first = emulator
        .create_profile(domain, json!({ "AccountNumber": "ACC-SHARED" }))
        .await;
    let shared_second = emulator
        .create_profile(
            domain,
            json!({ "AccountNumber": "ACC-SHARED", "PhoneNumber": "+15550000002" }),
        )
        .await;
    let seeded = [alone, shared_first, shared_second];

    let rows: [Row; 5] = [
        Row {
            case: "an account exactly one profile carries",
            object: contact_record("c-1", Some("ACC-ALONE"), None),
            held_by: Some(0),
        },
        Row {
            case: "an account two profiles carry",
            object: contact_record("c-2", Some("ACC-SHARED"), None),
            held_by: None,
        },
        Row {
            case: "an account two profiles carry beside a phone one of them carries",
            object: contact_record("c-3", Some("ACC-SHARED"), Some("+15550000002")),
            held_by: Some(2),
        },
        Row {
            case: "an account no profile carries, under a type that creates none",
            object: contact_record("c-4", Some("ACC-NOBODY"), None),
            held_by: None,
        },
        Row {
            case: "a phone exactly one profile carries and no account at all",
            object: contact_record("c-5", None, Some("+15550000002")),
            held_by: Some(2),
        },
    ];

    for row in &rows {
        let case = row.case;
        let unique_key = ingest(&emulator, domain, OBJECT_TYPE, &row.object).await;
        for (index, profile_id) in seeded.iter().enumerate() {
            let keys = listed_keys(&listed(&emulator, domain, OBJECT_TYPE, profile_id).await);
            let expected = row.held_by == Some(index);
            assert_eq!(
                keys.contains(&unique_key),
                expected,
                "case {case:?}: expected profile {profile_id} to hold the object: {expected}, \
                 it holds {keys:?}"
            );
        }
    }

    // No profile was inferred for the object no key identified one for: the type allows
    // none, so the account that object carried still names no profile at all.
    let (status, body) = emulator
        .post(
            &format!("/domains/{domain}/profiles/search"),
            json!({ "KeyName": "_account", "Values": ["ACC-NOBODY"] }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"no profile is inferred\": expected SearchProfiles 200, got {status} {body:?}"
    );
    let found = body
        .get("Items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        found.is_empty(),
        "case \"no profile is inferred\": expected no profile under that account, got {found:?}"
    );
}
