// SPDX-License-Identifier: GPL-2.0-or-later
package app.pingpong;

import java.util.ArrayList;
import java.util.List;

/**
 * What the page's GET news?since=N answers: a line each, tab-separated.
 *   version  0.11.0                     the page's pingpong
 *   next     TOTAL                      where the chat is now (sent back as since)
 *   ask      ID  WHO  question          each question still open
 *   tag      ID  WHO  text              lines since N that tag the user
 *   stuck    ID  AGENT  why             each stuck task now
 * Anything else is passed over, so the page can say more later.
 */
public final class News {
    public static final class Item {
        public final String kind, id, who, text;

        Item(String kind, String id, String who, String text) {
            this.kind = kind;
            this.id = id;
            this.who = who;
            this.text = text;
        }
    }

    public String version;
    public long next = -1;
    public final List<Item> items = new ArrayList<>();

    public static News read(String text) {
        News n = new News();
        for (String line : text.split("\n")) {
            String[] f = line.split("\t", 4);
            switch (f[0]) {
                case "version":
                    if (f.length > 1) {
                        n.version = f[1].trim();
                    }
                    break;
                case "next":
                    if (f.length > 1) {
                        try {
                            n.next = Long.parseLong(f[1].trim());
                        } catch (NumberFormatException e) {
                            // (left as it was)
                        }
                    }
                    break;
                case "ask":
                case "tag":
                case "stuck":
                    if (f.length == 4 && !f[1].isEmpty()) {
                        String t = f[3].trim();
                        n.items.add(new Item(f[0], f[1], f[2], t.length() > 200 ? t.substring(0, 200) + "…" : t));
                    }
                    break;
                default:
            }
        }
        return n;
    }

    /** Whether the page's version is newer, in its major or minor number, than `expects` ("0.11"). */
    public static boolean newer(String page, String expects) {
        if (page == null) {
            return false;
        }
        int[] a = parts(page), b = parts(expects);
        return a[0] > b[0] || (a[0] == b[0] && a[1] > b[1]);
    }

    static int[] parts(String v) {
        String[] p = v.split("[.]");
        int[] out = new int[2];
        for (int i = 0; i < 2 && i < p.length; i++) {
            try {
                out[i] = Integer.parseInt(p[i].replaceAll("[^0-9].*", ""));
            } catch (NumberFormatException e) {
                out[i] = 0;
            }
        }
        return out;
    }
}
