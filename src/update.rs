//! Looks on GitHub for a newer Crust and puts it in the place of this one. It looks at every start and once a day, and replaces it only when the user clicks.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const LATEST: &str = "https://api.github.com/repos/kleo6647/Crust/releases/latest";
const DOWNLOADS: &str = "https://github.com/kleo6647/Crust/releases/download";
/// The app itself in a release, next to the zip for people who do not have it yet.
const FILE: &str = "Crust.exe";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A version on GitHub that is newer than this one.
#[derive(Clone, PartialEq, Debug)]
pub struct Release {
    pub version: String,
    /// What is new, one line each.
    pub changes: Vec<String>,
    sha256: String,
}

/// Windows' own curl does the downloading, so no network code is loaded while playing.
fn download(address: &str) -> Result<Vec<u8>, String> {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| "C:\\Windows".into(), PathBuf::from);
    let result = Command::new(windows.join("System32\\curl.exe"))
        .args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--user-agent", "Crust"])
        .args(["--connect-timeout", "10", "--max-time", "120", "--max-filesize", "50000000", address])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|e| e.to_string())?;
    if result.status.success() { Ok(result.stdout) } else { Err(String::from_utf8_lossy(&result.stderr).trim().into()) }
}

/// Advances past one JSON value starting at byte index 0 of `s`, returning the value slice and remainder.
fn take_value(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    let first = *s.as_bytes().first()?;
    let end = match first {
        b'"' => {
            let mut i = 1;
            let bytes = s.as_bytes();
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b'"' => return Some((&s[..=i], &s[i + 1..])),
                    _ => i += 1,
                }
            }
            return None;
        }
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut in_string = false;
            let mut i = 0;
            let bytes = s.as_bytes();
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' if in_string => i += 2,
                    b'"' => {
                        in_string = !in_string;
                        i += 1;
                    }
                    b'{' | b'[' if !in_string => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' | b']' if !in_string => {
                        depth -= 1;
                        i += 1;
                        if depth == 0 {
                            return Some((&s[..i], &s[i..]));
                        }
                    }
                    _ => i += 1,
                }
            }
            return None;
        }
        _ => s.find([',', '}', ']', ' ', '\t', '\r', '\n']).unwrap_or(s.len()),
    };
    (end > 0).then_some((&s[..end], &s[end..]))
}

/// Decodes a JSON string literal (`"..."`), with its quotes and line ends as they were written.
fn decode_string(raw: &str) -> Option<String> {
    let inner = raw.trim().strip_prefix('"')?.strip_suffix('"')?;
    let mut rest = inner.chars();
    let mut text = String::new();
    while let Some(c) = rest.next() {
        if c == '\\' {
            match rest.next()? {
                'n' => text.push('\n'),
                'r' | 't' | 'b' | 'f' => text.push(' '),
                'u' => {
                    let code: String = rest.by_ref().take(4).collect();
                    // Emoji take two of these, and are left out.
                    text.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                }
                other => text.push(other),
            }
        } else {
            text.push(c);
        }
    }
    Some(text)
}

/// The raw JSON value for a direct key of a JSON object `{...}`. Ignores keys in nested objects or strings.
fn object_field<'a>(json: &'a str, wanted: &str) -> Option<&'a str> {
    let mut rest = json.trim().strip_prefix('{')?.strip_suffix('}')?.trim_start();
    while !rest.is_empty() {
        let (key_raw, after_key) = take_value(rest)?;
        let after_colon = after_key.trim_start().strip_prefix(':')?;
        let (value, after_value) = take_value(after_colon)?;
        if decode_string(key_raw).as_deref() == Some(wanted) {
            return Some(value);
        }
        rest = after_value.trim_start();
        if let Some(next) = rest.strip_prefix(',') {
            rest = next.trim_start();
        } else {
            break;
        }
    }
    None
}

/// The decoded string value of a direct key in a JSON object.
fn long_field(json: &str, name: &str) -> Option<String> {
    decode_string(object_field(json, name)?)
}

/// Direct elements of a JSON array `[...]`.
fn array_items(json: &str) -> Vec<&str> {
    let Some(mut rest) = json.trim().strip_prefix('[').and_then(|s| s.strip_suffix(']')).map(str::trim_start) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    while !rest.is_empty() {
        let Some((value, after)) = take_value(rest) else { break };
        items.push(value);
        rest = after.trim_start();
        if let Some(next) = rest.strip_prefix(',') {
            rest = next.trim_start();
        } else {
            break;
        }
    }
    items
}

/// The list in the text of a release, without the signs for bold and code. Short, so it fits on a small screen.
fn changes(text: &str) -> Vec<String> {
    let items = text.lines().filter_map(|l| l.trim().strip_prefix("- ").or(l.trim().strip_prefix("* ")));
    items.take(6).map(|i| i.replace("**", "").replace(['`', '*'], "").trim().chars().filter(|c| !c.is_control()).take(160).collect()).collect()
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.split('.').map(|n| n.parse().ok()).collect();
    parts?.try_into().ok()
}

/// Reads GitHub's answer. None when `current` is the newest.
fn read(json: &str, current: &str) -> Result<Option<Release>, String> {
    let tag = long_field(json, "tag_name").ok_or("GitHub named no version")?;
    let version = tag.strip_prefix('v').ok_or("GitHub named no version")?;
    if numbers(version).ok_or("GitHub named a strange version")? <= numbers(current).unwrap_or_default() {
        return Ok(None);
    }
    let assets = object_field(json, "assets").map(array_items).unwrap_or_default();
    let asset = assets.into_iter().find(|a| long_field(a, "name").as_deref() == Some(FILE));
    let digest = asset.and_then(|a| long_field(a, "digest"));
    let sha256 = digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| format!("{version} has no {FILE}"))?
        .to_lowercase();
    let changes = changes(&long_field(json, "body").unwrap_or_default());
    Ok(Some(Release { version: version.into(), changes, sha256 }))
}

/// Changed every time Crust has looked for a new version by itself.
fn last_look() -> PathBuf {
    crate::app_folder().join("update.txt")
}

fn is_old(file: &Path) -> bool {
    let age = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    age.is_none_or(|a| a.as_secs() >= 24 * 60 * 60)
}

/// Whether the last look was a day ago.
pub fn is_due() -> bool {
    is_old(&last_look())
}

pub fn looked() {
    let _ = std::fs::write(last_look(), "Crust last looked for a new version when this file was changed.\r\n");
}

pub fn look() -> Result<Option<Release>, String> {
    read(&String::from_utf8_lossy(&download(LATEST)?), VERSION)
}

fn sha256(data: &[u8]) -> Result<String, String> {
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) }
        .ok()
        .map_err(|e| format!("SHA-256 failed: {}", e.message()))?;
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// Where the new app waits until it takes the place of this one, and where this one goes then.
fn new_and_old(app: &Path) -> (PathBuf, PathBuf) {
    (app.with_extension("new.exe"), app.with_extension("old.exe"))
}

/// Downloads the new app next to this one, and keeps it only if it is exactly the file on GitHub.
pub fn fetch(release: &Release) -> Result<(), String> {
    let data = download(&format!("{DOWNLOADS}/v{}/{FILE}", release.version))?;
    if sha256(&data)? != release.sha256 {
        return Err("The download is damaged".into());
    }
    let app = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::write(new_and_old(&app).0, data).map_err(|e| e.to_string())
}

/// Windows lets a running app be renamed, but not overwritten.
fn swap(app: &Path) -> std::io::Result<()> {
    let (new, old) = new_and_old(app);
    std::fs::rename(app, &old)?;
    std::fs::rename(&new, app).inspect_err(|_| {
        let _ = std::fs::rename(&old, app);
    })
}

/// Puts the fetched app in the place of this one. It is used from the next start on.
pub fn install() -> Result<(), String> {
    std::env::current_exe().and_then(|app| swap(&app)).map_err(|e| e.to_string())
}

/// Goes back to this app, for when the new one does not start.
pub fn undo() {
    if let Ok(app) = std::env::current_exe() {
        let _ = std::fs::rename(new_and_old(&app).1, &app);
    }
}

/// Deletes the version before this one, which may take a moment to end.
pub fn clean_up() {
    let Ok(app) = std::env::current_exe() else { return };
    let (_, old) = new_and_old(&app);
    for _ in 0..60 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// If this fails, run icon/make.ps1.
    #[test]
    fn the_file_details_have_this_version() {
        let version: Vec<u8> = format!("ProductVersion\0{VERSION}\0").encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(include_bytes!("../icon/app.res").windows(version.len()).any(|w| w == version));
    }

    #[test]
    fn only_a_newer_release_with_the_app_counts() {
        let json = |tag: &str| {
            format!(
                r#"{{"tag_name": "{tag}","name":"Crust","assets":[{{"name":"Crust-1.zip","digest":"sha256:aa"}},
                {{"name": "Crust.exe","uploader":{{"login":"x"}},"digest":"sha256:BB"}}],"body":"\"tag_name\":\"v9.9.9\""}}"#
            )
        };
        let found = Ok(Some(Release { version: "1.10.0".into(), changes: Vec::new(), sha256: "bb".into() }));
        assert_eq!(read(&json("v1.10.0"), "1.9.3"), found);
        assert_eq!(read(&json("v1.10.0"), "1.10.0"), Ok(None));
        assert_eq!(read(&json("v1.10.0"), "2.0.0"), Ok(None));
        for tag in ["1.10.0", "v1.10", "v1/../x", ""] {
            assert!(read(&json(tag), "1.0.0").is_err(), "{tag}");
        }
        assert!(read(&json("v2.0.0").replace("Crust.exe", "other"), "1.0.0").is_err());
        assert!(read("Not found", "1.0.0").is_err());
    }

    #[test]
    fn reads_what_changed() {
        let json = r#"{"tag_name":"v2.0.0","assets":[],"body":"**New**\r\n\r\n- **Update \"button\"**: go to *App*, `x`\r\n* Caf\u00e9 \ud83d\ude00\r\n\r\nNew here? - no"}"#;
        assert_eq!(changes(&long_field(json, "body").unwrap()), ["Update \"button\": go to App, x", "Café"]);
        assert_eq!(long_field(r#"{"body":null}"#, "body"), None);
        assert_eq!(long_field(r#"{"body":"cut of"#, "body"), None);
        let long = format!("- {}\n", "é".repeat(500)).repeat(20);
        assert!(changes(&long).len() == 6 && changes(&long)[0].chars().count() == 160);
    }

    #[test]
    fn looks_once_a_day() {
        let file = std::env::temp_dir().join(format!("crust look {}.txt", std::process::id()));
        assert!(is_old(&file), "never looked");
        std::fs::write(&file, "").unwrap();
        assert!(!is_old(&file));
        let day_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 60 * 60 + 1);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(day_ago).unwrap();
        assert!(is_old(&file));
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn sha256_is_right() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn handles_reordered_fields_and_isolated_assets() {
        // body before tag_name, digest before name inside asset, and bogus keys inside body text.
        let json = r#"{
            "body": "\"tag_name\":\"v9.9.9\" \"name\":\"Crust.exe\" \"digest\":\"sha256:00\"\n- Fix",
            "assets": [
                {"digest": "sha256:CAFE", "name": "Crust.exe", "uploader": {"name": "other", "digest": "sha256:dead"}},
                {"name": "Crust.zip", "digest": "sha256:1234"}
            ],
            "tag_name": "v2.1.0"
        }"#;
        let found = read(json, "1.0.4").unwrap().unwrap();
        assert_eq!(found.version, "2.1.0");
        assert_eq!(found.sha256, "cafe");
        assert_eq!(found.changes, ["Fix"]);

        // Missing digest on Crust.exe must not steal the digest from the next asset.
        let missing_digest = r#"{
            "tag_name": "v2.1.0",
            "assets": [
                {"name": "Crust.exe"},
                {"name": "Crust.zip", "digest": "sha256:1234"}
            ]
        }"#;
        assert!(read(missing_digest, "1.0.4").is_err());
    }

    #[test]
    fn the_old_app_stays_when_the_new_one_is_missing() {
        let folder = std::env::temp_dir().join(format!("crust update {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let app = folder.join("Crust.exe");
        std::fs::write(&app, "1").unwrap();
        assert!(swap(&app).is_err());
        assert_eq!(std::fs::read(&app).unwrap(), b"1");
        std::fs::write(folder.join("Crust.new.exe"), "2").unwrap();
        swap(&app).unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), b"2");
        assert_eq!(std::fs::read(folder.join("Crust.old.exe")).unwrap(), b"1");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
