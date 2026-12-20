package io.github.fromtherags.rsnake

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.res.Configuration
import android.graphics.Paint
import android.graphics.Typeface
import android.os.Bundle
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.text.method.LinkMovementMethod
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.termux.terminal.TerminalSession
import com.termux.view.TerminalView
import java.io.File

/**
 * Runs the rsnake executable in a Termux terminal, with touch controls sending it the same keys as a
 * keyboard would. The game itself is unmodified.
 */
class MainActivity : Activity() {
    private lateinit var session: TerminalSession
    private lateinit var terminal: TerminalView
    private var about: AlertDialog? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        session = createSession()
        showUi()
    }

    /** The layout depends on the orientation; the session, and so the game, is kept. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        showUi()
    }

    // A game must not go on in the background, and rsnake has no key which pauses without also being
    // able to resume. So freeze the process instead: the game state is left untouched. onStop would be too
    // late, as it can come several seconds after leaving the app.
    override fun onResume() {
        super.onResume()
        if (about == null) signalGame(OsConstants.SIGCONT)
    }

    override fun onPause() {
        signalGame(OsConstants.SIGSTOP)
        super.onPause()
    }

    override fun onDestroy() {
        about?.dismiss()
        session.finishIfRunning()
        super.onDestroy()
    }

    /** Google Play requires the privacy policy to be readable in the app. The game is frozen meanwhile. */
    private fun showAbout() {
        signalGame(OsConstants.SIGSTOP)
        about = AlertDialog.Builder(this)
            .setTitle("${getString(R.string.app_name)} ${packageManager.getPackageInfo(packageName, 0).versionName}")
            .setMessage(getText(R.string.about_text))
            .setPositiveButton(android.R.string.ok, null)
            .setOnDismissListener {
                about = null
                signalGame(OsConstants.SIGCONT)
            }
            .show()
            .apply { findViewById<TextView>(android.R.id.message).movementMethod = LinkMovementMethod.getInstance() }
    }

    private fun signalGame(signal: Int) {
        // The pid is 0 until the game is started, and -1 once it is finished: never signal those
        if (session.pid <= 0) return
        try {
            Os.kill(session.pid, signal)
        } catch (_: ErrnoException) {
            // Already gone: onGameFinished is about to be called
        }
    }

    private fun createSession(): TerminalSession {
        // rsnake keeps its high scores and presets in its working directory
        val gameDir = File(filesDir, "game").apply { mkdirs() }
        assets.list("").orEmpty().filter { it.endsWith(".toml") }.forEach { preset ->
            val target = File(gameDir, preset)
            if (!target.exists()) {
                assets.open(preset).use { input -> target.outputStream().use(input::copyTo) }
            }
        }
        return TerminalSession(
            File(applicationInfo.nativeLibraryDir, "librsnake.so").path,
            gameDir.path,
            arrayOf("rsnake"),
            arrayOf(
                "HOME=${filesDir.path}",
                "TMPDIR=${cacheDir.path}",
                "LANG=C.UTF-8",
                "TERM=xterm-256color",
                "COLORTERM=truecolor",
            ),
            null,
            SessionClient(onScreenChanged = { terminal.onScreenUpdated() }, onFinished = ::onGameFinished),
        )
    }

    private fun onGameFinished() {
        // After a crash, the terminal shows the error until Enter is pressed
        if (session.exitStatus == 0) finish()
    }

    private fun send(keys: String) {
        if (session.isRunning) session.write(keys) else if (keys == ENTER) finish()
    }

    private fun showUi() {
        setContentView(R.layout.activity_main)
        val root = findViewById<View>(R.id.root)
        val insets = WindowCompat.getInsetsController(window, root)
        insets.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        insets.hide(WindowInsetsCompat.Type.systemBars())

        var keyboardVisible = false
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, windowInsets ->
            val keyboard = WindowInsetsCompat.Type.ime()
            keyboardVisible = windowInsets.isVisible(keyboard)
            val padding = windowInsets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or keyboard,
            )
            view.setPadding(padding.left, padding.top, padding.right, padding.bottom)
            WindowInsetsCompat.CONSUMED
        }

        terminal = findViewById(R.id.terminal)
        terminal.setTerminalViewClient(ViewClient(session, ::finish))
        terminal.setTextSize(INITIAL_TEXT_SIZE)
        setSwipeKeys(terminal)
        terminal.addOnLayoutChangeListener { _, left, top, right, bottom, _, _, _, _ ->
            // The keyboard hides a part of the game rather than making it unreadable
            if (!keyboardVisible) terminal.setTextSize(fittingTextSize(right - left, bottom - top))
            // Only now, so that the game is started with the right terminal size
            if (terminal.currentSession == null) terminal.attachSession(session)
        }
        terminal.requestFocus()

        for ((id, keys) in KEYS) {
            setKey(findViewById(id), repeat = id in ARROWS) { send(keys) }
        }
        findViewById<View>(R.id.about).setOnClickListener { showAbout() }
        setKey(findViewById(R.id.key_keyboard), repeat = false) {
            terminal.requestFocus()
            val keyboard = WindowInsetsCompat.Type.ime()
            if (keyboardVisible) insets.hide(keyboard) else insets.show(keyboard)
        }
    }

    /** Sends the key as soon as the button is touched, as waiting for its release is too slow to play. */
    @SuppressLint("ClickableViewAccessibility") // Accessibility services use the click listener
    private fun setKey(button: View, repeat: Boolean, action: () -> Unit) {
        val repeater = object : Runnable {
            override fun run() {
                action()
                button.postDelayed(this, REPEAT_INTERVAL_MS)
            }
        }
        button.setOnClickListener { action() }
        button.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    button.isPressed = true
                    button.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    action()
                    if (repeat) button.postDelayed(repeater, REPEAT_DELAY_MS)
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    button.isPressed = false
                    button.removeCallbacks(repeater)
                }
            }
            true
        }
    }

    /**
     * Swiping sends an arrow key, once per direction: the finger can stay on the screen to chain the
     * turns, and a long swipe does not skip menu entries. Replaces the scroll and text selection
     * gestures of the terminal.
     */
    @SuppressLint("ClickableViewAccessibility")
    private fun setSwipeKeys(view: View) {
        val threshold = SWIPE_THRESHOLD_DP * resources.displayMetrics.density
        var startX = 0f
        var startY = 0f
        var lastKey: String? = null
        view.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    startX = event.x
                    startY = event.y
                    lastKey = null
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.x - startX
                    val dy = event.y - startY
                    if (maxOf(Math.abs(dx), Math.abs(dy)) >= threshold) {
                        val key = when {
                            Math.abs(dx) > Math.abs(dy) -> if (dx > 0) RIGHT else LEFT
                            else -> if (dy > 0) DOWN else UP
                        }
                        if (key != lastKey) send(key)
                        lastKey = key
                        startX = event.x
                        startY = event.y
                    }
                }
            }
            true
        }
    }

    /** Largest text size which leaves room for the widest screens of the game. */
    private fun fittingTextSize(width: Int, height: Int): Int {
        // Same metrics as TerminalRenderer
        val paint = Paint().apply { typeface = Typeface.MONOSPACE }
        return (MAX_TEXT_SIZE downTo MIN_TEXT_SIZE).firstOrNull { size ->
            paint.textSize = size.toFloat()
            width / paint.measureText("X") >= MIN_COLUMNS && height / Math.ceil(paint.fontSpacing.toDouble()) >= MIN_ROWS
        } ?: MIN_TEXT_SIZE
    }

    private companion object {
        const val UP = "\u001b[A"
        const val DOWN = "\u001b[B"
        const val RIGHT = "\u001b[C"
        const val LEFT = "\u001b[D"
        const val ENTER = "\r"

        val ARROWS = setOf(R.id.key_up, R.id.key_down, R.id.key_left, R.id.key_right)
        val KEYS = mapOf(
            R.id.key_up to UP,
            R.id.key_down to DOWN,
            R.id.key_left to LEFT,
            R.id.key_right to RIGHT,
            R.id.key_enter to ENTER,
            R.id.key_pause to "p",
            R.id.key_restart to "r",
            R.id.key_menu to "m",
            R.id.key_escape to "\u001b",
            R.id.key_save to "x",
            R.id.key_quit to "q",
        )

        const val REPEAT_DELAY_MS = 400L
        const val REPEAT_INTERVAL_MS = 80L
        const val SWIPE_THRESHOLD_DP = 24

        // The "Game over" screen is the widest one which cannot be truncated (76 columns + borders).
        // Vertically, it is the main menu and its border.
        const val MIN_COLUMNS = 78
        const val MIN_ROWS = 20
        const val INITIAL_TEXT_SIZE = 20
        const val MIN_TEXT_SIZE = 6
        const val MAX_TEXT_SIZE = 100
    }
}
