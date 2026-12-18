#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# scripts/dupcheck.sh BRANCH [BASE]: before you write something, is there one already?
#
#   sh scripts/dupcheck.sh BRANCH          (BASE: develop)
#   sh scripts/dupcheck.sh BRANCH BASE     (any two commits: for a merge M, M^2 against M^1)
#   sh scripts/dupcheck.sh --self-test     (checks what it counts as a look-alike)
#
# Lists the functions BRANCH adds or changes against BASE (from 'git diff BASE...BRANCH': Rust first, and
# JavaScript's 'function NAME(' in the page), and for each the functions already in BASE that look like it:
# the same name elsewhere, or a near name (most of the same words, or a letter or two apart), and, when a
# graphify-out/graph.json is there (graphify update .), graphify's nearest matches for the name. It's
# advice, to look at before writing or merging: a look-alike is a question ("could this have used that?"),
# not a verdict. Exit status 0, always.
#
# Environment: DUPCHECK_MAX (3): look-alikes shown per function; DUPCHECK_TESTS=1: tests' functions too.
branch=${1:-}
base=${2:-develop}
# (a clone may have develop only as origin/develop)
if [ -z "${2:-}" ] && ! git rev-parse --verify -q develop >/dev/null 2>&1; then base=origin/develop; fi
if [ -z "$branch" ]; then
  echo "scripts/dupcheck.sh BRANCH [BASE]: the functions BRANCH adds or changes, and the existing ones that look like them (BASE: develop)"
  exit 0
fi
root=$(git rev-parse --show-toplevel 2>/dev/null) || { echo "dupcheck: not in a git repository"; exit 0; }
cd "$root" || exit 0
python3 -I - "$branch" "$base" <<'EOF' || echo "dupcheck: it couldn't finish (see above); nothing was decided by it"
import os, re, subprocess, sys

branch, base = sys.argv[1], sys.argv[2]
MAX = int(os.environ.get('DUPCHECK_MAX', '3'))
TESTS = os.environ.get('DUPCHECK_TESTS') == '1'

def git(*a):
    r = subprocess.run(['git', *a], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit('dupcheck: git %s: %s' % (' '.join(a), r.stderr.strip().splitlines()[-1] if r.stderr.strip() else 'failed'))
    return r.stdout

SELFTEST = branch == '--self-test'
for ref in (() if SELFTEST else (branch, base)):
    if subprocess.run(['git', 'rev-parse', '--verify', '-q', ref + '^{commit}'], capture_output=True).returncode != 0:
        print("dupcheck: there's no branch or commit called %s here (git fetch first?)" % ref)
        sys.exit(0)

RUST = re.compile(r'^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)')
JS = re.compile(r'(?:^|[\s;{(])(?:async\s+)?function\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\(')
def kind(path):
    if path.endswith('.rs'):
        return RUST
    if path.endswith(('.js', '.html')):
        return JS
    return None

def decls(text, rx):
    """(line number, name, in tests) for each function declared in a file's text."""
    out, in_tests = [], False
    for i, line in enumerate(text.splitlines(), 1):
        if rx is RUST and re.match(r'^\s*mod\s+tests\b', line):
            in_tests = True
        for m in rx.finditer(line) if rx is JS else [rx.match(line)] if rx.match(line) else []:
            out.append((i, m.group(1), in_tests))
    return out

# ---- what BRANCH adds or changes ----
diff = '' if SELFTEST else git('diff', '-U0', '--no-color', '%s...%s' % (base, branch), '--', '*.rs', '*.js', '*.html')
files = {}  # path -> {'plus': set(names), 'minus': set(names), 'lines': [new line numbers changed]}
path = None
for line in diff.splitlines():
    if line.startswith('+++ '):
        path = line[6:] if line.startswith('+++ b/') else None
        if path is not None:
            files.setdefault(path, {'plus': set(), 'minus': set(), 'lines': []})
        continue
    if line.startswith('--- ') or path is None or kind(path) is None:
        continue
    f = files[path]
    m = re.match(r'^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@', line)
    if m:
        start, count = int(m.group(1)), int(m.group(2) or 1)
        f['lines'].extend(range(start, start + count) if count else [start])
        continue
    rx = kind(path)
    if line.startswith('+'):
        for _, name, _ in decls(line[1:], rx):
            f['plus'].add(name)
    elif line.startswith('-'):
        for _, name, _ in decls(line[1:], rx):
            f['minus'].add(name)

targets = []  # (what, name, path, line)
branch_tests = set()
for path, f in files.items():
    rx = kind(path)
    if rx is None:
        continue
    try:
        text = git('show', '%s:%s' % (branch, path))
    except SystemExit:
        continue  # (the file is gone on BRANCH)
    ds = decls(text, rx)
    branch_tests.update(n for _, n, t in ds if t or path.startswith('tests/'))
    seen = set()
    for (ln, name, tests) in ds:
        if name in f['plus'] and name not in f['minus'] and (TESTS or not tests) and name not in seen:
            targets.append(('added', name, path, ln))
            seen.add(name)
    # changed: the function a changed line falls in (the nearest declaration above it)
    for changed in sorted(set(f['lines'])):
        above = [d for d in ds if d[0] <= changed]
        if not above:
            continue
        ln, name, tests = above[-1]
        if name in seen or (tests and not TESTS):
            continue
        targets.append(('changed', name, path, ln))
        seen.add(name)

if not SELFTEST:
    print('dupcheck: %s against %s (advice: a look-alike is a question, not a verdict)' % (branch, base))
if not targets and not SELFTEST:
    print('  no function added or changed (Rust, or the page\'s JavaScript)')
    sys.exit(0)

# ---- what BASE has already ----
existing = []  # (path, line, name)
test_names = set()
for path in git('ls-tree', '-r', '--name-only', base).splitlines():
    rx = kind(path)
    if rx is None or path.startswith(('target/', 'graphify-out/')):
        continue
    try:
        text = git('show', '%s:%s' % (base, path))
    except SystemExit:
        continue
    for (ln, name, tests) in decls(text, rx):
        tests = tests or path.startswith('tests/')
        if tests:
            test_names.add(name)
        if TESTS or not tests:
            existing.append((path, ln, name))
# (what this branch adds itself isn't something it could have used instead)
own = {name for what, name, _, _ in targets if what == 'added'}

def words(n):
    return [w for w in re.split(r'_+|(?<=[a-z0-9])(?=[A-Z])', n.strip('_$').lower()) if w]

def edits(a, b):
    if abs(len(a) - len(b)) > 2:
        return 9
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb)))
        prev = cur
    return prev[-1]

GENERIC = {'new', 'default', 'from', 'fmt', 'drop', 'clone', 'eq', 'main', 'run', 'get', 'set', 'is', 'to', 'the', 'a', 'of', 'and', 'or', 'in', 'on'}
# (names many types or files have, each its own: the same name says nothing about a duplicate)
COMMON = GENERIC | {'ui', 'frame', 'update', 'draw', 'show', 'render', 'save', 'load', 'parse', 'read', 'write', 'open', 'close', 'start', 'stop', 'send', 'tick', 'poll', 'init', 'reset', 'apply', 'handle', 'call', 'name', 'text', 'id', 'len', 'next', 'build', 'check', 'go', 'esc', 'get', 'post'}
def why(name, other):
    """Why OTHER looks like NAME (None: it doesn't)."""
    if other == name:
        return None if name.lower() in COMMON or len(name) < 4 else 'the same name'
    a, b = words(name), words(other)
    shared = [w for w in a if w in b and w not in GENERIC]
    if len(a) >= 2 and len(b) >= 2 and len(shared) >= 2 and len(shared) / len(set(a) | set(b)) >= 0.5:
        return 'most of the same words (%s)' % ', '.join(shared)
    if min(len(name), len(other)) >= 6 and edits(name.lower(), other.lower()) <= 2:
        return 'a letter or two apart'
    short = min((name, other), key=len)
    if len(short) >= 8 and len(words(short)) >= 2 and (name.lower() in other.lower() or other.lower() in name.lower()):
        return 'one name inside the other'
    return None

graph = os.path.join('graphify-out', 'graph.json')
def graphify(name, path):
    if not os.path.exists(graph):
        return []
    try:
        r = subprocess.run(['graphify', 'query', name, '--budget', '400', '--graph', graph], capture_output=True, text=True, timeout=60)
    except Exception:
        return []
    out = []
    for m in re.finditer(r'^NODE (\.?[A-Za-z_$][\w$]*)\(\) \[src=([^ ]+) loc=L(\d+)', r.stdout, re.M):
        other, src, ln = m.group(1).lstrip('.'), m.group(2), int(m.group(3))
        if other == name or other in own or other in test_names or other in branch_tests or src.startswith('tests/') or other.lower() in COMMON:
            continue
        out.append((src, ln, other))
    return out[:MAX]

if SELFTEST:
    # (what counts as a look-alike, and what doesn't)
    assert why('open_tasks', 'open_tasks') == 'the same name' and why('new', 'new') is None
    assert why('open_tasks', 'open_tasks_now').startswith('most') and why('state_shown', 'stale_shown') == 'a letter or two apart'
    assert why('agents', 'offline_agents') is None and why('chat_post', 'board_ui') is None
    assert [n for _, n, _ in decls('pub(crate) async fn go(x: u8) {}\nfn x(){}', RUST)] == ['go', 'x'] and [n for _, n, _ in decls('function draw(){} async function poll(){', JS)] == ['draw', 'poll']
    print('dupcheck: self-test ok')
    sys.exit(0)
PRI = {'the same name': 0}
quiet = []
for what, name, path, ln in targets:
    lines = []
    found = []
    for (p, l, other) in existing:
        if (p == path and other == name) or other in own:
            continue  # (itself, as BASE had it; or another of this branch's own)
        w = why(name, other)
        if w:
            found.append((PRI.get(w, 1 if w.startswith('most') else 2), p, l, other, w))
    found.sort()
    shown = {(p, other) for _, p, _, other, _ in found[:MAX]}
    for _, p, l, other, w in found[:MAX]:
        lines.append('    looks like %s  %s:%d  (%s)' % (other, p, l, w))
    for (p, l, other) in (graphify(name, path) if what == 'added' else []):
        if (p, other) not in shown:
            lines.append('    near it (graphify) %s  %s:%d' % (other, p, l))
            shown.add((p, other))
    if not shown and what == 'changed':
        quiet.append(name)
        continue
    print('%-7s %s  (%s:%d)' % (what, name, path, ln))
    print('\n'.join(lines) if lines else '    nothing that looks like it')
if quiet:
    print('changed, with nothing that looks like them: %s' % ', '.join(quiet))
EOF
exit 0
