package app.moosync.android

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.WebResourceRequest
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import android.window.OnBackInvokedDispatcher
import org.json.JSONArray
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.concurrent.atomic.AtomicBoolean

data class WebviewAllowedKey(
    val storage: String,
    val origin: String,
    val key: String,
    val database: String?,
    val store: String?,
)

class WebViewLoginActivity : Activity() {
    private lateinit var webView: WebView
    private lateinit var urlTextView: TextView
    private lateinit var statusTextView: TextView
    private lateinit var toolbarLayout: LinearLayout

    private val handler = Handler(Looper.getMainLooper())
    private val resultDelivered = AtomicBoolean(false)
    private val capturedEntries = LinkedHashMap<String, JSONObject>()

    private var currentUrl: String = ""
    private var completionUrlPrefix: String? = null
    private var autoCompleteOnKeys: Boolean = true
    private var allowedKeys: List<WebviewAllowedKey> = emptyList()
    private var isForeground: Boolean = false

    private val pollRunnable = object : Runnable {
        override fun run() {
            if (!isForeground || resultDelivered.get()) return
            captureCookies()
            triggerJsCapture()
            handler.postDelayed(this, POLL_INTERVAL_MS)
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        activeInstance = WeakReference(this)

        val rawSpec = intent.getStringExtra(EXTRA_REQUEST_JSON).orEmpty()
        val spec = try {
            JSONObject(rawSpec)
        } catch (err: Exception) {
            Log.e(TAG, "Failed to parse WebView login spec", err)
            deliverResult(failedJson("Invalid WebView login request"))
            finish()
            return
        }

        val loginUrl = spec.optString("login_url")
        if (loginUrl.isEmpty()) {
            deliverResult(failedJson("Missing WebView login URL"))
            finish()
            return
        }
        currentUrl = loginUrl
        completionUrlPrefix = spec.optString("completion_url_prefix").takeIf { it.isNotEmpty() && it != "null" }
        autoCompleteOnKeys = spec.optBoolean("auto_complete_on_keys", true)
        allowedKeys = parseAllowedKeys(spec.optJSONArray("allowed_keys"))

        val themeObj = spec.optJSONObject("theme")
        val primaryColor = parseColor(themeObj?.optString("primary"), "#1e1e2e")
        val secondaryColor = parseColor(themeObj?.optString("secondary"), "#282838")
        val accentColor = parseColor(themeObj?.optString("accent"), "#65cb88")
        val textPrimary = parseColor(themeObj?.optString("text_primary"), "#ffffff")
        val textSecondary = parseColor(themeObj?.optString("text_secondary"), "#b8b8c8")
        val dividerColor = parseColor(themeObj?.optString("divider"), "#3f3f52")

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(primaryColor)
        }

        webView = WebView(this).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f,
            )
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.databaseEnabled = true
            val userAgent = spec.optString("user_agent").takeIf { it.isNotEmpty() && it != "null" }
            if (userAgent != null) {
                settings.userAgentString = userAgent
            }
            addJavascriptInterface(StorageBridge(), "MoosyncWebviewBridge")
            webViewClient = createWebViewClient()
        }
        root.addView(webView)

        toolbarLayout = buildBottomToolbar(
            primaryColor = primaryColor,
            secondaryColor = secondaryColor,
            accentColor = accentColor,
            textPrimary = textPrimary,
            textSecondary = textSecondary,
            dividerColor = dividerColor,
        )
        root.addView(toolbarLayout)
        setContentView(root)
        applyBottomInsets(toolbarLayout)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
            ) {
                handleBackPress()
            }
        }

        clearEphemeralData()
        updateToolbar()
        webView.loadUrl(loginUrl)
    }

    private fun buildBottomToolbar(
        primaryColor: Int,
        secondaryColor: Int,
        accentColor: Int,
        textPrimary: Int,
        textSecondary: Int,
        dividerColor: Int,
    ): LinearLayout {
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(secondaryColor)
        }
        val divider = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(1),
            )
            setBackgroundColor(dividerColor)
        }
        bar.addView(divider)

        val content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(8), dp(12), dp(10))
        }

        urlTextView = TextView(this).apply {
            textSize = 12f
            setTextColor(accentColor)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setPadding(dp(12), dp(6), dp(12), dp(6))
            background = GradientDrawable().apply {
                setColor(primaryColor)
                cornerRadius = dp(999).toFloat()
                setStroke(dp(1), dividerColor)
            }
        }
        content.addView(
            urlTextView,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ),
        )

        val actionRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(8), 0, 0)
        }

        statusTextView = TextView(this).apply {
            textSize = 12f
            setTextColor(textSecondary)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        actionRow.addView(statusTextView)

        val cancelButton = Button(this).apply {
            text = "Cancel"
            isAllCaps = false
            setTextColor(textPrimary)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(dp(16), dp(6), dp(16), dp(6))
            background = GradientDrawable().apply {
                setColor(Color.TRANSPARENT)
                cornerRadius = dp(999).toFloat()
                setStroke(dp(1), dividerColor)
            }
            setOnClickListener {
                deliverResult(cancelledJson())
                finish()
            }
        }
        val cancelParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT,
            LinearLayout.LayoutParams.WRAP_CONTENT,
        ).apply { marginEnd = dp(8) }
        actionRow.addView(cancelButton, cancelParams)

        val doneButton = Button(this).apply {
            text = "Done"
            isAllCaps = false
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.parseColor("#111111"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(dp(18), dp(6), dp(18), dp(6))
            background = GradientDrawable().apply {
                setColor(accentColor)
                cornerRadius = dp(999).toFloat()
            }
            setOnClickListener {
                captureCookies()
                completeAndFinish(currentUrl)
            }
        }
        actionRow.addView(
            doneButton,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ),
        )

        content.addView(actionRow)
        bar.addView(content)
        return bar
    }

    private fun applyBottomInsets(bar: LinearLayout) {
        bar.setOnApplyWindowInsetsListener { view, insets ->
            val bottomPadding = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                insets.getInsets(WindowInsets.Type.systemBars()).bottom
            } else {
                @Suppress("DEPRECATION")
                insets.systemWindowInsetBottom
            }
            view.setPadding(0, 0, 0, bottomPadding)
            insets
        }
    }

    private fun createWebViewClient(): WebViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
            val uri = request?.url ?: return false
            val targetUrl = uri.toString()
            if (isCompletionUrl(targetUrl)) {
                currentUrl = targetUrl
                captureCookies()
                completeAndFinish(targetUrl)
                return true
            }
            return !isAllowedNavigation(targetUrl)
        }

        override fun onPageFinished(view: WebView?, url: String?) {
            super.onPageFinished(view, url)
            if (!url.isNullOrEmpty()) {
                currentUrl = url
            }
            captureCookies()
            triggerJsCapture()
            updateToolbar()
            maybeAutoComplete()
        }
    }

    private inner class StorageBridge {
        @JavascriptInterface
        fun onStorageCaptured(payloadJson: String) {
            handler.post {
                if (resultDelivered.get()) return@post
                try {
                    val payload = JSONObject(payloadJson)
                    val entries = payload.optJSONArray("entries") ?: return@post
                    for (index in 0 until entries.length()) {
                        val entry = entries.optJSONObject(index) ?: continue
                        val value = entry.optString("value")
                        if (value.isNotEmpty()) {
                            val mapKey = entryIdentityKey(
                                storage = entry.optString("storage"),
                                origin = entry.optString("origin"),
                                database = entry.optString("database").takeIf { it.isNotEmpty() && it != "null" },
                                store = entry.optString("store").takeIf { it.isNotEmpty() && it != "null" },
                                key = entry.optString("key"),
                            )
                            capturedEntries[mapKey] = entry
                        }
                    }
                    updateToolbar()
                    maybeAutoComplete()
                } catch (err: Exception) {
                    Log.w(TAG, "Failed to parse captured storage JSON", err)
                }
            }
        }
    }

    private fun captureCookies() {
        val cookieManager = CookieManager.getInstance()
        val byOrigin = allowedKeys
            .filter { it.storage == "cookie" }
            .groupBy({ it.origin }, { it.key })

        for ((origin, names) in byOrigin) {
            val header = cookieManager.getCookie(origin) ?: continue
            val matched = filterCookieHeader(header, names.toSet())
            for ((name, value) in matched) {
                val entry = JSONObject().apply {
                    put("storage", "cookie")
                    put("origin", origin)
                    put("key", name)
                    put("database", JSONObject.NULL)
                    put("store", JSONObject.NULL)
                    put("value", value)
                }
                capturedEntries[entryIdentityKey("cookie", origin, null, null, name)] = entry
            }
        }
        updateToolbar()
        maybeAutoComplete()
    }

    private fun triggerJsCapture() {
        val origin = normalizeOrigin(currentUrl) ?: return
        val localKeys = allowedKeys
            .filter { it.storage == "local_storage" && it.origin == origin }
            .map { it.key }
        val indexedTargets = allowedKeys
            .filter { it.storage == "indexed_db" && it.origin == origin && it.database != null && it.store != null }

        if (localKeys.isEmpty() && indexedTargets.isEmpty()) return

        val localJson = JSONArray(localKeys).toString()
        val idbJson = JSONArray().apply {
            for (target in indexedTargets) {
                put(
                    JSONObject().apply {
                        put("database", target.database)
                        put("store", target.store)
                        put("key", target.key)
                    },
                )
            }
        }.toString()
        val originJson = JSONObject.quote(origin)

        val script = """
            (async () => {
              const expectedOrigin = $originJson;
              if (window.location.origin !== expectedOrigin) return;
              const entries = [];
              for (const key of $localJson) {
                try {
                  const val = window.localStorage.getItem(key);
                  if (val !== null && val !== undefined && val !== "") {
                    entries.push({ storage: "local_storage", origin: expectedOrigin, key, database: null, store: null, value: String(val) });
                  }
                } catch (_e) {}
              }
              const readIdb = (target) => new Promise((resolve) => {
                let created = false;
                try {
                  const req = window.indexedDB.open(target.database);
                  req.onupgradeneeded = () => { created = true; try { req.transaction.abort(); } catch (_e) {} };
                  req.onerror = () => resolve(null);
                  req.onblocked = () => resolve(null);
                  req.onsuccess = () => {
                    const db = req.result;
                    if (created || !db.objectStoreNames.contains(target.store)) { db.close(); resolve(null); return; }
                    try {
                      const tx = db.transaction(target.store, "readonly");
                      const getReq = tx.objectStore(target.store).get(target.key);
                      getReq.onerror = () => { db.close(); resolve(null); };
                      getReq.onsuccess = () => {
                        const raw = getReq.result;
                        db.close();
                        if (raw === undefined || raw === null) { resolve(null); return; }
                        const val = typeof raw === "string" ? raw : JSON.stringify(raw);
                        if (val && val !== "") {
                          resolve({ storage: "indexed_db", origin: expectedOrigin, key: target.key, database: target.database, store: target.store, value: val });
                        } else { resolve(null); }
                      };
                    } catch (_e) { db.close(); resolve(null); }
                  };
                } catch (_e) { resolve(null); }
              });
              for (const target of $idbJson) {
                const entry = await readIdb(target);
                if (entry !== null) entries.push(entry);
              }
              MoosyncWebviewBridge.onStorageCaptured(JSON.stringify({ entries }));
            })();
        """.trimIndent()
        webView.evaluateJavascript(script, null)
    }

    private fun updateToolbar() {
        urlTextView.text = currentUrl
        statusTextView.text = if (allowedKeys.isNotEmpty()) {
            "${capturedEntries.size} / ${allowedKeys.size} keys captured"
        } else {
            "Waiting for sign-in redirect..."
        }
    }

    private fun maybeAutoComplete() {
        if (autoCompleteOnKeys && allowedKeys.isNotEmpty() && capturedEntries.size >= allowedKeys.size) {
            completeAndFinish(currentUrl)
        }
    }

    private fun completeAndFinish(finalUrl: String) {
        val entriesArray = JSONArray()
        for (entry in capturedEntries.values) {
            entriesArray.put(entry)
        }
        val json = JSONObject().apply {
            put("status", "completed")
            put("final_url", finalUrl)
            put("captured_keys", entriesArray)
        }.toString()
        deliverResult(json)
        finish()
    }

    private fun deliverResult(json: String) {
        if (resultDelivered.compareAndSet(false, true)) {
            try {
                NativeBridge.nativeOnWebviewLoginResult(json)
            } catch (err: UnsatisfiedLinkError) {
                Log.e(TAG, "nativeOnWebviewLoginResult not registered", err)
            }
        }
    }

    private fun isCompletionUrl(url: String): Boolean {
        if (url.startsWith("moosync://")) return true
        return completionUrlPrefix?.let { url.startsWith(it) } ?: false
    }

    private fun clearEphemeralData() {
        try {
            val cookieManager = CookieManager.getInstance()
            cookieManager.removeAllCookies(null)
            cookieManager.flush()
            WebStorage.getInstance().deleteAllData()
            webView.clearCache(true)
            webView.clearHistory()
        } catch (err: Exception) {
            Log.w(TAG, "Failed clearing ephemeral WebView data", err)
        }
    }

    private fun dp(value: Int): Int =
        (value * resources.displayMetrics.density).toInt()

    private fun parseColor(raw: String?, fallback: String): Int =
        try {
            Color.parseColor(if (!raw.isNullOrEmpty()) raw else fallback)
        } catch (_: Exception) {
            Color.parseColor(fallback)
        }

    override fun onResume() {
        super.onResume()
        isForeground = true
        handler.postDelayed(pollRunnable, POLL_INTERVAL_MS)
    }

    override fun onPause() {
        isForeground = false
        handler.removeCallbacks(pollRunnable)
        super.onPause()
    }

    private fun handleBackPress() {
        if (::webView.isInitialized && webView.canGoBack()) {
            webView.goBack()
            return
        }
        deliverResult(cancelledJson())
        finish()
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        handleBackPress()
    }

    override fun onDestroy() {
        isForeground = false
        handler.removeCallbacks(pollRunnable)
        deliverResult(cancelledJson())
        if (::webView.isInitialized) {
            clearEphemeralData()
            webView.destroy()
        }
        if (activeInstance?.get() === this) {
            activeInstance = null
        }
        super.onDestroy()
    }

    companion object {
        private const val TAG = "MoosyncWebViewLogin"
        private const val EXTRA_REQUEST_JSON = "moosync_webview_request_json"
        private const val POLL_INTERVAL_MS = 1000L

        @Volatile
        private var activeInstance: WeakReference<WebViewLoginActivity>? = null

        @JvmStatic
        fun launch(context: Context, requestJson: String) {
            val intent = Intent(context, WebViewLoginActivity::class.java).apply {
                putExtra(EXTRA_REQUEST_JSON, requestJson)
                if (context !is Activity) {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
            }
            if (context is Activity) {
                context.runOnUiThread {
                    context.startActivity(intent)
                }
            } else {
                context.startActivity(intent)
            }
        }

        @JvmStatic
        fun cancelActive() {
            val current = activeInstance?.get() ?: return
            current.runOnUiThread {
                current.deliverResult(cancelledJson())
                current.finish()
            }
        }

        fun filterCookieHeader(cookieHeader: String, allowedNames: Set<String>): Map<String, String> {
            val matched = LinkedHashMap<String, String>()
            for (part in cookieHeader.split(';')) {
                val separator = part.indexOf('=')
                if (separator <= 0) continue
                val name = part.substring(0, separator).trim()
                val value = part.substring(separator + 1).trim()
                if (allowedNames.contains(name) && value.isNotEmpty()) {
                    matched[name] = value
                }
            }
            return matched
        }

        fun isAllowedNavigation(url: String): Boolean =
            url.startsWith("https://") ||
                url.startsWith("http://") ||
                url == "about:blank" ||
                url.startsWith("moosync://")

        internal fun normalizeOrigin(raw: String): String? {
            return try {
                val uri = Uri.parse(raw)
                val scheme = uri.scheme ?: return null
                val host = uri.host ?: return null
                val portSuffix = if (uri.port != -1) ":${uri.port}" else ""
                "$scheme://$host$portSuffix"
            } catch (_: Exception) {
                null
            }
        }

        private fun parseAllowedKeys(array: JSONArray?): List<WebviewAllowedKey> {
            if (array == null) return emptyList()
            val keys = ArrayList<WebviewAllowedKey>(array.length())
            for (index in 0 until array.length()) {
                val item = array.optJSONObject(index) ?: continue
                keys.add(
                    WebviewAllowedKey(
                        storage = item.optString("storage"),
                        origin = item.optString("origin"),
                        key = item.optString("key"),
                        database = item.optString("database").takeIf { it.isNotEmpty() && it != "null" },
                        store = item.optString("store").takeIf { it.isNotEmpty() && it != "null" },
                    ),
                )
            }
            return keys
        }

        private fun entryIdentityKey(
            storage: String,
            origin: String,
            database: String?,
            store: String?,
            key: String,
        ): String = "$storage|$origin|${database.orEmpty()}|${store.orEmpty()}|$key"

        private fun cancelledJson(): String = """{"status":"cancelled"}"""

        private fun failedJson(message: String): String =
            JSONObject().apply {
                put("status", "failed")
                put("message", message)
            }.toString()
    }
}
