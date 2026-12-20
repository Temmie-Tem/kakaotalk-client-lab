"""Render the sanitized frame inventory as an offline HTML timeline."""
import csv,json,os
from pathlib import Path
os.umask(0o077)
folder=Path(__file__).resolve().parents[1]/'runtime/20261219-025326/pcap/20261219-030617/analysis'
rows=list(csv.DictReader((folder/'frames.csv').open()))
assert len(rows)==78
page="""<!doctype html><html lang="ko"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<title>PC 카카오톡 · 패킷 비교</title>
<style>
*{box-sizing:border-box}body{margin:auto;padding:32px 5%;max-width:1160px;background:#f5f7fa;color:#19293c;font:15px/1.65 system-ui,sans-serif}h1{font-size:clamp(22px,3.4vw,34px);letter-spacing:-.04em;margin:8px 0}small,p{color:#46596e}h2{margin:0 0 6px;font-size:19px}
section,article{background:white;border:1px solid #dbe3ed;border-radius:14px;padding:20px;min-width:0}main{display:grid;grid-template-columns:1fr 1fr;gap:14px;margin:22px 0}strong{font-size:23px}.tx{color:#2058b3}.rx{color:#007863}select,button{background:#fff;color:inherit;border:1px solid #bac9d9;padding:8px;border-radius:6px;margin:3px}table{white-space:nowrap;width:100%;font-variant-numeric:tabular-nums;text-align:right;border-collapse:collapse}td,th{padding:7px 9px;border-bottom:1px solid #e2e8f0}th{position:sticky;top:0;background:#edf1f7;font-size:13px}.data{background:#f1faf8}.bar{display:inline-block;vertical-align:middle;height:8px;background:currentColor;border-radius:6px;margin-left:6px}.scroll{max-height:53vh;overflow:auto}#info{margin:10px 0}label{display:inline-block;padding:4px 7px 4px 0}footer{margin-top:15px;color:#46596e}@media(max-width:720px){main{grid-template-columns:1fr}body{padding:14px 3%}section,article{padding:14px}}
</style>
<small>WINDOWS 26.11.0.552　/　2026.12.19 KST　/　격리망 tap0</small>
<h1>두 시험의 TCP 데이터는 같은 연결 F3에 모였다</h1>
<p>두 구간 모두 표시 전 8초부터 후 2초까지다. 그래프 막대 하나가 데이터가 있는 TCP 패킷 하나다. 가로축은 발생 순서이며 막대 길이는 바이트 수에 비례한다.</p>
<main><article><h2>휴대폰 → PC 수신 구간</h2><strong>8개 중 2개에 데이터</strong><div class="tx">PC 송신 0 B</div><div class="rx">PC 수신 410 B</div><div id="rx"></div></article>
<article><h2>PC → 휴대폰 발신 구간</h2><strong>28개 중 13개에 데이터</strong><div class="tx">PC 송신 505 B</div><div class="rx">PC 수신 567 B</div><div id="tx"></div></article></main>
<section><h2>패킷 78개 자세히 보기</h2>
<label>구간 <select id="trial"><option value="">전체</option><option value="B_to_PC">수신</option><option value="PC_to_B">발신</option><option value="other">그 외</option></select></label>
<label>연결 <select id="flow"><option value="">전체</option></select></label>
<label><input type="checkbox" id="only"> TCP 데이터가 있는 패킷만</label><button id="reset">초기화</button>
<div id="info"></div>
<div class="scroll"><table><thead><tr><th>번호</th><th>시각 KST</th><th>연결</th><th>PC 기준</th><th>플래그</th><th>전체 B</th><th>TCP 데이터 B</th><th>TLS 레코드 B</th></tr></thead><tbody id="body"></tbody></table></div></section>
<footer>TCP 데이터는 헤더와 이더넷 패딩을 제외하며 TLS 레코드 헤더는 포함한다. 암호화된 내부 메시지 종류는 미확인이다. 63번은 F5의 한 패킷에 레코드 세 개가 담긴 예다. 원본 IP·포트·메시지 내용은 이 파일에 없다.</footer>
<script>
const rows=DATA_HERE, el=id=>document.getElementById(id);
for(const f of [...new Set(rows.map(r=>r.flow))]) el("flow").add(new Option(f,f));
for(const [id,label] of [['rx','B_to_PC'],['tx','PC_to_B']]){
 let rr=rows.filter(r=>r.trial===label&&+r.tcp_data_bytes);
 el(id).innerHTML='<svg viewBox="0 0 430 163" width="100%" role="img" aria-label="위쪽 송신, 아래쪽 수신"><path d="M0 78H430" stroke="#c6d4df"/>'+rr.map((r,i)=>{
 let x=22+32*i,h=+r.tcp_data_bytes/4.7,up=r.direction==='TX';
 return '<g fill="'+(up?'#2058b3':'#007863')+'"><rect x="'+(x-8)+'" y="'+(up?78-h:78)+'" width="16" height="'+h+'" rx="2"/><text x="'+x+'" y="'+(up?70-h:93+h)+'" text-anchor="middle" font-size="12">'+r.tcp_data_bytes+'</text></g>'}).join('')+'</svg>';
}
function render(){
 const rr=rows.filter(r=>(!el('trial').value||el('trial').value===r.trial)&&(!el('flow').value||el('flow').value===r.flow)&&(!el('only').checked||+r.tcp_data_bytes));
 const sum=k=>rr.reduce((v,r)=>v+Number(r[k]),0);
 el('info').textContent=rr.length+'개 · 전체 '+sum('frame_bytes')+' B · TCP 데이터 '+sum('tcp_data_bytes')+' B · TLS 형식 레코드 '+sum('n_records')+'개';
 el('body').innerHTML=rr.map(r=>'<tr class="'+(+r.tcp_data_bytes?'data':'')+'"><td>'+r.no+'</td><td>'+r.kst.slice(11,26)+'</td><td>'+r.flow+'</td><td class="'+r.direction.toLowerCase()+'">'+(r.direction==='TX'?'송신':'수신')+'</td><td>'+(r.flags||'—')+'</td><td>'+r.frame_bytes+'</td><td>'+r.tcp_data_bytes+'</td><td>'+(r.tls_sizes_including_header||'—')+'</td></tr>').join('');
}
document.onchange=render;el('reset').onclick=()=>{el('flow').value=el('trial').value='';el('only').checked=false;render()};render()
</script></html>"""
(folder/'packet_view.html').write_text(page.replace('DATA_HERE',json.dumps(rows).replace('<',r'\u003c')))
