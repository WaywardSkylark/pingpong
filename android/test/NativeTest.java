// SPDX-License-Identifier: GPL-2.0-or-later
import app.pingpong.Native;

/** The app's own decisions, as the file chooser and the page's upload use them (plain Java: build.sh
 *  runs it before building, like NewsTest). */
public class NativeTest {
    static void check(boolean ok, String what) {
        if (!ok) {
            System.out.println("NativeTest FAIL: " + what);
            System.exit(1);
        }
    }

    public static void main(String[] a) {
        check(Native.pickType(new String[] {"image/*"}).equals("image/*"), "a MIME type is used");
        check(Native.pickType(new String[] {".jpg"}).equals("image/jpeg"), "an extension is mapped");
        check(Native.pickType(new String[] {".PNG"}).equals("image/png"), "an extension in any case");
        check(Native.pickType(new String[] {".unknown", "application/pdf"}).equals("application/pdf"), "the first type it knows");
        check(Native.pickType(new String[] {"", "  "}).equals("*/*"), "nothing named: any file");
        check(Native.pickType(new String[] {""}).equals("*/*") && Native.pickType(null).equals("*/*"), "any file");
        check(Native.fits(0) && Native.fits(Native.MAX_UPLOAD) && Native.fits(Native.MAX_UPLOAD - 1), "within the limit");
        check(!Native.fits(Native.MAX_UPLOAD + 1) && !Native.fits(-1), "over the limit");
        check(Native.MAX_UPLOAD == 20L * 1024 * 1024, "20 MB, the chat's limit");
        System.out.println("NativeTest: ok");
    }
}
