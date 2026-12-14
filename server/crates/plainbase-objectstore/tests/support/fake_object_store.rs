//! In-memory object storage for tests with controllable faults and synchronization points.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::{compat, content::PercentCoding};
use plainbase_fs::close_file;
use plainbase_objectstore::{
    ClientError, Entry, FetchedObject, Listing, ObjectFuture, ObjectStat, ObjectStoreClient,
    ObjectStoreException, PutCondition, PutOutcome, Stored,
};
use tokio_util::sync::CancellationToken;

type NetworkHook = dyn Fn() + Send + Sync;
type GetHook = dyn Fn(&str) + Send + Sync;
type BeforeGet = dyn Fn(&str) -> ObjectFuture<'static, ()> + Send + Sync;
type BeforeList = dyn Fn(Option<&str>) -> ObjectFuture<'static, ()> + Send + Sync;
type DeclaredSize = dyn Fn(&str, i64) -> Option<i64> + Send + Sync;

#[derive(Debug)]
struct Object {
    bytes: Vec<u8>,
    etag: String,
}

#[derive(Default)]
struct State {
    objects: IndexMap<String, Object>,
    head_calls: IndexMap<String, i32>,
    fail_next_get_for: IndexMap<String, ObjectStoreException>,
    ambiguous_before_apply: IndexSet<String>,
    ambiguous_after_apply: IndexSet<String>,
    page_size: Option<i32>,
    fail_list_call: Option<i32>,
    file_get_timeouts: Vec<Option<u64>>,
    file_put_timeouts: Vec<Option<u64>>,
    put_options: Vec<(Option<String>, Option<u64>)>,
    on_network_op: Option<Arc<NetworkHook>>,
    on_get_key: Option<Arc<GetHook>>,
    before_get: Option<Arc<BeforeGet>>,
    before_list: Option<Arc<BeforeList>>,
    declared_size_of: Option<Arc<DeclaredSize>>,
}

/// A one-shot synchronization point for deliberately interleaving a poll with a PUT.
#[derive(Debug, Default)]
pub struct Latch {
    released: Mutex<bool>,
    signal: Condvar,
}

impl Latch {
    pub fn release(&self) {
        *self
            .released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = true;
        self.signal.notify_all();
    }

    #[must_use]
    pub fn wait(&self, timeout: Duration) -> bool {
        let (released, _) = self
            .signal
            .wait_timeout_while(self.released.lock().unwrap(), timeout, |released| {
                !*released
            })
            .unwrap();
        *released
    }
}

/// In-memory object transport with opaque quoted ETags and idempotent DELETE. Conditional
/// refusal can be either 409 or 412, so the store's outcome mapping cannot assume a provider.
pub struct FakeObjectStore {
    conflict_status: i32,
    state: Mutex<State>,
    etag_seq: AtomicI32,
    puts: AtomicI32,
    gets: AtomicI32,
    heads: AtomicI32,
    lists: AtomicI32,
    closes: AtomicI32,
    closed: CancellationToken,
    /// Definitive failure before sending any request.
    pub connect_refusal: AtomicBool,
    /// TLS handshake rejection, distinct from connection refusal.
    pub tls_rejection: AtomicBool,
    /// Fail and reset the next HEAD so a test can isolate the audit request.
    pub fail_next_head: AtomicBool,
    /// Hold PUT before applying the conditional write so a poll can reach its apply phase.
    pub arm_interleave: AtomicBool,
    pub poll_cycle_reached: Latch,
    pub put_may_complete: Latch,
}

impl fmt::Debug for FakeObjectStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeObjectStore")
            .field("conflict_status", &self.conflict_status)
            .finish_non_exhaustive()
    }
}

impl Default for FakeObjectStore {
    fn default() -> Self {
        Self::new(412)
    }
}

impl FakeObjectStore {
    pub fn new(conflict_status: i32) -> Self {
        Self {
            conflict_status,
            state: Mutex::default(),
            etag_seq: AtomicI32::default(),
            puts: AtomicI32::default(),
            gets: AtomicI32::default(),
            heads: AtomicI32::default(),
            lists: AtomicI32::default(),
            closes: AtomicI32::default(),
            closed: CancellationToken::new(),
            connect_refusal: AtomicBool::default(),
            tls_rejection: AtomicBool::default(),
            fail_next_head: AtomicBool::default(),
            arm_interleave: AtomicBool::default(),
            poll_cycle_reached: Latch::default(),
            put_may_complete: Latch::default(),
        }
    }

    /// Counts attempted PUTs to expose redundant writes after a heal.
    pub fn put_count(&self) -> i32 {
        self.puts.load(Ordering::SeqCst)
    }

    /// Counts attempted reads to expose network work on a local read or clean create.
    pub fn get_count(&self) -> i32 {
        self.gets.load(Ordering::SeqCst)
    }
    pub fn head_count(&self) -> i32 {
        self.heads.load(Ordering::SeqCst)
    }
    pub fn list_count(&self) -> i32 {
        self.lists.load(Ordering::SeqCst)
    }
    pub fn close_count(&self) -> i32 {
        self.closes.load(Ordering::SeqCst)
    }

    /// Records which calls entered the streaming GET API, including their timeout overrides.
    pub fn file_get_timeouts(&self) -> Vec<Option<u64>> {
        self.lock().file_get_timeouts.clone()
    }

    /// Records which calls entered the streaming PUT API, including their timeout overrides.
    pub fn file_put_timeouts(&self) -> Vec<Option<u64>> {
        self.lock().file_put_timeouts.clone()
    }

    /// Returns the content type and timeout recorded for each PUT.
    pub fn put_options(&self) -> Vec<(Option<String>, Option<u64>)> {
        self.lock().put_options.clone()
    }

    pub fn key_count(&self) -> usize {
        self.lock().objects.len()
    }

    /// Runs at operation entry so tests can catch network work under the mirror apply lock.
    pub fn set_on_network_op(&self, hook: impl Fn() + Send + Sync + 'static) {
        self.lock().on_network_op = Some(Arc::new(hook));
    }

    /// Runs before lookup so tests can remove the object in the LIST-to-GET window.
    pub fn set_on_get_key(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        self.lock().on_get_key = Some(Arc::new(hook));
    }

    /// Suspends a selected GET before lookup so closing a watcher can dispose of its future.
    pub fn set_before_get(
        &self,
        hook: impl Fn(&str) -> ObjectFuture<'static, ()> + Send + Sync + 'static,
    ) {
        self.lock().before_get = Some(Arc::new(hook));
    }

    /// Suspends a selected LIST page before lookup so closing a watcher can dispose of its future.
    pub fn set_before_list(
        &self,
        hook: impl Fn(Option<&str>) -> ObjectFuture<'static, ()> + Send + Sync + 'static,
    ) {
        self.lock().before_list = Some(Arc::new(hook));
    }

    pub fn head_calls(&self, key: &str) -> i32 {
        self.lock().head_calls.get(key).copied().unwrap_or(0)
    }

    /// Makes the next PUT ambiguous, with no bytes applied.
    pub fn fail_put_before_apply(&self, key: impl Into<String>) {
        self.lock().ambiguous_before_apply.insert(key.into());
    }

    /// Makes the next PUT ambiguous after committing its bytes.
    pub fn fail_put_after_apply(&self, key: impl Into<String>) {
        self.lock().ambiguous_after_apply.insert(key.into());
    }

    /// Fails one GET so a later hydration can fetch the omitted object.
    pub fn fail_next_get_for(&self, key: impl Into<String>) {
        let key = key.into();
        let failure = ObjectStoreException::new(format!("simulated one-shot GET failure: {key}"));
        self.fail_next_get_with(key, failure);
    }

    /// Fails one GET with a caller-selected message so the adapter can be checked for propagation.
    pub fn fail_next_get_with(&self, key: impl Into<String>, failure: ObjectStoreException) {
        self.lock().fail_next_get_for.insert(key.into(), failure);
    }

    /// Forces pagination, making failures and writes between pages reachable.
    pub fn set_page_size(&self, size: Option<i32>) {
        self.lock().page_size = size;
    }

    /// Fails the specified one-based LIST call and then resets.
    pub fn fail_list_call(&self, call: i32) {
        self.lock().fail_list_call = Some(call);
    }

    /// Changes or omits the advisory LIST size independently of the body bytes.
    pub fn set_declared_size_of(
        &self,
        size: impl Fn(&str, i64) -> Option<i64> + Send + Sync + 'static,
    ) {
        self.lock().declared_size_of = Some(Arc::new(size));
    }

    /// Seeds the bucket directly, bypassing conditional writes, and returns its new ETag.
    pub fn seed(&self, key: &str, bytes: &[u8]) -> String {
        let object = self.new_object(bytes);
        let etag = object.etag.clone();
        self.lock().objects.insert(key.to_owned(), object);
        etag
    }

    /// Seeds the bucket with a caller-chosen ETag, so a test can make a recorded ETag match a
    /// different object. Real providers derive ETags from content.
    pub fn seed_with_etag(&self, key: &str, bytes: &[u8], etag: &str) {
        let mut object = self.new_object(bytes);
        object.etag = etag.to_owned();
        self.lock().objects.insert(key.to_owned(), object);
    }

    pub fn current_etag(&self, key: &str) -> Option<String> {
        self.lock()
            .objects
            .get(key)
            .map(|object| object.etag.clone())
    }

    pub fn current_bytes(&self, key: &str) -> Option<Vec<u8>> {
        self.lock()
            .objects
            .get(key)
            .map(|object| object.bytes.clone())
    }

    /// Removes an object as an external operator would.
    pub fn remove(&self, key: &str) {
        self.lock().objects.shift_remove(key);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn new_object(&self, bytes: &[u8]) -> Object {
        // Match AtomicInteger's wraparound, including the generated token's signed number.
        let sequence = self.etag_seq.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        Object {
            bytes: bytes.to_vec(),
            etag: format!("\"fake-{sequence}\""),
        }
    }

    fn on_network_op(&self) {
        let hook = self.lock().on_network_op.clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    fn fail_if_injected(&self) -> Result<(), ClientError> {
        if self.tls_rejection.load(Ordering::SeqCst) {
            return Err(ClientError::Tls(rustls::Error::General(
                "simulated CA/TLS rejection".into(),
            )));
        }
        if self.connect_refusal.load(Ordering::SeqCst) {
            return Err(ClientError::Connect(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "simulated connection refusal",
            )));
        }
        Ok(())
    }
}

impl ObjectStoreClient for FakeObjectStore {
    fn head<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
        Box::pin(async move {
            self.on_network_op();
            self.heads.fetch_add(1, Ordering::SeqCst);
            if self.fail_next_head.swap(false, Ordering::SeqCst) {
                return Err(ObjectStoreException::new("simulated HEAD-only failure").into());
            }
            self.fail_if_injected()?;
            let mut state = self.lock();
            let calls = state.head_calls.entry(key.to_owned()).or_default();
            *calls = calls.wrapping_add(1);
            Ok(state.objects.get(key).map(|object| ObjectStat {
                etag: object.etag.clone(),
                size: object.bytes.len() as i64,
            }))
        })
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        _max_bytes: Option<i64>,
    ) -> ObjectFuture<'a, Option<FetchedObject>> {
        // The wire transport enforces the body cap. There is no wire body in this client.
        Box::pin(async move {
            self.on_network_op();
            self.gets.fetch_add(1, Ordering::SeqCst);
            let before = self.lock().before_get.clone();
            if let Some(before) = before {
                self.closed
                    .run_until_cancelled(before(key))
                    .await
                    .ok_or(ClientError::Cancelled)??;
            }
            let hook = self.lock().on_get_key.clone();
            if let Some(hook) = hook {
                hook(key);
            }
            if let Some(failure) = self.lock().fail_next_get_for.shift_remove(key) {
                return Err(failure.into());
            }
            self.fail_if_injected()?;
            Ok(self.lock().objects.get(key).map(|object| FetchedObject {
                bytes: object.bytes.clone(),
                etag: object.etag.clone(),
            }))
        })
    }

    fn get_to_file<'a>(
        &'a self,
        key: &'a str,
        target: &'a Path,
        timeout: Option<u64>,
    ) -> ObjectFuture<'a, bool> {
        // Only the real S3 transport streams. The fake mirrors the existence and disk-write contract.
        Box::pin(async move {
            self.lock().file_get_timeouts.push(timeout);
            let Some(object) = self.get(key, None).await? else {
                return Ok(false);
            };
            let mut file = File::create(target).map_err(ClientError::Transport)?;
            let written = file.write_all(&object.bytes);
            let closed = close_file(file);
            written.and(closed).map_err(ClientError::Transport)?;
            Ok(true)
        })
    }

    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
        condition: PutCondition,
        content_type: Option<&'a str>,
        timeout: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        Box::pin(async move {
            self.lock()
                .put_options
                .push((content_type.map(str::to_owned), timeout));
            self.on_network_op();
            self.puts.fetch_add(1, Ordering::SeqCst);
            self.fail_if_injected()?;
            if self.arm_interleave.load(Ordering::SeqCst) {
                self.poll_cycle_reached.release();
                let _ = self.put_may_complete.wait(Duration::from_secs(10));
            }
            if self.lock().ambiguous_before_apply.shift_remove(key) {
                return Err(ObjectStoreException::new(format!(
                    "simulated ambiguous PUT failure (pre-apply, op NOT landed): {key}"
                ))
                .into());
            }
            let etag = {
                let mut state = self.lock();
                let current = state.objects.get(key);
                let allowed = match condition {
                    PutCondition::None => true,
                    PutCondition::IfMatch { etag } => {
                        current.is_some_and(|object| object.etag == etag)
                    }
                    PutCondition::IfAbsent => current.is_none(),
                };
                if !allowed {
                    return Ok(PutOutcome::PreconditionFailed {
                        status: self.conflict_status,
                    });
                }
                let object = self.new_object(bytes);
                let etag = object.etag.clone();
                state.objects.insert(key.to_owned(), object);
                etag
            };
            if self.lock().ambiguous_after_apply.shift_remove(key) {
                return Err(ObjectStoreException::new(format!(
                    "simulated ambiguous PUT failure (post-apply, op DID land): {key}"
                ))
                .into());
            }
            Ok(PutOutcome::Stored(Stored { etag }))
        })
    }

    fn put_from_file<'a>(
        &'a self,
        key: &'a str,
        source: &'a Path,
        content_type: Option<&'a str>,
        timeout: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        // A file upload is an unconditional PUT; buffering is confined to this in-memory fake.
        Box::pin(async move {
            self.lock().file_put_timeouts.push(timeout);
            let bytes = fs::read(source).map_err(ClientError::Transport)?;
            self.put(key, &bytes, PutCondition::None, content_type, timeout)
                .await
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()> {
        Box::pin(async move {
            self.on_network_op();
            self.fail_if_injected()?;
            self.remove(key);
            Ok(())
        })
    }

    fn list<'a>(
        &'a self,
        prefix: &'a str,
        token: Option<&'a str>,
        max_keys: Option<i32>,
    ) -> ObjectFuture<'a, Listing> {
        Box::pin(async move {
            self.on_network_op();
            let call = self.lists.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
            let before = self.lock().before_list.clone();
            if let Some(before) = before {
                before(token).await?;
            }
            let (mut keys, per_page) = {
                let mut state = self.lock();
                if state.fail_list_call == Some(call) {
                    state.fail_list_call = None;
                    return Err(ObjectStoreException::new(format!(
                        "simulated LIST page failure (page {call})"
                    ))
                    .into());
                }
                self.fail_if_injected()?;
                let keys = state
                    .objects
                    .keys()
                    .filter(|key| key.starts_with(prefix))
                    .cloned()
                    .collect::<Vec<_>>();
                (keys, max_keys.or(state.page_size))
            };
            // Sort by UTF-16 code units before applying page offsets.
            keys.sort_by(|a, b| compat::cmp_utf16(a, b));
            let nonnegative = |count| {
                usize::try_from(count).map_err(|_| {
                    ClientError::Protocol(format!("page offset or size {count} is negative"))
                })
            };
            let start = nonnegative(token.and_then(compat::to_int_or_null).unwrap_or(0))?;
            let limit = per_page.map(nonnegative).transpose()?.unwrap_or(keys.len());
            let total = keys.len();
            let mut contents = Vec::new();
            for key in keys.into_iter().skip(start).take(limit) {
                let (etag, size, declare) = {
                    let state = self.lock();
                    let object = state.objects.get(&key).ok_or_else(|| {
                        ClientError::Protocol(format!("no object for key '{key}'"))
                    })?;
                    (
                        object.etag.clone(),
                        object.bytes.len() as i64,
                        state.declared_size_of.clone(),
                    )
                };
                let size = declare.map_or(Some(size), |declare| declare(&key, size));
                // Encode the whole key, including slashes. The LIST decoder expects percent bytes
                // for spaces and UTF-8, and never interprets a plus as a space.
                contents.push(Entry {
                    key: PercentCoding::encode_segment(&key),
                    etag,
                    size,
                });
            }
            let next = start + contents.len();
            let is_truncated = next < total;
            Ok(Listing {
                contents,
                is_truncated,
                next_continuation_token: is_truncated.then(|| next.to_string()),
            })
        })
    }

    fn close(&self) {
        self.closes.fetch_add(1, Ordering::SeqCst);
        self.closed.cancel();
    }
}
