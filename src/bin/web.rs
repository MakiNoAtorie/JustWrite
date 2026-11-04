//! The web companion: the phone shell of `mobile.rs` as a page served from this machine, for
//! Safari on the phone. See docs/WebCompanion.md.
use justwrite::{
    cloud,
    mobile::{self, Session},
    platform,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{Mutex, PoisonError},
    time::Duration,
};

const PAGE: &str = include_str!("../../web/index.html");
const MANIFEST: &str = include_str!("../../web/manifest.json");
const WORKER: &str = include_str!("../../web/sw.js");
const ICON: &[u8] = include_bytes!("../../packaging/linux/justwrite.png");
const FONTS: [(&str, &[u8]); 4] = [
    ("LibertinusSerif-Regular", include_bytes!("../../assets/fonts/LibertinusSerif-Regular.otf")),
    ("LibertinusSerif-Italic", include_bytes!("../../assets/fonts/LibertinusSerif-Italic.otf")),
    ("LibertinusSerif-Bold", include_bytes!("../../assets/fonts/LibertinusSerif-Bold.otf")),
    ("LibertinusSerif-BoldItalic", include_bytes!("../../assets/fonts/LibertinusSerif-BoldItalic.otf")),
];
/// The request line and the headers; a request with more is dropped.
const HEAD: u64 = 64 << 10;
/// A body; a chapter is far below it. A request with more is dropped.
const LIMIT: u64 = 32 << 20;

// ponytail: one open project for the one author, and every call waits for the one before it
// (a `write` waits for a sync, as the iOS editor did). A table of sessions if two people ever use it.
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let listen = args.iter().position(|a| a == "--listen").and_then(|i| args.get(i + 1)).map_or("0.0.0.0:7272", String::as_str);
    let data = platform::data_directory().join("web");
    // Beside the token, not in the keyring: a headless server has none, and the Mac Keychain
    // would ask before this program read the desktop's item.
    cloud::set_secret_file(data.join("secret"));
    let token = token(&data).unwrap_or_else(|error| exit(&format!("the token in {} ({error})", data.display())));
    let listener = TcpListener::bind(listen).unwrap_or_else(|error| exit(&format!("listening on {listen} ({error})")));
    let port = listener.local_addr().map_or(7272, |a| a.port());
    println!("JustWrite web: http://{}:{port}/{token}/", host());
    for stream in listener.incoming().flatten() {
        let (data, token) = (data.clone(), token.clone());
        std::thread::spawn(move || serve(stream, &data, &token));
    }
}

fn exit(what: &str) -> ! {
    eprintln!("JustWrite web: failed at {what}");
    std::process::exit(1)
}

/// Made on the first start and kept: it is the bookmark on the phone.
fn token(data: &Path) -> std::io::Result<String> {
    let file = data.join("token");
    if let Ok(token) = fs::read_to_string(&file)
        && token.trim().len() == 32
    {
        return Ok(token.trim().to_owned());
    }
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    fs::create_dir_all(data)?;
    fs::write(&file, &token)?;
    // Whoever reads it can write in the manuscript: the owner alone.
    #[cfg(unix)]
    fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(token)
}

fn host() -> String {
    let name = std::process::Command::new("hostname").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
    if name.is_empty() { "localhost".into() } else { name }
}

/// One request per connection: the method, the path inside the token, a body of `Content-Length`.
/// `Err` is the status to answer at once, or `None` to drop the connection.
fn read(stream: &TcpStream, token: &str) -> Result<(String, String, Vec<u8>), Option<&'static str>> {
    let mut reader = BufReader::new(stream).take(HEAD);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|_| None)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().ok_or(None)?, parts.next().ok_or(None)?);
    // The token before anything else: a stranger's request is not read past its first line.
    let path = path.split('?').next().unwrap_or_default();
    let inside = path.strip_prefix('/').and_then(|p| p.strip_prefix(token)).and_then(|p| p.strip_prefix('/')).ok_or(Some("404 Not Found"))?;
    let (mut length, mut chunked) = (0, false);
    loop {
        let mut header = String::new();
        // Nothing more, or past `HEAD`.
        if reader.read_line(&mut header).map_err(|_| None)? == 0 {
            return Err(None);
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().map_err(|_| None)?;
            }
            chunked |= name.eq_ignore_ascii_case("transfer-encoding");
        }
    }
    if chunked {
        return Err(Some("411 Length Required"));
    }
    if length > LIMIT {
        return Err(None);
    }
    let mut body = vec![0; length as usize];
    reader.into_inner().read_exact(&mut body).map_err(|_| None)?;
    Ok((method.to_owned(), inside.to_owned(), body))
}

fn serve(mut stream: TcpStream, data: &Path, token: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let (method, inside, body) = match read(&stream, token) {
        Ok(request) => request,
        Err(Some(status)) => return reply(&mut stream, status, "text/plain", b""),
        Err(None) => return,
    };
    let font = inside.strip_prefix("fonts/").and_then(|p| p.strip_suffix(".otf")).and_then(|name| FONTS.iter().find(|f| f.0 == name));
    let call = inside.strip_prefix("api/");
    let (status, kind, body): (&str, &str, Vec<u8>) = match (method.as_str(), inside.as_str(), font, call) {
        ("GET", "", _, _) => ("200 OK", "text/html; charset=utf-8", PAGE.into()),
        ("GET", "manifest.json", _, _) => ("200 OK", "application/manifest+json", MANIFEST.into()),
        ("GET", "sw.js", _, _) => ("200 OK", "application/javascript", WORKER.into()),
        ("GET", "icon.png", _, _) => ("200 OK", "image/png", ICON.to_vec()),
        ("GET", _, Some((_, bytes)), _) => ("200 OK", "font/otf", bytes.to_vec()),
        ("POST", _, _, Some(call)) => ("200 OK", "application/json", answer(call, &body, data).to_string().into_bytes()),
        _ => ("404 Not Found", "text/plain", b"Not found".to_vec()),
    };
    reply(&mut stream, status, kind, &body);
}

fn reply(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n", body.len());
    let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
}

/// `{"ok": …}` or `{"error": "…"}`, as the C side of `mobile.rs` answers.
fn answer(call: &str, body: &[u8], data: &Path) -> Value {
    // With `panic = "abort"` in the release profile this catches only in debug builds; there,
    // launchd's `KeepAlive` starts the server again.
    let result = catch_unwind(AssertUnwindSafe(|| run(call, body, data))).unwrap_or_else(|_| Err("The server failed on this request".into()));
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error }),
    }
}

fn run(call: &str, body: &[u8], data: &Path) -> Result<Value, String> {
    let args: Value = if body.is_empty() { json!({}) } else { serde_json::from_slice(body).map_err(|e| e.to_string())? };
    let arg = |name: &str| args[name].as_str().ok_or_else(|| format!("The call has no “{name}”"));
    let mut slot = SESSION.lock().unwrap_or_else(PoisonError::into_inner);
    match call {
        "connect" => return Ok(json!(cloud::connect_with_password(data, arg("server")?, arg("user")?, arg("password")?)?)),
        "projects" => return Ok(json!(mobile::projects(data)?)),
        "open" => {
            if let Some(open) = slot.take() {
                let _ = open.close();
            }
            return Ok(slot.insert(Session::open(data, arg("name")?)?).tree());
        }
        "close" => return slot.take().map_or(Ok(()), Session::close).map(|()| Value::Null),
        _ => {}
    }
    let session = slot.as_mut().ok_or("No project is open")?;
    match call {
        "tree" => Ok(session.tree()),
        "read" => Ok(json!(session.read(arg("id")?)?)),
        "write" => {
            let saved = session.save(arg("id")?, arg("text")?, args["base"].as_str())?;
            Ok(json!({ "words": saved.words, "text": saved.text, "sent": saved.sent, "merged": saved.merged, "draft": saved.draft, "draft_id": saved.draft_id }))
        }
        "add_chapter" => Ok(json!(session.add_chapter(arg("title")?)?)),
        "add_page" => Ok(json!(session.add_page(arg("title")?)?)),
        "rename" => Ok(json!(session.rename(arg("id")?, arg("title")?)?)),
        "move" => Ok(json!(session.move_item(arg("id")?, args["up"].as_bool().ok_or("The call has no “up”")?)?)),
        "delete" => Ok(json!(session.delete(arg("id")?)?)),
        "find" => session.find(arg("query")?),
        "sync" => session.sync().map(|round| json!({ "changed": round.changed, "message": round.message })),
        _ => Err(format!("No call “{call}”")),
    }
}
