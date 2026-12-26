package com.thevampvs.wormhole;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.DownloadManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.media.projection.MediaProjectionManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.OpenableColumns;
import android.speech.RecognizerIntent;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.JavascriptInterface;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.google.zxing.integration.android.IntentIntegrator;
import com.google.zxing.integration.android.IntentResult;

import org.json.JSONObject;

import java.io.DataOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

public class MainActivity extends Activity {
    private static final String PREFS = "wormhole_prefs";
    private static final String KEY_URL = "last_url";
    private static final String KEY_MAC = "last_mac";
    private static final String KEY_HOST = "last_host";
    private static final String KEY_TOKEN = "last_token";

    private static final int REQ_FILE_CHOOSER = 1001;
    private static final int REQ_CAMERA = 1002;
    private static final int REQ_SCREEN_CAST = 1003;
    private static final int REQ_VOICE = 1004;
    private static final int DISCOVERY_PORT = 7879;

    private FrameLayout root;
    private WebView webView;
    private LinearLayout connectPanel;
    private EditText urlInput;
    private TextView statusLabel;
    private Button retryBtn;
    private Button discoverBtn;
    private Button wolBtn;
    private ValueCallback<Uri[]> fileCallback;
    private String currentUrl = "";
    private String savedMac = "";
    private String savedHost = "";
    private String savedToken = "";
    private boolean pageFailed = false;
    private boolean triedAutoDiscover = false;

    @SuppressLint({"SetJavaScriptEnabled", "JavascriptInterface"})
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        SharedPreferences prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        currentUrl = prefs.getString(KEY_URL, "");
        savedMac = prefs.getString(KEY_MAC, "");
        savedHost = prefs.getString(KEY_HOST, "");
        savedToken = prefs.getString(KEY_TOKEN, "");

        // Handle "Share -> Wormhole" intents directly without opening the full UI
        if (handleShareIntent(getIntent())) {
            return;
        }

        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);

        webView = new WebView(this);
        webView.setBackgroundColor(Color.BLACK);
        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setDatabaseEnabled(true);
        settings.setCacheMode(WebSettings.LOAD_DEFAULT);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_ALWAYS_ALLOW);
        settings.setMediaPlaybackRequiresUserGesture(false);

        webView.addJavascriptInterface(new WormholeBridge(), "WormholeApp");

        webView.setDownloadListener((url, userAgent, contentDisposition, mimetype, contentLength) -> {
            try {
                DownloadManager.Request req = new DownloadManager.Request(Uri.parse(url));
                if (savedToken != null && !savedToken.isEmpty()) {
                    req.addRequestHeader("X-Wormhole-Token", savedToken);
                }
                req.setMimeType(mimetype);
                String fileName = URLUtil.guessFileName(url, contentDisposition, mimetype);
                if (fileName == null || fileName.isEmpty()) {
                    fileName = "wormhole-file";
                }
                req.setTitle(fileName);
                req.setDescription("Загрузка с ПК");
                req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
                req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, fileName);
                DownloadManager dm = (DownloadManager) getSystemService(DOWNLOAD_SERVICE);
                if (dm != null) {
                    dm.enqueue(req);
                    Toast.makeText(this, "Скачивание: " + fileName, Toast.LENGTH_SHORT).show();
                }
            } catch (Throwable t) {
                Toast.makeText(this, "Ошибка загрузки: " + t.getMessage(), Toast.LENGTH_LONG).show();
            }
        });

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                super.onPageFinished(view, url);
                if (!pageFailed) {
                    triedAutoDiscover = false;
                    connectPanel.setVisibility(View.GONE);
                    webView.setVisibility(View.VISIBLE);
                    notifyCastState(ScreenCastService.isRunning);
                }
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                super.onReceivedError(view, request, error);
                if (request.isForMainFrame()) {
                    pageFailed = true;
                    if (!triedAutoDiscover && savedToken != null && !savedToken.isEmpty()) {
                        triedAutoDiscover = true;
                        showConnectPanel("Поиск ПК в Wi-Fi…", true);
                        discoverPcOnLan(true);
                    } else {
                        showConnectPanel("ПК недоступен.\nПроверьте, что Wormhole запущен и вы в одной Wi-Fi сети.", true);
                    }
                }
            }
        });

        webView.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(
                    WebView view,
                    ValueCallback<Uri[]> filePathCallback,
                    FileChooserParams fileChooserParams
            ) {
                if (fileCallback != null) {
                    fileCallback.onReceiveValue(null);
                }
                fileCallback = filePathCallback;
                Intent intent = new Intent(Intent.ACTION_GET_CONTENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
                intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                try {
                    startActivityForResult(Intent.createChooser(intent, "Выберите файлы"), REQ_FILE_CHOOSER);
                    return true;
                } catch (Exception e) {
                    fileCallback = null;
                    Toast.makeText(MainActivity.this, "Не удалось открыть выбор файлов", Toast.LENGTH_SHORT).show();
                    return false;
                }
            }
        });

        root.addView(webView, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
        ));

        connectPanel = buildConnectPanel();
        root.addView(connectPanel, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
        ));

        setContentView(root);

        if (!currentUrl.isEmpty()) {
            urlInput.setText(currentUrl);
            connectTo(currentUrl);
        } else {
            showConnectPanel("Отсканируйте QR-код на ПК", false);
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        handleShareIntent(intent);
    }

    private String getBaseUrl() {
        if (currentUrl == null || currentUrl.isEmpty()) return "";
        try {
            Uri u = Uri.parse(currentUrl);
            int port = u.getPort();
            return u.getScheme() + "://" + u.getHost() + (port > 0 ? ":" + port : "");
        } catch (Throwable t) {
            return "";
        }
    }

    private boolean handleShareIntent(Intent intent) {
        if (intent == null) return false;
        String action = intent.getAction();
        if (!Intent.ACTION_SEND.equals(action) && !Intent.ACTION_SEND_MULTIPLE.equals(action)) {
            return false;
        }
        final String base = getBaseUrl();
        final String tok = savedToken;
        if (base.isEmpty() || tok.isEmpty()) {
            Toast.makeText(this, "Сначала подключитесь к ПК в Wormhole", Toast.LENGTH_LONG).show();
            return false;
        }

        final String type = intent.getType() != null ? intent.getType() : "";
        if (Intent.ACTION_SEND.equals(action) && type.startsWith("text/")) {
            final String text = intent.getStringExtra(Intent.EXTRA_TEXT);
            if (text == null || text.trim().isEmpty()) {
                finish();
                return true;
            }
            new Thread(() -> {
                String trimmed = text.trim();
                boolean isUrl = trimmed.startsWith("http://") || trimmed.startsWith("https://");
                try {
                    String endpoint = isUrl ? "/api/open-url" : "/api/clipboard";
                    JSONObject obj = new JSONObject();
                    obj.put(isUrl ? "url" : "text", trimmed);
                    byte[] body = obj.toString().getBytes(StandardCharsets.UTF_8);
                    HttpURLConnection conn = (HttpURLConnection) new URL(base + endpoint).openConnection();
                    conn.setRequestMethod("POST");
                    conn.setConnectTimeout(3000);
                    conn.setReadTimeout(3000);
                    conn.setDoOutput(true);
                    conn.setRequestProperty("X-Wormhole-Token", tok);
                    conn.setRequestProperty("Content-Type", "application/json");
                    OutputStream os = conn.getOutputStream();
                    os.write(body);
                    os.flush();
                    os.close();
                    int code = conn.getResponseCode();
                    conn.disconnect();
                    String msg = code >= 200 && code < 300
                            ? (isUrl ? "Ссылка открыта на ПК" : "Текст в буфере ПК")
                            : "Ошибка отправки (" + code + ")";
                    runOnUiThread(() -> {
                        Toast.makeText(this, msg, Toast.LENGTH_SHORT).show();
                        finish();
                    });
                } catch (Throwable t) {
                    runOnUiThread(() -> {
                        Toast.makeText(this, "ПК недоступен", Toast.LENGTH_SHORT).show();
                        finish();
                    });
                }
            }).start();
            return true;
        }

        // Files / photos share
        final List<Uri> uris = new ArrayList<>();
        if (Intent.ACTION_SEND.equals(action)) {
            Uri single = intent.getParcelableExtra(Intent.EXTRA_STREAM);
            if (single != null) uris.add(single);
        } else {
            ArrayList<Uri> multi = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if (multi != null) uris.addAll(multi);
        }
        if (uris.isEmpty()) {
            finish();
            return true;
        }
        Toast.makeText(this, "Отправка на ПК: " + uris.size() + " файл(ов)…", Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            int okCount = uploadSharedUris(base, tok, uris);
            runOnUiThread(() -> {
                Toast.makeText(this, okCount > 0
                        ? "Сохранено в Downloads на ПК: " + okCount
                        : "Ошибка отправки файлов", Toast.LENGTH_LONG).show();
                finish();
            });
        }).start();
        return true;
    }

    private int uploadSharedUris(String base, String tok, List<Uri> uris) {
        String boundary = "----WormholeBoundary" + System.currentTimeMillis();
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(base + "/api/upload").openConnection();
            conn.setRequestMethod("POST");
            conn.setConnectTimeout(4000);
            conn.setReadTimeout(30000);
            conn.setDoOutput(true);
            conn.setChunkedStreamingMode(64 * 1024);
            conn.setRequestProperty("X-Wormhole-Token", tok);
            conn.setRequestProperty("Content-Type", "multipart/form-data; boundary=" + boundary);

            DataOutputStream out = new DataOutputStream(conn.getOutputStream());
            byte[] buf = new byte[32 * 1024];
            int sent = 0;
            for (Uri uri : uris) {
                String name = queryDisplayName(uri);
                out.writeBytes("--" + boundary + "\r\n");
                out.writeBytes("Content-Disposition: form-data; name=\"files\"; filename=\"" + name + "\"\r\n");
                out.writeBytes("Content-Type: application/octet-stream\r\n\r\n");
                try (InputStream is = getContentResolver().openInputStream(uri)) {
                    if (is != null) {
                        int n;
                        while ((n = is.read(buf)) != -1) {
                            out.write(buf, 0, n);
                        }
                        sent++;
                    }
                }
                out.writeBytes("\r\n");
            }
            out.writeBytes("--" + boundary + "--\r\n");
            out.flush();
            out.close();
            int code = conn.getResponseCode();
            return (code >= 200 && code < 300) ? sent : 0;
        } catch (Throwable t) {
            return 0;
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    private String queryDisplayName(Uri uri) {
        try (Cursor c = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                String s = c.getString(0);
                if (s != null && !s.isEmpty()) return s.replace("\"", "_");
            }
        } catch (Throwable ignored) {}
        String last = uri.getLastPathSegment();
        return (last != null && !last.isEmpty()) ? last.replace("\"", "_") : "shared.bin";
    }

    private LinearLayout buildConnectPanel() {
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setGravity(Gravity.CENTER);
        panel.setBackgroundColor(Color.BLACK);
        int pad = dp(24);
        panel.setPadding(pad, pad, pad, pad);

        ImageView logo = new ImageView(this);
        logo.setImageResource(R.mipmap.ic_launcher);
        LinearLayout.LayoutParams logoLp = new LinearLayout.LayoutParams(dp(76), dp(76));
        logoLp.bottomMargin = dp(16);
        panel.addView(logo, logoLp);

        statusLabel = new TextView(this);
        statusLabel.setTextColor(Color.parseColor("#8A8A93"));
        statusLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        statusLabel.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams stLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        stLp.bottomMargin = dp(24);
        panel.addView(statusLabel, stLp);

        Button scanBtn = makeButton("Сканировать QR-код", "#FFFFFF", "#000000");
        scanBtn.setOnClickListener(v -> launchQrScanner());
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(50)
        );
        btnLp.bottomMargin = dp(10);
        panel.addView(scanBtn, btnLp);

        discoverBtn = makeButton("Найти ПК в Wi-Fi", "#16161A", "#F4F4F6");
        discoverBtn.setVisibility(savedToken.isEmpty() ? View.GONE : View.VISIBLE);
        discoverBtn.setOnClickListener(v -> discoverPcOnLan(false));
        LinearLayout.LayoutParams discLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(46)
        );
        discLp.bottomMargin = dp(10);
        panel.addView(discoverBtn, discLp);

        retryBtn = makeButton("Повторить", "#16161A", "#A8C7FA");
        retryBtn.setVisibility(View.GONE);
        retryBtn.setOnClickListener(v -> {
            if (!currentUrl.isEmpty()) connectTo(currentUrl);
        });
        LinearLayout.LayoutParams retryLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(46)
        );
        retryLp.bottomMargin = dp(10);
        panel.addView(retryBtn, retryLp);

        wolBtn = makeButton("Разбудить ПК (Wake-on-LAN)", "#121F18", "#34D399");
        wolBtn.setVisibility(savedMac.isEmpty() ? View.GONE : View.VISIBLE);
        wolBtn.setOnClickListener(v -> sendWakeOnLan());
        LinearLayout.LayoutParams wolLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(46)
        );
        wolLp.bottomMargin = dp(20);
        panel.addView(wolBtn, wolLp);

        urlInput = new EditText(this);
        urlInput.setHint("http://192.168.x.x:7878/?t=...");
        urlInput.setHintTextColor(Color.parseColor("#52525B"));
        urlInput.setTextColor(Color.WHITE);
        urlInput.setSingleLine(true);
        urlInput.setInputType(InputType.TYPE_TEXT_VARIATION_URI);
        urlInput.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        urlInput.setPadding(dp(14), dp(12), dp(14), dp(12));
        GradientDrawable inputBg = new GradientDrawable();
        inputBg.setColor(Color.parseColor("#111113"));
        inputBg.setCornerRadius(dp(14));
        inputBg.setStroke(dp(1), Color.parseColor("#26262B"));
        urlInput.setBackground(inputBg);
        LinearLayout.LayoutParams inLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        inLp.bottomMargin = dp(10);
        panel.addView(urlInput, inLp);

        Button connectBtn = makeButton("Подключиться вручную", "#16161A", "#F4F4F6");
        connectBtn.setOnClickListener(v -> {
            String raw = urlInput.getText().toString().trim();
            if (raw.isEmpty()) {
                Toast.makeText(this, "Введите адрес из окна на ПК", Toast.LENGTH_SHORT).show();
                return;
            }
            if (!raw.startsWith("http://") && !raw.startsWith("https://")) {
                raw = "http://" + raw;
            }
            connectTo(raw);
        });
        panel.addView(connectBtn, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(46)
        ));

        return panel;
    }

    private Button makeButton(String text, String bgHex, String textHex) {
        Button b = new Button(this);
        b.setText(text);
        b.setAllCaps(false);
        b.setTextColor(Color.parseColor(textHex));
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        b.setTypeface(Typeface.DEFAULT_BOLD);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(Color.parseColor(bgHex));
        bg.setCornerRadius(dp(14));
        if ("#16161A".equals(bgHex)) {
            bg.setStroke(dp(1), Color.parseColor("#26262B"));
        } else if ("#121F18".equals(bgHex)) {
            bg.setStroke(dp(1), Color.parseColor("#224934"));
        }
        b.setBackground(bg);
        return b;
    }

    private void showConnectPanel(String message, boolean showRetry) {
        statusLabel.setText(message);
        retryBtn.setVisibility(showRetry && !currentUrl.isEmpty() ? View.VISIBLE : View.GONE);
        if (discoverBtn != null) {
            discoverBtn.setVisibility(savedToken != null && !savedToken.isEmpty() ? View.VISIBLE : View.GONE);
        }
        if (wolBtn != null) {
            wolBtn.setVisibility(savedMac != null && !savedMac.isEmpty() ? View.VISIBLE : View.GONE);
        }
        webView.setVisibility(View.GONE);
        connectPanel.setVisibility(View.VISIBLE);
    }

    private void connectTo(String url) {
        currentUrl = url;
        pageFailed = false;
        getSharedPreferences(PREFS, MODE_PRIVATE)
                .edit()
                .putString(KEY_URL, url)
                .apply();
        urlInput.setText(url);
        statusLabel.setText("Подключение…");
        webView.loadUrl(url);
    }

    private void discoverPcOnLan(boolean silentFail) {
        new Thread(() -> {
            DatagramSocket socket = null;
            try {
                socket = new DatagramSocket();
                socket.setBroadcast(true);
                socket.setSoTimeout(1500);
                byte[] query = "WORMHOLE_DISCOVER".getBytes(StandardCharsets.UTF_8);
                socket.send(new DatagramPacket(query, query.length, InetAddress.getByName("255.255.255.255"), DISCOVERY_PORT));
                byte[] buf = new byte[512];
                DatagramPacket resp = new DatagramPacket(buf, buf.length);
                socket.receive(resp);
                String body = new String(resp.getData(), 0, resp.getLength(), StandardCharsets.UTF_8);
                JSONObject json = new JSONObject(body);
                if ("wormhole".equals(json.optString("app"))) {
                    String ip = json.optString("ip", "");
                    int port = json.optInt("port", 7878);
                    String host = json.optString("host", "");
                    if (!ip.isEmpty()) {
                        String url = "http://" + ip + ":" + port + (savedToken.isEmpty() ? "/" : "/?t=" + Uri.encode(savedToken));
                        runOnUiThread(() -> {
                            Toast.makeText(this, "Найден ПК: " + (host.isEmpty() ? ip : host), Toast.LENGTH_SHORT).show();
                            connectTo(url);
                        });
                        return;
                    }
                }
            } catch (Throwable ignored) {
            } finally {
                if (socket != null) socket.close();
            }
            runOnUiThread(() -> {
                if (!silentFail) {
                    Toast.makeText(this, "ПК не найден в Wi-Fi", Toast.LENGTH_SHORT).show();
                } else {
                    showConnectPanel("ПК недоступен.\nУбедитесь, что Wormhole запущен на ПК.", true);
                }
            });
        }).start();
    }

    private void sendWakeOnLan() {
        if (savedMac == null || savedMac.isEmpty()) {
            Toast.makeText(this, "MAC-адрес ПК ещё не сохранён", Toast.LENGTH_SHORT).show();
            return;
        }
        final String macStr = savedMac;
        final String urlStr = currentUrl;
        new Thread(() -> {
            try {
                String clean = macStr.replace(":", "").replace("-", "").trim();
                if (clean.length() != 12) {
                    throw new IllegalArgumentException("Неверный MAC: " + macStr);
                }
                byte[] macBytes = new byte[6];
                for (int i = 0; i < 6; i++) {
                    macBytes[i] = (byte) Integer.parseInt(clean.substring(i * 2, i * 2 + 2), 16);
                }
                byte[] packet = new byte[6 + 16 * 6];
                for (int i = 0; i < 6; i++) packet[i] = (byte) 0xFF;
                for (int i = 6; i < packet.length; i += 6) {
                    System.arraycopy(macBytes, 0, packet, i, 6);
                }
                try (DatagramSocket socket = new DatagramSocket()) {
                    socket.setBroadcast(true);
                    socket.send(new DatagramPacket(packet, packet.length, InetAddress.getByName("255.255.255.255"), 9));
                    try {
                        String host = Uri.parse(urlStr).getHost();
                        if (host != null && host.matches("\\d+\\.\\d+\\.\\d+\\.\\d+")) {
                            String[] parts = host.split("\\.");
                            String subnet = parts[0] + "." + parts[1] + "." + parts[2] + ".255";
                            socket.send(new DatagramPacket(packet, packet.length, InetAddress.getByName(subnet), 9));
                        }
                    } catch (Throwable ignored) {}
                }
                runOnUiThread(() -> Toast.makeText(this, "Wake-on-LAN отправлен", Toast.LENGTH_SHORT).show());
            } catch (Throwable t) {
                runOnUiThread(() -> Toast.makeText(this, "Ошибка WoL: " + t.getMessage(), Toast.LENGTH_LONG).show());
            }
        }).start();
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (connectPanel != null && connectPanel.getVisibility() == View.GONE) {
            if (keyCode == KeyEvent.KEYCODE_VOLUME_UP) {
                webView.evaluateJavascript("window.__wormholeVolStep && window.__wormholeVolStep(5);", null);
                return true;
            } else if (keyCode == KeyEvent.KEYCODE_VOLUME_DOWN) {
                webView.evaluateJavascript("window.__wormholeVolStep && window.__wormholeVolStep(-5);", null);
                return true;
            }
        }
        return super.onKeyDown(keyCode, event);
    }

    private void launchQrScanner() {
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.CAMERA}, REQ_CAMERA);
            return;
        }
        startZxingScanner();
    }

    private void startZxingScanner() {
        try {
            IntentIntegrator integrator = new IntentIntegrator(this);
            integrator.setPrompt("Наведите камеру на QR-код Wormhole");
            integrator.setBeepEnabled(false);
            integrator.setOrientationLocked(true);
            integrator.initiateScan();
        } catch (Throwable t) {
            Toast.makeText(this, "Ошибка сканера QR: " + t.getMessage(), Toast.LENGTH_LONG).show();
        }
    }

    private void startVoiceInputInternal() {
        try {
            Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
            intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
            intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, "ru-RU");
            intent.putExtra(RecognizerIntent.EXTRA_PROMPT, "Говорите — текст напечатается на ПК");
            startActivityForResult(intent, REQ_VOICE);
        } catch (Throwable t) {
            Toast.makeText(this, "Голосовой ввод недоступен", Toast.LENGTH_SHORT).show();
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_CAMERA) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                startZxingScanner();
            } else {
                Toast.makeText(this, "Разрешите доступ к камере", Toast.LENGTH_LONG).show();
            }
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        if (requestCode == REQ_VOICE) {
            if (resultCode == RESULT_OK && data != null) {
                ArrayList<String> results = data.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS);
                if (results != null && !results.isEmpty()) {
                    String quoted = JSONObject.quote(results.get(0));
                    webView.evaluateJavascript("window.__wormholeVoiceText && window.__wormholeVoiceText(" + quoted + ");", null);
                }
            }
            return;
        }

        if (requestCode == REQ_FILE_CHOOSER) {
            if (fileCallback != null) {
                Uri[] results = null;
                if (resultCode == RESULT_OK && data != null) {
                    ClipData clip = data.getClipData();
                    if (clip != null && clip.getItemCount() > 0) {
                        results = new Uri[clip.getItemCount()];
                        for (int i = 0; i < clip.getItemCount(); i++) {
                            results[i] = clip.getItemAt(i).getUri();
                        }
                    } else if (data.getData() != null) {
                        results = new Uri[]{data.getData()};
                    }
                }
                fileCallback.onReceiveValue(results);
                fileCallback = null;
            }
            return;
        }

        if (requestCode == REQ_SCREEN_CAST) {
            if (resultCode == RESULT_OK && data != null) {
                try {
                    String base = getBaseUrl();
                    Intent svc = new Intent(this, ScreenCastService.class);
                    svc.setAction(ScreenCastService.ACTION_START);
                    svc.putExtra(ScreenCastService.EXTRA_RESULT_CODE, resultCode);
                    svc.putExtra(ScreenCastService.EXTRA_RESULT_DATA, data);
                    svc.putExtra(ScreenCastService.EXTRA_BASE_URL, base);
                    svc.putExtra(ScreenCastService.EXTRA_TOKEN, savedToken);
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        startForegroundService(svc);
                    } else {
                        startService(svc);
                    }
                    notifyCastState(true);
                    Toast.makeText(this, "Трансляция запущена", Toast.LENGTH_SHORT).show();
                } catch (Throwable t) {
                    Toast.makeText(this, "Ошибка трансляции: " + t.getMessage(), Toast.LENGTH_LONG).show();
                }
            }
            return;
        }

        IntentResult scan = IntentIntegrator.parseActivityResult(requestCode, resultCode, data);
        if (scan != null) {
            if (scan.getContents() != null) {
                String scanned = scan.getContents().trim();
                if (scanned.startsWith("http://") || scanned.startsWith("https://")) {
                    connectTo(scanned);
                } else {
                    Toast.makeText(this, "Неверный QR-код", Toast.LENGTH_SHORT).show();
                }
            }
            return;
        }

        super.onActivityResult(requestCode, resultCode, data);
    }

    @Override
    public void onBackPressed() {
        if (connectPanel != null && connectPanel.getVisibility() == View.GONE) {
            showConnectPanel("Подключение к ПК", true);
        } else {
            super.onBackPressed();
        }
    }

    private int dp(int value) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP,
                value,
                getResources().getDisplayMetrics()
        ));
    }

    private void notifyCastState(boolean active) {
        if (webView != null) {
            webView.evaluateJavascript("window.__wormholeCastState && window.__wormholeCastState(" + active + ");", null);
        }
    }

    private void toggleScreenCastInternal() {
        if (ScreenCastService.isRunning) {
            Intent svc = new Intent(this, ScreenCastService.class);
            svc.setAction(ScreenCastService.ACTION_STOP);
            startService(svc);
            notifyCastState(false);
            Toast.makeText(this, "Трансляция остановлена", Toast.LENGTH_SHORT).show();
            return;
        }
        try {
            MediaProjectionManager mpm = (MediaProjectionManager) getSystemService(MEDIA_PROJECTION_SERVICE);
            if (mpm == null) {
                Toast.makeText(this, "Не поддерживается", Toast.LENGTH_SHORT).show();
                return;
            }
            startActivityForResult(mpm.createScreenCaptureIntent(), REQ_SCREEN_CAST);
        } catch (Throwable t) {
            Toast.makeText(this, "Ошибка: " + t.getMessage(), Toast.LENGTH_LONG).show();
        }
    }

    private class WormholeBridge {
        @JavascriptInterface
        public void openQrScanner() {
            runOnUiThread(MainActivity.this::launchQrScanner);
        }

        @JavascriptInterface
        public void toggleScreenCast() {
            runOnUiThread(MainActivity.this::toggleScreenCastInternal);
        }

        @JavascriptInterface
        public void startVoiceInput() {
            runOnUiThread(MainActivity.this::startVoiceInputInternal);
        }

        @JavascriptInterface
        public void copyToClipboard(String text) {
            runOnUiThread(() -> {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("Wormhole", text));
                }
            });
        }

        @JavascriptInterface
        public void savePcInfo(String mac, String host, String token) {
            runOnUiThread(() -> {
                SharedPreferences.Editor ed = getSharedPreferences(PREFS, MODE_PRIVATE).edit();
                if (mac != null && !mac.isEmpty()) {
                    savedMac = mac;
                    ed.putString(KEY_MAC, mac);
                }
                if (host != null && !host.isEmpty()) {
                    savedHost = host;
                    ed.putString(KEY_HOST, host);
                }
                if (token != null && !token.isEmpty()) {
                    savedToken = token;
                    ed.putString(KEY_TOKEN, token);
                }
                ed.apply();
            });
        }
    }
}
