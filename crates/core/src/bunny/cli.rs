//! Thin CLI for `pinned bunny <upload|download|list|delete>`, forwarding through the local
//! harness Unix socket so shell workflows and scripts share the same access control and streaming.

use super::ToolCall;
use crate::agent::{Message, SOCK_ENV, TAB_ENV, TASK_ENV};
use crate::ipc::UnixStream;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

const USAGE: &str = "usage:
  pinned bunny upload <local_path> <remote_path> [--zone <z>] [--content-type <ct>] [--delete-local]
  pinned bunny download <remote_path> [<local_path> | --inline] [--zone <z>]
  pinned bunny list [<prefix>] [--zone <z>] [--limit <n>]
  pinned bunny delete <remote_path> [--zone <z>]";

fn parse_args(args: &[String]) -> Result<ToolCall, String> {
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    let mut zone = None;
    let mut content_type = None;
    let mut delete_local = false;
    let mut inline = false;
    let mut limit = None;
    let mut pos = Vec::new();
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--zone" => zone = Some(iter.next().ok_or("--zone requires a value")?.clone()),
            "--content-type" => content_type = Some(iter.next().ok_or("--content-type requires a value")?.clone()),
            "--delete-local" => delete_local = true,
            "--inline" => inline = true,
            "--limit" => {
                let raw = iter.next().ok_or("--limit requires a number")?;
                limit = Some(raw.parse::<u32>().map_err(|_| format!("invalid --limit `{raw}`"))?);
            }
            flag if flag.starts_with("--") => return Err(format!("unknown option `{flag}`\n{USAGE}")),
            value => pos.push(value.to_owned()),
        }
    }
    match cmd.as_str() {
        "upload" => {
            if pos.len() != 2 || inline || limit.is_some() {
                return Err(USAGE.into());
            }
            Ok(ToolCall::Upload {
                local_path: Some(pos[0].clone()),
                content: None,
                remote_path: pos[1].clone(),
                zone,
                content_type,
                delete_local,
            })
        }
        "download" => {
            if pos.is_empty() || pos.len() > 2 || content_type.is_some() || delete_local || limit.is_some() {
                return Err(USAGE.into());
            }
            let local_path = pos.get(1).cloned();
            if local_path.is_some() == inline {
                return Err("pass either <local_path> or --inline, not both".into());
            }
            Ok(ToolCall::Download { remote_path: pos[0].clone(), local_path, inline, zone })
        }
        "list" => {
            if pos.len() > 1 || content_type.is_some() || delete_local || inline {
                return Err(USAGE.into());
            }
            Ok(ToolCall::List { prefix: pos.into_iter().next(), zone, limit })
        }
        "delete" => {
            if pos.len() != 1 || content_type.is_some() || delete_local || inline || limit.is_some() {
                return Err(USAGE.into());
            }
            Ok(ToolCall::Delete { remote_path: pos[0].clone(), zone })
        }
        _ => Err(USAGE.into()),
    }
}

/// Makes the local path absolute. The machine resolves a relative one from the tab's folder, which the shell may have left.
fn from_dir(mut call: ToolCall, dir: &Path) -> ToolCall {
    if let ToolCall::Upload { local_path: Some(path), .. } | ToolCall::Download { local_path: Some(path), .. } = &mut call {
        if !path.trim().is_empty() && !path.starts_with("~/") && !path.starts_with("~\\") {
            *path = dir.join(&*path).to_string_lossy().into_owned();
        }
    }
    call
}

fn env_opt(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty() && !v.starts_with('$'))
}

fn send(message: &Message, timeout: Duration) -> Result<String, String> {
    let sock = std::env::var(SOCK_ENV).map_err(|_| format!("{SOCK_ENV} is not set: run this inside a pinned session"))?;
    let mut stream = UnixStream::connect(sock).map_err(|e| format!("pinned is not running: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    writeln!(stream, "{}", serde_json::to_string(message).unwrap()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).map_err(|e| format!("pinned did not answer: {e}"))?;
    serde_json::from_str::<Result<String, String>>(&reply).map_err(|e| format!("pinned sent a bad answer {reply:?}: {e}"))?
}

pub fn run(args: &[String]) -> i32 {
    let dir = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("pinned bunny: cannot read the current folder: {e}");
            return 1;
        }
    };
    let call = match parse_args(args) {
        Ok(call) => from_dir(call, &dir),
        Err(e) => {
            eprintln!("pinned bunny: {e}");
            return 2;
        }
    };
    let timeout = match call {
        ToolCall::Upload { .. } | ToolCall::Download { .. } => Duration::from_secs(1800),
        _ => Duration::from_secs(70),
    };
    let message = Message::Bunny { tab: env_opt(TAB_ENV), task: env_opt(TASK_ENV), call };
    match send(&message, timeout) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("pinned bunny: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_upload_download_list_and_delete_flags() {
        assert_eq!(
            parse_args(&args(&["upload", "out.mp4", "reels/ep1.mp4", "--zone", "media", "--content-type", "video/mp4", "--delete-local"])),
            Ok(ToolCall::Upload {
                local_path: Some("out.mp4".into()),
                content: None,
                remote_path: "reels/ep1.mp4".into(),
                zone: Some("media".into()),
                content_type: Some("video/mp4".into()),
                delete_local: true,
            })
        );
        assert_eq!(
            parse_args(&args(&["download", "notes.txt", "--inline"])),
            Ok(ToolCall::Download { remote_path: "notes.txt".into(), local_path: None, inline: true, zone: None })
        );
        assert_eq!(
            parse_args(&args(&["download", "ep1.mp4", "./ep1.mp4", "--zone", "media"])),
            Ok(ToolCall::Download { remote_path: "ep1.mp4".into(), local_path: Some("./ep1.mp4".into()), inline: false, zone: Some("media".into()) })
        );
        assert!(parse_args(&args(&["download", "ep1.mp4", "./ep1.mp4", "--inline"])).is_err());
        assert_eq!(
            parse_args(&args(&["list", "reels/", "--limit", "25"])),
            Ok(ToolCall::List { prefix: Some("reels/".into()), zone: None, limit: Some(25) })
        );
        assert_eq!(
            parse_args(&args(&["delete", "reels/ep1.mp4", "--zone", "media"])),
            Ok(ToolCall::Delete { remote_path: "reels/ep1.mp4".into(), zone: Some("media".into()) })
        );
        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["unknown"])).is_err());
    }

    #[test]
    fn a_relative_local_path_starts_from_the_shells_folder() {
        let shell = std::env::temp_dir().join("project").join("output");
        let local = |line: &[&str]| match from_dir(parse_args(&args(line)).unwrap(), &shell) {
            ToolCall::Upload { local_path, .. } | ToolCall::Download { local_path, .. } => local_path,
            other => panic!("{other:?}"),
        };
        let here = shell.join("clip.mp4").display().to_string();
        assert_eq!(local(&["upload", "clip.mp4", "clip.mp4", "--delete-local"]), Some(here.clone()));
        assert_eq!(local(&["download", "clip.mp4", "clip.mp4"]), Some(here.clone()));
        assert_eq!(local(&["upload", &here, "clip.mp4"]), Some(here));
        assert_eq!(local(&["upload", "~/clip.mp4", "clip.mp4"]), Some("~/clip.mp4".into()));
        assert_eq!(local(&["download", "clip.mp4", "--inline"]), None);
    }
}
