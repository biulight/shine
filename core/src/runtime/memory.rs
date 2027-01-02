use super::host::{
    FileKind, FileMetadata, FileSystemHost, FileSystemObservationHost, HostError, HostOperation,
    PrivilegedFileSystemHost, ProcessHost, ProcessOutput, ProcessRequest, SplitDnsHost,
    SplitDnsObservationHost, SplitDnsRequest, SplitDnsState,
};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Eq, PartialEq)]
enum MemoryNode {
    Directory,
    File(Vec<u8>),
    Symlink(PathBuf),
}

#[derive(Default)]
struct MemoryState {
    privileged_operation_lock: Arc<tokio::sync::Mutex<()>>,
    operation_locks: BTreeMap<PathBuf, Arc<tokio::sync::Mutex<()>>>,
    nodes: BTreeMap<PathBuf, MemoryNode>,
    nrpt_namespaces: BTreeMap<String, PathBuf>,
    modes: BTreeMap<PathBuf, u32>,
    operations: Vec<HostOperation>,
    process_outputs: VecDeque<anyhow::Result<ProcessOutput>>,
    #[cfg(test)]
    process_requests: Vec<ProcessRequest>,
    #[cfg(test)]
    write_failures: BTreeMap<PathBuf, usize>,
    #[cfg(test)]
    fail_resolved_restart: bool,
    #[cfg(test)]
    read_failure: Option<PathBuf>,
    #[cfg(test)]
    edit_after_read: Option<PendingEdit>,
    #[cfg(test)]
    edit_after_remove: Option<(PathBuf, PathBuf, Vec<u8>, u32)>,
    #[cfg(test)]
    metadata_failure: Option<(PathBuf, usize)>,
    #[cfg(test)]
    edit_after_write: Option<(PathBuf, PathBuf, Vec<u8>)>,
    #[cfg(test)]
    rename_failures: BTreeMap<(PathBuf, PathBuf), usize>,
    #[cfg(test)]
    remove_failures: BTreeMap<PathBuf, usize>,
}

#[cfg(test)]
struct PendingEdit {
    trigger: PathBuf,
    remaining: usize,
    path: PathBuf,
    node: MemoryNode,
}

#[derive(Clone, Default)]
pub struct InMemoryHost {
    state: Arc<Mutex<MemoryState>>,
}

#[cfg(test)]
impl MemoryState {
    fn after_remove(&mut self, removed: &Path) {
        if let Some((_, path, bytes, mode)) = self.edit_after_remove.take_if(|(p, ..)| p == removed)
        {
            self.modes.insert(path.clone(), mode);
            self.nodes.insert(path, MemoryNode::File(bytes));
        }
    }
}

impl InMemoryHost {
    fn store_file(
        &self,
        path: &Path,
        bytes: &[u8],
        exclusive: bool,
        mode: Option<u32>,
    ) -> Result<(), HostError> {
        let mut state = self.state.lock().expect("in-memory host lock");
        if exclusive && state.nodes.contains_key(path) {
            return Err(HostError::io(std::io::ErrorKind::AlreadyExists.into()));
        }
        #[cfg(test)]
        if let Some(remaining) = state.write_failures.get_mut(path) {
            if *remaining == 0 {
                state.write_failures.remove(path);
                return Err(HostError::new(
                    std::io::ErrorKind::Other,
                    anyhow::anyhow!("injected in-memory write failure: {}", path.display()),
                ));
            }
            *remaining -= 1;
        }
        insert_parent_dirs(&mut state.nodes, path);
        state
            .nodes
            .insert(path.to_path_buf(), MemoryNode::File(bytes.to_vec()));
        let previous = state.modes.get(path).copied();
        state
            .modes
            .insert(path.to_owned(), mode.or(previous).unwrap_or(0o100644));
        state
            .operations
            .push(HostOperation::Write(path.to_path_buf()));
        #[cfg(test)]
        if let Some((_, target, bytes)) = state.edit_after_write.take_if(|edit| edit.0 == path) {
            drop(state);
            self.put_file(target, bytes);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn assert_privileged_update(&self, destination: PathBuf, rollback: PathBuf) {
        let operations = self.operations();
        assert!(operations.contains(&HostOperation::MovePrivileged {
            from: destination.clone(),
            to: rollback.clone(),
        }));
        assert!(operations.contains(&HostOperation::WritePrivileged(destination.clone())));
        assert_eq!(
            self.metadata(&destination).await.unwrap().unix_mode,
            Some(0o100600)
        );
        assert!(!operations.iter().any(
            |o| matches!(o, HostOperation::SetModePrivileged { path, .. } if path == &destination)
        ));
        assert!(operations.contains(&HostOperation::RemovePrivileged(rollback)));
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn put_file(&self, path: impl Into<PathBuf>, bytes: Vec<u8>) {
        self.put_file_with_mode(path, bytes, 0o100644);
    }

    /// Seed deterministic observation state without recording a host mutation.
    /// This is used by declarative authoring fixtures before planning begins.
    pub fn put_file_with_mode(&self, path: impl Into<PathBuf>, bytes: Vec<u8>, unix_mode: u32) {
        let path = path.into();
        let mut state = self.state.lock().expect("in-memory host lock");
        insert_parent_dirs(&mut state.nodes, &path);
        state.nodes.insert(path.clone(), MemoryNode::File(bytes));
        state.modes.insert(path, unix_mode);
    }

    #[cfg(test)]
    pub(super) fn omit_unix_mode(&self, path: &Path) {
        self.state.lock().unwrap().modes.remove(path);
    }

    pub fn queue_process_output(&self, output: anyhow::Result<ProcessOutput>) {
        self.state
            .lock()
            .expect("in-memory host lock")
            .process_outputs
            .push_back(output);
    }

    #[cfg(test)]
    pub(super) fn queue_successful_output(&self, stdout: impl Into<Vec<u8>>) {
        self.queue_process_output(Ok(ProcessOutput {
            exit_code: Some(0),
            stdout: stdout.into(),
            ..Default::default()
        }));
    }

    #[cfg(test)]
    pub(crate) fn process_requests(&self) -> Vec<ProcessRequest> {
        self.state
            .lock()
            .expect("in-memory host lock")
            .process_requests
            .clone()
    }

    #[cfg(test)]
    pub(super) fn fail_metadata_after(&self, path: &Path, count: usize) {
        self.state.lock().unwrap().metadata_failure = Some((path.to_owned(), count));
    }

    #[cfg(test)]
    pub(super) fn fail_next_resolved_restart(&self) {
        self.state.lock().unwrap().fail_resolved_restart = true;
    }

    #[cfg(test)]
    pub(super) fn fail_next_read(&self, path: &Path) {
        self.state.lock().unwrap().read_failure = Some(path.to_owned());
    }

    #[cfg(test)]
    pub(super) fn save_after_remove(&self, trigger: &Path, path: &Path, bytes: &[u8]) {
        let mut state = self.state.lock().unwrap();
        let mode = state.modes.get(path).copied().unwrap_or(0o100644);
        state.edit_after_remove = Some((trigger.to_owned(), path.to_owned(), bytes.to_vec(), mode));
    }

    #[cfg(test)]
    pub(super) fn save_after_write(&self, trigger: &Path, path: &Path, bytes: &[u8]) {
        self.state.lock().unwrap().edit_after_write =
            Some((trigger.to_owned(), path.to_owned(), bytes.to_vec()));
    }

    #[cfg(test)]
    pub(super) fn defer_file_sync(&self, path: &Path) -> impl FnOnce(&Path) + '_ {
        let path = path.to_owned();
        let node = self.state.lock().unwrap().nodes.remove(&path).unwrap();
        move |journal| {
            self.state.lock().unwrap().edit_after_read = Some(PendingEdit {
                trigger: journal.to_owned(),
                remaining: 2,
                path,
                node,
            });
        }
    }

    #[cfg(test)]
    pub(super) fn edit_after_next_read(&self, path: &Path, bytes: &[u8]) {
        self.edit_after_reads(path, 1, bytes);
    }

    #[cfg(test)]
    pub(super) fn edit_after_reads(&self, path: &Path, reads: usize, bytes: &[u8]) {
        self.save_after_reads(path, reads, path, bytes);
    }

    #[cfg(test)]
    pub(super) fn save_after_reads(&self, trigger: &Path, reads: usize, path: &Path, bytes: &[u8]) {
        assert!(reads > 0);
        self.state.lock().unwrap().edit_after_read = Some(PendingEdit {
            trigger: trigger.to_owned(),
            remaining: reads,
            path: path.to_owned(),
            node: MemoryNode::File(bytes.to_vec()),
        });
    }

    pub fn operations(&self) -> Vec<HostOperation> {
        self.state
            .lock()
            .expect("in-memory host lock")
            .operations
            .clone()
    }

    #[cfg(test)]
    pub fn fail_write_after(&self, path: impl Into<PathBuf>, successful_writes: usize) {
        self.state
            .lock()
            .expect("in-memory host lock")
            .write_failures
            .insert(path.into(), successful_writes);
    }

    #[cfg(test)]
    pub fn fail_rename_after(
        &self,
        from: impl Into<PathBuf>,
        to: impl Into<PathBuf>,
        successful_renames: usize,
    ) {
        self.state
            .lock()
            .expect("in-memory host lock")
            .rename_failures
            .insert((from.into(), to.into()), successful_renames);
    }

    #[cfg(test)]
    pub fn fail_remove_after(&self, path: impl Into<PathBuf>, successful_removes: usize) {
        self.state
            .lock()
            .expect("in-memory host lock")
            .remove_failures
            .insert(path.into(), successful_removes);
    }
}

fn not_found(path: &Path) -> HostError {
    HostError::new(
        std::io::ErrorKind::NotFound,
        anyhow::anyhow!("in-memory path not found: {}", path.display()),
    )
}

fn insert_parent_dirs(nodes: &mut BTreeMap<PathBuf, MemoryNode>, path: &Path) {
    for parent in path.ancestors().skip(1) {
        if parent.as_os_str().is_empty() {
            continue;
        }
        nodes
            .entry(parent.to_path_buf())
            .or_insert(MemoryNode::Directory);
    }
}

struct MemoryDirectory<'a> {
    path: PathBuf,
    state: &'a MemoryState,
}

impl super::preset_tree::PresetDirectory for MemoryDirectory<'_> {
    fn names(&self) -> anyhow::Result<Vec<std::ffi::OsString>> {
        Ok(self
            .state
            .nodes
            .keys()
            .filter(|p| p.parent() == Some(&self.path))
            .filter_map(|p| p.file_name().map(ToOwned::to_owned))
            .collect())
    }
    fn kind(&self, name: &std::ffi::OsStr) -> anyhow::Result<FileKind> {
        Ok(match self.state.nodes[&self.path.join(name)] {
            MemoryNode::File(_) => FileKind::File,
            MemoryNode::Directory => FileKind::Directory,
            MemoryNode::Symlink(_) => FileKind::Symlink,
        })
    }
    fn child(&self, name: &std::ffi::OsStr) -> anyhow::Result<Self> {
        Ok(Self {
            path: self.path.join(name),
            state: self.state,
        })
    }
    fn regular(&self, name: &std::ffi::OsStr) -> anyhow::Result<(Vec<u8>, bool)> {
        let path = self.path.join(name);
        let MemoryNode::File(bytes) = &self.state.nodes[&path] else {
            anyhow::bail!("expected regular file")
        };
        Ok((
            bytes.clone(),
            self.state.modes.get(&path).copied().unwrap_or(0) & 0o111 != 0,
        ))
    }
}

impl crate::runtime::PresetTreeHost for InMemoryHost {
    fn read_preset_tree<'a>(
        &'a self,
        root: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<super::PresetTree, HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            if !matches!(state.nodes.get(root), Some(MemoryNode::Directory)) {
                return Err(not_found(root));
            }
            let tree = super::preset_tree::walk(
                root,
                MemoryDirectory {
                    path: root.to_owned(),
                    state: &state,
                },
            )
            .map_err(|e| HostError::new(std::io::ErrorKind::InvalidData, e))?;
            state.operations.extend(
                tree.files
                    .iter()
                    .map(|(p, _, _)| HostOperation::Read(p.clone())),
            );
            Ok(tree)
        })
    }
}

impl FileSystemObservationHost for InMemoryHost {
    fn canonicalize<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>> {
        Box::pin(async move {
            let state = self.state.lock().expect("in-memory host lock");
            let mut current = path.to_path_buf();
            let mut seen = std::collections::BTreeSet::new();
            loop {
                if !seen.insert(current.clone()) {
                    return Err(HostError::new(
                        std::io::ErrorKind::InvalidData,
                        anyhow::anyhow!("in-memory symlink loop: {}", path.display()),
                    ));
                }
                match state.nodes.get(&current) {
                    Some(MemoryNode::Symlink(target)) => {
                        current = if target.is_absolute() {
                            target.clone()
                        } else {
                            current
                                .parent()
                                .unwrap_or_else(|| Path::new(""))
                                .join(target)
                        };
                    }
                    Some(_) => return Ok(current),
                    None => return Err(not_found(&current)),
                }
            }
        })
    }

    fn read<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            state
                .operations
                .push(HostOperation::Read(path.to_path_buf()));
            #[cfg(test)]
            if state.read_failure.take_if(|p| p == path).is_some() {
                return Err(HostError::io(std::io::ErrorKind::Other.into()));
            }
            #[cfg(test)]
            if let Some(edit) = state.edit_after_read.take_if(|edit| {
                if edit.trigger != path {
                    return false;
                }
                edit.remaining -= 1;
                edit.remaining == 0
            }) {
                let Some(MemoryNode::File(current)) = state.nodes.get(path) else {
                    panic!("edit_after_next_read requires an existing regular file");
                };
                let prior = current.clone();
                insert_parent_dirs(&mut state.nodes, &edit.path);
                if matches!(edit.node, MemoryNode::File(_)) {
                    state.modes.entry(edit.path.clone()).or_insert(0o100644);
                }
                state.nodes.insert(edit.path, edit.node);
                return Ok(prior);
            }
            match state.nodes.get(path) {
                Some(MemoryNode::File(bytes)) => Ok(bytes.clone()),
                Some(MemoryNode::Symlink(target)) => match state.nodes.get(target) {
                    Some(MemoryNode::File(bytes)) => Ok(bytes.clone()),
                    _ => Err(not_found(target)),
                },
                _ => Err(not_found(path)),
            }
        })
    }

    fn metadata<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<FileMetadata, HostError>> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(test)]
            if self
                .state
                .lock()
                .unwrap()
                .metadata_failure
                .take_if(|(p, count)| {
                    if p != path {
                        return false;
                    }
                    if *count == 0 {
                        return true;
                    }
                    *count -= 1;
                    false
                })
                .is_some()
            {
                return Err(HostError::io(std::io::ErrorKind::Other.into()));
            }
            let state = self.state.lock().expect("in-memory host lock");
            match state.nodes.get(path) {
                Some(MemoryNode::Directory) => Ok(FileMetadata {
                    unix_gid: None,
                    kind: FileKind::Directory,
                    len: 0,
                    unix_mode: state.modes.get(path).copied(),
                }),
                Some(MemoryNode::File(bytes)) => Ok(FileMetadata {
                    unix_gid: None,
                    kind: FileKind::File,
                    len: bytes.len() as u64,
                    unix_mode: state.modes.get(path).copied(),
                }),
                Some(MemoryNode::Symlink(target)) => Ok(FileMetadata {
                    unix_gid: None,
                    kind: FileKind::Symlink,
                    len: target.as_os_str().len() as u64,
                    unix_mode: None,
                }),
                None => Err(not_found(path)),
            }
        })
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PathBuf>, HostError>> + Send + 'a>> {
        Box::pin(async move {
            let state = self.state.lock().expect("in-memory host lock");
            if !matches!(state.nodes.get(path), Some(MemoryNode::Directory)) {
                return Err(not_found(path));
            }
            let mut entries = state
                .nodes
                .keys()
                .filter(|candidate| candidate.parent() == Some(path))
                .cloned()
                .collect::<Vec<_>>();
            entries.sort();
            Ok(entries)
        })
    }

    fn read_link<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(test)]
            if self
                .state
                .lock()
                .unwrap()
                .read_failure
                .take_if(|p| p == path)
                .is_some()
            {
                return Err(HostError::io(std::io::ErrorKind::Other.into()));
            }
            let state = self.state.lock().expect("in-memory host lock");
            match state.nodes.get(path) {
                Some(MemoryNode::Symlink(target)) => Ok(target.clone()),
                _ => Err(not_found(path)),
            }
        })
    }
}

impl FileSystemHost for InMemoryHost {
    fn acquire_operation_lock<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<super::PrivilegedOperationGuard>> + Send + 'a>>
    {
        Box::pin(async move {
            let lock = {
                let mut state = self.state.lock().expect("in-memory host lock");
                state
                    .operation_locks
                    .entry(path.to_path_buf())
                    .or_default()
                    .clone()
            };
            let guard = tokio::time::timeout(std::time::Duration::from_secs(30), lock.lock_owned())
                .await
                .map_err(|_| anyhow::anyhow!("timed out waiting for operation lock"))?;
            self.state
                .lock()
                .expect("in-memory host lock")
                .operations
                .push(HostOperation::AcquireOperationLock(path.to_path_buf()));
            Ok(Box::new(guard) as super::PrivilegedOperationGuard)
        })
    }

    fn create_rendered_file<'a>(
        &'a self,
        _state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        unix_mode: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.store_file(path, bytes, true, unix_mode)
                .map_err(|e| e.into_anyhow("creating rendered file"))
        })
    }

    fn create_cache_file<'a>(
        &'a self,
        _state: &'a Path,
        _root: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.store_file(path, bytes, true, None)
                .map_err(|e| e.into_anyhow("creating cache file"))
        })
    }

    fn replace_profile_like<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
        previous: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            // Match native publication: never widen either profile's mode.
            let mode = {
                let state = self.state.lock().expect("in-memory host lock");
                state.modes.get(previous).map(|source| {
                    state
                        .modes
                        .get(path)
                        .map_or(*source, |current| current & source)
                })
            };
            self.store_file(path, bytes, false, mode)
        })
    }

    fn write_atomic<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move { self.store_file(path, bytes, false, None) })
    }

    fn write<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        self.write_atomic(path, bytes)
    }

    fn create_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            insert_parent_dirs(&mut state.nodes, path);
            state
                .nodes
                .insert(path.to_path_buf(), MemoryNode::Directory);
            state
                .operations
                .push(HostOperation::CreateDirectory(path.to_path_buf()));
            Ok(())
        })
    }

    fn remove_file<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            #[cfg(test)]
            if let Some(remaining) = state.remove_failures.get_mut(path) {
                if *remaining == 0 {
                    state.remove_failures.remove(path);
                    return Err(HostError::new(
                        std::io::ErrorKind::Other,
                        anyhow::anyhow!("injected in-memory remove failure: {}", path.display()),
                    ));
                }
                *remaining -= 1;
            }
            if state.nodes.remove(path).is_none() {
                return Err(not_found(path));
            }
            state.modes.remove(path);
            state
                .operations
                .push(HostOperation::Remove(path.to_path_buf()));
            #[cfg(test)]
            state.after_remove(path);
            Ok(())
        })
    }

    fn remove_dir_if_empty<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            match state.nodes.get(path) {
                None => return Ok(()),
                Some(MemoryNode::Directory) => {}
                _ => return Err(HostError::io(std::io::ErrorKind::NotADirectory.into())),
            }
            if !state.nodes.keys().any(|entry| entry.parent() == Some(path)) {
                state.nodes.remove(path);
                state.modes.remove(path);
                state
                    .operations
                    .push(HostOperation::RemoveDirectory(path.to_owned()));
            }
            Ok(())
        })
    }

    fn remove_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            if !state.nodes.contains_key(path) {
                return Err(not_found(path));
            }
            state
                .nodes
                .retain(|candidate, _| candidate != path && !candidate.starts_with(path));
            state
                .modes
                .retain(|candidate, _| candidate != path && !candidate.starts_with(path));
            state
                .operations
                .push(HostOperation::RemoveDirectory(path.to_path_buf()));
            Ok(())
        })
    }

    fn set_executable<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            if !matches!(state.nodes.get(path), Some(MemoryNode::File(_))) {
                return Err(not_found(path));
            }
            state
                .operations
                .push(HostOperation::SetExecutable(path.to_path_buf()));
            let mode = state.modes.entry(path.to_path_buf()).or_insert(0o100644);
            *mode |= 0o111;
            Ok(())
        })
    }

    fn set_mode<'a>(
        &'a self,
        path: &'a Path,
        mode: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            if !matches!(
                state.nodes.get(path),
                Some(MemoryNode::File(_) | MemoryNode::Directory)
            ) {
                return Err(not_found(path));
            }
            state.modes.insert(path.to_path_buf(), mode);
            state.operations.push(HostOperation::SetMode {
                path: path.to_path_buf(),
                mode,
            });
            Ok(())
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            #[cfg(test)]
            if let Some(remaining) = state
                .rename_failures
                .get_mut(&(from.to_path_buf(), to.to_path_buf()))
            {
                if *remaining == 0 {
                    state
                        .rename_failures
                        .remove(&(from.to_path_buf(), to.to_path_buf()));
                    return Err(HostError::new(
                        std::io::ErrorKind::Other,
                        anyhow::anyhow!(
                            "injected in-memory rename failure: {} -> {}",
                            from.display(),
                            to.display()
                        ),
                    ));
                }
                *remaining -= 1;
            }
            let Some(node) = state.nodes.remove(from) else {
                return Err(not_found(from));
            };
            let mode = state.modes.remove(from);
            let descendants = if matches!(node, MemoryNode::Directory) {
                state
                    .nodes
                    .keys()
                    .filter(|path| path.starts_with(from))
                    .cloned()
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let moved_descendants = descendants
                .into_iter()
                .filter_map(|path| {
                    let relative = path.strip_prefix(from).ok()?.to_path_buf();
                    let node = state.nodes.remove(&path)?;
                    let mode = state.modes.remove(&path);
                    Some((to.join(relative), node, mode))
                })
                .collect::<Vec<_>>();
            insert_parent_dirs(&mut state.nodes, to);
            state.nodes.insert(to.to_path_buf(), node);
            if let Some(mode) = mode {
                state.modes.insert(to.to_path_buf(), mode);
            }
            for (path, node, mode) in moved_descendants {
                state.nodes.insert(path.clone(), node);
                if let Some(mode) = mode {
                    state.modes.insert(path, mode);
                }
            }
            state
                .operations
                .push(HostOperation::Remove(from.to_path_buf()));
            state
                .operations
                .push(HostOperation::Write(to.to_path_buf()));
            #[cfg(test)]
            state.after_remove(from);
            Ok(())
        })
    }

    fn symlink<'a>(
        &'a self,
        target: &'a Path,
        link: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            insert_parent_dirs(&mut state.nodes, link);
            state.nodes.insert(
                link.to_path_buf(),
                MemoryNode::Symlink(target.to_path_buf()),
            );
            state.operations.push(HostOperation::CreateSymlink {
                link: link.to_path_buf(),
                target: target.to_path_buf(),
            });
            Ok(())
        })
    }
}

impl PrivilegedFileSystemHost for InMemoryHost {
    fn acquire_privileged_operation<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<super::PrivilegedOperationGuard>> + Send + 'a>>
    {
        Box::pin(async move {
            let lock = self
                .state
                .lock()
                .expect("in-memory host lock")
                .privileged_operation_lock
                .clone();
            let guard = tokio::time::timeout(std::time::Duration::from_secs(30), lock.lock_owned())
                .await
                .map_err(|_| anyhow::anyhow!("timed out waiting for operation lock"))?;
            self.state
                .lock()
                .expect("in-memory host lock")
                .operations
                .push(HostOperation::AcquirePrivilegedOperation);
            Ok(Box::new(guard) as super::PrivilegedOperationGuard)
        })
    }

    fn write_privileged<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.write_atomic(path, bytes)
                .await
                .map_err(|error| error.into_anyhow("privileged write"))?;
            self.state
                .lock()
                .expect("in-memory host lock")
                .operations
                .push(HostOperation::WritePrivileged(path.to_path_buf()));
            Ok(())
        })
    }
    fn create_app_file_in_state<'a>(
        &'a self,
        _state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        requires_admin: bool,
        unix_mode: Option<u32>,
        _unix_gid: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.store_file(path, bytes, true, unix_mode)
                .map_err(|error| error.into_anyhow("creating App file"))?;
            if requires_admin {
                self.state
                    .lock()
                    .expect("in-memory host lock")
                    .operations
                    .push(HostOperation::WritePrivileged(path.to_path_buf()));
            }
            Ok(())
        })
    }
    fn set_mode_privileged<'a>(
        &'a self,
        path: &'a Path,
        mode: u32,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.set_mode(path, mode)
                .await
                .map_err(|error| error.into_anyhow("privileged set mode"))?;
            self.state
                .lock()
                .expect("in-memory host lock")
                .operations
                .push(HostOperation::SetModePrivileged {
                    path: path.to_path_buf(),
                    mode,
                });
            Ok(())
        })
    }
    fn move_privileged<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.rename(from, to)
                .await
                .map_err(|error| error.into_anyhow("privileged move"))?;
            self.state
                .lock()
                .expect("in-memory host lock")
                .operations
                .push(HostOperation::MovePrivileged {
                    from: from.to_path_buf(),
                    to: to.to_path_buf(),
                });
            Ok(())
        })
    }
    fn remove_privileged<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let removed = match self.remove_file(path).await {
                Ok(()) => Ok(()),
                Err(error) if error.is_not_found() => Ok(()),
                Err(error) => Err(error.into_anyhow("privileged remove")),
            };
            removed?;
            self.state
                .lock()
                .expect("in-memory host lock")
                .operations
                .push(HostOperation::RemovePrivileged(path.to_path_buf()));
            Ok(())
        })
    }
}

impl ProcessHost for InMemoryHost {
    fn run<'a>(
        &'a self,
        request: ProcessRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            #[cfg(test)]
            state.process_requests.push(request.clone());
            state.operations.push(HostOperation::Run {
                program: request.program,
                args: request.args,
            });
            state
                .process_outputs
                .pop_front()
                .unwrap_or_else(|| Ok(ProcessOutput::default()))
        })
    }
}

impl SplitDnsObservationHost for InMemoryHost {
    fn inspect_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<SplitDnsState>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            state.operations.push(HostOperation::InspectSplitDns {
                domain: request.domain.clone(),
            });
            let resource = if request.os_id == "windows" {
                state
                    .nrpt_namespaces
                    .get(&request.item_id)
                    .unwrap_or(&request.resource)
            } else {
                &request.resource
            };
            Ok(match state.nodes.get(resource) {
                Some(MemoryNode::File(content)) => SplitDnsState {
                    exists: true,
                    content: content.clone(),
                },
                _ => SplitDnsState::default(),
            })
        })
    }
}

impl SplitDnsHost for InMemoryHost {
    fn apply_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            if request.os_id == "windows"
                && let Some(previous) = state
                    .nrpt_namespaces
                    .insert(request.item_id.clone(), request.resource.clone())
            {
                state.nodes.remove(&previous);
            }
            insert_parent_dirs(&mut state.nodes, &request.resource);
            state.nodes.insert(
                request.resource.clone(),
                MemoryNode::File(request.content.clone()),
            );
            state.operations.push(HostOperation::ApplySplitDns {
                domain: request.domain.clone(),
            });
            #[cfg(test)]
            if request.os_id == "ubuntu" && std::mem::take(&mut state.fail_resolved_restart) {
                return Err(super::host::resolved_restart_error(anyhow::anyhow!(
                    "injected restart failure"
                )));
            }
            #[cfg(test)]
            if let Some((_, path, bytes)) = state
                .edit_after_write
                .take_if(|edit| edit.0 == request.resource)
            {
                drop(state);
                self.put_file(path, bytes);
            }
            Ok(())
        })
    }

    fn remove_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("in-memory host lock");
            let namespace = if request.os_id == "windows" {
                state.nrpt_namespaces.remove(&request.item_id)
            } else {
                None
            };
            state
                .nodes
                .remove(namespace.as_ref().unwrap_or(&request.resource));
            state.operations.push(HostOperation::RemoveSplitDns {
                domain: request.domain.clone(),
            });
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_virtual_file_and_process_operations() {
        let host = InMemoryHost::new();
        host.write_atomic(Path::new("/state/a"), b"a")
            .await
            .unwrap();
        host.symlink(Path::new("/state/a"), Path::new("/bin/a"))
            .await
            .unwrap();
        let output = host
            .run(ProcessRequest {
                program: "tool".into(),
                args: vec!["arg".into()],
                ..ProcessRequest::default()
            })
            .await
            .unwrap();

        assert_eq!(host.read(Path::new("/bin/a")).await.unwrap(), b"a");
        assert_eq!(output, ProcessOutput::default());
        assert!(host.operations().iter().any(|operation| matches!(
            operation,
            HostOperation::Run { program, .. } if program == "tool"
        )));
    }
}
