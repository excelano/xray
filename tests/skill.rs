// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

//! `--install-skill` and `--uninstall-skill`, run against a scratch home. The
//! installed skill's stamp and `-V` have to name the same revision, or the stamp
//! would call a current skill stale.

use std::path::PathBuf;
use std::process::Command;

fn run(args: &[&str], home: &PathBuf) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_xray"))
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{args:?} failed");
    String::from_utf8(out.stdout).unwrap()
}

fn scratch_home(name: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("xray-skill-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    home
}

#[test]
fn the_stamp_names_the_revision_version_prints() {
    let home = scratch_home("stamp");

    let version = run(&["-V"], &home);
    let revision = version
        .trim()
        .strip_suffix(')')
        .and_then(|v| v.rsplit_once("(skill "))
        .map(|(_, r)| r.to_string())
        .unwrap_or_else(|| panic!("no skill revision in {version:?}"));
    assert_eq!(revision.len(), 8, "{version:?}");

    run(&["--install-skill"], &home);
    let skill = std::fs::read_to_string(home.join(".claude/skills/xray/SKILL.md")).unwrap();
    assert!(
        skill.contains(&format!("> This skill is revision {revision}.")),
        "the stamp does not match {version:?}"
    );
    assert!(run(&["--install-skill"], &home).contains("already current"));

    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn uninstall_removes_this_skill_and_nothing_beside_it() {
    let home = scratch_home("uninstall");
    let skills = home.join(".claude/skills");
    let neighbor = skills.join("other/SKILL.md");
    std::fs::create_dir_all(neighbor.parent().unwrap()).unwrap();
    std::fs::write(&neighbor, "other").unwrap();

    run(&["--install-skill"], &home);
    assert!(skills.join("xray/SKILL.md").exists());
    assert!(run(&["--uninstall-skill"], &home).contains("removed the skill"));
    assert!(!skills.join("xray").exists());
    assert_eq!(std::fs::read_to_string(&neighbor).unwrap(), "other");
    assert!(run(&["--uninstall-skill"], &home).contains("no skill installed"));

    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn reinstalling_over_a_changed_skill_restores_it() {
    let home = scratch_home("update");
    let skill = home.join(".claude/skills/xray/SKILL.md");
    run(&["--install-skill"], &home);
    let current = std::fs::read_to_string(&skill).unwrap();

    std::fs::write(&skill, "stale").unwrap();
    assert!(run(&["--install-skill"], &home).contains("updated skill"));
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), current);

    std::fs::remove_dir_all(&home).unwrap();
}

#[cfg(unix)]
#[test]
fn a_linked_skill_is_never_written_through_and_uninstall_drops_only_the_link() {
    let home = scratch_home("link");
    let source = home.join("source");
    let skills = home.join(".claude/skills");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(source.join("SKILL.md"), "working tree").unwrap();
    let link = skills.join("xray");
    std::os::unix::fs::symlink(&source, &link).unwrap();
    let source_is_untouched =
        || std::fs::read_to_string(source.join("SKILL.md")).unwrap() == "working tree";

    assert!(run(&["--install-skill"], &home).contains("leaving it alone"));
    assert_eq!(std::fs::read_link(&link).unwrap(), source);
    assert!(source_is_untouched());

    assert!(run(&["--uninstall-skill"], &home).contains("removed the symlink"));
    assert!(std::fs::symlink_metadata(&link).is_err());
    assert!(source_is_untouched());

    std::fs::remove_dir_all(&home).unwrap();
}
