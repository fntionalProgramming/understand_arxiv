//! Browser backend: IndexedDB, one object store, the cache key as the record key and the raw
//! bytes as the value. Holds far more than localStorage, and binary data.

use std::{io, path::Path};

use js_sys::{Function, Promise, Uint8Array};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{IdbDatabase, IdbObjectStore, IdbOpenDbRequest, IdbRequest, IdbTransactionMode};

const STORE: &str = "entries";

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

/// A single `put` is its own transaction, so an entry is written whole or not at all.
pub async fn put(root: &Path, key: &str, bytes: &[u8]) -> io::Result<()> {
    let request = entries(root, IdbTransactionMode::Readwrite)
        .await?
        .put_with_key(&Uint8Array::from(bytes), &key.into())
        .map_err(js_error("writing the cache"))?;
    finished(&request).await.map(drop)
}
