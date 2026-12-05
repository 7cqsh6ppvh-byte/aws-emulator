// SPDX-License-Identifier: CC0-1.0

//! @op DetectProfileObjectType
//!
//! "The process of detecting profile object type mapping by using given objects": each
//! `Objects` entry is "a string that is serialized from a JSON object", and the answer is
//! the `ProfileObjectType` mapping those objects describe — at most one, as
//! `DetectedProfileObjectTypes` documents ("A maximum of one mapping is supported").
//!
//! The mapping is DERIVED from the objects the request carried, member by member:
//!
//! * every member that carries a scalar becomes one `Fields` entry, named by the path it
//!   sits at, whose `Source` is that path under `_source` — the path an ingest reads a
//!   field's data from ([`crate::state::source_value`]);
//! * a member named after a member of the standard profile model gets that member as its
//!   `Target`, which is exactly the mapping an ingest reads an object through when its
//!   object type defines no fields ([`crate::state::apply_profile_target`]);
//! * a target the service indexes a profile under becomes a `Keys` entry for that
//!   predefined key ([`crate::state::standard_search_key_for_target`]), so an object of
//!   the detected type ties to a profile through it;
//! * `ContentType` is read off the target, and otherwise off the values themselves.
//!
//! So the detected mapping is one a caller can hand straight to `PutProfileObjectType`,
//! and ingesting the sample objects through it maps their data where the detection said
//! it belongs. Detection REPORTS: it reads the domain to confirm it exists and writes
//! nothing.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `DetectProfileObjectType`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-customerprofiles-customerprofiles-20200815/smithy-model/com-amazonaws-customerprofiles-customerprofiles-20200815.json")
//! ```
//!
//! The process of detecting profile object type mapping by using given objects.
//!
//! ## Input
//!
//! * `DomainName` (name, len 1..64, pattern ^[a-zA-Z0-9_-]+$) **required** — The unique name
//!   of the domain.
//! * `Objects` (Objects, len 1..5) **required** — A string that is serialized from a JSON
//!   object.
//!
//! ## Output
//!
//! * `DetectedProfileObjectTypes` (DetectedProfileObjectTypes) — Detected ProfileObjectType
//!   mappings from given objects. A maximum of one mapping is supported.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You do not have sufficient access to perform this
//!   action.
//! * `BadRequestException` (HTTP 400) — The input you provided is invalid.
//! * `InternalServerException` (HTTP 500) — An internal service error occurred.
//! * `ResourceNotFoundException` (HTTP 404) — The requested resource does not exist, or
//!   access was denied.
//! * `ThrottlingException` (HTTP 429) — You exceeded the maximum number of requests.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `DetectProfileObjectTypeError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-customerprofiles-customerprofiles-20200815.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `DetectProfileObjectTypeError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.customerprofiles#DetectProfileObjectType")]
#[derive(Debug)]
pub enum DetectProfileObjectTypeErrorModeled {
    AccessDeniedException(AccessDeniedException),
    BadRequestException(BadRequestException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::detect_profile_object_type::DetectProfileObjectTypeError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type DetectProfileObjectTypeError = crate::scaffolded::Scaffolded<DetectProfileObjectTypeErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<DetectProfileObjectTypeErrorModeled> for DetectProfileObjectTypeError {
    fn from(modeled: DetectProfileObjectTypeErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `DetectProfileObjectType` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct DetectProfileObjectType<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> DetectProfileObjectType<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for DetectProfileObjectType<Eng>
{
    type Input = DetectProfileObjectTypeInput;
    type Output = DetectProfileObjectTypeOutput;
    type Error = DetectProfileObjectTypeError;

    const NAME: &'static str = "DetectProfileObjectType";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::DETECT_PROFILE_OBJECT_TYPE_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::DETECT_PROFILE_OBJECT_TYPE_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // A domain is a regional resource, so it is reached only through the Region it was
        // created in. The domain is read to confirm it exists and for nothing else: the
        // mapping is detected from the objects the request carried, and detecting one
        // stores nothing.
        let region = crate::state::request_region(ctx);
        let state = crate::state::service_state(&*self.engine).ok_or_else(unavailable)?;
        if !state.lock().holds_domain(&region, &input.domain_name) {
            return Err(not_found(crate::state::domain_not_found(&input.domain_name)));
        }

        // "A string that is serialized from a JSON object": an entry that is not one
        // carries no object to detect a mapping from, so the whole request is refused.
        let mut objects: Vec<::serde_json::Map<String, ::serde_json::Value>> =
            Vec::with_capacity(input.objects.len());
        for object in &input.objects {
            match ::serde_json::from_str::<::serde_json::Value>(object) {
                Ok(::serde_json::Value::Object(members)) => objects.push(members),
                _ => return Err(bad_request(NOT_A_JSON_OBJECT.to_string())),
            }
        }

        // "A maximum of one mapping is supported": the objects of one request describe one
        // object type, so their members are read together into the single mapping below —
        // and objects that describe no field at all yield no mapping.
        Ok(DetectProfileObjectTypeOutput {
            detected_profile_object_types: Some(detect(&objects).into_iter().collect()),
        })
    }
}

/// The refusal for an `Objects` entry that is not a serialized JSON object, as the service
/// words it. Fixed text for the class, trailing period included: it interpolates nothing
/// out of the request, whose `Objects` is sensitive and is therefore never echoed back.
const NOT_A_JSON_OBJECT: &str = "Could not parse object string into Json.";

/// The prefix of a detected field's `Source`, as `ObjectTypeField$Source` spells it:
/// "_source.FirstName, where “_source” is a ProfileObjectType".
const SOURCE_PREFIX: &str = "_source.";

/// The `StandardIdentifier` a detected key carries: "PROFILE means that this key can be
/// used to tie an object to a PROFILE", which is what a key over the data the standard
/// profile model indexes a profile by does.
const PROFILE_IDENTIFIER: &str = "PROFILE";

/// The longest a detected field's name may be — `fieldName`'s `@length` maximum.
const MAX_FIELD_NAME: usize = 64;

/// The `FieldContentType` of a field holding text: the enum's plain value, and what a
/// field whose values say nothing more specific carries.
const CONTENT_TYPE_STRING: &str = crate::state::CONTENT_TYPE_STRING;

/// The `FieldContentType` of a field holding numbers.
const CONTENT_TYPE_NUMBER: &str = crate::state::CONTENT_TYPE_NUMBER;

/// The `FieldContentType` of a field holding telephone numbers.
const CONTENT_TYPE_PHONE_NUMBER: &str = "PHONE_NUMBER";

/// The `FieldContentType` of a field holding email addresses.
const CONTENT_TYPE_EMAIL_ADDRESS: &str = "EMAIL_ADDRESS";

/// The `FieldContentType` of a field holding a person's or a business's name.
const CONTENT_TYPE_NAME: &str = "NAME";

/// The members of the standard profile model that hold a NAME, as the `Profile` shape
/// declares them (`smithy_query(query="shape",shape="Profile")`): the three the profile's
/// `_fullName` key is composed of, plus the business's own name. Values cannot tell a name
/// from any other text, so the target is what says a field holds one.
const NAME_TARGETS: [&str; 4] = ["FirstName", "MiddleName", "LastName", "BusinessName"];

/// The timestamp spellings a detected mapping reports a format for, as
/// `PutProfileObjectTypeRequest$SourceLastUpdatedTimestampFormat` takes them —
/// "fields that were parsed using SimpleDateFormat" — most specific first, so the format
/// reported for a value is the one that spells all of it.
const TIMESTAMP_FORMATS: [&str; 6] = [
    "yyyy-MM-dd'T'HH:mm:ss.SSS'Z'",
    "yyyy-MM-dd'T'HH:mm:ss'Z'",
    "yyyy-MM-dd'T'HH:mm:ss",
    "yyyy-MM-dd HH:mm:ss",
    "yyyy-MM-dd",
    "MM/dd/yyyy",
];

/// The member a reported `SourceLastUpdatedTimestampFormat` is the format OF, as
/// `PutProfileObjectTypeRequest$SourceLastUpdatedTimestampFormat` names it: "If you have
/// sourceLastUpdatedTimestamp in your field, you must set up
/// sourceLastUpdatedTimestampFormat."
const SOURCE_LAST_UPDATED_TIMESTAMP: &str = "sourceLastUpdatedTimestamp";

/// The fewest and the most digits a telephone number carries, as ITU-T E.164 bounds a
/// subscriber number: a shorter or longer run of digits is not a telephone number.
const PHONE_DIGITS: ::std::ops::RangeInclusive<usize> = 7..=15;

/// What separates the groups of a written-out telephone number, beside the `+` of its
/// international prefix.
const PHONE_SEPARATORS: [char; 5] = [' ', '-', '.', '(', ')'];

/// The mapping a set of serialized objects describes, or `None` when they describe no
/// field at all — nothing was detected, so there is no mapping to report.
fn detect(
    objects: &[::serde_json::Map<String, ::serde_json::Value>],
) -> Option<DetectedProfileObjectType> {
    let mut fields: ::std::collections::HashMap<String, ObjectTypeField> =
        ::std::collections::HashMap::new();
    // KeyName -> the fields feeding it, in path order; a key the standard profile model
    // indexes by can be fed by several members (three email members, four phone ones).
    let mut keys: ::std::collections::BTreeMap<String, Vec<String>> =
        ::std::collections::BTreeMap::new();
    let mut timestamp_format: Option<String> = None;

    for (path, values) in member_values(objects) {
        // A field the model cannot name is not a field a caller could put as part of an
        // object type definition, so it is not reported as one.
        if !is_field_name(&path) {
            continue;
        }
        let target = detected_target(&path, &values);
        if let Some(key_name) = target
            .as_deref()
            .and_then(crate::state::standard_search_key_for_target)
        {
            keys.entry(key_name.to_string()).or_default().push(path.clone());
        }
        // The format reported for the source's last-updated timestamp is the format of
        // the member that timestamp is carried in, and of no other field — a date in any
        // other member is data, not the source's own clock.
        if timestamp_format.is_none() && is_source_last_updated_timestamp(&path) {
            timestamp_format = detected_timestamp_format(&values);
        }
        let field = ObjectTypeField {
            source: Some(format!("{SOURCE_PREFIX}{path}")),
            content_type: Some(detected_content_type(target.as_deref(), &values).to_string()),
            target,
        };
        fields.insert(path, field);
    }

    if fields.is_empty() {
        return None;
    }
    Some(DetectedProfileObjectType {
        source_last_updated_timestamp_format: timestamp_format,
        fields: Some(fields),
        keys: (!keys.is_empty()).then(|| {
            keys.into_iter()
                .map(|(key_name, field_names)| {
                    (
                        key_name,
                        vec![ObjectTypeKey {
                            standard_identifiers: Some(vec![PROFILE_IDENTIFIER.to_string()]),
                            field_names: Some(field_names),
                        }],
                    )
                })
                .collect()
        }),
    })
}

/// Every member the given objects carry, as the path it sits at -> the scalar values
/// observed for it across all of them.
///
/// A nested object is a path into the data rather than a value, so its own members are
/// what the detection sees, under the dotted path an ingest reads them back from. An array
/// and a null are not values a key value or a profile member holds, so a member carrying
/// one contributes none. Walked with an explicit queue rather than by recursion, so the
/// work is bounded by the objects' size and by nothing about their nesting.
fn member_values(
    objects: &[::serde_json::Map<String, ::serde_json::Value>],
) -> ::std::collections::BTreeMap<String, Vec<::serde_json::Value>> {
    let mut collected: ::std::collections::BTreeMap<String, Vec<::serde_json::Value>> =
        ::std::collections::BTreeMap::new();
    let mut pending: ::std::collections::VecDeque<(
        String,
        &::serde_json::Map<String, ::serde_json::Value>,
    )> = objects
        .iter()
        .map(|object| (String::new(), object))
        .collect();
    while let Some((prefix, members)) = pending.pop_front() {
        for (member, value) in members {
            let path = if prefix.is_empty() {
                member.clone()
            } else {
                format!("{prefix}.{member}")
            };
            match value {
                ::serde_json::Value::Object(nested) => pending.push_back((path, nested)),
                ::serde_json::Value::Array(_) | ::serde_json::Value::Null => {}
                scalar => collected.entry(path).or_default().push(scalar.clone()),
            }
        }
    }
    collected
}

/// Whether `path` is a name the model admits for a field of an object type: `fieldName`,
/// `@length` 1..64, `@pattern` ^[a-zA-Z0-9_.-]+$. `@length` counts characters, so a member
/// spelled outside ASCII is measured as it is written.
fn is_field_name(path: &str) -> bool {
    (1..=MAX_FIELD_NAME).contains(&path.chars().count())
        && path
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_.-".contains(character))
}

/// The `Target` of the field at `path`: the member of the standard profile model that path
/// names, or `None` for data the model has no member for.
///
/// The member is named by the path itself — the mapping an ingest reads an object through
/// when its object type defines no fields, where "a member named after a member of the
/// standard profile model is read as that member". Whether the path names one is answered
/// by the one function that writes a target, so the detection and the ingest agree by
/// construction, including on a member whose value an enum has to admit.
fn detected_target(path: &str, values: &[::serde_json::Value]) -> Option<String> {
    let target = format!("{}{path}", crate::state::PROFILE_TARGET_PREFIX);
    let maps = values.iter().filter_map(value_text).any(|text| {
        crate::state::apply_profile_target(&mut Profile::default(), &target, text)
    });
    maps.then_some(target)
}

/// The `FieldContentType` of a detected field.
///
/// A target the standard profile model holds says what the field carries, whatever its
/// values happen to look like in the objects at hand; a field the model has no member for
/// is read off its own values, and text that is nothing more specific is a `STRING`.
fn detected_content_type(target: Option<&str>, values: &[::serde_json::Value]) -> &'static str {
    if let Some(target) = target {
        match crate::state::standard_search_key_for_target(target) {
            Some(crate::state::KEY_PHONE) => return CONTENT_TYPE_PHONE_NUMBER,
            Some(crate::state::KEY_EMAIL) => return CONTENT_TYPE_EMAIL_ADDRESS,
            _ => {}
        }
        if target
            .strip_prefix(crate::state::PROFILE_TARGET_PREFIX)
            .is_some_and(|member| NAME_TARGETS.contains(&member))
        {
            return CONTENT_TYPE_NAME;
        }
    }

    let texts: Vec<String> = values.iter().filter_map(value_text).collect();
    if texts.is_empty() {
        return CONTENT_TYPE_STRING;
    }
    // A value written as a date or an instant is a timestamp, whatever else its digits and
    // separators could be read as.
    if detected_timestamp_format(values).is_some() {
        return CONTENT_TYPE_STRING;
    }
    if texts.iter().all(|text| is_email_address(text)) {
        return CONTENT_TYPE_EMAIL_ADDRESS;
    }
    if texts.iter().all(|text| is_phone_number(text)) {
        return CONTENT_TYPE_PHONE_NUMBER;
    }
    if texts.iter().all(|text| text.parse::<f64>().is_ok()) {
        return CONTENT_TYPE_NUMBER;
    }
    CONTENT_TYPE_STRING
}

/// Whether `path` names the member a reported `SourceLastUpdatedTimestampFormat` is the
/// format of. The name is compared without regard to case, since a source spells its own
/// members as it likes, and against the last segment of the path, which is the member
/// itself wherever in the object it sits.
fn is_source_last_updated_timestamp(path: &str) -> bool {
    path.split('.')
        .next_back()
        .is_some_and(|member| member.eq_ignore_ascii_case(SOURCE_LAST_UPDATED_TIMESTAMP))
}

/// The format of the source's last-updated timestamp as the values of one member spell it:
/// the first pattern every one of them is spelled in, or `None` for a member whose values
/// are not all timestamps.
fn detected_timestamp_format(values: &[::serde_json::Value]) -> Option<String> {
    let texts: Vec<String> = values.iter().filter_map(value_text).collect();
    if texts.is_empty() {
        return None;
    }
    TIMESTAMP_FORMATS
        .into_iter()
        .find(|pattern| {
            texts
                .iter()
                .all(|text| matches_timestamp_pattern(pattern, text))
        })
        .map(str::to_string)
}

/// Whether `text` is spelled exactly as `pattern` spells a timestamp.
///
/// `pattern` is a SimpleDateFormat one: a quoted run is literal text, a letter is one
/// digit of the field it names, and any other character is itself. Each field's digits are
/// read back as a number and held to that field's range, so a value shaped like a date but
/// outside the calendar is not read as one.
fn matches_timestamp_pattern(pattern: &str, text: &str) -> bool {
    let mut written = text.chars();
    let mut spelled = pattern.chars().peekable();
    let mut literal = false;
    while let Some(specifier) = spelled.next() {
        if specifier == '\'' {
            literal = !literal;
            continue;
        }
        if literal || !specifier.is_ascii_alphabetic() {
            if written.next() != Some(specifier) {
                return false;
            }
            continue;
        }
        // One field of the timestamp: every following copy of the same letter is another
        // digit of it.
        let mut digits = String::new();
        loop {
            match written.next() {
                Some(digit) if digit.is_ascii_digit() => digits.push(digit),
                _ => return false,
            }
            if spelled.peek() != Some(&specifier) {
                break;
            }
            spelled.next();
        }
        let Ok(value) = digits.parse::<u32>() else {
            return false;
        };
        if !timestamp_field_range(specifier).contains(&value) {
            return false;
        }
    }
    written.next().is_none()
}

/// The values one field of a timestamp admits, by the SimpleDateFormat letter naming it. A
/// year and a fraction of a second are whatever their digits spell.
fn timestamp_field_range(field: char) -> ::std::ops::RangeInclusive<u32> {
    match field {
        'M' => 1..=12,
        'd' => 1..=31,
        'H' => 0..=23,
        'm' | 's' => 0..=59,
        _ => 0..=u32::MAX,
    }
}

/// Whether `text` is written as an email address: one `@`, something before it, and a
/// domain carrying a label beside its top-level one.
fn is_email_address(text: &str) -> bool {
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    let labels: Vec<&str> = domain.split('.').collect();
    !local.is_empty()
        && !text.contains(char::is_whitespace)
        && !domain.contains('@')
        && labels.len() > 1
        && labels.iter().all(|label| !label.is_empty())
}

/// Whether `text` is written as a telephone number: digits in a count a subscriber number
/// carries, written with an international prefix or in groups — a bare run of digits is a
/// number, and only the writing makes it a telephone one.
fn is_phone_number(text: &str) -> bool {
    let dialled = text.strip_prefix('+');
    let written_out = dialled.is_some() || text.contains(PHONE_SEPARATORS);
    let digits = text.chars().filter(char::is_ascii_digit).count();
    written_out
        && PHONE_DIGITS.contains(&digits)
        && dialled
            .unwrap_or(text)
            .chars()
            .all(|character| character.is_ascii_digit() || PHONE_SEPARATORS.contains(&character))
}

/// The text one JSON scalar carries, as a key value or a profile member holds it: the same
/// reading an ingest gives it, so a value the detection reports a mapping for is a value
/// that mapping carries.
fn value_text(value: &::serde_json::Value) -> Option<String> {
    match value {
        ::serde_json::Value::String(text) => (!text.is_empty()).then(|| text.clone()),
        ::serde_json::Value::Number(number) => Some(number.to_string()),
        ::serde_json::Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// The request is invalid — HTTP 400, the error code a client branches on.
fn bad_request(message: String) -> DetectProfileObjectTypeError {
    DetectProfileObjectTypeErrorModeled::BadRequestException(BadRequestException {
        message: Some(message),
    })
    .into()
}

/// A domain the request names is not stored.
fn not_found(message: String) -> DetectProfileObjectTypeError {
    DetectProfileObjectTypeErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
        message: Some(message),
    })
    .into()
}

/// The store is unreachable — a server fault, not a bad request.
fn unavailable() -> DetectProfileObjectTypeError {
    DetectProfileObjectTypeErrorModeled::InternalServerException(crate::state::store_unavailable())
        .into()
}
