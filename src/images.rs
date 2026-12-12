//! Async thumbnail/avatar loading with an in-memory cache.

use crate::runtime;
use gtk::{gdk, glib, prelude::*};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

type Callback = Box<dyn FnOnce(&gdk::Texture)>;

thread_local! {
    static CACHE: RefCell<HashMap<String, gdk::Texture>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashMap<String, Vec<Callback>>> = RefCell::new(HashMap::new());
    /// Decoded size of what CACHE holds.
    static BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Emptied past this (a few hundred feed thumbnails).
const MAX_BYTES: usize = 256 * 1024 * 1024;

fn size(t: &gdk::Texture) -> usize {
    t.width() as usize * t.height() as usize * 4
}

static LIMIT: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(8));

/// Fetches `url` and calls `f` with the decoded texture (immediately if cached).
pub fn load(url: &str, f: impl FnOnce(&gdk::Texture) + 'static) {
    if url.is_empty() {
        return;
    }
    if let Some(t) = CACHE.with_borrow(|c| c.get(url).cloned()) {
        f(&t);
        return;
    }
    let first = PENDING.with_borrow_mut(|p| {
        let list = p.entry(url.to_string()).or_default();
        list.push(Box::new(f));
        list.len() == 1
    });
    if !first {
        return;
    }
    let url = url.to_string();
    runtime::spawn_local(async move {
        let u = url.clone();
        let res = runtime::run(async move {
            let _permit = LIMIT.acquire().await?;
            let bytes = crate::api::client().http().get(&u).send().await?.error_for_status()?.bytes().await?;
            let tex = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes.to_vec()))?;
            Ok(tex)
        })
        .await;
        let callbacks = PENDING.with_borrow_mut(|p| p.remove(&url)).unwrap_or_default();
        if let Ok(tex) = res {
            CACHE.with_borrow_mut(|c| {
                if BYTES.get() > MAX_BYTES {
                    c.clear();
                    BYTES.set(0);
                }
                BYTES.set(BYTES.get() + size(&tex));
                if let Some(old) = c.insert(url, tex.clone()) {
                    BYTES.set(BYTES.get().saturating_sub(size(&old)));
                }
            });
            for cb in callbacks {
                cb(&tex);
            }
        }
    });
}

/// Drops `urls` from the cache (big images only needed for a while).
pub fn forget(urls: &[String]) {
    CACHE.with_borrow_mut(|c| {
        for t in urls.iter().filter_map(|u| c.remove(u)) {
            BYTES.set(BYTES.get().saturating_sub(size(&t)));
        }
    });
}

pub fn picture(pic: &gtk::Picture, url: &str) {
    let weak = pic.downgrade();
    load(url, move |t| {
        if let Some(p) = weak.upgrade() {
            p.set_paintable(Some(t));
        }
    });
}

pub fn avatar(av: &adw::Avatar, url: Option<&str>) {
    let Some(url) = url else { return };
    let weak = av.downgrade();
    load(url, move |t| {
        if let Some(a) = weak.upgrade() {
            a.set_custom_image(Some(t));
        }
    });
}
