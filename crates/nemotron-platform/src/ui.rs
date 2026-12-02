//! UI automation abstraction

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum UiError {
    #[error("Element not found: {0}")]
    NotFound(String),

    #[error("Action failed: {0}")]
    ActionFailed(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),
}

impl From<&str> for UiError {
    fn from(s: &str) -> Self {
        UiError::ActionFailed(s.to_string())
    }
}

/// UI element bounds
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Bounds {
    pub fn center(&self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }
}

/// UI element
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiElement {
    pub id: String,
    pub text: Option<String>,
    pub class: Option<String>,
    pub resource_id: Option<String>,
    pub bounds: Bounds,
    pub clickable: bool,
    pub enabled: bool,
    pub children: Vec<UiElement>,
}

/// Platform UI operations
#[async_trait]
pub trait PlatformUi: Send + Sync {
    async fn dump_hierarchy(&self) -> Result<String, UiError>;
    async fn find_element(&self, selector: &UiSelector) -> Result<UiElement, UiError>;
    async fn find_elements(&self, selector: &UiSelector) -> Result<Vec<UiElement>, UiError>;
    async fn tap(&self, x: i32, y: i32) -> Result<(), UiError>;
    async fn swipe(
        &self,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        duration_ms: u32,
    ) -> Result<(), UiError>;
    async fn type_text(&self, text: &str) -> Result<(), UiError>;
    async fn key_event(&self, keycode: i32) -> Result<(), UiError>;
    async fn screenshot(&self, path: &std::path::Path) -> Result<(), UiError>;
    async fn get_screen_size(&self) -> Result<(i32, i32), UiError>;
}

/// UI element selector
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UiSelector {
    pub text: Option<String>,
    pub text_contains: Option<String>,
    pub text_matches: Option<String>, // regex
    pub class: Option<String>,
    pub resource_id: Option<String>,
    pub clickable: Option<bool>,
    pub enabled: Option<bool>,
    pub index: Option<usize>,
}

/// Default implementation - stub for non-Android platforms
#[derive(Default)]
pub struct DefaultUi;

#[async_trait]
impl PlatformUi for DefaultUi {
    async fn dump_hierarchy(&self) -> Result<String, UiError> {
        Err(UiError::ActionFailed(
            "UI automation not available on this platform".to_string(),
        ))
    }

    async fn find_element(&self, _selector: &UiSelector) -> Result<UiElement, UiError> {
        Err(UiError::NotFound("UI automation not available".to_string()))
    }

    async fn find_elements(&self, _selector: &UiSelector) -> Result<Vec<UiElement>, UiError> {
        Ok(Vec::new())
    }

    async fn tap(&self, _x: i32, _y: i32) -> Result<(), UiError> {
        Err(UiError::ActionFailed(
            "UI automation not available".to_string(),
        ))
    }

    async fn swipe(
        &self,
        _x1: i32,
        _y1: i32,
        _x2: i32,
        _y2: i32,
        _duration_ms: u32,
    ) -> Result<(), UiError> {
        Err(UiError::ActionFailed(
            "UI automation not available".to_string(),
        ))
    }

    async fn type_text(&self, _text: &str) -> Result<(), UiError> {
        Err(UiError::ActionFailed(
            "UI automation not available".to_string(),
        ))
    }

    async fn key_event(&self, _keycode: i32) -> Result<(), UiError> {
        Err(UiError::ActionFailed(
            "UI automation not available".to_string(),
        ))
    }

    async fn screenshot(&self, _path: &std::path::Path) -> Result<(), UiError> {
        Err(UiError::ActionFailed(
            "Screenshot not available".to_string(),
        ))
    }

    async fn get_screen_size(&self) -> Result<(i32, i32), UiError> {
        Err(UiError::ActionFailed(
            "Screen size not available".to_string(),
        ))
    }
}

/// Get platform-appropriate UI handler
pub fn platform_ui() -> Box<dyn PlatformUi> {
    #[cfg(target_os = "android")]
    {
        // Shell based backend: works from Termux without JNI/Shizuku.
        // Use `AndroidUi` directly when a JavaVM/Shizuku handle is available.
        Box::new(crate::android::ShellUi::new())
    }

    #[cfg(not(target_os = "android"))]
    {
        Box::new(DefaultUi)
    }
}
