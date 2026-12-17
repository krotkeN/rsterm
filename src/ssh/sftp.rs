use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use russh::{ChannelMsg, client::Handle};
use russh_sftp::{
    client::{SftpSession, error::Error as ProtocolError},
    protocol::{FileAttributes, FileType, OpenFlags, StatusCode},
};
use tokio::{
    fs::{self, File},
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    runtime,
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::domain::transfer::{
    SftpEntry, SftpKind, SftpSort, TransferDirection, TransferId, TransferProgress, TransferStatus,
    remote_path::{PathError, display_name},
};

use super::client::{Connection, SshHandler};

pub use crate::domain::transfer::remote_path::RemotePath;

const CHUNK_SIZE: usize = 32 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const SUBSYSTEM_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum SftpError {
    #[error("The SSH session has closed.")]
    Disconnected,
    #[error("The server refused its SFTP subsystem.")]
    Unavailable,
    #[error("The SFTP subsystem did not respond.")]
    Timeout,
    #[error("SSH channel error: {0}")]
    Channel(#[from] russh::Error),
    #[error("SFTP error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("{0}")]
    Path(#[from] PathError),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("Select a regular local file to upload.")]
    InvalidLocalFile,
    #[error("The remote destination already exists.")]
    DestinationExists,
    #[error("The remote item is not a regular file.")]
    InvalidRemoteFile,
    #[error(
        "File is too large for local editing ({actual} bytes exceeds the {limit} MiB limit). Download it instead."
    )]
    EditTooLarge { actual: u64, limit: u64 },
    #[error("The transfer was cancelled.")]
    Cancelled,
    #[error("Could not create a unique temporary file.")]
    TemporaryName,
    #[error("{failure} Could not remove the partial transfer at {path}: {cleanup}")]
    Cleanup {
        failure: Box<SftpError>,
        path: String,
        cleanup: String,
    },
}

#[derive(Clone)]
pub struct SftpAccess {
    runtime: runtime::Handle,
    connection: watch::Receiver<Option<Weak<Connection>>>,
}

impl SftpAccess {
    pub(super) fn new(
        runtime: runtime::Handle,
        connection: watch::Receiver<Option<Weak<Connection>>>,
    ) -> Self {
        Self {
            runtime,
            connection,
        }
    }

    pub fn spawn<T: Send + 'static>(
        &self,
        task: impl Future<Output = T> + Send + 'static,
    ) -> JoinHandle<T> {
        self.runtime.spawn(task)
    }

    pub async fn open(&self) -> Result<SftpClient, SftpError> {
        let handle = self
            .connection
            .borrow()
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or(SftpError::Disconnected)?;
        open_subsystem(&handle.handle).await
    }

    pub fn start_transfer(
        &self,
        sftp: SftpClient,
        id: TransferId,
        request: TransferRequest,
    ) -> (TransferControl, watch::Receiver<TransferProgress>) {
        let cancel = CancellationToken::new();
        let progress = TransferProgress::queued(id, request.name(), request.direction());
        let (sender, receiver) = watch::channel(progress.clone());
        self.spawn(run_transfer(
            sftp,
            request,
            cancel.clone(),
            sender,
            progress,
        ));
        (TransferControl(cancel), receiver)
    }
}

async fn open_subsystem(handle: &Handle<SshHandler>) -> Result<SftpClient, SftpError> {
    let mut channel = timeout(SUBSYSTEM_TIMEOUT, handle.channel_open_session())
        .await
        .map_err(|_| SftpError::Timeout)??;

    let response = timeout(SUBSYSTEM_TIMEOUT, async {
        channel.request_subsystem(true, "sftp").await?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(()),
                Some(ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close) | None => {
                    return Err(SftpError::Unavailable);
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap_or(Err(SftpError::Timeout));
    if let Err(error) = response {
        let _ = timeout(Duration::from_secs(1), channel.close()).await;
        return Err(error);
    }

    let session = timeout(SUBSYSTEM_TIMEOUT, SftpSession::new(channel.into_stream()))
        .await
        .map_err(|_| SftpError::Timeout)??;
    session.set_timeout(SUBSYSTEM_TIMEOUT.as_secs());
    Ok(SftpClient(Arc::new(session)))
}

#[derive(Clone)]
pub struct SftpClient(Arc<SftpSession>);

pub struct Listing {
    pub path: RemotePath,
    pub entries: Vec<SftpEntry>,
}

impl SftpClient {
    pub async fn home(&self) -> Result<RemotePath, SftpError> {
        Ok(RemotePath::absolute(self.0.canonicalize(".").await?)?)
    }

    pub async fn list(&self, path: RemotePath, sort: SftpSort) -> Result<Listing, SftpError> {
        let path = RemotePath::absolute(self.0.canonicalize(path.as_bytes()).await?)?;
        let mut entries: Vec<_> = self
            .0
            .read_dir(path.as_bytes())
            .await?
            .filter_map(|entry| {
                let name = entry.file_name().into_bytes();
                let path = path.child(&name).ok()?;
                let attrs = entry.metadata();
                let kind = match attrs.file_type() {
                    FileType::Dir => SftpKind::Directory,
                    FileType::File => SftpKind::File,
                    FileType::Symlink => SftpKind::Symlink { target: None },
                    FileType::Other => SftpKind::Other,
                };
                Some(SftpEntry {
                    name,
                    path,
                    kind,
                    size: attrs.size,
                    permissions: attrs.permissions.map(|mode| mode & 0o7777),
                    modified: attrs.mtime,
                })
            })
            .collect();

        let links = entries
            .iter_mut()
            .filter(|entry| matches!(entry.kind, SftpKind::Symlink { .. }))
            .collect::<Vec<_>>();
        let mut links = links.into_iter();
        loop {
            let mut reads = JoinSet::new();
            let batch: Vec<_> = links.by_ref().take(8).collect();
            if batch.is_empty() {
                break;
            }
            for (index, entry) in batch.iter().enumerate() {
                let session = self.0.clone();
                let path = entry.path.clone();
                reads.spawn(async move {
                    let target = session.read_link(path.as_bytes()).await.ok();
                    (index, target)
                });
            }
            let mut batch = batch;
            while let Some(result) = reads.join_next().await {
                if let Ok((index, Some(target))) = result {
                    batch[index].kind = SftpKind::Symlink {
                        target: Some(target.into_bytes()),
                    };
                }
            }
        }
        sort.sort(&mut entries);
        Ok(Listing { path, entries })
    }

    pub async fn is_directory(&self, path: &RemotePath) -> Result<bool, SftpError> {
        Ok(self.0.metadata(path.as_bytes()).await?.is_dir())
    }

    pub async fn mkdir(&self, path: &RemotePath) -> Result<(), SftpError> {
        self.0.create_dir(path.as_bytes()).await?;
        Ok(())
    }

    pub async fn ensure_directory(&self, path: &RemotePath) -> Result<(), SftpError> {
        match self.0.create_dir(path.as_bytes()).await {
            Ok(()) => Ok(()),
            Err(err) => {
                if self.is_directory(path).await.unwrap_or(false) {
                    Ok(())
                } else {
                    Err(err.into())
                }
            }
        }
    }

    /// Downloads a remote regular file into `local` for Edit-on-Save while enforcing `max_bytes`.
    pub async fn download_for_edit(
        &self,
        remote: &RemotePath,
        local: &Path,
        max_bytes: u64,
    ) -> Result<u64, SftpError> {
        let metadata = self.0.metadata(remote.as_bytes()).await?;
        if metadata.permissions.is_some() && !metadata.is_regular() {
            return Err(SftpError::InvalidRemoteFile);
        }
        let limit_mib = (max_bytes / (1024 * 1024)).max(1);
        if let Some(size) = metadata.size
            && size > max_bytes
        {
            return Err(SftpError::EditTooLarge {
                actual: size,
                limit: limit_mib,
            });
        }
        let mut source = self.0.open(remote.as_bytes()).await?;
        let temporary = local.with_file_name(temporary_name()?);
        let mut destination = File::create_new(&temporary).await?;
        let mut buffer = vec![0u8; CHUNK_SIZE];
        let mut total: u64 = 0;

        let copied: Result<(), SftpError> = async {
            loop {
                let count = source.read(&mut buffer).await?;
                if count == 0 {
                    return Ok(());
                }
                total = total.saturating_add(count as u64);
                if total > max_bytes {
                    return Err(SftpError::EditTooLarge {
                        actual: total,
                        limit: limit_mib,
                    });
                }
                destination.write_all(&buffer[..count]).await?;
            }
        }
        .await;
        let flushed = destination.flush().await;
        drop(destination);
        let result = async {
            copied?;
            flushed?;
            source.close().await?;
            fs::rename(&temporary, local).await?;
            Ok(())
        }
        .await;
        if let Err(failure) = result {
            let cleanup = fs::remove_file(&temporary).await;
            return Err(cleanup_error(
                failure,
                temporary.display().to_string(),
                cleanup,
            ));
        }
        Ok(total)
    }

    pub async fn rename(&self, old: &RemotePath, new: &RemotePath) -> Result<(), SftpError> {
        if old != new {
            self.ensure_absent(new).await?;
            self.0.rename(old.as_bytes(), new.as_bytes()).await?;
        }
        Ok(())
    }

    pub async fn remove(&self, entry: &SftpEntry) -> Result<(), SftpError> {
        if entry.directory() {
            self.0.remove_dir(entry.path.as_bytes()).await?;
        } else {
            self.0.remove_file(entry.path.as_bytes()).await?;
        }
        Ok(())
    }

    async fn ensure_absent(&self, path: &RemotePath) -> Result<(), SftpError> {
        match self.0.symlink_metadata(path.as_bytes()).await {
            Err(ProtocolError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                Ok(())
            }
            Err(error) => Err(error.into()),
            Ok(_) => Err(SftpError::DestinationExists),
        }
    }

    async fn upload(
        &self,
        local: &Path,
        remote: &RemotePath,
        reporter: &mut ProgressReporter,
    ) -> Result<(), SftpError> {
        let metadata = fs::metadata(local).await?;
        if !metadata.is_file() {
            return Err(SftpError::InvalidLocalFile);
        }
        reporter.start(Some(metadata.len()));
        self.upload_file_no_start(local, remote, reporter).await
    }

    async fn upload_file_no_start(
        &self,
        local: &Path,
        remote: &RemotePath,
        reporter: &mut ProgressReporter,
    ) -> Result<(), SftpError> {
        let mut source = File::open(local).await?;
        let metadata = source.metadata().await?;
        if !metadata.is_file() {
            return Err(SftpError::InvalidLocalFile);
        }
        self.ensure_absent(remote).await?;
        reporter.check_cancelled()?;
        let parent = remote.parent().ok_or(PathError::InvalidName)?;
        let temporary = parent.child(temporary_name()?)?;
        let mut destination = self
            .0
            .open_with_flags(
                temporary.as_bytes(),
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
            )
            .await?;

        let copied = copy(&mut source, &mut destination, reporter).await;
        let result = async {
            let closed = destination.close().await;
            copied?;
            closed?;
            reporter.check_cancelled()?;
            self.rename(&temporary, remote).await
        }
        .await;
        if let Err(failure) = result {
            let cleanup = self.0.remove_file(temporary.as_bytes()).await;
            return Err(cleanup_error(failure, temporary.to_string(), cleanup));
        }
        Ok(())
    }

    async fn upload_overwrite(
        &self,
        mut contents: &[u8],
        remote: &RemotePath,
        reporter: &mut ProgressReporter,
    ) -> Result<(), SftpError> {
        reporter.start(Some(contents.len() as u64));
        reporter.check_cancelled()?;
        let original = self.0.symlink_metadata(remote.as_bytes()).await?;
        if !original.is_regular() {
            return Err(SftpError::InvalidRemoteFile);
        }
        let temporary = remote
            .parent()
            .ok_or(PathError::InvalidName)?
            .child(temporary_name()?)?;
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(original.permissions.unwrap_or(0o600) & 0o777);
        let mut destination = self
            .0
            .open_with_flags_and_attributes(
                temporary.as_bytes(),
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                attrs.clone(),
            )
            .await?;
        let result = async {
            let copied = copy(&mut contents, &mut destination, reporter).await;
            let closed = destination.close().await;
            copied?;
            closed?;
            let staged = self.0.symlink_metadata(temporary.as_bytes()).await?;
            if staged.permissions.map(|p| p & 0o777) != attrs.permissions {
                self.0.set_metadata(temporary.as_bytes(), attrs).await?;
            }
            reporter.check_cancelled()?;
            // Never remove or truncate the original. Servers without replacement
            // support can safely reject the ordinary rename and leave a retryable edit.
            if !self
                .0
                .posix_rename(temporary.as_bytes(), remote.as_bytes())
                .await?
            {
                self.0
                    .rename(temporary.as_bytes(), remote.as_bytes())
                    .await?;
            }
            Ok(())
        }
        .await;
        if let Err(failure) = result {
            let cleanup = self.0.remove_file(temporary.as_bytes()).await;
            return Err(cleanup_error(failure, temporary.to_string(), cleanup));
        }
        Ok(())
    }

    async fn upload_directory(
        &self,
        local_root: &Path,
        remote_root: &RemotePath,
        reporter: &mut ProgressReporter,
    ) -> Result<(), SftpError> {
        let root_owned = local_root.to_path_buf();
        let remote_owned = remote_root.clone();
        let plan = tokio::task::spawn_blocking(move || {
            collect_directory_upload_plan(&root_owned, &remote_owned)
        })
        .await
        .map_err(|_| SftpError::InvalidLocalFile)??;

        reporter.start(Some(plan.total_bytes));
        reporter.check_cancelled()?;
        self.ensure_directory(remote_root).await?;
        for dir in &plan.directories {
            reporter.check_cancelled()?;
            self.ensure_directory(dir).await?;
        }
        for (local_file, remote_file) in &plan.files {
            reporter.check_cancelled()?;
            self.upload_file_no_start(local_file, remote_file, reporter)
                .await?;
        }
        Ok(())
    }

    async fn download(
        &self,
        overwrite: bool,
        remote: &RemotePath,
        local: &Path,
        reporter: &mut ProgressReporter,
    ) -> Result<(), SftpError> {
        let metadata = self.0.metadata(remote.as_bytes()).await?;
        if metadata.permissions.is_some() && !metadata.is_regular() {
            return Err(SftpError::InvalidRemoteFile);
        }
        reporter.start(metadata.size);
        reporter.check_cancelled()?;
        let mut source = self.0.open(remote.as_bytes()).await?;
        let temporary = local.with_file_name(temporary_name()?);
        let mut destination = File::create_new(&temporary).await?;

        let copied = copy(&mut source, &mut destination, reporter).await;
        let flushed = destination.flush().await;
        drop(destination);
        let result = async {
            copied?;
            flushed?;
            source.close().await?;
            reporter.check_cancelled()?;
            if overwrite {
                fs::rename(&temporary, local).await?;
            } else {
                // Publish atomically only if the destination still does not exist.
                fs::hard_link(&temporary, local).await?;
                fs::remove_file(&temporary).await?;
            }
            Ok(())
        }
        .await;
        if let Err(failure) = result {
            let cleanup = fs::remove_file(&temporary).await;
            return Err(cleanup_error(
                failure,
                temporary.display().to_string(),
                cleanup,
            ));
        }
        Ok(())
    }
}

fn cleanup_error<E: std::fmt::Display>(
    failure: SftpError,
    path: String,
    cleanup: Result<(), E>,
) -> SftpError {
    match cleanup {
        Ok(()) => failure,
        Err(error) => SftpError::Cleanup {
            failure: Box::new(failure),
            path,
            cleanup: error.to_string(),
        },
    }
}

fn temporary_name() -> Result<String, SftpError> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| SftpError::TemporaryName)?;
    Ok(format!(".rsterm-{:032x}.part", u128::from_le_bytes(random)))
}

pub enum TransferRequest {
    Upload {
        local: PathBuf,
        directory: RemotePath,
    },
    UploadOverwrite {
        contents: Vec<u8>,
        remote: RemotePath,
        name: String,
    },
    Download {
        overwrite: bool,
        remote: RemotePath,
        name: Vec<u8>,
        local: PathBuf,
    },
}

impl TransferRequest {
    fn name(&self) -> String {
        match self {
            Self::Upload { local, .. } => local.file_name().map_or_else(
                || "Local file".into(),
                |name| display_name(name.as_encoded_bytes()),
            ),
            Self::UploadOverwrite { name, .. } => name.clone(),
            Self::Download { name, .. } => display_name(name),
        }
    }

    fn direction(&self) -> TransferDirection {
        match self {
            Self::Upload { .. } | Self::UploadOverwrite { .. } => TransferDirection::Upload,
            Self::Download { .. } => TransferDirection::Download,
        }
    }
}

pub struct TransferControl(CancellationToken);

impl TransferControl {
    pub fn cancel(&self) {
        self.0.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

impl Drop for TransferControl {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct ProgressReporter {
    cancel: CancellationToken,
    sender: watch::Sender<TransferProgress>,
    progress: TransferProgress,
    last_sample: Instant,
    bytes: u64,
}

impl ProgressReporter {
    fn check_cancelled(&self) -> Result<(), SftpError> {
        if self.cancel.is_cancelled() {
            Err(SftpError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn start(&mut self, total: Option<u64>) {
        self.last_sample = Instant::now();
        self.progress.start(total);
        self.sender.send_replace(self.progress.clone());
    }

    fn advance(&mut self, count: usize) {
        self.bytes += count as u64;
        if self.last_sample.elapsed() >= PROGRESS_INTERVAL {
            self.sample();
            self.sender.send_replace(self.progress.clone());
        }
    }

    fn sample(&mut self) {
        let now = Instant::now();
        self.progress.sample(self.bytes, now - self.last_sample);
        self.last_sample = now;
    }
}

async fn copy(
    source: &mut (impl AsyncRead + Unpin),
    destination: &mut (impl AsyncWrite + Unpin),
    reporter: &mut ProgressReporter,
) -> Result<(), SftpError> {
    let mut buffer = vec![0; CHUNK_SIZE];
    loop {
        let count = tokio::select! {
            biased;
            _ = reporter.cancel.cancelled() => return Err(SftpError::Cancelled),
            read = source.read(&mut buffer) => read?,
        };
        if count == 0 {
            return Ok(());
        }
        tokio::select! {
            biased;
            _ = reporter.cancel.cancelled() => return Err(SftpError::Cancelled),
            written = destination.write_all(&buffer[..count]) => written?,
        }
        reporter.advance(count);
    }
}

async fn run_transfer(
    sftp: SftpClient,
    request: TransferRequest,
    cancel: CancellationToken,
    sender: watch::Sender<TransferProgress>,
    progress: TransferProgress,
) {
    let mut reporter = ProgressReporter {
        cancel,
        sender,
        progress,
        last_sample: Instant::now(),
        bytes: 0,
    };
    let result = async {
        reporter.check_cancelled()?;
        match request {
            TransferRequest::Upload { local, directory } => {
                let name = local.file_name().ok_or(SftpError::InvalidLocalFile)?;
                let remote = directory.child(name.as_encoded_bytes())?;
                let meta = fs::symlink_metadata(&local).await?;
                if meta.is_dir() {
                    sftp.upload_directory(&local, &remote, &mut reporter).await
                } else {
                    sftp.upload(&local, &remote, &mut reporter).await
                }
            }
            TransferRequest::UploadOverwrite {
                contents, remote, ..
            } => {
                sftp.upload_overwrite(&contents, &remote, &mut reporter)
                    .await
            }
            TransferRequest::Download {
                remote,
                local,
                overwrite,
                ..
            } => {
                sftp.download(overwrite, &remote, &local, &mut reporter)
                    .await
            }
        }
    }
    .await;
    reporter.sample();
    reporter.progress.finish(match result {
        Ok(()) => TransferStatus::Completed,
        Err(SftpError::Cancelled) => TransferStatus::Cancelled,
        Err(error) => TransferStatus::Failed(error.to_string()),
    });
    reporter.sender.send_replace(reporter.progress);
}

struct DirectoryUploadPlan {
    directories: Vec<RemotePath>,
    files: Vec<(PathBuf, RemotePath)>,
    total_bytes: u64,
}

fn collect_directory_upload_plan(
    local_root: &Path,
    remote_root: &RemotePath,
) -> Result<DirectoryUploadPlan, SftpError> {
    let mut plan = DirectoryUploadPlan {
        directories: Vec::new(),
        files: Vec::new(),
        total_bytes: 0,
    };
    let mut stack = vec![(local_root.to_path_buf(), remote_root.clone())];
    while let Some((local_dir, remote_dir)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&local_dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let remote_child = remote_dir.child(entry.file_name().as_encoded_bytes())?;
            if meta.is_dir() {
                plan.directories.push(remote_child.clone());
                stack.push((path, remote_child));
            } else if meta.is_file() {
                plan.total_bytes = plan.total_bytes.saturating_add(meta.len());
                plan.files.push((path, remote_child));
            }
        }
    }
    Ok(plan)
}

#[cfg(test)]
pub(super) mod fixture;
#[cfg(test)]
mod tests;
