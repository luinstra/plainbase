//! Shared fixtures for object-backed integration tests.

use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::EditGrant;
use plainbase_domain::service::{IdProvider, RootStoreError};

#[path = "../../../plainbase-objectstore/tests/support/fake_object_store.rs"]
pub mod fake_object_store;
#[path = "../../../plainbase-objectstore/tests/support/hybrid_fixture.rs"]
pub mod hybrid_fixture;

#[derive(Debug)]
pub struct TestIds(AtomicU32);

impl Default for TestIds {
    fn default() -> Self {
        Self(AtomicU32::new(1))
    }
}

impl IdProvider for TestIds {
    fn next(&self) -> PageId {
        // Format the counter as zero-padded decimal digits to preserve the fixture IDs.
        let counter = self.0.fetch_add(1, Ordering::Relaxed);
        PageId::require(&format!("01900000-0000-7000-8000-{counter:012}"))
            .expect("the fixed UUID template and a u32 counter always produce a valid ID")
    }
}

type ScanHook = dyn Fn(&mut ScanResult) -> Result<(), RootStoreError> + Send + Sync;
type ReadHook = dyn Fn(&TreePath, &StoreRead) -> Result<(), RootStoreError> + Send + Sync;

/// Lets a test act after the real scan or read while the builder still uses the real LIST source.
pub struct ObservedStore {
    inner: Arc<dyn ContentStore>,
    after_scan: Option<Box<ScanHook>>,
    after_read: Option<Box<ReadHook>>,
    scans: AtomicUsize,
    reads: Mutex<Vec<(TreePath, StoreRead)>>,
}

impl fmt::Debug for ObservedStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObservedStore").finish_non_exhaustive()
    }
}

impl ObservedStore {
    pub fn new(inner: Arc<dyn ContentStore>) -> Self {
        Self {
            inner,
            after_scan: None,
            after_read: None,
            scans: AtomicUsize::new(0),
            reads: Mutex::default(),
        }
    }

    pub fn with_after_scan(
        mut self,
        hook: impl Fn(&mut ScanResult) -> Result<(), RootStoreError> + Send + Sync + 'static,
    ) -> Self {
        self.after_scan = Some(Box::new(hook));
        self
    }

    pub fn with_after_read(
        mut self,
        hook: impl Fn(&TreePath, &StoreRead) -> Result<(), RootStoreError> + Send + Sync + 'static,
    ) -> Self {
        self.after_read = Some(Box::new(hook));
        self
    }

    pub fn scan_count(&self) -> usize {
        self.scans.load(Ordering::Relaxed)
    }

    pub fn take_reads(&self) -> Vec<(TreePath, StoreRead)> {
        std::mem::take(&mut *self.reads.lock().unwrap())
    }
}

impl ContentStore for ObservedStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.inner.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.scans.fetch_add(1, Ordering::Relaxed);
        let mut scan = self.inner.scan()?;
        if let Some(hook) = &self.after_scan {
            hook(&mut scan)?;
        }
        Ok(scan)
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.inner.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        let read = self.inner.read_classified(path)?;
        self.reads
            .lock()
            .unwrap()
            .push((path.clone(), read.clone()));
        if let Some(hook) = &self.after_read {
            hook(path, &read)?;
        }
        Ok(read)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.inner.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.inner.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.inner.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.inner
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.inner.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.inner.write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.inner.watch(callbacks)
    }
}
