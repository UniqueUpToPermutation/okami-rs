//! `cargo xtask web`: an okami project as a web page (docs/design/web.md,
//! step 5).
//!
//! 1. `cargo build -p app` for WebAssembly, and `wasm-bindgen`: `app.js`,
//!    `app_bg.wasm`
//! 2. `okami-content-builder --bundle`: `okami.bundle`
//! 3. `web.html`: `index.html`
//!
//! The folder they're in can be put on any web server as it is. `--serve`
//! and `--open` serve it here, to try it.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    golden::open_in_browser,
    wasm::{TARGET, bindgen, cargo, check_tools, run},
    webview,
};

const PAGE: &str = include_str!("web.html");
/// What the page is made of, with their types. Nothing else is served.
const FILES: [(&str, &str); 4] = [
    ("index.html", "text/html; charset=utf-8"),
    ("app.js", "text/javascript; charset=utf-8"),
    ("app_bg.wasm", "application/wasm"),
    ("okami.bundle", "application/octet-stream"),
];

#[derive(Debug, Default, PartialEq)]
struct Options {
    dev: bool,
    serve: bool,
    open: bool,
    scene: Option<String>,
}

fn parse(args: &[&str]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter().peekable();
    while let Some(&arg) = args.next() {
        match arg {
            "--dev" => options.dev = true,
            "--serve" => options.serve = true,
            "--open" => {
                (options.serve, options.open) = (true, true);
                options.scene = args.next_if(|a| !a.starts_with('-')).map(|a| a.to_string());
            }
            _ => return Err(format!("web: unknown option {arg}")),
        }
    }
    Ok(options)
}

pub fn build(args: &[&str]) -> Result<(), String> {
    let mut options = parse(args)?;
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    let project = here
        .ancestors()
        .find(|dir| dir.join("okami.toml").is_file())
        .ok_or("not in an okami project (no okami.toml here or above)")?;
    check_tools(project)?;
    if options.open && options.scene.is_none() {
        options.scene = scene_from_env(project)?;
    }

    // Cargo's own options rather than the project's Cargo.toml, so that a
    // project needs nothing in it to be built for the web.
    let (profile, folder, out) =
        if options.dev { ("dev", "debug", "web-dev") } else { ("okami-web", "okami-web", "web") };
    let target = project.join("target");
    println!("building app for {TARGET}…");
    let mut command = cargo();
    command.current_dir(project).args(["build", "-p", "app", "--bin", "app", "--target", TARGET, "--profile", profile]);
    // Said, so that the file is where it's looked for below.
    command.arg("--target-dir").arg(&target);
    if !options.dev {
        for setting in ["inherits=\"release\"", "debug=false", "strip=true", "lto=true", "codegen-units=1"] {
            command.args(["--config", &format!("profile.okami-web.{setting}")]);
        }
    }
    run(&mut command, "cargo build")?;

    let out = target.join(out);
    bindgen(&target.join(TARGET).join(folder).join("app.wasm"), &out)?;
    bundle(project, &out.join("okami.bundle"), options.dev)?;
    let index = out.join("index.html");
    std::fs::write(&index, PAGE).map_err(|e| format!("{}: {e}", index.display()))?;
    for (file, _) in FILES {
        let size = std::fs::metadata(out.join(file)).map_err(|e| format!("{file}: {e}"))?.len();
        println!("  {file:<12} {:>8.1} KB", size as f64 / 1e3);
    }
    println!("done: {}", out.display());
    if options.serve { serve(&out, &options) } else { Ok(()) }
}

/// The scene `OKAMI_SCENE` names (okami-engine's `SCENE_VAR`: VS Code's globe
/// sets it), as the page wants it: its path in `content/`.
fn scene_from_env(project: &Path) -> Result<Option<String>, String> {
    let Some(scene) = std::env::var_os("OKAMI_SCENE").filter(|s| !s.is_empty()).map(PathBuf::from) else {
        return Ok(None);
    };
    let inside = if scene.has_root() {
        // Both resolved, so that a symlink on the way makes no difference.
        let resolve = |p: &Path| p.canonicalize().map_err(|e| format!("OKAMI_SCENE: {}: {e}", p.display()));
        let content = resolve(&project.join("content"))?;
        resolve(&scene)?
            .strip_prefix(&content)
            .map(Path::to_owned)
            .map_err(|_| format!("OKAMI_SCENE: {} isn't in the project's content folder", scene.display()))?
    } else {
        scene
    };
    let parts: Vec<_> = inside.components().map(|part| part.as_os_str().to_string_lossy()).collect();
    Ok(Some(parts.join("/")))
}

/// The project's config and content, in `file`. To try the page (`dev`),
/// content that doesn't build is left out, as in a native run; not in a page
/// to publish.
fn bundle(project: &Path, file: &Path, dev: bool) -> Result<(), String> {
    // The last build's, so what's there afterwards is this one's.
    if let Err(err) = std::fs::remove_file(file)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("{}: {err}", file.display()));
    }
    let mut command = cargo();
    command.current_dir(project).args(["run", "--quiet", "--manifest-path"]).arg(webview::root().join("Cargo.toml"));
    command.args(["-p", "okami-content", "--bin", "okami-content-builder", "--", "--bundle"]).arg(file);
    match run(&mut command, "building the content") {
        Err(err) if dev && file.is_file() => {
            eprintln!("warning: {err}; going on without the files that did");
            Ok(())
        }
        result => result,
    }
}

/// Serve the page in `out` to this machine only, until the process stops.
fn serve(out: &Path, options: &Options) -> Result<(), String> {
    // Port 0: any free one, so several can be served at once.
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("can't serve the page: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let mut url = format!("http://127.0.0.1:{port}/");
    if let Some(scene) = &options.scene {
        url += &format!("?scene={}", encode(scene));
    }
    println!("serving {url} (Ctrl-C stops)");
    if options.open
        && let Err(err) = open_in_browser(&url)
    {
        println!("(couldn't open a browser: {err}; open the address above)");
    }
    for stream in listener.incoming().flatten() {
        let out: PathBuf = out.to_owned();
        // A thread each: a browser holds connections open that it may not use.
        std::thread::spawn(move || {
            if let Err(err) = answer(stream, &out)
                && err.kind() != std::io::ErrorKind::WouldBlock
            {
                eprintln!("a request failed: {err}");
            }
        });
    }
    Ok(())
}

/// Answer one request, and close.
fn answer(stream: TcpStream, out: &Path) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    // A request's lines are short: no more than 64 KB of them is read.
    let mut lines = BufReader::new((&stream).take(64 * 1024)).lines();
    let Some(request) = lines.next().transpose()? else { return Ok(()) };
    for line in lines {
        if line?.is_empty() {
            break;
        }
    }
    let (status, kind, body) = match file(&request) {
        Some((name, kind)) => match std::fs::read(out.join(name)) {
            Ok(body) => ("200 OK", kind, body),
            Err(err) => ("500 Internal Server Error", "text/plain", err.to_string().into_bytes()),
        },
        None => ("404 Not Found", "text/plain", b"not part of the page".to_vec()),
    };
    let mut stream = &stream;
    // Never cached: the next build has the same names, maybe the same port.
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

/// The page's file a request line asks for (`GET /app.js HTTP/1.1`).
fn file(request: &str) -> Option<(&'static str, &'static str)> {
    let path = request.strip_prefix("GET /")?.split([' ', '?']).next()?;
    let path = if path.is_empty() { "index.html" } else { path };
    FILES.into_iter().find(|(name, _)| *name == path)
}

/// `text` as a value in an address: anything unusual as `%XX`.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read() {
        assert_eq!(parse(&[]), Ok(Options::default()));
        let open = |scene: Option<&str>| Options { dev: true, serve: true, open: true, scene: scene.map(Into::into) };
        assert_eq!(parse(&["--open", "--dev"]), Ok(open(None)));
        assert_eq!(parse(&["--dev", "--open", "scenes/a.scene.toml"]), Ok(open(Some("scenes/a.scene.toml"))));
        assert!(parse(&["--prod"]).is_err());
    }

    #[test]
    fn only_the_page_is_served() {
        let name = |request| file(request).map(|(name, _)| name);
        assert_eq!(name("GET / HTTP/1.1"), Some("index.html"));
        assert_eq!(name("GET /?scene=scenes/a.scene.toml HTTP/1.1"), Some("index.html"));
        assert_eq!(name("GET /app_bg.wasm HTTP/1.1"), Some("app_bg.wasm"));
        for other in ["GET /../okami.toml HTTP/1.1", "GET //etc/passwd HTTP/1.1", "POST / HTTP/1.1", "GET", ""] {
            assert_eq!(name(other), None, "{other}");
        }
    }

    #[test]
    fn a_scene_is_encoded_in_the_address() {
        assert_eq!(encode("scenes/my level & é.scene.toml"), "scenes/my%20level%20%26%20%C3%A9.scene.toml");
    }
}
