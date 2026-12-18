//! `pinned evidence`: posts proof photos or videos on a pull request without committing them.
//! Files become assets of one prerelease and the comment links or embeds them.

use crate::process;
use serde::Deserialize;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub const SUBCOMMAND: &str = "evidence";
pub const TAG: &str = "pinned-evidence";
const USAGE: &str = "usage: pinned evidence <image-or-video-file>... --caption \"<what the proof shows>\" [--pr <number>]";
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mov"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaKind {
    Image,
    Video,
}

fn classify_media(path: &Path) -> Result<(MediaKind, String), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if IMAGE_EXTS.contains(&ext.as_str()) {
        return Ok((MediaKind::Image, ext));
    }
    if VIDEO_EXTS.contains(&ext.as_str()) {
        return Ok((MediaKind::Video, ext));
    }
    Err(format!(
        "{} has an unsupported format: use png, jpg, jpeg, webp, gif, mp4, webm or mov",
        path.display()
    ))
}

#[derive(Debug, PartialEq)]
struct Args {
    files: Vec<PathBuf>,
    caption: String,
    pr: Option<u64>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let (mut files, mut caption, mut pr) = (Vec::new(), None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--caption" => caption = args.next().filter(|c| !c.trim().is_empty()).cloned(),
            "--pr" => pr = Some(args.next().and_then(|n| n.trim_start_matches('#').parse().ok()).ok_or(USAGE)?),
            _ if !arg.starts_with("--") => files.push(PathBuf::from(arg)),
            _ => return Err(USAGE.into()),
        }
    }
    if files.is_empty() {
        return Err(USAGE.into());
    }
    Ok(Args { files, caption: caption.ok_or(USAGE)?, pr })
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Repo {
    name_with_owner: String,
    default_branch_ref: Branch,
    #[serde(default)]
    is_private: bool,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Branch {
    name: String,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Pr {
    number: u64,
    head_ref_name: String,
}

#[derive(Deserialize)]
struct Comment {
    html_url: String,
    body: String,
}

#[derive(Debug, PartialEq, Eq)]
struct UploadedAsset {
    kind: MediaKind,
    name: String,
    url: String,
}

/// Marks the comment a file set already produced, so a rerun finds it instead of posting again.
fn marker(files: &[String]) -> String {
    format!("<!-- pinned-evidence: {} -->", files.join(", "))
}

/// The comment already posted for `files`, from `gh api --jq '.[] | {html_url, body}'` lines.
fn posted(lines: &str, files: &[String]) -> Option<String> {
    let marker = marker(files);
    lines.lines().filter_map(|l| serde_json::from_str::<Comment>(l).ok()).find(|c| c.body.contains(&marker)).map(|c| c.html_url)
}

/// Branch names hold slashes and other characters an asset name can't.
fn asset_name(branch: &str, unix: u64, ext: &str) -> String {
    let branch: String = branch.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' { c } else { '-' }).collect();
    format!("{}-{unix}.{ext}", branch.trim_matches('-'))
}

fn indexed_asset_name(branch: &str, unix: u64, index: usize, total: usize, ext: &str) -> String {
    if total == 1 {
        asset_name(branch, unix, ext)
    } else {
        let branch: String = branch.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' { c } else { '-' }).collect();
        format!("{}-{unix}-{}.{ext}", branch.trim_matches('-'), index + 1)
    }
}

fn asset_url(repo: &str, asset: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{TAG}/{asset}")
}

fn comment_body(caption: &str, assets: &[UploadedAsset], files: &[String], is_private: bool) -> String {
    let links: Vec<String> = assets
        .iter()
        .map(|asset| match asset.kind {
            MediaKind::Image => format!("![{}]({})", asset.name, asset.url),
            MediaKind::Video => format!("[{}]({})", asset.name, asset.url),
        })
        .collect();
    let has_video = assets.iter().any(|a| a.kind == MediaKind::Video);
    let has_image = assets.iter().any(|a| a.kind == MediaKind::Image);
    let note = match (has_image, has_video, is_private) {
        (false, true, _) => format!(
            "The video is an asset of this repository's `{TAG}` prerelease, so it opens or downloads instead of playing here. Nothing was committed."
        ),
        (true, false, true) => format!(
            "The proof image is an asset of this private repository's `{TAG}` prerelease, so viewing it requires an authenticated GitHub session. Nothing was committed."
        ),
        (true, false, false) => format!(
            "The proof image is an asset of this repository's `{TAG}` prerelease. Nothing was committed."
        ),
        (true, true, true) => format!(
            "The proof files are assets of this private repository's `{TAG}` prerelease; images require an authenticated GitHub session and videos open or download. Nothing was committed."
        ),
        _ => format!(
            "The proof files are assets of this repository's `{TAG}` prerelease; videos open or download instead of playing here. Nothing was committed."
        ),
    };
    format!("## Proof\n\n{}\n\n{}\n\n{note}\n\n{}\n", caption.trim(), links.join("\n\n"), marker(files))
}

/// The programs the subcommand runs, found on `path` the way a shell finds them.
struct Tools {
    path: OsString,
}

impl Tools {
    fn find(&self, program: &str) -> Option<PathBuf> {
        std::env::split_paths(&self.path).map(|dir| dir.join(format!("{program}{}", std::env::consts::EXE_SUFFIX))).find(|p| p.is_file())
    }

    /// Runs `program` and returns its stdout, or its stderr as the error.
    fn run<S: AsRef<OsStr>>(&self, program: &str, args: &[S]) -> Result<String, String> {
        let out = process::command(program).args(args).env("PATH", &self.path).output().map_err(|e| format!("could not run {program}: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if out.status.success() {
            Ok(stdout)
        } else {
            Err(if stderr.is_empty() { stdout } else { stderr })
        }
    }

    fn gh_json<T: for<'de> Deserialize<'de>>(&self, args: &[&str]) -> Result<T, String> {
        let out = self.run("gh", args)?;
        serde_json::from_str(&out).map_err(|e| format!("gh {} answered {out:?}: {e}", args.join(" ")))
    }
}

pub fn run(args: &[String]) -> Result<String, String> {
    let tools = Tools { path: std::env::var_os("PATH").unwrap_or_default() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    post(parse_args(args)?, &tools, now)
}

fn post(args: Args, tools: &Tools, now: u64) -> Result<String, String> {
    let mut validated: Vec<(PathBuf, String, MediaKind, String)> = Vec::with_capacity(args.files.len());
    for path in &args.files {
        let name = path.file_name().and_then(|f| f.to_str()).filter(|_| path.is_file());
        let name = name.ok_or_else(|| format!("{} is not a proof file", path.display()))?.to_owned();
        let (kind, ext) = classify_media(path)?;
        validated.push((path.clone(), name, kind, ext));
    }
    let file_names: Vec<String> = validated.iter().map(|(_, name, _, _)| name.clone()).collect();
    tools.find("gh").ok_or("gh is not installed: install the GitHub CLI from https://cli.github.com")?;
    tools.run("gh", &["auth", "status"]).map_err(|e| format!("gh is not signed in: run `gh auth login`.\n{e}"))?;
    let repo: Repo = tools.gh_json(&["repo", "view", "--json", "nameWithOwner,defaultBranchRef,isPrivate"])?;
    let number = args.pr.map(|n| n.to_string());
    let mut view = vec!["pr", "view"];
    view.extend(number.as_deref());
    view.extend(["--json", "number,headRefName"]);
    let pr: Pr = tools.gh_json(&view).map_err(|e| match args.pr {
        Some(n) => format!("no pull request #{n} in {}: {e}", repo.name_with_owner),
        None => format!("no pull request for this branch: open one with `gh pr create` first, or pass --pr <number>.\n{e}"),
    })?;

    let comments = format!("repos/{}/issues/{}/comments", repo.name_with_owner, pr.number);
    let lines = tools.run("gh", &["api", "--paginate", &comments, "--jq", ".[] | {html_url, body}"])?;
    if let Some(url) = posted(&lines, &file_names) {
        return Ok(url);
    }

    sweep_stale_staging(&std::env::temp_dir());
    static STAGINGS: AtomicU32 = AtomicU32::new(0);
    let n = STAGINGS.fetch_add(1, Ordering::Relaxed);
    let staging = std::env::temp_dir().join(format!("pinned-evidence-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result = upload_and_comment(&args.caption, &validated, &file_names, tools, &repo, &pr, &staging, now);
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Removes leftover `pinned-evidence-*` staging dirs older than 24h from crashed runs.
pub fn sweep_stale_staging(root: &Path) {
    let keep = std::time::Duration::from_secs(24 * 3600);
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("pinned-evidence-") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_dir() {
            continue;
        }
        if meta.modified().ok().is_some_and(|t| now.duration_since(t).unwrap_or_default() > keep) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn upload_and_comment(
    caption: &str,
    validated: &[(PathBuf, String, MediaKind, String)],
    file_names: &[String],
    tools: &Tools,
    repo: &Repo,
    pr: &Pr,
    staging: &Path,
    now: u64,
) -> Result<String, String> {
    let total = validated.len();
    let mut staged: Vec<(MediaKind, PathBuf, String)> = Vec::with_capacity(total);
    for (index, (source, file, kind, ext)) in validated.iter().enumerate() {
        let prepared = match kind {
            MediaKind::Video if ext == "webm" && tools.find("ffmpeg").is_some() => {
                let mp4 = staging.join(indexed_asset_name(&pr.head_ref_name, now, index, total, "mp4"));
                // An mp4 opens in the browser's player on more systems than a webm.
                let input = source.as_os_str();
                let ffmpeg = [OsStr::new("-v"), "error".as_ref(), "-y".as_ref(), "-i".as_ref(), input, "-c:v".as_ref(), "libx264".as_ref()];
                let rest = ["-pix_fmt".as_ref(), "yuv420p".as_ref(), "-movflags".as_ref(), "+faststart".as_ref(), mp4.as_os_str()];
                tools.run("ffmpeg", &[&ffmpeg[..], &rest[..]].concat()).map_err(|e| format!("ffmpeg could not convert {file}: {e}"))?;
                mp4
            }
            _ => {
                let copy = staging.join(indexed_asset_name(&pr.head_ref_name, now, index, total, ext));
                std::fs::copy(source, &copy).map_err(|e| e.to_string())?;
                copy
            }
        };
        let asset = prepared.file_name().unwrap().to_string_lossy().into_owned();
        staged.push((*kind, prepared, asset));
    }

    if let Err(e) = tools.run("gh", &["release", "view", TAG, "--json", "tagName"]) {
        if !e.contains("not found") {
            return Err(format!("could not read release {TAG}: {e}"));
        }
        let notes = "Proof photos and videos that pinned posted on pull requests. Each asset is linked from a pull request comment.";
        let create = ["release", "create", TAG, "--prerelease", "--title", TAG, "--notes", notes, "--target", &repo.default_branch_ref.name];
        tools.run("gh", &create).map_err(|e| format!("could not create release {TAG}: {e}"))?;
    }

    let mut uploaded: Vec<UploadedAsset> = Vec::with_capacity(staged.len());
    for (kind, path, asset) in staged {
        let upload = [OsStr::new("release"), "upload".as_ref(), TAG.as_ref(), path.as_os_str(), "--clobber".as_ref()];
        tools.run("gh", &upload).map_err(|e| format!("uploading {asset} to release {TAG} failed: {e}"))?;
        let url = asset_url(&repo.name_with_owner, &asset);
        uploaded.push(UploadedAsset { kind, name: asset, url });
    }

    let body = staging.join("comment.md");
    std::fs::write(&body, comment_body(caption, &uploaded, file_names, repo.is_private)).map_err(|e| e.to_string())?;
    let number = pr.number.to_string();
    let comment = [OsStr::new("pr"), "comment".as_ref(), number.as_ref(), "--body-file".as_ref(), body.as_os_str()];
    tools.run("gh", &comment).map_err(|e| format!("could not comment on pull request #{}: {e}", pr.number))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn args_name_one_or_more_files_caption_and_maybe_the_pr() {
        assert_eq!(
            parse_args(&strings(&["v.webm", "--caption", "Saves the form.", "--pr", "#42"])),
            Ok(Args { files: vec!["v.webm".into()], caption: "Saves the form.".into(), pr: Some(42) })
        );
        assert_eq!(
            parse_args(&strings(&["--caption", "c", "before.png", "after.png"])),
            Ok(Args { files: vec!["before.png".into(), "after.png".into()], caption: "c".into(), pr: None })
        );
        for bad in [&["v.webm"][..], &["--caption", "c"], &["v.webm", "--caption", " "], &["v.webm", "--caption", "c", "--pr", "x"]] {
            assert_eq!(parse_args(&strings(bad)), Err(USAGE.into()), "{bad:?}");
        }
    }

    #[test]
    fn media_classification_accepts_photos_and_videos_and_rejects_svg_or_text() {
        for img in ["a.png", "b.JPG", "c.jpeg", "d.webp", "e.gif"] {
            assert_eq!(classify_media(Path::new(img)).unwrap().0, MediaKind::Image, "{img}");
        }
        for vid in ["a.mp4", "b.webm", "c.mov"] {
            assert_eq!(classify_media(Path::new(vid)).unwrap().0, MediaKind::Video, "{vid}");
        }
        for bad in ["diagram.svg", "notes.txt", "noext"] {
            assert!(classify_media(Path::new(bad)).unwrap_err().contains("unsupported format"), "{bad}");
        }
    }

    #[test]
    fn gh_answers_parse_into_the_repo_and_the_pr() {
        let repo: Repo = serde_json::from_str(r#"{"defaultBranchRef":{"name":"main"},"nameWithOwner":"acme/app"}"#).unwrap();
        assert_eq!(repo, Repo { name_with_owner: "acme/app".into(), default_branch_ref: Branch { name: "main".into() }, is_private: false });
        let private_repo: Repo = serde_json::from_str(r#"{"defaultBranchRef":{"name":"main"},"nameWithOwner":"acme/app","isPrivate":true}"#).unwrap();
        assert!(private_repo.is_private);
        let pr: Pr = serde_json::from_str(r#"{"headRefName":"eng-7/fix-export","number":42}"#).unwrap();
        assert_eq!(pr, Pr { number: 42, head_ref_name: "eng-7/fix-export".into() });
    }

    #[test]
    fn assets_are_named_after_the_branch_and_the_time() {
        assert_eq!(asset_name("eng-7/fix export", 1792400050, "mp4"), "eng-7-fix-export-1792400050.mp4");
        assert_eq!(asset_name("/weird/", 1, "webm"), "weird-1.webm");
        assert_eq!(indexed_asset_name("eng-7/fix", 10, 0, 2, "png"), "eng-7-fix-10-1.png");
        assert_eq!(indexed_asset_name("eng-7/fix", 10, 1, 2, "png"), "eng-7-fix-10-2.png");
    }

    #[test]
    fn the_comment_links_video_and_embeds_images_under_a_proof_heading() {
        let url = asset_url("acme/app", "eng-7-1.mp4");
        assert_eq!(url, "https://github.com/acme/app/releases/download/pinned-evidence/eng-7-1.mp4");
        let video_asset = UploadedAsset { kind: MediaKind::Video, name: "eng-7-1.mp4".into(), url: url.clone() };
        assert_eq!(
            comment_body(" The export downloads.\nNo 500 in the log. ", &[video_asset], &["page@ab.webm".into()], false),
            "## Proof\n\nThe export downloads.\nNo 500 in the log.\n\n[eng-7-1.mp4](https://github.com/acme/app/releases/download/pinned-evidence/eng-7-1.mp4)\n\n\
             The video is an asset of this repository's `pinned-evidence` prerelease, so it opens or downloads instead of playing here. Nothing was committed.\n\n\
             <!-- pinned-evidence: page@ab.webm -->\n"
        );
        let img_url = asset_url("acme/app", "eng-7-1.png");
        let img_asset = UploadedAsset { kind: MediaKind::Image, name: "eng-7-1.png".into(), url: img_url };
        let img_body = comment_body("Fixed button alignment.", &[img_asset], &["after.png".into()], false);
        assert!(img_body.contains("![eng-7-1.png](https://github.com/acme/app/releases/download/pinned-evidence/eng-7-1.png)"));
        assert!(!img_body.contains("video"));
        assert!(img_body.contains("<!-- pinned-evidence: after.png -->"));
    }

    #[test]
    fn a_file_already_posted_on_the_pr_is_found_by_its_marker() {
        let lines = r###"{"body":"LGTM","html_url":"https://github.com/acme/app/pull/42#issuecomment-1"}
{"body":"## Proof\n\nx\n\n<!-- pinned-evidence: page@ab.webm -->\n","html_url":"https://github.com/acme/app/pull/42#issuecomment-2"}"###;
        assert_eq!(posted(lines, &["page@ab.webm".into()]), Some("https://github.com/acme/app/pull/42#issuecomment-2".into()));
        assert_eq!(posted(lines, &["other.webm".into()]), None);
        assert_eq!(posted("", &["page@ab.webm".into()]), None);
    }

    /// A fake `gh` (and optionally `ffmpeg`) first on PATH, which logs each call and keeps the
    /// release and the PR's comments in files, as GitHub would between runs.
    #[cfg(unix)]
    struct Fake {
        dir: PathBuf,
    }

    #[cfg(unix)]
    const FAKE_GH: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "gh $*" >> "$D/calls"
case "$1 $2" in
  "auth status") [ -f "$D/signed-out" ] && { echo "You are not logged into any GitHub hosts." >&2; exit 1; }; exit 0 ;;
  "repo view") [ -f "$D/private" ] && { echo '{"defaultBranchRef":{"name":"main"},"nameWithOwner":"acme/app","isPrivate":true}'; exit 0; }
    echo '{"defaultBranchRef":{"name":"main"},"nameWithOwner":"acme/app","isPrivate":false}' ;;
  "pr view") [ -f "$D/no-pr" ] && { echo 'no pull requests found for branch "eng-7/fix"' >&2; exit 1; }
    echo '{"headRefName":"eng-7/fix","number":42}' ;;
  "api --paginate") cat "$D/comments" 2>/dev/null || true ;;
  "release view") [ -f "$D/release" ] || { echo "release not found" >&2; exit 1; } ;;
  "release create") touch "$D/release" ;;
  "release upload") [ -f "$D/upload-fails" ] && { echo "HTTP 422: Validation Failed" >&2; exit 1; }; basename "$4" >> "$D/assets" ;;
  "pr comment") /usr/bin/python3 -c 'import json,sys; print(json.dumps({"body": open(sys.argv[1]).read(), "html_url": "https://github.com/acme/app/pull/42#issuecomment-9"}))' "$5" >> "$D/comments"
    echo "https://github.com/acme/app/pull/42#issuecomment-9" ;;
  *) echo "unexpected gh $*" >&2; exit 2 ;;
esac
"#;

    #[cfg(unix)]
    const FAKE_FFMPEG: &str = "#!/bin/sh\necho \"ffmpeg $*\" >> \"$(dirname \"$0\")/calls\"\nfor last; do :; done\ntouch \"$last\"\n";

    #[cfg(unix)]
    impl Fake {
        fn new(name: &str, ffmpeg: bool) -> Fake {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("pinned-fake-gh-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let mut tools = vec![("gh", FAKE_GH)];
            if ffmpeg {
                tools.push(("ffmpeg", FAKE_FFMPEG));
            }
            for (tool, script) in tools {
                std::fs::write(dir.join(tool), script).unwrap();
                std::fs::set_permissions(dir.join(tool), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            for tool in ["dirname", "cat", "touch", "basename"] {
                let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.is_file()).unwrap();
                std::os::unix::fs::symlink(real, dir.join(tool)).unwrap();
            }
            std::fs::write(dir.join("page@ab.webm"), b"webm").unwrap();
            std::fs::write(dir.join("before.png"), b"\x89PNGbefore").unwrap();
            std::fs::write(dir.join("after.png"), b"\x89PNGafter").unwrap();
            std::fs::write(dir.join("diagram.svg"), b"<svg/>").unwrap();
            Fake { dir }
        }

        fn post(&self, extra: &[&str]) -> Result<String, String> {
            self.post_files(&["page@ab.webm"], "The export downloads.", extra)
        }

        fn post_files(&self, files: &[&str], caption: &str, extra: &[&str]) -> Result<String, String> {
            let mut args: Vec<String> = files.iter().map(|f| self.dir.join(f).display().to_string()).collect();
            args.extend(strings(&["--caption", caption]));
            args.extend(strings(extra));
            let tools = Tools { path: std::env::join_paths([self.dir.as_path()]).unwrap() };
            post(parse_args(&args)?, &tools, 1792400050)
        }

        fn calls(&self) -> Vec<String> {
            let calls = std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default();
            calls.lines().map(|l| l.replace(&self.dir.display().to_string(), "<fake>")).map(|l| redact_staging(&l)).collect()
        }

        fn touch(&self, file: &str) {
            std::fs::write(self.dir.join(file), "").unwrap();
        }
    }

    #[cfg(unix)]
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    fn redact_staging(line: &str) -> String {
        line.split(' ').map(|w| if w.contains("pinned-evidence-") { "<staging>/".to_owned() + w.rsplit('/').next().unwrap() } else { w.to_owned() }).collect::<Vec<_>>().join(" ")
    }

    #[cfg(unix)]
    const LOOKUP: [&str; 4] = [
        "gh auth status",
        "gh repo view --json nameWithOwner,defaultBranchRef,isPrivate",
        "gh pr view --json number,headRefName",
        "gh api --paginate repos/acme/app/issues/42/comments --jq .[] | {html_url, body}",
    ];

    #[cfg(unix)]
    #[test]
    fn the_first_run_creates_the_release_uploads_once_and_comments_once_and_a_rerun_posts_nothing() {
        let fake = Fake::new("first", true);
        assert_eq!(fake.post(&[]), Ok("https://github.com/acme/app/pull/42#issuecomment-9".into()));
        let mut expected = LOOKUP.map(String::from).to_vec();
        expected.extend([
            "ffmpeg -v error -y -i <fake>/page@ab.webm -c:v libx264 -pix_fmt yuv420p -movflags +faststart <staging>/eng-7-fix-1792400050.mp4".into(),
            "gh release view pinned-evidence --json tagName".into(),
            "gh release create pinned-evidence --prerelease --title pinned-evidence --notes Proof photos and videos that pinned posted on pull requests. Each asset is linked from a pull request comment. --target main".into(),
            "gh release upload pinned-evidence <staging>/eng-7-fix-1792400050.mp4 --clobber".into(),
            "gh pr comment 42 --body-file <staging>/comment.md".into(),
        ]);
        assert_eq!(fake.calls(), expected);
        assert_eq!(std::fs::read_to_string(fake.dir.join("assets")).unwrap(), "eng-7-fix-1792400050.mp4\n");
        let comments = std::fs::read_to_string(fake.dir.join("comments")).unwrap();
        assert!(comments.contains("## Proof\\n\\nThe export downloads.\\n\\n[eng-7-fix-1792400050.mp4](https://github.com/acme/app/releases/download/pinned-evidence/eng-7-fix-1792400050.mp4)"));

        std::fs::remove_file(fake.dir.join("calls")).unwrap();
        assert_eq!(fake.post(&[]), Ok("https://github.com/acme/app/pull/42#issuecomment-9".into()));
        assert_eq!(fake.calls(), LOOKUP);
        assert_eq!(std::fs::read_to_string(fake.dir.join("comments")).unwrap().lines().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn photos_upload_without_ffmpeg_embed_inline_and_deduplicate_multiple_images() {
        let fake = Fake::new("photos", false);
        fake.touch("release");
        assert_eq!(
            fake.post_files(&["before.png", "after.png"], "Before and after layout fix.", &[]),
            Ok("https://github.com/acme/app/pull/42#issuecomment-9".into())
        );
        assert!(!fake.calls().iter().any(|c| c.starts_with("ffmpeg")));
        assert_eq!(
            std::fs::read_to_string(fake.dir.join("assets")).unwrap(),
            "eng-7-fix-1792400050-1.png\neng-7-fix-1792400050-2.png\n"
        );
        let comments = std::fs::read_to_string(fake.dir.join("comments")).unwrap();
        assert!(comments.contains("![eng-7-fix-1792400050-1.png](https://github.com/acme/app/releases/download/pinned-evidence/eng-7-fix-1792400050-1.png)"));
        assert!(comments.contains("![eng-7-fix-1792400050-2.png](https://github.com/acme/app/releases/download/pinned-evidence/eng-7-fix-1792400050-2.png)"));
        assert!(comments.contains("<!-- pinned-evidence: before.png, after.png -->"));

        std::fs::remove_file(fake.dir.join("calls")).unwrap();
        assert_eq!(
            fake.post_files(&["before.png", "after.png"], "Before and after layout fix.", &[]),
            Ok("https://github.com/acme/app/pull/42#issuecomment-9".into())
        );
        assert_eq!(fake.calls(), LOOKUP);
    }

    #[cfg(unix)]
    #[test]
    fn private_repo_photo_adds_auth_note_and_svg_fails_before_gh() {
        let fake = Fake::new("private", false);
        fake.touch("release");
        fake.touch("private");
        let err = fake.post_files(&["diagram.svg"], "Bad format.", &[]).unwrap_err();
        assert!(err.contains("unsupported format"));
        assert!(fake.calls().is_empty(), "invalid format fails at boundary before invoking gh");

        assert!(fake.post_files(&["after.png"], "Fixed spacing.", &[]).is_ok());
        let comments = std::fs::read_to_string(fake.dir.join("comments")).unwrap();
        assert!(comments.contains("authenticated GitHub session"));
    }

    #[cfg(unix)]
    #[test]
    fn without_ffmpeg_the_webm_is_uploaded_to_the_existing_release_of_the_named_pr() {
        let fake = Fake::new("webm", false);
        fake.touch("release");
        assert!(fake.post(&["--pr", "42"]).is_ok());
        let calls = fake.calls();
        assert_eq!(calls[2], "gh pr view 42 --json number,headRefName");
        assert_eq!(
            calls[4..],
            [
                "gh release view pinned-evidence --json tagName",
                "gh release upload pinned-evidence <staging>/eng-7-fix-1792400050.webm --clobber",
                "gh pr comment 42 --body-file <staging>/comment.md",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn failures_say_what_to_do() {
        let fake = Fake::new("failures", false);
        fake.touch("upload-fails");
        assert_eq!(fake.post(&[]), Err("uploading eng-7-fix-1792400050.webm to release pinned-evidence failed: HTTP 422: Validation Failed".into()));
        assert!(!fake.calls().iter().any(|c| c.starts_with("gh pr comment")));
        fake.touch("no-pr");
        assert_eq!(
            fake.post(&[]),
            Err("no pull request for this branch: open one with `gh pr create` first, or pass --pr <number>.\nno pull requests found for branch \"eng-7/fix\"".into())
        );
        fake.touch("signed-out");
        assert_eq!(fake.post(&[]), Err("gh is not signed in: run `gh auth login`.\nYou are not logged into any GitHub hosts.".into()));
        let tools = Tools { path: OsString::from("/nonexistent") };
        let args = Args { files: vec![fake.dir.join("page@ab.webm")], caption: "c".into(), pr: None };
        assert_eq!(post(args, &tools, 1), Err("gh is not installed: install the GitHub CLI from https://cli.github.com".into()));
        let args = Args { files: vec![fake.dir.join("missing.webm")], caption: "c".into(), pr: None };
        assert_eq!(post(args, &tools, 1), Err(format!("{} is not a proof file", fake.dir.join("missing.webm").display())));
    }
}
