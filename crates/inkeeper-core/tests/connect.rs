//! Connecting to a real SSH server on this computer. Needs `ssh-keygen`, which is part of Windows.

use inkeeper_core::{
    connection::{Connection, Failure, connect},
    edit::{self, NotSaved, Rights},
    extract::{self, extract},
    files::{self, Files, Problem},
    host_keys, key_files,
    remove::{Failure as NotRemoved, remove},
    servers::{self, Server, Servers},
    stream,
    terminal::{self, Input, Size},
    transfer::{Failure as Failed, Progress, download},
    upload::{self, upload},
};
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

/// A private home folder, keys and running servers. One test uses it from start to end, because the
/// home folder belongs to the whole process.
struct World {
    folder: PathBuf,
    running: Vec<Child>,
}

impl Drop for World {
    fn drop(&mut self) {
        for child in &mut self.running {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl World {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("inkeeper-core-{}", std::process::id()));
        std::fs::create_dir_all(folder.join(".ssh")).unwrap();
        // SAFETY: nothing else runs yet that could read the environment.
        unsafe {
            std::env::set_var("INKEEPER_HOME", folder.join("home"));
            std::env::set_var("USERPROFILE", &folder);
            std::env::set_var("HOME", &folder);
        }
        Self {
            folder,
            running: Vec::new(),
        }
    }

    fn key(&self, name: &str, kind: &str, passphrase: &str) -> PathBuf {
        let path = self.folder.join(name);
        let made = Command::new("ssh-keygen")
            .args(["-q", "-t", kind, "-N", passphrase, "-f"])
            .arg(&path)
            .status();
        assert!(made.unwrap().success());
        path
    }

    fn serve(&mut self, port: u16, host_key: &Path, user_key: &Path) {
        let program = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug/test-server")
            .with_extension(std::env::consts::EXE_EXTENSION);
        let mut child = Command::new(program)
            .arg(port.to_string())
            .arg(host_key)
            .arg(user_key.with_added_extension("pub"))
            .arg(self.folder.join("server"))
            .stdout(Stdio::piped())
            .spawn()
            .expect("the test server is built: cargo build -p test-server");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        self.running.push(child);
    }

    fn stop(&mut self) {
        let mut child = self.running.pop().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn failure(result: Result<Connection, Failure>) -> Failure {
    match result {
        Ok(_) => panic!("connected"),
        Err(failure) => failure,
    }
}

/// Folders first, links as what they lead to, and names that are no text.
async fn list_files(world: &World, connection: &Connection) {
    let root = world.folder.join("server");
    let home = root.join("home/ubuntu");
    std::fs::create_dir_all(home.join("Zdjęcia")).unwrap();
    std::fs::create_dir_all(home.join("locked")).unwrap();
    for (name, text) in [
        ("zażółć.txt", "12345"),
        ("Alpha.txt", ""),
        ("%BF.txt", ""),
        ("to-root.@link", "/"),
        ("loop.@link", "/home/ubuntu/loop"),
        ("lots.@many", "10000"),
    ] {
        std::fs::write(home.join(name), text).unwrap();
    }

    let files = Files::open(connection).await.unwrap();
    let start = files.home().await.unwrap();
    assert_eq!(start, b"/home/ubuntu");
    let entries = files.list(&start).await.unwrap();
    let names: Vec<&[u8]> = entries.iter().map(|entry| entry.name.as_slice()).collect();
    let expected: [&[u8]; 8] = [
        b"locked",
        b"lots",
        b"to-root",
        "Zdjęcia".as_bytes(),
        b"Alpha.txt",
        b"loop",
        "zażółć.txt".as_bytes(),
        b"\xBF.txt",
    ];
    assert_eq!(names, expected);
    assert!(entries[2].folder && entries[2].link);
    assert!(entries[5].link && !entries[5].folder);
    assert_eq!(entries[6].size, 5);
    assert!(entries[6].modified.is_some());

    assert_eq!(
        files
            .list(&files::join(&start, b"lots"))
            .await
            .unwrap()
            .len(),
        10_000
    );
    let through_link = files.list(b"/home/ubuntu/to-root").await.unwrap();
    assert_eq!(through_link[0].name, b"home");
    assert_eq!(
        files.list(b"/home/ubuntu/locked").await,
        Err(Problem::Denied)
    );
    assert_eq!(files.list(b"/nowhere").await, Err(Problem::Missing));
}

/// Files and folders arrive complete, replace nothing and leave nothing behind when they fail.
async fn download_files(world: &World, connection: &Connection) {
    let home = world.folder.join("server/home/ubuntu");
    let here = world.folder.join("Downloads");
    // No multiple of anything, so that a part in the wrong place shows.
    let content: Vec<u8> = (0..5_000_011u32)
        .map(|n| (n.wrapping_mul(n) >> 7) as u8)
        .collect();
    std::fs::create_dir_all(home.join("site/deep/empty")).unwrap();
    std::fs::create_dir_all(home.join("site/locked-folder")).unwrap();
    for (name, bytes) in [
        ("big.bin", content.as_slice()),
        ("site/deep/big.bin", &content),
        ("site/nothing", b""),
        ("site/plain.txt", b"1"),
        ("site/locked.txt", b"secret"),
        ("site/around.@link", b"/home/ubuntu/site"),
        ("site/linked.@link", b"/home/ubuntu/site/deep/big.bin"),
    ] {
        std::fs::write(home.join(name), bytes).unwrap();
    }
    let files = Files::open(connection).await.unwrap();
    let list = files.list(b"/home/ubuntu").await.unwrap();
    let get = async |name: &str| {
        let entry = list
            .iter()
            .find(|entry| entry.name == name.as_bytes())
            .unwrap();
        let path = files::join(b"/home/ubuntu", name.as_bytes());
        let progress = Progress::default();
        let result = download(&files, &path, entry, &here, &progress).await;
        (
            result,
            progress.done.into_inner(),
            progress.total.into_inner(),
        )
    };

    let (first, done, total) = get("big.bin").await;
    let first = first.unwrap();
    assert_eq!(first.path, here.join("big.bin"));
    assert!(
        std::fs::read(first.path).unwrap() == content,
        "content differs"
    );
    assert_eq!((done, total), (content.len() as u64, content.len() as u64));
    assert_eq!(
        get("big.bin").await.0.unwrap().path,
        here.join("big (2).bin")
    );

    let site = get("site").await.0.unwrap();
    assert_eq!(site.path, here.join("site"));
    // The locked file, the locked folder and the link to a folder.
    assert_eq!(site.skipped, 3);
    for name in ["deep/big.bin", "linked"] {
        assert!(
            std::fs::read(site.path.join(name)).unwrap() == content,
            "{name} differs"
        );
    }
    assert!(site.path.join("deep/empty").is_dir());
    assert_eq!(std::fs::read(site.path.join("nothing")).unwrap(), b"");
    assert!(!site.path.join("locked.txt").exists());

    // The same for a program that stores the files itself.
    let entry = list.iter().find(|entry| entry.name == b"site").unwrap();
    let items = stream::items(&files, b"/home/ubuntu/site", entry)
        .await
        .unwrap();
    assert!(items[0].folder && items[0].place == ["site"]);
    let place = ["site", "deep", "big.bin"];
    let big = items.iter().find(|item| item.place == place).unwrap();
    let mut read = Vec::new();
    stream::read(&files, big, &mut read).await.unwrap();
    assert!(read == content, "content differs");
    assert!(!items.iter().any(|item| item.path.ends_with(b"around")));

    let before = std::fs::read_dir(&here).unwrap().count();
    let denied = Failed::Server(Problem::Denied);
    assert_eq!(get("locked").await.0.unwrap_err(), denied);
    // Cancelled in the middle.
    let cancelled = tokio::time::timeout(std::time::Duration::from_millis(3), get("big.bin")).await;
    assert!(cancelled.is_err(), "too fast to cancel");
    assert_eq!(std::fs::read_dir(&here).unwrap().count(), before);
}

/// Everything below a folder goes, links without their targets, and what cannot go is named.
async fn remove_files(world: &World, connection: &Connection) {
    let home = world.folder.join("server/home/ubuntu");
    for folder in [
        "old/a/b/c",
        "old/d",
        "mixed/deep/locked",
        "mixed/other",
        "kept",
    ] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    for number in 0..300 {
        std::fs::write(home.join(format!("old/a/b/{number}")), "x").unwrap();
    }
    for (name, text) in [
        ("kept/file", "x"),
        ("old/to-kept.@link", "/home/ubuntu/kept"),
        ("old/broken.@link", "/nowhere"),
        ("old/%BF", "x"),
        ("mixed/deep/locked.txt", "x"),
        ("mixed/deep/plain.txt", "x"),
        ("way.@link", "/"),
    ] {
        std::fs::write(home.join(name), text).unwrap();
    }
    let files = Files::open(connection).await.unwrap();
    let delete = async |path: &str| {
        let (folder, name) = files::split(path.as_bytes());
        let list = files.list(folder).await.unwrap();
        let entry = list.iter().find(|entry| entry.name == name).unwrap();
        let progress = Progress::default();
        let result = remove(&files, path.as_bytes(), entry, &progress).await;
        (result, progress.done.into_inner())
    };
    // 300 files, two links, a strange name and five folders.
    assert_eq!(delete("/home/ubuntu/old").await, (Ok(()), 308));
    assert!(!home.join("old").exists());
    assert!(home.join("kept/file").exists(), "followed a link");

    let (result, _) = delete("/home/ubuntu/mixed").await;
    let Err(NotRemoved::Left {
        path,
        problem,
        count,
    }) = result
    else {
        panic!("{result:?}")
    };
    assert_eq!((problem, count), (Problem::Denied, 2));
    assert!(path.starts_with(b"/home/ubuntu/mixed/deep/locked"));
    assert!(!home.join("mixed/deep/plain.txt").exists() && !home.join("mixed/other").exists());

    // Neither directly nor through a link.
    for path in ["/home", "/home/ubuntu", "/home/ubuntu/way/home"] {
        assert_eq!(delete(path).await.0, Err(NotRemoved::Protected), "{path}");
    }
    assert_eq!(delete("/home/ubuntu/way").await.0, Ok(()));
    assert!(home.join("kept/file").exists());
}

/// Every kind of archive is unpacked beside itself. Nothing is replaced, a name is never a command,
/// and what cannot be unpacked leaves nothing behind.
async fn extract_files(world: &World, connection: &Connection) {
    let home = world.folder.join("server/home/ubuntu/pack");
    let bin = world.folder.join("server/bin");
    std::fs::create_dir_all(home.join("in/sub")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(home.join("in/sub/ż.txt"), "content").unwrap();
    std::fs::write(home.join("in/top.txt"), "top").unwrap();
    if cfg!(windows) {
        // The script of the server finds this one, because Git for Windows has no unzip.
        std::fs::write(bin.join("python3"), "#!/bin/sh\nexec python \"$@\"\n").unwrap();
    }
    std::fs::write(
        home.join("make.py"),
        r#"
import bz2, gzip, lzma, tarfile, zipfile
for name, mode in [("a.tar", "w"), ("b.tar.gz", "w:gz"), ("c.TGZ", "w:gz"), ("d.tar.xz", "w:xz"), ("e.tar.bz2", "w:bz2")]:
    with tarfile.open(name, mode) as t: t.add("in/sub", "sub"); t.add("in/top.txt", "top.txt")
with tarfile.open("own.tar.gz", "w:gz") as t: t.add("in", "own")
with zipfile.ZipFile("f.zip", "w") as z: z.write("in/sub/ż.txt", "sub/ż.txt"); z.write("in/top.txt", "top.txt")
z = bytearray(open("f.zip", "rb").read())
at = z.find(b"PK\1\2")
while at >= 0: z[at + 8] |= 1; at = z.find(b"PK\1\2", at + 4)
open("secret.zip", "wb").write(z)
for name, kind in [("g.txt.gz", gzip), ("h.txt.xz", lzma), ("i.txt.bz2", bz2)]:
    with kind.open(name, "wb") as o: o.write(b"content")
good = open("b.tar.gz", "rb").read()
open("cut.tar.gz", "wb").write(good[:len(good) // 2])
open("cut.zip", "wb").write(b"no archive")
for name in ["-rf.tar.gz", "it's; touch pwned; '.tar.gz", "$(touch pwned) `touch pwned`.tar.gz", "a:b & c.tar.gz".replace(":", ""), "sp  ace.tar.gz"]:
    open(name, "wb").write(good)
"#,
    )
    .unwrap();
    let made = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .args(["-X", "utf8", "make.py"])
        .current_dir(&home)
        .status();
    assert!(made.unwrap().success());
    let unpack = async |name: &str| {
        let path = format!("/home/ubuntu/pack/{name}");
        let result = extract(connection, path.as_bytes()).await;
        result.map(|path| {
            let path = String::from_utf8(path).unwrap();
            path.strip_prefix("/home/ubuntu/pack/").unwrap().to_owned()
        })
    };
    let read = |path: String| std::fs::read_to_string(home.join(path)).unwrap();
    for (name, folder) in [
        ("a.tar", "a"),
        ("b.tar.gz", "b"),
        ("b.tar.gz", "b (2)"),
        ("c.TGZ", "c"),
        ("d.tar.xz", "d"),
        ("e.tar.bz2", "e"),
        ("f.zip", "f"),
        ("-rf.tar.gz", "-rf"),
        ("it's; touch pwned; '.tar.gz", "it's; touch pwned; '"),
        (
            "$(touch pwned) `touch pwned`.tar.gz",
            "$(touch pwned) `touch pwned`",
        ),
        ("ab & c.tar.gz", "ab & c"),
        ("sp  ace.tar.gz", "sp  ace"),
    ] {
        assert_eq!(unpack(name).await.as_deref(), Ok(folder), "{name}");
        assert_eq!(read(format!("{folder}/sub/ż.txt")), "content", "{name}");
        assert_eq!(read(format!("{folder}/top.txt")), "top", "{name}");
    }
    // A folder that would only hold one with the same name is left out.
    assert_eq!(unpack("own.tar.gz").await.as_deref(), Ok("own"));
    assert_eq!(read("own/top.txt".into()), "top");
    for (name, file) in [
        ("g.txt.gz", "g.txt"),
        ("g.txt.gz", "g.txt (2)"),
        ("h.txt.xz", "h.txt"),
        ("i.txt.bz2", "i.txt"),
    ] {
        assert_eq!(unpack(name).await.as_deref(), Ok(file), "{name}");
        assert_eq!(read(file.into()), "content", "{name}");
    }

    let before = std::fs::read_dir(&home).unwrap().count();
    assert_eq!(unpack("secret.zip").await, Err(extract::Failure::Password));
    for name in ["cut.tar.gz", "cut.zip"] {
        let failure = unpack(name).await.unwrap_err();
        assert!(matches!(failure, extract::Failure::Other(_)), "{failure:?}");
    }
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), before);
    assert!(!home.join("pwned").exists());
}

/// Files and folders arrive complete, replace nothing and leave nothing behind when they fail or
/// are stopped.
async fn upload_files(world: &World, connection: &Connection) {
    let there = world.folder.join("server/home/ubuntu/inbox");
    let here = world.folder.join("outbox");
    let content: Vec<u8> = (0..3_000_017u32)
        .map(|n| (n.wrapping_mul(n) >> 5) as u8)
        .collect();
    std::fs::create_dir_all(there.join("locked")).unwrap();
    std::fs::create_dir_all(here.join("site/deep/empty")).unwrap();
    for (name, bytes) in [
        ("big.tar.gz", content.as_slice()),
        ("site/deep/żółć.bin", &content),
        ("site/nothing", b""),
    ] {
        std::fs::write(here.join(name), bytes).unwrap();
    }
    let files = Files::open(connection).await.unwrap();
    let send = async |name: &str, to: &str| {
        let progress = Progress::default();
        let to = format!("/home/ubuntu/{to}");
        let result = upload(&files, &here.join(name), to.as_bytes(), 7, &progress).await;
        let done = progress.done.into_inner();
        result.map(|sent| (String::from_utf8(sent.path).unwrap(), sent.skipped, done))
    };
    let size = content.len() as u64;
    for name in ["big.tar.gz", "big (2).tar.gz"] {
        let expected = (format!("/home/ubuntu/inbox/{name}"), 0, size);
        assert_eq!(send("big.tar.gz", "inbox").await, Ok(expected));
        assert!(
            std::fs::read(there.join(name)).unwrap() == content,
            "{name} differs"
        );
    }
    for name in ["site", "site (2)"] {
        let expected = (format!("/home/ubuntu/inbox/{name}"), 0, size);
        assert_eq!(send("site", "inbox").await, Ok(expected));
        assert!(std::fs::read(there.join(name).join("deep/żółć.bin")).unwrap() == content);
        assert!(there.join(name).join("deep/empty").is_dir());
        assert!(there.join(name).join("nothing").is_file());
    }

    let denied = upload::Failure::Server(Problem::Denied);
    assert_eq!(send("big.tar.gz", "inbox/locked").await, Err(denied));
    let missing = send("missing", "inbox").await;
    assert!(matches!(missing, Err(upload::Failure::Unreadable(_))));
    let before = std::fs::read_dir(&there).unwrap().count();
    let stopped =
        tokio::time::timeout(std::time::Duration::from_millis(10), send("site", "inbox")).await;
    assert!(stopped.is_err(), "too fast to stop");
    let draft = upload::draft(&here.join("site"), b"/home/ubuntu/inbox", 7);
    upload::discard(&files, &draft).await.unwrap();
    assert_eq!(std::fs::read_dir(&there).unwrap().count(), before);
}

/// Saving keeps line ends, notices changes of others and needs the right to write.
async fn edit_files(world: &World, connection: &Connection) {
    let home = world.folder.join("server/home/ubuntu/edit");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("it's.txt"), "one\r\ntwo\r\n").unwrap();
    std::fs::write(home.join("binary"), b"a\0b").unwrap();
    std::fs::write(home.join("big"), vec![b'x'; edit::LIMIT as usize + 1]).unwrap();
    let files = Files::open(connection).await.unwrap();
    let open =
        async |name: &str| edit::open(&files, format!("/home/ubuntu/edit/{name}").as_bytes()).await;
    assert_eq!(open("binary").await, Err(edit::NotOpened::NoText));
    assert_eq!(open("big").await, Err(edit::NotOpened::TooBig));
    let long = "żółw\n".repeat(130_000);
    std::fs::write(home.join("long"), &long).unwrap();
    assert!(open("long").await.unwrap().text == long, "content differs");
    let text = open("it's.txt").await.unwrap();
    assert_eq!(text.text, "one\ntwo\n");

    let save = async |name: &str, text: &str, format, version| {
        let path = format!("/home/ubuntu/edit/{name}");
        let bytes = edit::encode(text, format);
        edit::save(connection, path.as_bytes(), &bytes, version, &Rights::User).await
    };
    // Longer than one packet, and with everything a shell could misunderstand.
    let new = format!("$(id) `id` 'x' \\n %s\n{}", "zażółć\n".repeat(20_000));
    let version = save("it's.txt", &new, text.format, Some(&text.version))
        .await
        .unwrap();
    let stored = std::fs::read_to_string(home.join("it's.txt")).unwrap();
    assert_eq!(stored, new.replace('\n', "\r\n"));
    assert_eq!(open("it's.txt").await.unwrap().version, version);

    std::fs::write(home.join("it's.txt"), "of someone else").unwrap();
    let result = save("it's.txt", "mine", text.format, Some(&version)).await;
    assert_eq!(result, Err(NotSaved::Changed));
    save("it's.txt", "", text.format, None).await.unwrap();
    assert_eq!(std::fs::read(home.join("it's.txt")).unwrap(), b"");
    std::fs::remove_file(home.join("it's.txt")).unwrap();
    let result = save("it's.txt", "mine", text.format, Some(&version)).await;
    assert_eq!(result, Err(NotSaved::Changed));
    save("new.txt", "new", text.format, None).await.unwrap();
    assert_eq!(std::fs::read(home.join("new.txt")).unwrap(), b"new");
}

async fn use_terminal(connection: &Connection) {
    let (input, received) = tokio::sync::mpsc::unbounded_channel();
    let shown = std::sync::Mutex::new(Vec::new());
    let size = Size {
        columns: 91,
        lines: 23,
    };
    input.send(Input::Data(b"exit 3\r".to_vec())).ok();
    let ended = terminal::run(connection, size, None, received, |part| {
        shown.lock().unwrap().extend_from_slice(part);
    });
    assert_eq!(ended.await.unwrap(), Some(3));
    let shown = String::from_utf8(shown.into_inner().unwrap()).unwrap();
    assert!(shown.contains("welcome 91x23\r\n"), "{shown:?}");
    // Giving up the input ends it as well.
    let (input, received) = tokio::sync::mpsc::unbounded_channel();
    drop(input);
    let folder = Some(&b"/home/ubuntu"[..]);
    let ended = terminal::run(connection, size, folder, received, |_| {});
    assert_eq!(ended.await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn connecting() {
    let mut world = World::new();
    let host_key = world.key("host", "ed25519", "");
    let port = free_port();
    let mut server = Server {
        name: "Test".into(),
        host: "127.0.0.1".into(),
        port,
        user: "ubuntu".into(),
        key: world.key("ecdsa", "ecdsa", ""),
        ..Default::default()
    };

    // Nothing listens yet.
    assert_eq!(failure(connect(&server, None).await), Failure::Refused);
    world.serve(port, &host_key, &server.key);

    // The key of the server has to be confirmed once.
    let Failure::HostKeyUnknown(shown) = failure(connect(&server, None).await) else {
        panic!("trusted a stranger")
    };
    host_keys::trust(&server.host, port, &shown).unwrap();
    let connection = connect(&server, None).await.unwrap();

    list_files(&world, &connection).await;
    download_files(&world, &connection).await;
    remove_files(&world, &connection).await;
    extract_files(&world, &connection).await;
    upload_files(&world, &connection).await;
    edit_files(&world, &connection).await;
    use_terminal(&connection).await;

    // The end of the connection is noticed.
    world.stop();
    connection.ended().await;

    // Another key of the same server, even of another kind, is a warning and no new server.
    let other_host_key = world.key("other-host", "ecdsa", "");
    world.serve(port, &other_host_key, &server.key);
    let Failure::HostKeyChanged(changed) = failure(connect(&server, None).await) else {
        panic!("missed the change")
    };
    host_keys::trust(&server.host, port, &changed).unwrap();
    assert_eq!(host_keys::known(&server.host, port).len(), 1);
    connect(&server, None).await.unwrap().close().await;

    // What `ssh` knows counts as well, but the file of Inkeeper comes first.
    std::fs::remove_file(world.folder.join("home/known_hosts")).unwrap();
    let public = std::fs::read_to_string(other_host_key.with_added_extension("pub")).unwrap();
    std::fs::write(
        world.folder.join(".ssh/known_hosts"),
        format!("# a note\n[127.0.0.1]:{port} {public}"),
    )
    .unwrap();
    connect(&server, None).await.unwrap().close().await;

    // Keys and users the server does not know.
    let good_key = server.key.clone();
    server.key = world.key("stranger", "ed25519", "");
    assert_eq!(
        failure(connect(&server, None).await),
        Failure::LoginRejected
    );
    server.key = good_key.clone();
    server.user = "root".into();
    assert_eq!(
        failure(connect(&server, None).await),
        Failure::LoginRejected
    );
    server.user = "ubuntu".into();

    // Files that are no keys.
    server.key = world.folder.join("missing");
    assert_eq!(
        failure(connect(&server, None).await),
        Failure::KeyFileMissing
    );
    server.key = good_key.with_added_extension("pub");
    assert!(matches!(
        failure(connect(&server, None).await),
        Failure::KeyFileUnusable(_)
    ));

    // An encrypted RSA key.
    world.stop();
    server.key = world.key("locked", "rsa", "open sesame");
    world.serve(port, &other_host_key, &server.key);
    assert_eq!(
        failure(connect(&server, None).await),
        Failure::PassphraseNeeded
    );
    assert_eq!(
        failure(connect(&server, Some("wrong")).await),
        Failure::PassphraseWrong
    );
    connect(&server, Some("open sesame"))
        .await
        .unwrap()
        .close()
        .await;

    // A name that does not exist. The ending is reserved for this.
    server.host = "server.invalid".into();
    assert_eq!(failure(connect(&server, None).await), Failure::HostNotFound);

    stored_servers(&server);
    found_keys(&world, &good_key);
}

fn stored_servers(server: &Server) {
    let mut servers = Servers::default();
    let first = servers.put(server.clone());
    let second = servers.put(Server {
        name: "Second".into(),
        ..server.clone()
    });
    assert_ne!(first, second);
    servers.put(Server {
        id: first,
        name: "Renamed".into(),
        ..server.clone()
    });
    servers.last = second;
    servers::save(&servers).unwrap();

    let mut loaded = servers::load().unwrap().value;
    assert_eq!(loaded.get(first).unwrap().name, "Renamed");
    assert_eq!(loaded.current().unwrap().name, "Second");
    loaded.remove(second);
    assert_eq!(loaded.current().unwrap().id, first);
}

fn found_keys(world: &World, key: &Path) {
    let ssh = world.folder.join(".ssh");
    std::fs::copy(key, ssh.join("id_ecdsa")).unwrap();
    std::fs::copy(key.with_added_extension("pub"), ssh.join("id_ecdsa.pub")).unwrap();
    assert_eq!(key_files::suggestions(), [ssh.join("id_ecdsa")]);

    let expected = ssh.join("id_ecdsa");
    if cfg!(windows) {
        assert_eq!(key_files::shown_path(&expected), "~\\.ssh\\id_ecdsa");
    } else {
        assert_eq!(key_files::shown_path(&expected), "~/.ssh/id_ecdsa");
        // The rest is about paths of Windows.
        return;
    }
    assert_eq!(key_files::typed_path("~\\.ssh\\id_ecdsa"), expected);
    // The file dialog opens beside the typed key, or beside the usual keys.
    assert_eq!(
        key_files::folder_to_start("~\\id_other"),
        std::env::home_dir()
    );
    for typed_key in ["~\\.ssh", "", "id_ecdsa", "Q:\\missing\\key"] {
        assert_eq!(
            key_files::folder_to_start(typed_key).as_deref(),
            Some(ssh.as_path())
        );
    }
    for typed in [
        "~/.ssh/id_ecdsa",
        "%USERPROFILE%\\.ssh\\id_ecdsa",
        &format!("\"{}\"", expected.display()),
    ] {
        assert_eq!(key_files::typed_path(typed), expected, "{typed}");
    }
}
