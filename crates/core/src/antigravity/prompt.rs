//! What the user typed, as the transcript shows it and as `agy` is told it.

use super::kit::Kit;
use super::transcript::Picture;
use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The largest picture that goes along with a prompt.
const PICTURE_BYTES: u64 = 10 << 20;

pub struct Prompt {
    pub typed: String,
    /// The user's line in the transcript.
    pub shown: String,
    pub pictures: Vec<Picture>,
    /// What a command or a skill tells the model in its place.
    pub told: Option<String>,
}

impl Prompt {
    /// `typed`, with the pictures it names from `folders`.
    pub fn read(typed: String, kit: &Kit, folders: &[PathBuf]) -> Prompt {
        if let Some((name, args)) = command(&typed) {
            let (args, pictures) = pictures(args, folders);
            if let Some(told) = kit.expand(name, &args) {
                let shown = format!("<command-message>{name}</command-message>\n<command-name>/{name}</command-name>\n<command-args>{args}</command-args>");
                return Prompt { shown, pictures, told: Some(told), typed };
            }
        }
        let (shown, pictures) = pictures(&typed, folders);
        Prompt { shown, pictures, told: None, typed }
    }

    /// The prompt's blocks, with `context` for the model after the user's words.
    pub fn blocks(&self, context: &[String]) -> Value {
        let text = self.told.as_ref().unwrap_or(&self.shown);
        let context = context.iter().map(|c| format!("\n\n{}", reminder(c))).collect::<String>();
        let images = self.pictures.iter().map(|p| json!({ "type": "image", "mimeType": p.kind, "data": p.base64 }));
        std::iter::once(json!({ "type": "text", "text": format!("{text}{context}") })).chain(images).collect()
    }
}

/// Text for the model that is not the user's.
pub fn reminder(text: &str) -> String {
    format!("<system-reminder>\n{text}\n</system-reminder>")
}

/// The name and arguments of a typed `/name arguments`. A path, which has a second slash, is none.
pub fn command(typed: &str) -> Option<(&str, &str)> {
    let rest = typed.trim().strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let named = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'));
    named.then_some((name, args.trim()))
}

/// `typed` with the paths of pictures in `folders` replaced by `[Image #1]`, and those pictures. The
/// composer puts a backslash before every character of a path that a shell would read otherwise.
fn pictures(typed: &str, folders: &[PathBuf]) -> (String, Vec<Picture>) {
    let (mut shown, mut found) = (String::new(), vec![]);
    let mut rest = typed;
    while !rest.is_empty() {
        let mut escaped = false;
        let end = rest.find(|c: char| {
            let ends = c.is_whitespace() && !escaped;
            escaped = c == '\\' && !escaped;
            ends
        });
        let (word, after) = rest.split_at(end.unwrap_or(rest.len()));
        match picture(word, folders) {
            Some(picture) => {
                found.push(picture);
                shown.push_str(&format!("[Image #{}]", found.len()));
            }
            None => shown.push_str(word),
        }
        let space = after.find(|c: char| !c.is_whitespace()).unwrap_or(after.len());
        shown.push_str(&after[..space]);
        rest = &after[space..];
    }
    (shown, found)
}

/// The picture at the path `word`, when pinned's guard lets a session that reaches `folders` read
/// it. Read here, it goes past `agy`'s tools and the hooks that hold them, so no other file is read.
fn picture(word: &str, folders: &[PathBuf]) -> Option<Picture> {
    let kind = match word.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    let mut chars = word.chars();
    let mut path = String::new();
    while let Some(c) = chars.next() {
        path.push(if c == '\\' { chars.next()? } else { c });
    }
    let path = Path::new(&path);
    let real = dunce::canonicalize(path).ok().filter(|_| path.is_absolute())?;
    let reach = crate::repo_look::Roots { read: folders.to_vec(), write: vec![] };
    crate::repo_look::guard(&reach, &real, "Read", &json!({ "file_path": real })).ok()?;
    let fits = real.metadata().is_ok_and(|m| m.is_file() && m.len() <= PICTURE_BYTES);
    let bytes = fits.then(|| std::fs::read(&real).ok()).flatten()?;
    Some(Picture { kind, base64: base64::engine::general_purpose::STANDARD.encode(bytes) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_picture_s_path_becomes_the_picture() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my shot.PNG");
        std::fs::write(&file, b"hi").unwrap();
        let escaped = file.display().to_string().replace(' ', "\\ ");
        let folders = [dir.path().to_owned()];
        let (shown, found) = pictures(&format!("Look at\n{escaped} and /nowhere/b.png or a\\ b.png now "), &folders);
        assert_eq!(shown, "Look at\n[Image #1] and /nowhere/b.png or a\\ b.png now ");
        assert_eq!(found.iter().map(|p| (p.kind, p.base64.as_str())).collect::<Vec<_>>(), [("image/png", "aGk=")]);

        let commands = dir.path().join(".claude/commands");
        std::fs::create_dir_all(&commands).unwrap();
        std::fs::write(commands.join("fix.md"), "Fix $ARGUMENTS.").unwrap();
        let kit = Kit::read(&dir.path().join("home"), dir.path(), &Default::default(), &Default::default());
        let prompt = Prompt::read(format!("/fix what {escaped} shows"), &kit, &folders);
        let picture = json!({ "type": "image", "mimeType": "image/png", "data": "aGk=" });
        assert_eq!(prompt.blocks(&[]), json!([{ "type": "text", "text": "Fix what [Image #1] shows." }, picture]), "also one a command is about");
    }

    #[test]
    fn a_command_is_told_from_a_path() {
        assert_eq!(command("/fix the form"), Some(("fix", "the form")));
        assert_eq!(command("/pinned:bro"), Some(("pinned:bro", "")));
        assert_eq!(command("/Users/f/app is broken"), None);
        assert_eq!(command("fix / this"), None);
    }
}
