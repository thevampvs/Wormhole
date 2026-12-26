package com.thevampvs.wormhole;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.DownloadManager;
import android.content.ClipData;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.media.projection.MediaProjectionManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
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

import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;

public class MainActivity extends Activity {
    private static final String PREFS = "wormhole_prefs";
    private static final String KEY_URL = "last_url";
    private static final String KEY_MAC = "last_mac";
    private static final String KEY_HOST = "last_host";
    private static final String KEY_TOKEN = "last_token";
    private static final int REQ_FILE_CHOOSER = 1001;
    private static final int REQ_CAMERA = 1002;
    private static final int REQ_SCREEN_CAST = 1003;

    private FrameLayout root;
    private WebView webView;
    private LinearLayout connectPanel;
    private EditText urlInput;
    private TextView statusLabel;
    private Button retryBtn;
    private Button wolBtn;
    private ValueCallback<Uri[]> fileCallback;
    private String currentUrl = "";
    private String savedMac = "";
    private String savedHost = "";
    private String savedToken = "";
    private boolean pageFailed = false;

    @SuppressLint({"SetJavaScriptEnabled", "JavascriptInterface"})
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        SharedPreferences prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        currentUrl = prefs.getString(KEY_URL, "");
        savedMac = prefs.getString(KEY_MAC, "");
        savedHost = prefs.getString(KEY_HOST, "");
        savedToken = prefs.getString(KEY_TOKEN, "");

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
                req.setDescription("Загрузка с ПК через Wormhole");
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
                    showConnectPanel("Не удалось подключиться к ПК.\nУбедитесь, что Wormhole запущен и вы в одной Wi-Fi сети.", true);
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
            showConnectPanel("Отсканируйте QR-код из окна Wormhole на ПК", false);
        }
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
        LinearLayout.LayoutParams logoLp = new LinearLayout.LayoutParams(dp(88), dp(88));
        logoLp.bottomMargin = dp(12);
        panel.addView(logo, logoLp);

        TextView title = new TextView(this);
        title.setText("Wormhole");
        title.setTextColor(Color.WHITE);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 26);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setGravity(Gravity.CENTER);
        panel.addView(title);

        statusLabel = new TextView(this);
        statusLabel.setTextColor(Color.parseColor("#8B8BA3"));
        statusLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        statusLabel.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams stLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        stLp.topMargin = dp(8);
        stLp.bottomMargin = dp(22);
        panel.addView(statusLabel, stLp);

        Button scanBtn = makeButton("Сканировать QR-код", "#8B5CF6", "#FFFFFF");
        scanBtn.setOnClickListener(v -> launchQrScanner());
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(50)
        );
        btnLp.bottomMargin = dp(10);
        panel.addView(scanBtn, btnLp);

        retryBtn = makeButton("Повторить подключение", "#141422", "#38BDF8");
        retryBtn.setVisibility(View.GONE);
        retryBtn.setOnClickListener(v -> {
            if (!currentUrl.isEmpty()) {
                connectTo(currentUrl);
            }
        });
        LinearLayout.LayoutParams retryLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(46)
        );
        retryLp.bottomMargin = dp(10);
        panel.addView(retryBtn, retryLp);

        wolBtn = makeButton("⚡ Разбудить ПК (Wake-on-LAN)", "#18291E", "#86EFAC");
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
        urlInput.setHintTextColor(Color.parseColor("#55556E"));
        urlInput.setTextColor(Color.WHITE);
        urlInput.setSingleLine(true);
        urlInput.setInputType(InputType.TYPE_TEXT_VARIATION_URI);
        urlInput.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        urlInput.setPadding(dp(14), dp(12), dp(14), dp(12));
        GradientDrawable inputBg = new GradientDrawable();
        inputBg.setColor(Color.parseColor("#0C0C14"));
        inputBg.setCornerRadius(dp(12));
        inputBg.setStroke(dp(1), Color.parseColor("#1D1D2E"));
        urlInput.setBackground(inputBg);
        LinearLayout.LayoutParams inLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        inLp.bottomMargin = dp(10);
        panel.addView(urlInput, inLp);

        Button connectBtn = makeButton("Подключиться по адресу", "#141422", "#F4F4FA");
        connectBtn.setOnClickListener(v -> {
            String raw = urlInput.getText().toString().trim();
            if (raw.isEmpty()) {
                Toast.makeText(this, "Введите адрес из окна Wormhole", Toast.LENGTH_SHORT).show();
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
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        b.setTypeface(Typeface.DEFAULT_BOLD);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(Color.parseColor(bgHex));
        bg.setCornerRadius(dp(13));
        if ("#141422".equals(bgHex)) {
            bg.setStroke(dp(1), Color.parseColor("#2A2A42"));
        } else if ("#18291E".equals(bgHex)) {
            bg.setStroke(dp(1), Color.parseColor("#2F6B3E"));
        }
        b.setBackground(bg);
        return b;
    }

    private void showConnectPanel(String message, boolean showRetry) {
        statusLabel.setText(message);
        retryBtn.setVisibility(showRetry && !currentUrl.isEmpty() ? View.VISIBLE : View.GONE);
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
                for (int i = 0; i < 6; i++) {
                    packet[i] = (byte) 0xFF;
                }
                for (int i = 6; i < packet.length; i += 6) {
                    System.arraycopy(macBytes, 0, packet, i, 6);
                }

                try (DatagramSocket socket = new DatagramSocket()) {
                    socket.setBroadcast(true);
                    InetAddress global = InetAddress.getByName("255.255.255.255");
                    socket.send(new DatagramPacket(packet, packet.length, global, 9));

                    // Also send to subnet broadcast if we know PC IPv4
                    try {
                        String host = Uri.parse(urlStr).getHost();
                        if (host != null && host.matches("\\d+\\.\\d+\\.\\d+\\.\\d+")) {
                            String[] parts = host.split("\\.");
                            String subnet = parts[0] + "." + parts[1] + "." + parts[2] + ".255";
                            InetAddress subAddr = InetAddress.getByName(subnet);
                            socket.send(new DatagramPacket(packet, packet.length, subAddr, 9));
                        }
                    } catch (Throwable ignored) {}
                }

                runOnUiThread(() -> Toast.makeText(
                        this,
                        "Сигнал Wake-on-LAN отправлен (" + (savedHost.isEmpty() ? macStr : savedHost) + ")",
                        Toast.LENGTH_LONG
                ).show());
            } catch (Throwable t) {
                runOnUiThread(() -> Toast.makeText(
                        this,
                        "Ошибка Wake-on-LAN: " + t.getMessage(),
                        Toast.LENGTH_LONG
                ).show());
            }
        }).start();
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (connectPanel.getVisibility() == View.GONE) {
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
            integrator.setPrompt("Наведите камеру на QR-код Wormhole на ПК");
            integrator.setBeepEnabled(false);
            integrator.setOrientationLocked(true);
            integrator.initiateScan();
        } catch (Throwable t) {
            Toast.makeText(this, "Ошибка сканера QR: " + t.getMessage(), Toast.LENGTH_LONG).show();
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_CAMERA) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                startZxingScanner();
            } else {
                Toast.makeText(this, "Разрешите доступ к камере для сканирования QR-кода", Toast.LENGTH_LONG).show();
            }
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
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
                    Uri u = Uri.parse(currentUrl);
                    int port = u.getPort();
                    String base = u.getScheme() + "://" + u.getHost() + (port > 0 ? ":" + port : "");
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
                    Toast.makeText(this, "Трансляция экрана запущена", Toast.LENGTH_SHORT).show();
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
                    Toast.makeText(this, "Неверный QR-код Wormhole", Toast.LENGTH_SHORT).show();
                }
            }
            return;
        }

        super.onActivityResult(requestCode, resultCode, data);
    }

    @Override
    public void onBackPressed() {
        if (connectPanel.getVisibility() == View.GONE) {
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
                Toast.makeText(this, "Трансляция экрана не поддерживается", Toast.LENGTH_SHORT).show();
                return;
            }
            startActivityForResult(mpm.createScreenCaptureIntent(), REQ_SCREEN_CAST);
        } catch (Throwable t) {
            Toast.makeText(this, "Ошибка запуска трансляции: " + t.getMessage(), Toast.LENGTH_LONG).show();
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
