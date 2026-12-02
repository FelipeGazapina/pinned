//! Bunny.net Edge Storage connector. Sessions upload, download, list, and delete objects
//! through four tools; the hub keeps each Storage Zone's access key and streams binary data
//! without buffering large files in WebSocket frames.

pub mod access;
pub mod cli;
pub mod client;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const SUBCOMMAND: &str = "bunny";
pub const TOOLS: [&str; 4] = ["bunny_upload", "bunny_download", "bunny_list", "bunny_delete"];
pub const INLINE_UPLOAD_MAX: usize = 4 << 20;
pub const INLINE_DOWNLOAD_MAX: usize = 256 * 1024;
pub const MAX_OBJECT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const UNKNOWN_TAB: &str = "the hub does not know this session's tab yet";
pub const SIGNED_OUT: &str = "Bunny Storage needs pinned signed in, or a local Bunny connection.";
pub const HUB_DOWN: &str = "Bunny Storage goes through the hub, which can't be reached right now.";

/// A Bunny Edge Storage primary region, matching Bunny's regional storage hostnames.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(rename = "BunnyRegion")]
pub enum Region {
    De,
    Uk,
    Ny,
    La,
    Sg,
    Se,
    Br,
    Jh,
    Syd,
}

impl Region {
    pub fn host(self) -> &'static str {
        match self {
            Region::De => "storage.bunnycdn.com",
            Region::Uk => "uk.storage.bunnycdn.com",
            Region::Ny => "ny.storage.bunnycdn.com",
            Region::La => "la.storage.bunnycdn.com",
            Region::Sg => "sg.storage.bunnycdn.com",
            Region::Se => "se.storage.bunnycdn.com",
            Region::Br => "br.storage.bunnycdn.com",
            Region::Jh => "jh.storage.bunnycdn.com",
            Region::Syd => "syd.storage.bunnycdn.com",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Region::De => "de",
            Region::Uk => "uk",
            Region::Ny => "ny",
            Region::La => "la",
            Region::Sg => "sg",
            Region::Se => "se",
            Region::Br => "br",
            Region::Jh => "jh",
            Region::Syd => "syd",
        }
    }

    pub fn base_url(self) -> String {
        format!("https://{}", self.host())
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "de" => Some(Region::De),
            "uk" => Some(Region::Uk),
            "ny" => Some(Region::Ny),
            "la" => Some(Region::La),
            "sg" => Some(Region::Sg),
            "se" => Some(Region::Se),
            "br" => Some(Region::Br),
            "jh" => Some(Region::Jh),
            "syd" => Some(Region::Syd),
            _ => None,
        }
    }
}

/// One connected Bunny Storage Zone, as Settings shows it. Never holds the access key.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[schemars(rename = "BunnyZone")]
pub struct Zone {
    pub id: String,
    pub region: Region,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_url: Option<String>,
    pub key_hint: String,
}

impl Zone {
    /// Public CDN URL for a clean object path when a Pull Zone base URL is configured.
    pub fn public_url(&self, clean_path: &str) -> Option<String> {
        let base = self.pull_url.as_deref()?.trim_end_matches('/');
        let path = clean_path.trim_start_matches('/');
        if base.is_empty() || path.is_empty() || path.ends_with('/') {
            return None;
        }
        Some(format!("{base}/{}", encode_path_segments(path)))
    }
}

/// Validates a Bunny Storage Zone name: 2..=64 chars, ASCII lowercase alnum + `-`, cannot start/end with `-`.
pub fn validate_zone_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.len() < 2 || name.len() > 64 {
        return Err("Bunny Storage Zone name must be between 2 and 64 characters.".into());
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Err("Bunny Storage Zone name cannot start or end with `-`.".into());
    }
    if !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err("Bunny Storage Zone name may only contain lowercase letters, digits, and `-`.".into());
    }
    Ok(name.to_owned())
}

/// Validates an optional Pull Zone base URL: `https://`, no userinfo/query/fragment, no trailing slash.
pub fn validate_pull_url(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.chars().any(char::is_control) {
        return Err("Pull Zone URL cannot contain control characters.".into());
    }
    let parsed = reqwest::Url::parse(raw).map_err(|_| "Pull Zone URL must be a valid https:// URL.".to_owned())?;
    if parsed.scheme() != "https" {
        return Err("Pull Zone URL must use https://.".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Pull Zone URL cannot contain credentials.".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Pull Zone URL cannot contain a query string or fragment.".into());
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err("Pull Zone URL must include a host.".into());
    }
    Ok(Some(parsed.as_str().trim_end_matches('/').to_owned()))
}

/// Where the hub keeps the access key of `zone`.
pub fn key_name(zone: &str) -> String {
    format!("bunny-key-{zone}")
}

/// A Bunny Storage Zone access key (password). No Serialize and no Clone, and `Debug` shows its
/// hint only, so nothing prints or copies it by accident.
pub struct AccessKey {
    zone: String,
    secret: String,
}

impl std::fmt::Debug for AccessKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AccessKey({} {})", self.zone, self.hint())
    }
}

impl AccessKey {
    pub fn parse(zone: &str, secret: &str) -> Result<Self, String> {
        let zone = validate_zone_name(zone)?;
        let secret = secret.trim();
        if secret.is_empty() {
            return Err("Bunny Storage access key cannot be empty.".into());
        }
        if secret.chars().any(char::is_control) || !secret.is_ascii() {
            return Err("Bunny Storage access key contains invalid characters.".into());
        }
        Ok(Self { zone, secret: secret.to_owned() })
    }

    pub fn zone(&self) -> &str {
        &self.zone
    }

    pub fn hint(&self) -> String {
        crate::account_copy::secret_tail(&self.secret)
    }

    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }

    pub fn keep(&self, storage: &dyn crate::connectors::Storage) -> Result<(), String> {
        storage.write_key(&key_name(&self.zone), &self.secret)
    }

    pub fn kept(storage: &dyn crate::connectors::Storage, zone: &str) -> Result<Self, String> {
        let gone = || format!("pinned lost the access key of Bunny zone `{zone}`. Paste it again on the Bunny Storage card in Settings, Connectors.");
        let secret = storage.key(&key_name(zone)).ok_or_else(gone)?;
        Self::parse(zone, &secret).map_err(|_| gone())
    }

    pub fn scrub(&self, text: &str) -> String {
        text.replace(&self.secret, "[hidden]")
    }
}

/// What a workflow or session may do against a Bunny Storage Zone.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "BunnyAccessMode")]
pub enum AccessMode {
    #[default]
    ReadWrite,
    Full,
    ReadOnly,
    Off,
}

impl AccessMode {
    pub fn can_read(self) -> bool {
        matches!(self, AccessMode::ReadOnly | AccessMode::ReadWrite | AccessMode::Full)
    }

    pub fn can_write(self) -> bool {
        matches!(self, AccessMode::ReadWrite | AccessMode::Full)
    }

    pub fn can_delete(self) -> bool {
        matches!(self, AccessMode::Full)
    }

    pub fn rank(self) -> u8 {
        match self {
            AccessMode::Off => 0,
            AccessMode::ReadOnly => 1,
            AccessMode::ReadWrite => 2,
            AccessMode::Full => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AccessMode::ReadWrite => "read_write",
            AccessMode::Full => "full",
            AccessMode::ReadOnly => "read_only",
            AccessMode::Off => "off",
        }
    }
}

/// Validates and normalizes a remote Bunny Storage path.
/// Strips a single leading `/`, rejects `..`, `.`, `\`, NUL, `?`, `#`, control chars, and `//`.
/// When `allow_empty` is false (object paths), rejects empty paths and trailing `/`.
pub fn normalize_remote_path(raw: &str, allow_empty: bool) -> Result<String, String> {
    if raw.chars().any(|c| matches!(c, '\\' | '\0' | '?' | '#') || c.is_control()) {
        return Err("remote path contains forbidden characters".into());
    }
    if raw.contains("//") {
        return Err("remote path cannot contain empty segments (`//`)".into());
    }
    let stripped = raw.strip_prefix('/').unwrap_or(raw);
    if !allow_empty {
        if stripped.is_empty() {
            return Err("remote path cannot be empty".into());
        }
        if stripped.ends_with('/') {
            return Err("remote object path cannot end with `/`".into());
        }
        for segment in stripped.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(format!("remote path contains invalid segment `{segment}`"));
            }
        }
        return Ok(stripped.to_owned());
    }
    let had_trailing = stripped.ends_with('/');
    let trimmed = stripped.strip_suffix('/').unwrap_or(stripped);
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(format!("remote path contains invalid segment `{segment}`"));
        }
    }
    if had_trailing {
        Ok(format!("{trimmed}/"))
    } else {
        Ok(trimmed.to_owned())
    }
}

/// Normalizes a directory prefix to either `""` or a clean path ending with `/` (e.g. `"workflows/reels/"`).
pub fn normalize_prefix(raw: &str) -> Result<String, String> {
    let mut clean = normalize_remote_path(raw.trim(), true)?;
    if !clean.is_empty() && !clean.ends_with('/') {
        clean.push('/');
    }
    Ok(clean)
}

/// Resolves `path` within an optional workflow jail `prefix`.
/// Avoids double-prefixing when `path` already begins with `prefix`, and rejects any traversal.
pub fn join_prefix(prefix: Option<&str>, path: &str, allow_empty: bool) -> Result<String, String> {
    let jail = match prefix {
        Some(p) if !p.trim().is_empty() => Some(normalize_prefix(p)?),
        _ => None,
    };
    if allow_empty {
        let clean = normalize_prefix(path)?;
        return Ok(match jail {
            None => clean,
            Some(p) if clean.is_empty() => p,
            Some(p) if clean.starts_with(&p) => clean,
            Some(p) => format!("{p}{clean}"),
        });
    }
    let clean = normalize_remote_path(path, false)?;
    match jail {
        None => Ok(clean),
        Some(p) if clean.starts_with(&p) => {
            if clean.len() <= p.len() {
                return Err("remote path cannot be empty".into());
            }
            Ok(clean)
        }
        Some(p) => Ok(format!("{p}{clean}")),
    }
}

/// Percent-encodes each path segment cleanly while preserving `/` separators.
pub fn encode_path_segments(clean: &str) -> String {
    let mut out = String::with_capacity(clean.len());
    for byte in clean.bytes() {
        if byte == b'/' || byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Inverse of `encode_path_segments` for decoding ASCII header values back to UTF-8 paths.
pub fn percent_decode_path(encoded: &str) -> Result<String, String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("truncated percent escape in Bunny path".into());
            }
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            let (Some(hi), Some(lo)) = (hi, lo) else {
                return Err("invalid percent escape in Bunny path".into());
            };
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "Bunny path header was not valid UTF-8".into())
}

pub fn guess_content_type(path: &str) -> &'static str {
    let filename = path.rsplit('/').next().unwrap_or(path);
    let ext = filename.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("avi") => "video/x-msvideo",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("avif") => "image/avif",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        Some("md") => "text/markdown; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "application/javascript",
        Some("zip") => "application/zip",
        Some("tar") => "application/x-tar",
        Some("gz") => "application/gzip",
        _ => "application/octet-stream",
    }
}

/// Control-plane requests sent over the hub WebSocket (`HubCall::Bunny`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
#[schemars(rename = "BunnyAsk")]
pub enum Ask {
    Offer,
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    Delete {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
        remote_path: String,
    },
}

/// What the hub tells `pinned mcp` a session may reach on Bunny Storage.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[schemars(rename = "BunnyOffer")]
pub struct Offer {
    pub zones: Vec<OfferedZone>,
    pub default_zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    pub mode: AccessMode,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[schemars(rename = "BunnyOfferedZone")]
pub struct OfferedZone {
    pub id: String,
    pub region: Region,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_url: Option<String>,
}

/// Local harness socket payload for `Message::Bunny`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
#[schemars(rename = "BunnyToolCall")]
pub enum ToolCall {
    Offer,
    Upload {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        remote_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_type: Option<String>,
        #[serde(default)]
        delete_local: bool,
    },
    Download {
        remote_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_path: Option<String>,
        #[serde(default)]
        inline: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    Delete {
        remote_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
    },
}

pub fn parse_tool(name: &str, arguments: &Value) -> Result<ToolCall, String> {
    if !TOOLS.contains(&name) {
        return Err(format!("no Bunny Storage tool {name}"));
    }
    let mut body = match arguments {
        Value::Object(fields) => fields.clone(),
        Value::Null => Map::new(),
        _ => return Err(format!("{name} takes an object of arguments")),
    };
    body.insert("op".into(), name.trim_start_matches("bunny_").into());
    serde_json::from_value(Value::Object(body)).map_err(|e| format!("{name}: {e}"))
}

/// Tool definitions permitted by `offer.mode`.
pub fn tool_definitions(offer: &Offer) -> Vec<Value> {
    if offer.mode == AccessMode::Off || offer.zones.is_empty() {
        return Vec::new();
    }
    let zones_desc = offer
        .zones
        .iter()
        .map(|z| match &z.pull_url {
            Some(url) => format!("{} ({}, CDN: {url})", z.id, z.region.code()),
            None => format!("{} ({})", z.id, z.region.code()),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut scope = format!(" Connected zones: {zones_desc}. Default zone: {}.", offer.default_zone);
    if let Some(prefix) = &offer.prefix {
        scope.push_str(&format!(" Restricted to prefix `{prefix}`."));
    }
    let mut tools = Vec::new();
    if offer.mode.can_write() {
        tools.push(json!({
            "name": "bunny_upload",
            "description": format!("Uploads a local file (streamed from disk, up to 2 GiB; hosted hub proxies such as Railway enforce about a 5-minute upload timeout) or inline text (up to 4 MiB) to Bunny Edge Storage. Overwrites any existing object at remote_path. Pass either local_path or content, never both. Returns zone, path, size, content_type, sha256, and public_url if a Pull Zone is set.{scope}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "local_path": { "type": "string", "description": "Local file path to stream, absolute or relative to the session working directory. Outside full-access mode it must be inside that directory." },
                    "content": { "type": "string", "description": "Inline UTF-8 text to upload (up to 4 MiB). Mutually exclusive with local_path." },
                    "remote_path": { "type": "string", "description": "Destination object path inside the zone, e.g. reels/ep01.mp4. Overwrites any existing object at this path." },
                    "zone": { "type": "string", "description": "Storage Zone name. Omit to use the default zone." },
                    "content_type": { "type": "string", "description": "Optional MIME type override; inferred from remote_path when omitted." },
                    "delete_local": { "type": "boolean", "description": "When true with local_path, deletes the local file only after the upload succeeds and only if the file did not change during upload." },
                },
                "required": ["remote_path"],
            },
        }));
    }
    if offer.mode.can_read() {
        tools.push(json!({
            "name": "bunny_download",
            "description": format!("Downloads an object from Bunny Edge Storage to a local file (streamed atomically; overwrites any existing file at local_path) or inline UTF-8 text (up to 256 KiB). Pass either local_path or inline: true, never both.{scope}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "remote_path": { "type": "string", "description": "Object path inside the zone." },
                    "local_path": { "type": "string", "description": "Local destination path, absolute or relative to the session working directory. Outside full-access mode it must be inside that directory and not hidden. Overwrites any existing file at this path." },
                    "inline": { "type": "boolean", "description": "Return UTF-8 text directly in the tool answer (up to 256 KiB). Mutually exclusive with local_path." },
                    "zone": { "type": "string", "description": "Storage Zone name. Omit to use the default zone." },
                },
                "required": ["remote_path"],
            },
        }));
        tools.push(json!({
            "name": "bunny_list",
            "description": format!("Lists files and directories in a Bunny Edge Storage zone under an optional prefix. limit defaults to 100 and is capped at 500. Read only.{scope}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prefix": { "type": "string", "description": "Directory prefix to list, e.g. reels/." },
                    "zone": { "type": "string", "description": "Storage Zone name. Omit to use the default zone." },
                    "limit": { "type": "integer", "description": "Maximum entries to return (default 100, max 500)." },
                },
            },
        }));
    }
    if offer.mode.can_delete() {
        tools.push(json!({
            "name": "bunny_delete",
            "description": format!("Permanently deletes one object from Bunny Edge Storage. Refuses directory paths.{scope}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "remote_path": { "type": "string", "description": "Object path to delete." },
                    "zone": { "type": "string", "description": "Storage Zone name. Omit to use the default zone." },
                },
                "required": ["remote_path"],
            },
        }));
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_map_to_bunny_hostnames_and_parse_case_insensitively() {
        let cases = [
            (Region::De, "de", "storage.bunnycdn.com"),
            (Region::Uk, "uk", "uk.storage.bunnycdn.com"),
            (Region::Ny, "ny", "ny.storage.bunnycdn.com"),
            (Region::La, "la", "la.storage.bunnycdn.com"),
            (Region::Sg, "sg", "sg.storage.bunnycdn.com"),
            (Region::Se, "se", "se.storage.bunnycdn.com"),
            (Region::Br, "br", "br.storage.bunnycdn.com"),
            (Region::Jh, "jh", "jh.storage.bunnycdn.com"),
            (Region::Syd, "syd", "syd.storage.bunnycdn.com"),
        ];
        for (region, code, host) in cases {
            assert_eq!(region.code(), code);
            assert_eq!(region.host(), host);
            assert_eq!(Region::parse(code), Some(region));
            assert_eq!(Region::parse(&format!("  {} ", code.to_uppercase())), Some(region));
        }
        assert_eq!(Region::parse("us-east"), None);
    }

    #[test]
    fn zone_name_and_pull_url_validation() {
        assert_eq!(validate_zone_name("  media-zone-01 "), Ok("media-zone-01".into()));
        assert_eq!(validate_zone_name("ab"), Ok("ab".into()));
        for bad in ["", "a", "-abc", "abc-", "Media", "my_zone", "my zone", &"a".repeat(65)] {
            assert!(validate_zone_name(bad).is_err(), "{bad:?}");
        }

        assert_eq!(validate_pull_url(None), Ok(None));
        assert_eq!(validate_pull_url(Some("   ")), Ok(None));
        assert_eq!(validate_pull_url(Some("https://cdn.example.com/")), Ok(Some("https://cdn.example.com".into())));
        assert_eq!(validate_pull_url(Some("https://cdn.example.com/assets/")), Ok(Some("https://cdn.example.com/assets".into())));
        for bad in [
            "http://cdn.example.com",
            "https://user:pass@cdn.example.com",
            "https://cdn.example.com?a=1",
            "https://cdn.example.com#frag",
            "https://cdn.example.com/a\nb",
            "not-a-url",
        ] {
            assert!(validate_pull_url(Some(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn zone_public_url_joins_and_encodes_segments() {
        let zone = Zone {
            id: "media-zone".into(),
            region: Region::Ny,
            pull_url: Some("https://cdn.example.com".into()),
            key_hint: "…1234".into(),
        };
        assert_eq!(zone.public_url("reels/ep 01.mp4"), Some("https://cdn.example.com/reels/ep%2001.mp4".into()));
        assert_eq!(zone.public_url("reels/"), None);
        assert_eq!(zone.public_url(""), None);
        let no_pull = Zone { pull_url: None, ..zone };
        assert_eq!(no_pull.public_url("reels/ep01.mp4"), None);
    }

    #[test]
    fn access_key_redacts_debug_and_scrubs_errors() {
        let secret = "7a3b4c5d-1111-2222-3333-444455556666";
        let key = AccessKey::parse("media-zone", &format!("  {secret}\n")).unwrap();
        assert_eq!(key.zone(), "media-zone");
        assert_eq!(key.hint(), "…6666");
        let debug = format!("{key:?}");
        assert_eq!(debug, "AccessKey(media-zone …6666)");
        assert!(!debug.contains(secret));
        assert_eq!(key.scrub(&format!("header AccessKey={secret} failed")), "header AccessKey=[hidden] failed");
        assert!(AccessKey::parse("media-zone", "   ").is_err());
        assert!(AccessKey::parse("media-zone", "abc\ndef").is_err());
        assert!(AccessKey::parse("BAD", secret).is_err());
    }

    #[test]
    fn remote_paths_reject_traversal_and_jail_prefixes() {
        assert_eq!(normalize_remote_path("/reels/ep01.mp4", false), Ok("reels/ep01.mp4".into()));
        assert_eq!(normalize_remote_path("reels/ep01.mp4", false), Ok("reels/ep01.mp4".into()));
        assert_eq!(normalize_remote_path("", true), Ok(String::new()));
        assert_eq!(normalize_remote_path("/", true), Ok(String::new()));
        assert_eq!(normalize_remote_path("/reels/", true), Ok("reels/".into()));
        for bad in ["", "/", "reels/", "../secret", "a/../b", "./a", "a/./b", "a//b", "a\\b", "a?x=1", "a#b", "a\0b", "a\nb"] {
            assert!(normalize_remote_path(bad, false).is_err(), "{bad:?}");
        }
        assert_eq!(normalize_prefix(""), Ok(String::new()));
        assert_eq!(normalize_prefix("workflows/reels"), Ok("workflows/reels/".into()));
        assert_eq!(normalize_prefix("/workflows/reels/"), Ok("workflows/reels/".into()));

        assert_eq!(join_prefix(Some("workflows/reels"), "ep01.mp4", false), Ok("workflows/reels/ep01.mp4".into()));
        assert_eq!(join_prefix(Some("workflows/reels/"), "workflows/reels/ep01.mp4", false), Ok("workflows/reels/ep01.mp4".into()));
        assert_eq!(join_prefix(Some("workflows/reels/"), "", true), Ok("workflows/reels/".into()));
        assert_eq!(join_prefix(Some("workflows/reels/"), "sub", true), Ok("workflows/reels/sub/".into()));
        assert_eq!(join_prefix(Some("workflows/reels/"), "workflows/reels/sub/", true), Ok("workflows/reels/sub/".into()));
        assert!(join_prefix(Some("workflows/reels/"), "../escape.mp4", false).is_err());
    }

    #[test]
    fn guess_content_type_handles_media_and_fallback() {
        assert_eq!(guess_content_type("reels/ep01.MP4"), "video/mp4");
        assert_eq!(guess_content_type("img/thumb.webp"), "image/webp");
        assert_eq!(guess_content_type("audio/voice.mp3"), "audio/mpeg");
        assert_eq!(guess_content_type("notes/summary.json"), "application/json");
        assert_eq!(guess_content_type("bin/data.unknown"), "application/octet-stream");
        assert_eq!(guess_content_type("noext"), "application/octet-stream");
    }

    #[test]
    fn tool_definitions_follow_access_mode() {
        let offer = |mode: AccessMode, prefix: Option<&str>| Offer {
            zones: vec![OfferedZone {
                id: "media-zone".into(),
                region: Region::Ny,
                pull_url: Some("https://cdn.example.com".into()),
            }],
            default_zone: "media-zone".into(),
            prefix: prefix.map(str::to_owned),
            mode,
        };
        let names = |tools: Vec<Value>| tools.into_iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();

        assert_eq!(names(tool_definitions(&offer(AccessMode::Off, None))), Vec::<String>::new());
        assert_eq!(names(tool_definitions(&offer(AccessMode::ReadOnly, None))), vec!["bunny_download", "bunny_list"]);
        assert_eq!(names(tool_definitions(&offer(AccessMode::ReadWrite, Some("workflows/c1/")))), vec!["bunny_upload", "bunny_download", "bunny_list"]);
        assert_eq!(names(tool_definitions(&offer(AccessMode::Full, None))), vec!["bunny_upload", "bunny_download", "bunny_list", "bunny_delete"]);

        let defs = tool_definitions(&offer(AccessMode::ReadWrite, Some("workflows/c1/")));
        let desc = defs[0]["description"].as_str().unwrap();
        assert!(desc.contains("media-zone (ny, CDN: https://cdn.example.com)"), "{desc}");
        assert!(desc.contains("Restricted to prefix `workflows/c1/`"), "{desc}");
    }

    #[test]
    fn parse_tool_decodes_each_tool_and_rejects_offer() {
        assert_eq!(
            parse_tool("bunny_upload", &json!({ "remote_path": "a.txt", "content": "hi" })),
            Ok(ToolCall::Upload {
                local_path: None,
                content: Some("hi".into()),
                remote_path: "a.txt".into(),
                zone: None,
                content_type: None,
                delete_local: false,
            })
        );
        assert_eq!(
            parse_tool("bunny_download", &json!({ "remote_path": "a.txt", "inline": true })),
            Ok(ToolCall::Download { remote_path: "a.txt".into(), local_path: None, inline: true, zone: None })
        );
        assert_eq!(
            parse_tool("bunny_list", &Value::Null),
            Ok(ToolCall::List { prefix: None, zone: None, limit: None })
        );
        assert_eq!(
            parse_tool("bunny_delete", &json!({ "remote_path": "a.txt", "zone": "media-zone" })),
            Ok(ToolCall::Delete { remote_path: "a.txt".into(), zone: Some("media-zone".into()) })
        );
        assert!(parse_tool("bunny_offer", &json!({})).is_err());
    }
}
