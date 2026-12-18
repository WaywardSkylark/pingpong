#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# scripts/test.sh [ARGS]: cargo test --lib ARGS, then a check that the tests left the real pingpong
# alone: its instructions-told (which agents were told which version of the standing instructions)
# is as it was. (A unit test's window once outlived its own settings folder and told the real agents.)
real=${XDG_REAL:-$HOME/.config}/pingpong
before=$(cat "$real/instructions-told" 2>/dev/null | md5sum)
cargo test --lib "$@"
status=$?
if [ "$(cat "$real/instructions-told" 2>/dev/null | md5sum)" = "$before" ]; then
  echo "test.sh: the real instructions-told is unchanged"
else
  echo "test.sh: FAIL: the tests changed the real instructions-told ($real/instructions-told)"
  status=1
fi
exit $status
