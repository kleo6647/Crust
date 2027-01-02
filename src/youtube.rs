//! Puts a clip on the user's own YouTube channel, as an unlisted video. It runs as a process of its own
//! (`Crust.exe youtube`), so nothing of it stays in the memory of the recorder. Without the file of a Google project next
//! to the app there is no button for it, and nothing here goes online.

use crate::toast::Look;
use crate::update::{self, field};
use crate::{sound, toast};
use std::collections::HashMap;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HLOCAL, LPARAM, LocalFree, WPARAM};
use windows::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CreateMutexW, GetCurrentProcess, INFINITE, SetPriorityClass, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows::core::w;

/// Only lets Crust add videos, not see or delete any.
const SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";
/// The sign-in, which only this user of this PC can read.
const LOGIN: &str = "youtube-login.dat";
/// Which video every clip became.
const LIST: &str = "youtube.txt";
/// How often in a row it goes on after an error. The pauses in between add up to four minutes.
const TRIES: u32 = 8;
const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// What the settings window is told besides how many percent are done.
pub const WAITS: u32 = 101;
pub const SIGN_IN: u32 = 102;
pub const ENDED: u32 = 103;

// What can go wrong that the user can do something about.
const WRONG_PROJECT: &str = "wrong project";
const DENIED: &str = "access_denied";
const NO_ANSWER: &str = "no answer";

/// Where Google is and how it is talked to. The tests have their own.
struct Google {
    sign_in: String,
    token: String,
    upload: String,
    /// For curl: what an address may start with.
    allowed: &'static str,
    /// How much is sent at once. It has to be a multiple of 256 KB. curl can't go on in the middle of a file by itself.
    part: u64,
    /// Before going on after an error. It doubles every time.
    pause: Duration,
}

impl Google {
    fn real() -> Self {
        Self {
            sign_in: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            upload: "https://www.googleapis.com/upload/youtube/v3/videos?uploadType=resumable&part=snippet%2Cstatus&notifySubscribers=false".into(),
            allowed: "=https",
            part: 8 << 20,
            pause: Duration::from_secs(1),
        }
    }
}

struct Answer {
    code: u32,
    head: String,
    body: String,
}

impl Answer {
    fn read(text: &str) -> Option<Self> {
        let (mut body, code) = text.rsplit_once('\n')?;
        let mut head = "";
        // A proxy answers before Google does.
        while body.starts_with("HTTP/") {
            (head, body) = body.split_once("\r\n\r\n")?;
        }
        Some(Self { code: code.parse().ok()?, head: head.into(), body: body.into() })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().filter_map(|l| l.split_once(':')).find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.trim())
    }

    /// Google's own word for what went wrong.
    fn problem(&self) -> String {
        field(&self.body, "reason").or(field(&self.body, "error")).map_or_else(|| format!("error {}", self.code), Into::into)
    }
}

/// The name that curl knows the key by.
const KEY: &str = "CRUST_KEY";

/// The key allows an upload. What is secret is never an argument, because those end up in logs.
fn ask(google: &Google, key: Option<&str>, arguments: &[&str], input: &[u8]) -> Result<Answer, String> {
    let mut curl = update::curl();
    if let Some(key) = key {
        // Needs curl 8.3, which Windows got in 2023.
        curl.env(KEY, key).args(["--variable", &format!("%{KEY}"), "--expand-header", &format!("Authorization: Bearer {{{{{KEY}}}}}")]);
    }
    let mut curl = curl
        .args(["--proto", google.allowed, "--connect-timeout", "15", "--speed-limit", "1", "--speed-time", "60"])
        .args(["--dump-header", "-", "--write-out", "\n%{http_code}"])
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    // When it stops early, it tells why itself.
    let _ = curl.stdin.take().unwrap().write_all(input);
    let done = curl.wait_with_output().map_err(|e| e.to_string())?;
    if !done.status.success() {
        return Err(String::from_utf8_lossy(&done.stderr).trim().into());
    }
    Answer::read(&String::from_utf8_lossy(&done.stdout)).ok_or("Google gave a strange answer".into())
}

/// For a part of an address or a form.
fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The kind of base64 that needs no encoding in an address.
fn base64(data: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::new();
    for three in data.chunks(3) {
        let bits = three.iter().fold(0, |bits, b| bits << 8 | *b as usize) << (8 * (3 - three.len()));
        text.extend((0..=three.len()).map(|n| char::from(SIGNS[bits >> (18 - 6 * n) & 63])));
    }
    text
}

/// A text for JSON. Only ASCII, so curl can't get it wrong.
fn json(text: &str) -> String {
    let signs = text.encode_utf16().map(|c| match c as u8 as char {
        sign @ (' '..='~') if c < 128 && sign != '"' && sign != '\\' => sign.to_string(),
        _ => format!("\\u{c:04x}"),
    });
    format!("\"{}\"", signs.collect::<String>())
}

/// YouTube takes up to 100 letters, and no angle brackets.
fn title_of(name: &str) -> String {
    let title: String = name.chars().filter(|c| !"<>".contains(*c) && !c.is_control()).take(100).collect();
    let title = title.trim();
    if title.is_empty() { "Clip".into() } else { title.into() }
}

/// Something nobody can guess.
fn secret() -> Result<String, String> {
    let mut bytes = [0; 32];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(|e| e.message())?;
    Ok(base64(&bytes))
}

/// The file Google's console gives for a project, under the name it has there.
fn project_file(folder: &Path) -> Option<PathBuf> {
    std::fs::read_dir(folder).ok()?.flatten().map(|e| e.path()).find(|p| {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("client_secret") && name.ends_with(".json")
    })
}

pub fn is_set_up() -> bool {
    project_file(&crate::app_folder()).is_some()
}

/// The id and the secret of the user's Google project, ready for a form.
fn project(folder: &Path) -> Result<(String, String), String> {
    let text = project_file(folder).and_then(|f| std::fs::read_to_string(f).ok()).ok_or(WRONG_PROJECT)?;
    // One for a website does not let an app on a PC sign in.
    let text = text.split_once("\"installed\"").ok_or(WRONG_PROJECT)?.1;
    let part = |name| field(text, name).map(encode).ok_or(WRONG_PROJECT);
    Ok((part("client_id")?, part("client_secret")?))
}

/// Lets Windows encrypt something for this user, or decrypt it again.
fn guard(data: &[u8], encrypt: bool) -> windows::core::Result<Vec<u8>> {
    let from = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut to = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt {
            CryptProtectData(&from, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to)?;
        } else {
            CryptUnprotectData(&from, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to)?;
        }
        let data = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(to.pbData.cast())));
        Ok(data)
    }
}

/// Gets what allows an upload for an hour, and what gets a new one of these later.
fn token(google: &Google, form: &str) -> Result<(String, Option<String>), String> {
    let answer = ask(google, None, &["--data-binary", "@-", &google.token], form.as_bytes())?;
    let found = |name| field(&answer.body, name).map(String::from);
    found("access_token").filter(|_| answer.code == 200).map(|t| (t, found("refresh_token"))).ok_or_else(|| answer.problem())
}

/// What the browser asks for, after the question mark.
fn request(stream: &mut TcpStream) -> Option<String> {
    // It takes over the setting of the listener.
    stream.set_nonblocking(false).ok()?;
    // Browsers also open connections they don't use.
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let (mut text, mut piece) = (Vec::new(), [0; 1024]);
    // All of it, or the browser may not show the answer.
    while !text.ends_with(b"\r\n\r\n") && text.len() < 16 << 10 {
        match stream.read(&mut piece).ok()? {
            0 => return None,
            n => text.extend(&piece[..n]),
        }
    }
    let text = String::from_utf8_lossy(&text);
    Some(text.lines().next()?.strip_prefix("GET ")?.split(' ').next()?.split_once('?')?.1.into())
}

/// Waits until Google sends the browser back with a code.
fn wait_for_code(listener: &TcpListener, state: &str, patience: Duration) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let started = Instant::now();
    while started.elapsed() < patience {
        let Ok((mut stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let asked = request(&mut stream).unwrap_or_default();
        let value = |name: &str| asked.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == name).map(|p| p.1);
        // Anything else on this PC could ask too.
        let ours = value("state") == Some(state);
        let (status, page) = if ours { ("200 OK", "Go back to Crust. You can close this page.") } else { ("404 Not Found", "") };
        let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
        if ours {
            return value("code").map(Into::into).ok_or(DENIED.into());
        }
    }
    Err(NO_ANSWER.into())
}

/// Lets the user sign in with the browser that `open` shows an address in.
fn sign_in(google: &Google, (id, key): &(String, String), open: impl FnOnce(&str)) -> Result<(String, String), String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let back = encode(&format!("http://127.0.0.1:{}", listener.local_addr().map_err(|e| e.to_string())?.port()));
    let (state, proof) = (secret()?, secret()?);
    let asks = format!("client_id={id}&redirect_uri={back}&response_type=code&scope={}&access_type=offline&prompt=consent", encode(SCOPE));
    open(&format!("{}?{asks}&state={state}&code_challenge={}&code_challenge_method=S256", google.sign_in, base64(&update::hash(proof.as_bytes()))));
    let code = wait_for_code(&listener, &state, PATIENCE)?;
    let (access, login) = token(google, &format!("grant_type=authorization_code&code={code}&client_id={id}&client_secret={key}&redirect_uri={back}&code_verifier={proof}"))?;
    Ok((access, login.ok_or("Google gave no lasting sign-in")?))
}

/// What allows an upload, from the last sign-in or a new one.
fn access(google: &Google, folder: &Path, open: impl FnOnce(&str)) -> Result<String, String> {
    let project = project(folder)?;
    let file = folder.join(LOGIN);
    let login = std::fs::read(&file).ok().and_then(|d| guard(&d, false).ok()).and_then(|d| String::from_utf8(d).ok());
    if let Some(login) = login {
        match token(google, &format!("grant_type=refresh_token&refresh_token={}&client_id={}&client_secret={}", encode(&login), project.0, project.1)) {
            Ok((access, _)) => return Ok(access),
            // Too old, taken back by the user, or from another project.
            Err(e) if e == "invalid_grant" || e == "unauthorized_client" => {}
            Err(e) => return Err(e),
        }
    }
    let (access, login) = sign_in(google, &project, open)?;
    guard(login.as_bytes(), true).map_err(|e| e.message()).and_then(|d| std::fs::write(&file, d).map_err(|e| e.to_string()))?;
    Ok(access)
}

/// Sends the clip in parts and gives back the id of the video. After an error it goes on with what YouTube does not have yet.
/// `access` gives a key. One lasts an hour, and a long recording can take longer.
fn upload(google: &Google, access: impl Fn() -> Result<String, String>, clip: &Path, title: &str, how_far: impl Fn(u32)) -> Result<String, String> {
    // Nothing can delete or change the clip while it is open.
    let mut file = File::options().read(true).share_mode(FILE_SHARE_READ.0).open(clip).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size == 0 {
        return Err("The clip is empty".into());
    }
    let mut key = access()?;
    // Category 20 is games.
    let about = format!(r#"{{"snippet":{{"title":{},"categoryId":"20"}},"status":{{"privacyStatus":"unlisted","selfDeclaredMadeForKids":false}}}}"#, json(title));
    let length = format!("X-Upload-Content-Length: {size}");
    let headers = ["--header", "Content-Type: application/json; charset=UTF-8", "--header", "X-Upload-Content-Type: video/mp4", "--header", &length];
    let started = ask(google, Some(&key), &[&headers[..], &["--data-binary", "@-", &google.upload]].concat(), about.as_bytes())?;
    let place = started.header("location").filter(|_| started.code == 200).ok_or_else(|| started.problem())?;

    let (mut at, mut asking, mut failed) = (0, false, 0);
    let mut data = Vec::new();
    loop {
        how_far((at * 100 / size) as u32);
        data.clear();
        // After an error YouTube first tells how much it has.
        let range = if asking {
            format!("Content-Range: bytes */{size}")
        } else {
            file.seek(SeekFrom::Start(at)).and_then(|_| (&file).take(google.part).read_to_end(&mut data)).map_err(|e| e.to_string())?;
            format!("Content-Range: bytes {at}-{}/{size}", (at + data.len() as u64).saturating_sub(1))
        };
        let arguments = ["--request", "PUT", "--header", "Expect:", "--header", "Content-Type: video/mp4", "--header", &range, "--data-binary", "@-", "--url", place];
        let problem = match ask(google, Some(&key), &arguments, &data) {
            Ok(a) if matches!(a.code, 200 | 201) => return field(&a.body, "id").filter(|id| is_id(id)).map(Into::into).ok_or("YouTube named no video".into()),
            Ok(a) if a.code == 308 => {
                let has = a.header("range").and_then(|r| r.rsplit('-').next()?.parse::<u64>().ok()).map_or(0, |last| last + 1);
                let (before, asked) = (std::mem::replace(&mut at, has), std::mem::take(&mut asking));
                if has > before {
                    failed = 0;
                    continue;
                }
                if asked {
                    continue;
                }
                "YouTube did not take it".into()
            }
            Ok(a) if a.code == 401 => {
                key = access()?;
                asking = true;
                a.problem()
            }
            Ok(a) if a.code < 500 && !matches!(a.code, 408 | 429) => return Err(a.problem()),
            other => {
                asking = true;
                other.map_or_else(|e| e, |a| a.problem())
            }
        };
        if failed == TRIES {
            return Err(problem);
        }
        std::thread::sleep(google.pause * 2u32.pow(failed));
        failed += 1;
    }
}

fn is_id(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// What the list knows a clip by. With its size, because a clip trimmed again can get the name of a deleted one, and its
/// button would give out the link of the old video.
fn name_of(clip: &Path) -> String {
    let size = std::fs::metadata(clip).map_or(0, |m| m.len());
    format!("{}\t{size}", clip.file_name().unwrap_or_default().to_string_lossy())
}

fn read_list(folder: &Path) -> HashMap<String, String> {
    let text = std::fs::read_to_string(folder.join(LIST)).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('\t')).filter(|(id, _)| is_id(id)).map(|(id, name)| (name.into(), id.into())).collect()
}

fn add_to_list(folder: &Path, clip: &Path, id: &str) -> std::io::Result<()> {
    let mut file = File::options().create(true).append(true).open(folder.join(LIST))?;
    file.write_all(format!("{id}\t{}\n", name_of(clip)).as_bytes())
}

/// The address of the video of every clip that has one.
pub fn videos(clips: &[PathBuf]) -> Vec<Option<String>> {
    let list = read_list(&crate::app_folder());
    clips.iter().map(|c| list.get(&name_of(c)).map(|id| format!("https://www.youtube.com/watch?v={id}"))).collect()
}

/// Stands for a clip in a message to the settings window.
pub fn number_of(clip: &Path) -> isize {
    let mut hasher = DefaultHasher::new();
    clip.hash(&mut hasher);
    hasher.finish() as isize
}

/// What the settings window shows under the clip.
pub fn words(how_far: u32) -> String {
    match how_far {
        WAITS => "Waiting".into(),
        SIGN_IN => "See your browser".into(),
        n => format!("Uploading {n}%"),
    }
}

fn tell(clip: &Path, how_far: u32) {
    unsafe {
        if let Ok(settings) = FindWindowW(w!("CrustSettings"), None) {
            let _ = PostMessageW(Some(settings), crate::settings::WM_UPLOAD, WPARAM(how_far as usize), LPARAM(number_of(clip)));
        }
    }
}

fn explain(problem: &str) -> &'static str {
    match problem {
        WRONG_PROJECT => "Crust can't use this Google project|Make one for a desktop app",
        DENIED => "The upload was not allowed|Click again to sign in",
        NO_ANSWER => "Nobody signed in|Click again to try it once more",
        "quotaExceeded" | "uploadLimitExceeded" | "rateLimitExceeded" => "YouTube takes no more videos today|Try again tomorrow",
        "youtubeSignupRequired" => "This account has no YouTube channel|Make one, then click again",
        "accessNotConfigured" => "YouTube is off in your Google project|Turn on YouTube Data API v3",
        _ => "Could not put the clip on YouTube|The reason is in log.txt",
    }
}

/// Uploads a clip, after those that were clicked before it. `volume` is for Crust's own sounds.
pub fn run(volume: u32, clip: &Path, title: Option<&str>) {
    tell(clip, WAITS);
    let _single = unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
        crate::screens::be_sharp();
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let single = CreateMutexW(None, false, w!("CrustYouTube"));
        if let Ok(single) = single {
            WaitForSingleObject(single, INFINITE);
        }
        single
    };
    let folder = crate::app_folder();
    // Clicked twice.
    if read_list(&folder).contains_key(&name_of(clip)) {
        return tell(clip, ENDED);
    }
    let google = Google::real();
    let title = title_of(title.unwrap_or(&clip.file_stem().unwrap_or_default().to_string_lossy()));
    let browser = |address: &str| {
        tell(clip, SIGN_IN);
        crate::open(address.as_ref());
    };
    let result = upload(&google, || access(&google, &folder, browser), clip, &title, |percent| tell(clip, percent));
    let (text, look, notes) = match result {
        Ok(id) => {
            // Without its name: this log ends up in public bug reports, and the id is all it takes to watch the video.
            crate::log("A clip is on YouTube");
            if let Err(e) = add_to_list(&folder, clip, &id) {
                crate::log(&format!("{LIST}: {e}"));
            }
            ("On YouTube|Anyone with the link can see it", Look::On, sound::SAVED)
        }
        Err(e) => {
            crate::log(&format!("YouTube: {e}"));
            (explain(&e), Look::Problem, sound::PROBLEM)
        }
    };
    tell(clip, ENDED);
    let toast = toast::show(text, look, None);
    sound::play(notes, volume);
    let _ = toast.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread::JoinHandle;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let folder = std::env::temp_dir().join(format!("crust youtube {} {}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn with_project() -> Self {
            let folder = Self::new();
            std::fs::write(folder.0.join("client_secret_1.json"), r#"{"installed":{"client_id":"me.com","token_uri":"x","client_secret":"a/b"}}"#).unwrap();
            folder
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Gives one answer to each request, and then all the requests. {HOST} is its own address.
    fn fake(answers: &[&str]) -> (Google, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let answers: Vec<_> = answers.iter().map(|a| a.replace("{HOST}", &host)).collect();
        let google = Google { sign_in: "sign-in".into(), token: format!("{host}/token"), upload: format!("{host}/upload"), allowed: "=http", part: 8, pause: Duration::ZERO };
        let requests = std::thread::spawn(move || {
            let answer = |answer: String| {
                let started = Instant::now();
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(_) => assert!(started.elapsed() < Duration::from_secs(10), "fewer requests than answers"),
                    }
                    std::thread::sleep(Duration::from_millis(5));
                };
                stream.set_nonblocking(false).unwrap();
                let (mut text, mut piece) = (String::new(), [0; 4096]);
                loop {
                    let n = stream.read(&mut piece).unwrap();
                    assert!(n > 0, "only a part came: {text}");
                    text += &String::from_utf8_lossy(&piece[..n]);
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ")?.parse().ok()).unwrap_or(0);
                        if body.len() >= length {
                            break;
                        }
                    }
                }
                let (head, body) = answer.split_once("\n\n").unwrap_or((&answer, ""));
                write!(stream, "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", head.replace('\n', "\r\n"), body.len()).unwrap();
                text
            };
            answers.into_iter().map(answer).collect()
        });
        (google, requests)
    }

    const PLACE: &str = "200 OK\nLocation: {HOST}/place?id=1";

    fn upload_20(answers: &[&str]) -> (Result<String, String>, Vec<String>, Vec<u32>) {
        let folder = Folder::new();
        let clip = folder.0.join("a.mp4");
        std::fs::write(&clip, "abcdefghijklmnopqrst").unwrap();
        let (google, requests) = fake(answers);
        let told = std::cell::RefCell::default();
        let keys = std::cell::Cell::new(0);
        let access = || {
            keys.set(keys.get() + 1);
            Ok(format!("key{}", keys.get()))
        };
        let result = upload(&google, access, &clip, "A \"Café\"", |n| Vec::push(&mut *told.borrow_mut(), n));
        (result, requests.join().unwrap(), told.into_inner())
    }

    /// The ranges and the data of the parts that were sent.
    fn sent(requests: &[String]) -> Vec<(&str, &str)> {
        requests[1..]
            .iter()
            .map(|r| {
                assert!(r.starts_with("PUT /place?id=1 HTTP/1.1\r\n") && r.contains("\r\nAuthorization: Bearer key"));
                let range = r.lines().find_map(|l| l.strip_prefix("Content-Range: bytes ")).unwrap();
                (range, r.split_once("\r\n\r\n").unwrap().1)
            })
            .collect()
    }

    const ASKS: (&str, &str) = ("*/20", "");

    #[test]
    fn a_clip_goes_up_in_parts_as_an_unlisted_video() {
        let (result, requests, told) = upload_20(&[PLACE, "308 More\nRange: bytes=0-7", "308 More\nrange: bytes=0-15", "201 Made\n\n{\"kind\":\"youtube#video\",\n \"id\": \"a-B_9\"}"]);
        assert_eq!(result.unwrap(), "a-B_9");
        assert!(requests[0].starts_with("POST /upload HTTP/1.1\r\n"));
        for line in ["Authorization: Bearer key1", "X-Upload-Content-Length: 20", "X-Upload-Content-Type: video/mp4", "Content-Type: application/json; charset=UTF-8"] {
            assert!(requests[0].lines().any(|l| l == line), "{line}");
        }
        assert!(requests[0].contains(r#""title":"A \u0022Caf\u00e9\u0022""#) && requests[0].contains(r#""privacyStatus":"unlisted""#));
        assert_eq!(sent(&requests), [("0-7/20", "abcdefgh"), ("8-15/20", "ijklmnop"), ("16-19/20", "qrst")]);
        assert_eq!(told, [0, 40, 80]);
    }

    #[test]
    fn after_an_error_it_goes_on_where_youtube_stopped() {
        let (result, requests, _) = upload_20(&[PLACE, "308 More\nRange: bytes=0-7", "503 Busy", "308 More\nRange: bytes=0-10", "308 More\nRange: bytes=0-18", "200 OK\n\n{\"id\":\"x\"}"]);
        assert_eq!(result.unwrap(), "x");
        assert_eq!(sent(&requests), [("0-7/20", "abcdefgh"), ("8-15/20", "ijklmnop"), ASKS, ("11-18/20", "lmnopqrs"), ("19-19/20", "t")]);
        // Nothing arrived at all. Then everything did, but the answer got lost.
        let (result, requests, _) = upload_20(&[PLACE, "500 Oops", "308 More", "308 More\nRange: bytes=0-15", "502 Lost", "201 Made\n\n{\"id\":\"y\"}"]);
        assert_eq!(result.unwrap(), "y");
        assert_eq!(sent(&requests), [("0-7/20", "abcdefgh"), ASKS, ("0-7/20", "abcdefgh"), ("16-19/20", "qrst"), ASKS]);
    }

    #[test]
    fn a_key_that_ran_out_is_replaced() {
        let (result, requests, _) = upload_20(&[PLACE, "308 More\nRange: bytes=0-7", "401 Too old", "308 More\nRange: bytes=0-7", "308 More\nRange: bytes=0-15", "200 OK\n\n{\"id\":\"x\"}"]);
        assert_eq!(result.unwrap(), "x");
        assert_eq!(sent(&requests), [("0-7/20", "abcdefgh"), ("8-15/20", "ijklmnop"), ASKS, ("8-15/20", "ijklmnop"), ("16-19/20", "qrst")]);
        let keys: Vec<_> = requests.iter().map(|r| r.lines().find_map(|l| l.strip_prefix("Authorization: Bearer ")).unwrap()).collect();
        assert_eq!(keys, ["key1", "key1", "key1", "key2", "key2", "key2"]);
        // It does not go on forever when Google takes none of them.
        let mut answers = vec![PLACE];
        answers.extend(vec!["401 No"; TRIES as usize + 1]);
        assert_eq!(upload_20(&answers).0.unwrap_err(), "error 401");
    }

    #[test]
    fn it_gives_up_some_time() {
        let mut answers = vec![PLACE];
        // Every other time YouTube only tells how much it has.
        answers.extend(["503 Busy", "308 More"].repeat(TRIES as usize));
        answers.push("503 Busy");
        assert_eq!(upload_20(&answers).0.unwrap_err(), "error 503");
        let mut answers = vec![PLACE];
        answers.extend(vec!["308 More"; TRIES as usize + 1]);
        assert!(upload_20(&answers).0.is_err());
    }

    #[test]
    fn a_refusal_is_not_tried_again() {
        let full = "403 Forbidden\n\n{\"error\": {\"code\": 403, \"message\": \"No\", \"errors\": [{\"message\": \"No\", \"reason\": \"quotaExceeded\"}]}}";
        let (result, requests, _) = upload_20(&[full]);
        assert_eq!((result.unwrap_err().as_str(), requests.len()), ("quotaExceeded", 1));
        assert_eq!(upload_20(&[PLACE, "404 Gone"]).0.unwrap_err(), "error 404");
        assert!(upload_20(&[PLACE, "200 OK\n\n{\"id\":\"../x\"}"]).0.is_err());
        let folder = Folder::new();
        std::fs::write(folder.0.join("empty.mp4"), "").unwrap();
        assert_eq!(upload(&Google::real(), || panic!("not needed"), &folder.0.join("empty.mp4"), "", |_| ()).unwrap_err(), "The clip is empty");
    }

    fn visit(address: &str, path: &str) -> String {
        let mut stream = TcpStream::connect(address).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    }

    /// The user's browser: first something else comes, then Google's answer.
    fn browser(address: &str, answer: &str) -> JoinHandle<String> {
        let (address, answer) = (address.to_string(), answer.to_string());
        std::thread::spawn(move || {
            let value = |name: &str| address.split(['?', '&']).find_map(|p| p.strip_prefix(name)?.strip_prefix('=')).unwrap();
            let host = value("redirect_uri").strip_prefix("http%3A%2F%2F").unwrap().replace("%3A", ":");
            drop(TcpStream::connect(&host).unwrap());
            assert!(visit(&host, "/favicon.ico").starts_with("HTTP/1.1 404"));
            assert!(visit(&host, "/?state=guessed&code=evil").starts_with("HTTP/1.1 404"));
            assert!(visit(&host, &format!("/?state={}&{answer}", value("state"))).starts_with("HTTP/1.1 200"));
            value("code_challenge").into()
        })
    }

    #[test]
    fn the_sign_in_is_kept_and_used_again() {
        let folder = Folder::with_project();
        let (google, requests) = fake(&["200 OK\n\n{\"access_token\": \"one\", \"refresh_token\": \"1//keep\"}", "200 OK\n\n{\"access_token\":\"two\"}"]);
        let mut user = None;
        assert_eq!(access(&google, &folder.0, |address| user = Some(browser(address, "code=4%2F0x&scope=y"))).unwrap(), "one");
        let kept = std::fs::read(folder.0.join(LOGIN)).unwrap();
        assert!(!String::from_utf8_lossy(&kept).contains("keep"), "it is encrypted");
        assert_eq!(access(&google, &folder.0, |_| panic!("signed in already")).unwrap(), "two");
        let requests = requests.join().unwrap();
        let form = |n: usize| requests[n].split_once("\r\n\r\n").unwrap().1.split('&').collect::<Vec<_>>();
        assert!(form(0).starts_with(&["grant_type=authorization_code", "code=4%2F0x", "client_id=me.com", "client_secret=a%2Fb"]));
        let proof = form(0).iter().find_map(|p| p.strip_prefix("code_verifier=")).unwrap().to_string();
        assert_eq!(user.unwrap().join().unwrap(), base64(&update::hash(proof.as_bytes())));
        assert_eq!(form(1)[..2], ["grant_type=refresh_token", "refresh_token=1%2F%2Fkeep"]);
    }

    #[test]
    fn a_lost_sign_in_is_asked_for_again_but_not_after_other_errors() {
        let folder = Folder::with_project();
        std::fs::write(folder.0.join(LOGIN), guard(b"old", true).unwrap()).unwrap();
        let (google, requests) = fake(&["500 Oops", "400 Bad\n\n{\"error\": \"invalid_grant\"}"]);
        assert_eq!(access(&google, &folder.0, |_| panic!("not now")).unwrap_err(), "error 500");
        let mut user = None;
        assert_eq!(access(&google, &folder.0, |address| user = Some(browser(address, "error=access_denied"))).unwrap_err(), DENIED);
        user.unwrap().join().unwrap();
        requests.join().unwrap();
    }

    #[test]
    fn it_does_not_wait_forever() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        assert_eq!(wait_for_code(&listener, "x", Duration::from_millis(150)).unwrap_err(), NO_ANSWER);
    }

    #[test]
    fn only_a_project_for_a_desktop_app_counts() {
        let folder = Folder::new();
        assert!(project_file(&folder.0).is_none());
        std::fs::write(folder.0.join("client_secret_2.json"), r#"{"web":{"client_id":"a","client_secret":"b"}}"#).unwrap();
        assert_eq!(project(&folder.0).unwrap_err(), WRONG_PROJECT);
        assert_eq!(project(&Folder::with_project().0).unwrap(), ("me.com".into(), "a%2Fb".into()));
    }

    #[test]
    fn a_new_clip_with_an_old_name_has_no_video() {
        let folder = Folder::new();
        let clip = folder.0.join("a trimmed.mp4");
        std::fs::write(&clip, "long").unwrap();
        add_to_list(&folder.0, &clip, "id").unwrap();
        assert!(read_list(&folder.0).contains_key(&name_of(&clip)));
        // Deleted and trimmed again, which gives it the same name.
        std::fs::write(&clip, "cut").unwrap();
        assert!(!read_list(&folder.0).contains_key(&name_of(&clip)));
    }

    #[test]
    fn the_list_survives_strange_lines() {
        let folder = Folder::new();
        assert!(read_list(&folder.0).is_empty());
        add_to_list(&folder.0, "C:\\x\\Café 1.mp4".as_ref(), "one").unwrap();
        std::fs::File::options().append(true).open(folder.0.join(LIST)).unwrap().write_all(b"nonsense\n../bad\tb.mp4\n\n").unwrap();
        add_to_list(&folder.0, "D:\\2.mp4".as_ref(), "t-w_o").unwrap();
        let list = read_list(&folder.0);
        assert_eq!((list.len(), list["Café 1.mp4\t0"].as_str(), list["2.mp4\t0"].as_str()), (2, "one", "t-w_o"));
    }

    #[test]
    fn texts_are_made_safe() {
        assert_eq!(json("a\"\\\n é 😀"), r#""a\u0022\u005c\u000a \u00e9 \ud83d\ude00""#);
        assert_eq!(encode("a b/ü~"), "a%20b%2F%C3%BC~");
        assert_eq!(["", "f", "fo", "foo", "foob"].map(|t| base64(t.as_bytes())), ["", "Zg", "Zm8", "Zm9v", "Zm9vYg"]);
        assert_eq!(base64(&[0xFB, 0xFF]), "-_8");
        assert_eq!((title_of(" <b>x\n "), title_of("<>"), title_of(&"é".repeat(200)).chars().count()), ("bx".into(), "Clip".into(), 100));
        assert_ne!(secret().unwrap(), secret().unwrap());
        assert_eq!(secret().unwrap().len(), 43);
    }

    #[test]
    fn reads_answers() {
        let answer = Answer::read("HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 308 More\r\nRange: bytes=0-7\r\nX: a:b\r\n\r\n\n308").unwrap();
        assert_eq!((answer.code, answer.header("range"), answer.header("x"), answer.body.as_str()), (308, Some("bytes=0-7"), Some("a:b"), ""));
        assert!(Answer::read("").is_none() && Answer::read("HTTP/1.1 200\n200").is_none());
    }
}
