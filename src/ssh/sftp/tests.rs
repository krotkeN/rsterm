use super::{fixture::MemorySftp, *};

struct TempDir(PathBuf);

impl TempDir {
    async fn new() -> Self {
        let path = std::env::temp_dir().join(temporary_name().unwrap());
        fs::create_dir(&path).await.unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn session() -> SftpClient {
    let (client, server) = tokio::io::duplex(128 * 1024);
    russh_sftp::server::run(server, MemorySftp::new()).await;
    SftpClient(Arc::new(SftpSession::new(client).await.unwrap()))
}

fn start(
    sftp: &SftpClient,
    id: u64,
    request: TransferRequest,
) -> (TransferControl, watch::Receiver<TransferProgress>) {
    let (_, connection) = watch::channel(None);
    let access = SftpAccess::new(runtime::Handle::current(), connection);
    access.start_transfer(sftp.clone(), TransferId(id), request)
}

async fn finished(receiver: &mut watch::Receiver<TransferProgress>) -> TransferProgress {
    timeout(Duration::from_secs(8), async {
        receiver
            .wait_for(|progress| !progress.status.is_running())
            .await
            .unwrap()
            .clone()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn mock_subsystem_lists_and_round_trips_a_streamed_file() {
    let local = TempDir::new().await;
    let sftp = session().await;
    let home = sftp.home().await.unwrap();
    assert_eq!(home.as_bytes(), b"/home/fixture");
    let listing = sftp.list(home.clone(), SftpSort::default()).await.unwrap();
    assert!(listing.entries[0].directory());
    assert!(listing.entries.iter().any(|item| item.hidden()));
    assert!(
        listing
            .entries
            .iter()
            .any(|item| item.name == b"invalid-\xff")
    );
    assert!(listing.entries.iter().any(|item| matches!(
        &item.kind,
        SftpKind::Symlink { target: Some(target) } if target == b"/home/fixture/report.txt"
    )));

    let data: Vec<_> = (0..196_613).map(|offset| (offset % 251) as u8).collect();
    let local_path = local.join("upload.bin");
    fs::write(&local_path, &data).await.unwrap();
    let folder = home.child("transfer-test").unwrap();
    sftp.mkdir(&folder).await.unwrap();
    let (_upload, mut events) = start(
        &sftp,
        1,
        TransferRequest::Upload {
            local: local_path.clone(),
            directory: folder.clone(),
        },
    );
    let outcome = finished(&mut events).await;
    assert_eq!(outcome.status, TransferStatus::Completed);
    assert_eq!(outcome.bytes, data.len() as u64);
    let uploaded = folder.child("upload.bin").unwrap();
    let renamed = folder.child("renamed.bin").unwrap();
    sftp.rename(&uploaded, &renamed).await.unwrap();
    let listing = sftp
        .list(folder.clone(), SftpSort::default())
        .await
        .unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].name, b"renamed.bin");
    assert_eq!(listing.entries[0].size, Some(data.len() as u64));

    let download = local.join("download.bin");
    let (_download, mut events) = start(
        &sftp,
        2,
        TransferRequest::Download {
            overwrite: false,
            remote: renamed,
            name: b"renamed.bin".to_vec(),
            local: download.clone(),
        },
    );
    assert_eq!(
        finished(&mut events).await.status,
        TransferStatus::Completed
    );
    assert_eq!(fs::read(download).await.unwrap(), data);
    sftp.remove(&listing.entries[0]).await.unwrap();
    let home = sftp.list(home, SftpSort::default()).await.unwrap();
    let entry = home
        .entries
        .iter()
        .find(|entry| entry.path == folder)
        .unwrap();
    sftp.remove(entry).await.unwrap();
}

#[tokio::test]
async fn cancelling_a_live_download_removes_the_partial_file_and_preserves_the_destination() {
    let local = TempDir::new().await;
    let sftp = session().await;
    let home = sftp.home().await.unwrap();
    let existing = local.join("existing.bin");
    fs::write(&existing, b"original file").await.unwrap();
    let (slow, mut events) = start(
        &sftp,
        1,
        TransferRequest::Download {
            overwrite: false,
            remote: home.child("slow.bin").unwrap(),
            name: b"slow.bin".to_vec(),
            local: existing.clone(),
        },
    );
    let independent = local.join("report.txt");
    let (_fast, mut fast_events) = start(
        &sftp,
        2,
        TransferRequest::Download {
            overwrite: false,
            remote: home.child("report.txt").unwrap(),
            name: b"report.txt".to_vec(),
            local: independent.clone(),
        },
    );

    timeout(
        Duration::from_secs(5),
        events.wait_for(|progress| progress.bytes >= CHUNK_SIZE as u64),
    )
    .await
    .unwrap()
    .unwrap();
    slow.cancel();
    assert_eq!(
        finished(&mut events).await.status,
        TransferStatus::Cancelled
    );
    assert_eq!(
        finished(&mut fast_events).await.status,
        TransferStatus::Completed
    );
    let (_collision, mut collision) = start(
        &sftp,
        3,
        TransferRequest::Download {
            overwrite: false,
            remote: home.child("report.txt").unwrap(),
            name: b"report.txt".to_vec(),
            local: existing.clone(),
        },
    );
    assert_ne!(
        finished(&mut collision).await.status,
        TransferStatus::Completed
    );
    assert_eq!(fs::read(existing).await.unwrap(), b"original file");
    assert_eq!(fs::read(independent).await.unwrap(), b"sftp fixture\r\n");
    let mut listing = fs::read_dir(&local.0).await.unwrap();
    while let Some(file) = listing.next_entry().await.unwrap() {
        assert!(!file.file_name().to_string_lossy().ends_with(".part"));
    }
}

#[tokio::test]
async fn rejected_replacement_keeps_original_and_cleans_up_staged_file() {
    let local = TempDir::new().await;
    let sftp = session().await;
    let home = sftp.home().await.unwrap();
    let target = home.child("report.txt").unwrap();
    let before = sftp.list(home.clone(), SftpSort::default()).await.unwrap();
    let (_control, mut events) = start(
        &sftp,
        4,
        TransferRequest::UploadOverwrite {
            remote: target.clone(),
            name: "report.txt".into(),
            contents: b"unsaved".to_vec(),
        },
    );
    assert_ne!(
        finished(&mut events).await.status,
        TransferStatus::Completed
    );
    let after = sftp.list(home, SftpSort::default()).await.unwrap();
    assert_eq!(before.entries.len(), after.entries.len());
    let saved = local.join("saved");
    sftp.download_for_edit(&target, &saved, 1024).await.unwrap();
    assert_eq!(fs::read(saved).await.unwrap(), b"sftp fixture\r\n");
}

#[tokio::test]
async fn upload_directory_recursively_and_replace_edited_file() {
    let local = TempDir::new().await;
    let sftp = session().await;
    let home = sftp.home().await.unwrap();

    let bundle = local.join("site");
    let nested = bundle.join("assets").join("css");
    fs::create_dir_all(&nested).await.unwrap();
    fs::write(bundle.join("index.html"), b"<h1>hello</h1>")
        .await
        .unwrap();
    fs::write(nested.join("app.css"), b"body{margin:0}")
        .await
        .unwrap();

    let (_dir_ctrl, mut dir_events) = start(
        &sftp,
        10,
        TransferRequest::Upload {
            local: bundle.clone(),
            directory: home.clone(),
        },
    );
    let outcome = finished(&mut dir_events).await;
    assert_eq!(outcome.status, TransferStatus::Completed);
    assert_eq!(
        outcome.bytes,
        (b"<h1>hello</h1>".len() + b"body{margin:0}".len()) as u64
    );

    let remote_css = home
        .child("site")
        .unwrap()
        .child("assets")
        .unwrap()
        .child("css")
        .unwrap()
        .child("app.css")
        .unwrap();
    let edited_local = local.join("edited.css");
    let bytes = sftp
        .download_for_edit(&remote_css, &edited_local, 5 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(bytes, b"body{margin:0}".len() as u64);
    assert_eq!(fs::read(&edited_local).await.unwrap(), b"body{margin:0}");

    // Stage an edit and replace the completed file.
    fs::write(&edited_local, b"body{margin:8px;}")
        .await
        .unwrap();
    let (_ov_ctrl, mut ov_events) = start(
        &sftp,
        11,
        TransferRequest::UploadOverwrite {
            contents: fs::read(&edited_local).await.unwrap(),
            remote: remote_css.clone(),
            name: "app.css".into(),
        },
    );
    assert_eq!(
        finished(&mut ov_events).await.status,
        TransferStatus::Completed
    );

    let verify = local.join("verify.css");
    sftp.download_for_edit(&remote_css, &verify, 5 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(fs::read(&verify).await.unwrap(), b"body{margin:8px;}");

    // Size cap rejects oversized edit download cleanly.
    let err = sftp
        .download_for_edit(&remote_css, &local.join("too_big.css"), 4)
        .await
        .expect_err("files exceeding max_bytes must fail");
    assert!(matches!(err, SftpError::EditTooLarge { .. }));
}
