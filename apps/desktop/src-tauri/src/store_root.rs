use std::path::PathBuf;

/// Keep the ownership decision tied to the same path resolution as startup.
pub(super) struct StoreRoot {
    pub path: PathBuf,
    pub exclusive: bool,
}

impl StoreRoot {
    pub fn shared(path: PathBuf) -> Self {
        Self {
            path,
            exclusive: false,
        }
    }

    pub fn resolve(
        configured: Option<&str>,
        local_data: Option<PathBuf>,
        packaged_single_instance: bool,
    ) -> Option<Self> {
        if let Some(path) = configured.map(str::trim).filter(|path| !path.is_empty()) {
            return Some(Self::shared(path.into()));
        }
        local_data.map(|dir| Self {
            path: dir.join("koushi-desktop"),
            exclusive: packaged_single_instance,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_packaged_single_instance_default_root_is_exclusive() {
        for packaged in [false, true] {
            let local = || Some(PathBuf::from("local"));
            for configured in [None, Some("  ")] {
                let root = StoreRoot::resolve(configured, local(), packaged).unwrap();
                assert_eq!(root.path, PathBuf::from("local").join("koushi-desktop"));
                assert_eq!(root.exclusive, packaged);
            }
            let custom = StoreRoot::resolve(Some(" shared "), None, packaged).unwrap();
            assert_eq!(custom.path, PathBuf::from("shared"));
            assert!(!custom.exclusive);
            assert!(StoreRoot::resolve(None, None, packaged).is_none());
        }
    }
}
