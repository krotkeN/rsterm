use std::{cmp::Ordering, time::Duration};

pub use remote_path::RemotePath;

pub mod remote_path;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TransferId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferDirection {
    Upload,
    Download,
}

impl TransferDirection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Upload => "Upload",
            Self::Download => "Download",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferStatus {
    Queued,
    Active,
    Completed,
    Failed(String),
    Cancelled,
}

impl TransferStatus {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Queued | Self::Active)
    }
}

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub id: TransferId,
    pub name: String,
    pub direction: TransferDirection,
    pub status: TransferStatus,
    pub bytes: u64,
    pub total: Option<u64>,
    pub bytes_per_second: f64,
}

impl TransferProgress {
    pub fn queued(id: TransferId, name: String, direction: TransferDirection) -> Self {
        Self {
            id,
            name,
            direction,
            status: TransferStatus::Queued,
            bytes: 0,
            total: None,
            bytes_per_second: 0.0,
        }
    }

    pub fn start(&mut self, total: Option<u64>) {
        if self.status == TransferStatus::Queued {
            self.status = TransferStatus::Active;
            self.total = total;
        }
    }

    pub fn sample(&mut self, bytes: u64, elapsed: Duration) {
        if self.status != TransferStatus::Active || bytes < self.bytes {
            return;
        }
        if !elapsed.is_zero() {
            let instantaneous = (bytes - self.bytes) as f64 / elapsed.as_secs_f64();
            self.bytes_per_second = if self.bytes == 0 {
                instantaneous
            } else {
                0.7 * self.bytes_per_second + 0.3 * instantaneous
            };
        }
        self.bytes = bytes;
    }

    pub fn finish(&mut self, status: TransferStatus) {
        if self.status.is_running() && !status.is_running() {
            self.status = status;
        }
    }

    pub fn fraction(&self) -> Option<f32> {
        if self.status == TransferStatus::Completed {
            return Some(1.0);
        }
        self.total
            .map(|total| (self.bytes as f64 / total.max(1) as f64).min(1.0) as f32)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SftpKind {
    Directory,
    File,
    Symlink { target: Option<Vec<u8>> },
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SftpEntry {
    pub name: Vec<u8>,
    pub path: RemotePath,
    pub kind: SftpKind,
    pub size: Option<u64>,
    pub permissions: Option<u32>,
    pub modified: Option<u32>,
}

impl SftpEntry {
    pub fn directory(&self) -> bool {
        self.kind == SftpKind::Directory
    }

    pub fn hidden(&self) -> bool {
        self.name.starts_with(b".")
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SftpColumn {
    #[default]
    Name,
    Size,
    Perms,
    Modified,
}

impl SftpColumn {
    pub const ALL: [Self; 4] = [Self::Name, Self::Size, Self::Perms, Self::Modified];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Perms => "Perms",
            Self::Modified => "Modified",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SftpSort {
    pub column: SftpColumn,
    pub descending: bool,
}

impl SftpSort {
    pub fn select(&mut self, column: SftpColumn) {
        self.descending = self.column == column && !self.descending;
        self.column = column;
    }

    pub fn sort(&self, entries: &mut [SftpEntry]) {
        entries.sort_by(|left, right| {
            right.directory().cmp(&left.directory()).then_with(|| {
                let names = || name_order(&left.name, &right.name);
                let ordering = match self.column {
                    SftpColumn::Name => names(),
                    SftpColumn::Size => left.size.cmp(&right.size),
                    SftpColumn::Perms => left.permissions.cmp(&right.permissions),
                    SftpColumn::Modified => left.modified.cmp(&right.modified),
                };
                if self.descending {
                    ordering.reverse().then_with(names)
                } else {
                    ordering.then_with(names)
                }
            })
        });
    }
}

fn name_order(left: &[u8], right: &[u8]) -> Ordering {
    left.iter()
        .map(u8::to_ascii_lowercase)
        .cmp(right.iter().map(u8::to_ascii_lowercase))
        .then_with(|| left.cmp(right))
}

pub fn format_permissions(mode: u32) -> String {
    let mut result = String::with_capacity(9);
    for (shift, special, active, inactive) in [
        (6, 0o4000, 's', 'S'),
        (3, 0o2000, 's', 'S'),
        (0, 0o1000, 't', 'T'),
    ] {
        let bits = mode >> shift;
        result.push(if bits & 4 != 0 { 'r' } else { '-' });
        result.push(if bits & 2 != 0 { 'w' } else { '-' });
        result.push(match (mode & special != 0, bits & 1 != 0) {
            (true, true) => active,
            (true, false) => inactive,
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    result
}

pub fn format_size(bytes: u64) -> String {
    let (value, unit) = scaled_bytes(bytes as f64);
    if unit.is_empty() {
        format!("{bytes}B")
    } else {
        format!("{value:.1}{unit}")
    }
}

pub fn format_rate(bytes_per_second: f64) -> String {
    let (value, unit) = scaled_bytes(bytes_per_second);
    if unit.is_empty() {
        format!("{value:.0} B/s")
    } else {
        format!("{value:.1} {unit}B/s")
    }
}

fn scaled_bytes(mut value: f64) -> (f64, &'static str) {
    for unit in ["", "K", "M", "G", "T", "P"] {
        if value < 999.95 {
            return (value, unit);
        }
        value /= 1000.0;
    }
    (value, "E")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_unix_modes_and_decimal_sizes() {
        assert_eq!(format_permissions(0o100755), "rwxr-xr-x");
        assert_eq!(format_permissions(0o7640), "rwSr-S--T");
        assert_eq!(format_permissions(0o1777), "rwxrwxrwt");
        assert_eq!(format_size(0), "0B");
        assert_eq!(format_size(860), "860B");
        assert_eq!(format_size(1200), "1.2K");
        assert_eq!(format_rate(2_400_000.0), "2.4 MB/s");
    }

    #[test]
    fn directories_stay_first_for_every_sort_column_and_direction() {
        let root = RemotePath::absolute(b"/").unwrap();
        let entry = |name: &[u8], kind, value| SftpEntry {
            name: name.to_vec(),
            path: root.child(name).unwrap(),
            kind,
            size: Some(u64::from(value)),
            permissions: Some(value),
            modified: Some(value),
        };
        let mut entries = [
            entry(b"Z", SftpKind::File, 2),
            entry(b"a", SftpKind::Directory, 1),
            entry(b"b", SftpKind::File, 1),
        ];
        for column in SftpColumn::ALL {
            for descending in [false, true] {
                SftpSort { column, descending }.sort(&mut entries);
                assert!(entries[0].directory());
                assert_eq!(entries[1].name, if descending { b"Z" } else { b"b" });
            }
        }
    }

    #[test]
    fn smooths_progress_and_keeps_cancellation_terminal() {
        let mut progress =
            TransferProgress::queued(TransferId(1), "file".into(), TransferDirection::Download);
        assert_eq!(progress.status, TransferStatus::Queued);
        progress.start(Some(1000));
        progress.sample(100, Duration::from_millis(100));
        assert_eq!(progress.bytes_per_second, 1000.0);
        progress.sample(300, Duration::from_millis(100));
        assert_eq!(progress.bytes_per_second, 1300.0);
        assert_eq!(progress.fraction(), Some(0.3));
        progress.finish(TransferStatus::Cancelled);
        progress.sample(400, Duration::from_secs(1));
        progress.finish(TransferStatus::Completed);
        assert_eq!(progress.bytes, 300);
        assert_eq!(progress.status, TransferStatus::Cancelled);
    }
}
