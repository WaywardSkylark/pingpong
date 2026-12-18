// SPDX-License-Identifier: GPL-2.0-or-later
import app.pingpong.News;

/** The page's news, as the app reads it (plain Java: build.sh runs it before building). */
public class NewsTest {
    static void check(boolean ok, String what) {
        if (!ok) {
            System.out.println("NewsTest FAIL: " + what);
            System.exit(1);
        }
    }

    public static void main(String[] a) {
        News n = News.read("version\t0.11.0\nnext\t812\nask\tdesk-1-9\tsam\tShip it?\ntag\tdesk-1-10\tclaude\t@you look\twith a tab\nstuck\tt-3\tdesk-1\tgiven, never taken\nask\t\tx\tno id\nfuture\tthing\nask\tbad");
        check("0.11.0".equals(n.version), "version");
        check(n.next == 812, "next");
        check(n.items.size() == 3, "three items: no id, unknown kinds and short lines passed over");
        check(n.items.get(1).text.equals("@you look\twith a tab"), "a tab inside the text is kept");
        check(n.items.get(2).kind.equals("stuck") && n.items.get(2).who.equals("desk-1"), "stuck");
        check(News.read("").items.isEmpty() && News.read("").next == -1, "empty");
        check(!News.newer("0.11.4", "0.11") && News.newer("0.12.0", "0.11") && News.newer("1.0.0", "0.11") && !News.newer(null, "0.11") && !News.newer("0.10.1", "0.11"), "newer: by major or minor only");
        check(News.read("tag\ta\tb\t" + "x".repeat(300)).items.get(0).text.length() == 201, "a long text is cut at 200");
        System.out.println("NewsTest: ok");
    }
}
