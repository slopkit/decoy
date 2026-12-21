//! `decoy analytics [on|off]`: the telemetry opt-out, kept per user.

use std::process::Command;

fn decoy(config: &std::path::Path, data: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_decoy"));
    cmd.env("XDG_CONFIG_HOME", config)
        .env("XDG_DATA_HOME", data)
        .env_remove("DO_NOT_TRACK")
        .env_remove("SLOPKIT_ANALYTICS");
    cmd
}

#[test]
fn analytics_off_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let (config, data) = (dir.path().join("config"), dir.path().join("data"));

    let off = decoy(&config, &data)
        .args(["analytics", "off"])
        .output()
        .unwrap();
    assert!(off.status.success());
    assert_eq!(String::from_utf8(off.stdout).unwrap(), "analytics: off\n");
    assert_eq!(
        std::fs::read_to_string(config.join("decoy/analytics.toml")).unwrap(),
        "enabled = false\n"
    );

    let show = decoy(&config, &data).arg("analytics").output().unwrap();
    assert!(show.status.success());
    assert_eq!(String::from_utf8(show.stdout).unwrap(), "analytics: off\n");
    // No command was recorded, so no installation id was created.
    assert!(!data.join("decoy/analytics-install-id").exists());
}

#[test]
fn do_not_track_reports_off_without_writing_config() {
    let dir = tempfile::tempdir().unwrap();
    let (config, data) = (dir.path().join("config"), dir.path().join("data"));
    let show = decoy(&config, &data)
        .env("DO_NOT_TRACK", "1")
        .arg("analytics")
        .output()
        .unwrap();
    assert!(show.status.success());
    let stdout = String::from_utf8(show.stdout).unwrap();
    assert!(stdout.starts_with("analytics: off\n"), "{stdout}");
    assert!(!config.join("decoy/analytics.toml").exists());
}

#[test]
fn analytics_rejects_other_actions() {
    let dir = tempfile::tempdir().unwrap();
    let status = decoy(&dir.path().join("c"), &dir.path().join("d"))
        .args(["analytics", "maybe"])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}
