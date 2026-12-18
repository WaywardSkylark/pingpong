// SPDX-License-Identifier: GPL-2.0-or-later
package app.pingpong;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Build;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.HashSet;
import java.util.Set;

/**
 * The background check: while the app isn't in front, asks the page what's new (GET news?since=N, with
 * the saved sign-in) and puts up one notification for each new question, tag of the user, and stuck
 * agent. Tapping one opens the app at it.
 *
 * How often: each run schedules the next a minute later (a one-off job with a network constraint).
 * Android runs it about then while the phone is in use, and in Doze only in its maintenance windows
 * (every 15 minutes or more): no wakelock is held and nothing keeps running between checks, so it
 * costs a short request a minute at most. A periodic job would be held to every 15 minutes even when
 * the phone is awake; a foreground service would need a notification of its own at all times.
 */
public class Check extends JobService {
    static final int JOB = 1;
    static final long EVERY_MS = 60_000;
    static final String CHANNEL = "pingpong";
    /** The page's pingpong this app was made for: a newer major or minor version is told about. */
    static final String EXPECTS = "0.13";

    /** Starts (or restarts) the checks: the next one a minute from now. */
    static void schedule(Context c) {
        JobInfo job = new JobInfo.Builder(JOB, new ComponentName(c, Check.class))
            .setMinimumLatency(EVERY_MS)
            .setOverrideDeadline(EVERY_MS * 15)
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setPersisted(true)
            .build();
        ((JobScheduler) c.getSystemService(JOB_SCHEDULER_SERVICE)).schedule(job);
    }

    static void channel(Context c) {
        NotificationChannel ch = new NotificationChannel(CHANNEL, "Questions, tags and stuck agents", NotificationManager.IMPORTANCE_DEFAULT);
        ch.setDescription("When an agent asks you something, tags you, or is stuck, while pingpong isn't open");
        c.getSystemService(NotificationManager.class).createNotificationChannel(ch);
    }

    @Override
    public boolean onStartJob(JobParameters params) {
        new Thread(() -> {
            try {
                check(this);
            } catch (Exception e) {
                // (unreachable, signed out, an older page: quietly tried again next time)
            }
            schedule(this);
            jobFinished(params, false);
        }).start();
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters params) {
        return true;
    }

    /** One look at the page: what's new, notified once each. */
    static void check(Context c) throws Exception {
        SharedPreferences p = c.getSharedPreferences(Main.PREFS, MODE_PRIVATE);
        String address = p.getString(Main.ADDRESS, null);
        String cookie = p.getString(Main.COOKIE, null);
        if (address == null || Main.inFront) {
            return;
        }
        Uri home = Uri.parse(address);
        if (!Main.allowed(home)) {
            return;
        }
        // (with the sign-in's cookie the page's own address; without it, the address with its secret)
        String base = cookie != null ? home.getScheme() + "://" + home.getEncodedAuthority() + "/" : (address.endsWith("/") ? address : address + "/");
        long since = p.getLong("since", -1);
        // (the first look asks from past the end: it learns where the chat is, and no old tag comes back)
        HttpURLConnection h = (HttpURLConnection) new URL(base + "news?since=" + (since < 0 ? 999_999_999L : since)).openConnection();
        h.setConnectTimeout(15_000);
        h.setReadTimeout(15_000);
        h.setInstanceFollowRedirects(false);
        if (cookie != null) {
            h.setRequestProperty("Cookie", cookie);
        }
        int code = h.getResponseCode();
        if (code != 200) {
            h.disconnect();
            return;
        }
        String text;
        try (InputStream in = h.getInputStream()) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0 && out.size() < 256 * 1024) {
                out.write(buf, 0, n);
            }
            text = out.toString(StandardCharsets.UTF_8.name());
        }
        h.disconnect();
        News news = News.read(text);
        // what was notified is what the last look listed: an open question or a stuck task is listed at every
        // look until it's over (so it's never told twice), and a tag only once (the next look starts after it)
        Set<String> told = p.getStringSet("told", new HashSet<>());
        Set<String> listed = new HashSet<>();
        for (News.Item item : news.items) {
            String key = item.kind + ":" + item.id;
            listed.add(key);
            if (!told.contains(key)) {
                notify(c, item);
            }
        }
        SharedPreferences.Editor e = p.edit().putStringSet("told", listed);
        if (news.next >= 0) {
            e.putLong("since", news.next);
        }
        if (news.version != null) {
            e.putString("page_version", news.version);
        }
        e.apply();
    }

    static void notify(Context c, News.Item item) {
        if (Build.VERSION.SDK_INT >= 33 && c.checkSelfPermission("android.permission.POST_NOTIFICATIONS") != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            return;
        }
        channel(c);
        String title;
        String go;
        switch (item.kind) {
            case "ask":
                title = item.who + " asks you";
                go = "chat";
                break;
            case "tag":
                title = item.who + " tagged you";
                go = "chat";
                break;
            default:
                title = item.who + " is stuck";
                go = "agents";
        }
        Intent open = new Intent(c, Main.class).putExtra(Main.GO, go).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        PendingIntent tap = PendingIntent.getActivity(c, (item.kind + item.id).hashCode(), open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification n = new Notification.Builder(c, CHANNEL)
            .setSmallIcon(R.drawable.ic_note)
            .setColor(0xFFFF7A2A)
            .setContentTitle(title)
            .setContentText(item.text)
            .setStyle(new Notification.BigTextStyle().bigText(item.text))
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build();
        c.getSystemService(NotificationManager.class).notify((item.kind + ":" + item.id).hashCode(), n);
    }
}
