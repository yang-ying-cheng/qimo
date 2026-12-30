use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;
use std::fs;
use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri_plugin_updater::UpdaterExt;

// Disposable signer. Payload is a tar.gz containing only Fixture.app/Contents/MacOS/qimo
// with the three bytes "new". No key material from the installed app is used.
const PUBLIC: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDMyNThGODEwM0U2RDZEQzUKUldURmJXMCtFUGhZTW5RMWVhWnpUUnBDVmhtSUFmdnJNQzgrTGtNRjhmaDk2dFRrUDY2bmFISFQK";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVURmJXMCtFUGhZTWdxazJycVpKamhhWm51MlB2RTkzRDlNcFdVOGU4Qzg5YzRiMytndS9vc1RDTkF2Y09jMWJsT2ZacFdhWW9ERzVXd0ZEWE42R3RSOGJtYW9XUlR5NWc4PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NjE1MjAwCWZpbGU6Zml4dHVyZS50YXIuZ3oJdmVyc2lvbjo5LjguNwp6SVA2a3Y0NmVwMXhoVXI1ekFKVGl2bjFtWTNBYjNuNStOdjF6Y0VUQXZDMVgvMmN2SXlVeHYvRmEydmxGKzZrMUpDek11S2EvaDNKRUNqaUx1bEhCUT09Cg==";
const PAYLOAD: &str = "H4sIAAAAAAAC/+3NQQ6CMBSE4XcUT2DRFj2ACTvighM0posuLBVK4Pi+uDKsjQnh/zYzmc00cSnTEI4+Z3PrUwmpjKb1j3tnXvHZyy9U6uLcJ9U6lf3qup9sfT3LoZI/mMbiB72XfUphFgAAAAAAAAAAAAAAAADA9rwBLhjGqwAoAAA=";

#[test]
fn only_a_newer_signed_bundle_can_replace_the_test_app() {
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join("Fixture.app/Contents/MacOS/qimo");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, b"old").unwrap();
    let library = root.path().join("notes.db");
    fs::write(&library, b"unchanged").unwrap();

    let config: serde_json::Value =
        serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let mut context = mock_context(noop_assets());
    let plugin = &config["plugins"]["updater"];
    assert_eq!(plugin["endpoints"][0], LATEST);
    assert_eq!(plugin["requireSignedVersion"], true);
    context
        .config_mut()
        .plugins
        .0
        .insert("updater".into(), plugin.clone());
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().pubkey(PUBLIC).build())
        .build(context)
        .unwrap();
    let updater = app
        .updater_builder()
        .target(TARGET)
        .executable_path(&exe)
        .build()
        .unwrap();
    let bytes = STANDARD.decode(PAYLOAD).unwrap();
    let restore = |version: &str| {
        updater
            .restore_update(json!({
                "version": version,
                "notes": "演示更新",
                "platforms": { (TARGET): {
                    "url": format!("{REPO}/download/v{version}/Qimo-{version}-macOS-arm64.app.tar.gz"),
                    "signature": SIGNATURE, "size": bytes.len()
                }},
            }))
            .unwrap()
    };
    assert!(restore("0.1.0").is_none());
    assert!(restore("0.0.9").is_none());
    assert!(Offer::new(restore("9.8.7-beta.1").unwrap()).is_err());
    assert!(restore("10.0.0").unwrap().install(&bytes).is_err());
    let offer = Offer::new(restore("9.8.7").unwrap()).unwrap();
    assert_eq!(offer.info.notes, "演示更新");
    assert!(offer.update.install(&bytes[1..]).is_err());
    assert_eq!(fs::read(&exe).unwrap(), b"old");
    offer.update.verify(&bytes).unwrap();
    offer.update.install(&bytes).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), b"new");
    assert_eq!(fs::read(&library).unwrap(), b"unchanged");
}

#[test]
fn rejects_untrusted_sources_oversized_packages_and_unbundled_executables() {
    let url = format!("{REPO}/download/v1.2.3/Qimo-1.2.3-macOS-arm64.app.tar.gz");
    let good = url.parse().unwrap();
    assert!(network::validate("1.2.3", &good, 42).is_ok());
    for invalid in [
        url.replace("https:", "http:"),
        url.replace("qimo/", "other/"),
        format!("{url}?other"),
    ] {
        assert!(network::validate("1.2.3", &invalid.parse().unwrap(), 42).is_err());
    }
    assert!(network::validate("1.2.4", &good, 42).is_err());
    assert!(network::validate("1.2.3", &good, 0).is_err());
    assert!(network::validate("1.2.3", &good, 64 * 1024 * 1024 + 1).is_err());
    assert!(bundle(Path::new("/tmp/target/release/qimo")).is_err());
    assert!(bundle(Path::new("/tmp/other/Contents/MacOS/qimo")).is_err());
    assert!(bundle(Path::new(
        "/tmp/AppTranslocation/栖墨.app/Contents/MacOS/qimo"
    ))
    .is_err());
    assert_eq!(
        bundle(Path::new("/Applications/栖墨.app/Contents/MacOS/qimo")).unwrap(),
        Path::new("/Applications/栖墨.app")
    );
}

#[test]
fn installer_cannot_race_a_writer() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open(&root.path().join("fixture.db")).unwrap();
    db.write_blocking(|_| {
        assert!(db
            .while_writes_paused(|| panic!("writer is active"))
            .is_err());
        Ok(())
    })
    .unwrap();
    db.while_writes_paused(|| Ok(())).unwrap();
}
