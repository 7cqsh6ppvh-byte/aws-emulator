// SPDX-License-Identifier: CC0-1.0

//! This service as the OBJECT STORE a guest's own program reaches
//! ([`::service_common::guest_object_store`]).
//!
//! A program inside a machine moves objects — an instance's user data writing what it found out
//! about itself, a container's entry point shipping what it produced — and the component that
//! performs such a program is the one that owns the machine, not this one. It cannot reach this
//! crate (an object store is reached by services that this service's own hops already reach, so a
//! crate dependency the other way would be a cycle), and the program is performed when the CLOCK
//! brings the machine up, with no request of its own to call this service through.
//!
//! So this service records ITSELF in the engine's register of object stores — planted by every
//! call that reaches this service's own store ([`record_as_the_guest_object_store`], called from
//! [`service_state`]), since there is no request of this service to hang the record on and a
//! guest can only write into a bucket some call of this service created. The call a guest's
//! program makes is then performed here, over this store: the same writer `PutObject` records an
//! object through
//! ([`ComAmazonawsS3Amazons3State::put_object`]), under the same whole-store budgets, with the
//! bucket's own default encryption ([`written_object_encryption`]) — and the same reader a
//! `GetObject` answers from. Nothing is minted here and no second copy of an object is kept, so
//! the object a boot program wrote is the object a client's own `GetObject` reads.
//!
//! What this does NOT do is decide WHO may make the call: the register carries no credential, and
//! the component performing the program weighs the permissions in force on the identity it runs
//! under before it asks. What it DOES answer is the refusal this service words for a call it
//! would not perform — a bucket it does not hold, a key it holds nothing at, one of its own
//! ceilings — so the program reports this service's own code and sentence rather than one
//! invented where the program ran.

use super::*;

/// The name this service is recorded under, and nothing else: the register keys one entry per
/// owner, so mounting this service twice records one store rather than two.
const OWNER: &str = "com.amazonaws.s3";

/// Record this service as the object store a guest's own program reaches on `engine`.
///
/// Planted by every call that reaches this service's own store
/// ([`service_state`]), for the reason the module docs give: the program is performed when the
/// clock brings a machine up, so there is no request of this service to hang the record on, and
/// a guest can only write into a bucket some call of this service created. Planted ONCE per
/// engine — the record answers for the one bucket map of that engine, so a later call has
/// nothing to add.
///
/// An engine that vends no such register — one this emulator did not build — records nothing,
/// and a guest's program on it then reaches no object store at all rather than one that answers
/// out of nowhere.
pub fn record_as_the_guest_object_store<Eng: Send + Sync + 'static>(engine: &Eng) {
    let Some(register) = ::service_common::guest_object_store::GuestObjectStores::of(engine) else {
        return;
    };
    if register.is_registered() {
        return;
    }
    // The store handle is taken straight off the shared engine rather than through
    // [`service_state`], which is what calls this: the accessor would call it again.
    let Some(shared) = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()
    else {
        return;
    };
    register.registering(::std::sync::Arc::new(GuestObjectCalls {
        state: shared.state::<ComAmazonawsS3Amazons3State>(),
    }));
}

/// This service's own store, as the register calls it.
struct GuestObjectCalls {
    /// The bucket map of this same engine: the store every operation of this service reads and
    /// writes, so a guest's program and a client's own call cannot see two different objects.
    state: ::engine::ServiceState<ComAmazonawsS3Amazons3State>,
}

/// Names the owner it answers for and nothing of the store's contents, so no object and no
/// policy document can reach a log through a debug form of this type.
impl ::std::fmt::Debug for GuestObjectCalls {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("GuestObjectCalls")
            .field("owner", &OWNER)
            .finish_non_exhaustive()
    }
}

impl ::service_common::guest_object_store::GuestObjectStore for GuestObjectCalls {
    fn put(
        &self,
        address: &::service_common::aws_s3_cli::ObjectAddress,
        contents: &[u8],
        content_type: Option<&str>,
    ) -> Result<
        ::service_common::guest_object_store::HeldObject,
        ::service_common::guest_object_store::ObjectCallRefused,
    > {
        let mut store = self.state.lock();
        // Every object of a bucket carries that bucket's own default encryption, whoever wrote
        // it, which is what the one reading of that rule settles.
        let encryption = written_object_encryption(&store, &address.bucket, None);
        let mut object = Object::stored(contents.to_vec(), content_type.map(str::to_string));
        object.encryption = encryption;
        let held = ::service_common::guest_object_store::HeldObject {
            length: object.body.len(),
            content_type: object.content_type.clone(),
            etag: object.etag.clone(),
        };
        match store.put_object(&address.bucket, &address.key, object) {
            Some(ObjectWrite::Created | ObjectWrite::Replaced) => Ok(held),
            // One of this store's own ceilings refused the write, so no object was recorded: the
            // caller is told the condition this service answers such a write with rather than an
            // entity tag for bytes nothing holds.
            Some(_) => Err(::service_common::guest_object_store::ObjectCallRefused::new(
                SERVICE_UNAVAILABLE_CODE,
                SERVICE_UNAVAILABLE_MESSAGE,
            )),
            None => Err(no_such_bucket(&address.bucket)),
        }
    }

    fn get(
        &self,
        address: &::service_common::aws_s3_cli::ObjectAddress,
    ) -> Result<
        ::service_common::guest_object_store::ReadObject,
        ::service_common::guest_object_store::ObjectCallRefused,
    > {
        let store = self.state.lock();
        let bucket = store
            .bucket(&address.bucket)
            .ok_or_else(|| no_such_bucket(&address.bucket))?;
        let object = bucket.object(&address.key).ok_or_else(no_such_key)?;
        // The read hands the object's bytes to the caller's own program as one buffer, so an
        // object larger than this process holds as one ([`StoredBytes::read_whole`]) is refused
        // with the condition this service states for a request it cannot handle, rather than
        // attempted.
        let Some(contents) = object.body.read_whole() else {
            return Err(::service_common::guest_object_store::ObjectCallRefused::new(
                SERVICE_UNAVAILABLE_CODE,
                SERVICE_UNAVAILABLE_MESSAGE,
            ));
        };
        Ok(::service_common::guest_object_store::ReadObject {
            contents,
            held: ::service_common::guest_object_store::HeldObject {
                length: object.body.len(),
                content_type: object.content_type.clone(),
                etag: object.etag.clone(),
            },
        })
    }

    fn head(
        &self,
        address: &::service_common::aws_s3_cli::ObjectAddress,
    ) -> Result<
        ::service_common::guest_object_store::HeldObject,
        ::service_common::guest_object_store::ObjectCallRefused,
    > {
        let store = self.state.lock();
        let bucket = store
            .bucket(&address.bucket)
            .ok_or_else(|| no_such_bucket(&address.bucket))?;
        let object = bucket.object(&address.key).ok_or_else(no_such_key)?;
        Ok(::service_common::guest_object_store::HeldObject {
            length: object.body.len(),
            content_type: object.content_type.clone(),
            etag: object.etag.clone(),
        })
    }

    fn delete(
        &self,
        address: &::service_common::aws_s3_cli::ObjectAddress,
    ) -> Result<(), ::service_common::guest_object_store::ObjectCallRefused> {
        let mut store = self.state.lock();
        match store.remove_object(&address.bucket, &address.key) {
            // A delete marker this store had no room for is a delete that did not happen.
            Some(ObjectDeletion::TotalVersionCountReached) => {
                Err(::service_common::guest_object_store::ObjectCallRefused::new(
                    SERVICE_UNAVAILABLE_CODE,
                    SERVICE_UNAVAILABLE_MESSAGE,
                ))
            }
            // "If there isn't a null version, Amazon S3 does not remove anything" — a delete of a
            // key the bucket holds nothing at still succeeds.
            Some(_) => Ok(()),
            None => Err(no_such_bucket(&address.bucket)),
        }
    }

    fn bucket_policy(&self, bucket: &str) -> Option<String> {
        self.state.lock().bucket(bucket)?.policy.clone()
    }
}

/// The refusal this service answers a call naming a bucket it does not hold, in that surface's
/// own words ([`no_such_bucket_message`]).
fn no_such_bucket(bucket: &str) -> ::service_common::guest_object_store::ObjectCallRefused {
    ::service_common::guest_object_store::ObjectCallRefused::new(
        NO_SUCH_BUCKET_CODE,
        no_such_bucket_message(bucket),
    )
}

/// The refusal it answers a read of a key the bucket holds no current object at.
fn no_such_key() -> ::service_common::guest_object_store::ObjectCallRefused {
    ::service_common::guest_object_store::ObjectCallRefused::new(
        NO_SUCH_KEY_CODE,
        NO_SUCH_KEY_MESSAGE,
    )
}
