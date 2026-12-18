use serde_json::json;
use std::{fs, process::Command};

#[test]
fn consent_requires_explicit_scope_and_current_decision() {
    let tmp = tempfile::tempdir().unwrap();
    let key = tmp.path().join("key");
    let cmd = |op: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_omni"));
        c.env("OMNI_KEY_FILE", &key)
            .arg("--home")
            .arg(tmp.path().join("home"))
            .arg(op);
        c
    };
    assert!(cmd("init").status().unwrap().success());
    assert!(cmd("keygen").arg(&key).status().unwrap().success());
    assert!(
        cmd("pair")
            .args(["d", "--library", "demo", "--token-file"])
            .arg(tmp.path().join("token"))
            .status()
            .unwrap()
            .success()
    );
    let file = tmp.path().join("decision.json");
    let apply = |event: &serde_json::Value| {
        fs::write(&file, event.to_string()).unwrap();
        cmd("consent").arg(&file).output().unwrap().status.success()
    };
    let status = || {
        let output = cmd("consent-status")
            .args(["--library", "demo", "p"])
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    assert_eq!(status()["allowed"], false);
    let mut event =
        json!({"library":"demo","participant":"p","decision":"allow","evidence":"receipt-1"});
    assert!(!apply(&event));
    event["scope"] = json!("voice_profile_and_matching");
    assert!(apply(&event));
    assert_eq!(status()["allowed"], true);
    event["decision"] = json!("withdraw");
    event["evidence"] = json!("receipt-2");
    assert!(apply(&event));
    let revoked = status();
    assert_eq!(revoked["allowed"], false);
    event["decision"] = json!("allow");
    event["evidence"] = json!("receipt-3");
    assert!(!apply(&event));
    event["previous"] = revoked["id"].clone();
    assert!(apply(&event));
    assert_eq!(status()["allowed"], true);
}
