// SPDX-License-Identifier: CC0-1.0

//! What a RUNNING function's code reaches of this account: which programming model its
//! runtime loads the code under, and the key value store its one association resolves to.
//!
//! # The two runtimes
//!
//! `FunctionConfig$Runtime` is the enum `FunctionRuntime`, whose values are
//! `cloudfront-js-1.0` and `cloudfront-js-2.0`
//! (`smithy_query(query="shape",shape="FunctionRuntime")`). The 2.0 runtime loads the stored
//! code as an ES MODULE and provides the built-in `cloudfront` module, so code of the form
//! `import cf from 'cloudfront'; const kvs = cf.kvs();` loads and the handler it declares is
//! called; 1.0 loads the same code as a classic script, where an `import` is no statement at
//! all. Which of the two a function runs under is therefore a property of the stored
//! configuration, read here once and handed to the run
//! ([`super::function_runtime::run_function`]).
//!
//! # What `cf.kvs()` resolves to
//!
//! "`FunctionConfig$KeyValueStoreAssociations` — the configuration for the key value store
//! associations", each carrying one `KeyValueStoreARN`, and a function associates at most one
//! store — so `cf.kvs()` takes no store identifier: it binds to THAT association, which is
//! why the store's ARN never appears in the code. The handle the module hands the code is
//! read-only (a get, an existence test and the store's metadata), so what it answers is the
//! store's data-plane record as it stands when the run starts: the record the key value store
//! DATA PLANE holds (the same store `PutKey`, `GetKey` and `ListKeys` read and write), read
//! over the shared engine exactly as this service reads the other services' records it
//! depends on.
//!
//! Nothing here writes: a run reads the store, and a store nothing has written to yet has no
//! record at all, which is a store holding no pairs rather than a store that is missing.

use std::collections::BTreeMap;
use std::time::SystemTime;

use ::service_com_amazonaws_cloudfrontkeyvaluestore_cloudfrontkeyvaluestore::state as kvs_store;

use crate::ops::types::FunctionConfig;

/// The runtime whose code is loaded as an ES MODULE, and which provides the built-in
/// `cloudfront` module: `FunctionRuntime`'s `cloudfront-js-2.0`.
pub const FUNCTION_RUNTIME_MODULES: &str = "cloudfront-js-2.0";

/// Everything one run of a function reaches of this account, resolved BEFORE the run from the
/// stored configuration and the records of the services that hold what it names.
#[derive(Debug, Clone, Default)]
pub struct FunctionEnvironment {
    /// Whether the code is loaded as an ES module and the built-in `cloudfront` module is
    /// provided to it — true for [`FUNCTION_RUNTIME_MODULES`].
    pub modules: bool,
    /// The one key value store this function's `KeyValueStoreAssociations` names, with the
    /// pairs it holds. `None` for a function that associates none, whose `cf.kvs()` has no
    /// store to bind to.
    pub key_value_store: Option<AssociatedKeyValueStore>,
}

impl FunctionEnvironment {
    /// The environment a function whose configuration is `config` runs in, with the key value
    /// store its association names read out of the data plane that holds it.
    ///
    /// `engine` is the shared engine, reached from a handler as `&*self.engine`.
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng, config: &FunctionConfig) -> Self {
        let modules = config.runtime == FUNCTION_RUNTIME_MODULES;
        let key_value_store = super::functions::associated_key_value_store_arns(config)
            .next()
            .map(|arn| AssociatedKeyValueStore::read(engine, arn));
        Self {
            modules,
            key_value_store,
        }
    }
}

/// The key value store a function's association names, as the run reads it.
#[derive(Debug, Clone)]
pub struct AssociatedKeyValueStore {
    /// `KeyValueStoreAssociation$KeyValueStoreARN` — the store the association named.
    pub arn: String,
    /// The pairs the store holds, key-ordered, as its data plane holds them.
    pub pairs: BTreeMap<String, String>,
    /// When the store's data-plane record was created, which its metadata reports.
    pub created: SystemTime,
    /// When the last accepted mutation of it was applied, which its metadata reports.
    pub last_modified: SystemTime,
}

impl AssociatedKeyValueStore {
    /// The store `arn` names, read out of the key value store DATA PLANE over the shared
    /// engine.
    ///
    /// A store the data plane holds no record for yet — one no key has been put into — holds
    /// no pairs, which is what an empty handle answers; nothing is materialised by the read,
    /// so a run cannot change what a later caller sees.
    fn read<Eng: Send + Sync + 'static>(engine: &Eng, arn: &str) -> Self {
        let now = SystemTime::now();
        let held = kvs_store::service_state(engine).and_then(|state| {
            let store = state.lock();
            store.store(arn).ok().flatten().map(|store| {
                (
                    store.keys.clone(),
                    store.created,
                    store.last_modified,
                )
            })
        });
        let (pairs, created, last_modified) =
            held.unwrap_or_else(|| (BTreeMap::new(), now, now));
        Self {
            arn: arn.to_string(),
            pairs,
            created,
            last_modified,
        }
    }

    /// The store's id — the resource part of its ARN — which is what a `cf.kvs(<id>)` call
    /// names it by.
    fn id(&self) -> &str {
        self.arn.rsplit('/').next().unwrap_or_default()
    }

    /// This store as the document the built-in module reads its data from.
    fn document(&self) -> ::serde_json::Value {
        ::serde_json::json!({
            "arn": self.arn,
            "id": self.id(),
            "items": self.pairs,
            "created": millis(self.created),
            "lastModified": millis(self.last_modified),
        })
    }
}

/// An instant as the milliseconds since the epoch a JavaScript `Date` is built from.
fn millis(at: SystemTime) -> i64 {
    let since_epoch = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX)
}

/// The specifier an `import` names the built-in module by: "the built-in `cloudfront`
/// module", which is the only module this runtime provides.
pub const CLOUDFRONT_MODULE: &str = "cloudfront";

/// The source the built-in `cloudfront` module is declared from for ONE run, carrying the
/// store that run's `cf.kvs()` binds to.
///
/// The store's data travels INSIDE the module's own source, as the JSON document the host
/// rendered it as, so the running code reaches it only through the handle this module hands
/// back — there is no global and no host function for it, and a second run's module carries
/// its own data.
pub fn cloudfront_module_source(store: Option<&AssociatedKeyValueStore>) -> String {
    let document = store
        .map(AssociatedKeyValueStore::document)
        .unwrap_or(::serde_json::Value::Null);
    // The document as a JavaScript STRING LITERAL, parsed by the engine's own JSON parser:
    // the rendering is the serialiser's, so no key or value a caller stored can close the
    // literal or add a statement to the module.
    let literal = ::serde_json::Value::String(document.to_string()).to_string();
    format!("const STORE = JSON.parse({literal});\n{CLOUDFRONT_MODULE_BODY}")
}

/// The body of the built-in `cloudfront` module, over the `STORE` the source above binds.
///
/// `kvs()` answers the handle to the function's one associated key value store, whose reads
/// are the three the runtime provides: `get(key, options)` ("the value of the key", under the
/// `format` the options name), `exists(key)` and `meta()`. Each answers a PROMISE, as the
/// runtime's own API does, so `await` is what the code reads them through; a key the store
/// holds no value for is a rejected one, which is what a `try`/`catch` around a get catches.
const CLOUDFRONT_MODULE_BODY: &str = r#"
const held = function () {
    if (STORE === null) {
        throw new Error(
            "this function is associated with no key value store, so there is none to read"
        );
    }
    return STORE;
};
const value = function (store, key) {
    const items = store.items;
    if (!Object.prototype.hasOwnProperty.call(items, String(key))) {
        return undefined;
    }
    return items[String(key)];
};
const formatted = function (text, options) {
    const format = options === undefined || options === null ? undefined : options.format;
    if (format === undefined || format === null || format === "string") {
        return text;
    }
    if (format === "json") {
        return JSON.parse(text);
    }
    if (format === "bytes") {
        // The BYTES of the stored value, which is the UTF-8 encoding of it: a value is stored
        // and reported as text, so its byte form is that text encoded, code point by code
        // point (a surrogate pair is the one code point it stands for).
        const bytes = [];
        for (const character of text) {
            let point = character.codePointAt(0);
            if (point < 0x80) {
                bytes.push(point);
            } else if (point < 0x800) {
                bytes.push(0xc0 | (point >> 6), 0x80 | (point & 0x3f));
            } else if (point < 0x10000) {
                bytes.push(
                    0xe0 | (point >> 12),
                    0x80 | ((point >> 6) & 0x3f),
                    0x80 | (point & 0x3f)
                );
            } else {
                bytes.push(
                    0xf0 | (point >> 18),
                    0x80 | ((point >> 12) & 0x3f),
                    0x80 | ((point >> 6) & 0x3f),
                    0x80 | (point & 0x3f)
                );
            }
        }
        return new Uint8Array(bytes);
    }
    throw new Error("the format '" + String(format) + "' is no key value store read format");
};
const handle = function (store) {
    return {
        get: function (key, options) {
            return new Promise(function (resolve, reject) {
                const read = value(store, key);
                if (read === undefined) {
                    reject(
                        new Error(
                            "the key value store holds no value for the key '" +
                                String(key) +
                                "'"
                        )
                    );
                    return;
                }
                try {
                    resolve(formatted(read, options));
                } catch (error) {
                    reject(error);
                }
            });
        },
        exists: function (key) {
            return Promise.resolve(value(store, key) !== undefined);
        },
        meta: function () {
            return Promise.resolve({
                creationDateTime: new Date(store.created),
                lastUpdatedDateTime: new Date(store.lastModified),
                keyCount: Object.keys(store.items).length,
            });
        },
    };
};
export default {
    kvs: function (named) {
        const store = held();
        if (named !== undefined && named !== null) {
            const asked = String(named);
            if (asked !== store.arn && asked !== store.id) {
                throw new Error(
                    "'" +
                        asked +
                        "' is not the key value store this function is associated with"
                );
            }
        }
        return handle(store);
    },
};
"#;
