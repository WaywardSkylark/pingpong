// SPDX-License-Identifier: GPL-2.0-or-later
package app.pingpong;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.DownloadManager;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.net.Uri;
import android.os.Bundle;
import android.os.Environment;
import android.text.InputType;
import android.view.Menu;
import android.view.MenuItem;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.URLUtil;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.webkit.ValueCallback;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.Toast;

/**
 * pingpong for Android: the page pingpong serves for the phone, in one full-screen WebView.
 *
 * The address (with its secret) is asked for on the first start and kept in the app's private
 * storage; nothing of anyone's is built in. Once the page has signed the app in, its cookie stands
 * for the secret and the app opens the page's own address without it. Only https addresses are
 * loaded, or plain http to this phone itself and Tailscale's addresses (100.64.0.0/10). Links to
 * other sites open in the browser; files from the Shared tab are saved to Downloads.
 */
public class Main extends Activity {
    static final String PREFS = "pingpong";
    static final String ADDRESS = "address";
    /** The sign-in's cookie, kept for the background check (Check), which has no WebView. */
    static final String COOKIE = "cookie";
    /** A notification's tap: which part of the page to open ("chat" or "agents"). */
    static final String GO = "go";
    /** The app is in front: the background check notifies nothing then (the page shows it all). */
    static volatile boolean inFront;
    /** The file chooser the page's upload asked for; it answers the WebView when the phone does. */
    private ValueCallback<Uri[]> picked;
    private static final int PICK_FILE = 1;
    private WebView web;
    /** The address with its secret was tried once already after the page's own address said "not found". */
    private boolean retried;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        web = new WebView(this);
        web.setBackgroundColor(Color.rgb(0x15, 0x18, 0x12));
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        // (the page puts the Agents view in a drawer on the left in the app: it knows the app by this)
        s.setUserAgentString(s.getUserAgentString() + " pingpong-app");
        s.setDomStorageEnabled(true);
        s.setAllowFileAccess(false);
        // (the Shared tab's upload: the file the phone's picker hands back is a content:// URI, which a
        // WebView opens for the page only with content access on. The page's CSP keeps it to its own
        // origin, and links elsewhere open in the browser, so it can't read anything of its own choosing.)
        s.setAllowContentAccess(true);
        s.setSupportMultipleWindows(false);
        s.setMediaPlaybackRequiresUserGesture(true);
        CookieManager.getInstance().setAcceptCookie(true);
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, false);
        // (the page asks with confirm() before stopping or ending an agent, and with prompt() for the PIN:
        // a WebView shows those only with a WebChromeClient; without one they answer "no" at once)
        web.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> after, FileChooserParams params) {
                // (the Shared tab's upload: a WebView's <input type=file> opens nothing without this)
                if (picked != null) {
                    picked.onReceiveValue(null);
                }
                picked = after;
                Intent pick = new Intent(Intent.ACTION_GET_CONTENT);
                pick.addCategory(Intent.CATEGORY_OPENABLE);
                pick.setType(Native.pickType(params.getAcceptTypes()));
                try {
                    startActivityForResult(Intent.createChooser(pick, "Choose a file"), PICK_FILE);
                } catch (ActivityNotFoundException e) {
                    picked = null;
                    return false;
                }
                return true;
            }
        });
        // (the page copies the shared clipboard to this phone itself; a WebView's navigator.clipboard
        // needs a secure page, and the page may be plain http on Tailscale)
        web.addJavascriptInterface(new Bridge(), "PingpongNative");
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                // (the page has loaded from a saved address: now is the time to offer notifications)
                if (home() != null && sameSite(Uri.parse(url), home())) {
                    offerNotifications();
                }
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri to = request.getUrl();
                // (the page's own links stay here, and so does a picture it made itself, a blob: (the
                // screens' "tap it for full size"), which the browser couldn't open; anything else goes there)
                if (sameSite(to, home()) || "blob".equalsIgnoreCase(to.getScheme())) {
                    return false;
                }
                outside(to);
                return true;
            }

            @Override
            public void onReceivedHttpError(WebView view, WebResourceRequest request, WebResourceResponse response) {
                // the sign-in's cookie has run out (30 days) or was ended (a new secret): the page's own
                // address says "not found", so the saved address with its secret signs in again, once
                Uri h = home();
                if (request.isForMainFrame() && response.getStatusCode() == 404 && h != null && !retried
                        && request.getUrl().getPath() != null && request.getUrl().getPath().equals("/") && h.getPath() != null && !h.getPath().equals("/")) {
                    retried = true;
                    view.loadUrl(h.toString());
                }
            }
        });
        web.setDownloadListener((url, agent, disposition, mime, length) -> download(url, agent, disposition, mime));
        FrameLayout root = new FrameLayout(this);
        // (the page stays clear of the status and navigation bars)
        root.setFitsSystemWindows(true);
        root.addView(web, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        setContentView(root);
        if (saved != null) {
            web.restoreState(saved);
        } else if (home() == null) {
            askAddress(false);
        } else {
            open();
        }
        Check.channel(this);
    }

    /** Android 13 and later: notifications are asked for once, after the page has first loaded (not at the
     *  first launch), saying first what they'll be (NN/g on push notifications). */
    private void offerNotifications() {
        SharedPreferences p = getSharedPreferences(PREFS, MODE_PRIVATE);
        if (android.os.Build.VERSION.SDK_INT < 33 || p.getBoolean("asked_notifications", false)) {
            return;
        }
        p.edit().putBoolean("asked_notifications", true).apply();
        new AlertDialog.Builder(this)
            .setTitle("Notifications")
            .setMessage("pingpong can tell you, while the app isn't on screen, when a question is waiting for you, when a message tags you, and when an agent is stuck. Nothing else. Android settings can turn them off later.")
            .setNegativeButton("Not now", null)
            .setPositiveButton("Allow notifications", (d, w) -> requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 1))
            .show();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        String go = intent.getStringExtra(GO);
        if (go != null && home() != null) {
            Uri h = home();
            String root = h.getScheme() + "://" + h.getEncodedAuthority() + "/";
            web.loadUrl(go.equals("agents") ? root + "#agents" : root);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        inFront = true;
        String page = getSharedPreferences(PREFS, MODE_PRIVATE).getString("page_version", null);
        if (News.newer(page, Check.EXPECTS) && !page.equals(getSharedPreferences(PREFS, MODE_PRIVATE).getString("warned_version", ""))) {
            getSharedPreferences(PREFS, MODE_PRIVATE).edit().putString("warned_version", page).apply();
            Toast.makeText(this, "The page's pingpong (" + page + ") is newer than this app knows (" + Check.EXPECTS + "): see About", Toast.LENGTH_LONG).show();
        }
        // (what was notified is on the page now)
        ((android.app.NotificationManager) getSystemService(NOTIFICATION_SERVICE)).cancelAll();
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        web.saveState(out);
    }

    @Override
    protected void onPause() {
        super.onPause();
        inFront = false;
        // (the sign-in's cookie is written down, so it survives the app being closed, and kept for the
        // background check, which then starts: a minute from now, and on from there)
        CookieManager.getInstance().flush();
        Uri h = home();
        if (h != null) {
            String cookie = CookieManager.getInstance().getCookie(h.getScheme() + "://" + h.getEncodedAuthority() + "/");
            String session = null;
            if (cookie != null) {
                for (String c : cookie.split(";")) {
                    if (c.trim().startsWith("pp_session=")) {
                        session = c.trim();
                    }
                }
            }
            getSharedPreferences(PREFS, MODE_PRIVATE).edit().putString(COOKIE, session).apply();
            try {
                Check.schedule(this);
            } catch (RuntimeException e) {
                // (no background check is better than the app closing as it leaves the screen)
            }
        }
    }

    @Override
    public void onBackPressed() {
        if (web.canGoBack()) {
            web.goBack();
        } else {
            super.onBackPressed();
        }
    }

    /** The phone's answer to the page's file chooser: the file it picked, or nothing if it backed out. */
    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request == PICK_FILE) {
            Uri[] uris = null;
            if (result == RESULT_OK && data != null) {
                if (data.getClipData() != null) {
                    ClipData clip = data.getClipData();
                    uris = new Uri[clip.getItemCount()];
                    for (int i = 0; i < clip.getItemCount(); i++) {
                        uris[i] = clip.getItemAt(i).getUri();
                    }
                } else if (data.getData() != null) {
                    uris = new Uri[] {data.getData()};
                }
            }
            ValueCallback<Uri[]> after = picked;
            picked = null;
            if (after != null) {
                after.onReceiveValue(uris);
            }
            return;
        }
        super.onActivityResult(request, result, data);
    }

    @Override
    public boolean onCreateOptionsMenu(Menu menu) {
        getMenuInflater().inflate(R.menu.main, menu);
        return true;
    }

    @Override
    public boolean onOptionsItemSelected(MenuItem item) {
        if (item.getItemId() == R.id.reload) {
            web.reload();
            return true;
        }
        if (item.getItemId() == R.id.address) {
            askAddress(true);
            return true;
        }
        if (item.getItemId() == R.id.about) {
            about();
            return true;
        }
        return super.onOptionsItemSelected(item);
    }

    /** The app's version, the page's (as the background check last heard it), and whether that's newer. */
    private void about() {
        String mine = "?";
        try {
            mine = getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (Exception e) {
            // (unknown)
        }
        String page = getSharedPreferences(PREFS, MODE_PRIVATE).getString("page_version", null);
        String text = "pingpong for Android " + mine + ", made for pingpong " + Check.EXPECTS + ".\n\nThe page's pingpong: " + (page == null ? "not heard yet (it's asked a minute after the app leaves the screen)" : page) + ".";
        if (News.newer(page, Check.EXPECTS)) {
            text += "\n\nThe page's pingpong is newer than this app knows: install the newer app (pingpong.apk among the shared files).";
        }
        new AlertDialog.Builder(this).setTitle("About").setMessage(text).setPositiveButton("OK", null).show();
    }

    /** The address given, or null before the first one. */
    private Uri home() {
        String a = getSharedPreferences(PREFS, MODE_PRIVATE).getString(ADDRESS, null);
        return a == null ? null : Uri.parse(a);
    }

    /** The page: its own address when a sign-in cookie is kept for it, else the address with its secret. */
    private void open() {
        Uri h = home();
        String root = h.getScheme() + "://" + h.getEncodedAuthority() + "/";
        String cookies = CookieManager.getInstance().getCookie(root);
        web.loadUrl(cookies != null && cookies.contains("pp_session=") ? root : h.toString());
    }

    private void askAddress(boolean cancellable) {
        askAddress(cancellable, null, null);
    }

    /** The address dialog; after a wrong one, again with what was typed still in the box and the reason in
     *  the dialog (not a toast that vanishes: NN/g on error messages). */
    private void askAddress(boolean cancellable, String typed, String problem) {
        EditText box = new EditText(this);
        box.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        box.setHint("https://…/SECRET/");
        Uri h = home();
        if (typed != null) {
            box.setText(typed);
            box.setSelection(typed.length());
        } else if (h != null) {
            box.setText(h.toString());
        }
        String help = "Paste the address pingpong phone prints on your computer, with the secret in it. It's kept on this phone only. https, or http on Tailscale (100.x.y.z).";
        AlertDialog.Builder b = new AlertDialog.Builder(this)
            .setTitle("The page's address")
            .setMessage(problem == null ? help : problem + "\n\n" + help)
            .setView(box)
            .setCancelable(cancellable)
            .setPositiveButton("Open", (d, w) -> {
                String text = box.getText().toString().trim();
                Uri u = Uri.parse(text);
                if (!allowed(u)) {
                    askAddress(cancellable, text, text.isEmpty()
                        ? "There's no address yet: paste the one pingpong phone prints."
                        : "This address can't be used: it has to start with https://, or be http:// to a Tailscale address (100.x.y.z) or 127.0.0.1.");
                    return;
                }
                if (h != null && !sameSite(u, h)) {
                    // (another machine or another secret: the old sign-in isn't kept for it)
                    CookieManager.getInstance().removeAllCookies(null);
                }
                getSharedPreferences(PREFS, MODE_PRIVATE).edit().putString(ADDRESS, u.toString()).remove(COOKIE).remove("since").remove("told").remove("page_version").apply();
                web.clearHistory();
                web.loadUrl(u.toString());
            });
        if (cancellable) {
            b.setNegativeButton("Cancel", null);
        }
        b.show();
    }

    /** https anywhere; http only to this phone itself or to an address in Tailscale's 100.64.0.0/10. */
    static boolean allowed(Uri u) {
        if (u == null || u.getHost() == null || u.getHost().isEmpty()) {
            return false;
        }
        String scheme = u.getScheme() == null ? "" : u.getScheme().toLowerCase();
        if (scheme.equals("https")) {
            return true;
        }
        return scheme.equals("http") && (u.getHost().equals("127.0.0.1") || tailscale(u.getHost()));
    }

    static boolean tailscale(String host) {
        String[] p = host.split("\\.");
        if (p.length != 4) {
            return false;
        }
        int[] n = new int[4];
        for (int i = 0; i < 4; i++) {
            if (!p[i].matches("[0-9]{1,3}")) {
                return false;
            }
            n[i] = Integer.parseInt(p[i]);
            if (n[i] > 255) {
                return false;
            }
        }
        return n[0] == 100 && n[1] >= 64 && n[1] < 128;
    }

    static boolean sameSite(Uri a, Uri b) {
        return a != null && b != null && a.getScheme() != null && a.getScheme().equalsIgnoreCase(b.getScheme())
            && a.getHost() != null && a.getHost().equalsIgnoreCase(b.getHost()) && a.getPort() == b.getPort();
    }

    private void outside(Uri to) {
        String scheme = to.getScheme() == null ? "" : to.getScheme().toLowerCase();
        if (!scheme.equals("http") && !scheme.equals("https") && !scheme.equals("mailto")) {
            return;
        }
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, to));
        } catch (ActivityNotFoundException e) {
            Toast.makeText(this, "Nothing on this phone opens " + to, Toast.LENGTH_SHORT).show();
        }
    }

    /** A file from the page (the Shared tab): saved to Downloads, with the sign-in's cookie. */
    private void download(String url, String agent, String disposition, String mime) {
        Uri u = Uri.parse(url);
        if (!sameSite(u, home())) {
            outside(u);
            return;
        }
        String name = URLUtil.guessFileName(url, disposition, mime);
        DownloadManager.Request r = new DownloadManager.Request(u);
        String cookies = CookieManager.getInstance().getCookie(url);
        if (cookies != null) {
            r.addRequestHeader("Cookie", cookies);
        }
        r.addRequestHeader("User-Agent", agent);
        r.setMimeType(mime);
        r.setTitle(name);
        r.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
        r.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name);
        ((DownloadManager) getSystemService(DOWNLOAD_SERVICE)).enqueue(r);
        Toast.makeText(this, "Saving " + name + " to Downloads", Toast.LENGTH_SHORT).show();
    }

    /**
     * What the page may ask of the phone itself, through window.PingpongNative. No page of anyone
     * else's is ever loaded here (links to other sites open in the browser), so its script is the only
     * caller.
     */
    public class Bridge {
        /** Puts text on this phone's clipboard (the page's own clipboard API needs a secure page). */
        @JavascriptInterface
        public void copy(String text) {
            runOnUiThread(() -> {
                try {
                    ((ClipboardManager) getSystemService(CLIPBOARD_SERVICE)).setPrimaryClip(ClipData.newPlainText("pingpong", text));
                } catch (Exception e) {
                    Toast.makeText(Main.this, "Couldn't copy to this phone", Toast.LENGTH_SHORT).show();
                }
            });
        }

        /** The largest file the page may upload: the chat's own limit, so both say the same number. */
        @JavascriptInterface
        public long maxUpload() {
            return Native.MAX_UPLOAD;
        }
    }
}
