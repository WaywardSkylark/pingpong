#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Turn docs/*.md into one phone-sized HTML page: scripts/docs-html.py OUT.html
shortcut: handles only the Markdown the docs use (headings, lists, tables, quotes, indented code); use a real converter if they outgrow it."""
import os,re,html,sys
order=['README','getting-started','chat-and-agents','agents-any-program','board','phone','ssh-client','troubleshooting','commands','settings','security']
def inline(s):
    s=html.escape(s,quote=False)
    s=re.sub(r'`([^`]+)`',r'<code>\1</code>',s)
    s=re.sub(r'\*\*([^*]+)\*\*',r'<b>\1</b>',s)
    s=re.sub(r'\[([^\]]+)\]\((#[a-zA-Z0-9_-]+)\)',r'<a href="\2">\1</a>',s)
    s=re.sub(r'\[([^\]]+)\]\((?:\.\./)?([A-Za-z-]+)\.md(?:#[^)]*)?\)',r'<a href="#\2">\1</a>',s)
    s=re.sub(r'\[([^\]]+)\]\((https?://[^)]+)\)',r'<a href="\2">\1</a>',s)
    return s
END={'ul':'</li></ul>','ol':'</li></ol>','pre':'</pre>','table':'</table>','quote':'</blockquote>'}
def conv(t):
    out=[];para=[];mode=[None]
    targets=set(re.findall(r'\]\(#([a-zA-Z0-9_-]+)\)',t))
    def flush():
        if para: out.append('<p>'+inline(' '.join(para))+'</p>'); para.clear()
    def close():
        if mode[0]: out.append(END[mode[0]]); mode[0]=None
    for l in t.split('\n'):
        if mode[0]=='pre' and (l.startswith('    ') or not l.strip()):
            out.append(html.escape(l[4:])); continue
        if l.startswith('    ') and not para and mode[0] not in('ul','ol'):
            close(); mode[0]='pre'; out.append('<pre>'+html.escape(l[4:])); continue
        m=re.match(r'(#+) (.*)',l)
        if m:
            flush(); close(); n=len(m.group(1))
            slug=re.sub(r'[^a-z0-9_ -]','',m.group(2).lower()).replace(' ','-')
            anchor=f' id="{slug}"' if slug in targets else ''
            targets.discard(slug)
            out.append(f'<h{n}{anchor}>{inline(m.group(2))}</h{n}>')
            continue
        if l.startswith('|'):
            flush()
            if mode[0]!='table': close(); mode[0]='table'; out.append('<table>')
            if not re.match(r'\|[\s|:-]+$',l):
                cells=[c.strip().replace('\\|','|') for c in re.split(r'(?<!\\)\|',l.strip()[1:-1])]
                if out[-1]=='<table>': cols=len(cells)
                assert len(cells)==cols,f'{len(cells)} cells, not {cols}: {l}'
                out.append('<tr>'+''.join(f'<td>{inline(c)}</td>' for c in cells)+'</tr>')
            continue
        if l.startswith('>'):
            flush()
            if mode[0]!='quote': close(); mode[0]='quote'; out.append('<blockquote>')
            out.append(inline(l[1:].strip())); continue
        m=re.match(r'(- |\d+\. )(.*)',l)
        if m:
            flush(); k='ul' if m.group(1)=='- ' else 'ol'
            if mode[0]==k: out.append('</li><li>'+inline(m.group(2)))
            else: close(); mode[0]=k; out.append(f'<{k}><li>'+inline(m.group(2)))
            continue
        if not l.strip(): flush(); close(); continue
        if mode[0] in('ul','ol'): out.append(' '+inline(l.strip())); continue
        close(); para.append(l.strip())
    assert not targets, f"Missing guide headings: {sorted(targets)}"
    flush(); close(); return '\n'.join(out)
here=os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','docs')
body=''.join(f'<section id="{n}">{conv(open(os.path.join(here,n+".md")).read())}</section><p><a href="#README">Back to the top</a></p><hr>' for n in order)
css='''body{font:17px/1.55 system-ui,sans-serif;margin:0 auto;max-width:42rem;padding:1rem;background:#15171c;color:#d4d7dd}
a{color:#f08a3c}h1{font-size:1.5rem;margin-top:2rem}h2{font-size:1.2rem}h3{font-size:1.05rem}code,pre{background:#1d1f25;border-radius:4px;font-size:.9em}
code{padding:.1em .3em}pre{padding:.7em;overflow-x:auto}table{border-collapse:collapse;display:block;overflow-x:auto}
td{border:1px solid #3a3d45;padding:.3em .5em;vertical-align:top}blockquote{border-left:3px solid #f08a3c;margin:1em 0;padding:.5em .8em;background:#1d1f25}hr{border:0;border-top:1px solid #3a3d45}li{margin:.3em 0}'''
open(sys.argv[1],'w').write(f'<!doctype html><!-- SPDX-License-Identifier: GPL-2.0-or-later --><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>pingpong user guide</title><style>{css}</style>{body}</html>')
assert body.count('<h1>')==len(order) and body.count('<ul>')==body.count('</ul>') and body.count('<pre>')==body.count('</pre>')
print('ok',len(body))
