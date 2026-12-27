//! Connecting to a real SSH server on this computer. Needs `ssh-keygen`, which is part of Windows.

use inkeeper_core::{
    connection::{Connection, Failure, connect},
    files::{self, Files, Problem},
    host_keys, key_files,
    servers::{self, Server, Servers},
    transfer::{Failure as Failed, Progress, download},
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
        let program =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/test-server.exe");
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

    let before = std::fs::read_dir(&here).unwrap().count();
    let denied = Failed::Server(Problem::Denied);
    assert_eq!(get("locked").await.0.unwrap_err(), denied);
    // Cancelled in the middle.
    let cancelled = tokio::time::timeout(std::time::Duration::from_millis(3), get("big.bin")).await;
    assert!(cancelled.is_err(), "too fast to cancel");
    assert_eq!(std::fs::read_dir(&here).unwrap().count(), before);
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
    assert_eq!(key_files::shown_path(&expected), "~\\.ssh\\id_ecdsa");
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
