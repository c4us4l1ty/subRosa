package dev.heresy.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONObject;

import java.util.Locale;

/**
 * Single screen: status, one big toggle, a Tor probe, and a log tail.
 * Built programmatically on purpose - no XML layouts and no AndroidX, which
 * keeps the APK small and the build dependency-free.
 */
public class MainActivity extends Activity {

    private static final int BG = 0xFF0B0B0C;
    private static final int PANEL = 0xFF141417;
    private static final int TEXT = 0xFFEAE7E2;
    private static final int DIM = 0xFF8A8680;
    private static final int ACCENT = 0xFFC8263B;
    private static final int OK_GREEN = 0xFF43D17C;

    private static final int POLL_MS = 900;
    private static final int LOG_LIMIT = 12000;

    private TextView statusText;
    private TextView statsText;
    private TextView logText;
    private TextView versionText;
    private Button toggle;
    private ScrollView logScroll;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private boolean starting;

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

        TextView subtitle = label("transparent tor proxy  ·  root + tor daemon required", 12f, DIM, false);
        subtitle.setLetterSpacing(0.02f);
        root.addView(subtitle, marginTop(dp(6)));

        LinearLayout statusRow = new LinearLayout(this);
        statusRow.setOrientation(LinearLayout.HORIZONTAL);
        statusRow.setGravity(Gravity.CENTER_VERTICAL);
        statusRow.setPadding(0, dp(26), 0, 0);

        statusText = label("STOPPED", 20f, DIM, true);
        statusText.setLetterSpacing(0.12f);
        statusRow.addView(statusText);

        root.addView(statusRow);

        statsText = label("tcp 0   dns 0", 11f, DIM, true);
        statsText.setPadding(0, dp(8), 0, 0);
        root.addView(statsText);

        toggle = new Button(this);
        toggle.setText("ENABLE");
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
        toggle.setOnLongClickListener(new View.OnLongClickListener() {
            @Override
            public boolean onLongClick(View view) {
                Native.cleanup();
                Toast.makeText(MainActivity.this, "flushed leftover rules", Toast.LENGTH_SHORT).show();
                return true;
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

        Button settings = new Button(this);
        settings.setText("SETTINGS");
        settings.setTextSize(13f);
        settings.setTextColor(TEXT);
        settings.setBackgroundTintList(ColorStateList.valueOf(PANEL));
        actions.addView(settings, weight());

        probe.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                onProbe();
            }
        });
        settings.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                openSettings();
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

    private void onToggle() {
        if (starting) {
            return;
        }
        starting = true;
        boolean running = Native.isRunning();
        Intent intent = new Intent(this, HeresyService.class);
        intent.setAction(running ? HeresyService.ACTION_STOP : HeresyService.ACTION_START);
        if (running) {
            startService(intent);
        } else {
            startForegroundService(intent);
        }
        handler.postDelayed(new Runnable() {
            @Override
            public void run() {
                starting = false;
                refresh();
            }
        }, 1200);
    }

    private void onProbe() {
        final String endpoint = Prefs.socks(this);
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

    private void openSettings() {
        final SharedPreferences prefs = Prefs.get(this);

        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(20), dp(12), dp(20), dp(4));

        EditText socks = field("tor socks  host:port", Prefs.socks(this));
        EditText tcpPort = field("transparent tcp port", Prefs.tcpPort(this));
        EditText dnsPort = field("transparent dns port", Prefs.dnsPort(this));
        EditText resolver = field("dns resolver  ip[:port]", Prefs.resolver(this));
        EditText torPkg = field("tor app package", Prefs.torPackage(this));
        EditText exclude = field("extra excluded packages (comma)", Prefs.excludePackages(this));

        box.addView(socks);
        box.addView(tcpPort);
        box.addView(dnsPort);
        box.addView(resolver);
        box.addView(torPkg);
        box.addView(exclude);

        final CheckBox udp = checkbox("drop non-DNS UDP (prevents leaks)", Prefs.blockUdp(this));
        final CheckBox ipv6 = checkbox("block IPv6 egress (prevents leaks)", Prefs.blockIpv6(this));
        final CheckBox local = checkbox("keep LAN/private ranges direct", Prefs.excludePrivate(this));
        box.addView(udp);
        box.addView(ipv6);
        box.addView(local);

        box.addView(label("changes apply on the next start", 11f, DIM, false));

        ScrollView wrapper = new ScrollView(this);
        wrapper.addView(box);

        new AlertDialog.Builder(this)
                .setTitle("Settings")
                .setView(wrapper)
                .setPositiveButton("SAVE", new DialogInterface.OnClickListener() {
                    @Override
                    public void onClick(DialogInterface dialog, int which) {
                        SharedPreferences.Editor editor = prefs.edit();
                        editor.putString(Prefs.KEY_SOCKS, socks.getText().toString().trim());
                        editor.putString(Prefs.KEY_TCP_PORT, tcpPort.getText().toString().trim());
                        editor.putString(Prefs.KEY_DNS_PORT, dnsPort.getText().toString().trim());
                        editor.putString(Prefs.KEY_RESOLVER, resolver.getText().toString().trim());
                        editor.putString(Prefs.KEY_TOR_PKG, torPkg.getText().toString().trim());
                        editor.putString(Prefs.KEY_EXCLUDE_PKGS, exclude.getText().toString().trim());
                        editor.putBoolean(Prefs.KEY_BLOCK_UDP, udp.isChecked());
                        editor.putBoolean(Prefs.KEY_BLOCK_IPV6, ipv6.isChecked());
                        editor.putBoolean(Prefs.KEY_EXCLUDE_PRIVATE, local.isChecked());
                        editor.apply();
                        Toast.makeText(MainActivity.this, "saved", Toast.LENGTH_SHORT).show();
                    }
                })
                .setNegativeButton("CANCEL", null)
                .show();
    }

    private EditText field(String hint, String value) {
        EditText edit = new EditText(this);
        edit.setHint(hint);
        edit.setText(value);
        edit.setTextColor(TEXT);
        edit.setHintTextColor(DIM);
        edit.setTextSize(13f);
        edit.setSingleLine(true);
        edit.setInputType(InputType.TYPE_CLASS_TEXT);
        edit.setPadding(0, dp(10), 0, dp(10));
        return edit;
    }

    private CheckBox checkbox(String text, boolean checked) {
        CheckBox box = new CheckBox(this);
        box.setText(text);
        box.setTextColor(TEXT);
        box.setTextSize(13f);
        box.setChecked(checked);
        box.setPadding(0, dp(6), 0, dp(6));
        return box;
    }

    // ---------------------------------------------------------------- refresh

    private void refresh() {
        boolean running = Native.isRunning();
        statusText.setText(running ? "RUNNING" : "STOPPED");
        statusText.setTextColor(running ? OK_GREEN : DIM);
        toggle.setText(running ? "DISABLE" : "ENABLE");
        toggle.setBackgroundTintList(ColorStateList.valueOf(running ? 0xFF2A2A2E : ACCENT));

        String log = Native.drainLog();
        if (log != null && !log.isEmpty()) {
            appendLog(log);
        }

        String stats = Native.stats();
        if (stats != null) {
            statsText.setText(describe(stats));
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

    private String describe(String json) {
        try {
            JSONObject object = new JSONObject(json);
            return String.format(Locale.US,
                    "tcp %d  fail %d   dns %d  fail %d%nup %s   down %s",
                    object.optLong("tcp"),
                    object.optLong("tcp_failed"),
                    object.optLong("dns"),
                    object.optLong("dns_failed"),
                    human(object.optLong("up")),
                    human(object.optLong("down")));
        } catch (Exception ignored) {
            return json;
        }
    }

    private String human(long bytes) {
        if (bytes < 1024) {
            return bytes + " B";
        }
        if (bytes < 1024 * 1024) {
            return String.format(Locale.US, "%.1f KiB", bytes / 1024.0);
        }
        return String.format(Locale.US, "%.1f MiB", bytes / (1024.0 * 1024.0));
    }

    private void askForNotificationPermission() {
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 1);
        }
    }
}
