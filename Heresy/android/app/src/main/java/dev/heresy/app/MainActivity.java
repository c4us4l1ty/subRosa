package dev.heresy.app;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.VpnService;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONObject;

import java.util.Locale;

/**
 * One screen: status, one big CONNECT toggle, a Tor probe, a reset, and the log.
 *
 * Flow: CONNECT -> VPN consent (once) -> HeresyService boots bundled Tor ->
 * HeresyVpnService establishes the TUN -> hev maps it to SOCKS -> Tor.
 */
public class MainActivity extends Activity {

    private static final int BG = 0xFF0B0B0C;
    private static final int PANEL = 0xFF141417;
    private static final int TEXT = 0xFFEAE7E2;
    private static final int DIM = 0xFF8A8680;
    private static final int ACCENT = 0xFFC8263B;
    private static final int OK_GREEN = 0xFF43D17C;

    private static final int POLL_MS = 800;
    private static final int LOG_LIMIT = 12000;
    private static final int REQUEST_VPN = 0x1001;

    private TextView statusText;
    private TextView statsText;
    private TextView logText;
    private TextView versionText;
    private Button toggle;
    private ScrollView logScroll;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private boolean busy;

    private final Runnable poller = new Runnable() {
        @Override
        public void run() {
            refresh();
            handler.postDelayed(this, POLL_MS);
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(buildRoot());
        askForNotificationPermission();
        handler.post(poller);
    }

    @Override
    protected void onDestroy() {
        handler.removeCallbacks(poller);
        super.onDestroy();
    }

    // ---------------------------------------------------------------- layout

    private int dp(int value) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, value, getResources().getDisplayMetrics()));
    }

    private TextView label(String text, float size, int color, boolean mono) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextSize(size);
        view.setTextColor(color);
        if (mono) {
            view.setTypeface(Typeface.MONOSPACE);
        }
        return view;
    }

    private View buildRoot() {
        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(BG);
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(22), dp(30), dp(22), dp(30));
        scroll.addView(root, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView title = label("HERESY", 34f, TEXT, false);
        title.setTypeface(Typeface.create("sans-serif-condensed", Typeface.BOLD));
        title.setLetterSpacing(0.22f);
        root.addView(title);

        TextView subtitle = label("rootless tor  ·  tor is bundled, nothing to install", 12f, DIM, false);
        root.addView(subtitle, marginTop(dp(6)));

        LinearLayout statusRow = new LinearLayout(this);
        statusRow.setOrientation(LinearLayout.HORIZONTAL);
        statusRow.setGravity(Gravity.CENTER_VERTICAL);
        statusRow.setPadding(0, dp(26), 0, 0);
        statusText = label("OFF", 20f, DIM, true);
        statusText.setLetterSpacing(0.12f);
        statusRow.addView(statusText);
        root.addView(statusRow);

        statsText = label("", 11f, DIM, true);
        statsText.setPadding(0, dp(8), 0, 0);
        root.addView(statsText);

        toggle = new Button(this);
        toggle.setText("CONNECT");
        toggle.setTextSize(18f);
        toggle.setTextColor(Color.WHITE);
        toggle.setTypeface(Typeface.DEFAULT_BOLD);
        toggle.setLetterSpacing(0.16f);
        toggle.setBackgroundTintList(ColorStateList.valueOf(ACCENT));
        LinearLayout.LayoutParams toggleParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(96));
        toggleParams.topMargin = dp(26);
        root.addView(toggle, toggleParams);
        toggle.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                onToggle();
            }
        });

        LinearLayout actions = new LinearLayout(this);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams actionsParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        actionsParams.topMargin = dp(14);
        root.addView(actions, actionsParams);

        Button probe = new Button(this);
        probe.setText("TEST TOR");
        probe.setTextSize(13f);
        probe.setTextColor(TEXT);
        probe.setBackgroundTintList(ColorStateList.valueOf(PANEL));
        actions.addView(probe, weight());

        Button reset = new Button(this);
        reset.setText("RESET");
        reset.setTextSize(13f);
        reset.setTextColor(TEXT);
        reset.setBackgroundTintList(ColorStateList.valueOf(PANEL));
        actions.addView(reset, weight());

        probe.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                onProbe();
            }
        });
        reset.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                onReset();
            }
        });

        TextView logLabel = label("LOG", 10f, DIM, true);
        logLabel.setLetterSpacing(0.3f);
        LinearLayout.LayoutParams logLabelParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        logLabelParams.topMargin = dp(26);
        root.addView(logLabel, logLabelParams);

        logScroll = new ScrollView(this);
        logScroll.setBackgroundColor(PANEL);
        LinearLayout.LayoutParams logParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(230));
        logParams.topMargin = dp(8);
        root.addView(logScroll, logParams);

        logText = label("", 10f, 0xFFB8B4AE, true);
        logText.setPadding(dp(10), dp(10), dp(10), dp(10));
        logScroll.addView(logText);

        versionText = label("", 10f, 0xFF5C5A57, true);
        versionText.setPadding(0, dp(18), 0, 0);
        root.addView(versionText);

        return scroll;
    }

    private LinearLayout.LayoutParams weight() {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        params.setMargins(dp(4), 0, dp(4), 0);
        return params;
    }

    private LinearLayout.LayoutParams marginTop(int px) {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.topMargin = px;
        return params;
    }

    // ---------------------------------------------------------------- actions

    /** Both halves of the stack must be up before we call it connected. */
    private boolean tunnelUp() {
        return HeresyVpnService.isActive() && Native.isRunning();
    }

    private void onToggle() {
        if (busy) {
            return;
        }
        // Anything other than a clean idle state means there is something to
        // cancel or tear down - including a bootstrap that is still running.
        if (HeresyService.state() != HeresyService.STATE_IDLE
                || HeresyVpnService.isActive() || Native.isRunning()) {
            disconnect();
            return;
        }
        // VPN consent is asked once by the system and remembered.
        Intent prepare = VpnService.prepare(this);
        if (prepare != null) {
            startActivityForResult(prepare, REQUEST_VPN);
        } else {
            connect();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQUEST_VPN) {
            if (resultCode == RESULT_OK) {
                connect();
            } else {
                Toast.makeText(this, "vpn permission is required", Toast.LENGTH_LONG).show();
            }
        }
    }

    private void connect() {
        busy = true;
        appendLog("[ui] connect requested");
        Intent intent = new Intent(this, HeresyService.class);
        intent.setAction(HeresyService.ACTION_START);
        startForegroundService(intent);
        handler.postDelayed(new Runnable() {
            @Override
            public void run() {
                busy = false;
                refresh();
            }
        }, 1500);
    }

    private void disconnect() {
        busy = true;
        appendLog("[ui] stop requested");
        Intent intent = new Intent(this, HeresyService.class);
        intent.setAction(HeresyService.ACTION_STOP);
        startService(intent);
        // Belt and braces: the tunnel must come down even when the orchestrator
        // was killed by the system or never got as far as starting.
        Intent vpn = new Intent(this, HeresyVpnService.class);
        vpn.setAction(HeresyVpnService.ACTION_STOP);
        try {
            startService(vpn);
        } catch (Throwable error) {
            appendLog("[ui] vpn stop failed: " + error);
        }
        handler.postDelayed(new Runnable() {
            @Override
            public void run() {
                busy = false;
                refresh();
            }
        }, 1500);
    }

    private void onProbe() {
        final String endpoint = TorManager.socksEndpoint();
        if (endpoint.isEmpty()) {
            Toast.makeText(this, "tor is not running yet", Toast.LENGTH_SHORT).show();
            return;
        }
        Toast.makeText(this, "probing " + endpoint + " …", Toast.LENGTH_SHORT).show();
        new Thread(new Runnable() {
            @Override
            public void run() {
                final String result = Native.probe(endpoint);
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        appendLog("[probe] " + result);
                        Toast.makeText(MainActivity.this, result, Toast.LENGTH_LONG).show();
                    }
                });
            }
        }, "heresy-probe").start();
    }

    private void onReset() {
        // Same path as DISCONNECT: native teardown from the UI thread could
        // block for seconds while the engine unwinds.
        appendLog("[ui] reset - stopping everything");
        disconnect();
    }

    // ---------------------------------------------------------------- refresh

    private void refresh() {
        int state = HeresyService.state();
        boolean up = tunnelUp();
        boolean torReady = TorManager.socksPort() > 0;

        if (state == HeresyService.STATE_CONNECTED && !up) {
            // The engine died underneath us: stop claiming a tunnel.
            state = HeresyService.STATE_IDLE;
        }

        if (up && state != HeresyService.STATE_STOPPING) {
            statusText.setText("CONNECTED");
            statusText.setTextColor(OK_GREEN);
            toggle.setText("DISCONNECT");
            toggle.setBackgroundTintList(ColorStateList.valueOf(0xFF2A2A2E));
        } else if (state == HeresyService.STATE_CONNECTING) {
            statusText.setText("STARTING TOR");
            statusText.setTextColor(0xFFD8B25A);
            toggle.setText("CANCEL");
            toggle.setBackgroundTintList(ColorStateList.valueOf(0xFF2A2A2E));
        } else if (state == HeresyService.STATE_STOPPING) {
            statusText.setText("STOPPING");
            statusText.setTextColor(DIM);
            toggle.setText("STOPPING");
            toggle.setBackgroundTintList(ColorStateList.valueOf(0xFF2A2A2E));
        } else if (torReady) {
            statusText.setText("TOR READY");
            statusText.setTextColor(0xFFD8B25A);
            toggle.setText("CONNECT");
            toggle.setBackgroundTintList(ColorStateList.valueOf(ACCENT));
        } else {
            statusText.setText("OFF");
            statusText.setTextColor(DIM);
            toggle.setText("CONNECT");
            toggle.setBackgroundTintList(ColorStateList.valueOf(ACCENT));
        }

        String log = Native.drainLog();
        if (log != null && !log.isEmpty()) {
            appendLog(log);
        }

        String stats = Native.stats();
        if (stats != null) {
            statsText.setText(describe(stats, torReady));
        }
        if (versionText.getText().length() == 0) {
            versionText.setText(Native.version());
        }
    }

    private void appendLog(String text) {
        String combined = logText.getText().toString();
        if (combined.length() > 0) {
            combined = combined + "\n";
        }
        combined = combined + text;
        if (combined.length() > LOG_LIMIT) {
            combined = combined.substring(combined.length() - LOG_LIMIT);
        }
        logText.setText(combined);
        logScroll.post(new Runnable() {
            @Override
            public void run() {
                logScroll.fullScroll(View.FOCUS_DOWN);
            }
        });
    }

    private String describe(String json, boolean torReady) {
        try {
            JSONObject object = new JSONObject(json);
            long uptime = object.optLong("uptime");
            String tor = torReady
                    ? "tor 127.0.0.1:" + TorManager.socksPort()
                    : "tor offline";
            // These counters are the honest answer to "is my traffic actually
            // going through tor?": our own probes bypass the VPN by design, so
            // only other apps' packets move them.
            return String.format(Locale.US,
                    "%s%nuptime %s%napps to tor  %d pkt / %s%ntor to apps  %d pkt / %s",
                    tor,
                    duration(uptime),
                    object.optLong("tx_packets"),
                    bytes(object.optLong("tx_bytes")),
                    object.optLong("rx_packets"),
                    bytes(object.optLong("rx_bytes")));
        } catch (Exception ignored) {
            return json;
        }
    }

    private String bytes(long value) {
        if (value < 1024) {
            return value + " B";
        }
        if (value < 1024L * 1024L) {
            return String.format(Locale.US, "%.0f KiB", value / 1024.0);
        }
        return String.format(Locale.US, "%.1f MiB", value / (1024.0 * 1024.0));
    }

    private String duration(long seconds) {
        if (seconds < 60) {
            return seconds + "s";
        }
        return String.format(Locale.US, "%dm %02ds", seconds / 60, seconds % 60);
    }

    private void askForNotificationPermission() {
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 1);
        }
    }
}
