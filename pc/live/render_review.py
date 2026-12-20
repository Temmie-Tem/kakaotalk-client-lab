"""Render the local Korean study notes and series, without importing any raw capture."""
import csv
import json
import os
import re
from pathlib import Path
from hashlib import sha256
from markdown_it import MarkdownIt

os.umask(0o077)
root = Path(__file__).resolve().parents[1] / 'runtime/20261219-025326/review'
with (root/'series.csv').open() as f:
    rows = list(csv.DictReader(f))
summary = json.loads((root/'summary.json').read_text())
assert summary['stop'] == float(rows[-1]['end_s']) and summary['stop'] > 2400
svg = ['''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 980 440" role="img" aria-labelledby="plot-title desc">
<title id="plot-title">실행 후 메인 프로세스 CPU와 상주 메모리</title>
<desc id="desc">실행 약 4분 40초부터 CPU는 140% 부근이다. RSS는 로그인 후 단계적으로 증가해 818.72 MiB로 끝난다.</desc>
<rect width="980" height="440" fill="#f6f9fb" rx="12"/>
<g font-family="sans-serif" font-size="14" fill="#334d62">''']
def x(seconds):
    return 68+seconds*875/summary['stop']
def label(xx, yy, text, anchor='middle', bold=400):
    svg.append(f'<text x="{xx:.1f}" y="{yy}" text-anchor="{anchor}" font-weight="{bold}">{text}</text>')
for a,b,name in [(133,151,'로그인'),(415,564,'방향 분리'),(763.25,947.25,'PCAP'),(1875.43,2025.46,'perf')]:
    svg.append(f'<rect x="{x(a):.1f}" y="49" width="{x(b)-x(a):.1f}" height="337" fill="#dce8ef"/>')
    label(x((a+b)/2),27,name)
for r in rows:
    if not 0 <= float(r['cpu_pct']) <= 160 or not 400 <= float(r['rss_mib']) <= 900:
        raise ValueError('Revise chart scale')
for col,title,top,lo,hi,ticks,color in [
    ('cpu_pct','CPU (%)',52,0,160,[0,40,80,120,160],'#09796f'),
    ('rss_mib','RSS (MiB)',251,400,900,[400,500,600,700,800,900],'#315cbb')]:
    def y(v):return top+135*(hi-v)/(hi-lo)
    label(10,top-24,title,'start',700)
    for v in ticks:
        yp=round(y(v),1)
        label(56,yp+5,v,'end')
        svg.append(f'<path d="M68 {yp}H943" stroke="#cbd8e1"/>')
    points=' '.join(f"{x(float(r['end_s'])):.1f},{y(float(r[col])):.1f}" for r in rows)
    svg.append(f'<polyline fill="none" stroke="{color}" stroke-width="2.6" stroke-linejoin="round" points="{points}"/>')
for m in range(0,41,5):
    label(x(60*m),414,m)
label(948,414,'경과 분','end')
svg.append('</g></svg>')
chart='\n'.join(svg)
(root/'trend.svg').write_text(chart)
body = MarkdownIt('commonmark',{'html':False}).enable('table').render((root/'SUMMARY.ko.md').read_text())
body = body.replace('<table>', '<div class="scroll"><table>').replace('</table>', '</table></div>')
body = re.sub('<img src="trend.svg"[^>]*>',chart,body)
links=[]
def anchor(m):
    n=m.group(1)
    links.append(f'<a href="#s{n}">{n} {m.group(2)}</a>')
    return f'<h2 id="s{n}">{n}. {m.group(2)}</h2>'
body = re.sub(r'<h2>(\d+)\. (.*?)</h2>',anchor,body)
assert len(links)==10 and '<svg' in body
page = '''<!doctype html><html lang="ko"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>카카오톡 경량 클라이언트 연구 결산 · 2026.12.19</title>
<style>
*{box-sizing:border-box}body{margin:0;background:#f3f6fa;color:#1c3347;font:16px/1.75 system-ui,sans-serif;word-break:keep-all;overflow-wrap:anywhere}
main{max-width:1060px;background:white;margin:2rem auto;padding:4% 5%;border-top:6px solid #087469;box-shadow:0 3px 20px #1928480a}
h1,h2,h3{line-height:1.4;letter-spacing:-.03em;color:#132c47}h1{margin:0;font-size:clamp(25px,3.5vw,38px)}h1+p{color:#53687d;font-size:14px;margin:.4rem 0 1.8rem}
h2{border-top:1px solid #d7e0e7;padding-top:1.5rem;margin-top:3rem;font-size:23px}h3{margin-top:2em;font-size:19px}
a{color:#06685e;text-underline-offset:4px}strong{color:#0b5956}
nav{background:#eff6f6;display:grid;grid-template-columns:1fr 1fr;gap:.4em 1.3em;padding:1.2em;font-size:14px;border-radius:8px}
nav a{text-decoration:none}nav a:hover{text-decoration:underline}.scroll{overflow:auto;margin:1em 0 1.3em}
table{width:100%;font-size:14px;border-collapse:collapse;font-variant-numeric:tabular-nums;min-width:510px}
th,td{padding:.65em .8em;text-align:left;border-bottom:1px solid #dde6ec;vertical-align:top}th{background:#203e59;color:white;white-space:nowrap}
tr:nth-child(even){background:#f6f9fb}li{margin:.56em 0}ul,ol{padding-left:1.3em}
svg{width:100%;display:block;min-width:680px}p:has(svg){overflow:auto}code{font-size:.94em}
@media(max-width:740px){nav{grid-template-columns:1fr}body{font-size:15px}main{margin:0;padding:6% 4%}td,th{font-size:13px}}
@media print{main{margin:0;padding:0;box-shadow:none}body{font-size:10pt}th,td{font-size:8pt;color:black;white-space:normal}h2,h3{break-after:avoid}svg,table{min-width:0}tr,svg{break-inside:avoid}.scroll{overflow:visible}}
</style><main id="top">''' + body.replace('<h2 id="s1">','<nav aria-label="목차">'+''.join(links)+'</nav><h2 id="s1">') + '<a href="#top">처음으로 ↑</a></main></html>'
(root/'index.html').write_text(page)
files = ['SUMMARY.ko.md','index.html','trend.svg','trials.csv','series.csv','summary.json','checked.json']
(root/'SHA256SUMS').write_text(''.join(sha256((root/name).read_bytes()).hexdigest()+'  '+name+'\n' for name in files))
