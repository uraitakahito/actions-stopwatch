//! 名乗って測った run を残す DB を、自分だけが読める file にする（公開でない repo の名と URL が入るため）。

use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use tokio::fs::OpenOptions;

/// SQLite が DB の横に作る file の名の終わり（WAL で開くため）。
const BESIDE: [&str; 2] = ["-wal", "-shm"];

/// `file` が無ければ、自分だけが読める空の file として作る（SQLite は、横の file を DB の file と同じ権限で作る）。
/// `file` か横の file が在り、自分のほかにも読めるなら、書き足す前に断る。
pub async fn prepare(file: &Path) -> Result<(), String> {
    let mut loose = Vec::new();
    for path in std::iter::once(file.to_owned()).chain(BESIDE.iter().map(|end| beside(file, end))) {
        // symlink はたどらずに断る（先の無い symlink だと、SQLite が先の file を umask のまま作るため）。
        match tokio::fs::symlink_metadata(&path).await {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "{} は symlink。--app で測った run を残す DB には、file そのものの path を渡す",
                    path.display()
                ));
            }
            Ok(meta) if meta.permissions().mode() & 0o077 != 0 => loose.push(path),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    if !loose.is_empty() {
        let names: Vec<String> = loose.iter().map(|p| p.display().to_string()).collect();
        return Err(format!(
            "{} は自分のほかにも読める。--app で測った run には公開でない repo の名が入るので、chmod 600 にしてから打ち直す",
            names.join("・")
        ));
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

fn beside(file: &Path, end: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(end);
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use actions_stopwatch_store::Store;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[tokio::test]
    async fn a_new_db_and_the_files_beside_it_are_only_for_the_owner() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        prepare(&db).await.unwrap();
        let store = Store::open(&db).await.unwrap();
        for path in [db.clone(), beside(&db, "-wal"), beside(&db, "-shm")] {
            assert_eq!(mode(&path), 0o600, "{}", path.display());
        }
        store.close().await;
        // 自分だけが読める物は、そのまま使える。
        prepare(&db).await.unwrap();
    }

    async fn put(path: &Path, mode: u32) {
        tokio::fs::write(path, "").await.unwrap();
        let mode = std::fs::Permissions::from_mode(mode);
        tokio::fs::set_permissions(path, mode).await.unwrap();
    }

    #[tokio::test]
    async fn a_db_others_can_read_is_refused_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        put(&db, 0o644).await;
        let error = prepare(&db).await.unwrap_err();
        assert!(error.contains("chmod 600"), "{error}");
        put(&db, 0o600).await;
        put(&beside(&db, "-wal"), 0o640).await;
        let error = prepare(&db).await.unwrap_err();
        assert!(error.contains("db-wal"), "{error}");
        // 先の無い symlink は、たどらずに断る。
        let link = dir.path().join("link.db");
        tokio::fs::symlink(dir.path().join("nowhere.db"), &link)
            .await
            .unwrap();
        let error = prepare(&link).await.unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        let nowhere = dir.path().join("nowhere.db");
        assert!(!tokio::fs::try_exists(nowhere).await.unwrap());
    }
}
