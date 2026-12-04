// SPDX-License-Identifier: CC0-1.0

//! The account's OBJECT STORE as a component that cannot reach it asks for one object, and the
//! service that owns objects answers.
//!
//! A guest's own program moves objects: an instance's user data writes what the machine found out
//! about itself into a bucket, a container's entry point ships what it produced, and a client that
//! waits for that object is waiting for the program to make an ordinary `s3:PutObject`. The
//! program is performed by the component that OWNS the machine, which is not the component that
//! owns objects — and such a program is performed when the CLOCK brings the machine up, with no
//! request of its own to reach the rest of this emulator through.
//!
//! This register closes that gap, exactly as the sibling register of firewall-endpoint verdicts
//! does for a packet one guest's program sends ([`crate::firewall_endpoint_packets`]): the service
//! that owns objects records how one object is read and written when it is mounted on the engine,
//! and whatever performs a program asks the register for the call. Nothing is duplicated and
//! nothing goes stale: the object a program writes is written into the very store that service's
//! own `GetObject` answers from, under that store's own budgets and with that bucket's own default
//! encryption, and a call it refuses carries the code and the sentence that service words for it.
//!
//! Engine-scoped, like every other store two services on either side of a hand-off share: the
//! store one service registered is the one another asks, and two engines in one process share
//! nothing. An engine with no object store registered — one no such service was mounted on —
//! answers no object call at all, which is the position every guest program was in before this
//! register existed.
//!
//! WHO the call is made by is NOT this register's question: it carries no credential and judges no
//! permission. The component that performs the program decides, from the identity that program
//! runs under, whether the call is allowed at all ([`crate::s3_object_authorization`] states that
//! rule) and asks here only for a call it has admitted — so the two halves stay where they belong,
//! and the register cannot be used to make a call nobody was authorized for.
//!
//! LOCK ORDER: this register is taken LAST and released before the registered store is called. The
//! call itself takes the owning service's own store, so a caller must ask with no guard of ITS own
//! store held where it can — the guest-boot path of the service that owns instances holds its own
//! and nothing else takes that one, which is the one order in this process.

use std::sync::Arc;

use crate::aws_s3_cli::ObjectAddress;

/// What the object store answered about a call it REFUSED: the code and the sentence the service
/// that owns objects words for it, so the caller reports the refusal in that service's own words
/// rather than inventing one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectCallRefused {
    /// The error code, as that service answers it (`NoSuchBucket`).
    pub code: String,
    /// The sentence it carries.
    pub message: String,
}

impl ObjectCallRefused {
    /// A refusal carrying `code` and `message`.
    #[must_use]
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.to_string(),
            message: message.to_string(),
        }
    }
}

/// The ARN of the object `address` names, which is what a statement about one object
/// (`arn:aws:s3:::<bucket>/<key pattern>`) is written over.
///
/// Amazon S3's object ARN names neither a Region nor an account — "because Amazon S3 bucket
/// names are global, you don't need to specify the account ID or the Region" (IAM User Guide,
/// *Actions, resources, and condition keys for Amazon S3*) — so the two fields are empty. Here
/// rather than in that service's own crate because the component that DECIDES a guest's object
/// call cannot reach that crate (see this module's header), and a resource ARN a decision is
/// taken over must not be spelled twice.
#[must_use]
pub fn object_arn(address: &ObjectAddress) -> String {
    format!("arn:aws:s3:::{}/{}", address.bucket, address.key)
}

/// What the store holds ABOUT one object: the members a read of it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldObject {
    /// How many bytes the object holds, which a read answers whether or not it carried them.
    pub length: usize,
    /// The media type it is stored under, and `None` for an object stored without one.
    pub content_type: Option<String>,
    /// The entity tag the store recorded for it.
    pub etag: String,
}

/// One object READ: what the store holds about it, and the bytes themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadObject {
    /// The object's own bytes.
    pub contents: Vec<u8>,
    /// What the store holds about it.
    pub held: HeldObject,
}

/// The service that owns objects, as the components performing a guest's program reach it.
///
/// One implementation per engine: the service that holds the buckets, their objects and their
/// policies. Every method answers either what the store did or the refusal that store words for
/// what it would not do — never a success for a write it did not make.
pub trait GuestObjectStore: Send + Sync + 'static {
    /// Store `contents` as the object `address` names, answering what the store then holds about
    /// it.
    fn put(
        &self,
        address: &ObjectAddress,
        contents: &[u8],
        content_type: Option<&str>,
    ) -> Result<HeldObject, ObjectCallRefused>;

    /// Read the object `address` names: its bytes, and what the store holds about it.
    fn get(&self, address: &ObjectAddress) -> Result<ReadObject, ObjectCallRefused>;

    /// What the store holds about the object `address` names, reading none of its bytes.
    fn head(&self, address: &ObjectAddress) -> Result<HeldObject, ObjectCallRefused>;

    /// Delete the object `address` names.
    fn delete(&self, address: &ObjectAddress) -> Result<(), ObjectCallRefused>;

    /// The policy document in force on the bucket named `bucket`, as the store holds it right
    /// now — `None` for a bucket carrying none and for a name the store holds no bucket under.
    fn bucket_policy(&self, bucket: &str) -> Option<String>;
}

/// One engine's registered object store.
#[derive(Default)]
struct RegisteredStore {
    /// The store the owning service recorded, or `None` until one does.
    store: Option<Arc<dyn GuestObjectStore>>,
}

/// Written by hand rather than derived: a registered store carries no `Debug`, and what is
/// diagnosable about this record is whether one is registered at all.
impl std::fmt::Debug for RegisteredStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RegisteredStore")
            .field("registered", &self.store.is_some())
            .finish()
    }
}

/// A handle on one engine's registered object store.
///
/// Clone-cheap (an `Arc` inside) and `'static`, so a service that has to make an object call long
/// after the request that built the handle — a guest's own program, performed when the clock
/// brings the machine up — can keep one.
#[derive(Clone)]
pub struct GuestObjectStores(::engine::ServiceState<RegisteredStore>);

/// Written by hand rather than derived, for the reason [`RegisteredStore`]'s own is.
impl std::fmt::Debug for GuestObjectStores {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GuestObjectStores")
            .field("registered", &self.0.lock().store.is_some())
            .finish()
    }
}

impl GuestObjectStores {
    /// The record of the SAME shared engine the services' own stores live in, or `None` for an
    /// engine that vends none.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        (engine as &dyn ::std::any::Any)
            .downcast_ref::<::engine::InMemoryEngine>()
            .map(|engine| Self(engine.state::<RegisteredStore>()))
    }

    /// Record `store` as the object store of this engine, replacing whatever was recorded: the
    /// service that owns objects calls this when it is mounted, and mounting it again records the
    /// same answers over the same store.
    pub fn registering(&self, store: Arc<dyn GuestObjectStore>) {
        self.0.lock().store = Some(store);
    }

    /// Whether this engine has an object store at all. A caller with none makes no call and
    /// reports none.
    #[must_use]
    pub fn is_registered(&self) -> bool {
        self.0.lock().store.is_some()
    }

    /// [`GuestObjectStore::put`] on the registered store, and `None` where none is registered.
    #[must_use]
    pub fn put(
        &self,
        address: &ObjectAddress,
        contents: &[u8],
        content_type: Option<&str>,
    ) -> Option<Result<HeldObject, ObjectCallRefused>> {
        Some(self.held()?.put(address, contents, content_type))
    }

    /// [`GuestObjectStore::get`] on the registered store, and `None` where none is registered.
    #[must_use]
    pub fn get(&self, address: &ObjectAddress) -> Option<Result<ReadObject, ObjectCallRefused>> {
        Some(self.held()?.get(address))
    }

    /// [`GuestObjectStore::head`] on the registered store, and `None` where none is registered.
    #[must_use]
    pub fn head(&self, address: &ObjectAddress) -> Option<Result<HeldObject, ObjectCallRefused>> {
        Some(self.held()?.head(address))
    }

    /// [`GuestObjectStore::delete`] on the registered store, and `None` where none is registered.
    #[must_use]
    pub fn delete(&self, address: &ObjectAddress) -> Option<Result<(), ObjectCallRefused>> {
        Some(self.held()?.delete(address))
    }

    /// [`GuestObjectStore::bucket_policy`] on the registered store.
    #[must_use]
    pub fn bucket_policy(&self, bucket: &str) -> Option<String> {
        self.held()?.bucket_policy(bucket)
    }

    /// The registered store, CLONED out of the record so its own guard is released before that
    /// store is taken (see this module's header).
    fn held(&self) -> Option<Arc<dyn GuestObjectStore>> {
        self.0.lock().store.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store holding one object in one bucket, for the rows below.
    #[derive(Debug)]
    struct OneBucket {
        /// The bucket it holds.
        bucket: &'static str,
    }

    impl GuestObjectStore for OneBucket {
        fn put(
            &self,
            address: &ObjectAddress,
            contents: &[u8],
            content_type: Option<&str>,
        ) -> Result<HeldObject, ObjectCallRefused> {
            if address.bucket != self.bucket {
                return Err(ObjectCallRefused::new("NoSuchBucket", "no such bucket"));
            }
            Ok(HeldObject {
                length: contents.len(),
                content_type: content_type.map(str::to_string),
                etag: "\"written\"".to_string(),
            })
        }

        fn get(&self, address: &ObjectAddress) -> Result<ReadObject, ObjectCallRefused> {
            let held = self.head(address)?;
            Ok(ReadObject {
                contents: Vec::new(),
                held,
            })
        }

        fn head(&self, address: &ObjectAddress) -> Result<HeldObject, ObjectCallRefused> {
            if address.bucket != self.bucket {
                return Err(ObjectCallRefused::new("NoSuchBucket", "no such bucket"));
            }
            Ok(HeldObject {
                length: 0,
                content_type: None,
                etag: "\"held\"".to_string(),
            })
        }

        fn delete(&self, _address: &ObjectAddress) -> Result<(), ObjectCallRefused> {
            Ok(())
        }

        fn bucket_policy(&self, bucket: &str) -> Option<String> {
            (bucket == self.bucket).then(|| "{}".to_string())
        }
    }

    /// One address of the rows below.
    fn address(bucket: &str) -> ObjectAddress {
        ObjectAddress {
            bucket: bucket.to_string(),
            key: "under/it".to_string(),
        }
    }

    /// RULE: an object call is answered by the store the owning service registered on the SAME
    /// engine, carrying that store's own refusal where it refuses, and an engine with none
    /// registered answers no call at all.
    #[test]
    fn the_registered_store_answers_the_calls_of_its_own_engine() {
        let engine = ::engine::InMemoryEngine::new();
        let stores = GuestObjectStores::of(&engine).expect("the engine vends the record");
        assert!(
            !stores.is_registered(),
            "case \"a fresh engine\": expected no object store registered"
        );
        assert!(
            stores.put(&address("archive"), b"payload", None).is_none(),
            "case \"nothing registered\": expected no answer, got one"
        );
        stores.registering(Arc::new(OneBucket { bucket: "archive" }));
        let written = stores
            .put(&address("archive"), b"payload", Some("text/plain"))
            .expect("a store is registered")
            .expect("the bucket is held");
        assert_eq!(
            (written.length, written.content_type.as_deref()),
            (7, Some("text/plain")),
            "case \"a write into the held bucket\": expected the bytes and type it carried"
        );
        let refused = stores
            .put(&address("elsewhere"), b"payload", None)
            .expect("a store is registered")
            .expect_err("the bucket is not held");
        assert_eq!(
            refused.code, "NoSuchBucket",
            "case \"a write into a bucket nothing holds\": expected the store's own refusal, got \
             {refused:?}"
        );
        assert_eq!(
            stores.bucket_policy("archive").as_deref(),
            Some("{}"),
            "case \"the policy of the held bucket\": expected the store's own document"
        );
        // Another engine shares nothing: its own record holds no store.
        let other = ::engine::InMemoryEngine::new();
        assert!(
            !GuestObjectStores::of(&other)
                .expect("the other engine vends the record")
                .is_registered(),
            "case \"another engine\": expected its record to be its own"
        );
    }
}
