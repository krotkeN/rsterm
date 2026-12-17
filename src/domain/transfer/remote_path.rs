use std::fmt;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RemotePath(Vec<u8>);

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum PathError {
    #[error("A remote path cannot contain a NUL byte.")]
    Nul,
    #[error("Enter a single name without '/' that is different from '.' or '..'.")]
    InvalidName,
    #[error("The server did not return an absolute remote path.")]
    NotAbsolute,
}

impl RemotePath {
    pub fn normalize(path: impl AsRef<[u8]>) -> Result<Self, PathError> {
        let path = path.as_ref();
        if path.contains(&0) {
            return Err(PathError::Nul);
        }
        let absolute = path.starts_with(b"/");
        let mut parts = Vec::new();
        for part in path.split(|byte| *byte == b'/') {
            match part {
                b"" | b"." => {}
                b".." if parts.last().is_some_and(|last| *last != b"..") => {
                    parts.pop();
                }
                b".." if absolute => {}
                _ => parts.push(part),
            }
        }
        let mut normalized = if absolute { vec![b'/'] } else { Vec::new() };
        normalized.extend(parts.join(&b'/'));
        if normalized.is_empty() {
            normalized.push(b'.');
        }
        Ok(Self(normalized))
    }

    pub fn absolute(path: impl AsRef<[u8]>) -> Result<Self, PathError> {
        if !path.as_ref().starts_with(b"/") {
            return Err(PathError::NotAbsolute);
        }
        Self::normalize(path)
    }

    /// Inverse of display_name for absolute paths sent back by the desktop bridge.
    /// Only accept canonical escapes so a name cannot introduce a separator or "..".
    pub fn from_display(path: impl AsRef<str>) -> Result<Self, PathError> {
        let path = path.as_ref();
        if !path.contains('\\') {
            return Self::absolute(path);
        }
        let mut bytes = Vec::with_capacity(path.len());
        let mut chars = path.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
            match chars.next() {
                Some('\\') => bytes.push(b'\\'),
                Some('t') => bytes.push(b'\t'),
                Some('n') => bytes.push(b'\n'),
                Some('r') => bytes.push(b'\r'),
                Some('x') => {
                    let hex: String = chars.by_ref().take(2).collect();
                    bytes.push(u8::from_str_radix(&hex, 16).map_err(|_| PathError::InvalidName)?);
                }
                Some('u') if chars.next() == Some('{') => {
                    let hex: String = chars.by_ref().take(7).take_while(|c| *c != '}').collect();
                    let c = u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .ok_or(PathError::InvalidName)?;
                    bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                _ => return Err(PathError::InvalidName),
            }
        }
        if display_name(&bytes) != path {
            return Err(PathError::InvalidName);
        }
        Self::absolute(bytes)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Joins a POSIX path, including an absolute replacement or a relative "..".
    pub fn join(&self, path: impl AsRef<[u8]>) -> Result<Self, PathError> {
        let path = path.as_ref();
        if path.starts_with(b"/") {
            return Self::normalize(path);
        }
        let mut joined = self.0.clone();
        if !joined.ends_with(b"/") {
            joined.push(b'/');
        }
        joined.extend_from_slice(path);
        Self::normalize(joined)
    }

    /// Accepts a single literal name supplied by the user or a directory listing.
    pub fn child(&self, name: impl AsRef<[u8]>) -> Result<Self, PathError> {
        let name = name.as_ref();
        if matches!(name, b"" | b"." | b"..") || name.contains(&b'/') {
            return Err(PathError::InvalidName);
        }
        self.join(name)
    }

    pub fn parent(&self) -> Option<Self> {
        if self.0 == b"/" || self.0 == b"." {
            return None;
        }
        let end = self.0.iter().rposition(|byte| *byte == b'/');
        Some(Self(match end {
            Some(0) => vec![b'/'],
            Some(end) => self.0[..end].to_vec(),
            None => vec![b'.'],
        }))
    }

    pub fn breadcrumbs(&self) -> Vec<(String, Self)> {
        let mut segments = Vec::new();
        if self.0.starts_with(b"/") {
            segments.push(("/".into(), Self(vec![b'/'])));
        }
        for (index, byte) in self.0.iter().enumerate() {
            if *byte == b'/' {
                continue;
            }
            if self.0.get(index + 1).is_none_or(|next| *next == b'/') {
                let part = &self.0[..=index];
                let label = part.rsplit(|byte| *byte == b'/').next().unwrap_or(part);
                segments.push((display_name(label), Self(part.to_vec())));
            }
        }
        segments
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&display_name(&self.0))
    }
}

/// Escapes controls and invalid UTF-8 for display while preserving the original wire bytes.
pub fn display_name(bytes: &[u8]) -> String {
    let mut display = String::new();
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            if character.is_control() || character == '\\' {
                display.extend(character.escape_default());
            } else {
                display.push(character);
            }
        }
        display.extend(chunk.invalid().escape_ascii().map(char::from));
    }
    display
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_remote_paths_round_trip_through_desktop_strings() {
        for byte in 1..=255 {
            let path = RemotePath::absolute([b'/', b'a', byte, b' ']).unwrap();
            assert_eq!(RemotePath::from_display(path.to_string()).unwrap(), path);
        }
        assert!(RemotePath::from_display(r"/foo\x2fbar").is_err());
    }

    #[test]
    fn joins_and_normalizes_remote_posix_paths() {
        let home = RemotePath::absolute(b"//home///user/./").unwrap();
        assert_eq!(
            home.join(b"projects/../.config").unwrap().as_bytes(),
            b"/home/user/.config"
        );
        assert_eq!(home.join(b"/var//log").unwrap().as_bytes(), b"/var/log");
        assert_eq!(
            RemotePath::normalize(b"../../a/../b").unwrap().as_bytes(),
            b"../../b"
        );
        assert_eq!(home.breadcrumbs().last().unwrap().1, home);
    }

    #[test]
    fn clamps_absolute_paths_to_root_and_handles_parents() {
        let root = RemotePath::absolute(b"/../a/../../..").unwrap();
        assert_eq!(root.as_bytes(), b"/");
        assert_eq!(root.parent(), None);
        assert_eq!(root.join(b"..").unwrap(), root);
        assert_eq!(root.child(b"x").unwrap().parent(), Some(root));
        assert_eq!(
            RemotePath::absolute(b".").unwrap_err(),
            PathError::NotAbsolute
        );
    }

    #[test]
    fn preserves_literal_names_and_rejects_separators_and_nul() {
        let base = RemotePath::absolute(b"/").unwrap();
        let name = b" back\\slash\n\xff";
        let path = base.child(name).unwrap();
        assert_eq!(path.as_bytes(), b"/ back\\slash\n\xff");
        assert_eq!(path.to_string(), r"/ back\\slash\n\xff");
        for bad in [b"".as_slice(), b".", b"..", b"/root", b"a/b"] {
            assert_eq!(base.child(bad).unwrap_err(), PathError::InvalidName);
        }
        assert_eq!(base.child(b"a\0b").unwrap_err(), PathError::Nul);
    }
}
