package com.nemotron.sdk

/**
 * JNI surface for the agent runtime.
 *
 * The Rust library is built as `libnemotron_android.so` by
 * `scripts/build-android.sh` and must be packaged in `jniLibs`.
 */
object NemotronAgent {
    init {
        System.loadLibrary("nemotron_android")
    }

    /** Create/replace the process-wide agent from an `AgentConfig` JSON object. */
    external fun initialize(configJson: String): Boolean

    /** Plan and execute [goal]. Returns JSON on success, or an `Error: ...` string. */
    external fun run(goal: String): String

    /** Execute one tool directly, bypassing the planner. */
    external fun step(tool: String, argsJson: String): String

    /** JSON array of available tool specifications. */
    external fun getTools(): String
}
