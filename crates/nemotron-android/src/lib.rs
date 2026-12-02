//! Nemotron Android - JNI bindings for Android integration

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use nemotron_core::{Agent, AgentConfig};
use nemotron_platform::android::init_android_platform;
use nemotron_platform::{PlatformProcess, PlatformSensors, PlatformUi};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Platform handles created by `NemotronPlatform.initialize`.
type AndroidPlatformHandles = (
    nemotron_platform::android::AndroidFs,
    nemotron_platform::android::AndroidProcess,
    nemotron_platform::android::AndroidUi,
    nemotron_platform::android::AndroidSensors,
);

/// Global agent instance for JNI access. A read/write lock lets the app
/// reinitialize the agent with a different config without restarting.
static GLOBAL_AGENT: RwLock<Option<Arc<Agent>>> = RwLock::new(None);
static GLOBAL_PLATFORM: OnceLock<Arc<Mutex<AndroidPlatformHandles>>> = OnceLock::new();

/// Shared runtime for blocking native calls. Creating one per call would spawn
/// a fresh set of worker threads for every tap/sensor read.
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Runtime::new().expect("failed to create Tokio runtime for JNI calls")
    })
}

fn agent() -> Option<Arc<Agent>> {
    GLOBAL_AGENT.read().ok().and_then(|guard| guard.clone())
}

/// Initialize the agent from JNI
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronAgent_initialize(
    mut env: JNIEnv,
    _class: JClass,
    config_json: JString,
) -> jboolean {
    let config_str: String = env.get_string(&config_json).unwrap().into();

    let config: AgentConfig = match serde_json::from_str(&config_str) {
        Ok(config) => config,
        Err(_) => return jboolean::from(false),
    };

    let agent = match Agent::new(config) {
        Ok(agent) => Arc::new(agent),
        Err(_) => return jboolean::from(false),
    };

    match GLOBAL_AGENT.write() {
        Ok(mut slot) => {
            *slot = Some(agent);
            jboolean::from(true)
        }
        Err(_) => jboolean::from(false),
    }
}

/// Run agent with a goal
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronAgent_run(
    mut env: JNIEnv,
    _class: JClass,
    goal: JString,
) -> jstring {
    let goal_str: String = env.get_string(&goal).unwrap().into();

    let result = agent().map(|agent| runtime().block_on(agent.run(&goal_str)));

    match result {
        Some(Ok(value)) => env
            .new_string(serde_json::to_string(&value).unwrap())
            .unwrap()
            .into_raw(),
        Some(Err(e)) => env.new_string(format!("Error: {}", e)).unwrap().into_raw(),
        None => env
            .new_string("Error: Agent not initialized")
            .unwrap()
            .into_raw(),
    }
}

/// Execute a single tool step
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronAgent_step(
    mut env: JNIEnv,
    _class: JClass,
    tool: JString,
    args_json: JString,
) -> jstring {
    let tool_str: String = env.get_string(&tool).unwrap().into();
    let args_str: String = env.get_string(&args_json).unwrap().into();

    let args: serde_json::Value = match serde_json::from_str(&args_str) {
        Ok(v) => v,
        Err(_) => serde_json::Value::Null,
    };

    let result = agent().map(|agent| runtime().block_on(agent.run_step(&tool_str, args)));

    match result {
        Some(Ok(value)) => env
            .new_string(serde_json::to_string(&value).unwrap())
            .unwrap()
            .into_raw(),
        Some(Err(e)) => env.new_string(format!("Error: {}", e)).unwrap().into_raw(),
        None => env
            .new_string("Error: Agent not initialized")
            .unwrap()
            .into_raw(),
    }
}

/// Get available tools
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronAgent_getTools(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let result = agent()
        .map(|agent| runtime().block_on(agent.get_tools()))
        .unwrap_or_default();

    env.new_string(serde_json::to_string(&result).unwrap())
        .unwrap()
        .into_raw()
}

/// Initialize Android platform (Shizuku, UI, sensors)
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_initialize(
    env: JNIEnv,
    _class: JClass,
) -> jboolean {
    let vm = match env.get_java_vm() {
        Ok(vm) => Arc::new(vm),
        Err(_) => return jboolean::from(false),
    };

    let platform = init_android_platform(vm);
    GLOBAL_PLATFORM.set(Arc::new(Mutex::new(platform))).ok();

    jboolean::from(true)
}

/// Execute shell command via Shizuku
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_exec(
    mut env: JNIEnv,
    _class: JClass,
    command: JString,
) -> jstring {
    let cmd: String = env.get_string(&command).unwrap().into();

    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, process, _, _) = &*guard;
        runtime().block_on(process.execute(&cmd, &[], None, None))
    });

    match result {
        Some(Ok(output)) => {
            let json = serde_json::json!({
                "stdout": output.stdout,
                "stderr": output.stderr,
                "exit_code": output.exit_code
            });
            env.new_string(serde_json::to_string(&json).unwrap())
                .unwrap()
                .into_raw()
        }
        Some(Err(e)) => env.new_string(format!("Error: {}", e)).unwrap().into_raw(),
        None => env
            .new_string("Error: Platform not initialized")
            .unwrap()
            .into_raw(),
    }
}

/// UI dump hierarchy
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_uiDump(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, ui, _) = &*guard;
        runtime().block_on(ui.dump_hierarchy())
    });

    match result {
        Some(Ok(xml)) => env.new_string(xml).unwrap().into_raw(),
        Some(Err(e)) => env.new_string(format!("Error: {}", e)).unwrap().into_raw(),
        None => env
            .new_string("Error: Platform not initialized")
            .unwrap()
            .into_raw(),
    }
}

/// UI tap
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_uiTap(
    _env: JNIEnv,
    _class: JClass,
    x: jint,
    y: jint,
) -> jboolean {
    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, ui, _) = &*guard;
        runtime().block_on(ui.tap(x, y))
    });

    match result {
        Some(Ok(_)) => jboolean::from(true),
        Some(Err(_)) | None => jboolean::from(false),
    }
}

/// UI swipe
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_uiSwipe(
    _env: JNIEnv,
    _class: JClass,
    x1: jint,
    y1: jint,
    x2: jint,
    y2: jint,
    duration: jint,
) -> jboolean {
    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, ui, _) = &*guard;
        runtime().block_on(ui.swipe(x1, y1, x2, y2, duration as u32))
    });

    match result {
        Some(Ok(_)) => jboolean::from(true),
        Some(Err(_)) | None => jboolean::from(false),
    }
}

/// UI type text
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_uiType(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
) -> jboolean {
    let text_str: String = env.get_string(&text).unwrap().into();

    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, ui, _) = &*guard;
        runtime().block_on(ui.type_text(&text_str))
    });

    match result {
        Some(Ok(_)) => jboolean::from(true),
        Some(Err(_)) | None => jboolean::from(false),
    }
}

/// Take screenshot
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_screenshot(
    mut env: JNIEnv,
    _class: JClass,
    path: JString,
) -> jboolean {
    let path_str: String = env.get_string(&path).unwrap().into();

    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, ui, _) = &*guard;
        runtime().block_on(ui.screenshot(std::path::Path::new(&path_str)))
    });

    match result {
        Some(Ok(_)) => jboolean::from(true),
        Some(Err(_)) | None => jboolean::from(false),
    }
}

/// Get screen size
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_getScreenSize(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, ui, _) = &*guard;
        runtime().block_on(ui.get_screen_size())
    });

    match result {
        Some(Ok((w, h))) => {
            let json = serde_json::json!({"width": w, "height": h});
            env.new_string(serde_json::to_string(&json).unwrap())
                .unwrap()
                .into_raw()
        }
        Some(Err(e)) => env.new_string(format!("Error: {}", e)).unwrap().into_raw(),
        None => env
            .new_string("Error: Platform not initialized")
            .unwrap()
            .into_raw(),
    }
}

/// Start sensor
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_startSensor(
    _env: JNIEnv,
    _class: JClass,
    sensor_type: jint,
    rate_hz: jint,
) -> jboolean {
    let sensor = match sensor_type {
        0 => nemotron_platform::SensorType::Accelerometer,
        1 => nemotron_platform::SensorType::Gyroscope,
        2 => nemotron_platform::SensorType::Magnetometer,
        3 => nemotron_platform::SensorType::Light,
        4 => nemotron_platform::SensorType::Proximity,
        5 => nemotron_platform::SensorType::Pressure,
        6 => nemotron_platform::SensorType::Temperature,
        7 => nemotron_platform::SensorType::Humidity,
        8 => nemotron_platform::SensorType::StepCounter,
        9 => nemotron_platform::SensorType::StepDetector,
        10 => nemotron_platform::SensorType::RotationVector,
        11 => nemotron_platform::SensorType::GameRotationVector,
        _ => return jboolean::from(false),
    };

    let config = nemotron_platform::SensorConfig {
        sensor,
        rate_hz: rate_hz as f32,
        max_batch_latency_ms: None,
    };

    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, _, sensors) = &*guard;
        runtime().block_on(sensors.start(config))
    });

    match result {
        Some(Ok(_)) => jboolean::from(true),
        Some(Err(_)) | None => jboolean::from(false),
    }
}

/// Read sensor
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nemotron_sdk_NemotronPlatform_readSensor(
    env: JNIEnv,
    _class: JClass,
    sensor_type: jint,
) -> jstring {
    let sensor = match sensor_type {
        0 => nemotron_platform::SensorType::Accelerometer,
        1 => nemotron_platform::SensorType::Gyroscope,
        2 => nemotron_platform::SensorType::Magnetometer,
        3 => nemotron_platform::SensorType::Light,
        4 => nemotron_platform::SensorType::Proximity,
        5 => nemotron_platform::SensorType::Pressure,
        6 => nemotron_platform::SensorType::Temperature,
        7 => nemotron_platform::SensorType::Humidity,
        8 => nemotron_platform::SensorType::StepCounter,
        9 => nemotron_platform::SensorType::StepDetector,
        10 => nemotron_platform::SensorType::RotationVector,
        11 => nemotron_platform::SensorType::GameRotationVector,
        _ => {
            return env
                .new_string("Error: Invalid sensor type")
                .unwrap()
                .into_raw();
        }
    };

    let result = GLOBAL_PLATFORM.get().map(|platform| {
        let guard = platform.lock().unwrap();
        let (_, _, _, sensors) = &*guard;
        runtime().block_on(sensors.read(sensor))
    });

    match result {
        Some(Ok(reading)) => env
            .new_string(serde_json::to_string(&reading).unwrap())
            .unwrap()
            .into_raw(),
        Some(Err(e)) => env.new_string(format!("Error: {}", e)).unwrap().into_raw(),
        None => env
            .new_string("Error: Platform not initialized")
            .unwrap()
            .into_raw(),
    }
}
