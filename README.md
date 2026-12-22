# KakaoTalk Client Lab

Linux ARM64와 x86_64에서 동작하는 경량 Rust 카카오톡 클라이언트를 만드는 로컬 프로젝트다. `loco/` 크레이트는 공식 Windows 클라이언트(win_qt 26.11.0)의 LOCO 통신을 관찰해 재현하며, 본인 계정으로 실서버 로그인·송수신·읽음·답장·공유·수정·삭제를 확인했다([실서버 검증 기록](spec/LIVE_TESTS.ko.md)). 실서버에서 아직 확인하지 않은 기능은 같은 문서와 [미확인 항목](spec/GAPS.ko.md)에 정리한다.

## 고지

- 이 프로젝트는 카카오와 무관한 비공식 프로젝트이며 카카오의 승인이나 지원을 받지 않았다. 카카오톡은 카카오의 상표다.
- LOCO 프로토콜 연구와 본인 계정의 개인적 상호운용을 목적으로 한다. 대량 발송·스팸·타인 계정 접근·자동화 남용 기능은 다루지 않는다.
- 비공식 클라이언트 사용은 카카오 이용약관에 어긋날 수 있으며 계정이 정지될 수 있다. 사용에 따른 책임은 사용자에게 있다.
- 다른 사람에게 서비스하는 봇이 필요하면 카카오의 공식 봇·채널 기능을 쓴다. 이 저장소의 봇 SDK(`bot/`)는 본인 계정의 개인 자동화용이며 기본값으로 허용 목록 필수, 응답 표식 `[bot] `, 방별 쿨다운과 분당 상한을 둔다. 데몬은 KICKOUT·인증 오류·이용자 보호조치(-336)에서 재시도 없이 멈춘다.
- 공식 앱 바이너리, 추출한 비밀 키, 토큰, 실제 계정 정보는 저장소에 포함하지 않는다.
- 이 프로젝트에는 [MIT 라이선스](LICENSE)가 적용된다. 서드파티 관련 사항은 [서드파티 고지](THIRD_PARTY_NOTICES.md)를 참고한다.

## 자료

| 자료 | 범위 |
|---|---|
| [단일 세션 구조와 실행법](ARCH.ko.md) | kakaolabd, kakaolabctl, 로컬 IPC, 재접속·중복 로그인 방지와 발신 제한 |
| [Rust 클라이언트 실서버 검증 기록](spec/LIVE_TESTS.ko.md) | 로그인·송수신·오픈채팅·팀채팅·봇 등 시험 52건과 미확인 기능 |
| [LOCO 프로토콜 정리](spec/LOCO.ko.md) | win_qt 관찰 결과 기반 명령·메시지 타입·푸시·HTTP 보조 API |
| [미확인 항목과 관찰 우선순위](spec/GAPS.ko.md) | 기존 프로젝트 대비 차이, 미관찰 명령, 남은 검증 |
| [loco 크레이트](loco/) | Rust 코덱·세션·win_qt 프로필, 정제된 시험 벡터(`loco/vectors/`), `./check.sh`로 x86_64·ARM64 검증 |
| [통합 결산](pc/runtime/20261219-025326/review/index.html) · [Markdown](pc/runtime/20261219-025326/review/SUMMARY.ko.md) | 소스 검토부터 로그인, 발신·수신 8건, PCAP, perf, 자원 추이와 미확인 사항까지 정리한 로컬 자료 (Git 제외) |
| [Windows 11 가상머신](pc/vm/README.ko.md) | 별도 KVM 환경의 실행, 종료와 백업, 업데이트 |
| [호출 경로 추적 방법 비교](pc/STACK_OPTIONS.ko.md) | WineDbg 격리 실행, Windows 이벤트 스택 대안과 검증 기준 |
| [온라인 계측 환경](pc/live/README.ko.md) | 전용 Wine 프로필, 가상 네트워크, 메모리·파일 통계 및 로컬 측정 창 |
| [로그인·송수신 관찰 계획](pc/MEASUREMENT_PLAN.ko.md) | 메모리·통신·DB 변화의 측정 항목과 사용자 시험 순서 |
| [공식 Windows 배포본 분석](pc/REPORT.ko.md) | 26.11.0.552 서명, 패키지, 로그인 전 생성 파일, Linux 격리 실행 |
| [Go 소스 검토와 Rust 대조 실험](SOURCE_REVIEW.ko.md) | mooo, kakaobridge, x86_64와 QEMU ARM64에서 40개 사례 |
| [초기 기술 조사](FEASIBILITY.ko.md) | API별 지원 범위와 초기 설계안 |
| [Rust 예제](proof/state.rs) | 대화 진행 상태, 읽음 위치, 서식 처리 |
| [Go 검증 자료](evidence/summary.txt) | 코드 규모 및 테스트 집계 |
| [LICENSE](LICENSE) | 프로젝트의 MIT 라이선스 원문 |
| [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | mooo·kakaobridge 출처와 라이선스, Rust 의존성, 시험 벡터 출처 |

## 개발 원칙

첫 구현 단위는 Rust 라이브러리와 CLI로 한다. 수신을 처리한 위치와 사용자가 읽은 위치를 분리한다. 누락분 복구와 발신 결과 미확정 상태를 각각 검증한다. 단순 설정만 필요한 단계에서는 작은 파일도 충분하다. 대화 검색과 오프라인 보관이 필요해지면 SQLite 저장소를 추가하고 메모리·디스크 비용을 측정한다.

## 로컬 구성

- `loco/vendor/`(의존 크레이트 사본, 약 124 MB)는 Git에서 제외한다. 버전은 `loco/Cargo.lock`에 고정되어 있으며, 복원하려면 `loco/.cargo/config.toml`을 잠시 치운 뒤 `cd loco && cargo vendor`를 실행한다.
- 세션 파일(`loco/session*.json`, `*.secret.json`, `*.sync.json`)과 mitm 캡처·인증서(`pc/mitm/captures/`, `pc/mitm/conf/`)는 토큰과 실제 ID를 담으므로 Git에서 제외한다. `loco/vectors/`의 벡터는 실제 ID·토큰·키를 같은 길이의 대체값으로 바꾼 것이다.
- `sources/`에 두 Go 저장소의 읽기용 사본이 있다. 고정 커밋은 `evidence/*.commit`에서 확인할 수 있다.
- `pc/`에 공식 설치 파일, 추출본과 검증 스크립트가 있다. 원본 배포물과 내려받은 도구는 Git에서 제외했다.
- `sha256sum -c evidence/SHA256SUMS`와 `(cd pc && sha256sum -c evidence/sha256.txt)`로 두 분석의 기존 결과물을 구분해 확인한다.
- 오프라인 실험은 일회용 프로필을 사용했다. 온라인 실행의 앱 데이터는 프로젝트 밖의 전용 프로필에 남는다. 프로필을 공유하거나 커밋하지 않는다. 일반 통계 계측기는 키 입력·화면·메모리 내용·패킷 본문·DB 행을 기록하지 않는다. 별도 PCAP에는 패킷 본문과 통신 상대 정보가 포함될 수 있어 로컬에만 보관한다.
