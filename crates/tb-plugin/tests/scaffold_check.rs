//! Every scaffold must pass its own `check` (bash and python are always available on macOS dev
//! machines; node is skipped when missing).

use std::time::Duration;
use tb_plugin::{check, scaffold};

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("tb-plugin-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn scaffolds_pass_check() {
    for (lang, bin) in
        [(scaffold::Lang::Bash, "bash"), (scaffold::Lang::Python, "python3"), (scaffold::Lang::Ts, "node")]
    {
        if std::process::Command::new(bin).arg("--version").output().is_err() {
            continue;
        }
        let root = tmp(bin);
        let dir = scaffold::create(&root, "t", lang).unwrap();
        let r = check::run(&dir, Duration::from_secs(3));
        assert!(r.ok, "{bin}:\n{}", r.human());
        assert!(r.renders >= 2, "{bin}: {} renders", r.renders);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn bad_plugin_fails_with_paths() {
    let root = tmp("bad");
    let dir = root.join("bad");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), "name=\"bad\"\ncommand=[\"sh\",\"main.sh\"]\n").unwrap();
    std::fs::write(
        dir.join("main.sh"),
        "read x\necho '{\"type\":\"hello\",\"protocol\":1}'\necho '{\"type\":\"render\",\"view\":{\"type\":\"bar\",\"value\":1}}'\nsleep 3\n",
    )
    .unwrap();
    let r = check::run(&dir, Duration::from_secs(2));
    assert!(!r.ok);
    let msgs = r.checks.iter().find(|c| c.name == "messages").unwrap();
    assert_eq!(msgs.problems[0].path, "$.view.max");
    let _ = std::fs::remove_dir_all(&root);
}
