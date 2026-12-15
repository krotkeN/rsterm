//! Pluggable async `SyncTransport` trait, URL policy validation, and conflict-retrying sync cycle.

use std::{
    future::Future,
    net::{Ipv4Addr, Ipv6Addr},
    pin::Pin,
};

use super::{
    sync_crypto::{DerivedSyncKeys, SyncCryptoError, decrypt_vault_blob, encrypt_vault_blob},
    sync_merge::{SyncVaultPayload, merge_sync_payloads},
};

pub type SyncFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, SyncError>> + Send + 'a>>;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SyncError {
    #[error("Remote vault was updated by another device (HTTP 412 Precondition Failed).")]
    PreconditionFailed,
    #[error("Authentication failed. Check your WebDAV username and app password.")]
    Unauthorized,
    #[error("The remote WebDAV folder was not found. Check the folder URL.")]
    NotFound,
    #[error("Invalid WebDAV URL: {0}")]
    InvalidUrl(String),
    #[error(
        "Plain HTTP is only allowed for localhost or private LAN addresses (RFC1918). Use https:// for remote servers."
    )]
    InsecureUrl,
    #[error("Sync network request failed: {0}")]
    Network(String),
    #[error("Remote sync server returned HTTP {status}: {message}")]
    ServerError { status: u16, message: String },
    #[error(transparent)]
    Crypto(#[from] SyncCryptoError),
    #[error("Vault sync payload error: {0}")]
    Payload(String),
}

/// Result of validating a user-supplied WebDAV folder URL.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebDavUrlInfo {
    /// Normalized folder URL without trailing slashes.
    pub normalized_url: String,
    /// `true` when using `http://` against `localhost` / loopback / RFC1918 private LAN.
    pub is_local_http: bool,
}

/// Validates a WebDAV folder URL:
/// - Enforces `https://` for all public/remote hosts.
/// - Permits `http://` ONLY for `localhost`, `127.0.0.1`, `::1`, or RFC1918 private LAN IPv4 addresses.
pub fn validate_webdav_url(raw: &str) -> Result<WebDavUrlInfo, SyncError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SyncError::InvalidUrl("Enter a WebDAV folder URL.".into()));
    }
    if trimmed.chars().any(char::is_control) || trimmed.contains(char::is_whitespace) {
        return Err(SyncError::InvalidUrl(
            "URL must not contain spaces or control characters.".into(),
        ));
    }
    let (is_http, rest) = if let Some(rest) = trimmed.strip_prefix("https://") {
        (false, rest)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        (true, rest)
    } else {
        return Err(SyncError::InvalidUrl(
            "URL must start with https:// (or http:// for localhost/LAN).".into(),
        ));
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err(SyncError::InvalidUrl("URL is missing a hostname.".into()));
    }
    if authority.contains('@') {
        return Err(SyncError::InvalidUrl(
            "Enter credentials in the Username and App Password fields instead of the URL.".into(),
        ));
    }

    let host = extract_authority_host(authority)?;
    if is_http && !is_loopback_or_rfc1918(host) {
        return Err(SyncError::InsecureUrl);
    }

    let normalized_url = trimmed.trim_end_matches('/').to_owned();
    Ok(WebDavUrlInfo {
        normalized_url,
        is_local_http: is_http,
    })
}

fn extract_authority_host(authority: &str) -> Result<&str, SyncError> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let Some(close) = after_open.find(']') else {
            return Err(SyncError::InvalidUrl(
                "Unclosed IPv6 bracket in host.".into(),
            ));
        };
        let host = &after_open[..close];
        if host.is_empty() {
            return Err(SyncError::InvalidUrl("Empty IPv6 host.".into()));
        }
        let remainder = &after_open[close + 1..];
        if !remainder.is_empty() {
            let Some(port_str) = remainder.strip_prefix(':') else {
                return Err(SyncError::InvalidUrl(
                    "Invalid characters after IPv6 host.".into(),
                ));
            };
            if port_str.parse::<u16>().is_err() {
                return Err(SyncError::InvalidUrl("Invalid port number.".into()));
            }
        }
        return Ok(host);
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty() {
        return Err(SyncError::InvalidUrl("URL is missing a hostname.".into()));
    }
    if let Some(port_str) = port
        && port_str.parse::<u16>().is_err()
    {
        return Err(SyncError::InvalidUrl("Invalid port number.".into()));
    }
    Ok(host)
}

fn is_loopback_or_rfc1918(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower == "localhost" {
        return true;
    }
    if let Ok(v4) = lower.parse::<Ipv4Addr>() {
        return v4.is_loopback() || v4.is_private();
    }
    if let Ok(v6) = lower.parse::<Ipv6Addr>() {
        return v6.is_loopback();
    }
    false
}

/// Pluggable async transport interface for zero-knowledge encrypted vault blobs.
pub trait SyncTransport: Send + Sync {
    /// Verifies credentials and remote folder reachability.
    fn test_connection(&self) -> SyncFuture<'_, ()>;

    /// Downloads the encrypted vault blob if present, returning `Ok(None)` on first-time `404`.
    fn pull(&self, blob_name: &str) -> SyncFuture<'_, Option<(Vec<u8>, Option<String>)>>;

    /// Uploads the encrypted vault blob with optimistic concurrency (`If-Match` / `If-None-Match: *`).
    /// Must return `Err(SyncError::PreconditionFailed)` on HTTP `412`.
    fn push(
        &self,
        blob_name: &str,
        bytes: Vec<u8>,
        if_match: Option<&str>,
    ) -> SyncFuture<'_, Option<String>>;
}

pub struct SyncCycleInput {
    pub device_id: String,
    pub local_payload: SyncVaultPayload,
    pub include_secrets: bool,
    pub now_ms: i64,
}

#[derive(Clone, Debug)]
pub struct SyncCycleOutput {
    pub merged_payload: SyncVaultPayload,
    pub new_remote_etag: Option<String>,
    pub synced_at_ms: i64,
    pub pulled_remote: bool,
    pub retried_conflict: bool,
}

/// Runs a complete pull -> decrypt -> merge -> re-encrypt -> push sync cycle against any
/// `SyncTransport`, automatically pulling, re-merging, and retrying once on `412 Precondition Failed`.
pub async fn run_sync_cycle(
    transport: &dyn SyncTransport,
    keys: &DerivedSyncKeys,
    input: SyncCycleInput,
) -> Result<SyncCycleOutput, SyncError> {
    let blob_name = keys.blob_filename();

    let (mut merged, mut remote_etag, mut pulled_remote) = pull_and_merge(
        transport,
        keys,
        &blob_name,
        &input.local_payload,
        input.include_secrets,
        input.now_ms,
    )
    .await?;

    let plaintext =
        serde_json::to_vec(&merged).map_err(|err| SyncError::Payload(err.to_string()))?;
    let encrypted = encrypt_vault_blob(keys, &input.device_id, input.now_ms, &plaintext)?;

    match transport
        .push(&blob_name, encrypted, remote_etag.as_deref())
        .await
    {
        Ok(new_etag) => Ok(SyncCycleOutput {
            merged_payload: merged,
            new_remote_etag: new_etag.or(remote_etag),
            synced_at_ms: input.now_ms,
            pulled_remote,
            retried_conflict: false,
        }),
        Err(SyncError::PreconditionFailed) => {
            // Pull latest remote state, merge again with our merged snapshot, re-encrypt, and retry once.
            let (remerged, fresh_etag, pulled_again) = pull_and_merge(
                transport,
                keys,
                &blob_name,
                &merged,
                input.include_secrets,
                input.now_ms,
            )
            .await?;
            merged = remerged;
            remote_etag = fresh_etag;
            pulled_remote = pulled_remote || pulled_again;

            let retry_plaintext =
                serde_json::to_vec(&merged).map_err(|err| SyncError::Payload(err.to_string()))?;
            let retry_encrypted =
                encrypt_vault_blob(keys, &input.device_id, input.now_ms, &retry_plaintext)?;
            let new_etag = transport
                .push(&blob_name, retry_encrypted, remote_etag.as_deref())
                .await?;
            Ok(SyncCycleOutput {
                merged_payload: merged,
                new_remote_etag: new_etag.or(remote_etag),
                synced_at_ms: input.now_ms,
                pulled_remote,
                retried_conflict: true,
            })
        }
        Err(other) => Err(other),
    }
}

async fn pull_and_merge(
    transport: &dyn SyncTransport,
    keys: &DerivedSyncKeys,
    blob_name: &str,
    local_payload: &SyncVaultPayload,
    include_secrets: bool,
    now_ms: i64,
) -> Result<(SyncVaultPayload, Option<String>, bool), SyncError> {
    match transport.pull(blob_name).await? {
        Some((remote_bytes, etag)) => {
            let (_header, plaintext) = decrypt_vault_blob(keys, &remote_bytes)?;
            let remote_payload: SyncVaultPayload = serde_json::from_slice(&plaintext)
                .map_err(|err| SyncError::Payload(err.to_string()))?;
            let merged =
                merge_sync_payloads(local_payload, &remote_payload, include_secrets, now_ms);
            Ok((merged, etag, true))
        }
        None => Ok((local_payload.clone(), None, false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webdav_url_policy_enforces_https_and_allows_local_http_with_warning() {
        let https =
            validate_webdav_url("https://cloud.example.com/remote.php/dav/files/alice/rsterm/")
                .expect("https allowed");
        assert!(!https.is_local_http);
        assert_eq!(
            https.normalized_url,
            "https://cloud.example.com/remote.php/dav/files/alice/rsterm"
        );

        for local in [
            "http://localhost:8080/dav/rsterm",
            "http://127.0.0.1:9000/dav",
            "http://[::1]:8080/dav",
            "http://10.0.0.15/dav/rsterm",
            "http://172.16.4.2:8080/dav",
            "http://192.168.1.50/remote.php/dav/files/ops/rsterm",
        ] {
            let info = validate_webdav_url(local).expect(local);
            assert!(info.is_local_http, "{local} should set is_local_http");
        }

        // Public HTTP must be rejected
        assert_eq!(
            validate_webdav_url("http://cloud.example.com/dav"),
            Err(SyncError::InsecureUrl)
        );
        assert_eq!(
            validate_webdav_url("http://8.8.8.8/dav"),
            Err(SyncError::InsecureUrl)
        );
        // Non-HTTP schemes and inline credentials rejected
        assert!(matches!(
            validate_webdav_url("ftp://cloud.example.com/dav"),
            Err(SyncError::InvalidUrl(_))
        ));
        assert!(matches!(
            validate_webdav_url("https://user:pass@cloud.example.com/dav"),
            Err(SyncError::InvalidUrl(_))
        ));
    }
}
