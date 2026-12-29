use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

// Include rollback siblings, journals and links. A first install may create locks.
pub fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let kind = path.symlink_metadata().unwrap();
            if kind.is_dir() {
                pending.push(path);
            } else if !path.ends_with("update-check.json")
                && path.extension().is_none_or(|s| s != "lock")
            {
                let data = if kind.is_symlink() {
                    fs::read_link(&path)
                        .unwrap()
                        .into_os_string()
                        .into_encoded_bytes()
                } else {
                    fs::read(&path).unwrap()
                };
                entries.insert(path.strip_prefix(root).unwrap().to_owned(), data);
            }
        }
    }
    entries
}

pub fn duplicate(state: &Path, other: &Path, domain: &str) -> fs::File {
    fs::create_dir(other).unwrap();
    for path in files(state).keys() {
        let dest = other.join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(state.join(path), dest).unwrap();
    }
    let held = fs::File::create(other.join(format!("{domain}-lifecycle.lock"))).unwrap();
    held.try_lock().unwrap();
    held
}
