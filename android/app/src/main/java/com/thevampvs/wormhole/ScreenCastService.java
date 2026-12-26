package com.thevampvs.wormhole;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.PixelFormat;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.util.DisplayMetrics;
import android.view.WindowManager;

import java.io.ByteArrayOutputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.ByteBuffer;
import java.util.concurrent.atomic.AtomicBoolean;

public class ScreenCastService extends Service {
    public static final String ACTION_START = "com.thevampvs.wormhole.CAST_START";
    public static final String ACTION_STOP = "com.thevampvs.wormhole.CAST_STOP";
    public static final String EXTRA_RESULT_CODE = "result_code";
    public static final String EXTRA_RESULT_DATA = "result_data";
    public static final String EXTRA_BASE_URL = "base_url";
    public static final String EXTRA_TOKEN = "token";

    private static final String CHANNEL_ID = "wormhole_cast";
    private static final int NOTIF_ID = 2001;
    private static final int MAX_WIDTH = 720;
    private static final long MIN_FRAME_INTERVAL_MS = 50; // ~20 FPS cap

    public static volatile boolean isRunning = false;

    private MediaProjection mediaProjection;
    private VirtualDisplay virtualDisplay;
    private ImageReader imageReader;
    private HandlerThread captureThread;
    private Handler captureHandler;
    private Bitmap reusableBitmap;

    private String baseUrl = "";
    private String token = "";
    private long lastSentMs = 0;
    private final AtomicBoolean sending = new AtomicBoolean(false);
    private boolean cleanedUp = false;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null) {
            return START_NOT_STICKY;
        }
        String action = intent.getAction();
        if (ACTION_STOP.equals(action)) {
            stopCast();
            return START_NOT_STICKY;
        }
        if (ACTION_START.equals(action)) {
            int resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, 0);
            Intent resultData = intent.getParcelableExtra(EXTRA_RESULT_DATA);
            baseUrl = intent.getStringExtra(EXTRA_BASE_URL);
            token = intent.getStringExtra(EXTRA_TOKEN);
            if (resultData == null || baseUrl == null || baseUrl.isEmpty()) {
                stopSelf();
                return START_NOT_STICKY;
            }
            startForegroundNotif();
            startCapture(resultCode, resultData);
        }
        return START_NOT_STICKY;
    }

    private void startForegroundNotif() {
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && nm != null) {
            NotificationChannel ch = new NotificationChannel(
                    CHANNEL_ID,
                    "Трансляция экрана Wormhole",
                    NotificationManager.IMPORTANCE_LOW
            );
            nm.createNotificationChannel(ch);
        }
        Notification.Builder nb = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);
        Notification notif = nb
                .setContentTitle("Wormhole")
                .setContentText("Трансляция экрана на ПК активна")
                .setSmallIcon(R.mipmap.ic_launcher)
                .setOngoing(true)
                .build();

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
        } else {
            startForeground(NOTIF_ID, notif);
        }
    }

    private void startCapture(int resultCode, Intent resultData) {
        try {
            MediaProjectionManager mpm = (MediaProjectionManager) getSystemService(MEDIA_PROJECTION_SERVICE);
            if (mpm == null) {
                stopCast();
                return;
            }
            captureThread = new HandlerThread("wormhole-cast");
            captureThread.start();
            captureHandler = new Handler(captureThread.getLooper());

            mediaProjection = mpm.getMediaProjection(resultCode, resultData);
            if (mediaProjection == null) {
                stopCast();
                return;
            }

            // Required on Android 14+ BEFORE createVirtualDisplay
            mediaProjection.registerCallback(new MediaProjection.Callback() {
                @Override
                public void onStop() {
                    stopCast();
                }
            }, captureHandler);

            DisplayMetrics dm = new DisplayMetrics();
            WindowManager wm = (WindowManager) getSystemService(WINDOW_SERVICE);
            if (wm != null) {
                wm.getDefaultDisplay().getRealMetrics(dm);
            } else {
                dm.widthPixels = 1080;
                dm.heightPixels = 2340;
                dm.densityDpi = 420;
            }

            int srcW = Math.max(2, dm.widthPixels);
            int srcH = Math.max(2, dm.heightPixels);
            float scale = Math.min(1f, (float) MAX_WIDTH / Math.min(srcW, srcH));
            int capW = Math.max(2, (Math.round(srcW * scale) / 2) * 2);
            int capH = Math.max(2, (Math.round(srcH * scale) / 2) * 2);

            imageReader = ImageReader.newInstance(capW, capH, PixelFormat.RGBA_8888, 2);
            imageReader.setOnImageAvailableListener(reader -> {
                Image img = null;
                try {
                    img = reader.acquireLatestImage();
                    if (img == null) return;
                    long now = System.currentTimeMillis();
                    if (!isRunning || sending.get() || now - lastSentMs < MIN_FRAME_INTERVAL_MS) {
                        return;
                    }
                    lastSentMs = now;

                    Image.Plane[] planes = img.getPlanes();
                    if (planes.length == 0) return;
                    ByteBuffer buf = planes[0].getBuffer();
                    int pixelStride = planes[0].getPixelStride();
                    int rowStride = planes[0].getRowStride();
                    int w = img.getWidth();
                    int h = img.getHeight();
                    int rowPadding = rowStride - pixelStride * w;
                    int bmpW = w + Math.max(0, rowPadding / Math.max(1, pixelStride));

                    if (reusableBitmap == null || reusableBitmap.getWidth() != bmpW || reusableBitmap.getHeight() != h) {
                        if (reusableBitmap != null) reusableBitmap.recycle();
                        reusableBitmap = Bitmap.createBitmap(bmpW, h, Bitmap.Config.ARGB_8888);
                    }
                    buf.rewind();
                    reusableBitmap.copyPixelsFromBuffer(buf);

                    Bitmap outBmp = (bmpW == w) ? reusableBitmap : Bitmap.createBitmap(reusableBitmap, 0, 0, w, h);
                    ByteArrayOutputStream baos = new ByteArrayOutputStream(64 * 1024);
                    outBmp.compress(Bitmap.CompressFormat.JPEG, 68, baos);
                    if (outBmp != reusableBitmap) outBmp.recycle();

                    final byte[] jpeg = baos.toByteArray();
                    sending.set(true);
                    new Thread(() -> {
                        try {
                            postBytes(baseUrl + "/api/mirror/frame", jpeg);
                        } finally {
                            sending.set(false);
                        }
                    }).start();
                } catch (Throwable ignored) {
                } finally {
                    if (img != null) img.close();
                }
            }, captureHandler);

            virtualDisplay = mediaProjection.createVirtualDisplay(
                    "WormholeMirror",
                    capW,
                    capH,
                    dm.densityDpi,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                    imageReader.getSurface(),
                    null,
                    captureHandler
            );
            isRunning = true;
        } catch (Throwable t) {
            stopCast();
        }
    }

    private void postBytes(String endpoint, byte[] body) {
        HttpURLConnection conn = null;
        try {
            URL url = new URL(endpoint);
            conn = (HttpURLConnection) url.openConnection();
            conn.setRequestMethod("POST");
            conn.setConnectTimeout(2000);
            conn.setReadTimeout(2000);
            conn.setDoOutput(true);
            if (token != null && !token.isEmpty()) {
                conn.setRequestProperty("X-Wormhole-Token", token);
            }
            conn.setRequestProperty("Content-Type", "image/jpeg");
            conn.setFixedLengthStreamingMode(body.length);
            OutputStream os = conn.getOutputStream();
            os.write(body);
            os.flush();
            os.close();
            conn.getResponseCode();
        } catch (Throwable ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    private synchronized void stopCast() {
        if (cleanedUp) return;
        cleanedUp = true;
        isRunning = false;

        final String stopUrl = (baseUrl != null && !baseUrl.isEmpty()) ? baseUrl + "/api/mirror/stop" : null;
        if (stopUrl != null) {
            new Thread(() -> postBytes(stopUrl, new byte[0])).start();
        }

        try {
            if (virtualDisplay != null) {
                virtualDisplay.release();
                virtualDisplay = null;
            }
        } catch (Throwable ignored) {}
        try {
            if (imageReader != null) {
                imageReader.close();
                imageReader = null;
            }
        } catch (Throwable ignored) {}
        try {
            if (mediaProjection != null) {
                mediaProjection.stop();
                mediaProjection = null;
            }
        } catch (Throwable ignored) {}
        try {
            if (captureThread != null) {
                captureThread.quitSafely();
                captureThread = null;
            }
        } catch (Throwable ignored) {}
        try {
            if (reusableBitmap != null) {
                reusableBitmap.recycle();
                reusableBitmap = null;
            }
        } catch (Throwable ignored) {}

        stopForeground(true);
        stopSelf();
    }

    @Override
    public void onDestroy() {
        stopCast();
        super.onDestroy();
    }
}
