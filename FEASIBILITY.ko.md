# Linux용 경량 카카오톡 클라이언트 구현 가능성

2026-12-19 KST · 공개 자료와 로컬 도구 확인 · 실계정 접속 및 메시지 송수신 실험 없음

## 판단 기준

본인 계정 A의 Rust CLI가 기존 1대1 대화방에 글을 보내고, B가 공식 앱에서 평소처럼 답장하면 A의 CLI에 그 답장이 한 번 표시되어야 한다. 재시작으로 놓친 답장도 복구해야 한다. Linux ARM64와 x86_64에서 Android, Wine, Electron, 별도의 데스크톱 메신저 없이 실행하는 것이 최종 목표다.

**독립형 구현을 연구할 근거는 충분하다.** 가장 가까운 사례는 Rust 코어를 분리한 KiwiTalk과 보조 기기 방식의 직접 송수신을 보고한 Go 프로젝트 mooo다. 두 프로젝트의 성과를 합쳐 최신 Rust 클라이언트의 실서비스 호환성이 입증됐다고 볼 수는 없다. 특히 카카오의 공개 개인용 API로는 B가 보낸 일반 답장을 A가 수신하는 단계가 막힌다.

## 연결 방식별로 확인할 수 있는 것

| 방식 | A에서 발송 | B의 일반 답장 수신 | 독립 실행과 제약 |
|---|---|---|---|
| 카카오 메시지 REST API | 조건부 템플릿 발송 | 제공되지 않음 | Rust에서 호출 가능. 발송만 시험할 때 적합 |
| 카카오톡 봇 API | 봇으로 발송 | 봇 호출 등 허용된 이벤트 | 제휴 필요. 개인 계정의 대화 동기화와 역할이 다름 |
| Beeper Desktop API | 채팅 전송 API 제공 | 기록 조회와 실험적 WebSocket 이벤트 제공 | Beeper Desktop 상시 실행 필요. 카카오톡 계정에서 두 기능의 조합은 미시험 |
| 독립 Rust 클라이언트 | 비공식 구현 선례 있음 | 비공식 구현 선례 있음 | 최신 호환성, 허용 범위, 재접속 안정성이 미확인 |
| 로컬 모의 서버 | 합성 메시지 | 합성 답장 | 코어의 정확성과 비용 측정에 한정 |

### 본인 계정 두 개를 쓰는 경우

[카카오 공식 튜토리얼](https://developers.kakao.com/docs/ko/tutorial/message)은 심사 전에도 두 계정을 개발자 앱 멤버로 등록해 시험할 수 있다고 안내한다. 두 계정이 카카오톡 친구이고 같은 앱에 연결되어 있어야 하며 친구 목록과 메시지 전송에 모두 동의해야 한다. 심사 전 앱 기준 하루 30건이며 [일간 쿼터](https://developers.kakao.com/docs/ko/getting-started/quota)에는 발신자·수신자 쌍당 20건 제한도 있다. 부하 시험은 로컬에서만 진행한다.

A와 B에서 각각 [발송 API](https://developers.kakao.com/docs/ko/kakaotalk-message/rest-api)를 호출해도 두 건의 발송만 확인된다. A에서 B의 답장을 직접 관찰해야 수신을 입증할 수 있다. [일반 채팅 수신에 대한 카카오 답변](https://devtalk.kakao.com/t/api/139501)과 [대화 내역 조회에 대한 답변](https://devtalk.kakao.com/t/api-or-sdk/127685)을 참고했다. [봇 API](https://developers.kakao.com/docs/ko/bot/common)는 초대된 봇 등의 이벤트를 다루며 나와의 채팅과 비밀채팅은 지원하지 않는다.

[카카오톡 운영정책](https://talksafety.kakao.com/policy/stability/abnormalusage)은 비인가 프로그램을 통한 부정한 프로토콜 호출 등을 금지하고 일시적·영구적 이용 제한 가능성을 명시한다. 본인 소유 계정과 비공개 테스트라는 조건만으로 직접 접속 방식에 대한 허가를 확인할 수 없다. 초기 검증은 로컬에서 진행하고 실제 연결은 지원 인터페이스 또는 별도 허용 범위가 확인된 경우로 구분한다.

## 공개 프로젝트 비교

기능은 각 프로젝트가 문서에 보고한 범위다. 패키지 발행일과 자동 의존성 갱신 기록만으로 현재 동작 여부를 판정하지 않았다.

| 프로젝트 | 구조와 공개 이력 | 확인된 한계와 설계에 참고할 점 |
|---|---|---|
| [KiwiTalk](https://github.com/KiwiTalk/KiwiTalk) · Apache-2.0 | [Rust 백엔드와 headless-talk](https://github.com/KiwiTalk/KiwiTalk/blob/dev/ARCHITECTURE.md), Tauri·SolidJS UI. [0.5.1 배포](https://github.com/KiwiTalk/KiwiTalk/releases)는 2023년 11월 | [2026년 9월 변경](https://github.com/KiwiTalk/KiwiTalk/commits/dev/)은 의존성 갱신. UI 분리의 선례이며 현재 로그인·송수신은 미확인 |
| [mooo](https://github.com/frrad/mooo) · MIT | [2026-11-29 Go 패키지](https://pkg.go.dev/github.com/frrad/mooo). 보조 기기 클라이언트에서 텍스트·사진, 답장, 반응 기능을 보고 | pre-alpha. 최소 Matrix 브리지에서 양방향 텍스트와 재시작 후 누락분 복구를 보고했다. 자동 재연결과 장기 운용은 검증 과제 |
| [kakaobridge](https://github.com/libhwang50/kakaobridge) · AGPL-3.0 | [2026-11-11 Go 패키지](https://pkg.go.dev/github.com/libhwang50/kakaobridge). mautrix-go bridgev2 기반. 텍스트와 사진 양방향 지원 표기 | Matrix 서버가 필요하다. 인용 답장과 읽음 확인은 방향별로 지원 범위가 다르다 |
| [node-kakao](https://github.com/storycraft/node-kakao) · MIT | TypeScript 기반 LOCO 라이브러리. [v4.5 배포 기록](https://github.com/storycraft/node-kakao/releases) | 개발자가 지원 종료 명시. 과거 구조 비교용 |
| [matrix-appservice-kakaotalk](https://github.com/spantaleev/matrix-docker-ansible-deploy/blob/master/docs/configuring-playbook-bridge-appservice-kakaotalk.md) · 원본 라이선스 미확인 | node-kakao 기반 Matrix 브리지. 배포 도구가 원본 접근 불가와 의존성 유지보수 종료를 이유로 지원 제거 | 원본 상태와 현재 재현성 미확인. 배포 도구의 라이선스를 원본에 적용하지 않음 |
| [mautrix-go](https://github.com/mautrix/go) · MPL-2.0 | Matrix 클라이언트와 브리지 프레임워크. [v0.34.0 릴리스](https://github.com/mautrix/go/releases) 확인 | 네트워크별 기능 구분과 이벤트 모델을 참고할 수 있다. 자체적으로 카카오톡 연결을 제공하지 않는다 |
| [Beeper](https://help.beeper.com/en_US/chat-networks/kakaotalk-getting-started-guide) · 제품 문서 | 1대1·그룹·오픈채팅, 텍스트·미디어, 기록 동기화 지원을 안내. 해당 커넥터 코드의 라이선스는 미확인 | 휴대폰이 주 기기이며 PC/Mac 한 자리를 사용한다. 기존 PC 카카오톡이 로그아웃될 수 있다. 비밀채팅·통화 제외 |

공유 대화의 ‘12월 18일 출시’는 최초 공개일로 확인되지 않았다. [12월 9일](https://www.beeper.com/changelog/desktop/4.3.412)과 [12월 17일](https://www.beeper.com/changelog/desktop/4.3.446)에 이미 관련 수정 기록이 있다. [Beeper Desktop API](https://developers.beeper.com/desktop-api/)는 로컬에서 앱이 실행 중이어야 한다. [WebSocket 이벤트](https://developers.beeper.com/desktop-api/changelog/)는 실험적이므로 연결 복구 후 기록 조회와 대조하는 시험이 필요하다.

## 설계와 검증 순서

1. **로컬 왕복부터 검증한다.** Cargo 워크스페이스의 첫 구성은 세 패키지로 한정한다. `client-core`는 메시지, 세션, 이벤트, 저장소, SDK를 모듈로 둔다. `client-cli`는 명령과 화면 표시만 담당한다. `mock-server`는 루프백에서 합성 계정 두 개와 자체 시험용 코덱을 사용한다. 비교 측정은 `bench/`에 둔다.
2. **답장 누락과 중복을 먼저 잡는다.** 코어는 연결 방식에 따라 발송, 수신, 기록 조회 가능 여부를 따로 표시한다. 로컬 서버가 부여한 방별 순번과 메시지 ID로 순서와 중복을 확인한다. 저장소에는 계정별로 메시지와 마지막 연속 수신 위치를 한 트랜잭션에 기록한다. 전송 확인이 유실되면 결과 미상으로 남기고 무조건 재발송하지 않는다.
3. **실패 상황을 재현한다.** B의 답장 직전 A의 연결을 끊고, 재접속 때 마지막 이벤트를 한 번 더 전달한다. 프로세스 재시작 후에도 누락·중복·다른 계정 노출이 모두 0건이어야 한다. 동시 연결, 잘린 입력, 과대 프레임, 잘못된 인코딩, 장시간 유휴 후 복구도 각각 시험한다.
4. **성능을 분리해 측정한다.** 제안 조건은 1분 예열, 5분 유휴, 128바이트와 4KiB 메시지 각 1만 건, 5회 반복, 24시간 유지 시험이다. 동일 서버와 저장 조건에서 Node.js와 Rust를 비교한다. 시작 시간, 바이너리와 런타임 크기, 유휴·최대 RSS, CPU, 시간당 RSS 증가량, 처리량, 송수신 바이트, 발송부터 상대가 수신할 때까지의 p50·p95·p99를 기록한다. 서버와 보조 프로세스의 비용은 별도 표기한다.
5. **실서비스는 별도 판정한다.** 지원되는 연결 방식에서 본인 계정 두 개로 최초 성공 기준을 재현한다. 비교용 Beeper 경로는 계정과 대상 대화방을 한정하고 텍스트 한 건과 답장 한 건으로 API 호환성을 확인한다. 직접 접속의 허용 범위가 확인되지 않으면 독립형 실서비스 판정은 보류한다.

### 이번 확인의 증거 수준

- **OBSERVED** — 공개 문서와 로컬 도구를 확인했다. x86_64 호스트에 QEMU AArch64 10.2.1, AArch64 GCC, Node.js 24.14.1이 있다. 현재 PATH에서 rustc·cargo·rustup은 발견되지 않았다. [Rust 공식 지원표](https://doc.rust-lang.org/rustc/platform-support.html)는 두 Linux GNU 대상을 모두 Tier 1으로 분류한다.
- **INFERRED** — 공개 구현 사례를 근거로 독립 클라이언트의 기술적 가능성이 있다.
- **DESIGNED** — 코어, 로컬 시험과 성능 측정 절차를 설계했다. QEMU는 기능 확인에만 사용하고 ARM64 성능은 실기기에서 측정한다.
- **BLOCKED** — 카카오 공개 메시지 API만으로 개인 대화의 일반 답장을 수신할 수 없다.
- **UNPROVED** — 최신 서비스에 대한 자체 Rust 구현의 호환성, Beeper API를 통한 카카오톡 왕복, ARM64 실기기 자원 사용량, 장기 안정성.
- **PROVED** — 이번 조사에서 직접 실행해 입증한 클라이언트 동작은 없다.
