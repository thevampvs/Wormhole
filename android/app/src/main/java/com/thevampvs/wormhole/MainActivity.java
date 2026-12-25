package com.thevampvs.wormhole;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.JavascriptInterface;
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

public class MainActivity extends Activity {
    private static final String PREFS = "wormhole_prefs";
    private static final String KEY_URL = "last_url";
    private static final int REQ_FILE_CHOOSER = 1001;
    private static final int REQ_CAMERA = 1002;

    private FrameLayout root;
    private WebView webView;
    private LinearLayout connectPanel;
    private EditText urlInput;
    private TextView statusLabel;
    private Button retryBtn;
    private ValueCallback<Uri[]> fileCallback;
    private String currentUrl = "";
    private boolean pageFailed = false;

    @SuppressLint({"SetJavaScriptEnabled", "JavascriptInterface"})
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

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

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                super.onPageFinished(view, url);
                if (!pageFailed) {
                    connectPanel.setVisibility(View.GONE);
                    webView.setVisibility(View.VISIBLE);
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

        SharedPreferences prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        currentUrl = prefs.getString(KEY_URL, "");
        if (!currentUrl.isEmpty()) {
            urlInput.setText(currentUrl);
            connectTo(currentUrl);
        } else {
            showConnectPanel("Отсканируйте QR-код из трея Wormhole на ПК", false);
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
        LinearLayout.LayoutParams logoLp = new LinearLayout.LayoutParams(dp(92), dp(92));
        logoLp.bottomMargin = dp(14);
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
        stLp.bottomMargin = dp(26);
        panel.addView(statusLabel, stLp);

        Button scanBtn = makeButton("Сканировать QR-код", "#8B5CF6", "#FFFFFF");
        scanBtn.setOnClickListener(v -> launchQrScanner());
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                dp(52)
        );
        btnLp.bottomMargin = dp(12);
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
                dp(48)
        );
        retryLp.bottomMargin = dp(22);
        panel.addView(retryBtn, retryLp);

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
                Toast.makeText(this, "Введите адрес из трея Wormhole", Toast.LENGTH_SHORT).show();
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
        }
        b.setBackground(bg);
        return b;
    }

    private void showConnectPanel(String message, boolean showRetry) {
        statusLabel.setText(message);
        retryBtn.setVisibility(showRetry && !currentUrl.isEmpty() ? View.VISIBLE : View.GONE);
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

    private class WormholeBridge {
        @JavascriptInterface
        public void openQrScanner() {
            runOnUiThread(MainActivity.this::launchQrScanner);
        }
    }
}
