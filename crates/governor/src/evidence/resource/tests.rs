use super::*;
use std::{os::unix::process::ExitStatusExt, process::Command};

fn stop_writer() -> ! {
    unsafe {
        libc::raise(libc::SIGKILL);
    }
    unreachable!("SIGKILL did not terminate the test worker")
}

fn args(root: &Path) -> Store {
    Store {
        dir: root.join("private"),
        owner_key: root.join("owner"),
    }
}

// Only in the cargo test binary. Stop the writer process on either side
// of the actual Locked::update durable transaction, with no response.
#[test]
fn crash_worker() {
    let Some(root) = std::env::var_os("KORG_TEST_CRASH_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let locked = args(&root).lock().unwrap();
    let req = read_json(&root.join("request")).unwrap();
    locked
        .update(|s, k| {
            s.append(req, 10, k)?;
            if std::env::var("KORG_TEST_CRASH_CUT").unwrap() == "before" {
                stop_writer()
            }
            Ok(())
        })
        .unwrap();
    stop_writer()
}

#[test]
fn process_crash_cutpoints_and_signed_corruption() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("private")).unwrap();
    fs::set_permissions(root.join("private"), fs::Permissions::from_mode(0o700)).unwrap();
    let owner = SigningKey::from_bytes(&[1; 32]);
    let holder = SigningKey::from_bytes(&[2; 32]);
    persist(&root.join("owner"), &owner.to_bytes(), false).unwrap();
    let policy = Policy {
        operation: "append".into(),
        maximum: 1,
        expires_unix: 11,
    };
    let grant = Signed::new(
        Grant {
            run_id: Uuid::new_v4(),
            grant_id: Uuid::new_v4(),
            resource: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            owner: pubkey(&owner),
            holder: pubkey(&holder),
            governor_policy: GENESIS.into(),
            policy_digest: digest("korg/resource/policy/v1", &policy).unwrap(),
            policy,
        },
        &owner,
        GRANT,
    )
    .unwrap();
    let intent = Intent {
        request_id: Uuid::new_v4(),
        grant: grant_id(&grant).unwrap(),
        operation: "append".into(),
        value: 9,
    };
    let req = Signed::new(intent.clone(), &holder, INTENT).unwrap();
    persist(
        &root.join("request"),
        &serde_json::to_vec(&req).unwrap(),
        false,
    )
    .unwrap();
    let empty = Snapshot {
        object: Body {
            grant,
            item: None,
            receipt: None,
            consumed: 0,
            revoked_at: None,
        },
        closure: None,
    };
    args(root)
        .lock()
        .unwrap()
        .save(empty.clone(), false)
        .unwrap();
    for (field, mut bad) in [("operation", intent.clone()), ("scope", intent.clone())] {
        if field == "scope" {
            bad.grant = GENESIS.into()
        } else {
            bad.operation = "erase".into()
        }
        let signed = Signed::new(bad, &holder, INTENT).unwrap();
        assert!(empty.clone().append(signed, 10, &owner).is_err());
    }
    // Exercise the new-effect guard even when the on-disk validator was bypassed.
    for consumed in 1..=u8::MAX {
        let mut unavailable = empty.clone();
        unavailable.object.consumed = consumed;
        let prior = unavailable.clone();
        assert_eq!(
            unavailable
                .append(req.clone(), 10, &owner)
                .unwrap_err()
                .to_string(),
            "grant unavailable"
        );
        assert_eq!(unavailable, prior);
    }
    assert!(empty.clone().append(req.clone(), 11, &owner).is_err());
    for (cut, count) in [("before", 0), ("after", 1)] {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "evidence::resource::tests::crash_worker"])
            .env("KORG_TEST_CRASH_ROOT", root)
            .env("KORG_TEST_CRASH_CUT", cut)
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert_eq!(
            args(root)
                .lock()
                .unwrap()
                .read()
                .unwrap()
                .body
                .object
                .consumed,
            count
        );
    }
    let locked = args(root).lock().unwrap();
    let original = locked.read().unwrap().body;
    let recovered = locked.update(|s, k| s.append(req, 11, k)).unwrap();
    assert_eq!(Some(recovered), original.object.receipt);
    let mut orphan = original.clone();
    orphan.object.receipt = None;
    let mut forbidden = original.clone();
    forbidden.object.revoked_at = Some(0);
    for bad in [orphan, forbidden] {
        let signed = Signed::new(bad, &owner, INVENTORY).unwrap();
        persist(&locked.path, &serde_json::to_vec(&signed).unwrap(), true).unwrap();
        assert!(
            locked.read().is_err(),
            "a genuine signature cannot repair contradictory state"
        );
    }
}
