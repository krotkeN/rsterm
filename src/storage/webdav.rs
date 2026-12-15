//! Async WebDAV `SyncTransport` adapter supporting Nextcloud, OpenCloud, and standard WebDAV
//! servers over `reqwest` (rustls + aws-lc-sys + rustls-platform-verifier).

use std::time::Duration;

use reqwest::{
    Client, Method, StatusCode,
    header::{CONTENT_TYPE, ETAG, IF_MATCH, IF_NONE_MATCH},
};
use zeroize::Zeroizing;

use super::sync_transport::{SyncError, SyncFuture, SyncTransport, validate_webdav_url};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// WebDAV transport using HTTP Basic Auth / App Password and ETag optimistic concurrency.
#[derive(Clone)]
pub struct WebDavTransport {
    client: Client,
    folder_url: String,
    username: String,
    password: Zeroizing<String>,
}

impl WebDavTransport {
    pub fn new(
        folder_url: &str,
        username: String,
        password: Zeroizing<String>,
    ) -> Result<Self, SyncError> {
        let info = validate_webdav_url(folder_url)?;
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("rsterm/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|err| SyncError::Network(err.to_string()))?;
        Ok(Self {
            client,
            folder_url: info.normalized_url,
            username: username.trim().to_owned(),
            password,
        })
    }

    fn blob_url(&self, blob_name: &str) -> String {
        format!("{}/{}", self.folder_url, blob_name.trim_start_matches('/'))
    }

    fn folder_probe_url(&self) -> String {
        format!("{}/", self.folder_url)
    }

    fn apply_auth(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.username.is_empty() && self.password.is_empty() {
            builder
        } else {
            builder.basic_auth(&self.username, Some(self.password.as_str()))
        }
    }
}

impl SyncTransport for WebDavTransport {
    fn test_connection(&self) -> SyncFuture<'_, ()> {
        Box::pin(async move {
            let propfind = Method::from_bytes(b"PROPFIND")
                .map_err(|err| SyncError::Network(err.to_string()))?;
            let response = self
                .apply_auth(
                    self.client
                        .request(propfind, self.folder_probe_url())
                        .header("Depth", "0"),
                )
                .send()
                .await
                .map_err(|err| SyncError::Network(err.to_string()))?;

            let status = response.status();
            if status.is_success() {
                return Ok(());
            }
            if status == StatusCode::METHOD_NOT_ALLOWED {
                let opt_resp = self
                    .apply_auth(
                        self.client
                            .request(Method::OPTIONS, self.folder_probe_url()),
                    )
                    .send()
                    .await
                    .map_err(|err| SyncError::Network(err.to_string()))?;
                return map_probe_status(opt_resp.status());
            }
            map_probe_status(status)
        })
    }

    fn pull(&self, blob_name: &str) -> SyncFuture<'_, Option<(Vec<u8>, Option<String>)>> {
        let url = self.blob_url(blob_name);
        Box::pin(async move {
            let response = self
                .apply_auth(self.client.get(url))
                .send()
                .await
                .map_err(|err| SyncError::Network(err.to_string()))?;

            let status = response.status();
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                return Err(SyncError::Unauthorized);
            }
            if !status.is_success() {
                return Err(SyncError::ServerError {
                    status: status.as_u16(),
                    message: status
                        .canonical_reason()
                        .unwrap_or("Unexpected response")
                        .to_owned(),
                });
            }
            let etag = extract_etag(response.headers());
            let body = response
                .bytes()
                .await
                .map_err(|err| SyncError::Network(err.to_string()))?;
            Ok(Some((body.to_vec(), etag)))
        })
    }

    fn push(
        &self,
        blob_name: &str,
        bytes: Vec<u8>,
        if_match: Option<&str>,
    ) -> SyncFuture<'_, Option<String>> {
        let url = self.blob_url(blob_name);
        let if_match_owned = if_match.map(str::to_owned);
        Box::pin(async move {
            let mut req = self
                .apply_auth(self.client.put(&url))
                .header(CONTENT_TYPE, "application/json")
                .body(bytes);
            if let Some(etag) = if_match_owned.as_deref() {
                req = req.header(IF_MATCH, etag);
            } else {
                req = req.header(IF_NONE_MATCH, "*");
            }

            let response = req
                .send()
                .await
                .map_err(|err| SyncError::Network(err.to_string()))?;

            let status = response.status();
            if status == StatusCode::PRECONDITION_FAILED {
                return Err(SyncError::PreconditionFailed);
            }
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                return Err(SyncError::Unauthorized);
            }
            if matches!(status, StatusCode::NOT_FOUND | StatusCode::CONFLICT) {
                return Err(SyncError::NotFound);
            }
            if !status.is_success() {
                return Err(SyncError::ServerError {
                    status: status.as_u16(),
                    message: status
                        .canonical_reason()
                        .unwrap_or("Unexpected response")
                        .to_owned(),
                });
            }

            let mut etag = extract_etag(response.headers());
            if etag.is_none()
                && let Ok(head_resp) = self.apply_auth(self.client.head(&url)).send().await
                && head_resp.status().is_success()
            {
                etag = extract_etag(head_resp.headers());
            }
            Ok(etag)
        })
    }
}

fn map_probe_status(status: StatusCode) -> Result<(), SyncError> {
    if status.is_success() {
        Ok(())
    } else if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        Err(SyncError::Unauthorized)
    } else if status == StatusCode::NOT_FOUND {
        Err(SyncError::NotFound)
    } else {
        Err(SyncError::ServerError {
            status: status.as_u16(),
            message: status
                .canonical_reason()
                .unwrap_or("Unexpected response")
                .to_owned(),
        })
    }
}

fn extract_etag(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use crate::{
        domain::host::{Host, HostPlacement},
        storage::{
            keyring::MemorySecretStore,
            sync_crypto::{DerivedSyncKeys, generate_sync_key},
            sync_transport::{SyncCycleInput, run_sync_cycle},
            vault::{SecretChange, Vault},
        },
    };

    use super::*;

    struct MockWebDavState {
        expected_auth: String,
        blobs: HashMap<String, (Vec<u8>, String)>,
        etag_counter: u64,
        /// If `Some(payload)`, simulates another device pushing `payload` right before the next `PUT`
        /// so the client receives `412 Precondition Failed`.
        inject_conflict_before_next_put: Option<(String, Vec<u8>)>,
        log: Vec<(String, String)>,
    }

    async fn spawn_mock_webdav(
        state: Arc<Mutex<MockWebDavState>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/remote.php/dav/files/alice/rsterm");

        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state = state.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let n = match stream.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let mut lines = header_str.lines();
                    let req_line = lines.next().unwrap_or("");
                    let mut parts = req_line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_owned();
                    let path = parts.next().unwrap_or("").to_owned();

                    let mut headers = HashMap::<String, String>::new();
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                        }
                    }
                    let content_len: usize = headers
                        .get("content-length")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    while buf.len() < header_end + content_len {
                        let n = match stream.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let body = buf[header_end..header_end + content_len].to_vec();

                    let (status_line, resp_headers, resp_body) = {
                        let mut guard = state.lock().unwrap();
                        guard.log.push((method.clone(), path.clone()));
                        let auth_ok = headers.get("authorization").map(String::as_str)
                            == Some(guard.expected_auth.as_str());
                        if !auth_ok {
                            (
                                "HTTP/1.1 401 Unauthorized",
                                Vec::<(String, String)>::new(),
                                Vec::new(),
                            )
                        } else if method == "PROPFIND" {
                            assert_eq!(headers.get("depth").map(String::as_str), Some("0"));
                            (
                                "HTTP/1.1 207 Multi-Status",
                                vec![("Content-Type".into(), "application/xml".into())],
                                b"<d:multistatus xmlns:d=\"DAV:\"/>".to_vec(),
                            )
                        } else if method == "GET" {
                            if let Some((data, etag)) = guard.blobs.get(&path).cloned() {
                                ("HTTP/1.1 200 OK", vec![("ETag".into(), etag)], data)
                            } else {
                                ("HTTP/1.1 404 Not Found", Vec::new(), Vec::new())
                            }
                        } else if method == "PUT" {
                            if let Some((conflict_path, conflict_bytes)) =
                                guard.inject_conflict_before_next_put.take()
                                && conflict_path == path
                            {
                                guard.etag_counter += 1;
                                let conflict_etag = format!("\"v{}\"", guard.etag_counter);
                                guard
                                    .blobs
                                    .insert(conflict_path, (conflict_bytes, conflict_etag));
                            }
                            let existing_etag = guard.blobs.get(&path).map(|(_, e)| e.clone());
                            let if_match = headers.get("if-match").cloned();
                            let if_none_match = headers.get("if-none-match").cloned();
                            let precondition_ok = match (&if_match, &if_none_match, &existing_etag)
                            {
                                (Some(expected), _, Some(actual)) => expected == actual,
                                (Some(_), _, None) => false,
                                (None, Some(star), Some(_)) if star == "*" => false,
                                (None, Some(star), None) if star == "*" => true,
                                _ => true,
                            };
                            if !precondition_ok {
                                ("HTTP/1.1 412 Precondition Failed", Vec::new(), Vec::new())
                            } else {
                                guard.etag_counter += 1;
                                let new_etag = format!("\"v{}\"", guard.etag_counter);
                                let created = existing_etag.is_none();
                                guard.blobs.insert(path, (body, new_etag.clone()));
                                (
                                    if created {
                                        "HTTP/1.1 201 Created"
                                    } else {
                                        "HTTP/1.1 204 No Content"
                                    },
                                    vec![("ETag".into(), new_etag)],
                                    Vec::new(),
                                )
                            }
                        } else {
                            ("HTTP/1.1 405 Method Not Allowed", Vec::new(), Vec::new())
                        }
                    };

                    let mut resp = format!(
                        "{status_line}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        resp_body.len()
                    );
                    for (k, v) in resp_headers {
                        resp.push_str(&format!("{k}: {v}\r\n"));
                    }
                    resp.push_str("\r\n");
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.write_all(&resp_body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (url, handle)
    }

    #[tokio::test]
    async fn loopback_webdav_covers_propfind_initial_create_etag_update_and_412_retry() {
        let auth_header = format!("Basic {}", STANDARD.encode("alice:app-pass-123"));
        let state = Arc::new(Mutex::new(MockWebDavState {
            expected_auth: auth_header,
            blobs: HashMap::new(),
            etag_counter: 0,
            inject_conflict_before_next_put: None,
            log: Vec::new(),
        }));
        let (url, server) = spawn_mock_webdav(state.clone()).await;

        // Wrong credentials fail PROPFIND cleanly with Unauthorized
        let bad_transport =
            WebDavTransport::new(&url, "alice".into(), Zeroizing::new("wrong".into())).unwrap();
        assert_eq!(
            bad_transport.test_connection().await,
            Err(SyncError::Unauthorized)
        );

        let transport =
            WebDavTransport::new(&url, "alice".into(), Zeroizing::new("app-pass-123".into()))
                .unwrap();
        transport
            .test_connection()
            .await
            .expect("PROPFIND 207 succeeds");

        let (entropy, _) = generate_sync_key().unwrap();
        let keys = DerivedSyncKeys::from_entropy(&entropy).unwrap();
        let blob_path = format!(
            "/remote.php/dav/files/alice/rsterm/{}",
            keys.blob_filename()
        );

        let mut vault_a = Vault::in_memory(Arc::new(MemorySecretStore::default())).unwrap();
        let mut vault_b = Vault::in_memory(Arc::new(MemorySecretStore::default())).unwrap();

        vault_a
            .save_host(
                None,
                Host {
                    alias: "alpha".into(),
                    address: "alpha.internal".into(),
                    ..Host::default()
                },
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();

        // 1. Initial sync: GET 404 -> PUT (If-None-Match: *) -> 201 + ETag "v1"
        let t1 = 1_750_000_000_000;
        let out1 = run_sync_cycle(
            &transport,
            &keys,
            SyncCycleInput {
                device_id: vault_a.device_id().unwrap(),
                local_payload: vault_a.export_sync_payload(false, false, t1).unwrap(),
                include_secrets: false,
                now_ms: t1,
            },
        )
        .await
        .expect("initial sync");
        assert!(!out1.pulled_remote);
        assert!(!out1.retried_conflict);
        assert_eq!(out1.new_remote_etag.as_deref(), Some("\"v1\""));

        // 2. Device B adds a second host, syncs -> GET 200 ("v1") + PUT (If-Match: "v1") -> 204 ("v2")
        vault_b
            .save_host(
                None,
                Host {
                    alias: "beta".into(),
                    address: "beta.internal".into(),
                    ..Host::default()
                },
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
        let t2 = t1 + 5_000;
        let out2 = run_sync_cycle(
            &transport,
            &keys,
            SyncCycleInput {
                device_id: vault_b.device_id().unwrap(),
                local_payload: vault_b.export_sync_payload(false, false, t2).unwrap(),
                include_secrets: false,
                now_ms: t2,
            },
        )
        .await
        .expect("second sync");
        assert!(out2.pulled_remote);
        assert!(!out2.retried_conflict);
        assert_eq!(out2.new_remote_etag.as_deref(), Some("\"v2\""));
        assert_eq!(out2.merged_payload.hosts.len(), 2);
        vault_b
            .apply_sync_payload(&out2.merged_payload, false, false)
            .unwrap();

        // 3. Simulate concurrent edit: Device B creates "gamma" and uploads it right as Device A
        // tries to PUT "delta" with stale ETag "v2" -> 412 Precondition Failed -> auto pull-merge-retry!
        vault_b
            .save_host(
                None,
                Host {
                    alias: "gamma".into(),
                    address: "gamma.internal".into(),
                    ..Host::default()
                },
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
        let t3 = t2 + 5_000;
        let concurrent_b_json =
            serde_json::to_vec(&vault_b.export_sync_payload(false, false, t3).unwrap()).unwrap();
        let concurrent_b_blob = crate::storage::sync_crypto::encrypt_vault_blob(
            &keys,
            &vault_b.device_id().unwrap(),
            t3,
            &concurrent_b_json,
        )
        .unwrap();
        state.lock().unwrap().inject_conflict_before_next_put =
            Some((blob_path.clone(), concurrent_b_blob));

        vault_a
            .save_host(
                None,
                Host {
                    alias: "delta".into(),
                    address: "delta.internal".into(),
                    ..Host::default()
                },
                &HostPlacement::default(),
                SecretChange::Keep,
            )
            .unwrap();
        let out3 = run_sync_cycle(
            &transport,
            &keys,
            SyncCycleInput {
                device_id: vault_a.device_id().unwrap(),
                local_payload: vault_a.export_sync_payload(false, false, t3 + 100).unwrap(),
                include_secrets: false,
                now_ms: t3 + 100,
            },
        )
        .await
        .expect("412 conflict should auto pull-merge-retry");
        assert!(out3.retried_conflict);
        assert_eq!(out3.new_remote_etag.as_deref(), Some("\"v4\""));
        let mut aliases: Vec<&str> = out3
            .merged_payload
            .hosts
            .iter()
            .map(|h| h.host.alias.as_str())
            .collect();
        aliases.sort();
        assert_eq!(aliases, vec!["alpha", "beta", "delta", "gamma"]);

        server.abort();
    }
}
