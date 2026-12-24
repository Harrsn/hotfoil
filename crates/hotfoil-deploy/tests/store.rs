//! The release store, also when it is killed in the middle of something.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::panic, clippy::unwrap_used)]

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use hotfoil_deploy::{Hash, Manifest, ReleaseId, Retention, Store, StoreError};

const KEEP: Retention = Retention {
    releases: 3,
    previews: Duration::from_secs(1000),
};

fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("store")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

/// A release with a file for each text.
fn manifest(texts: &[String]) -> Manifest {
    let files: serde_json::Map<_, _> = texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let file = serde_json::json!({
                "hash": Hash::of(text.as_bytes()).to_string(),
                "size": text.len(),
            });
            (format!("/{i}"), file)
        })
        .collect();
    let json = serde_json::json!({ "files": files }).to_string();
    Manifest::from_json(json.as_bytes()).unwrap()
}

/// Uploads what is missing, the way a client would.
fn upload(store: &Store, texts: &[String]) -> Manifest {
    let manifest = manifest(texts);
    for hash in store.missing(&manifest).unwrap() {
        let text = texts.iter().find(|t| Hash::of(t.as_bytes()) == hash);
        let mut upload = store.upload(hash).unwrap();
        for part in text.unwrap().as_bytes().chunks(3) {
            upload.write(part).unwrap();
        }
        upload.finish().unwrap();
    }
    manifest
}

fn deploy(store: &Store, texts: &[String]) -> ReleaseId {
    let manifest = upload(store, texts);
    store.commit(&manifest, "test", KEEP).unwrap()
}

fn texts(all: &[&str]) -> Vec<String> {
    all.iter().map(|text| (*text).to_owned()).collect()
}

/// Everything that a release refers to is there and undamaged.
fn verify(store: &Store) {
    let releases = store.releases().unwrap();
    let ids: HashSet<_> = releases.iter().map(|r| r.id.clone()).collect();
    if let Some(current) = store.current().unwrap() {
        assert!(ids.contains(&current));
    }
    for preview in store.previews().unwrap() {
        assert!(ids.contains(&preview.release));
    }
    for id in ids {
        for (_, file) in store.manifest(&id).unwrap().files() {
            let bytes = fs::read(store.blob(file.hash)).unwrap();
            assert_eq!(
                (Hash::of(&bytes), bytes.len() as u64),
                (file.hash, file.size)
            );
        }
    }
}

fn files_in(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_in(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn deploys_and_rolls_back() {
    let store = Store::open(directory("deploys")).unwrap();
    assert_eq!(store.current().unwrap(), None);
    assert!(matches!(store.roll_back(None), Err(StoreError::NoRelease)));

    let one = deploy(&store, &texts(&["a", "b"]));
    let two = deploy(&store, &texts(&["a", "c"]));
    assert!(two > one);
    assert_eq!(store.current().unwrap(), Some(two.clone()));
    // The same again is not a new release.
    assert_eq!(deploy(&store, &texts(&["a", "c"])), two);

    assert_eq!(store.roll_back(None).unwrap(), one);
    assert!(matches!(store.roll_back(None), Err(StoreError::NoRelease)));
    assert_eq!(store.current().unwrap(), Some(one.clone()));
    assert_eq!(store.roll_back(Some(&two)).unwrap(), two);
    let unknown = "00000099-00000000".parse().unwrap();
    assert!(matches!(
        store.roll_back(Some(&unknown)),
        Err(StoreError::NoRelease)
    ));

    let releases = store.releases().unwrap();
    let shown: Vec<_> = releases.iter().map(|r| (&r.id, r.is_current)).collect();
    assert_eq!(shown, [(&two, true), (&one, false)]);
    assert_eq!(releases[0].by, "test");
}

#[test]
fn nothing_incomplete_goes_live() {
    let root = directory("incomplete");
    let store = Store::open(root.clone()).unwrap();
    let one = deploy(&store, &texts(&["a"]));
    let wanted = manifest(&texts(&["a", "b"]));
    let missing = vec![Hash::of(b"b")];
    assert_eq!(store.missing(&wanted).unwrap(), missing);
    match store.commit(&wanted, "test", KEEP) {
        Err(StoreError::Missing(hashes)) => assert_eq!(hashes, missing),
        other => panic!("{other:?}"),
    }
    let mut wrong = store.upload(Hash::of(b"b")).unwrap();
    wrong.write(b"B").unwrap();
    assert!(matches!(wrong.finish(), Err(StoreError::WrongHash)));
    // Given up in the middle.
    drop(store.upload(Hash::of(b"b")).unwrap());
    assert_eq!(store.missing(&wanted).unwrap(), missing);
    assert_eq!(store.current().unwrap(), Some(one));
    assert_eq!(files_in(&root.join("tmp")).len(), 0);
}

#[test]
fn many_quick_deploys_remove_nothing_yet() {
    let store = Store::open(directory("quick")).unwrap();
    for n in 0..10 {
        deploy(&store, &[format!("{n}")]);
    }
    assert_eq!(store.releases().unwrap().len(), 10);
}

#[test]
fn previews_are_kept_apart() {
    let store = Store::open(directory("previews")).unwrap();
    let live = deploy(&store, &texts(&["live"]));
    let token = "0123456789abcdef0123456789abcdef";
    let next = upload(&store, &texts(&["next"]));
    let preview = store.preview(&next, "test", token, KEEP).unwrap();
    assert_eq!(store.previews().unwrap(), std::slice::from_ref(&preview));
    assert_eq!(store.current().unwrap(), Some(live));
    // A preview is not something to roll back to, unless asked for by name.
    let after = deploy(&store, &texts(&["after"]));
    assert_ne!(store.roll_back(None).unwrap(), preview.release);
    store.roll_back(Some(&after)).unwrap();
    for bad in ["", "../../current", &token.to_uppercase()] {
        assert!(store.preview(&next, "test", bad, KEEP).is_err());
    }
}

/// A small generator, so that a failure can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

/// Garbage collection never removes what a kept release needs, and removes
/// everything else.
#[test]
fn collects_exactly_the_garbage() {
    for seed in 1..=12 {
        let mut random = Random(0x9e37_79b9_7f4a_7c15 ^ seed);
        let root = directory(&format!("garbage-{seed}"));
        let store = Store::open(root.clone()).unwrap();
        for step in 0..40 {
            let texts: Vec<_> = (0..=random.below(5))
                .map(|_| format!("text {}", random.below(12)))
                .collect();
            match random.below(6) {
                0 => {
                    let _ = store.roll_back(None);
                }
                1 => {
                    let releases = store.releases().unwrap();
                    if !releases.is_empty() {
                        let n = random.below(releases.len() as u64) as usize;
                        store.roll_back(Some(&releases[n].id)).unwrap();
                    }
                }
                2 => {
                    let next = upload(&store, &texts);
                    let token = format!("{:032x}", random.below(4));
                    store.preview(&next, "test", &token, KEEP).unwrap();
                }
                _ => {
                    // As if everything had been there for days.
                    let long_ago = SystemTime::now() - Duration::from_secs(9 * 24 * 60 * 60);
                    for path in files_in(&root.join("blobs"))
                        .into_iter()
                        .chain(files_in(&root.join("previews")).into_iter().take(1))
                        .chain(files_in(&root.join("releases")))
                    {
                        let file = fs::File::options().append(true).open(&path).unwrap();
                        file.set_modified(long_ago).unwrap();
                    }
                    let before = store.current().unwrap();
                    if Some(deploy(&store, &texts)) != before {
                        let kept = store.releases().unwrap();
                        let previews: HashSet<_> = store
                            .previews()
                            .unwrap()
                            .into_iter()
                            .map(|p| p.release)
                            .collect();
                        let deployed = kept.iter().filter(|r| !previews.contains(&r.id));
                        assert!(deployed.count() <= KEEP.releases + 1);
                        let used: HashSet<_> = kept
                            .iter()
                            .flat_map(|r| {
                                let manifest = store.manifest(&r.id).unwrap();
                                let hashes = manifest.files().map(|(_, f)| f.hash);
                                hashes.collect::<Vec<_>>()
                            })
                            .collect();
                        let blobs = files_in(&root.join("blobs")).len();
                        assert_eq!(blobs, used.len(), "seed {seed}, step {step}");
                    }
                }
            }
            verify(&store);
        }
    }
}

/// Runs only as a child of the test below.
#[test]
fn child_that_deploys_until_it_is_killed() {
    let Ok(root) = std::env::var("HOTFOIL_STORE_TO_KILL") else {
        return;
    };
    let store = Store::open(root.into()).unwrap();
    let start = std::process::id();
    for n in 0.. {
        let texts: Vec<_> = (0..6).map(|i| format!("{start} {n} {i}")).collect();
        deploy(&store, &texts);
        if n % 5 == 4 {
            let _ = store.roll_back(None);
        }
    }
}

#[test]
fn being_killed_at_any_step_leaves_a_valid_store() {
    let root = directory("killed");
    let store = Store::open(root.clone()).unwrap();
    deploy(&store, &texts(&["first"]));
    let mut random = Random(42);
    let mut deployed = 0;
    for _ in 0..40 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["child_that_deploys_until_it_is_killed", "--exact"])
            .env("HOTFOIL_STORE_TO_KILL", &root)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_micros(10_000 + random.below(60_000)));
        child.kill().unwrap();
        child.wait().unwrap();

        verify(&store);
        let before = store.current().unwrap().unwrap();
        deployed = deployed.max(before.to_string()[..8].parse::<u32>().unwrap());
        // The next deploy works as if nothing had happened.
        deploy(&store, &texts(&["again", &before.to_string()]));
        verify(&store);
    }
    // Otherwise this would have killed only children that were starting.
    assert!(deployed > 80, "{deployed}");
}
