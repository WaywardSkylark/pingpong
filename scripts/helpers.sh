#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# scripts/helpers.sh OUT.tar.gz: packs the scripts that make agents of other programs, with
# pingpong-api's providers. Unpacked in ~/.local they are where everything looks for them:
#   tar -xzf pingpong-helpers.tar.gz -C ~/.local
set -eu
out=$(realpath "${1:?scripts/helpers.sh OUT.tar.gz}")
cd "$(dirname "$0")"
# (pingpong-chatbot runs pingpong-chat-api)
tar -czf "$out" --owner=0 --group=0 --transform 's,^providers,share/pingpong/providers,;s,^pingpong-,bin/pingpong-,' \
  pingpong-api pingpong-codex pingpong-dsh pingpong-chatbot pingpong-chat-api providers
