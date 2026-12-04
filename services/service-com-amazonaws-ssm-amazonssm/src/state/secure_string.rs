// SPDX-License-Identifier: CC0-1.0

//! A `SecureString` parameter's value at rest: the KMS ciphertext it is stored as, and
//! which reads may have that ciphertext opened for their caller.
//!
//! A `SecureString`'s value is sealed under the KMS key the put named
//! ([`super::DEFAULT_SECURE_STRING_KEY_ID`] when it named none), and Parameter Store does
//! not hold that key: it asks KMS to seal the value on the way in and to open it on the
//! way out, as the CALLER and through its own service path. The ciphertext is bound to
//! the one parameter it belongs to by the encryption context [`PARAMETER_ARN_CONTEXT_KEY`]
//! naming that parameter's ARN.
//!
//! What this store therefore holds for such a version is the CIPHERTEXT, base64-encoded
//! ([`seal`]) — the plaintext is not written anywhere. Three things follow, and they are
//! the whole of this module:
//!
//! * a read that asks for no decryption reports the stored ciphertext verbatim, so a
//!   caller entitled to list or copy parameters without being entitled to their contents
//!   receives bytes only KMS can open;
//! * a read that asks for decryption has the value opened under that key ([`open`]), so a
//!   caller the key does not permit `kms:Decrypt` is refused rather than answered with
//!   the value;
//! * the decision is made under that encryption context, so a key policy statement scoped
//!   to one parameter's entry admits the read of THAT parameter and leaves the reads of
//!   every other parameter sealed under the same key to the policy's other statements —
//!   which is how one key serves many parameters while each parameter's value stays
//!   readable only by the principals its own statement names.
//!
//! Both the sealing and the authorization decision are the KMS service's OWN
//! ([`kms_store::seal`] / [`kms_store::unseal`], [`kms_store::authorization`]), made
//! against the key material, key policy, caller identity policies and grants that KMS's
//! handlers wrote, so this service and KMS cannot disagree about a key, the ciphertext a
//! read reports is one `kms:Decrypt` opens under the same encryption context, and the
//! refusal a caller sees is the sentence KMS itself words for it.
//!
//! A read that asks for no decryption opens nothing, and neither does a type that is not
//! encrypted at all: "This flag is ignored for String and StringList parameter types"
//! (`smithy_query(query="doc",shape="GetParameterRequest",member="WithDecryption")`).
//!
//! A key's own KEY STATE decides a call its POLICY has already admitted: KMS runs no
//! cryptographic operation under a key that is not usable right now, so a value can neither be
//! sealed nor opened under a key that is disabled or awaiting deletion or key material
//! ([`key_state_refusal`]). The order matters where both would refuse a call: KMS decides
//! whether the principal may USE the key first, so a principal the key does not permit is
//! refused the same way whatever state the key is in and learns nothing about that state from
//! the refusal, while a principal the key does permit is told what about the state refuses the
//! call. A WRITE is decided the same way, because the value is encrypted AS THE CALLER
//! ([`authorize_encrypt`]): a caller the key does not permit `kms:Encrypt` is refused
//! `AccessDeniedException` and no version of the parameter is created. Parameter Store words
//! none of the key-state refusals itself — it RELAYS what its KMS call failed with
//! ([`relayed`]), KMS's own sentence followed by the metadata block an AWS error carries — and
//! reports it as the `InvalidKeyId` both the read and the write model for a key that cannot
//! serve the request.
//!
//! WHICH KEY the value is encrypted under is settled once, by the put: a value is sealed
//! under the key the `KeyId` resolved to AT WRITE TIME and the stored bytes record that key,
//! so a read resolves the key off the CIPHERTEXT ([`sealing_key_identifier`]) rather than off
//! the identifier again. A `KeyId` naming an alias therefore keeps reading back after the
//! alias is moved to another key, each version under the key that encrypted it.
//!
//! A key that performs no symmetric encryption at all — an asymmetric key, an HMAC key —
//! holds no such value: that is a property of the identifier the request supplied, so the put
//! is refused with the client-side `InvalidKeyId` this service words for it
//! ([`UNUSABLE_KEY_SPEC_MESSAGE`]) and nothing is stored.
//!
//! An Amazon Web Services managed key — the one [`super::DEFAULT_SECURE_STRING_KEY_ID`]
//! names — carries a policy AWS manages for the service that owns it, so a caller needs
//! no grant of its own on it; its value is still sealed and opened under it like any
//! other.
//!
//! The same questions, in the same order, are asked of a retrieval ANOTHER service makes on a
//! workload's behalf, as a role of the caller's account rather than for a caller of this
//! service ([`may_open_as_role`], used by [`super::parameter_retrieval`]): the key's policy
//! together with the documents in force on that role, and then the key's state.

pub mod envelope;

use std::collections::HashMap;

use ::service_com_amazonaws_kms_trentservice::state as kms_store;

/// The encryption-context entry a `SecureString`'s ciphertext is bound to: the parameter's
/// own Amazon Resource Name, under this entry name.
pub const PARAMETER_ARN_CONTEXT_KEY: &str = "PARAMETER_ARN";

/// The KMS operation a read that reports a decrypted `SecureString` performs on the key.
const DECRYPT_OPERATION: &str = "Decrypt";

/// The KMS operation a write that stores a `SecureString` performs on the key: the value is
/// encrypted under the named key AS THE CALLER, so the caller's own permission on that key
/// is what the write turns on.
const ENCRYPT_OPERATION: &str = "Encrypt";

/// The service name KMS's own error metadata carries, which is the service a relayed KMS
/// refusal names.
const KMS_SERVICE_NAME: &str = "AWSKMS";

/// The status a KMS client error is answered with, which the relayed metadata block
/// states.
const KMS_REFUSAL_STATUS: u16 = 400;

/// The error code KMS refuses a cryptographic operation on a DISABLED key under.
const DISABLED_EXCEPTION: &str = "DisabledException";

/// The error code KMS refuses a cryptographic operation under for every other key state
/// it cannot run in — a key awaiting deletion or awaiting imported key material.
const INVALID_STATE_EXCEPTION: &str = "KMSInvalidStateException";

/// A refusal KMS answered, as the caller of Parameter Store sees it: this service words
/// none of these refusals itself, it RELAYS what its KMS call failed with, so the message
/// is KMS's own sentence followed by the metadata block an AWS error carries — the service
/// that refused, the status its class is answered with, the error code it was stated
/// under, and the id of the request it answered.
///
/// The request id is the only per-call field: KMS mints one per call, so it is drawn from
/// this emulator's one request-id mint rather than taken from anything the caller sent.
fn relayed(message: &str, code: &str) -> String {
    format!(
        "{message} (Service: {KMS_SERVICE_NAME}; Status Code: {KMS_REFUSAL_STATUS}; \
         Error Code: {code}; Request ID: {}; Proxy: null)",
        ::service_common::query_error_envelope::new_request_id()
    )
}

/// Why `key` cannot run the cryptographic operation this call needs of it right now, as
/// the refusal to relay; `None` when the key's state lets it run.
///
/// A KMS key serves a cryptographic operation only in a key state that permits one
/// ([`kms_store::Cmk::is_usable`]), and which refusal says so is the key state itself: a
/// key that is merely disabled is KMS's own `DisabledException`, and every other state
/// outside a usable one is its `KMSInvalidStateException`. Both carry the sentence KMS
/// words for the state ([`kms_store::invalid_state_message`]), so a key suspended as a
/// kill switch refuses every value sealed under it in KMS's own words rather than in a
/// second copy of them here.
fn key_state_refusal(key: &kms_store::Cmk) -> Option<String> {
    if key.is_usable() {
        return None;
    }
    let code = if key.reported_key_state() == kms_store::KEY_STATE_DISABLED {
        DISABLED_EXCEPTION
    } else {
        INVALID_STATE_EXCEPTION
    };
    Some(relayed(&kms_store::invalid_state_message(key), code))
}

/// One stored value a read was asked to report decrypted: the ciphertext as the store
/// holds it, the parameter it is bound to, and the key it is sealed under.
#[derive(Debug, Clone)]
pub struct SealedValue {
    /// The parameter's ARN, which is the value of [`PARAMETER_ARN_CONTEXT_KEY`].
    pub parameter_arn: String,
    /// The `KeyId` the version was stored under, in any form KMS accepts.
    pub key_id: String,
    /// The version's stored value: the base64 ciphertext [`seal`] produced.
    pub stored: String,
}

/// The value reporting `version` of `record` has to open, or `None` when it has none: a
/// read that did not ask for decryption, and a version of a type that is not encrypted,
/// each report the stored value without opening anything.
pub fn value_to_open(
    with_decryption: Option<bool>,
    record: &super::ParameterRecord,
    version: &super::ParameterVersionRecord,
) -> Option<SealedValue> {
    if !with_decryption.unwrap_or(false) || version.type_ != super::TYPE_SECURE_STRING {
        return None;
    }
    Some(SealedValue {
        parameter_arn: record.arn(),
        key_id: version
            .key_id
            .clone()
            .unwrap_or_else(|| super::DEFAULT_SECURE_STRING_KEY_ID.to_string()),
        stored: version.value.clone(),
    })
}

/// Why a put cannot store a `SecureString`, named by the modelled error that reports it.
#[derive(Debug)]
pub enum SealRefusal {
    /// The key is there and its policy does not permit this caller the encrypt:
    /// `AccessDeniedException`. Carries the sentence KMS words for the refusal.
    Denied(String),
    /// The `KeyId` names no key this endpoint holds, so there is no key to encrypt the
    /// value under: `InvalidKeyId`. Carries KMS's own sentence for the identifier.
    UnknownKey(String),
    /// The key is there and its key state runs no cryptographic operation, so nothing can
    /// seal the value under it: `InvalidKeyId` too, the one refusal both the read and the
    /// write model for a key that cannot serve the request. Carries the refusal KMS
    /// answered, relayed ([`key_state_refusal`]).
    UnusableKey(String),
    /// The key is there and is not a key this kind of value can be encrypted under at all
    /// — an asymmetric or an HMAC key, which performs no symmetric encryption:
    /// `InvalidKeyId`, in the service's own fixed sentence
    /// ([`UNUSABLE_KEY_SPEC_MESSAGE`]).
    UnusableKeySpec,
    /// The key is there and the value still could not be sealed under it, which nothing
    /// about the request explains: a server fault.
    Unavailable(String),
}

/// How Parameter Store refuses a `KeyId` naming a key that performs NO symmetric
/// encryption — an asymmetric key or an HMAC key.
///
/// A value is encrypted under a symmetric encryption key, so a key of any other kind cannot
/// hold a `SecureString` at all. That is a property of the identifier the request supplied
/// and so a CLIENT-side refusal, which this service words itself rather than relaying: the
/// sentence is fixed and echoes nothing of the request.
pub const UNUSABLE_KEY_SPEC_MESSAGE: &str = "Invalid keyId.";

/// Seal `plaintext` under the key `key_id` names, bound to `parameter_arn`, and report it
/// in the form the store holds and a read reports: the ciphertext, base64-encoded.
///
/// Reaches no state of THIS service, so a handler calls it with its own store guard
/// released — the stores this consults (KMS's, and through it STS's and IAM's) are never
/// read while this service's guard is held.
///
/// `region` is the Region the request was signed for, which is where the key is resolved:
/// a parameter and the key it is sealed under live at the same endpoint.
///
/// `envelope_encrypted` says which FORM the stored value takes: a value small enough for
/// one KMS cryptographic operation is the ciphertext KMS answered, and an advanced
/// parameter's larger value is the envelope that carries its own data key wrapped for the
/// key ([`envelope`]). Either form records the key that sealed it, so a read opens it under
/// that key and never under whatever the identifier resolves to later.
pub fn seal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    key_id: &str,
    parameter_arn: &str,
    plaintext: &str,
    envelope_encrypted: bool,
) -> Result<String, SealRefusal> {
    let Some(kms) = kms_store::service_state(engine) else {
        return Err(SealRefusal::Unavailable(
            "no KMS service is mounted beside Systems Manager, so a SecureString cannot be \
             encrypted"
                .to_string(),
        ));
    };
    // The caller is resolved before the KMS store is locked, because resolving it reads
    // the STS and IAM stores.
    let caller = kms_store::authorization::caller(engine, ctx);
    let mut store = kms.lock();
    // A predefined Amazon Web Services alias "has no key ID" until the first call that
    // asks for one, which is what a put naming no `KeyId` — and so falling back to the
    // Amazon Web Services managed key of this service — does.
    if !matches!(store.resolve(region, key_id), kms_store::KeyRef::Found(_)) {
        if let Some(alias_name) = kms_store::alias_named_by(region, key_id) {
            store.associate_predefined_aws_alias(region, &alias_name);
        }
    }
    let kms_store::KeyRef::Found(key) = store.resolve(region, key_id) else {
        return Err(SealRefusal::UnknownKey(kms_store::key_not_found_message(
            region, key_id,
        )));
    };
    // The encrypt is performed AS THE CALLER, so the key's POLICY decides the write the way
    // it decides a read: a principal the key does not permit the encrypt is refused and no
    // version of the parameter is created.
    authorize_encrypt(&caller, &store, region, key, parameter_arn)?;
    // The key's own key state decides the call before its material is reached: a key KMS
    // would run no `GenerateDataKey`/`Encrypt` under seals nothing here either, so the put
    // is refused rather than storing a value the key cannot open again.
    if let Some(refusal) = key_state_refusal(key) {
        return Err(SealRefusal::UnusableKey(refusal));
    }
    // And a key that performs no symmetric encryption at all cannot hold such a value
    // whatever its state: that is what the supplied identifier NAMED, so the refusal is the
    // client-side one this service words for it.
    if !key.is_symmetric_encryption() {
        return Err(SealRefusal::UnusableKeySpec);
    }
    let context = context(parameter_arn);
    let sealed = if envelope_encrypted {
        envelope_sealed(key, &context, plaintext)
    } else {
        kms_store::seal(key, plaintext.as_bytes(), Some(&context))
    };
    let blob = sealed.ok_or_else(|| {
        SealRefusal::Unavailable(format!(
            "the value could not be encrypted under {}",
            key.arn
        ))
    })?;
    Ok(::aws_smithy_types::base64::encode(&blob))
}

/// Whether `key`'s policy and the documents in force on `caller` permit it the encrypt of
/// the value of the parameter `parameter_arn` names, under the encryption context that
/// value is bound to.
fn authorize_encrypt(
    caller: &kms_store::authorization::Caller,
    store: &kms_store::ComAmazonawsKmsTrentserviceState,
    region: &str,
    key: &kms_store::Cmk,
    parameter_arn: &str,
) -> Result<(), SealRefusal> {
    authorized_use(
        caller,
        store,
        region,
        key,
        ENCRYPT_OPERATION,
        parameter_arn,
    )
    .map_err(SealRefusal::Denied)
}

/// `plaintext` as the ENVELOPE an advanced parameter's value is stored as: a data key of
/// this message's own, wrapped for `key` by the key service, carrying the value encrypted
/// under that data key ([`envelope`]).
fn envelope_sealed(
    key: &kms_store::Cmk,
    context: &HashMap<String, String>,
    plaintext: &str,
) -> Option<Vec<u8>> {
    let data_key = envelope::new_data_key()?;
    let wrapped = kms_store::seal(key, &data_key, Some(context))?;
    envelope::seal(
        &data_key,
        &envelope::WrappedDataKey {
            provider_info: key.arn.clone(),
            encrypted: wrapped,
        },
        context,
        plaintext.as_bytes(),
    )
}

/// Why a read cannot report a value decrypted, named by the modelled error that reports
/// it.
#[derive(Debug)]
pub enum OpenRefusal {
    /// The parameter's key does not permit this caller the decrypt:
    /// `AccessDeniedException`. Carries the sentence KMS words for the refusal.
    Denied(String),
    /// The value cannot be opened under the key the version names at all — the identifier
    /// resolves to no key at this endpoint any more, the key's key state runs no
    /// cryptographic operation ([`key_state_refusal`]), or the stored ciphertext is not one
    /// that key sealed for this parameter: `InvalidKeyId`.
    Key(String),
}

/// Open every value in `values`, under the key each one is sealed under and as this
/// request's caller, and report the plaintexts by the position each value sits at in the
/// answer the read is building.
///
/// Every value a read reports has to be opened before the answer is served, so the first
/// refusal is the whole read's.
///
/// `region` is the Region the request was signed for, which is where the keys the
/// parameters name are resolved: a parameter and the key it is sealed under live at the
/// same endpoint.
///
/// Reaches no state of THIS service, so a handler calls it with its own store guard
/// released — the stores this consults (KMS's, and through it STS's and IAM's) are never
/// read while this service's guard is held.
pub fn open<Eng>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    values: &[(usize, SealedValue)],
) -> Result<Vec<(usize, String)>, OpenRefusal>
where
    Eng: Send + Sync + 'static,
{
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let Some(kms) = kms_store::service_state(engine) else {
        return Err(OpenRefusal::Key(NO_KMS_MOUNTED.to_string()));
    };
    // The caller is resolved before the KMS store is locked, because resolving it reads
    // the STS and IAM stores.
    let caller = kms_store::authorization::caller(engine, ctx);
    let store = kms.lock();
    let mut opened = Vec::with_capacity(values.len());
    for (at, value) in values {
        let key = resolved_key(&store, region, value)?;
        // The key's POLICY decides the read before its STATE: KMS tells a principal the key
        // does not permit nothing about the key's state (see the module docs).
        authorize_decrypt(&caller, &store, region, key, value)?;
        usable(key)?;
        opened.push((*at, plaintext_of(key, value)?));
    }
    Ok(opened)
}

/// The ROLE another AWS service opens a value AS, for a retrieval it performs on a
/// workload's behalf rather than for a caller of this service
/// ([`super::parameter_retrieval`]).
#[derive(Debug, Clone, Copy)]
pub struct OpeningRole<'a> {
    /// The IAM role whose identity-based documents are in force on the decrypt, and which a
    /// key policy grants it by naming.
    pub role_arn: &'a str,
    /// The ARN a refusal NAMES as the principal: the session the retrieving service assumed
    /// that role in, which is what AWS reports for a call made under one. `None` names the
    /// role itself.
    pub session_arn: Option<&'a str>,
}

/// Whether `value` could be opened for `role` right now, without opening it.
///
/// The two halves a decrypt turns on, in the order KMS takes them: the key's POLICY together
/// with the documents in force on the role, and then the key's own KEY STATE, which runs no
/// cryptographic operation for anybody. A role the key does not permit is therefore refused
/// the same way whatever state the key is in, and learns nothing about that state from the
/// refusal; a role the key DOES permit is told what about the state refuses the retrieval. A
/// retrieval made as NO role (`None`) states no principal for a policy to be read against, so
/// it is decided on the key state alone — the same rule every other gate over a role's
/// documents in this tree keeps.
///
/// What this answers is whether the value a workload is to be given could be produced at
/// all, which is what decides whether that workload starts; the VALUE itself is read through
/// this service's own `GetParameter` ([`open`] is what opens one).
///
/// Reaches no state of THIS service, and takes IAM's store lock before KMS's, so a caller
/// reaches it with no guard of its own held.
pub fn may_open_as_role<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    role: Option<OpeningRole<'_>>,
    value: &SealedValue,
) -> Result<(), OpenRefusal> {
    let Some(kms) = kms_store::service_state(engine) else {
        return Err(OpenRefusal::Key(NO_KMS_MOUNTED.to_string()));
    };
    // The role's own documents are read through KMS's reading of a role principal, before
    // that service's store is locked: reading them takes IAM's lock.
    let caller = role.map(|role| {
        let mut caller = kms_store::authorization::role_caller(engine, role.role_arn);
        if let Some(session_arn) = role.session_arn {
            // A key policy may name either spelling of the principal, and a refusal names
            // the session the role was assumed in.
            caller.principals.push(session_arn.to_string());
            caller.arn = session_arn.to_string();
        }
        caller
    });
    let store = kms.lock();
    let key = resolved_key(&store, region, value)?;
    if let Some(caller) = &caller {
        authorize_decrypt(caller, &store, region, key, value)?;
    }
    usable(key)
}

/// The key `value` is sealed under, when the identifier it was stored under still resolves to
/// a key of this endpoint.
///
/// The key is the one the CIPHERTEXT records ([`sealing_key_identifier`]) and not the one the
/// version's `KeyId` resolves to now: a value is encrypted under the key its own put named at
/// the time, and the ciphertext records that key, so a `KeyId` that named an ALIAS keeps
/// opening under the key the alias named then even after the alias is moved to another key.
/// The stored identifier answers only for a ciphertext that records none.
fn resolved_key<'store>(
    store: &'store kms_store::ComAmazonawsKmsTrentserviceState,
    region: &str,
    value: &SealedValue,
) -> Result<&'store kms_store::Cmk, OpenRefusal> {
    let identifier = sealing_key_identifier(&value.stored).unwrap_or_else(|| value.key_id.clone());
    match store.resolve(region, &identifier) {
        kms_store::KeyRef::Found(key) => Ok(key),
        // An identifier whose account segment is not an account id is refused for
        // want of permission before any key is looked up, so the value cannot be
        // opened under it at all.
        kms_store::KeyRef::UnauthorizedAccount => Err(OpenRefusal::Denied(
            kms_store::unauthorized_account_message(DECRYPT_OPERATION),
        )),
        // The key the value was sealed under is no longer there, so nothing can open
        // the ciphertext this read would have to report.
        kms_store::KeyRef::NotFound | kms_store::KeyRef::MalformedArn => Err(OpenRefusal::Key(
            kms_store::key_not_found_message(region, &value.key_id),
        )),
    }
}

/// The key the STORED value itself records as having sealed it, and `None` for stored bytes
/// that record none.
///
/// Both forms a `SecureString` is stored in name their own key: the ciphertext a KMS
/// cryptographic operation answered carries the key that sealed it, and an advanced
/// parameter's envelope names the key its data key was wrapped for ([`envelope`]).
fn sealing_key_identifier(stored: &str) -> Option<String> {
    let bytes = ::aws_smithy_types::base64::decode(stored).ok()?;
    if let Some(envelope) = envelope::parse(&bytes) {
        return Some(envelope.wrapped_data_key().provider_info.clone());
    }
    kms_store::parse_envelope(&bytes).map(|parsed| parsed.key_id)
}

/// Whether `key`'s own key state lets KMS run the decrypt: a key KMS runs no cryptographic
/// operation under opens nothing here either, so a key suspended as a kill switch refuses
/// every value sealed under it instead of the plaintext being served.
fn usable(key: &kms_store::Cmk) -> Result<(), OpenRefusal> {
    match key_state_refusal(key) {
        Some(refusal) => Err(OpenRefusal::Key(refusal)),
        None => Ok(()),
    }
}

/// Whether `key`'s policy and the documents in force on `caller` permit it the decrypt of
/// `value`, under the encryption context that value is bound to.
fn authorize_decrypt(
    caller: &kms_store::authorization::Caller,
    store: &kms_store::ComAmazonawsKmsTrentserviceState,
    region: &str,
    key: &kms_store::Cmk,
    value: &SealedValue,
) -> Result<(), OpenRefusal> {
    authorized_use(
        caller,
        store,
        region,
        key,
        DECRYPT_OPERATION,
        &value.parameter_arn,
    )
    .map_err(OpenRefusal::Denied)
}

/// Whether `key`'s policy and the documents in force on `caller` permit it `operation` on
/// the value of the parameter `parameter_arn` names, under the encryption context that
/// value is bound to.
///
/// The ONE place the decision both directions turn on is made, so the write and the read
/// cannot ask it differently: the operation is performed on the caller's behalf THROUGH this
/// service, so a key policy confining the key to this service's path to it governs either
/// direction, and the context is the one binding the value to its own parameter.
///
/// An Amazon Web Services managed key's policy is AWS's own, managed for the service that
/// owns the key, so a caller needs no grant of its own on it.
fn authorized_use(
    caller: &kms_store::authorization::Caller,
    store: &kms_store::ComAmazonawsKmsTrentserviceState,
    region: &str,
    key: &kms_store::Cmk,
    operation: &str,
    parameter_arn: &str,
) -> Result<(), String> {
    if key.key_manager != kms_store::KEY_MANAGER_CUSTOMER {
        return Ok(());
    }
    kms_store::authorization::authorize_use(
        caller,
        store,
        region,
        key,
        kms_store::authorization::RequestedUse::through_service(operation, &via_service(region)),
        Some(&context(parameter_arn)),
        None,
    )
}

/// The plaintext `key` opens `value` into.
///
/// The ciphertext opens only under the key that sealed it and the encryption context it was
/// bound to, so a value whose key has been rotated past its material, or whose stored bytes
/// are not that key's envelope, has no plaintext to report rather than one being invented.
fn plaintext_of(key: &kms_store::Cmk, value: &SealedValue) -> Result<String, OpenRefusal> {
    let context = context(&value.parameter_arn);
    ::aws_smithy_types::base64::decode(&value.stored)
        .ok()
        .as_deref()
        .and_then(|bytes| opened_bytes(key, bytes, &context))
        .and_then(|opened| String::from_utf8(opened).ok())
        .ok_or_else(|| {
            OpenRefusal::Key(format!(
                "the value of {} is not a ciphertext {} opens",
                value.parameter_arn, key.arn
            ))
        })
}

/// `bytes` opened under `key` and `context`, whichever of the two forms a stored value takes.
///
/// An advanced parameter's value is the envelope that carries its own data key: the data key
/// is opened under the key it was wrapped for, and the content under that data key. Every
/// other value is the ciphertext one KMS cryptographic operation answered, opened under the
/// key directly. Which form the bytes are is read off the bytes, so a parameter that held
/// versions of both forms reads every one of them back.
fn opened_bytes(
    key: &kms_store::Cmk,
    bytes: &[u8],
    context: &HashMap<String, String>,
) -> Option<Vec<u8>> {
    if let Some(parsed) = envelope::parse(bytes) {
        let wrapped = kms_store::parse_envelope(&parsed.wrapped_data_key().encrypted)?;
        let data_key = kms_store::unseal(key, &wrapped, Some(context))?.plaintext;
        let data_key: [u8; envelope::DATA_KEY_LEN] = data_key.try_into().ok()?;
        return parsed.open(&data_key, context);
    }
    let direct = kms_store::parse_envelope(bytes)?;
    Some(kms_store::unseal(key, &direct, Some(context))?.plaintext)
}

/// What a decrypt answers on an engine carrying no KMS service: there is no key service to
/// open a value under.
const NO_KMS_MOUNTED: &str =
    "no KMS service is mounted beside Systems Manager, so a SecureString cannot be decrypted";

/// The encryption context a value of the parameter `parameter_arn` names is bound to.
fn context(parameter_arn: &str) -> HashMap<String, String> {
    HashMap::from([(
        PARAMETER_ARN_CONTEXT_KEY.to_string(),
        parameter_arn.to_string(),
    )])
}

/// The value of the `kms:ViaService` condition key for a cryptographic operation this
/// service performs on a caller's behalf: this service's regional endpoint name, which is
/// what a key policy confining a key to Parameter Store's use of it names.
fn via_service(region: &str) -> String {
    format!("{}.{region}.amazonaws.com", super::ARN_SERVICE)
}
