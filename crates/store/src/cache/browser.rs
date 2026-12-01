//! Browser backend: IndexedDB, one object store, the cache key as the record key and the raw
//! bytes as the value. Holds far more than localStorage, and binary data.

use std::{io, path::Path};

use js_sys::{Array, Function, Promise, Uint8Array};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    IdbDatabase, IdbKeyRange, IdbObjectStore, IdbOpenDbRequest, IdbRequest, IdbTransactionMode,
};

const STORE: &str = "entries";

/// The browser has no file dates, so the contents themselves.
pub type Stamp = Vec<u8>;

fn js_error(what: &str) -> impl Fn(JsValue) -> io::Error + '_ {
    move |e| io::Error::other(format!("{what}: {e:?}"))
}

/// Resolves when an IndexedDB request succeeds, with its result.
async fn finished(request: &IdbRequest) -> io::Result<JsValue> {
    let promise = Promise::new(&mut |resolve: Function, reject: Function| {
        let done = request.clone();
        let on_success = Closure::once_into_js(move || {
            let _ = resolve.call1(&JsValue::NULL, &done.result().unwrap_or(JsValue::UNDEFINED));
        });
        let on_error = Closure::once_into_js(move || {
            let _ = reject.call1(&JsValue::NULL, &"IndexedDB request failed".into());
        });
        request.set_onsuccess(Some(on_success.unchecked_ref()));
        request.set_onerror(Some(on_error.unchecked_ref()));
    });
    JsFuture::from(promise).await.map_err(js_error("IndexedDB"))
}

/// Resolves when the transaction that `request` is part of is in the database. A request can
/// succeed and its transaction still fail, for example when the storage is full.
async fn committed(request: IdbRequest) -> io::Result<()> {
    let transaction = request
        .transaction()
        .ok_or_else(|| io::Error::other("IndexedDB: no transaction"))?;
    let promise = Promise::new(&mut |resolve: Function, reject: Function| {
        transaction.set_oncomplete(Some(&resolve));
        transaction.set_onabort(Some(&reject));
    });
    JsFuture::from(promise)
        .await
        .map(drop)
        .map_err(|_| io::Error::other("the browser couldn't write to its storage"))
}

/// Every key that starts with `prefix`.
fn under(prefix: &str) -> io::Result<IdbKeyRange> {
    IdbKeyRange::bound(&prefix.into(), &format!("{prefix}\u{ffff}").into())
        .map_err(js_error("IndexedDB"))
}

/// Opens the database named `root`, creating its object store on first use.
async fn database(root: &Path) -> io::Result<IdbDatabase> {
    let factory = web_sys::window()
        .and_then(|w| w.indexed_db().ok().flatten())
        .ok_or_else(|| io::Error::other("this browser doesn't allow storing data for the page"))?;
    let open: IdbOpenDbRequest = factory
        .open_with_u32(&root.to_string_lossy(), 1)
        .map_err(js_error("opening the cache"))?;
    let upgrade_target = open.clone();
    let on_upgrade = Closure::once_into_js(move || {
        if let Ok(db) = upgrade_target.result() {
            let _ = db
                .unchecked_into::<IdbDatabase>()
                .create_object_store(STORE);
        }
    });
    open.set_onupgradeneeded(Some(on_upgrade.unchecked_ref()));
    Ok(finished(&open).await?.unchecked_into())
}

async fn entries(root: &Path, mode: IdbTransactionMode) -> io::Result<IdbObjectStore> {
    database(root)
        .await?
        .transaction_with_str_and_mode(STORE, mode)
        .and_then(|tx| tx.object_store(STORE))
        .map_err(js_error("starting a cache transaction"))
}

pub async fn get(root: &Path, key: &str) -> io::Result<Option<Vec<u8>>> {
    let request = entries(root, IdbTransactionMode::Readonly)
        .await?
        .get(&key.into())
        .map_err(js_error("reading the cache"))?;
    let value = finished(&request).await?;
    Ok((!value.is_undefined()).then(|| Uint8Array::new(&value).to_vec()))
}

pub async fn has(root: &Path, key: &str) -> bool {
    let Ok(store) = entries(root, IdbTransactionMode::Readonly).await else {
        return false;
    };
    let Ok(request) = store.count_with_key(&key.into()) else {
        return false;
    };
    finished(&request)
        .await
        .is_ok_and(|count| count.as_f64().unwrap_or(0.) > 0.)
}

pub async fn stamp(root: &Path, key: &str) -> io::Result<Stamp> {
    let bytes = get(root, key).await?;
    bytes.ok_or_else(|| io::ErrorKind::NotFound.into())
}

pub async fn size(root: &Path, key: &str) -> io::Result<u64> {
    Ok(stamp(root, key).await?.len() as u64)
}

/// Every key under `prefix`, which ends in `/`.
pub async fn keys(root: &Path, prefix: &str) -> io::Result<Vec<String>> {
    let request = entries(root, IdbTransactionMode::Readonly)
        .await?
        .get_all_keys_with_key(&under(prefix)?.into())
        .map_err(js_error("reading the cache"))?;
    let keys: Array = finished(&request).await?.unchecked_into();
    Ok(keys.iter().filter_map(|key| key.as_string()).collect())
}

/// Removes everything under `prefix`, which ends in `/`, or nothing if it fails.
pub async fn remove_all(root: &Path, prefix: &str) -> io::Result<()> {
    let request = entries(root, IdbTransactionMode::Readwrite)
        .await?
        .delete(&under(prefix)?.into())
        .map_err(js_error("writing the cache"))?;
    committed(request).await
}

/// A single `put` is its own transaction, so an entry is written whole or not at all.
pub async fn put(root: &Path, key: &str, bytes: &[u8]) -> io::Result<Stamp> {
    let request = entries(root, IdbTransactionMode::Readwrite)
        .await?
        .put_with_key(&Uint8Array::from(bytes), &key.into())
        .map_err(js_error("writing the cache"))?;
    committed(request).await?;
    Ok(bytes.to_vec())
}
