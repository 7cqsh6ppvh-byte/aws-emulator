// SPDX-License-Identifier: CC0-1.0

//! How this service states its control-plane refusals, and what a mutation on a
//! data store that is not `ACTIVE` answers.
//!
//! Four rules, each asserted over a SET of inputs rather than one recorded
//! request:
//!
//! 1. a data-store not-found answer is ONE fixed service text that quotes
//!    neither the requested `DatastoreId` nor the requested ARN;
//! 2. a refusal for a value outside an enumerated type's value set names the
//!    member and the value set the SERVICE reports for that enum, in the order it
//!    reports it, at whatever depth in the request the member sits, and does NOT echo
//!    the rejected value, while every other constraint class keeps the AWS framing
//!    that quotes the value;
//! 3. a refusal for a member the model requires and the request left out names that
//!    member and the requirement, with nothing rendered where a value would go;
//! 4. `UpdateFHIRDatastore` applies its members to the stored record while that
//!    record is `ACTIVE`. What a mutation on a record that is NOT `ACTIVE`
//!    answers is the resource-state rule, pinned over every status and every
//!    shape of update in `tests/all/datastore_update_not_active.rs` and, for
//!    `DeleteFHIRDatastore`, in `tests/all/datastore_state_conflict.rs`.
//!
//! Every call goes through [`MultiServiceRouter::dispatch`] by way of the shared
//! harness in `fhir_datastore_lifecycle`, so routing, deserialization, the
//! modelled constraints and the error envelope are all exercised.

use serde_json::{json, Value};

use crate::fhir_datastore_lifecycle::{error_code, error_message, HealthLake, PAST_TRANSITION};

/// The text this service answers a data store it holds no record of with, as
/// `service_com_amazonaws_healthlake_healthlake::state` spells it. Read from the
/// crate rather than retyped, so the test and the service cannot drift.
const NOT_FOUND: &str = service_com_amazonaws_healthlake_healthlake::state::DATASTORE_NOT_FOUND_MESSAGE;
/// The sentence this service refuses a data transformation profile no record holds
/// with, naming the profile it could not find.
fn profile_not_found(profile_id: &str) -> String {
    service_com_amazonaws_healthlake_healthlake::state::profile_not_found_message(profile_id)
}

/// The enum clause this service states for `path` and `allowed`: the member and
/// the permitted set, with no echo of the rejected value.
///
/// `pub(crate)` so the sibling suites in `tests/all/` assert that one clause
/// (`tests/all/source_format_enum_refusal.rs` asserts it for `SourceFormat`)
/// rather than each writing its own copy of the sentence.
pub(crate) fn enum_envelope(path: &str, allowed: &[&str]) -> String {
    format!(
        "1 validation error detected: Value at '{path}' failed to satisfy constraint: \
         Member must satisfy enum value set: [{}]",
        allowed.join(", ")
    )
}

/// Assert that `payload` is this service's not-found answer for `request_value`:
/// `expected`, the sentence of the resource that was addressed, and no echo of what
/// was asked for beyond what that sentence names.
fn assert_not_found(
    case: &str,
    status: u16,
    payload: &Value,
    request_value: &str,
    expected: &str,
) {
    assert_eq!(
        status, 400,
        "case {case:?}: a resource no record holds must answer 400, got {status}: {payload}"
    );
    assert_eq!(
        error_code(payload),
        "ResourceNotFoundException",
        "case {case:?}: must answer ResourceNotFoundException, got {payload}"
    );
    let message = error_message(payload);
    assert_eq!(
        message, expected,
        "case {case:?}: expected the sentence {expected:?}, got {message:?}"
    );
    // A sentence is short and shares letters with any input, so the echo check only
    // applies to a value long enough that its presence would be unambiguous — and
    // only where the resource's own sentence does not name it.
    if request_value.len() >= 8 && !expected.contains(request_value) {
        assert!(
            !message.contains(request_value),
            "case {case:?}: the not-found text must not quote {request_value:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn the_not_found_text_is_fixed_and_quotes_no_requested_identifier() {
    let service = HealthLake::new();
    // A real data store exists, so every 404 below is about the identifier and
    // not about an empty service.
    let (real, real_arn) = service
        .create(&json!({ "DatastoreTypeVersion": "R4", "DatastoreName": "real" }))
        .await;
    tokio::time::sleep(PAST_TRANSITION).await;

    // Rows span the forms an unknown `DatastoreId` can take inside the member's
    // modelled 1..32 length bound and `^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$` pattern:
    // the shortest possible id, hex ids of the minted width, a unicode id, a
    // punctuation id, the real id truncated, and the real id with one character
    // provably changed.
    let one_off = {
        let mut id = real.clone();
        let flipped = if id.ends_with('0') { '1' } else { '0' };
        id.pop();
        id.push(flipped);
        id
    };
    assert_ne!(
        one_off, real,
        "the one-character-off row must differ from the minted id"
    );
    let truncated = real[..31].to_string();
    let id_cases: Vec<String> = vec![
        "a".to_string(),
        "00000000000000000000000000000000".to_string(),
        "deadbeefdeadbeefdeadbeefdeadbeef".to_string(),
        "хранилище.данных".to_string(),
        "store:one/two=three+four%five@x".to_string(),
        truncated,
        one_off,
    ];

    // Every operation that resolves a data store BY ID states the same refusal.
    for id in &id_cases {
        for operation in [
            "DescribeFHIRDatastore",
            "DeleteFHIRDatastore",
            "UpdateFHIRDatastore",
        ] {
            let (status, payload) = service
                .call(operation, &json!({ "DatastoreId": id }))
                .await;
            assert_not_found(
                &format!("{operation} with id {id:?}"),
                status,
                &payload,
                id,
                NOT_FOUND,
            );
        }
    }

    // And every operation that resolves one BY ARN. Rows span the ARN forms the
    // modelled `AmazonResourceName` pattern admits, each paired with the fixed
    // sentence of the resource its form names: a data transformation profile no
    // profile was minted under, an unknown data store, and the real data store in
    // another region, in another account, and in another partition.
    let parts: Vec<&str> = real_arn.split(':').collect();
    assert_eq!(parts.len(), 6, "a data store ARN has six fields: {real_arn}");
    let arn_cases: Vec<(String, String)> = vec![
        (
            format!(
                "arn:aws:healthlake:us-east-1:000000000000:dataTransformationProfile/{}",
                "deadbeefdeadbeefdeadbeefdeadbeef"
            ),
            profile_not_found("deadbeefdeadbeefdeadbeefdeadbeef"),
        ),
        (
            "arn:aws:healthlake:us-east-1:000000000000:datastore/fhir/00000000000000000000000000000000"
                .to_string(),
            NOT_FOUND.to_string(),
        ),
        (
            format!(
                "arn:aws:healthlake:eu-west-1:{}:datastore/fhir/{real}",
                parts[4]
            ),
            NOT_FOUND.to_string(),
        ),
        (
            format!("arn:aws:healthlake:{}:210987654321:datastore/fhir/{real}", parts[3]),
            NOT_FOUND.to_string(),
        ),
        (
            format!(
                "arn:aws-us-gov:healthlake:{}:{}:datastore/fhir/{real}",
                parts[3], parts[4]
            ),
            NOT_FOUND.to_string(),
        ),
    ];
    for (arn, expected) in &arn_cases {
        for operation in ["ListTagsForResource", "TagResource"] {
            let mut request = json!({ "ResourceARN": arn });
            if operation == "TagResource" {
                request["Tags"] = json!([{ "Key": "env", "Value": "test" }]);
            }
            let (status, payload) = service.call(operation, &request).await;
            assert_not_found(
                &format!("{operation} with arn {arn:?}"),
                status,
                &payload,
                arn,
                expected,
            );
        }
    }

    // The real resource still resolves by both keys, so the refusals above are
    // about identity and not about a broken lookup.
    let described = service
        .ok("DescribeFHIRDatastore", &json!({ "DatastoreId": &real }))
        .await;
    assert_eq!(
        described["DatastoreProperties"]["DatastoreName"], "real",
        "the existing data store must still describe, got {described}"
    );
    service
        .ok("ListTagsForResource", &json!({ "ResourceARN": &real_arn }))
        .await;
}

#[tokio::test]
async fn an_enum_refusal_names_the_member_and_the_set_but_not_the_rejected_value() {
    let service = HealthLake::new();

    // `FHIRVersion` admits exactly `R4` (smithy_query(query="shape",
    // shape="FHIRVersion") -> values ["R4"]). The rows differ in the FORM of the
    // rejected name — another release, wrong case, a longer name, a numeric one,
    // whitespace, empty, unicode — because the rule generalises over the value.
    let expected = enum_envelope("datastoreTypeVersion", &["R4"]);
    for case in ["R5", "r4", "DSTU2", "4", " R4", "", "Ⓡ4"] {
        let (status, payload) = service
            .call(
                "CreateFHIRDatastore",
                &json!({ "DatastoreTypeVersion": case, "DatastoreName": "rejected" }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a value outside the enum must answer 400, got {status}: {payload}"
        );
        assert_eq!(
            error_code(&payload),
            "ValidationException",
            "case {case:?}: must answer ValidationException, got {payload}"
        );
        let message = error_message(&payload);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains(&format!("'{case}'")),
            "case {case:?}: the enum clause must not quote the rejected value, got {message:?}"
        );
    }

    // The same rule on an enum member the recorded case never touched:
    // `DatastoreFilter.DatastoreStatus` targets `DatastoreStatus`, whose value
    // set is smithy_query(query="shape", shape="DatastoreStatus") -> ["CREATING",
    // "ACTIVE", "DELETING", "DELETED", "CREATE_FAILED", "UPDATING",
    // "UPDATE_FAILED"].
    let statuses = [
        "CREATING",
        "ACTIVE",
        "DELETING",
        "DELETED",
        "CREATE_FAILED",
        "UPDATING",
        "UPDATE_FAILED",
    ];
    for case in ["NOT_A_STATUS", "active", "", "DELETED "] {
        let (status, payload) = service
            .call(
                "ListFHIRDatastores",
                &json!({ "Filter": { "DatastoreStatus": case } }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a status outside the enum must answer 400, got {status}: {payload}"
        );
        let message = error_message(&payload);
        let clause = format!(
            "Member must satisfy enum value set: [{}]",
            statuses.join(", ")
        );
        assert!(
            message.starts_with("1 validation error detected: Value at '")
                && message.contains("datastoreStatus")
                && message.ends_with(&clause),
            "case {case:?}: expected the member-and-set clause {clause:?} with no value, got {message:?}"
        );
        assert!(
            !message.contains(&format!("'{case}'")),
            "case {case:?}: the enum clause must not quote the rejected value, got {message:?}"
        );
    }

    // A positive control, and the boundary of the rule: `R4` is accepted, and a
    // `@length` violation — here `DatastoreId`'s modelled 1..32 maximum — states the
    // member and the bound it broke, quoting no value either.
    let (id, _) = service
        .create(&json!({ "DatastoreTypeVersion": "R4", "DatastoreName": "accepted" }))
        .await;
    let too_long = "f".repeat(40);
    let (status, payload) = service
        .call("DescribeFHIRDatastore", &json!({ "DatastoreId": &too_long }))
        .await;
    assert_eq!(
        status, 400,
        "an over-long DatastoreId must answer 400, got {status}: {payload}"
    );
    let message = error_message(&payload);
    assert_eq!(
        message,
        "1 validation error detected: Value at 'datastoreId' failed to satisfy constraint: \
         Member must have length less than or equal to 32",
        "a length violation states the member and the bound, got {message:?}"
    );
    assert!(
        !message.contains(&too_long),
        "a length violation must not echo the rejected value, got {message:?}"
    );

    // None of the refused creates minted anything: the accepted one is the only
    // data store the service holds.
    let listed = service.ok("ListFHIRDatastores", &json!({})).await;
    let properties = listed["DatastorePropertiesList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        properties.len(),
        1,
        "only the accepted create may have minted a data store, got {listed}"
    );
    assert_eq!(
        properties[0]["DatastoreId"], id,
        "the one data store must be the accepted one, got {listed}"
    );
}

/// The `DataAccessRoleArn` the transformation-job starts below carry, satisfying the
/// modelled `DataTransformationIamRoleArn` pattern
/// (`^arn:aws(-[^:]+)?:iam::[0-9]{12}:role/.+$`), so the only rule a row breaks is the
/// one under test.
const TRANSFORM_ROLE_ARN: &str = "arn:aws:iam::111122223333:role/HealthLakeTransform";

/// The `DataAccessRoleArn` the import starts below carry, satisfying the modelled
/// `IamRoleArn` pattern.
const IMPORT_ROLE_ARN: &str = "arn:aws:iam::111122223333:role/HealthLakeImport";

/// A `ProfileId` of the form the modelled `ProfileIdString` requires (32 lowercase
/// hex, `^[a-f0-9]{32}$`).
const WELL_FORMED_PROFILE_ID: &str = "deadbeefdeadbeefdeadbeefdeadbeef";

/// A `DatastoreId` of the form this service mints, within the modelled bounds.
const WELL_FORMED_DATASTORE_ID: &str = "ffffffffffffffffffffffffffffffff";

/// A `KmsKeyId` within the modelled `EncryptionKeyID` bounds.
const KMS_KEY_ID: &str = "1234abcd-12ab-34cd-56ef-1234567890ab";

/// The `SourceFormat` value set this service's refusals REPORT, read from the crate so
/// the expectation and the service cannot drift.
const REPORTED_SOURCE_FORMATS: &[&str] =
    service_com_amazonaws_healthlake_healthlake::state::REPORTED_SOURCE_FORMATS;

/// The `ValidationLevel` value set this service's refusals REPORT, read from the crate
/// for the reason [`REPORTED_SOURCE_FORMATS`] is.
const REPORTED_VALIDATION_LEVELS: &[&str] =
    service_com_amazonaws_healthlake_healthlake::state::REPORTED_VALIDATION_LEVELS;

/// A `StartDataTransformationJob` request whose `InputDataConfig.SourceFormat` — an
/// enum member NESTED inside another structure — carries `source_format`, and whose
/// every other member satisfies the model.
fn transformation_start(source_format: &str, token: &str) -> Value {
    json!({
        "ProfileId": WELL_FORMED_PROFILE_ID,
        "ClientToken": token,
        "DataAccessRoleArn": TRANSFORM_ROLE_ARN,
        "InputDataConfig": {
            "S3Uri": "s3://healthlake-transform-input/in",
            "SourceFormat": source_format,
        },
        "OutputDataConfig": {
            "S3Configuration": {
                "S3Uri": "s3://healthlake-transform-output/out",
                "KmsKeyId": KMS_KEY_ID,
            },
        },
    })
}

/// A `StartFHIRImportJob` request whose top-level `ValidationLevel` carries
/// `validation_level`, and whose every other member satisfies the model.
fn import_start(validation_level: &str) -> Value {
    json!({
        "DatastoreId": WELL_FORMED_DATASTORE_ID,
        "DataAccessRoleArn": IMPORT_ROLE_ARN,
        "InputDataConfig": { "S3Uri": "s3://healthlake-import-bucket/in" },
        "JobOutputDataConfig": {
            "S3Configuration": {
                "S3Uri": "s3://healthlake-import-bucket/out",
                "KmsKeyId": KMS_KEY_ID,
            },
        },
        "ValidationLevel": validation_level,
    })
}

/// A `CreateFHIRDatastore` request whose `SseConfiguration.KmsEncryptionConfig.CmkType`
/// — an enum member two structures deep — carries `cmk_type`.
fn create_with_cmk_type(cmk_type: &str) -> Value {
    json!({
        "DatastoreTypeVersion": "R4",
        "DatastoreName": "rejected-cmk-type",
        "SseConfiguration": {
            "KmsEncryptionConfig": { "CmkType": cmk_type, "KmsKeyId": KMS_KEY_ID },
        },
    })
}

/// The forms a value outside an enum's value set can take: another plausible name,
/// wrong case, a member of a DIFFERENT enum of this service (`other_set_member`),
/// padding, the empty string, a unicode look-alike, and a value longer than any the
/// set declares. The rule generalises over the rejected value, so the rows differ
/// along its FORM alone.
fn rejected_forms(other_set_member: &str) -> Vec<String> {
    let mut forms: Vec<String> = ["NOT_IN_THE_SET", "", " ", "4", "ⅭⅭⅮⅯ"]
        .iter()
        .map(|form| (*form).to_string())
        .collect();
    forms.push(other_set_member.to_string());
    forms.push(other_set_member.to_uppercase());
    forms.push(format!(" {other_set_member}"));
    forms.push("z".repeat(300));
    forms
}

/// One row of the reported-value-set table: a request whose ONLY broken rule is the
/// value set of one enum member, with the member path and the set the clause must name.
struct EnumSetCase {
    /// What this row varies, named in every assertion it makes.
    case: String,
    operation: &'static str,
    request: Value,
    /// The member path the clause names, as a violation spells one: lowerCamel, dotted
    /// through every enclosing structure.
    path: &'static str,
    /// The value set the clause must list, in this order.
    reported: &'static [&'static str],
}

/// An enum refusal names the value set this SERVICE reports for that enum, in the
/// order it reports it — whichever operation refuses, at whatever depth in the
/// request the member sits, and whether the service's set is the model snapshot's or
/// not.
///
/// The rows span: the ENUM (`SourceFormat`, whose reported set holds more values than
/// the snapshot declares, and `ValidationLevel`, whose reported set holds the same
/// values in a different order); the DEPTH of the member (nested inside the input's
/// `InputDataConfig`, and top-level); the OPERATION refusing it; and the FORM of the
/// rejected value. The control rows are an enum this service does NOT report its own
/// set for, two structures deep, which keeps the set the model declares; and every
/// value the model DOES declare, which no clause refuses.
#[tokio::test]
async fn an_enum_refusal_names_the_value_set_this_service_reports() {
    let service = HealthLake::new();

    // The reported sets must still be sets of the enum they word a clause for: the
    // constraint enforced is the model's, so a value a refusal names is a value that
    // enum admits. The modelled sets are the generated ones, read from the model.
    let modelled_levels = service_com_amazonaws_healthlake_healthlake::ops::types::
        VALIDATION_LEVEL_VALUES;
    let modelled_formats = service_com_amazonaws_healthlake_healthlake::ops::types::
        SOURCE_FORMAT_VALUES;
    let mut reported_levels: Vec<&str> = REPORTED_VALIDATION_LEVELS.to_vec();
    reported_levels.sort_unstable();
    assert_eq!(
        reported_levels,
        modelled_levels.to_vec(),
        "the reported ValidationLevel set must hold exactly the values the model \
         declares, differing only in the ORDER it lists them, got {REPORTED_VALIDATION_LEVELS:?}"
    );
    for format in modelled_formats {
        assert!(
            REPORTED_SOURCE_FORMATS.contains(format),
            "case {format:?}: a format the model declares must be among the reported \
             set, got {REPORTED_SOURCE_FORMATS:?}"
        );
    }

    let mut rows: Vec<EnumSetCase> = Vec::new();
    for (row, form) in rejected_forms(modelled_levels[0]).iter().enumerate() {
        rows.push(EnumSetCase {
            case: format!("a SourceFormat nested in InputDataConfig: {form:?}"),
            operation: "StartDataTransformationJob",
            request: transformation_start(form, &format!("enum-set-row-{row}")),
            path: "inputDataConfig.sourceFormat",
            reported: REPORTED_SOURCE_FORMATS,
        });
        rows.push(EnumSetCase {
            case: format!("a top-level SourceFormat on the listing: {form:?}"),
            operation: "ListDataTransformationProfiles",
            request: json!({ "SourceFormat": form }),
            path: "sourceFormat",
            reported: REPORTED_SOURCE_FORMATS,
        });
    }
    for form in rejected_forms(modelled_formats[0]) {
        rows.push(EnumSetCase {
            case: format!("a ValidationLevel on the import start: {form:?}"),
            operation: "StartFHIRImportJob",
            request: import_start(&form),
            path: "validationLevel",
            reported: REPORTED_VALIDATION_LEVELS,
        });
        // The control enum: `CmkType` is one this service reports exactly as the
        // snapshot declares it (`smithy_query(query="shape", shape="CmkType")` ->
        // values ["CUSTOMER_MANAGED_KMS_KEY", "AWS_OWNED_KMS_KEY"]), so its clause
        // keeps the declared set and the declared ORDER.
        rows.push(EnumSetCase {
            case: format!("a CmkType two structures deep: {form:?}"),
            operation: "CreateFHIRDatastore",
            request: create_with_cmk_type(&form),
            path: "sseConfiguration.kmsEncryptionConfig.cmkType",
            reported: &["CUSTOMER_MANAGED_KMS_KEY", "AWS_OWNED_KMS_KEY"],
        });
    }

    for EnumSetCase {
        case,
        operation,
        request,
        path,
        reported,
    } in rows
    {
        let (status, payload) = service.call(operation, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?} on {operation}: a value outside the enum must answer 400, \
             got {status}: {payload}"
        );
        assert_eq!(
            error_code(&payload),
            "ValidationException",
            "case {case:?} on {operation}: must answer ValidationException, got {payload}"
        );
        let expected = enum_envelope(path, reported);
        // One sentence under BOTH message keys: the modelled `Message` an SDK reads
        // and the lowercase `message` this service's data-transformation endpoint
        // carries it under.
        for key in ["Message", "message"] {
            let actual = payload.get(key).and_then(Value::as_str);
            assert_eq!(
                actual,
                Some(expected.as_str()),
                "case {case:?} on {operation}: the {key} member must state {expected:?}, \
                 got {actual:?}"
            );
        }
        assert!(
            !error_message(&payload).contains(&format!("'{case}'")),
            "case {case:?} on {operation}: the enum clause must not quote the rejected \
             value, got {payload}"
        );
    }

    // The positive control, and the boundary of the rule: a value the model DOES
    // declare is past the value-set gate, so whatever refuses the request next, no
    // clause names that member's value set.
    let mut accepted: Vec<(String, &str, Value)> = Vec::new();
    for level in modelled_levels {
        accepted.push((
            format!("the modelled ValidationLevel {level:?}"),
            "StartFHIRImportJob",
            import_start(level),
        ));
    }
    for (row, format) in modelled_formats.iter().enumerate() {
        accepted.push((
            format!("the modelled SourceFormat {format:?} nested in InputDataConfig"),
            "StartDataTransformationJob",
            transformation_start(format, &format!("accepted-row-{row}")),
        ));
        accepted.push((
            format!("the modelled SourceFormat {format:?} on the listing"),
            "ListDataTransformationProfiles",
            json!({ "SourceFormat": format }),
        ));
    }
    for (case, operation, request) in accepted {
        let (status, payload) = service.call(operation, &request).await;
        let message = payload
            .get("Message")
            .or_else(|| payload.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !message.contains("enum value set"),
            "case {case:?} on {operation}: a value the model declares must pass the \
             value-set gate, got {status}: {payload}"
        );
    }
}

/// One row of the omitted-member table: a request that leaves out exactly one member
/// the model requires, and the member path its clause must name.
struct MissingMemberCase {
    /// What this row varies, named in every assertion it makes.
    case: &'static str,
    operation: &'static str,
    request: Value,
    /// The member path the clause names, as a violation spells one.
    path: &'static str,
}

/// A resource ARN this service's parser accepts, so a row carrying one is refused for
/// the member it left out rather than by the ARN parser.
const WELL_FORMED_DATASTORE_ARN: &str = "arn:aws:healthlake:us-east-1:000000000000:datastore/\
                                         fhir/00000000000000000000000000000000";

/// The clause this service states for a member the model requires and the request left
/// out: the member and the requirement, with nothing where a value would go.
fn missing_member_clause(path: &str) -> String {
    format!("Value at '{path}' failed to satisfy constraint: Member must not be null")
}

/// A member the model requires and the request left out is refused by naming that
/// member and the requirement, with no value rendered in its place — the request
/// carried none there.
///
/// The rows span the DEPTH of the omitted member (top-level, inside a nested
/// structure, inside an element of a list), the KIND of the member (a scalar, a
/// structure, a union), and the OPERATION refusing it — across both this service's
/// endpoints. Each row leaves out exactly ONE required member; a last case leaves out
/// two, where the clause is still the member and the requirement alone.
#[tokio::test]
async fn an_omitted_required_member_is_named_with_no_value_in_its_place() {
    let service = HealthLake::new();

    // Every omitted member below is one `smithy_query(query="operation", …)` reports
    // as `required: true` for that operation's input.
    let rows: Vec<MissingMemberCase> = vec![
        MissingMemberCase {
            case: "the only required member of the create",
            operation: "CreateFHIRDatastore",
            request: json!({ "DatastoreName": "no-version" }),
            path: "datastoreTypeVersion",
        },
        MissingMemberCase {
            case: "the identifier a read resolves",
            operation: "DescribeFHIRDatastore",
            request: json!({}),
            path: "datastoreId",
        },
        MissingMemberCase {
            case: "the identifier a delete resolves",
            operation: "DeleteFHIRDatastore",
            request: json!({}),
            path: "datastoreId",
        },
        MissingMemberCase {
            case: "the ARN the tag reader resolves",
            operation: "ListTagsForResource",
            request: json!({}),
            path: "resourceARN",
        },
        MissingMemberCase {
            case: "a required UNION member of the import start",
            operation: "StartFHIRImportJob",
            request: json!({
                "DatastoreId": WELL_FORMED_DATASTORE_ID,
                "DataAccessRoleArn": IMPORT_ROLE_ARN,
                "JobOutputDataConfig": {
                    "S3Configuration": {
                        "S3Uri": "s3://healthlake-import-bucket/out",
                        "KmsKeyId": KMS_KEY_ID,
                    },
                },
            }),
            path: "inputDataConfig",
        },
        MissingMemberCase {
            case: "a required STRUCTURE member of the transformation start",
            operation: "StartDataTransformationJob",
            request: json!({
                "ProfileId": WELL_FORMED_PROFILE_ID,
                "ClientToken": "missing-output-config",
                "DataAccessRoleArn": TRANSFORM_ROLE_ARN,
                "InputDataConfig": { "S3Uri": "s3://healthlake-transform-input/in" },
            }),
            path: "outputDataConfig",
        },
        MissingMemberCase {
            case: "a required scalar of the transformation start",
            operation: "StartDataTransformationJob",
            request: json!({
                "ClientToken": "missing-profile-id",
                "DataAccessRoleArn": TRANSFORM_ROLE_ARN,
                "InputDataConfig": { "S3Uri": "s3://healthlake-transform-input/in" },
                "OutputDataConfig": {
                    "S3Configuration": {
                        "S3Uri": "s3://healthlake-transform-output/out",
                        "KmsKeyId": KMS_KEY_ID,
                    },
                },
            }),
            path: "profileId",
        },
        MissingMemberCase {
            case: "a required member of a nested structure",
            operation: "CreateFHIRDatastore",
            request: json!({
                "DatastoreTypeVersion": "R4",
                "SseConfiguration": { "KmsEncryptionConfig": { "KmsKeyId": KMS_KEY_ID } },
            }),
            path: "sseConfiguration.kmsEncryptionConfig.cmkType",
        },
        MissingMemberCase {
            case: "a required member of an element nested in a list",
            operation: "TagResource",
            request: json!({
                "ResourceARN": WELL_FORMED_DATASTORE_ARN,
                "Tags": [{ "Key": "env" }],
            }),
            path: "tags.1.member.value",
        },
    ];

    for MissingMemberCase {
        case,
        operation,
        request,
        path,
    } in rows
    {
        let (status, payload) = service.call(operation, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?} on {operation}: an omitted required member must answer 400, \
             got {status}: {payload}"
        );
        assert_eq!(
            error_code(&payload),
            "ValidationException",
            "case {case:?} on {operation}: must answer ValidationException, got {payload}"
        );
        let expected = format!(
            "1 validation error detected: {}",
            missing_member_clause(path)
        );
        for key in ["Message", "message"] {
            let actual = payload.get(key).and_then(Value::as_str);
            assert_eq!(
                actual,
                Some(expected.as_str()),
                "case {case:?} on {operation}: the {key} member must state {expected:?}, \
                 got {actual:?}"
            );
        }
    }

    // Two members left out: the refusal still states the member-and-requirement
    // clause, for whichever of them the walk reports, with no value in its place.
    let (status, payload) = service
        .call(
            "StartFHIRImportJob",
            &json!({
                "DatastoreId": WELL_FORMED_DATASTORE_ID,
                "DataAccessRoleArn": IMPORT_ROLE_ARN,
            }),
        )
        .await;
    let message = error_message(&payload);
    let expected: Vec<String> = ["inputDataConfig", "jobOutputDataConfig"]
        .iter()
        .map(|path| format!("1 validation error detected: {}", missing_member_clause(path)))
        .collect();
    assert_eq!(
        status, 400,
        "two omitted required members must answer 400, got {status}: {payload}"
    );
    assert!(
        expected.contains(&message),
        "two omitted required members must state one of the clauses {expected:?}, \
         got {message:?}"
    );

    // The boundary of the rule: a request that carries every required member is past
    // this gate, so no clause states a member must not be null.
    let (status, payload) = service
        .call(
            "CreateFHIRDatastore",
            &json!({ "DatastoreTypeVersion": "R4", "DatastoreName": "complete" }),
        )
        .await;
    assert_eq!(
        status, 200,
        "a request carrying every required member must be served, got {status}: {payload}"
    );
}

/// What one `UpdateFHIRDatastore` carries, and the members it is expected to
/// leave alone. The rule generalises over WHICH members a request supplies, so
/// the rows differ along that and along the form of the values.
fn update_cases() -> Vec<(&'static str, Value)> {
    vec![
        (
            "rename, ascii",
            json!({ "DatastoreName": "renamed-store" }),
        ),
        (
            "rename, unicode with spaces",
            json!({ "DatastoreName": "клиника записи 7" }),
        ),
        (
            "rename at the modelled 256-character maximum",
            json!({ "DatastoreName": "n".repeat(256) }),
        ),
        (
            "analytics and NLP configuration, no rename",
            json!({
                "AnalyticsConfiguration": { "Status": "ENABLED" },
                "NlpConfiguration": { "Status": "DISABLED" },
            }),
        ),
        (
            "identity provider configuration and a rename together",
            json!({
                "DatastoreName": "smart.on:fhir/store",
                "IdentityProviderConfiguration": {
                    "AuthorizationStrategy": "SMART_ON_FHIR",
                    "FineGrainedAuthorizationEnabled": true,
                    "Metadata": "{\"issuer\":\"https://example.test\"}",
                },
            }),
        ),
        (
            "no optional member at all: nothing changes",
            json!({}),
        ),
    ]
}

#[tokio::test]
async fn update_applies_its_members_to_the_active_record_and_leaves_the_rest() {
    let service = HealthLake::new();
    let created = json!({
        "DatastoreTypeVersion": "R4",
        "DatastoreName": "original",
        "SseConfiguration": {
            "KmsEncryptionConfig": { "CmkType": "AWS_OWNED_KMS_KEY" },
        },
        "Tags": [{ "Key": "env", "Value": "test" }],
    });
    let (id, arn) = service.create(&created).await;
    tokio::time::sleep(PAST_TRANSITION).await;

    // The mutable members, as the running expectation of what the record holds.
    let mut expected = json!({ "DatastoreName": "original" });
    for (case, members) in update_cases() {
        let mut request = json!({ "DatastoreId": &id });
        for (member, value) in members.as_object().expect("a row is an object") {
            request[member] = value.clone();
            expected[member] = value.clone();
        }

        let updated = service.ok("UpdateFHIRDatastore", &request).await;
        let properties = &updated["DatastoreProperties"];
        for (member, value) in expected.as_object().expect("the expectation is an object") {
            assert_eq!(
                &properties[member], value,
                "case {case:?}: Update must report {member} as {value}, got {properties}"
            );
        }
        // What the update did not carry is untouched — including the members
        // only `CreateFHIRDatastore` can set. The status is the one exception:
        // applying the change is asynchronous work, so the record is in the
        // transient `UPDATING` state until the clock settles it back (see
        // `datastore_update_transition`).
        assert_eq!(
            properties["DatastoreStatus"], "UPDATING",
            "case {case:?}: an applied update puts the data store in UPDATING, got {properties}"
        );
        assert_eq!(
            properties["DatastoreId"], id,
            "case {case:?}: the identity of the record must not change, got {properties}"
        );
        assert_eq!(
            properties["DatastoreArn"], arn,
            "case {case:?}: the ARN of the record must not change, got {properties}"
        );
        assert_eq!(
            properties["DatastoreTypeVersion"], "R4",
            "case {case:?}: Update cannot change the FHIR version, got {properties}"
        );
        assert_eq!(
            properties["SseConfiguration"], created["SseConfiguration"],
            "case {case:?}: the create-time SseConfiguration must survive, got {properties}"
        );

        // The write is in the STORE, not just in the answer: the reader reports
        // exactly what the update returned.
        let described = service
            .ok("DescribeFHIRDatastore", &json!({ "DatastoreId": &id }))
            .await;
        assert_eq!(
            described["DatastoreProperties"], *properties,
            "case {case:?}: Describe must report what Update wrote, got {described}"
        );
        // And an update is not a tag operation.
        let listed = service
            .ok("ListTagsForResource", &json!({ "ResourceARN": &arn }))
            .await;
        assert_eq!(
            listed["Tags"],
            created["Tags"],
            "case {case:?}: the tags must survive an update, got {listed}"
        );

        // The record settles back to ACTIVE, so the next row's update is not
        // refused for being in a transition, and the write the settled record
        // holds is still the one this row made.
        tokio::time::sleep(PAST_TRANSITION).await;
        let settled = service
            .ok("DescribeFHIRDatastore", &json!({ "DatastoreId": &id }))
            .await;
        let settled = &settled["DatastoreProperties"];
        assert_eq!(
            settled["DatastoreStatus"], "ACTIVE",
            "case {case:?}: the update must settle the data store back to ACTIVE, got {settled}"
        );
        for (member, value) in expected.as_object().expect("the expectation is an object") {
            assert_eq!(
                &settled[member], value,
                "case {case:?}: the settled record must still report {member} as {value}, \
                 got {settled}"
            );
        }
    }
}

