use std::{collections::BTreeMap, time::Duration};

use russh_sftp::{
    protocol::{
        Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
        StatusCode,
    },
    server::Handler,
};

enum Node {
    Directory,
    File(Vec<u8>),
    Link(Vec<u8>),
}

impl Node {
    fn attrs(&self) -> FileAttributes {
        let (size, permissions) = match self {
            Self::Directory => (0, 0o40755),
            Self::File(bytes) => (bytes.len() as u64, 0o100644),
            Self::Link(target) => (target.len() as u64, 0o120777),
        };
        FileAttributes {
            size: Some(size),
            permissions: Some(permissions),
            mtime: Some(1_766_000_000),
            ..FileAttributes::default()
        }
    }
}

enum Open {
    Directory(Option<Vec<File>>),
    File(Vec<u8>),
}

pub struct MemorySftp {
    nodes: BTreeMap<Vec<u8>, Node>,
    opened: BTreeMap<u32, Open>,
}

impl MemorySftp {
    pub fn new() -> Self {
        Self {
            nodes: [
                (b"/".to_vec(), Node::Directory),
                (b"/home".to_vec(), Node::Directory),
                (b"/home/fixture".to_vec(), Node::Directory),
                (b"/home/fixture/projects".to_vec(), Node::Directory),
                (b"/home/fixture/.hidden".to_vec(), Node::File(vec![b'h'])),
                (
                    b"/home/fixture/report.txt".to_vec(),
                    Node::File(b"sftp fixture\r\n".to_vec()),
                ),
                (
                    b"/home/fixture/report-link".to_vec(),
                    Node::Link(b"/home/fixture/report.txt".to_vec()),
                ),
                (
                    b"/home/fixture/invalid-\xff".to_vec(),
                    Node::File(b"bytes".to_vec()),
                ),
                (
                    b"/home/fixture/slow.bin".to_vec(),
                    Node::File(vec![0xa7; 2 * 1024 * 1024]),
                ),
            ]
            .into(),
            opened: BTreeMap::new(),
        }
    }

    fn open_handle(&mut self, id: u32, open: Open) -> Handle {
        self.opened.insert(id, open);
        Handle {
            id,
            handle: id.to_be_bytes().to_vec().into(),
        }
    }

    fn path_for_handle(&self, handle: &SftpHandle) -> Result<&[u8], StatusCode> {
        match self.opened.get(&handle_id(handle)?) {
            Some(Open::File(path)) => Ok(path),
            _ => Err(StatusCode::Failure),
        }
    }
}

fn handle_id(handle: &SftpHandle) -> Result<u32, StatusCode> {
    Ok(u32::from_be_bytes(
        handle
            .as_bytes()
            .try_into()
            .map_err(|_| StatusCode::Failure)?,
    ))
}

fn status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

impl Handler for MemorySftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _: u32,
        _: std::collections::HashMap<String, String>,
    ) -> Result<russh_sftp::protocol::Version, Self::Error> {
        let mut version = russh_sftp::protocol::Version::new();
        version
            .extensions
            .insert("posix-rename@openssh.com".into(), "1".into());
        Ok(version)
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<russh_sftp::protocol::Packet, Self::Error> {
        if request != "posix-rename@openssh.com" {
            return Err(StatusCode::OpUnsupported);
        }
        let mut bytes = data.as_slice();
        let mut path = || {
            let len =
                u32::from_be_bytes(bytes.split_off(..4).unwrap().try_into().unwrap()) as usize;
            bytes.split_off(..len).unwrap().to_vec()
        };
        let old = path();
        let new = path();
        if new.ends_with(b"/report.txt") {
            return Err(StatusCode::PermissionDenied);
        }
        let node = self.nodes.remove(&old).ok_or(StatusCode::NoSuchFile)?;
        self.nodes.insert(new, node);
        Ok(russh_sftp::protocol::Packet::Status(status(id)))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        let path = if path == "." {
            SftpString::from("/home/fixture")
        } else {
            path
        };
        let node = self
            .nodes
            .get(path.as_bytes())
            .ok_or(StatusCode::NoSuchFile)?;
        Ok(Name {
            id,
            files: vec![File::new(path, node.attrs())],
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        let Some(Node::Directory) = self.nodes.get(path.as_bytes()) else {
            return Err(StatusCode::NoSuchFile);
        };
        let mut prefix = path.into_bytes();
        if !prefix.ends_with(b"/") {
            prefix.push(b'/');
        }
        let files = self
            .nodes
            .iter()
            .filter_map(|(path, node)| {
                let child = path.strip_prefix(prefix.as_slice())?;
                if child.is_empty() || child.contains(&b'/') {
                    return None;
                }
                Some(File::new(child, node.attrs()))
            })
            .collect();
        Ok(self.open_handle(id, Open::Directory(Some(files))))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        match self.opened.get_mut(&handle_id(&handle)?) {
            Some(Open::Directory(files)) => Ok(Name {
                id,
                files: files.take().ok_or(StatusCode::Eof)?,
            }),
            _ => Err(StatusCode::Failure),
        }
    }

    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        match self.nodes.get(path.as_bytes()) {
            Some(Node::Link(target)) => Ok(Name {
                id,
                files: vec![File::dummy(target)],
            }),
            _ => Err(StatusCode::NoSuchFile),
        }
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let node = self
            .nodes
            .get(path.as_bytes())
            .ok_or(StatusCode::NoSuchFile)?;
        Ok(Attrs {
            id,
            attrs: node.attrs(),
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let path = match self.nodes.get(path.as_bytes()) {
            Some(Node::Link(target)) => SftpString::from(target),
            _ => path,
        };
        self.lstat(id, path).await
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let mut path = path.into_bytes();
        if flags.contains(OpenFlags::CREATE) {
            if self.nodes.contains_key(&path) && flags.contains(OpenFlags::EXCLUDE) {
                return Err(StatusCode::Failure);
            }
            self.nodes
                .entry(path.clone())
                .or_insert_with(|| Node::File(Vec::new()));
        }
        if let Some(Node::Link(target)) = self.nodes.get(&path) {
            path = target.clone();
        }
        if !matches!(self.nodes.get(&path), Some(Node::File(_))) {
            return Err(StatusCode::NoSuchFile);
        }
        Ok(self.open_handle(id, Open::File(path)))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        count: u32,
    ) -> Result<Data, Self::Error> {
        let path = self.path_for_handle(&handle)?;
        if path.ends_with(b"/slow.bin") && offset > 0 {
            tokio::time::sleep(Duration::from_millis(55)).await;
        }
        let Some(Node::File(bytes)) = self.nodes.get(path) else {
            return Err(StatusCode::NoSuchFile);
        };
        let offset = offset as usize;
        if offset >= bytes.len() {
            return Err(StatusCode::Eof);
        }
        Ok(Data {
            id,
            data: bytes[offset..(offset + count as usize).min(bytes.len())].to_vec(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let path = self.path_for_handle(&handle)?.to_vec();
        let Some(Node::File(bytes)) = self.nodes.get_mut(&path) else {
            return Err(StatusCode::NoSuchFile);
        };
        let offset = offset as usize;
        let end = offset + data.len();
        if end > bytes.len() {
            bytes.resize(end, 0);
        }
        bytes[offset..end].copy_from_slice(&data);
        Ok(status(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        self.opened.remove(&handle_id(&handle)?);
        Ok(status(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        old: SftpString,
        new: SftpString,
    ) -> Result<Status, Self::Error> {
        if self.nodes.contains_key(new.as_bytes()) {
            return Err(StatusCode::Failure);
        }
        let node = self
            .nodes
            .remove(old.as_bytes())
            .ok_or(StatusCode::NoSuchFile)?;
        self.nodes.insert(new.into_bytes(), node);
        Ok(status(id))
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        self.nodes
            .remove(path.as_bytes())
            .ok_or(StatusCode::NoSuchFile)?;
        Ok(status(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _: FileAttributes,
    ) -> Result<Status, Self::Error> {
        if self.nodes.contains_key(path.as_bytes()) {
            return Err(StatusCode::Failure);
        }
        self.nodes.insert(path.into_bytes(), Node::Directory);
        Ok(status(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        let mut prefix = path.as_bytes().to_vec();
        prefix.push(b'/');
        if self.nodes.keys().any(|key| key.starts_with(&prefix)) {
            return Err(StatusCode::Failure);
        }
        self.remove(id, path).await
    }
}
