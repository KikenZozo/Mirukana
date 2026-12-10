#![allow(dead_code)]
//! Shared helpers: an in-memory application database and the native platform implementations.

use std::sync::Arc;

use immersion_core::store::{self, Ctx, Db};
use immersion_platform::{Clock, HttpClient, NativeStorageBackend, ReqwestHttp, SystemClock};

pub fn http() -> Arc<dyn HttpClient> {
    Arc::new(ReqwestHttp::new())
}

pub fn clock() -> Arc<dyn Clock> {
    Arc::new(SystemClock)
}

/// A fresh in-memory database with the schema and the default profile.
pub async fn mem() -> Ctx {
    let db: Db = Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    store::init(&*db, clock().now_unix()).await.unwrap();
    Ctx::new(db, clock())
}

/// A database in a file (to simulate restarts).
pub async fn file(path: &std::path::Path) -> Ctx {
    let db: Db = Arc::new(NativeStorageBackend::open(path).unwrap());
    store::init(&*db, clock().now_unix()).await.unwrap();
    Ctx::new(db, clock())
}
