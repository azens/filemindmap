//! Shared persistence for file buffers and the external note store.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Stage beside the destination before replacing it. The optional comparison detects
/// an already changed file, but does not exclude arbitrary concurrent external writers.
pub fn atomic_write_text(path: &Path, text: &str, expected: Option<&[u8]>) -> io::Result<()> {
    // Resolve existing symlinks so saving changes their target, never the link.
    let target = match fs::symlink_metadata(path) {
        Ok(_) => fs::canonicalize(path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error),
    };
    let metadata = match fs::metadata(&target) {
        Ok(metadata) => {
            let permissions = metadata.permissions();
            if permissions.readonly() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "文件为只读",
                ));
            }
            // Rename alone only checks directory access. Honor the existing file's
            // write access too, without truncating it.
            OpenOptions::new().write(true).open(&target)?;
            Some(metadata)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let staged = stage_text(&target, text)?;
    if let Some(metadata) = metadata {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, fchown};

            let staged_metadata = staged.as_file().metadata()?;
            if staged_metadata.uid() != metadata.uid() || staged_metadata.gid() != metadata.gid() {
                fchown(staged.as_file(), Some(metadata.uid()), Some(metadata.gid())).map_err(
                    |error| {
                        io::Error::new(error.kind(), format!("无法保留文件所属用户或组: {error}"))
                    },
                )?;
            }
        }
        // Ownership changes can clear set-id bits; restore mode afterwards.
        staged.as_file().set_permissions(metadata.permissions())?;
    }
    staged.as_file().sync_all()?;
    if let Some(expected) = expected
        && fs::read(&target)? != expected
    {
        return Err(io::Error::other(
            "文件已被外部修改；未覆盖磁盘内容。请先另行保留编辑内容并重新打开文件",
        ));
    }
    staged.persist(&target).map_err(|error| error.error)?;
    Ok(())
}

/// Stage beside the destination and install only if no file or symlink exists there.
pub fn atomic_create_text(path: &Path, text: &str) -> io::Result<()> {
    let staged = stage_text(path, text)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

fn stage_text(path: &Path, text: &str) -> io::Result<tempfile::NamedTempFile> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(text.as_bytes())?;
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_creation_installs_missing_files_without_replacing_existing_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        atomic_create_text(&path, "first 🦀").unwrap();
        let error = atomic_create_text(&path, "must not replace").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), "first 🦀".as_bytes());
    }

    #[cfg(unix)]
    #[test]
    fn exclusive_creation_preserves_existing_and_dangling_symlinks() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.txt");
        fs::write(&target, "external 🦀").unwrap();
        for name in ["target.txt", "missing.txt"] {
            let link = directory.path().join(format!("{name}.link"));
            symlink(name, &link).unwrap();
            let error = atomic_create_text(&link, "must not replace").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_link(&link).unwrap(), Path::new(name));
            assert_eq!(fs::read(&target).unwrap(), "external 🦀".as_bytes());
        }
        assert!(!directory.path().join("missing.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_staging_preserves_original_and_retry_succeeds() {
        const CHILD_PATH: &str = "FMM_ATOMIC_WRITE_CHILD_PATH";
        if let Some(path) = std::env::var_os(CHILD_PATH) {
            let path = std::path::PathBuf::from(path);
            let text = "保存 🦀\n".repeat(32_768);
            assert!(atomic_write_text(&path, &text, Some(b"original\n")).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"original\n");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("document.txt");
        std::fs::write(&path, b"original\n").unwrap();
        // Only the child inherits the file-size limit and ignored SIGXFSZ.
        let status = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "trap '' XFSZ; ulimit -f 1; exec \"$@\"",
                "staging-failure",
            ])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "file_io::tests::failed_staging_preserves_original_and_retry_succeeds",
                "--nocapture",
            ])
            .env(CHILD_PATH, &path)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "limited child must preserve the original file"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"original\n");
        atomic_write_text(&path, "retry 成功\n", Some(b"original\n")).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "retry 成功\n");
    }

    #[cfg(unix)]
    #[test]
    fn saves_through_symlink_preserving_executable_mode_and_rejects_readonly() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("script.sh");
        let link = directory.path().join("shortcut");
        fs::write(&target, "old").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o751)).unwrap();
        symlink("script.sh", &link).unwrap();
        atomic_write_text(&link, "new 🦀", Some(b"old")).unwrap();
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("script.sh"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "new 🦀");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o751
        );

        fs::set_permissions(&target, fs::Permissions::from_mode(0o551)).unwrap();
        let error =
            atomic_write_text(&link, "must not replace", Some("new 🦀".as_bytes())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new 🦀");
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("script.sh"));
        fs::set_permissions(&target, fs::Permissions::from_mode(0o751)).unwrap();
        atomic_write_text(&link, "retry", Some("new 🦀".as_bytes())).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "retry");
    }

    #[cfg(unix)]
    #[test]
    fn preserves_existing_unix_ownership() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("shared.txt");
        fs::write(&path, "original").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
        let directory_gid = fs::metadata(directory.path()).unwrap().gid();
        let groups = std::process::Command::new("id").arg("-G").output().unwrap();
        assert!(groups.status.success());
        // Exercise a different inherited group when available, without needing root.
        if let Some(group) = std::str::from_utf8(&groups.stdout)
            .unwrap()
            .split_ascii_whitespace()
            .map(|group| group.parse::<u32>().unwrap())
            .find(|group| *group != directory_gid)
        {
            fchown(fs::File::open(&path).unwrap(), None, Some(group)).unwrap();
        }
        let before = fs::metadata(&path).unwrap();
        atomic_write_text(&path, "saved", Some(b"original")).unwrap();
        let after = fs::metadata(&path).unwrap();
        assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
        assert_eq!(after.permissions().mode() & 0o777, 0o660);
        assert_eq!(fs::read_to_string(&path).unwrap(), "saved");
    }

    #[test]
    fn conflicts_leave_external_bytes_and_allow_retry_against_current_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("document.txt");
        fs::write(&path, "external 🦀").unwrap();
        assert!(atomic_write_text(&path, "my edit", Some(b"original")).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "external 🦀");
        atomic_write_text(&path, "my edit", Some("external 🦀".as_bytes())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "my edit");
    }
}
