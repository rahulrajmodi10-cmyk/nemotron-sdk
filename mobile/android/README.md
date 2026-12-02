# Nemotron Android app

A minimal Kotlin app that exercises the `nemotron-android` JNI bindings:

- agent initialization, planning, direct tool execution, tool listing
- shell execution, UI hierarchy dump, tap, screenshots, screen size
- sensor start/read

The UI is intentionally a developer console, not a polished end-user app.

## Prerequisites

- JDK 17
- Android SDK with platform 34 and build-tools
- Android NDK (r26+ recommended)
- Rust with the Android target:
  ```bash
  rustup target add aarch64-linux-android
  cargo install cargo-ndk --locked
  ```

## Build the JNI library

From the repository root:

```bash
./scripts/build-android.sh
```

The default ABI is `arm64-v8a`. For an emulator, build and install `x86_64` too:

```bash
./scripts/build-android.sh x86_64
```

Then add `x86_64` to `abiFilters` in `app/build.gradle.kts`.

The script runs:

```bash
cargo ndk -t <abi> -o mobile/android/app/src/main/jniLibs \
  build -p nemotron-android --release
```

which produces `libnemotron_android.so` for each ABI.

## Build and install the app

Open this directory in Android Studio, or use a local Gradle 8.7+:

```bash
gradle :app:assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

If you already have the Android SDK/NDK configured, no `local.properties` is
required. Android Studio creates it for you.

## LLM configuration

Without an LLM endpoint the built-in direct planner only accepts a single-step
JSON goal, for example:

```json
{"tool":"shell","args":{"command":"echo","args":["hello"]}}
```

With an OpenAI-compatible endpoint (NVIDIA API, Ollama, vLLM, ...) and a model,
plain-text goals are planned by the LLM. The API key is stored in the app's
private preferences for this demo; use a proper secret store in production.

## Privileges

UI automation and shell commands use standard Android shell tools
(`uiautomator`, `input`, `screencap`, `wm`, `dumpsys`, `termux-sensor`). They
only work when the app process has shell-equivalent privileges. Granting
normal Android storage/network permissions is not enough. For Termux, use the
CLI or `ShellUi::with_rish()` instead.
