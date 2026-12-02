package com.nemotron.sdk

/**
 * JNI surface for Android platform operations.
 *
 * UI automation shells out to `uiautomator`, `input`, `screencap`, and
 * `wm size`, so the app process needs shell-equivalent privileges (for
 * example, an app launched through Shizuku/Rish or a debuggable shell setup).
 */
object NemotronPlatform {
    init {
        System.loadLibrary("nemotron_android")
    }

    /** Capture the JavaVM and create the platform backends. */
    external fun initialize(): Boolean

    /** Run a shell command and return `{stdout, stderr, exit_code}` JSON. */
    external fun exec(command: String): String

    external fun uiDump(): String

    external fun uiTap(x: Int, y: Int): Boolean

    external fun uiSwipe(x1: Int, y1: Int, x2: Int, y2: Int, durationMs: Int): Boolean

    external fun uiType(text: String): Boolean

    external fun screenshot(path: String): Boolean

    /** Returns `{"width": n, "height": n}` JSON. */
    external fun getScreenSize(): String

    /** Sensor ids: 0 accelerometer, 1 gyroscope, 2 magnetometer, 3 light, ... 11 game rotation. */
    external fun startSensor(sensorType: Int, rateHz: Int): Boolean

    external fun readSensor(sensorType: Int): String
}
