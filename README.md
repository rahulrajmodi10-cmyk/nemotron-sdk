# Nemotron SDK

Cross-platform AI agent SDK in Rust with a self-updating CLI, an IPC server, an
update server, and Android/Termux integration.

## What is included

- **Agent runtime** (`nemotron-core`): persistent memory, tool registry, plan
  execution, timeouts, and an OpenAI-compatible LLM planner.
- **Self-update system** (`nemotron-update`): Ed25519-signed manifests, SHA-256
  asset verification, bsdiff delta patches, atomic install and rollback.
- **IPC** (`nemotron-ipc`): JSON-RPC 2.0 over stdio, Unix sockets, or TCP.
- **Platform layer** (`nemotron-platform`): filesystem, process, network, UI
  automation, and sensors; Android backends are shell/Termux based.
- **CLI** (`nemotron-cli`): run goals, serve IPC, manage tools/memory, inspect
  configuration, check/install updates.
- **Update server** (`nemotron-server`): Axum + SQLite, admin-authenticated
  release creation, asset upload, signed latest-release lookups.
- **Android JNI** (`nemotron-android`) and a small Kotlin app in
  `mobile/android/`.

## Build and test

Requirements: Rust 1.88+ (edition 2024 and let-chains). The Android target
additionally needs the Android NDK.

```bash
cargo build --workspace
cargo test --workspace --all-targets
```

Release binaries:

```bash
cargo build --workspace --release
./target/release/nemotron --help
./target/release/nemotron-server
```

`scripts/install.sh` installs a published `nemotron` binary into `~/.local/bin`
and verifies the release SHA-256 before installing. Point it at a mirror with
`NEMOTRON_RELEASE_BASE`. `scripts/build-all.sh` builds the host binary plus
`aarch64-linux-android` by default; use `--target <triple>` for other targets
(the CI release matrix covers macOS and Windows).

## Configuration

The CLI searches for configuration in this order:

1. `--config <path>`
2. `./nemotron.toml`
3. `~/.config/nemotron/config.toml`
4. `/etc/nemotron/config.toml`
5. built-in defaults

Print the merged result with `nemotron config`. Example:

```toml
[agent]
name = "nemotron-agent"
system_prompt = "You are a helpful agent with tools."

[memory]
path = "~/.local/share/nemotron/memory"
max_entries = 10000
ttl_days = 30

[planning]
max_steps = 50
max_retries = 3
timeout_secs = 300

[llm]
# Any OpenAI-compatible /chat/completions API. Local servers usually do not
# need an API key.
endpoint = "http://localhost:11434/v1"
model = "llama3.1"
# api_key = "..."

[update]
server_url = "https://updates.example.com"
channel = "stable"
check_interval_hours = 6
auto_install = false

[ipc]
transport = "stdio"       # stdio, unix, tcp
socket_path = "/tmp/nemotron.sock"
tcp_addr = "127.0.0.1:8080"
```

Without `[llm]` endpoint and model, the direct planner is used. It only accepts
a single tool call encoded as JSON:

```bash
nemotron run '{"tool":"shell","args":{"command":"echo","args":["hello"]}}'
```

With an LLM configured, plain-text goals are planned and executed:

```bash
nemotron run "List the Rust files in this directory and summarize them"
```

## CLI

```bash
nemotron run "<goal>"                       # execute one goal
nemotron serve --transport tcp --tcp 127.0.0.1:8080
nemotron serve --transport unix --socket /tmp/nemotron.sock

nemotron tool list
nemotron tool exec shell --args '{"command":"echo","args":["hi"]}'
nemotron memory list
nemotron memory get <key>
nemotron memory set <key> <value>

nemotron config
nemotron version
nemotron completion bash
```

Update commands (checking is the default; `--check` is accepted for clarity):

```bash
nemotron update --check
nemotron update --install
nemotron update --rollback
```

The client embeds `keys/update_public.pem` at compile time. To use your own
signing key, generate a keypair, replace that file, and rebuild the client.

## Update server

Generate an Ed25519 keypair:

```bash
cargo run -p nemotron-update --example genkey -- ./keys
# ./keys/update_private.pem  (secret)
# ./keys/update_public.pem   (embed in clients)
```

Existing keys are not overwritten unless `--force` is passed. The private key
is written with mode `0600`.

Create the server config:

```bash
cp server.toml.example server.toml
# edit admin_token and paths if needed
export NEMOTRON_ADMIN_TOKEN='a-long-random-secret'   # used if admin_token is omitted
cargo run -p nemotron-server --release
```

The server stores its SQLite database and assets under `release_dir` and runs
its migrations automatically. All write endpoints require an `x-admin-token`
header; if no token is configured, they return `503`.

Create and upload a release:

```bash
TOKEN='a-long-random-secret'

curl -sS -X POST http://127.0.0.1:8080/api/v1/releases \
  -H "content-type: application/json" \
  -H "x-admin-token: $TOKEN" \
  -d '{
    "version": "0.2.0",
    "channel": "stable",
    "platform": "linux",
    "arch": "x86_64",
    "release_notes": "Example release",
    "assets": [
      {"name": "nemotron", "kind": "binary", "delta_from": null}
    ]
  }'

curl -sS -X POST http://127.0.0.1:8080/api/v1/releases/0.2.0/assets/nemotron \
  -H "x-admin-token: $TOKEN" \
  --data-binary @target/release/nemotron
```

Asset upload computes the size and SHA-256, writes the file, and re-signs the
manifest. `kind` is one of `binary`, `delta_patch`, `full_archive`, or
`signature`. `max_file_size` is in bytes. Versions are validated as SemVer and
must be unique.

Read endpoints do not require authentication:

```text
GET /health
GET /api/v1/releases
GET /api/v1/releases/latest?channel=stable&platform=linux&arch=x86_64
GET /api/v1/releases/:version
GET /api/v1/releases/:version/assets/:asset_name
```

Verify a release through the real client code path:

```bash
cargo run -p nemotron-update --example check_update -- \
  http://127.0.0.1:8080 keys/update_public.pem 0.0.1 linux x86_64 stable
```

## Android and Termux

The CLI builds and runs directly in Termux for the device architecture:

```bash
cargo build --release
./target/release/nemotron run '{"tool":"shell","args":{"command":"id"}}'
```

The Android platform backend uses standard tools rather than private APIs:

- UI: `uiautomator dump`, `input tap/swipe/text/keyevent`, `screencap`, `wm size`
- Sensors: `termux-sensor` (Termux:API), `rish -c "dumpsys sensorservice"`, or
  direct `dumpsys`
- Processes: a shell command backend

From Termux, `ShellUi::with_rish()` routes UI commands through Shizuku's `rish`.
Install Termux:API for `termux-sensor`. Without shell-equivalent privileges the
UI calls return an explanatory error instead of silently doing nothing.

```rust
use nemotron_platform::android::{AndroidSensors, ShellUi};
use nemotron_platform::{PlatformSensors, PlatformUi};

let ui = ShellUi::with_rish();
let xml = ui.dump_hierarchy().await?;
ui.tap(540, 1200).await?;

let sensors = AndroidSensors::without_vm();
sensors.start(nemotron_platform::SensorConfig {
    sensor: nemotron_platform::SensorType::Accelerometer,
    rate_hz: 10.0,
    max_batch_latency_ms: None,
}).await?;
let reading = sensors.read(nemotron_platform::SensorType::Accelerometer).await?;
```

### JNI / Kotlin app

`mobile/android/` is a developer-console app that calls the JNI bindings. Build
the shared library and the app:

```bash
rustup target add aarch64-linux-android
cargo install cargo-ndk --locked
./scripts/build-android.sh              # arm64-v8a
# ./scripts/build-android.sh x86_64     # emulator; also add x86_64 to abiFilters

cd mobile/android
gradle :app:assembleDebug
```

See `mobile/android/README.md` for details. The Kotlin wrappers live in
`com.nemotron.sdk.NemotronAgent` and `com.nemotron.sdk.NemotronPlatform`:

```kotlin
NemotronAgent.initialize(configJson)
val result = NemotronAgent.run("Take a screenshot and describe it")
val tools = NemotronAgent.getTools()

NemotronPlatform.initialize()
val output = NemotronPlatform.exec("ls -la /sdcard")
val xml = NemotronPlatform.uiDump()
NemotronPlatform.uiTap(500, 1000)
NemotronPlatform.screenshot("/sdcard/screen.png")
```

`configJson` is an `AgentConfig` JSON object with fields such as `name`,
`memory: {path}`, `llm_endpoint`, `llm_model`, `llm_api_key`, `system_prompt`,
and `planning`. The agent is process-wide; calling `initialize` again replaces
it with the new configuration.

## Repository layout

```text
crates/
  nemotron-core/      agent, tools, memory, planner, config
  nemotron-update/    client, signatures, delta patches, installer
  nemotron-ipc/       JSON-RPC protocol, transports, server, client
  nemotron-platform/  fs/process/network/ui/sensors + Android backends
  nemotron-cli/       `nemotron` binary
  nemotron-android/   JNI bindings (`libnemotron_android.so`)
  nemotron-server/    update server (Axum + SQLite)
mobile/android/       Kotlin JNI demo app
scripts/              build, install, release, Android JNI helpers
server.toml.example   update-server configuration
nemotron.toml         CLI configuration example
```

CI (`.github/workflows/ci.yml`) runs `fmt`, `clippy -D warnings`, the full test
suite, and builds the Android JNI library.

## License

MIT OR Apache-2.0
