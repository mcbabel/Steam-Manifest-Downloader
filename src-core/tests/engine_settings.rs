use smd_core::services::embedded_tools;
use smd_core::services::settings::{load_settings, save_settings, Settings};
use tokio::fs;

#[tokio::test]
async fn legacy_engine_selection_respects_the_build() {
    let dir = std::env::temp_dir().join(format!("smd-engine-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).await.unwrap();
    let settings = Settings {
        use_native_downloader: false,
        ..Settings::default()
    };
    fs::write(
        dir.join("settings.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .await
    .unwrap();
    let loaded = load_settings(&dir).await;
    save_settings(&dir, &settings).await.unwrap();
    let saved: Settings =
        serde_json::from_slice(&fs::read(dir.join("settings.json")).await.unwrap()).unwrap();
    fs::remove_dir_all(&dir).await.unwrap();

    let native_only = !cfg!(all(
        feature = "embedded-ddm",
        any(windows, target_os = "linux")
    ));
    assert_eq!(native_only, !embedded_tools::AVAILABLE);
    assert_eq!(loaded.use_native_downloader, native_only);
    assert_eq!(saved.use_native_downloader, native_only);
    assert!(Settings::default().use_native_downloader);
}
