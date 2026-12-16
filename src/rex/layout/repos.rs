//! Local Git observations for the active sidebar. Each registered checkout is
//! counted once, even when several of them are siblings in the workspace.
use anyhow::{ensure, Result};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::UNIX_EPOCH,
};

#[derive(Default)]
pub(super) struct Overview {
    pub repos: Vec<Vec<Checkout>>,
    pub recent: Vec<Touch>,
}

#[derive(Default)]
pub(super) struct Checkout {
    pub name: String,
    pub branch: String,
    head: Vec<u8>,
    pub flags: Vec<&'static str>,
    pub changed: usize,
    pub new: usize,
    pub conflicts: usize,
    pub ahead: usize,
    pub behind: usize,
}

pub(super) struct Touch {
    pub checkout: String,
    pub path: String,
    pub kind: char,
    pub at: u64,
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let result = Command::new("git")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["-c", "core.fsmonitor=false", "--no-pager"])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    ensure!(result.status.success(), "Git unavailable");
    Ok(result.stdout)
}

fn path(bytes: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(bytes))
}

fn checkouts(data: &[u8]) -> Vec<(PathBuf, Checkout)> {
    let mut trees = Vec::new();
    for field in data.split(|b| *b == 0) {
        if let Some(raw) = field.strip_prefix(b"worktree ") {
            trees.push((path(raw).to_owned(), Checkout::default()));
        } else if let Some((_, tree)) = trees.last_mut() {
            if let Some(raw) = field.strip_prefix(b"branch refs/heads/") {
                tree.branch = String::from_utf8_lossy(raw).into_owned();
            } else if let Some(sha) = field.strip_prefix(b"HEAD ") {
                if sha.iter().all(|b| *b == b'0') {
                    continue;
                }
                tree.head = sha.to_vec();
                tree.branch = format!(
                    "detached {}",
                    String::from_utf8_lossy(&sha[..sha.len().min(8)])
                );
            } else if field.starts_with(b"locked") {
                tree.flags.push("locked");
            } else if field.starts_with(b"prunable") {
                tree.flags.push("missing");
            } else if field == b"bare" {
                tree.flags.push("bare");
            }
        }
    }
    trees
}

// Keep the display bounded even if a build generates thousands of files.
// Prefer local edits over commit summaries at identical timestamps.
fn remember(touches: &mut Vec<Touch>, checkout: &str, file: &Path, kind: char, at: u64) {
    let rank = (at, kind != '✓');
    let i = touches.partition_point(|t| (t.at, t.kind != '✓') >= rank);
    if i < 12 {
        touches.insert(
            i,
            Touch {
                checkout: checkout.to_owned(),
                path: file.to_string_lossy().into_owned(),
                kind,
                at,
            },
        );
        touches.truncate(12);
    }
}

fn index_lock(dir: &Path) -> PathBuf {
    let dot = dir.join(".git");
    // In linked worktrees .git points to the per-checkout index directory.
    if dot.is_file() {
        if let Ok(data) = fs::read(&dot) {
            if let Some(raw) = data.strip_prefix(b"gitdir: ") {
                return dir
                    .join(path(raw.strip_suffix(b"\n").unwrap_or(raw)))
                    .join("index.lock");
            }
        }
    }
    dot.join("index.lock")
}

fn status(dir: &Path, tree: &mut Checkout, touches: &mut Vec<Touch>) -> Result<()> {
    let lock = index_lock(dir);
    if lock.exists() {
        tree.flags.push("updating");
        return Ok(());
    }
    let data = git(
        dir,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ],
    )?;
    if lock.exists() {
        tree.flags.push("updating");
        return Ok(());
    }
    let mut records = data.split(|b| *b == 0);
    while let Some(line) = records.next() {
        if let Some(raw) = line.strip_prefix(b"# branch.head ") {
            if raw != b"(detached)" && raw != b"(unknown)" {
                tree.branch = String::from_utf8_lossy(raw).into_owned();
            }
            continue;
        }
        if line == b"# branch.oid (initial)" {
            tree.flags.push("no commits");
            continue;
        }
        if let Some(raw) = line.strip_prefix(b"# branch.ab ") {
            if let Some((ahead, behind)) = String::from_utf8_lossy(raw).split_once(' ') {
                tree.ahead = ahead.trim_start_matches('+').parse().unwrap_or(0);
                tree.behind = behind.trim_start_matches('-').parse().unwrap_or(0);
            }
            continue;
        }
        // Porcelain v2 uses a different number of fields per record.
        // Rename/copy destinations are followed by a separate original path.
        let (fields, kind) = match line.first() {
            Some(b'?') => {
                tree.new += 1;
                (2, '+')
            }
            Some(b'u') => {
                tree.conflicts += 1;
                (11, '!')
            }
            Some(b'2') => {
                records.next();
                tree.changed += 1;
                (10, 'R')
            }
            Some(b'1') => {
                tree.changed += 1;
                let xy = line.get(2..4).unwrap_or_default();
                if xy.contains(&b'D') {
                    continue;
                }
                (9, if xy.contains(&b'A') { 'A' } else { 'M' })
            }
            _ => continue,
        };
        let Some(raw) = line.splitn(fields, |b| *b == b' ').nth(fields - 1) else {
            continue;
        };
        let file = path(raw);
        // Deletions count towards the total but have no reliable mtime.
        let Some(at) = fs::symlink_metadata(dir.join(file))
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        else {
            continue;
        };
        remember(touches, &tree.name, file, kind, at.as_secs());
    }
    Ok(())
}

fn last_commit(dir: &Path, name: &str, touches: &mut Vec<Touch>) {
    let Ok(data) = git(
        dir,
        &[
            "log",
            "-1",
            "-z",
            "--format=%ct",
            "--name-only",
            "--no-renames",
            "--no-show-signature",
        ],
    ) else {
        return;
    };
    let mut fields = data.split(|b| *b == 0);
    let Some(at) = fields
        .next()
        .and_then(|t| String::from_utf8_lossy(t).parse().ok())
    else {
        return;
    };
    if crate::dash::state::now_epoch().saturating_sub(at) > 86400 {
        return;
    }
    for (i, mut raw) in fields.take(4).enumerate() {
        if i == 0 {
            raw = raw.strip_prefix(b"\n").unwrap_or(raw);
        }
        if !raw.is_empty() {
            remember(touches, name, path(raw), '✓', at);
        }
    }
}

pub(super) fn scan(root: &Path) -> Result<Overview> {
    let root = root.canonicalize()?;
    let mut dirs: Vec<_> = fs::read_dir(&root)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()) && e.path().join(".git").exists())
        .map(|e| e.path())
        .collect();
    dirs.sort();
    let mut seen = HashSet::new();
    let mut overview = Overview::default();
    for dir in dirs {
        if seen.contains(&dir) {
            continue;
        }
        let mut trees = git(&dir, &["worktree", "list", "--porcelain", "-z"])
            .map(|bytes| checkouts(&bytes))
            .unwrap_or_default();
        if trees.is_empty() {
            trees.push((
                dir,
                Checkout {
                    flags: vec!["unavailable"],
                    ..Default::default()
                },
            ));
        }
        let mut group = vec![];
        let mut commits = HashSet::new();
        for (wt, mut tree) in trees {
            if !seen.insert(wt.clone()) {
                continue;
            }
            tree.name = wt
                .strip_prefix(&root)
                .unwrap_or(&wt)
                .to_string_lossy()
                .into_owned();
            if !tree
                .flags
                .iter()
                .any(|s| matches!(*s, "bare" | "missing" | "unavailable"))
            {
                if !wt.join(".git").exists()
                    || status(&wt, &mut tree, &mut overview.recent).is_err()
                {
                    tree.flags.push("unavailable");
                } else if tree.changed + tree.new + tree.conflicts == 0
                    && !tree.head.is_empty()
                    && !tree.flags.contains(&"updating")
                    && commits.insert(tree.head.clone())
                {
                    last_commit(&wt, &tree.name, &mut overview.recent);
                }
            }
            group.push(tree);
        }
        if !group.is_empty() {
            overview.repos.push(group);
        }
    }
    overview.repos.sort_by(|a, b| a[0].name.cmp(&b[0].name));
    Ok(overview)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let o = Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?} {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    fn init(root: &Path, name: &str) -> PathBuf {
        let repo = root.join(name);
        fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "-b", "main"]);
        fs::write(repo.join("old file"), "contents").unwrap();
        fs::write(repo.join(".gitignore"), "*.ignored\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-m", "initial"]);
        repo
    }

    #[test]
    fn discovers_sibling_worktrees_once_and_tracks_branch_and_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(root.join("notes"), "workspace notes").unwrap();
        init(root, "nested/ignored-repo");
        assert!(scan(root).unwrap().repos.is_empty());
        let repo = init(root, "service");
        init(root, "web");
        run(
            &repo,
            &["worktree", "add", "-b", "agent/one", "../a worker"],
        );
        run(&repo, &["worktree", "add", "--detach", "../nested/two"]);
        run(&repo, &["mv", "old file", "renamed file"]);
        fs::write(repo.join("new file"), "new").unwrap();
        fs::write(repo.join("x.ignored"), "ignored").unwrap();
        fs::write(root.join("a worker/old file"), "edited").unwrap();
        let index = fs::read(repo.join(".git/index")).unwrap();
        let first = scan(root).unwrap();
        assert_eq!(first.repos.len(), 2);
        let group = &first.repos[0];
        assert_eq!(group.len(), 3);
        assert_eq!(group[0].name, "service");
        assert_eq!(group[0].branch, "main");
        assert_eq!((group[0].changed, group[0].new), (1, 1));
        assert!(group
            .iter()
            .any(|t| t.branch == "agent/one" && t.name == "a worker" && t.changed == 1));
        assert!(group.iter().any(|t| t.branch.starts_with("detached ")));
        assert!(first
            .recent
            .iter()
            .any(|t| t.path == "renamed file" && t.kind == 'R'));
        assert!(first
            .recent
            .iter()
            .any(|t| t.checkout == "web" && t.kind == '✓'));
        assert!(first
            .recent
            .iter()
            .all(|t| t.path != "notes" && !t.path.ends_with(".ignored")));
        assert_eq!(fs::read(repo.join(".git/index")).unwrap(), index);
        run(&repo, &["switch", "-c", "agent/two"]);
        fs::remove_dir_all(root.join("nested/two")).unwrap();
        let second = scan(root).unwrap();
        assert_eq!(second.repos[0][0].branch, "agent/two");
        assert!(second.repos[0].iter().any(|t| t.flags.contains(&"missing")));
    }

    #[test]
    fn empty_repo_uses_real_branch_and_index_lock_pauses_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("fresh");
        fs::create_dir(&dir).unwrap();
        run(&dir, &["init", "-b", "topic"]);
        let fresh = scan(tmp.path()).unwrap();
        assert_eq!(fresh.repos[0][0].branch, "topic");
        assert!(fresh.repos[0][0].flags.contains(&"no commits"));
        fs::write(dir.join(".git/index.lock"), "").unwrap();
        fs::write(dir.join("first"), "file").unwrap();
        let busy = scan(tmp.path()).unwrap();
        assert!(busy.repos[0][0].flags.contains(&"updating"));
        assert!(busy.recent.is_empty());
    }

    #[test]
    fn newest_twelve_files_and_local_upstream_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init(tmp.path(), "repo");
        run(&repo, &["branch", "base"]);
        run(&repo, &["branch", "--set-upstream-to=base"]);
        run(&repo, &["commit", "--allow-empty", "-m", "next"]);
        for n in 0..20 {
            let file = fs::File::create(repo.join(format!("item{n}"))).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(n * 5))
                .unwrap();
        }
        let o = scan(tmp.path()).unwrap();
        assert_eq!(o.repos[0][0].ahead, 1);
        assert_eq!(o.repos[0][0].new, 20);
        assert_eq!(o.recent.len(), 12);
        assert_eq!(o.recent[0].path, "item0");
        assert_eq!(o.recent[11].path, "item11");
    }
}
