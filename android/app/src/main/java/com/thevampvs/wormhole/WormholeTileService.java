package com.thevampvs.wormhole;

import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Build;
import android.service.quicksettings.Tile;
import android.service.quicksettings.TileService;

import java.net.HttpURLConnection;
import java.net.URL;

public class WormholeTileService extends TileService {
    @Override
    public void onStartListening() {
        super.onStartListening();
        Tile tile = getQsTile();
        if (tile != null) {
            tile.setLabel("Wormhole");
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                tile.setSubtitle("Пауза / Плей");
            }
            tile.setState(Tile.STATE_ACTIVE);
            tile.updateTile();
        }
    }

    @Override
    public void onClick() {
        super.onClick();
        SharedPreferences prefs = getSharedPreferences("wormhole_prefs", MODE_PRIVATE);
        final String lastUrl = prefs.getString("last_url", "");
        final String token = prefs.getString("last_token", "");
        if (lastUrl.isEmpty() || token.isEmpty()) {
            return;
        }
        new Thread(() -> {
            HttpURLConnection conn = null;
            try {
                Uri u = Uri.parse(lastUrl);
                int port = u.getPort();
                String base = u.getScheme() + "://" + u.getHost() + (port > 0 ? ":" + port : "");
                conn = (HttpURLConnection) new URL(base + "/api/quick/play-pause").openConnection();
                conn.setRequestMethod("POST");
                conn.setConnectTimeout(1500);
                conn.setReadTimeout(1500);
                conn.setRequestProperty("X-Wormhole-Token", token);
                conn.getResponseCode();
            } catch (Throwable ignored) {
            } finally {
                if (conn != null) conn.disconnect();
            }
        }).start();
    }
}
