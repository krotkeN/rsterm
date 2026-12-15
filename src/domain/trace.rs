//! Structured, redacted `ssh -vvv`-style handshake diagnostics trace.

/// Severity of a single handshake trace line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TraceLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// One timestamped event recorded during an SSH connection attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HandshakeTraceEntry {
    pub elapsed_ms: u64,
    pub level: TraceLevel,
    pub stage: &'static str,
    pub message: String,
}

/// Ordered collection of redacted handshake trace events for a connection attempt.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HandshakeTrace {
    pub entries: Vec<HandshakeTraceEntry>,
}

const MAX_TRACE_ENTRIES: usize = 200;

impl HandshakeTrace {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn push(
        &mut self,
        elapsed_ms: u64,
        level: TraceLevel,
        stage: &'static str,
        message: impl Into<String>,
    ) {
        if self.entries.len() >= MAX_TRACE_ENTRIES {
            return;
        }
        let clean = sanitize_trace_message(&message.into());
        self.entries.push(HandshakeTraceEntry {
            elapsed_ms,
            level,
            stage,
            message: clean,
        });
    }

    pub fn push_redacted(
        &mut self,
        elapsed_ms: u64,
        level: TraceLevel,
        stage: &'static str,
        message: impl Into<String>,
        secrets: &[&str],
    ) {
        let raw = message.into();
        let redacted = redact_secrets(&raw, secrets);
        self.push(elapsed_ms, level, stage, redacted);
    }

    /// Formats the trace as a timestamped, clipboard-ready diagnostic log.
    pub fn format_log(&self) -> String {
        self.entries
            .iter()
            .map(|entry| {
                let secs = entry.elapsed_ms as f64 / 1000.0;
                let tag = match entry.level {
                    TraceLevel::Info => "INFO",
                    TraceLevel::Success => "OK  ",
                    TraceLevel::Warning => "WARN",
                    TraceLevel::Error => "ERR ",
                };
                format!(
                    "[+{secs:6.3}s] [{tag}] [{:<7}] {}",
                    entry.stage, entry.message
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Redacts explicit secret values and defensive credential patterns so passwords,
/// passphrases, tokens, or private keys can never appear in handshake traces.
pub fn redact_secrets(input: &str, known_secrets: &[&str]) -> String {
    let mut output = input.to_owned();
    for secret in known_secrets {
        let trimmed = secret.trim();
        if trimmed.len() >= 3 {
            output = output.replace(trimmed, "[REDACTED]");
        }
    }
    sanitize_trace_message(&output)
}

/// Defensively strips private key blocks, secret key=value pairs, and control characters.
pub fn sanitize_trace_message(input: &str) -> String {
    if input.contains("PRIVATE KEY-----") {
        return "[REDACTED PRIVATE KEY MATERIAL]".to_owned();
    }
    let flattened: String = input
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();

    // Redact common `key=value` / `key: value` credential fields defensively.
    let mut words = Vec::new();
    let mut redact_next = false;
    for token in flattened.split_whitespace() {
        if redact_next {
            words.push("[REDACTED]".to_owned());
            redact_next = false;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if let Some((lhs, _)) = token.split_once('=') {
            let lhs_lower = lhs.to_ascii_lowercase();
            if is_sensitive_key(&lhs_lower) {
                words.push(format!("{lhs}=[REDACTED]"));
                continue;
            }
        }
        if let Some((lhs, rhs)) = token.split_once(':') {
            let lhs_lower = lhs.to_ascii_lowercase();
            if is_sensitive_key(&lhs_lower) {
                if rhs.is_empty() {
                    words.push(format!("{lhs}:"));
                    redact_next = true;
                } else {
                    words.push(format!("{lhs}:[REDACTED]"));
                }
                continue;
            }
        }
        if matches!(lower.as_str(), "bearer" | "password" | "passphrase") {
            words.push(token.to_owned());
            redact_next = true;
            continue;
        }
        words.push(token.to_owned());
    }
    words.join(" ")
}

fn is_sensitive_key(key: &str) -> bool {
    let key = key.trim_start_matches(['-', '_']);
    key.contains("password")
        || key.contains("passphrase")
        || key.contains("secret")
        || key.contains("token")
        || key == "authorization"
        || key == "passwd"
        || key == "pwd"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_trace_formats_and_strictly_redacts_secrets() {
        let mut trace = HandshakeTrace::default();
        trace.push(
            0,
            TraceLevel::Info,
            "chain",
            "Connecting to ops@prod.example:22 via bastion.example:22",
        );
        trace.push_redacted(
            42,
            TraceLevel::Error,
            "auth",
            "Auth failed for token=ghp_superSecret123 password=my-pass-99 with superSecretPassphrase",
            &["superSecretPassphrase"],
        );
        trace.push(
            55,
            TraceLevel::Warning,
            "key",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc123\n-----END OPENSSH PRIVATE KEY-----",
        );

        let log = trace.format_log();
        assert!(log.contains("[+ 0.000s] [INFO] [chain  ] Connecting to ops@prod.example:22"));
        assert!(log.contains("token=[REDACTED]"));
        assert!(log.contains("password=[REDACTED]"));
        assert!(log.contains("[REDACTED]"));
        assert!(log.contains("[REDACTED PRIVATE KEY MATERIAL]"));
        assert!(!log.contains("ghp_superSecret123"));
        assert!(!log.contains("my-pass-99"));
        assert!(!log.contains("superSecretPassphrase"));
        assert!(!log.contains("OPENSSH PRIVATE KEY"));
    }
}
