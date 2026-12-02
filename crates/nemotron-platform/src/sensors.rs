//! Sensors abstraction

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum SensorError {
    #[error("Sensor not available: {0}")]
    NotAvailable(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Reading failed: {0}")]
    ReadingFailed(String),
}

/// Sensor types
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SensorType {
    Accelerometer,
    Gyroscope,
    Magnetometer,
    Light,
    Proximity,
    Pressure,
    Temperature,
    Humidity,
    StepCounter,
    StepDetector,
    SignificantMotion,
    RotationVector,
    GameRotationVector,
    GeomagneticRotationVector,
}

/// Sensor reading
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorReading {
    pub sensor: SensorType,
    pub timestamp: i64,   // nanoseconds since boot
    pub values: Vec<f32>, // x, y, z or single value
    pub accuracy: Option<i32>,
}

/// Sensor configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorConfig {
    pub sensor: SensorType,
    pub rate_hz: f32,
    pub max_batch_latency_ms: Option<u32>,
}

/// Platform sensor operations
#[async_trait]
pub trait PlatformSensors: Send + Sync {
    async fn list_sensors(&self) -> Result<Vec<SensorType>, SensorError>;
    async fn start(&self, config: SensorConfig) -> Result<(), SensorError>;
    async fn stop(&self, sensor: SensorType) -> Result<(), SensorError>;
    async fn read(&self, sensor: SensorType) -> Result<SensorReading, SensorError>;
    async fn subscribe(
        &self,
        sensor: SensorType,
    ) -> Result<tokio::sync::mpsc::Receiver<SensorReading>, SensorError>;
}

/// Default implementation - stub for platforms without sensor support
#[derive(Default)]
pub struct DefaultSensors;

#[async_trait]
impl PlatformSensors for DefaultSensors {
    async fn list_sensors(&self) -> Result<Vec<SensorType>, SensorError> {
        Ok(Vec::new())
    }

    async fn start(&self, _config: SensorConfig) -> Result<(), SensorError> {
        Err(SensorError::NotAvailable(
            "Sensors not available on this platform".to_string(),
        ))
    }

    async fn stop(&self, _sensor: SensorType) -> Result<(), SensorError> {
        Ok(())
    }

    async fn read(&self, _sensor: SensorType) -> Result<SensorReading, SensorError> {
        Err(SensorError::NotAvailable(
            "Sensors not available".to_string(),
        ))
    }

    async fn subscribe(
        &self,
        _sensor: SensorType,
    ) -> Result<tokio::sync::mpsc::Receiver<SensorReading>, SensorError> {
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        drop(tx); // Close immediately
        Ok(rx)
    }
}

/// Get platform-appropriate sensors handler
pub fn platform_sensors() -> Box<dyn PlatformSensors> {
    #[cfg(target_os = "android")]
    {
        // Shell based backend (termux-sensor / rish / dumpsys).
        Box::new(crate::android::AndroidSensors::without_vm())
    }

    #[cfg(not(target_os = "android"))]
    {
        Box::new(DefaultSensors)
    }
}

impl From<&str> for SensorError {
    fn from(s: &str) -> Self {
        SensorError::ReadingFailed(s.to_string())
    }
}
