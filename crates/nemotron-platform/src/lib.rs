//! Nemotron Platform - Cross-platform abstractions

pub mod android;
pub mod fs;
pub mod network;
pub mod process;
pub mod sensors;
pub mod ui;

#[cfg(target_os = "android")]
pub use android::{
    AndroidFs, AndroidPlatform, AndroidProcess, AndroidSensors, AndroidUi, Shizuku,
    init_android_platform,
};
pub use fs::{FsError, PlatformFs, platform_fs};
pub use network::{NetworkError, PlatformNetwork, platform_network};
pub use process::{PlatformProcess, ProcessError, platform_process};
pub use sensors::{
    PlatformSensors, SensorConfig, SensorError, SensorReading, SensorType, platform_sensors,
};
pub use ui::{PlatformUi, UiElement, UiError, UiSelector, platform_ui};
