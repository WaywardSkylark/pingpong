#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# android/build.sh: builds pingpong.apk (the phone's page in an app) without gradle: aapt2 for the
# resources, javac, d8, zipalign, apksigner.
#
#   android/build.sh            -> android/build/pingpong.apk
#
# Needs a JDK (JAVA_HOME, or java on the PATH) and the Android SDK (ANDROID_HOME) with build-tools
# and one platform (sdkmanager "build-tools;36.1.0" "platforms;android-36"). Signs with the key in
# PINGPONG_ANDROID_KEY (default ~/.config/pingpong-android/release.jks, password in the file beside it,
# release.pass), which is never in the repository; the first run makes one if there's none.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
SDK=${ANDROID_HOME:-$HOME/.local/opt/android-sdk}
[ -n "${JAVA_HOME:-}" ] || { [ -x "$HOME/.local/opt/jdk/bin/java" ] && JAVA_HOME=$HOME/.local/opt/jdk; }
[ -n "${JAVA_HOME:-}" ] && PATH=$JAVA_HOME/bin:$PATH
BT=${BUILD_TOOLS:-$(ls -d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -1)}
JAR=${ANDROID_JAR:-$(ls -d "$SDK"/platforms/android-* 2>/dev/null | sort -V | tail -1)/android.jar}
[ -x "$BT/aapt2" ] && [ -f "$JAR" ] || { echo "build.sh: no Android build-tools or platform under $SDK (sdkmanager \"build-tools;36.1.0\" \"platforms;android-36\")"; exit 2; }
command -v javac >/dev/null || { echo "build.sh: no javac (a JDK: JAVA_HOME)"; exit 2; }
KEY=${PINGPONG_ANDROID_KEY:-$HOME/.config/pingpong-android/release.jks}
PASS=$(dirname "$KEY")/release.pass

out=$here/build
rm -rf "$out"
mkdir -p "$out/flat" "$out/gen" "$out/classes"

# the parser for the page's news and the app's own file-chooser and upload decisions, tested first
# (plain Java, no Android)
javac -nowarn -encoding UTF-8 -d "$out/test" "$here/src/app/pingpong/News.java" "$here/src/app/pingpong/Native.java" "$here/test/NewsTest.java" "$here/test/NativeTest.java"
java -cp "$out/test" NewsTest
java -cp "$out/test" NativeTest
rm -rf "$out/test"

# the resources, then the package with them and the manifest (and R.java for the code)
"$BT/aapt2" compile --dir "$here/res" -o "$out/flat"
"$BT/aapt2" link -I "$JAR" --manifest "$here/AndroidManifest.xml" --java "$out/gen" -o "$out/base.apk" "$out"/flat/*.flat
# the code, for Android's Java (11 is enough), into dex
javac -nowarn -source 11 -target 11 -encoding UTF-8 -classpath "$JAR" -d "$out/classes" $(find "$here/src" "$out/gen" -name '*.java') 2>&1 | grep -v "^warning: \[options\]\|^[0-9] warning" || true
"$BT/d8" --release --min-api 24 --lib "$JAR" --output "$out" $(find "$out/classes" -name '*.class')
# classes.dex into the package, aligned, signed
python3 - "$out/base.apk" "$out/classes.dex" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "a", zipfile.ZIP_DEFLATED) as z:
    z.write(sys.argv[2], "classes.dex")
PY
"$BT/zipalign" -f -p 4 "$out/base.apk" "$out/aligned.apk"
if [ ! -f "$KEY" ]; then
  mkdir -p "$(dirname "$KEY")"
  chmod 700 "$(dirname "$KEY")"
  head -c 24 /dev/urandom | base64 | tr -d '/+=' >"$PASS"
  chmod 600 "$PASS"
  keytool -genkeypair -keystore "$KEY" -storepass "$(cat "$PASS")" -keypass "$(cat "$PASS")" -alias pingpong -keyalg RSA -keysize 3072 -validity 10000 -dname "CN=pingpong" >/dev/null 2>&1
  chmod 600 "$KEY"
  echo "build.sh: made a signing key at $KEY (keep it: an update must be signed with the same one)"
fi
"$BT/apksigner" sign --ks "$KEY" --ks-pass "file:$PASS" --ks-key-alias pingpong --out "$out/pingpong.apk" "$out/aligned.apk"
"$BT/apksigner" verify "$out/pingpong.apk"
rm -rf "$out/flat" "$out/gen" "$out/classes" "$out/base.apk" "$out/aligned.apk" "$out/classes.dex" "$out"/*.idsig
echo "build.sh: $out/pingpong.apk ($(wc -c <"$out/pingpong.apk") bytes, sha256 $(sha256sum "$out/pingpong.apk" | cut -d' ' -f1))"
