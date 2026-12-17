use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use notify::{
    Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{CreateKind, ModifyKind},
};

use crate::domain::transfer::remote_path::RemotePath;

/// Maximum remote file size permitted for SFTP Edit-on-Save (5 MiB).
pub const MAX_LOCAL_EDIT_BYTES: u64 = 5 * 1024 * 1024;
/// Debounce window applied to rapid filesystem write/rename bursts before uploading.
pub const EDIT_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentFingerprint {
    pub len: u64,
    pub sha256: [u8; 32],
}

impl ContentFingerprint {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            len: bytes.len() as u64,
            sha256: sha256_digest(bytes),
        }
    }

    pub fn from_file(path: &Path, max_bytes: u64) -> Result<Self, EditWatchError> {
        Ok(Self::from_bytes(&read_edit(path, max_bytes)?))
    }
}

fn read_edit(path: &Path, max_bytes: u64) -> Result<Vec<u8>, EditWatchError> {
    use io::Read;
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(EditWatchError::NotAFile);
    }
    validate_edit_file_size(Some(meta.len()), max_bytes)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    validate_edit_file_size(Some(bytes.len() as u64), max_bytes)?;
    Ok(bytes)
}

#[derive(Debug, thiserror::Error)]
pub enum EditWatchError {
    #[error(
        "File is too large for local editing ({actual} bytes exceeds the {limit} MiB limit). Download it instead."
    )]
    TooLarge { actual: u64, limit: u64 },
    #[error("Selected path is not a regular file.")]
    NotAFile,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Filesystem watcher error: {0}")]
    Watch(#[from] notify::Error),
    #[error("Tracked edit entry was not found.")]
    UnknownEntry,
    #[error("An upload is already in progress.")]
    Busy,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditSyncState {
    Synced,
    Uploading { digest: ContentFingerprint },
    Failed { reason: String },
}

pub struct PendingEditUpload {
    pub contents: Vec<u8>,
    pub edit_id: u64,
    pub remote_path: RemotePath,
    pub local_path: PathBuf,
    pub display_name: String,
    pub digest: ContentFingerprint,
}

pub struct WatchedEdit {
    pub id: u64,
    pub remote_path: RemotePath,
    pub display_name: String,
    pub local_path: PathBuf,
    pub parent_dir: PathBuf,
    pub last_synced: ContentFingerprint,
    pub state: EditSyncState,
    pub last_uploaded_at: Option<Instant>,
    _watcher: Option<RecommendedWatcher>,
}

/// Validates a remote or local file size against the edit-on-save safety cap.
pub fn validate_edit_file_size(size: Option<u64>, max_bytes: u64) -> Result<(), EditWatchError> {
    if let Some(actual) = size
        && actual > max_bytes
    {
        return Err(EditWatchError::TooLarge {
            actual,
            limit: (max_bytes / (1024 * 1024)).max(1),
        });
    }
    Ok(())
}

/// Sanitizes a remote filename for local scratch storage while preserving its extension
/// so external editors automatically detect syntax highlighting.
pub fn sanitize_edit_filename(bytes: &[u8]) -> String {
    let raw: String = String::from_utf8_lossy(bytes)
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = raw.trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "edit.txt".into();
    }
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    let numbered_device = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit();
    if numbered_device || matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX") {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Returns `true` when a `notify::Event` emitted on the parent scratch directory could have
/// modified or atomically replaced `watched_file` (write-temp + rename, truncate, or create).
pub fn event_matches_tracked_file(event: &Event, watched_file: &Path) -> bool {
    let relevant_kind = matches!(
        event.kind,
        EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Name(_) | ModifyKind::Any)
            | EventKind::Create(CreateKind::File | CreateKind::Any)
            | EventKind::Any
    );
    if !relevant_kind {
        return false;
    }
    let target_name = watched_file.file_name();
    let target_parent = watched_file.parent();
    event.paths.iter().any(|candidate| {
        if candidate == watched_file {
            return true;
        }
        // Handle OS canonicalization quirks (e.g., macOS `/var` vs `/private/var`,
        // Windows `\\?\` or short 8.3 paths) by checking filename within the same parent.
        if let (Some(c_name), Some(t_name)) = (candidate.file_name(), target_name)
            && c_name == t_name
        {
            return match (candidate.parent(), target_parent) {
                (Some(c_parent), Some(t_parent)) => {
                    c_parent == t_parent
                        || c_parent.file_name().is_some()
                            && c_parent.file_name() == t_parent.file_name()
                }
                _ => false,
            };
        }
        false
    })
}

/// Splits a user-configured editor command string (e.g. `"C:\Program Files\VS Code\Code.exe" --wait`)
/// into argv tokens without invoking a shell.
pub fn parse_editor_command(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.trim().chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
            }
            Some(_) => current.push(ch),
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                }
                '\\' if cfg!(not(windows)) => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                other => current.push(other),
            },
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

/// Spawns a user-configured editor command targeting `local_path` without blocking.
pub fn spawn_custom_editor(local_path: &Path, editor_command: &str) -> Result<(), String> {
    let parts = parse_editor_command(editor_command);
    let Some((program, rest)) = parts.split_first() else {
        return Err("Editor command is empty.".into());
    };
    let mut cmd = Command::new(program);
    cmd.args(rest).arg(local_path);
    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("Could not launch editor `{program}`: {err}"))
}

pub struct EditWatchSession {
    root: PathBuf,
    next_id: u64,
    entries: HashMap<u64, WatchedEdit>,
    on_change: Arc<dyn Fn(u64) + Send + Sync>,
    max_bytes: u64,
}

impl EditWatchSession {
    pub fn new(session_id: u64, on_change: impl Fn(u64) + Send + Sync + 'static) -> Self {
        let mut nonce = [0u8; 4];
        let _ = getrandom::fill(&mut nonce);
        let suffix = u32::from_le_bytes(nonce);
        let root = std::env::temp_dir().join(format!(
            "rsterm-sftp-edit-{session_id}-{}-{suffix:08x}",
            std::process::id()
        ));
        Self {
            root,
            next_id: 1,
            entries: HashMap::new(),
            on_change: Arc::new(on_change),
            max_bytes: MAX_LOCAL_EDIT_BYTES,
        }
    }

    pub fn with_root(
        root: PathBuf,
        max_bytes: u64,
        on_change: impl Fn(u64) + Send + Sync + 'static,
    ) -> Self {
        Self {
            root,
            next_id: 1,
            entries: HashMap::new(),
            on_change: Arc::new(on_change),
            max_bytes,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Allocates an isolated scratch path inside `<root>/<slot>/<filename>` preserving the
    /// remote filename/extension so OS editors detect syntax highlighting cleanly.
    pub fn prepare_scratch_path(
        &mut self,
        remote_path: &RemotePath,
        remote_name: &[u8],
    ) -> io::Result<(u64, PathBuf, PathBuf)> {
        if let Some(existing) = self
            .entries
            .values()
            .find(|entry| &entry.remote_path == remote_path)
        {
            return Ok((
                existing.id,
                existing.parent_dir.clone(),
                existing.local_path.clone(),
            ));
        }
        let id = self.next_id;
        self.next_id += 1;
        let safe_name = sanitize_edit_filename(remote_name);
        let parent_dir = self.root.join(format!("f{id}"));
        fs::create_dir_all(&parent_dir)?;
        let local_path = parent_dir.join(safe_name);
        Ok((id, parent_dir, local_path))
    }

    /// Starts watching `parent_dir` (non-recursively, atomic-save safe) for edits to `local_path`.
    pub fn register_watched_file(
        &mut self,
        id: u64,
        remote_path: RemotePath,
        display_name: String,
        parent_dir: PathBuf,
        local_path: PathBuf,
        initial_digest: ContentFingerprint,
    ) -> Result<&WatchedEdit, EditWatchError> {
        let watched_path = local_path.clone();
        let notify_cb = Arc::clone(&self.on_change);
        let mut watcher = RecommendedWatcher::new(
            move |result: notify::Result<Event>| {
                if let Ok(event) = result
                    && event_matches_tracked_file(&event, &watched_path)
                {
                    notify_cb(id);
                }
            },
            Config::default(),
        )?;
        watcher.watch(&parent_dir, RecursiveMode::NonRecursive)?;

        let entry = WatchedEdit {
            id,
            remote_path,
            display_name,
            local_path,
            parent_dir,
            last_synced: initial_digest,
            state: EditSyncState::Synced,
            last_uploaded_at: None,
            _watcher: Some(watcher),
        };
        self.entries.insert(id, entry);
        Ok(self.entries.get(&id).expect("inserted watched edit"))
    }

    pub fn entries(&self) -> impl Iterator<Item = &WatchedEdit> {
        self.entries.values()
    }

    pub fn entry(&self, id: u64) -> Option<&WatchedEdit> {
        self.entries.get(&id)
    }

    pub fn find_by_remote(&self, remote_path: &RemotePath) -> Option<&WatchedEdit> {
        self.entries
            .values()
            .find(|entry| &entry.remote_path == remote_path)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Re-reads and hashes the local file; returns `Some(PendingEditUpload)` only when
    /// the file's content actually differs from the last synced or in-flight digest.
    pub fn check_file_changed(
        &mut self,
        id: u64,
    ) -> Result<Option<PendingEditUpload>, EditWatchError> {
        let Some(entry) = self.entries.get_mut(&id) else {
            return Err(EditWatchError::UnknownEntry);
        };
        if !entry.local_path.exists() {
            // An atomic-save rename may transiently remove the target path before moving
            // the replacement in; skip silently until the replacement event arrives.
            return Ok(None);
        }
        // Completion schedules a fresh check, including a save that reverted to the original.
        if matches!(entry.state, EditSyncState::Uploading { .. }) {
            return Ok(None);
        }
        let contents = read_edit(&entry.local_path, self.max_bytes)?;
        let digest = ContentFingerprint::from_bytes(&contents);
        if digest == entry.last_synced {
            return Ok(None);
        }
        entry.state = EditSyncState::Uploading { digest };
        Ok(Some(PendingEditUpload {
            contents,
            edit_id: id,
            remote_path: entry.remote_path.clone(),
            local_path: entry.local_path.clone(),
            display_name: entry.display_name.clone(),
            digest,
        }))
    }

    /// Forces a retry upload for an entry whose previous upload failed.
    pub fn prepare_retry(&mut self, id: u64) -> Result<PendingEditUpload, EditWatchError> {
        let Some(entry) = self.entries.get_mut(&id) else {
            return Err(EditWatchError::UnknownEntry);
        };
        if matches!(entry.state, EditSyncState::Uploading { .. }) {
            return Err(EditWatchError::Busy);
        }
        let contents = read_edit(&entry.local_path, self.max_bytes)?;
        let digest = ContentFingerprint::from_bytes(&contents);
        entry.state = EditSyncState::Uploading { digest };
        Ok(PendingEditUpload {
            contents,
            edit_id: id,
            remote_path: entry.remote_path.clone(),
            local_path: entry.local_path.clone(),
            display_name: entry.display_name.clone(),
            digest,
        })
    }

    pub fn mark_upload_succeeded(&mut self, id: u64, digest: ContentFingerprint) -> Option<String> {
        let entry = self.entries.get_mut(&id)?;
        if !matches!(entry.state, EditSyncState::Uploading { digest: active } if active == digest) {
            return None;
        }
        (self.on_change)(id);
        entry.last_synced = digest;
        entry.state = EditSyncState::Synced;
        entry.last_uploaded_at = Some(Instant::now());
        Some(entry.display_name.clone())
    }

    pub fn mark_upload_failed(&mut self, id: u64, reason: String) -> Option<(String, PathBuf)> {
        let entry = self.entries.get_mut(&id)?;
        entry.state = EditSyncState::Failed { reason };
        Some((entry.display_name.clone(), entry.local_path.clone()))
    }

    /// Stops watching a single entry. Removes its scratch file ONLY if it is cleanly synced;
    /// unsynced/failed files are retained on disk so user edits are never lost.
    pub fn stop_watching(&mut self, id: u64) -> Option<PathBuf> {
        let entry = self.entries.remove(&id)?;
        let retained = cleanup_entry(entry);
        let _ = fs::remove_dir(&self.root);
        retained
    }

    /// Cleans up all synced scratch files and returns paths of any unsynced/failed files
    /// that were intentionally retained on disk.
    pub fn cleanup_all(&mut self) -> Vec<PathBuf> {
        let mut retained = Vec::new();
        for (_, entry) in self.entries.drain() {
            if let Some(path) = cleanup_entry(entry) {
                retained.push(path);
            }
        }
        let _ = fs::remove_dir(&self.root);
        retained
    }
}

impl Drop for EditWatchSession {
    fn drop(&mut self) {
        let _ = self.cleanup_all();
    }
}

fn cleanup_entry(mut entry: WatchedEdit) -> Option<PathBuf> {
    // Drop watcher before removing directory so Windows releases directory handles cleanly.
    entry._watcher = None;
    match entry.state {
        EditSyncState::Synced => {
            // The watcher may still be debouncing a save when the session closes.
            if !ContentFingerprint::from_file(&entry.local_path, entry.last_synced.len)
                .is_ok_and(|digest| digest == entry.last_synced)
                || fs::remove_file(&entry.local_path).is_err()
            {
                return Some(entry.local_path);
            }
            let _ = fs::remove_dir(&entry.parent_dir);
            None
        }
        EditSyncState::Uploading { .. } | EditSyncState::Failed { .. } => {
            // Never delete a local temp file whose last upload failed or did not finish.
            Some(entry.local_path)
        }
    }
}

/// Pure-Rust SHA-256 (FIPS 180-4) for deterministic content change detection without extra crates.
fn sha256_digest(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).next_multiple_of(64));
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, DataChange, MetadataKind, RemoveKind, RenameMode};

    fn unique_temp_root(label: &str) -> PathBuf {
        let mut nonce = [0u8; 8];
        let _ = getrandom::fill(&mut nonce);
        let id = u64::from_le_bytes(nonce);
        std::env::temp_dir().join(format!("rsterm-edit-watch-test-{label}-{id:016x}"))
    }

    #[test]
    fn size_guard_rejects_oversized_files() {
        assert!(validate_edit_file_size(None, MAX_LOCAL_EDIT_BYTES).is_ok());
        assert!(validate_edit_file_size(Some(0), MAX_LOCAL_EDIT_BYTES).is_ok());
        assert!(validate_edit_file_size(Some(MAX_LOCAL_EDIT_BYTES), MAX_LOCAL_EDIT_BYTES).is_ok());
        let err = validate_edit_file_size(Some(MAX_LOCAL_EDIT_BYTES + 1), MAX_LOCAL_EDIT_BYTES)
            .expect_err("files over 5 MiB must be rejected");
        assert!(matches!(err, EditWatchError::TooLarge { .. }));
    }

    #[test]
    fn atomic_rename_and_write_events_match_tracked_file() {
        let parent = PathBuf::from("/tmp/rsterm-edit/f1");
        let target = parent.join("nginx.conf");
        let temp_sibling = parent.join(".nginx.conf.swp");

        // Atomic save rename-to event containing both temp source and target destination.
        let rename_event = Event {
            kind: EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            paths: vec![temp_sibling.clone(), target.clone()],
            attrs: Default::default(),
        };
        assert!(event_matches_tracked_file(&rename_event, &target));

        // Direct write event.
        let write_event = Event {
            kind: EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(event_matches_tracked_file(&write_event, &target));

        // Create after unlink.
        let create_event = Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(event_matches_tracked_file(&create_event, &target));

        // Unrelated sibling temp file alone does not trigger upload.
        let sibling_event = Event {
            kind: EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            paths: vec![temp_sibling],
            attrs: Default::default(),
        };
        assert!(!event_matches_tracked_file(&sibling_event, &target));

        // Access, metadata-only, and remove events are ignored.
        let access_event = Event {
            kind: EventKind::Access(AccessKind::Any),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(!event_matches_tracked_file(&access_event, &target));

        let meta_event = Event {
            kind: EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(!event_matches_tracked_file(&meta_event, &target));

        let remove_event = Event {
            kind: EventKind::Remove(RemoveKind::File),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(!event_matches_tracked_file(&remove_event, &target));
    }

    #[test]
    fn content_hash_skips_redundant_uploads_and_detects_real_edits() {
        let root = unique_temp_root("hash");
        let mut session = EditWatchSession::with_root(root.clone(), MAX_LOCAL_EDIT_BYTES, |_| {});
        let remote = RemotePath::absolute("/etc/nginx/nginx.conf").unwrap();
        let (id, parent_dir, local_path) = session
            .prepare_scratch_path(&remote, b"nginx.conf")
            .unwrap();
        fs::write(&local_path, b"worker_processes 1;\n").unwrap();
        let initial = ContentFingerprint::from_file(&local_path, MAX_LOCAL_EDIT_BYTES).unwrap();

        session
            .register_watched_file(
                id,
                remote.clone(),
                "nginx.conf".into(),
                parent_dir,
                local_path.clone(),
                initial,
            )
            .unwrap();

        // Identical rewrite produces no upload.
        fs::write(&local_path, b"worker_processes 1;\n").unwrap();
        assert!(session.check_file_changed(id).unwrap().is_none());

        // Real modification triggers exactly one upload; a duplicate event while in-flight is skipped.
        fs::write(&local_path, b"worker_processes auto;\n").unwrap();
        let pending = session
            .check_file_changed(id)
            .unwrap()
            .expect("modified content must trigger upload");
        assert_eq!(pending.remote_path, remote);
        assert!(session.check_file_changed(id).unwrap().is_none());

        // After upload succeeds, the new hash becomes the baseline.
        session.mark_upload_succeeded(id, pending.digest);
        assert!(session.check_file_changed(id).unwrap().is_none());

        // Cleanup removes cleanly synced file and empty session directory.
        let retained = session.cleanup_all();
        assert!(retained.is_empty());
        assert!(!local_path.exists());
        assert!(!root.exists());
    }

    #[test]
    fn closing_during_debounce_keeps_the_unsynced_file() {
        let root = unique_temp_root("debounce");
        let mut edits = EditWatchSession::with_root(root.clone(), MAX_LOCAL_EDIT_BYTES, |_| {});
        let remote = RemotePath::absolute("/doc").unwrap();
        let (id, dir, file) = edits.prepare_scratch_path(&remote, b"doc").unwrap();
        fs::write(&file, b"one").unwrap();
        edits
            .register_watched_file(
                id,
                remote,
                "doc".into(),
                dir,
                file.clone(),
                ContentFingerprint::from_bytes(b"one"),
            )
            .unwrap();
        fs::write(&file, b"two").unwrap();
        let first = edits.check_file_changed(id).unwrap().unwrap();
        fs::write(&file, b"three").unwrap();
        assert_eq!(first.contents, b"two");
        assert!(edits.check_file_changed(id).unwrap().is_none());
        assert!(matches!(edits.prepare_retry(id), Err(EditWatchError::Busy)));
        edits.mark_upload_succeeded(id, first.digest).unwrap();
        let next = edits.check_file_changed(id).unwrap().unwrap();
        assert_eq!(next.contents, b"three");
        edits.mark_upload_succeeded(id, next.digest).unwrap();
        fs::write(&file, b"four!").unwrap();
        assert_eq!(edits.stop_watching(id), Some(file.clone()));
        assert_eq!(fs::read(file).unwrap(), b"four!");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_upload_retains_local_temp_file_on_cleanup() {
        let root = unique_temp_root("retain");
        let local_path;
        {
            let mut session =
                EditWatchSession::with_root(root.clone(), MAX_LOCAL_EDIT_BYTES, |_| {});
            let remote = RemotePath::absolute("/srv/app/.env").unwrap();
            let (id, parent_dir, path) = session.prepare_scratch_path(&remote, b".env").unwrap();
            local_path = path.clone();
            fs::write(&local_path, b"PORT=3000\n").unwrap();
            let initial = ContentFingerprint::from_file(&local_path, MAX_LOCAL_EDIT_BYTES).unwrap();
            session
                .register_watched_file(
                    id,
                    remote,
                    ".env".into(),
                    parent_dir,
                    local_path.clone(),
                    initial,
                )
                .unwrap();

            fs::write(&local_path, b"PORT=8080\n").unwrap();
            let _pending = session.check_file_changed(id).unwrap().unwrap();
            session.mark_upload_failed(id, "The SSH session has closed.".into());
        }
        // After Drop / cleanup_all, the edited local file MUST still exist with user's changes!
        assert!(local_path.exists());
        assert_eq!(fs::read_to_string(&local_path).unwrap(), "PORT=8080\n");

        // Clean up test temp directory manually.
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_quoted_editor_commands_without_shell() {
        assert_eq!(
            parse_editor_command(r#""C:\Program Files\VS Code\Code.exe" --wait --reuse-window"#),
            vec![
                r"C:\Program Files\VS Code\Code.exe",
                "--wait",
                "--reuse-window"
            ]
        );
        assert_eq!(parse_editor_command("code --wait"), vec!["code", "--wait"]);
        assert!(parse_editor_command("   ").is_empty());
    }

    #[test]
    fn sha256_matches_standard_vector() {
        let digest = sha256_digest(b"abc");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
