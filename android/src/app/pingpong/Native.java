// SPDX-License-Identifier: GPL-2.0-or-later
package app.pingpong;

import java.util.Locale;

/**
 * What the app itself must decide for the page, in plain Java so build.sh can test it before the app
 * is built (as it does for News): the file chooser's type (a WebView hands the page's accept attribute
 * over as MIME types or as extensions) and the largest file an upload may carry (the chat's own limit,
 * chat::FILE_MAX, so the page, the chooser and the server all say the same number).
 */
public final class Native {
    /** 20 MB: what the shared files and the chat take, and so what the page's upload takes. */
    public static final long MAX_UPLOAD = 20L * 1024 * 1024;

    /** Whether a file of this many bytes is within the upload's limit. */
    public static boolean fits(long bytes) {
        return bytes >= 0 && bytes <= MAX_UPLOAD;
    }

    /** The MIME type for a file chooser: the first type the page accepts, or any file if it names none. */
    public static String pickType(String[] accept) {
        if (accept != null) {
            for (String a : accept) {
                if (a == null) {
                    continue;
                }
                String t = a.trim().toLowerCase(Locale.ROOT);
                if (t.isEmpty()) {
                    continue;
                }
                if (t.contains("/")) {
                    return t;
                }
                String m = mimeOf(t);
                if (m != null) {
                    return m;
                }
            }
        }
        return "*/*";
    }

    /** A common extension (".jpg" or "jpg") as its type; null when this doesn't know it. */
    static String mimeOf(String extension) {
        String e = extension.startsWith(".") ? extension.substring(1) : extension;
        switch (e) {
            case "jpg": case "jpeg": return "image/jpeg";
            case "png": return "image/png";
            case "gif": return "image/gif";
            case "webp": return "image/webp";
            case "pdf": return "application/pdf";
            case "txt": case "md": case "log": return "text/plain";
            case "json": return "application/json";
            case "zip": return "application/zip";
            case "apk": return "application/vnd.android.package-archive";
            case "mp3": return "audio/mpeg";
            case "wav": return "audio/wav";
            case "ogg": case "oga": case "opus": return "audio/ogg";
            case "mp4": case "m4v": return "video/mp4";
            case "webm": return "video/webm";
            default: return null;
        }
    }
}
