use super::{now_epoch, Item, Store};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use url::Url;

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Destination {
    Web(String),
    Open(PathBuf),
    Reveal(PathBuf),
}

impl Destination {
    pub fn open(&self) -> Result<()> {
        #[cfg(target_os = "macos")]
        let mut cmd = Command::new("/usr/bin/open");
        #[cfg(not(target_os = "macos"))]
        let mut cmd = Command::new("xdg-open");
        match self {
            Self::Web(url) => {
                cmd.arg(url);
            }
            Self::Open(file) => {
                cmd.arg(file);
            }
            Self::Reveal(file) => {
                #[cfg(target_os = "macos")]
                cmd.arg("-R").arg(file);
                #[cfg(not(target_os = "macos"))]
                cmd.arg(file.parent().context("missing parent")?);
            }
        }
        let result = cmd.stdin(Stdio::null()).output()?;
        ensure!(result.status.success(), "could not open output");
        Ok(())
    }
}
fn ext(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
pub fn thumbnail(path: &Path) -> bool {
    matches!(file_kind(path), "image" | "video" | "pdf")
}
fn file_kind(file: &Path) -> &'static str {
    if file.is_dir() {
        return if file.join(".git").exists() {
            "repo"
        } else {
            "folder"
        };
    }
    extension_kind(file)
}
fn extension_kind(file: &Path) -> &'static str {
    match ext(file).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "heic" | "tif" | "tiff" | "bmp"
        | "svg" | "exr" => "image",
        "mov" | "webm" | "mp4" | "m4v" | "mkv" | "avi" | "mpeg" => "video",
        "mp3" | "wav" | "m4a" | "flac" | "ogg" | "aac" | "aiff" => "audio",
        "pdf" => "pdf",
        "html" | "htm" => "html",
        "md" | "mdx" | "markdown" | "txt" | "rtf" | "docx" | "doc" | "pages" | "odt" | "epub" => {
            "document"
        }
        "xlsx" | "xls" | "numbers" | "ods" | "csv" | "tsv" => "sheet",
        "pptx" | "ppt" | "key" | "odp" => "slides",
        "json" | "jsonl" | "xml" | "parquet" | "db" | "sqlite" | "yaml" | "yml" => "data",
        "glb" | "gltf" | "usdz" | "obj" | "stl" | "blend" | "fbx" => "model",
        "tar" | "gz" | "zip" | "dmg" | "7z" | "rar" => "archive",
        _ => "file",
    }
}
fn web(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "expected HTTP(S) link without credentials"
    );
    ensure!(
        !url.query_pairs().any(|(key, _)| matches!(
            key.to_ascii_lowercase().as_str(),
            "token"
                | "access_token"
                | "api_key"
                | "apikey"
                | "secret"
                | "password"
                | "x-amz-signature"
                | "x-goog-signature"
                | "signature"
                | "sig"
        )),
        "use a stable URL without access tokens or signatures"
    );
    Ok(url)
}
fn web_kind(url: &Url) -> &'static str {
    let host = url.host_str().unwrap_or_default();
    let path = url.path();
    if path.contains("/pull/")
        || path.contains("/merge_requests/")
        || path.contains("/pull-requests/")
    {
        "pr"
    } else if host == "notion.so" || host.ends_with(".notion.so") || host.ends_with(".notion.site")
    {
        "notion"
    } else if path.contains("/browse/")
        || host.ends_with(".atlassian.net") && path.contains("/jira/")
    {
        "jira"
    } else if path.contains("/issues/") || host == "linear.app" {
        "issue"
    } else if host == "docs.google.com" {
        match path.split('/').nth(1) {
            Some("spreadsheets") => "sheet",
            Some("presentation") => "slides",
            _ => "document",
        }
    } else if host == "figma.com" || host.ends_with(".figma.com") {
        "design"
    } else if host == "localhost" || host == "127.0.0.1" || host == "[::1]" {
        "preview"
    } else if matches!(host, "github.com" | "gitlab.com")
        && path.trim_matches('/').split('/').count() == 2
    {
        "repo"
    } else {
        match extension_kind(Path::new(path)) {
            "file" | "folder" | "repo" => "link",
            k => k,
        }
    }
}
fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(repo)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .args(["--no-pager", "-c", "core.fsmonitor=false"])
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    ensure!(out.status.success(), "missing repository or branch");
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
fn commit(repo: &Path, branch: &str) -> Result<String> {
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    )
}
pub(super) fn resolve(
    cwd: &Path,
    raw: &str,
    kind: Option<String>,
    title: Option<String>,
    repo: Option<PathBuf>,
) -> Result<Item> {
    ensure!(
        !raw.is_empty() && raw.len() <= 8192 && !raw.chars().any(char::is_control),
        "invalid output target"
    );
    let kind = kind.map(|k| k.to_ascii_lowercase());
    let mut revision = String::new();
    let (target, default, category, repo) =
        if kind.as_deref() == Some("branch") && !raw.contains("://") {
            let dir = cwd.join(repo.unwrap_or_default()).canonicalize()?;
            git(&dir, &["check-ref-format", &format!("refs/heads/{raw}")])?;
            revision = commit(&dir, raw)?;
            let root = PathBuf::from(git(&dir, &["rev-parse", "--show-toplevel"])?);
            (raw.to_owned(), raw.to_owned(), "branch", Some(root))
        } else if raw.contains("://") {
            ensure!(repo.is_none(), "--repo only applies to local branches");
            let url = web(raw)?;
            let label = format!(
                "{}{}",
                url.host_str().unwrap_or_default(),
                url.path().trim_end_matches('/')
            );
            (url.to_string(), label, web_kind(&url), None)
        } else {
            ensure!(repo.is_none(), "--repo only applies to local branches");
            let file = cwd
                .join(raw)
                .canonicalize()
                .context("output file or directory is missing")?;
            ensure!(
                file.is_dir() || file.is_file(),
                "expected an existing file or directory"
            );
            let meta = file.metadata()?;
            let modified = meta
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            revision = format!("{}-{}", modified.as_nanos(), meta.len());
            let label = file
                .file_name()
                .context("invalid path")?
                .to_string_lossy()
                .into_owned();
            (
                file.to_str().context("non-UTF8 path")?.to_owned(),
                label,
                file_kind(&file),
                None,
            )
        };
    let title = title
        .unwrap_or(default)
        .trim()
        .chars()
        .take(180)
        .collect::<String>();
    let kind = kind.unwrap_or_else(|| category.into());
    ensure!(
        !title.is_empty() && !title.chars().any(char::is_control),
        "invalid title"
    );
    ensure!(
        !kind.is_empty()
            && kind.len() <= 24
            && kind
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "invalid output kind"
    );
    Ok(Item {
        id: String::new(),
        title,
        kind,
        target,
        repo,
        session: String::new(),
        agent: String::new(),
        pane: String::new(),
        at: now_epoch(),
        worker: None,
        revision,
    })
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn report(store: &Store, item: &Item, repo: &Path) -> Result<PathBuf> {
    let sha = commit(repo, &item.target)?;
    let log = git(
        repo,
        &[
            "log",
            "-6",
            "--no-show-signature",
            "--format=%h  %as  %s",
            &sha,
        ],
    )?;
    let mut changes = String::new();
    if git(repo, &["branch", "--show-current"]).ok().as_deref() == Some(&item.target) {
        if let Ok(status) = git(repo, &["status", "--porcelain", "--untracked-files=all"]) {
            let count = status.lines().count();
            changes = format!("<p>{count} paths with local changes in this checkout</p>");
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(&store.dir)?;
    let path = store.dir.join(format!("{}.html", super::digest(&item.id)));
    write!(
        file,
        r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'"><title>{}</title><style>body{{background:#101922;color:#dbe7f1;font:16px/1.6 system-ui;max-width:780px;margin:9vh auto;padding:0 24px;overflow-wrap:anywhere}}small,h2{{color:#73dacc;letter-spacing:.1em;font-size:13px}}h1{{font-size:34px;margin:8px 0}}code,pre{{color:#adc2d5;white-space:pre-wrap}}pre{{background:#182635;border-radius:12px;padding:22px;line-height:2}}</style><small>AW / LOCAL BRANCH</small><h1>{}</h1><code>{}</code><p>{} · {}</p>{changes}<h2>RECENT COMMITS</h2><pre>{}</pre>"#,
        escape(&item.title),
        escape(&item.target),
        escape(&repo.to_string_lossy()),
        escape(&item.title),
        escape(&sha[..10]),
        escape(&log)
    )?;
    file.persist(&path)?;
    Ok(path)
}

// Dispatch from the verified target, never from a caller-provided kind.
// Unknown formats, scripts, packages and app bundles are reveal-only.
pub(super) fn destination(store: &Store, item: &Item) -> Result<Destination> {
    if let Some(repo) = &item.repo {
        return Ok(Destination::Open(report(store, item, repo)?));
    }
    if item.target.contains("://") {
        return Ok(Destination::Web(web(&item.target)?.to_string()));
    }
    let file = Path::new(&item.target);
    ensure!(
        file.is_absolute() && file.canonicalize().ok().as_deref() == Some(file),
        "missing or moved output"
    );
    use std::os::unix::fs::PermissionsExt;
    let safe = if file.is_dir() {
        file.extension().is_none() || file.join(".git").exists() && ext(file) != "app"
    } else if !file.is_file() || file.metadata()?.permissions().mode() & 0o111 != 0 {
        false
    } else {
        matches!(
            file_kind(file),
            "image" | "video" | "audio" | "html" | "document" | "sheet" | "slides" | "pdf"
        ) || matches!(ext(file).as_str(), "glb" | "usdz" | "stl")
    };
    Ok(if safe {
        Destination::Open(file.to_owned())
    } else {
        Destination::Reveal(file.to_owned())
    })
}
