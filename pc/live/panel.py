"""Local readout. Buttons only append time markers or request a sampling stop."""
import json
import sys
import time
from pathlib import Path
from PyQt6.QtCore import QTimer, Qt
from PyQt6.QtWidgets import (QApplication, QLabel, QPushButton, QVBoxLayout, QGridLayout,
                             QWidget, QProgressBar)
from PyQt6.QtGui import QFont

ROOT=Path(__file__).resolve().parents[1]/'runtime'
events=[('login_start','로그인 시작'),('login_done','로그인 완료'),('open','방 열기'),
        ('close','방 닫기'),('sent','발송 직후'),('received','수신 직후'),
        ('read','읽음 확인'),('media','첨부 전송'),('idle','대기 시작')]


def label(text,style=''):
    lab=QLabel(text)
    lab.setStyleSheet(style)
    return lab


class Panel(QWidget):
    def __init__(self,folder):
        super().__init__()
        self.folder=folder
        self.pos=0
        self.t0=None
        self.last_t=None
        self.net={}
        self.before=None
        self.proc={}
        self.files={}
        variant=(folder/'variant').read_text().strip() if (folder/'variant').is_file() else 'default'
        desc={'default':'첫 창','readable':'두 번째 창 · FreeType','gdi':'세 번째 창 · GDI'}.get(variant,'연결됨')
        self.setWindowTitle('메신저 연구실 · '+desc)
        self.setFixedWidth(382)
        self.setStyleSheet("""
          QWidget { background:#121a27; color:#e5edf6; font-size:13px; }
          QPushButton { background:#24354a; border:1px solid #3d516c; border-radius:7px; padding:8px 3px; }
          QPushButton:hover { background:#324a67; }
          QPushButton:pressed { background:#296d69; }
          QPushButton:disabled {color:#7b8897;}
          QProgressBar { border:0; background:#29384c; max-height:4px; }
          QProgressBar::chunk { background:#5de0c1; }
        """)
        layout=QVBoxLayout(self)
        layout.setContentsMargins(18,17,18,17)
        layout.setSpacing(10)
        layout.addWidget(label('관찰 대상   ·   '+desc,'font-size:12px;color:#c3d5ed'))
        self.status=label('측정 준비 중','font-size:17px; font-weight:700;color:#75e4c7')
        layout.addWidget(self.status)
        self.progress=QProgressBar()
        self.progress.setRange(0,2700)
        self.progress.setTextVisible(False)
        layout.addWidget(self.progress)
        self.stats=label('앱 시작 대기 중')
        self.stats.setMinimumHeight(108)
        layout.addWidget(self.stats)
        layout.addWidget(label('시점 기록   ·   아래 버튼은 시간만 표시합니다','color:#b9c9de'))
        grid=QGridLayout()
        self.buttons=[]
        for i,(code,title) in enumerate(events):
            btn=QPushButton(title)
            btn.clicked.connect(lambda _,k=code,t=title:self.mark(k,t))
            grid.addWidget(btn,i//3,i%3)
            self.buttons.append(btn)
        layout.addLayout(grid)
        self.feedback=label('로그인과 대화는 카카오톡 창에서 직접 진행하세요.','font-size:12px;color:#b9c9de')
        layout.addWidget(self.feedback)
        self.stop=QPushButton('측정 중지  ·  카카오톡은 유지')
        self.stop.clicked.connect(self.halt)
        layout.addWidget(self.stop)
        layout.addWidget(label('45분 후 기록 자동 종료  ·  이 창을 닫아도 측정은 계속됩니다.','font-size:11px;color:#9db1cc'))
        self.timer=QTimer(self)
        self.timer.timeout.connect(self.refresh)
        self.timer.start(500)
        self.refresh()
        screen=QApplication.primaryScreen().availableGeometry()
        self.move(screen.left()+22,screen.top()+48)

    def mark(self,code,title):
        stamp=time.monotonic()
        with (self.folder/'markers.jsonl').open('a') as out:
            out.write(json.dumps(dict(t=round(stamp,4),marker=code))+'\n')
        self.feedback.setText(time.strftime('%H:%M:%S')+'    '+title+' 기록됨')

    def halt(self):
        (self.folder/'stop').touch(mode=0o600)
        self.stop.setEnabled(False)

    def refresh(self):
        f=self.folder/'metrics.jsonl'
        state=(self.folder/'state').read_text().strip() if (self.folder/'state').exists() else ''
        if f.exists():
            with f.open('rb') as stream:
                stream.seek(self.pos)
                for line in stream:
                    if not line.endswith(b'\n'): break
                    self.pos+=len(line)
                    obj=json.loads(line)
                    if obj['event']=='before_launch':
                        self.t0=obj['t']
                        self.before=obj['net']
                    if 'net' in obj:
                        self.net=obj['net']
                        self.last_t=obj['t']
                    if obj.get('processes'):
                        self.proc.update(next(iter(obj['processes'].values())))
                    if 'files' in obj: self.files=obj['files']
        elapsed=max(0,int((self.last_t or 0)-(self.t0 or 0)))
        self.progress.setValue(min(elapsed,2700))
        stopped=state in ('measurement_stopped','app_exited','finished','failed') or (self.folder/'stop').exists()
        fresh=self.last_t and time.monotonic()-self.last_t<4
        enabled=bool(not stopped and fresh and self.t0)
        for b in self.buttons:b.setEnabled(enabled)
        self.stop.setEnabled(not stopped)
        status=('기록 종료' if stopped else '●  측정 중' if enabled else '측정 준비 중' if not self.t0 else '표본 대기 중')
        self.status.setText(f'{status}     {elapsed//60:02d}:{elapsed%60:02d}  /  45:00')
        if not self.before:return
        net=self.net
        def diff(k):return net.get(k,0)-self.before.get(k,0)
        p=self.proc
        mem=lambda key: f'{p[key]/1024:.1f}' if key in p else '—'
        self.stats.setText(
            f"RSS   {mem('VmRSS')} MiB      PSS   {mem('Pss')} MiB\n"
            f"스레드   {p.get('Threads','—')}      TCP 연결   {net.get('CurrEstab',0)}\n"
            f"송신   {diff('tx')/1024:.1f} KiB    ·    {diff('tx_pkts'):,} 패킷\n"
            f"수신   {diff('rx')/1024:.1f} KiB    ·    {diff('rx_pkts'):,} 패킷\n"
            f"DB와 보조 파일   {self.files.get('db_files',0)}개    ·    {self.files.get('db_bytes',0)/1024:.1f} KiB")


if __name__=='__main__':
    app=QApplication(sys.argv)
    app.setFont(QFont('Noto Sans CJK KR',10))
    folder=ROOT/(ROOT/'current').read_text().strip()
    widget=Panel(folder)
    widget.show()
    sys.exit(app.exec())
