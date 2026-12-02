//! Android platform implementation with Shizuku integration

use crate::fs::{FsError, PlatformFs};
use crate::process::{PlatformProcess, ProcessError, ProcessOutput};
use crate::sensors::{PlatformSensors, SensorConfig, SensorError, SensorReading, SensorType};
use crate::ui::{PlatformUi, UiElement, UiError, UiSelector};
use anyhow::{Context, Result};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose};
use jni::JNIEnv;
use jni::objects::{JObject, JValue};
use std::collections::HashMap;
use std::fs::Metadata;
use std::path::Path;
use std::sync::Arc;

/// Android platform wrapper
pub struct AndroidPlatform {
    vm: Arc<jni::JavaVM>,
}

impl AndroidPlatform {
    pub fn new(vm: Arc<jni::JavaVM>) -> Self {
        Self { vm }
    }

    pub fn attach(&self) -> Result<JNIEnv<'_>> {
        self.vm.get_env().context("Get JNI env")
    }

    pub async fn run_on_main<F, R>(&self, f: F) -> Result<R>
    where
        F: FnOnce(&mut JNIEnv) -> Result<R> + Send + 'static,
        R: Send + 'static,
    {
        // For simplicity, run on current thread
        let mut env = self.attach()?;
        f(&mut env)
    }
}

/// Shizuku helper for privileged operations
pub struct Shizuku {
    vm: Arc<jni::JavaVM>,
}

impl Shizuku {
    pub fn new(vm: Arc<jni::JavaVM>) -> Self {
        Self { vm }
    }

    /// Execute a shell command via Shizuku
    pub async fn exec(&self, command: &str) -> Result<ProcessOutput> {
        let vm = self.vm.clone();
        let cmd = command.to_string();

        tokio::task::spawn_blocking(move || {
            let mut env = vm.attach_current_thread().context("Attach thread")?;

            // Call rish via Runtime.exec
            let runtime = env
                .find_class("java/lang/Runtime")
                .context("Find Runtime class")?;

            // Get Runtime object using call_static_method with name/sig/args
            let runtime_obj = env
                .call_static_method(runtime, "getRuntime", "()Ljava/lang/Runtime;", &[])
                .context("Call getRuntime")?
                .l()
                .context("Get runtime object")?;

            let cmd_string = env.new_string(&cmd).context("New string")?;
            let process = env
                .call_method(
                    runtime_obj,
                    "exec",
                    "(Ljava/lang/String;)Ljava/lang/Process;",
                    &[JValue::Object(&cmd_string.into())],
                )
                .context("Execute command")?
                .l()
                .context("Get process object")?;

            // Wait for completion
            let exit_code = env
                .call_method(&process, "waitFor", "()I", &[])
                .context("Wait for process")?
                .i()?;

            // Read stdout/stderr
            let input_stream = env
                .call_method(&process, "getInputStream", "()Ljava/io/InputStream;", &[])
                .context("Get input stream")?
                .l()?;

            let error_stream = env
                .call_method(&process, "getErrorStream", "()Ljava/io/InputStream;", &[])
                .context("Get error stream")?
                .l()?;

            let stdout = read_stream(&mut env, input_stream)?;
            let stderr = read_stream(&mut env, error_stream)?;

            Ok(ProcessOutput {
                stdout,
                stderr,
                exit_code: Some(exit_code),
            })
        })
        .await?
    }

    /// Execute a command and get output as string
    pub async fn exec_output(&self, command: &str) -> Result<String> {
        let output = self.exec(command).await?;
        if output.exit_code == Some(0) {
            Ok(output.stdout)
        } else {
            anyhow::bail!(
                "Command failed (exit {}): {}",
                output.exit_code.unwrap_or(-1),
                output.stderr
            )
        }
    }
}

fn read_stream(env: &mut JNIEnv, stream: JObject) -> Result<String> {
    let buffered_reader_class = env.find_class("java/io/BufferedReader")?;
    let input_stream_reader_class = env.find_class("java/io/InputStreamReader")?;

    let isr = env
        .new_object(
            input_stream_reader_class,
            "(Ljava/io/InputStream;)V",
            &[JValue::Object(&stream)],
        )
        .context("Create InputStreamReader")?;

    let br = env
        .new_object(
            buffered_reader_class,
            "(Ljava/io/Reader;)V",
            &[JValue::Object(&isr)],
        )
        .context("Create BufferedReader")?;

    let mut result = String::new();

    loop {
        let line = env
            .call_method(&br, "readLine", "()Ljava/lang/String;", &[])
            .context("Read line")?
            .l()
            .context("Get line object")?;
        if line.is_null() {
            break;
        }
        let line_str: String = env.get_string(&line.into())?.into();
        result.push_str(&line_str);
        result.push('\n');
    }

    Ok(result)
}

/// Android filesystem implementation using Shizuku for privileged paths
pub struct AndroidFs {
    shizuku: Arc<Shizuku>,
}

impl AndroidFs {
    pub fn new(shizuku: Arc<Shizuku>) -> Self {
        Self { shizuku }
    }
}

#[async_trait]
impl PlatformFs for AndroidFs {
    async fn read(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        let output = self
            .shizuku
            .exec(&format!("cat '{}'", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        if output.exit_code == Some(0) {
            Ok(output.stdout.as_bytes().to_vec())
        } else {
            Err(FsError::NotFound(path.display().to_string()))
        }
    }

    async fn write(&self, path: &Path, data: &[u8]) -> Result<(), FsError> {
        // Use base64 to safely write binary data
        let b64 = general_purpose::STANDARD.encode(data);
        let cmd = format!("echo '{}' | base64 -d > '{}'", b64, path.display());
        self.shizuku
            .exec(&cmd)
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }

    async fn read_to_string(&self, path: &Path) -> Result<String, FsError> {
        let output = self
            .shizuku
            .exec(&format!("cat '{}'", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        if output.exit_code == Some(0) {
            Ok(output.stdout)
        } else {
            Err(FsError::NotFound(path.display().to_string()))
        }
    }

    async fn append(&self, path: &Path, data: &[u8]) -> Result<(), FsError> {
        let b64 = general_purpose::STANDARD.encode(data);
        let cmd = format!("echo '{}' | base64 -d >> '{}'", b64, path.display());
        self.shizuku
            .exec(&cmd)
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, FsError> {
        let output = self
            .shizuku
            .exec(&format!("test -e '{}' && echo 1 || echo 0", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(output.stdout.trim() == "1")
    }

    async fn is_file(&self, path: &Path) -> Result<bool, FsError> {
        let output = self
            .shizuku
            .exec(&format!("test -f '{}' && echo 1 || echo 0", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(output.stdout.trim() == "1")
    }

    async fn is_dir(&self, path: &Path) -> Result<bool, FsError> {
        let output = self
            .shizuku
            .exec(&format!("test -d '{}' && echo 1 || echo 0", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(output.stdout.trim() == "1")
    }

    async fn create_dir_all(&self, path: &Path) -> Result<(), FsError> {
        self.shizuku
            .exec(&format!("mkdir -p '{}'", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }

    async fn remove(&self, path: &Path) -> Result<(), FsError> {
        self.shizuku
            .exec(&format!("rm -rf '{}'", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }

    async fn copy(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        self.shizuku
            .exec(&format!("cp -r '{}' '{}'", from.display(), to.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }

    async fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        self.shizuku
            .exec(&format!("mv '{}' '{}'", from.display(), to.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }

    async fn list_dir(&self, path: &Path) -> Result<Vec<std::path::PathBuf>, FsError> {
        let output = self
            .shizuku
            .exec(&format!("ls -1 '{}'", path.display()))
            .await
            .map_err(|e| FsError::Io(std::io::Error::other(e.to_string())))?;
        let entries: Vec<std::path::PathBuf> =
            output.stdout.lines().map(|l| path.join(l.trim())).collect();
        Ok(entries)
    }

    async fn metadata(&self, path: &Path) -> Result<Metadata, FsError> {
        // Fallback to standard metadata
        tokio::fs::metadata(path).await.map_err(FsError::Io)
    }
}

/// Android process implementation using Shizuku
pub struct AndroidProcess {
    shizuku: Arc<Shizuku>,
}

impl AndroidProcess {
    pub fn new(shizuku: Arc<Shizuku>) -> Self {
        Self { shizuku }
    }
}

#[async_trait]
impl PlatformProcess for AndroidProcess {
    async fn execute(
        &self,
        command: &str,
        args: &[&str],
        env: Option<HashMap<String, String>>,
        cwd: Option<&Path>,
    ) -> Result<ProcessOutput, ProcessError> {
        let full_cmd = if args.is_empty() {
            command.to_string()
        } else {
            format!("{} {}", command, args.join(" "))
        };

        let mut cmd = full_cmd;
        if let Some(dir) = cwd {
            cmd = format!("cd '{}' && {}", dir.display(), cmd);
        }
        if let Some(env_vars) = env {
            for (k, v) in env_vars {
                cmd = format!("export {}=\'{}\' && ", k, v) + &cmd;
            }
        }

        self.shizuku
            .exec(&cmd)
            .await
            .map_err(|e| ProcessError::Io(std::io::Error::other(e.to_string())))
    }

    async fn spawn_detached(
        &self,
        command: &str,
        args: &[&str],
        _env: Option<HashMap<String, String>>,
        cwd: Option<&Path>,
    ) -> Result<u32, ProcessError> {
        let full_cmd = if args.is_empty() {
            command.to_string()
        } else {
            format!("{} {}", command, args.join(" "))
        };

        let mut cmd = format!("nohup {} > /dev/null 2>&1 & echo $!", full_cmd);
        if let Some(dir) = cwd {
            cmd = format!("cd '{}' && {}", dir.display(), cmd);
        }

        let output = self
            .shizuku
            .exec(&cmd)
            .await
            .map_err(|e| ProcessError::Io(std::io::Error::other(e.to_string())))?;
        let pid = output
            .stdout
            .trim()
            .parse::<u32>()
            .map_err(|_| ProcessError::Failed("Failed to parse PID".to_string()))?;
        Ok(pid)
    }

    async fn kill(&self, pid: u32) -> Result<(), ProcessError> {
        self.shizuku
            .exec(&format!("kill -9 {}", pid))
            .await
            .map_err(|e| ProcessError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }

    async fn is_running(&self, pid: u32) -> Result<bool, ProcessError> {
        let output = self
            .shizuku
            .exec(&format!("kill -0 {} 2>/dev/null && echo 1 || echo 0", pid))
            .await
            .map_err(|e| ProcessError::Io(std::io::Error::other(e.to_string())))?;
        Ok(output.stdout.trim() == "1")
    }
}

/// Android UI automation using UiAutomator via Shizuku
pub struct AndroidUi {
    shizuku: Arc<Shizuku>,
}

impl AndroidUi {
    pub fn new(vm: Arc<jni::JavaVM>) -> Self {
        Self {
            shizuku: Arc::new(Shizuku::new(vm)),
        }
    }

    pub fn with_shizuku(shizuku: Arc<Shizuku>) -> Self {
        Self { shizuku }
    }
}

#[async_trait]
impl PlatformUi for AndroidUi {
    async fn dump_hierarchy(&self) -> Result<String, UiError> {
        // `/dev/stdout` is not reliably supported; dump to a file and read it.
        let path = "/data/local/tmp/nemotron-ui.xml";
        let output = self
            .shizuku
            .exec(&format!(
                "uiautomator dump {path} >/dev/null 2>&1 && cat {path}"
            ))
            .await
            .map_err(|e| UiError::ActionFailed(e.to_string()))?;

        if output.stdout.contains("<node") {
            Ok(output.stdout)
        } else {
            Err(UiError::ActionFailed(format!(
                "UI dump failed: {}",
                output.stderr.trim()
            )))
        }
    }

    async fn find_element(&self, selector: &UiSelector) -> Result<UiElement, UiError> {
        let elements = self.find_elements(selector).await?;
        elements
            .into_iter()
            .next()
            .ok_or_else(|| UiError::NotFound("Element not found".to_string()))
    }

    async fn find_elements(&self, selector: &UiSelector) -> Result<Vec<UiElement>, UiError> {
        let hierarchy = self.dump_hierarchy().await?;
        // Parse XML hierarchy and filter by selector
        // This is a simplified version - real implementation would use XML parsing
        Ok(parse_ui_hierarchy(&hierarchy, selector))
    }

    async fn tap(&self, x: i32, y: i32) -> Result<(), UiError> {
        self.shizuku
            .exec(&format!("input tap {} {}", x, y))
            .await
            .map_err(|e| UiError::ActionFailed(e.to_string()))?;
        Ok(())
    }

    async fn swipe(
        &self,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        duration_ms: u32,
    ) -> Result<(), UiError> {
        self.shizuku
            .exec(&format!(
                "input swipe {} {} {} {} {}",
                x1, y1, x2, y2, duration_ms
            ))
            .await
            .map_err(|e| UiError::ActionFailed(e.to_string()))?;
        Ok(())
    }

    async fn type_text(&self, text: &str) -> Result<(), UiError> {
        // Escape text for shell
        let escaped = text.replace(' ', "%s").replace("'", "'\\''");
        self.shizuku
            .exec(&format!("input text '{}'", escaped))
            .await
            .map_err(|e| UiError::ActionFailed(e.to_string()))?;
        Ok(())
    }

    async fn key_event(&self, keycode: i32) -> Result<(), UiError> {
        self.shizuku
            .exec(&format!("input keyevent {}", keycode))
            .await
            .map_err(|e| UiError::ActionFailed(e.to_string()))?;
        Ok(())
    }

    async fn screenshot(&self, path: &Path) -> Result<(), UiError> {
        self.shizuku
            .exec(&format!("screencap -p '{}'", path.display()))
            .await
            .map_err(|e| UiError::ActionFailed(e.to_string()))?;
        Ok(())
    }

    async fn get_screen_size(&self) -> Result<(i32, i32), UiError> {
        let output = self
            .shizuku
            .exec("wm size")
            .await
            .map_err(|e| UiError::ActionFailed(e.to_string()))?;

        parse_wm_size(&output.stdout)
            .ok_or_else(|| UiError::ActionFailed("Could not get screen size".to_string()))
    }
}

// ---------------------------------------------------------------------------
// Shell based UI automation (works from Termux, no JNI/Shizuku required)
// ---------------------------------------------------------------------------

/// UI automation that shells out to `uiautomator` / `input` / `screencap`.
///
/// This is the default Android backend: it works from Termux (or any context
/// that can execute shell commands) and needs no JNI handle. When the process
/// runs inside an Android app without shell access, every call fails with an
/// explanatory error instead of silently returning nothing.
#[derive(Debug, Clone, Default)]
pub struct ShellUi {
    /// Optional prefix used to escalate commands (e.g. `rish -c`).
    prefix: Vec<String>,
}

impl ShellUi {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a backend that runs commands through Shizuku's `rish`.
    pub fn with_rish() -> Self {
        Self {
            prefix: vec!["rish".to_string(), "-c".to_string()],
        }
    }

    async fn run(&self, command: &str) -> Result<std::process::Output, UiError> {
        let mut cmd = if self.prefix.is_empty() {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(command);
            c
        } else {
            let mut c = tokio::process::Command::new(&self.prefix[0]);
            c.args(&self.prefix[1..]).arg(command);
            c
        };

        cmd.output().await.map_err(|e| {
            UiError::ActionFailed(format!(
                "failed to run `{command}` (shell access required): {e}"
            ))
        })
    }

    async fn run_checked(&self, command: &str) -> Result<String, UiError> {
        let output = self.run(command).await?;
        if !output.status.success() {
            return Err(UiError::ActionFailed(format!(
                "`{command}` failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }
}

#[async_trait]
impl PlatformUi for ShellUi {
    async fn dump_hierarchy(&self) -> Result<String, UiError> {
        // `/dev/stdout` is not reliably supported by uiautomator; dump to a
        // file and read it back.
        let path = "/data/local/tmp/nemotron-ui.xml";
        let output = self
            .run(&format!(
                "uiautomator dump {path} >/dev/null 2>&1 && cat {path}"
            ))
            .await?;

        let xml = String::from_utf8_lossy(&output.stdout).to_string();
        if !output.status.success() || !xml.contains("<node") {
            return Err(UiError::ActionFailed(format!(
                "uiautomator dump failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(xml)
    }

    async fn find_element(&self, selector: &UiSelector) -> Result<UiElement, UiError> {
        self.find_elements(selector)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| UiError::NotFound("Element not found".to_string()))
    }

    async fn find_elements(&self, selector: &UiSelector) -> Result<Vec<UiElement>, UiError> {
        let xml = self.dump_hierarchy().await?;
        Ok(parse_ui_hierarchy(&xml, selector))
    }

    async fn tap(&self, x: i32, y: i32) -> Result<(), UiError> {
        self.run_checked(&format!("input tap {x} {y}"))
            .await
            .map(|_| ())
    }

    async fn swipe(
        &self,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        duration_ms: u32,
    ) -> Result<(), UiError> {
        self.run_checked(&format!("input swipe {x1} {y1} {x2} {y2} {duration_ms}"))
            .await
            .map(|_| ())
    }

    async fn type_text(&self, text: &str) -> Result<(), UiError> {
        // `input text` treats spaces as %s and needs shell-quoted input.
        let escaped = text
            .replace('%', "\\%")
            .replace(' ', "%s")
            .replace('\'', "'\\''");
        self.run_checked(&format!("input text '{escaped}'"))
            .await
            .map(|_| ())
    }

    async fn key_event(&self, keycode: i32) -> Result<(), UiError> {
        self.run_checked(&format!("input keyevent {keycode}"))
            .await
            .map(|_| ())
    }

    async fn screenshot(&self, path: &Path) -> Result<(), UiError> {
        self.run_checked(&format!("screencap -p '{}'", path.display()))
            .await
            .map(|_| ())
    }

    async fn get_screen_size(&self) -> Result<(i32, i32), UiError> {
        let out = self.run_checked("wm size").await?;
        parse_wm_size(&out)
            .ok_or_else(|| UiError::ActionFailed("could not parse `wm size`".to_string()))
    }
}

/// Parse `Physical size: 1080x2400` (preferring any `Override size:`).
pub fn parse_wm_size(output: &str) -> Option<(i32, i32)> {
    let line = output
        .lines()
        .find(|l| l.contains("Override size"))
        .or_else(|| output.lines().find(|l| l.contains("Physical size")))?;
    let (w, h) = line.split(':').nth(1)?.trim().split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

// ---------------------------------------------------------------------------
// Sensors
// ---------------------------------------------------------------------------

/// How a sensor reading is obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorBackend {
    /// `termux-sensor` (Termux:API package).
    Termux,
    /// `rish -c "dumpsys sensorservice"` (Shizuku).
    Rish,
    /// `dumpsys sensorservice` directly (needs shell/shell-equivalent rights).
    Dumpsys,
}

/// Android sensors.
///
/// Android does not expose sensor values through plain JNI without a live
/// `SensorEventListener`, so readings come from one of the shell backends
/// above. `start`/`subscribe` poll that backend at the configured rate.
pub struct AndroidSensors {
    /// Held for callers that later add a JNI-based sensor backend.
    #[allow(dead_code)]
    vm: Option<Arc<jni::JavaVM>>,
    backends: Vec<SensorBackend>,
    rate_hz: std::sync::Mutex<std::collections::HashMap<SensorType, f32>>,
    stops:
        std::sync::Mutex<std::collections::HashMap<SensorType, Arc<std::sync::atomic::AtomicBool>>>,
}

impl Default for AndroidSensors {
    fn default() -> Self {
        Self::without_vm()
    }
}

impl AndroidSensors {
    pub fn new(vm: Arc<jni::JavaVM>) -> Self {
        Self {
            vm: Some(vm),
            backends: Self::default_backends(),
            rate_hz: Default::default(),
            stops: Default::default(),
        }
    }

    /// Sensor handle without a `JavaVM` (useful from Termux).
    pub fn without_vm() -> Self {
        Self {
            vm: None,
            backends: Self::default_backends(),
            rate_hz: Default::default(),
            stops: Default::default(),
        }
    }

    fn default_backends() -> Vec<SensorBackend> {
        vec![
            SensorBackend::Termux,
            SensorBackend::Rish,
            SensorBackend::Dumpsys,
        ]
    }

    /// Override the order in which backends are tried.
    pub fn with_backends(mut self, backends: Vec<SensorBackend>) -> Self {
        self.backends = backends;
        self
    }

    async fn command(
        &self,
        backend: SensorBackend,
        sensor: SensorType,
    ) -> Result<String, SensorError> {
        let raw = match backend {
            SensorBackend::Termux => {
                let out = tokio::process::Command::new("termux-sensor")
                    .args(["-a", "-n", "1"])
                    .output()
                    .await
                    .map_err(|e| SensorError::NotAvailable(format!("termux-sensor: {e}")))?;
                String::from_utf8_lossy(&out.stdout).to_string()
            }
            SensorBackend::Rish => {
                let out = tokio::process::Command::new("rish")
                    .args(["-c", "dumpsys sensorservice"])
                    .output()
                    .await
                    .map_err(|e| SensorError::NotAvailable(format!("rish: {e}")))?;
                String::from_utf8_lossy(&out.stdout).to_string()
            }
            SensorBackend::Dumpsys => {
                let out = tokio::process::Command::new("dumpsys")
                    .arg("sensorservice")
                    .output()
                    .await
                    .map_err(|e| SensorError::NotAvailable(format!("dumpsys: {e}")))?;
                String::from_utf8_lossy(&out.stdout).to_string()
            }
        };

        if raw.trim().is_empty() {
            return Err(SensorError::ReadingFailed(format!(
                "{backend:?} returned no data"
            )));
        }
        let _ = sensor;
        Ok(raw)
    }

    async fn read_from(
        &self,
        backend: SensorBackend,
        sensor: SensorType,
    ) -> Result<SensorReading, SensorError> {
        let raw = self.command(backend, sensor).await?;
        let values = match backend {
            SensorBackend::Termux => parse_termux_sensor_json(&raw, sensor),
            _ => parse_dumpsys_sensor(&raw, sensor),
        }
        .ok_or_else(|| {
            SensorError::ReadingFailed(format!("{backend:?} output had no values for {sensor:?}"))
        })?;

        Ok(SensorReading {
            sensor,
            timestamp: now_nanos(),
            values,
            accuracy: None,
        })
    }
}

fn now_nanos() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

/// Words used to recognise a sensor in backend output.
fn sensor_keywords(sensor: SensorType) -> &'static [&'static str] {
    match sensor {
        SensorType::Accelerometer => &["accelerometer"],
        SensorType::Gyroscope => &["gyroscope"],
        SensorType::Magnetometer => &["magnetometer", "magnetic"],
        SensorType::Light => &["light"],
        SensorType::Proximity => &["proximity"],
        SensorType::Pressure => &["pressure", "barometer"],
        SensorType::Temperature => &["temperature"],
        SensorType::Humidity => &["humidity"],
        SensorType::StepCounter => &["step counter", "stepcounter", "step_counter"],
        SensorType::StepDetector => &["step detector", "stepdetector", "step_detector"],
        SensorType::SignificantMotion => &["significant motion"],
        SensorType::RotationVector => &["rotation vector"],
        SensorType::GameRotationVector => &["game rotation vector"],
        SensorType::GeomagneticRotationVector => &["geomagnetic rotation vector"],
    }
}

/// Parse `termux-sensor -a -n 1` output, e.g.
/// `{"LSM6DSO Accelerometer": {"name": "...", "values": [0.1, 9.8, 0.2]}}`.
pub fn parse_termux_sensor_json(raw: &str, sensor: SensorType) -> Option<Vec<f32>> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let keywords = sensor_keywords(sensor);

    object.values().find_map(|entry| {
        let name = entry
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or_default();
        let key_matches = false;
        let _ = key_matches;
        let lower = name.to_ascii_lowercase();
        if !keywords.iter().any(|k| lower.contains(k)) {
            return None;
        }
        entry
            .get("values")
            .and_then(|v| v.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| v.as_f64().map(|f| f as f32))
                    .collect()
            })
    })
}

/// Best-effort parser for `dumpsys sensorservice` output.
///
/// The service prints a `Sensor List:` section with human readable sensor
/// names and a `Recent Sensor events:` section whose event lines contain the
/// sampled values (comma separated). We look for the last event line that
/// belongs to the requested sensor.
pub fn parse_dumpsys_sensor(raw: &str, sensor: SensorType) -> Option<Vec<f32>> {
    let keywords = sensor_keywords(sensor);
    let mut in_sensor_block = false;
    let mut last: Option<Vec<f32>> = None;

    for line in raw.lines() {
        let lower = line.to_ascii_lowercase();

        // A line that names a sensor starts its event block.
        if keywords.iter().any(|k| lower.contains(k)) && !lower.trim_start().starts_with('0') {
            in_sensor_block = true;
            continue;
        }

        if !in_sensor_block {
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }

        // Event lines contain the sampled values, comma separated.
        if line.contains(',') {
            let numbers: Vec<f32> = line
                .split(',')
                .filter_map(|part| part.split_whitespace().last()?.parse::<f32>().ok())
                .collect();
            if numbers.len() >= 2 {
                last = Some(numbers);
            }
        } else if !line.starts_with(' ') {
            in_sensor_block = false;
        }
    }

    last
}

#[async_trait]
impl PlatformSensors for AndroidSensors {
    async fn list_sensors(&self) -> Result<Vec<SensorType>, SensorError> {
        Ok(vec![
            SensorType::Accelerometer,
            SensorType::Gyroscope,
            SensorType::Magnetometer,
            SensorType::Light,
            SensorType::Proximity,
            SensorType::Pressure,
            SensorType::StepCounter,
            SensorType::StepDetector,
            SensorType::RotationVector,
            SensorType::GameRotationVector,
        ])
    }

    async fn start(&self, config: SensorConfig) -> Result<(), SensorError> {
        let rate = if config.rate_hz > 0.0 {
            config.rate_hz
        } else {
            5.0
        };
        self.rate_hz
            .lock()
            .map_err(|e| SensorError::ReadingFailed(e.to_string()))?
            .insert(config.sensor, rate);
        Ok(())
    }

    async fn stop(&self, sensor: SensorType) -> Result<(), SensorError> {
        if let Ok(mut stops) = self.stops.lock()
            && let Some(flag) = stops.remove(&sensor)
        {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(())
    }

    async fn read(&self, sensor: SensorType) -> Result<SensorReading, SensorError> {
        let mut last_error = None;
        for backend in &self.backends {
            match self.read_from(*backend, sensor).await {
                Ok(reading) => return Ok(reading),
                Err(e) => last_error = Some(e),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            SensorError::NotAvailable(
                "no sensor backend available: install Termux:API (termux-sensor) or run Shizuku (rish)"
                    .to_string(),
            )
        }))
    }

    async fn subscribe(
        &self,
        sensor: SensorType,
    ) -> Result<tokio::sync::mpsc::Receiver<SensorReading>, SensorError> {
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let rate = self
            .rate_hz
            .lock()
            .map_err(|e| SensorError::ReadingFailed(e.to_string()))?
            .get(&sensor)
            .copied()
            .unwrap_or(5.0);
        let interval = std::time::Duration::from_secs_f32((1.0 / rate).max(0.001));

        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.stops
            .lock()
            .map_err(|e| SensorError::ReadingFailed(e.to_string()))?
            .insert(sensor, stop.clone());

        let backends = self.backends.clone();
        let reader = AndroidSensors {
            vm: None,
            backends,
            rate_hz: Default::default(),
            stops: Default::default(),
        };

        tokio::spawn(async move {
            loop {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                match reader.read(sensor).await {
                    Ok(reading) => {
                        if tx.send(reading).await.is_err() {
                            break; // receiver dropped
                        }
                    }
                    Err(_) => {
                        // Skip failed samples; keep polling so a transient
                        // backend error does not kill the subscription.
                    }
                }
                tokio::time::sleep(interval).await;
            }
        });

        Ok(rx)
    }
}

/// Parse a `uiautomator dump` XML hierarchy, returning elements matching
/// `selector` (all elements when the selector is empty).
pub fn parse_ui_hierarchy(xml: &str, selector: &UiSelector) -> Vec<UiElement> {
    let mut elements = Vec::new();
    let bytes = xml.as_bytes();
    let mut cursor = 0usize;

    while let Some(rel) = xml[cursor..].find("<node") {
        let start = cursor + rel + "<node".len();
        let Some(end_rel) = xml[start..].find('>') else {
            break;
        };
        let tag = &xml[start..start + end_rel];

        let bounds = attr(tag, "bounds")
            .and_then(parse_bounds)
            .unwrap_or(crate::ui::Bounds {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            });

        let text = attr(tag, "text")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                attr(tag, "content-desc")
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });

        let resource_id = attr(tag, "resource-id")
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let class = attr(tag, "class")
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let index = attr(tag, "index")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);

        elements.push(UiElement {
            id: resource_id
                .clone()
                .unwrap_or_else(|| format!("node-{index}-{start}")),
            text,
            class,
            resource_id,
            bounds,
            clickable: attr(tag, "clickable").map(|v| v == "true").unwrap_or(false),
            enabled: attr(tag, "enabled").map(|v| v != "false").unwrap_or(true),
            children: Vec::new(),
        });

        cursor = start + end_rel;
        let _ = bytes;
    }

    elements
        .into_iter()
        .filter(|element| matches_selector(element, selector))
        .collect()
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// Parse uiautomator bounds `[x1,y1][x2,y2]`.
pub fn parse_bounds(raw: &str) -> Option<crate::ui::Bounds> {
    let inner = raw.trim().strip_prefix('[')?.strip_suffix(']')?;
    let (first, second) = inner.split_once("][")?;
    let (x1, y1) = first.split_once(',')?;
    let (x2, y2) = second.split_once(',')?;
    let (x1, y1, x2, y2) = (
        x1.trim().parse::<i32>().ok()?,
        y1.trim().parse::<i32>().ok()?,
        x2.trim().parse::<i32>().ok()?,
        y2.trim().parse::<i32>().ok()?,
    );
    Some(crate::ui::Bounds {
        x: x1,
        y: y1,
        width: (x2 - x1).max(0),
        height: (y2 - y1).max(0),
    })
}

fn matches_selector(element: &UiElement, selector: &UiSelector) -> bool {
    if let Some(text) = &selector.text
        && element.text.as_deref() != Some(text.as_str())
    {
        return false;
    }
    if let Some(fragment) = &selector.text_contains {
        let haystack = element.text.as_deref().unwrap_or_default();
        if !haystack.contains(fragment.as_str()) {
            return false;
        }
    }
    if let Some(class) = &selector.class
        && element.class.as_deref() != Some(class.as_str())
    {
        return false;
    }
    if let Some(id) = &selector.resource_id
        && element.resource_id.as_deref() != Some(id.as_str())
    {
        return false;
    }
    if let Some(clickable) = selector.clickable
        && element.clickable != clickable
    {
        return false;
    }
    if let Some(enabled) = selector.enabled
        && element.enabled != enabled
    {
        return false;
    }
    true
}

/// Initialize Android platform (call from JNI_OnLoad)
pub fn init_android_platform(
    vm: Arc<jni::JavaVM>,
) -> (AndroidFs, AndroidProcess, AndroidUi, AndroidSensors) {
    let shizuku = Arc::new(Shizuku::new(vm.clone()));
    (
        AndroidFs::new(shizuku.clone()),
        AndroidProcess::new(shizuku.clone()),
        AndroidUi::with_shizuku(shizuku),
        AndroidSensors::new(vm),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.android.settings" content-desc="" clickable="false" enabled="true" bounds="[0,0][1080,2400]" />
  <node index="1" text="Wi-Fi" resource-id="com.android.settings:id/title" class="android.widget.TextView" content-desc="" clickable="true" enabled="true" bounds="[48,300][1032,420]" />
  <node index="2" text="" resource-id="com.android.settings:id/search" class="android.widget.ImageButton" content-desc="Search settings" clickable="true" enabled="true" bounds="[900,60][1050,180]" />
</hierarchy>"#;

    #[test]
    fn parses_all_nodes() {
        let all = parse_ui_hierarchy(SAMPLE, &UiSelector::default());
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].bounds.width, 1080);
        assert_eq!(all[0].bounds.height, 2400);
        assert_eq!(all[1].text.as_deref(), Some("Wi-Fi"));
        assert!(all[1].clickable);
        assert_eq!(all[1].bounds.center(), (540, 360));
    }

    #[test]
    fn filters_by_text_id_and_desc() {
        let by_text = parse_ui_hierarchy(
            SAMPLE,
            &UiSelector {
                text: Some("Wi-Fi".into()),
                ..Default::default()
            },
        );
        assert_eq!(by_text.len(), 1);
        assert_eq!(
            by_text[0].resource_id.as_deref(),
            Some("com.android.settings:id/title")
        );

        let by_id = parse_ui_hierarchy(
            SAMPLE,
            &UiSelector {
                resource_id: Some("com.android.settings:id/search".into()),
                ..Default::default()
            },
        );
        assert_eq!(by_id.len(), 1);
        // content-desc becomes text when text is empty
        assert_eq!(by_id[0].text.as_deref(), Some("Search settings"));

        let by_contains = parse_ui_hierarchy(
            SAMPLE,
            &UiSelector {
                text_contains: Some("Wi".into()),
                ..Default::default()
            },
        );
        assert_eq!(by_contains.len(), 1);
    }

    #[test]
    fn parses_bounds_variants() {
        let b = parse_bounds("[0,0][1080,2400]").expect("bounds");
        assert_eq!((b.x, b.y, b.width, b.height), (0, 0, 1080, 2400));
        assert!(parse_bounds("nonsense").is_none());
    }

    #[test]
    fn parses_wm_size() {
        assert_eq!(
            parse_wm_size("Physical size: 1080x2400\n"),
            Some((1080, 2400))
        );
        assert_eq!(
            parse_wm_size("Physical size: 1080x2400\nOverride size: 720x1600\n"),
            Some((720, 1600))
        );
        assert_eq!(parse_wm_size("garbage"), None);
    }

    #[test]
    fn parses_termux_sensor_json() {
        let raw = r#"{
            "LSM6DSO Accelerometer": {"name": "LSM6DSO Accelerometer", "values": [0.1, 9.81, -0.2]},
            "AK09918 Magnetometer": {"name": "AK09918 Magnetometer", "values": [1.0, 2.0, 3.0]}
        }"#;
        assert_eq!(
            parse_termux_sensor_json(raw, SensorType::Accelerometer),
            Some(vec![0.1, 9.81, -0.2])
        );
        assert_eq!(
            parse_termux_sensor_json(raw, SensorType::Magnetometer),
            Some(vec![1.0, 2.0, 3.0])
        );
        assert_eq!(parse_termux_sensor_json(raw, SensorType::Light), None);
        assert_eq!(
            parse_termux_sensor_json("not json", SensorType::Light),
            None
        );
    }

    #[test]
    fn parses_dumpsys_sensor_section() {
        let raw = "Sensor List:\n\
                   0x00000000) LSM6DSO Accelerometer | STMicroelectronics | ver: 1\n\
                   Recent Sensor events:\n\
                   Accelerometer: last 2 events\n\
                        12.3  0.11, 9.80, -0.20\n\
                        12.4  0.12, 9.81, -0.19\n";
        assert_eq!(
            parse_dumpsys_sensor(raw, SensorType::Accelerometer),
            Some(vec![0.12, 9.81, -0.19])
        );
    }
}
