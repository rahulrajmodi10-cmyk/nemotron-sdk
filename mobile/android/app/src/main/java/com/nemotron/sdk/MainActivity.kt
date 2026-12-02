package com.nemotron.sdk

import android.app.Activity
import android.os.Bundle
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.io.File

class MainActivity : Activity() {
    private lateinit var scroll: ScrollView
    private lateinit var output: TextView
    private lateinit var endpointInput: EditText
    private lateinit var modelInput: EditText
    private lateinit var apiKeyInput: EditText
    private lateinit var goalInput: EditText
    private lateinit var toolInput: EditText
    private lateinit var argsInput: EditText
    private lateinit var commandInput: EditText
    private lateinit var tapInput: EditText
    private lateinit var sensorInput: EditText
    private lateinit var initializeButton: Button

    private val prefs by lazy { getSharedPreferences("nemotron", MODE_PRIVATE) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        scroll = findViewById(R.id.rootScroll)
        output = findViewById(R.id.outputText)
        endpointInput = findViewById(R.id.endpointInput)
        modelInput = findViewById(R.id.modelInput)
        apiKeyInput = findViewById(R.id.apiKeyInput)
        goalInput = findViewById(R.id.goalInput)
        toolInput = findViewById(R.id.toolInput)
        argsInput = findViewById(R.id.argsInput)
        commandInput = findViewById(R.id.commandInput)
        tapInput = findViewById(R.id.tapInput)
        sensorInput = findViewById(R.id.sensorInput)
        initializeButton = findViewById(R.id.initializeButton)

        endpointInput.setText(prefs.getString("endpoint", ""))
        modelInput.setText(prefs.getString("model", ""))
        apiKeyInput.setText(prefs.getString("api_key", ""))

        initializeButton.setOnClickListener { initializeAgent() }

        findViewById<Button>(R.id.toolsButton).setOnClickListener {
            runNative("getTools") { NemotronAgent.getTools() }
        }
        findViewById<Button>(R.id.runButton).setOnClickListener {
            val goal = goalInput.text.toString().trim()
            if (goal.isEmpty()) {
                appendLog("Enter a goal first.")
            } else {
                runNative("run") { NemotronAgent.run(goal) }
            }
        }
        findViewById<Button>(R.id.stepButton).setOnClickListener {
            val tool = toolInput.text.toString().trim()
            if (tool.isEmpty()) {
                appendLog("Enter a tool name first.")
                return@setOnClickListener
            }
            val args = argsInput.text.toString().ifBlank { "{}" }
            runNative("step($tool)") { NemotronAgent.step(tool, args) }
        }
        findViewById<Button>(R.id.execButton).setOnClickListener {
            val command = commandInput.text.toString().trim()
            if (command.isEmpty()) {
                appendLog("Enter a shell command first.")
            } else {
                runNative("exec") { NemotronPlatform.exec(command) }
            }
        }
        findViewById<Button>(R.id.uiDumpButton).setOnClickListener {
            runNative("uiDump") { NemotronPlatform.uiDump() }
        }
        findViewById<Button>(R.id.screenSizeButton).setOnClickListener {
            runNative("getScreenSize") { NemotronPlatform.getScreenSize() }
        }
        findViewById<Button>(R.id.tapButton).setOnClickListener {
            try {
                val (x, y) = parsePoint(tapInput.text.toString())
                runNative("tap($x, $y)") {
                    booleanResult("tap", NemotronPlatform.uiTap(x, y))
                }
            } catch (e: IllegalArgumentException) {
                appendLog(e.message ?: "Invalid tap coordinates")
            }
        }
        findViewById<Button>(R.id.screenshotButton).setOnClickListener {
            val dir = getExternalFilesDir(null) ?: filesDir
            val path = File(dir, "nemotron-screenshot.png").absolutePath
            runNative("screenshot") {
                booleanResult("screenshot -> $path", NemotronPlatform.screenshot(path))
            }
        }
        findViewById<Button>(R.id.startSensorButton).setOnClickListener {
            try {
                val sensor = parseSensorId()
                runNative("startSensor($sensor)") {
                    booleanResult("startSensor", NemotronPlatform.startSensor(sensor, 10))
                }
            } catch (e: IllegalArgumentException) {
                appendLog(e.message ?: "Invalid sensor id")
            }
        }
        findViewById<Button>(R.id.readSensorButton).setOnClickListener {
            try {
                val sensor = parseSensorId()
                runNative("readSensor($sensor)") { NemotronPlatform.readSensor(sensor) }
            } catch (e: IllegalArgumentException) {
                appendLog(e.message ?: "Invalid sensor id")
            }
        }
        findViewById<Button>(R.id.clearButton).setOnClickListener {
            output.text = ""
        }

        appendLog("Loaded libnemotron_android.so")
        try {
            val ready = NemotronPlatform.initialize()
            appendLog(booleanResult("platform initialize", ready))
        } catch (t: Throwable) {
            appendLog("JNI load failed: ${t.javaClass.simpleName}: ${t.message}")
            appendLog(
                "Build the shared library with scripts/build-android.sh and " +
                    "sync it into app/src/main/jniLibs/.",
            )
        }
    }

    private fun initializeAgent() {
        prefs.edit()
            .putString("endpoint", endpointInput.text.toString().trim())
            .putString("model", modelInput.text.toString().trim())
            .putString("api_key", apiKeyInput.text.toString())
            .apply()

        val config = JSONObject()
            .put("name", "android-agent")
            .put("system_prompt", "You are Nemotron, an Android automation agent.")
            .put("memory", JSONObject().put("path", File(filesDir, "memory").absolutePath))

        val endpoint = endpointInput.text.toString().trim()
        val model = modelInput.text.toString().trim()
        val apiKey = apiKeyInput.text.toString()
        if (endpoint.isNotEmpty()) {
            config.put("llm_endpoint", endpoint)
        }
        if (model.isNotEmpty()) {
            config.put("llm_model", model)
        }
        if (apiKey.isNotEmpty()) {
            config.put("llm_api_key", apiKey)
        }

        val configJson = config.toString()
        appendLog("> initialize agent")
        Thread {
            try {
                val ok = NemotronAgent.initialize(configJson)
                appendLog(booleanResult("agent initialize", ok))
                if (ok) {
                    runOnUiThread { initializeButton.isEnabled = false }
                }
            } catch (t: Throwable) {
                appendLog("initialize failed: ${t.javaClass.simpleName}: ${t.message}")
            }
        }.start()
    }

    private fun runNative(label: String, block: () -> String) {
        appendLog("> $label")
        Thread {
            val message = try {
                block()
            } catch (t: Throwable) {
                "ERROR: ${t.javaClass.simpleName}: ${t.message}"
            }
            appendLog(message)
        }.start()
    }

    private fun booleanResult(label: String, ok: Boolean): String =
        "$label: ${if (ok) "ok" else "failed"}"

    private fun parsePoint(raw: String): Pair<Int, Int> {
        val parts = raw.split(',', ' ', '\t').map { it.trim() }.filter { it.isNotEmpty() }
        require(parts.size == 2) { "Tap coordinates must be x,y" }
        val x = parts[0].toIntOrNull() ?: throw IllegalArgumentException("Invalid x coordinate")
        val y = parts[1].toIntOrNull() ?: throw IllegalArgumentException("Invalid y coordinate")
        return x to y
    }

    private fun parseSensorId(): Int {
        val id = sensorInput.text.toString().trim().toIntOrNull()
            ?: throw IllegalArgumentException("Sensor id must be a number from 0 to 11")
        require(id in 0..11) { "Sensor id must be 0..11" }
        return id
    }

    private fun appendLog(message: String) {
        runOnUiThread {
            if (output.text.isNotEmpty()) {
                output.append("\n")
            }
            output.append(message)
            scroll.post { scroll.fullScroll(View.FOCUS_DOWN) }
        }
    }
}
